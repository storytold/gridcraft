//! Parent-child functions.
//!
//! `PATH` walks a parent-child hierarchy: starting at the current row's ID it follows the parent
//! column to the top and returns the IDs joined with `|`, top first. `PATHLENGTH`, `PATHCONTAINS`
//! and `PATHITEM` are plain path-string operations handled by the core evaluator's scalar switch.
//! `PATHITEMREVERSE` is the mirror image of `PATHITEM`: it indexes the delimited path from the
//! last item, so position 1 is the current item and position 2 its immediate parent. A position
//! below 1 or past the end of the path is BLANK, exactly like an out-of-range `PATHITEM`.
#![allow(unused_imports)]

use std::sync::{Arc, Mutex};

use crate::value::{folded_key, is_nan_key};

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

/// A validated parent-child hierarchy, reusable across `PATH` calls over the same column pair.
struct Hierarchy {
    parents: BTreeMap<ScalarKey, ScalarKey>,
    /// String IDs match exactly (case-sensitively), keyed by their text.
    string_ids: BTreeMap<String, ScalarKey>,
    /// Non-string IDs match with `strict_eq`; `folded_key` mirrors its numeric-variant equality.
    other_ids: BTreeMap<ScalarKey, ScalarKey>,
}

type HierarchyCache = Arc<Mutex<BTreeMap<(usize, usize, usize), Result<Arc<Hierarchy>, String>>>>;

const HIERARCHY_MEMO_TAG: &str = "parent-child-hierarchy";

#[cfg(test)]
static HIERARCHY_BUILDS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn hierarchy_cache(ev: &Evaluator<'_>) -> HierarchyCache {
    ev.memoized(HIERARCHY_MEMO_TAG, || Arc::new(Mutex::new(BTreeMap::new())), Arc::clone)
}

/// Validates the hierarchy of one ID/parent column pair and builds the canonical ID lookup.
fn build_hierarchy(ev: &Evaluator<'_>, name: &str, id_table: usize, id_column: usize, parent_column: usize) -> Result<Hierarchy, String> {
    #[cfg(test)]
    HIERARCHY_BUILDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let table = ev.model().tables.get(id_table).ok_or_else(|| format!("{name} table is out of range"))?;
    let id_metadata = table.columns.get(id_column).ok_or_else(|| format!("{name} ID column is out of range"))?;
    let parent_metadata = table.columns.get(parent_column).ok_or_else(|| format!("{name} parent column is out of range"))?;
    let id_kind = path_column_kind(id_metadata, table, id_column).map_err(|error| error.message)?;
    let parent_kind = path_column_kind(parent_metadata, table, parent_column).map_err(|error| error.message)?;
    if let (Some(id_kind), Some(parent_kind)) = (id_kind, parent_kind)
        && id_kind != parent_kind
    {
        return Err(format!("{name} columns must share an integer or text data type"));
    }

    // One parent per ID. The same ID with the same parent twice is Excel's common-parent case; a
    // second, different parent makes the hierarchy ambiguous.
    let mut parents: BTreeMap<ScalarKey, ScalarKey> = BTreeMap::new();
    for row in &table.rows {
        let Some(key) = row.get(id_column) else { continue };
        if key.is_blank() {
            continue;
        }
        if key.to_text().contains(SEPARATOR) {
            return Err(format!("{name} ID `{}` contains the hierarchy separator", key.to_text()));
        }
        let parent = ScalarKey::from(row.get(parent_column).unwrap_or(&Scalar::Blank));
        let key = ScalarKey::from(key);
        match parents.get(&key) {
            Some(existing) if *existing != parent => {
                return Err(format!("{name} ID `{}` has more than one parent", key.to_scalar().to_text()));
            }
            Some(_) => {}
            None => {
                parents.insert(key, parent);
            }
        }
    }
    for parent in parents.values() {
        if !matches!(parent, ScalarKey::Blank) && !parents.contains_key(parent) {
            return Err(format!("{name} parent `{}` is not an ID of the hierarchy", parent.to_scalar().to_text()));
        }
    }

    let mut string_ids: BTreeMap<String, ScalarKey> = BTreeMap::new();
    let mut other_ids: BTreeMap<ScalarKey, ScalarKey> = BTreeMap::new();
    for key in parents.keys() {
        match key {
            ScalarKey::String(text) => {
                string_ids.entry(text.clone()).or_insert_with(|| key.clone());
            }
            key if is_nan_key(key) => {}
            key => {
                other_ids.entry(folded_key(key)).or_insert_with(|| key.clone());
            }
        }
    }
    Ok(Hierarchy { parents, string_ids, other_ids })
}

