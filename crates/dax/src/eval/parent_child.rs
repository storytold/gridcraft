//! Parent-child functions.
//!
//! `PATH` walks a parent-child hierarchy: starting at the current row's ID it follows the parent
//! column to the top and returns the IDs joined with `|`, top first. `PATHLENGTH`, `PATHCONTAINS`
//! and `PATHITEM` are plain path-string operations handled by the core evaluator's scalar switch.
//! `PATHITEMREVERSE` is the mirror image of `PATHITEM`: it indexes the delimited path from the
//! last item, so position 1 is the current item and position 2 its immediate parent. A position
//! below 1 or past the end of the path is BLANK, exactly like an out-of-range `PATHITEM`.
#![allow(unused_imports)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use super::*;

pub(crate) fn call(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<Scalar, EvalError>> {
    match name.to_ascii_uppercase().as_str() {
        "PATH" => Some(path(ev, name, args, ctx)),
        "PATHITEMREVERSE" => Some(item_reverse(ev, name, args, ctx)),
        _ => None,
    }
}

pub(crate) fn call_table(_ev: &Evaluator<'_>, _name: &str, _args: &[BoundExpr], _ctx: &mut Context) -> Option<Result<TableValue, EvalError>> {
    None
}

/// The hierarchy separator of the parent-child functions.
const SEPARATOR: char = '|';

/// `PATH ( <ID_ColumnName>, <Parent_ColumnName> )`.
///
/// The two arguments are column references of one table. Starting from the current row's ID, the
/// parent column is followed to the top of the hierarchy and the IDs are joined with `|`, top
/// first. A blank ID is BLANK and a blank parent ends the chain. Following the catalog contract,
/// an ID containing the separator, an ID with two different parents, a parent that is not an ID,
/// and a cycle are all errors.
fn path(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let (id_table, id_column) = column_argument(name, args, 0)?;
    let (parent_table, parent_column) = column_argument(name, args, 1)?;
    if id_table != parent_table {
        return Err(EvalError::new(format!("{name} needs two columns of the same table")));
    }
    let id = ev.column_value(id_table, id_column, ctx)?;
    if id.is_blank() {
        return Ok(Scalar::Blank);
    }
    if id.to_text().contains(SEPARATOR) {
        return Err(EvalError::new(format!("{name} ID `{}` contains the hierarchy separator", id.to_text())));
    }
    let table = ev.model().tables.get(id_table).ok_or_else(|| EvalError::new(format!("{name} table is out of range")))?;

    // The parent map and its validation depend only on the hierarchy columns, so one evaluation
    // builds them once: `ADDCOLUMNS(Sales, "Path", PATH(...))` would otherwise rescan the whole
    // hierarchy for every row. The cache sits in the evaluator's memo slot for this evaluation
    // and hands out `Arc` copies, so a lookup never clones the map itself; it keeps at most
    // `MAX_PARENT_ENTRIES` IDs in total, evicting the oldest hierarchies when a new one arrives.
    let cache: ParentCache =
        ev.memoized("parent_child_path", || Arc::new(Mutex::new(VecDeque::new())), |cache| Ok::<ParentCache, EvalError>(Arc::clone(cache)))?;
    let columns = (id_table, id_column, parent_column);
    // The lookup guard is released before the miss path takes the lock again: a temporary in the
    // match scrutinee would stay alive for the whole block and deadlock on the second lock.
    let existing = {
        let guard = cache.lock().unwrap_or_else(|poison| poison.into_inner());
        guard.iter().find(|(key, _)| *key == columns).map(|(_, outcome)| outcome.clone())
    };
    let parents: Arc<ParentMap> = match existing {
        Some(Ok(map)) => map,
        Some(Err(error)) => return Err(error),
        None => {
            let cached = build_parent_map(name, table, id_column, parent_column).map(Arc::new);
            let mut guard = cache.lock().unwrap_or_else(|poison| poison.into_inner());
            let mut retained: usize = guard.iter().map(|(_, outcome)| outcome_weight(outcome)).sum();
            let incoming = outcome_weight(&cached);
            while retained.saturating_add(incoming) > MAX_PARENT_ENTRIES {
                let Some((_, evicted)) = guard.pop_front() else { break };
                retained = retained.saturating_sub(outcome_weight(&evicted));
            }
            guard.push_back((columns, cached.clone()));
            drop(guard);
            cached?
        }
    };

    // Hierarchy identity follows the model's text collation: a filter spelling `"ROOT"` names the
    // same row as stored `"root"`. The map keeps each stored ID's spelling for the path output.
    let mut current = hierarchy_key(&id);
    let mut seen: BTreeSet<ScalarKey> = BTreeSet::new();
    let mut chain: Vec<Scalar> = Vec::new();
    loop {
        let Some((spelling, parent)) = parents.get(&current) else {
            let shown = if chain.is_empty() { id.to_text() } else { current.to_scalar().to_text() };
            return Err(EvalError::new(format!("{name} ID `{shown}` is not part of the hierarchy")));
        };
        if !seen.insert(current.clone()) {
            return Err(EvalError::new(format!("{name} hierarchy has a cycle at `{}`", spelling.to_text())));
        }
        chain.push(spelling.clone());
        if matches!(parent, ScalarKey::Blank) {
            break;
        }
        current = parent.clone();
    }
    chain.reverse();
    Ok(Scalar::String(chain.iter().map(Scalar::to_dax_text).collect::<Vec<_>>().join(&SEPARATOR.to_string())))
}

/// The hierarchy identity of an ID or parent: text folds under the model collation while integers
/// and BLANK keep their exact identity.
fn hierarchy_key(value: &Scalar) -> ScalarKey {
    match value {
        Scalar::String(_) => crate::value::folded_key(&ScalarKey::from(value)),
        other => ScalarKey::from(other),
    }
}

/// The parent map of one hierarchy, validated once per evaluation: one parent per ID, no ID with
/// two different parents, and every parent itself an ID of the hierarchy.
/// The cache keeps the validation outcome, not only successful maps: a hierarchy with a bad
/// parent fails once and every later row returns the same error instead of rebuilding the map.
type ParentMap = BTreeMap<ScalarKey, (Scalar, ScalarKey)>;
type ParentOutcome = Result<Arc<ParentMap>, EvalError>;
/// The retained hierarchies in insertion order, so the oldest one is the first to go.
type ParentEntries = VecDeque<((usize, usize, usize), ParentOutcome)>;
type ParentCache = Arc<Mutex<ParentEntries>>;
/// The most IDs one evaluator retains across all cached parent maps. The cap is by size, not by
/// hierarchy count: several small hierarchies must all stay cached (a count cap would evict them
/// in turn and rebuild a map for every row), while a long-lived evaluator still cannot accumulate
/// a model-sized map for every hierarchy it has ever evaluated.
const MAX_PARENT_ENTRIES: usize = 2_000_000;

/// How many cap units an outcome occupies: a map holds one per ID, a failure one.
fn outcome_weight(outcome: &ParentOutcome) -> usize {
    outcome.as_ref().map_or(1, |map| map.len().max(1))
}

fn build_parent_map(name: &str, table: &crate::model::ModelTable, id_column: usize, parent_column: usize) -> Result<ParentMap, EvalError> {
    // One parent per ID. The same ID with the same parent twice is Excel's common-parent case; a
    // second, different parent makes the hierarchy ambiguous.
    let mut parents: ParentMap = BTreeMap::new();
    for row in &table.rows {
        let Some(key) = row.get(id_column) else { continue };
        if key.is_blank() {
            continue;
        }
        if key.to_text().contains(SEPARATOR) {
            return Err(EvalError::new(format!("{name} ID `{}` contains the hierarchy separator", key.to_text())));
        }
        // The documented contract: IDs and parents are text or integers, and a parent has the
        // same type as its ID (BLANK is the root sentinel).
        let integer_id = matches!(key, Scalar::Integer(_));
        if !integer_id && !matches!(key, Scalar::String(_)) {
            return Err(EvalError::new(format!("{name} ID `{}` must be text or an integer", key.to_text())));
        }
        let parent_value = row.get(parent_column).unwrap_or(&Scalar::Blank);
        if !parent_value.is_blank()
            && (matches!(parent_value, Scalar::Integer(_)) != integer_id || !(integer_id || matches!(parent_value, Scalar::String(_))))
        {
            return Err(EvalError::new(format!(
                "{name} parent `{}` must be a {} like the ID",
                parent_value.to_text(),
                if integer_id { "integer" } else { "text" }
            )));
        }
        let parent = hierarchy_key(parent_value);
        let spelling = key.clone();
        let key = hierarchy_key(key);
        match parents.get(&key) {
            Some((existing, existing_parent)) if *existing_parent != parent => {
                return Err(EvalError::new(format!("{name} ID `{}` has more than one parent", existing.to_text())));
            }
            Some(_) => {}
            None => {
                parents.insert(key, (spelling, parent));
            }
        }
    }
    for (_, parent) in parents.values() {
        if !matches!(parent, ScalarKey::Blank) && !parents.contains_key(parent) {
            return Err(EvalError::new(format!("{name} parent `{}` is not an ID of the hierarchy", parent.to_scalar().to_text())));
        }
    }
    Ok(parents)
}

/// The table and column a `PATH` argument names; anything else is an error, as the catalog says.
fn column_argument(name: &str, args: &[BoundExpr], index: usize) -> Result<(usize, usize), EvalError> {
    match args.get(index) {
        Some(BoundExpr::Column { table, column }) => Ok((*table, *column)),
        _ => Err(EvalError::new(format!("{name} arguments must be column references"))),
    }
}

/// `PATHITEMREVERSE ( <Path>, <Position> [, <Type> ] )`.
///
/// The path is split on the hierarchy separator (`|`) and the item is taken at
/// `len - position`. `Type` selects the result: `TEXT` (or 0), the default, returns the item as
/// a string; `INTEGER` (or 1) converts it to an integer and errors when the item is not one.
fn item_reverse(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let values = super::support::eval_all(ev, args, ctx)?;
    let args = super::support::args(name, &values);
    let path = args.text(0)?;
    let position = args.number(1)?;
    let integer = match args.optional(2) {
        None => false,
        Some(Scalar::Blank) => false,
        Some(Scalar::String(text)) if text.eq_ignore_ascii_case("TEXT") => false,
        Some(Scalar::String(text)) if text.eq_ignore_ascii_case("INTEGER") => true,
        Some(value) => match value.to_number() {
            Some(0.0) => false,
            Some(1.0) => true,
            _ => return Err(EvalError::new(format!("{name} Type must be TEXT (0) or INTEGER (1)"))),
        },
    };
    // `PATH` of a blank ID is BLANK. Converting it to text first would split it into one empty
    // item, but the Type argument must still be validated before this early return.
    if values.first().is_some_and(Scalar::is_blank) {
        return Ok(Scalar::Blank);
    }

    // A path always has at least one item, so only positions below 1 or past the last item are
    // out of range. Non-finite positions cannot index anything.
    if !position.is_finite() || position < 1.0 {
        return Ok(Scalar::Blank);
    }
    let parts: Vec<&str> = path.split('|').collect();
    let position = position.trunc() as usize;
    let Some(item) = parts.len().checked_sub(position).and_then(|index| parts.get(index)) else {
        return Ok(Scalar::Blank);
    };

    if integer {
        item.trim().parse::<i64>().map(Scalar::Integer).map_err(|_| EvalError::new(format!("{name} item `{item}` is not an integer")))
    } else {
        Ok(Scalar::String((*item).to_string()))
    }
}