/// `PATH ( <ID_ColumnName>, <Parent_ColumnName> )`.
///
/// The two arguments are column references of one table. Starting from the current row's ID, the
/// parent column is followed to the top of the hierarchy and the IDs are joined with `|`, top
/// first. A blank ID is BLANK and a blank parent ends the chain. Following the catalog contract,
/// an ID containing the separator, an ID with two different parents, a parent that is not an ID,
/// and a cycle are all errors.
///
/// The validated hierarchy is cached on the evaluator per column pair, so a row iterator such as
/// `ADDCOLUMNS ( Account, "Path", PATH ( Account[Id], Account[Parent] ) )` validates the model
/// once and each row only walks its own chain.
fn path(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let (id_table, id_column) = column_argument(ev, ctx, name, args, 0)?;
    let (parent_table, parent_column) = column_argument(ev, ctx, name, args, 1)?;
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

    let cache = hierarchy_cache(ev);
    let cache_key = (id_table, id_column, parent_column);
    let hierarchy = {
        let mut cache = cache.lock().unwrap_or_else(|poison| poison.into_inner());
        match cache.get(&cache_key) {
            Some(Ok(hierarchy)) => Arc::clone(hierarchy),
            Some(Err(message)) => return Err(EvalError::new(message.clone())),
            None => {
                let result = build_hierarchy(ev, name, id_table, id_column, parent_column).map(Arc::new);
                cache.insert(cache_key, result.clone());
                match result {
                    Ok(hierarchy) => hierarchy,
                    Err(message) => return Err(EvalError::new(message)),
                }
            }
        }
    };

    let selected = match &id {
        Scalar::String(text) => hierarchy.string_ids.get(text).cloned(),
        _ => {
            let key = folded_key(&ScalarKey::from(&id));
            hierarchy.other_ids.get(&key).cloned()
        }
    }
    .ok_or_else(|| EvalError::new(format!("{name} ID `{}` is not part of the hierarchy", id.to_text())))?;
    let mut chain = vec![selected.clone()];
    let mut seen: BTreeSet<ScalarKey> = chain.iter().cloned().collect();
    let mut current = selected;
    loop {
        let Some(parent) = hierarchy.parents.get(&current).cloned() else {
            return Err(EvalError::new(format!("{name} ID `{}` is not part of the hierarchy", current.to_scalar().to_text())));
        };
        if matches!(parent, ScalarKey::Blank) {
            break;
        }
        if !seen.insert(parent.clone()) {
            return Err(EvalError::new(format!("{name} hierarchy has a cycle at `{}`", parent.to_scalar().to_text())));
        }
        chain.push(parent.clone());
        current = parent;
    }
    chain.reverse();
    Ok(Scalar::String(chain.iter().map(|key| key.to_scalar().to_dax_text()).collect::<Vec<_>>().join(&SEPARATOR.to_string())))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathKind {
    Integer,
    Text,
}

/// The hierarchy data type of one `PATH` column: the declared model type when present, otherwise
/// inferred from the column's stored values so caller-built models are validated too. `None`
/// means the column has no non-blank values to infer from.
fn path_column_kind(column: &crate::model::ModelColumn, table: &crate::model::ModelTable, index: usize) -> Result<Option<PathKind>, EvalError> {
    if let Some(declared) = column.data_type.as_deref() {
        let kind = match declared.to_ascii_lowercase().as_str() {
            "int64" | "int32" | "int16" | "int8" | "integer" | "int" | "whole number" | "long" => PathKind::Integer,
            "string" | "text" | "varchar" => PathKind::Text,
            _ => {
                return Err(EvalError::new(format!("PATH columns must have an integer or text data type, found `{declared}` for `{}`", column.name)));
            }
        };
        return Ok(Some(kind));
    }
    let mut kind: Option<PathKind> = None;
    for row in &table.rows {
        let Some(value) = row.get(index) else { continue };
        let value_kind = match value {
            Scalar::Blank => continue,
            Scalar::Integer(_) => PathKind::Integer,
            Scalar::String(_) => PathKind::Text,
            _ => return Err(EvalError::new(format!("PATH column `{}` must hold integer or text values", column.name))),
        };
        if let Some(existing) = kind
            && existing != value_kind
        {
            return Err(EvalError::new(format!("PATH column `{}` mixes integer and text values", column.name)));
        }
        kind = Some(value_kind);
    }
    Ok(kind)
}

/// The table and column a `PATH` argument names; anything else is an error, as the catalog says.
fn column_argument(ev: &Evaluator<'_>, ctx: &Context, name: &str, args: &[BoundExpr], index: usize) -> Result<(usize, usize), EvalError> {
    let Some(expr) = args.get(index) else {
        return Err(EvalError::new(format!("{name} arguments must be column references")));
    };
    super::other::resolve_column_reference(ev, expr, ctx, name).map_err(|_| EvalError::new(format!("{name} arguments must be column references")))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DataModel, ModelColumn, ModelTable};
    use crate::{Binder, parse_expression};

    #[test]
    fn path_builds_the_hierarchy_once_per_evaluator_and_column_pair() {
        const ROWS: usize = 500;
        let rows: Vec<Vec<Scalar>> = (0..ROWS)
            .map(|index| {
                let id = index as i64 + 1;
                let parent = if id == 1 { Scalar::Blank } else { Scalar::Integer(id - 1) };
                vec![Scalar::Integer(id), parent]
            })
            .collect();
        let model = DataModel {
            tables: vec![ModelTable {
                name: "Account".into(),
                columns: vec![
                    ModelColumn { name: "AccountKey".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "ParentAccountKey".into(), data_type: Some("Int64".into()) },
                ],
                rows,
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Account, \"Path\", PATH(Account[AccountKey], Account[ParentAccountKey]))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let before = HIERARCHY_BUILDS.load(std::sync::atomic::Ordering::Relaxed);
        let table = evaluator.evaluate_table(&bound).expect("evaluate");
        let after = HIERARCHY_BUILDS.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(table.rows.len(), ROWS);
        assert_eq!(after - before, 1, "the validated hierarchy is built once for the whole row iterator");
        let path = table.column_index("Path").expect("Path column");
        let last = table.rows.last().and_then(|row| row.get(path)).cloned();
        let expected = (1..=ROWS as i64).map(|id| id.to_string()).collect::<Vec<_>>().join("|");
        assert_eq!(last, Some(Scalar::String(expected)));
    }
}
