//! Filter functions.
//!
//! Two groups live here:
//!
//! * relation navigation and lookups (`INDEX`, `OFFSET`, `WINDOW`, `ORDERBY`, `PARTITIONBY`,
//!   `MATCHBY`, `LOOKUP`, `LOOKUPVALUE`, `LOOKUPWITHTOTALS`), implemented with real row/window
//!   semantics;
//! * analysis-services apply/cluster forms (`ALLCROSSFILTERED`, `ALLSELECTEDAPPLY`,
//!   `ALLSELECTEDREMOVE`, `ALWAYSAPPLY`, `DEPENDON`, `FILTERCLUSTER`, `GROUPCROSSAPPLY`,
//!   `GROUPCROSSAPPLYTABLE`, `NONFILTER`, `SHADOWCLUSTER`). Those are documented as internal to
//!   Power BI composite models; the bounded equivalents here materialise the same rows the
//!   documented syntax describes instead of returning `not_implemented`.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use crate::ast::Literal;
use crate::value::{distinct_key, fold_intersect, folded_key};

use super::support::{column_model_identity, eval_table as support_eval_table, frame_for, total_order};
use super::*;

pub(crate) fn call(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<Scalar, EvalError>> {
    match name.to_ascii_uppercase().as_str() {
        "LOOKUPVALUE" => Some(lookup_value(ev, args, ctx)),
        "LOOKUP" => Some(lookup(ev, args, ctx, false)),
        "LOOKUPWITHTOTALS" => Some(lookup(ev, args, ctx, true)),
        // Clauses and table-only functions: a scalar call is a documented misuse, not a gap.
        "ORDERBY" | "PARTITIONBY" | "MATCHBY" => {
            Some(Err(EvalError::new(format!("{} is a clause and can only be used inside a window function", name.to_ascii_uppercase()))))
        }
        "INDEX" | "OFFSET" | "WINDOW" => {
            Some(Err(EvalError::new(format!("{} returns a table and cannot be used as a scalar", name.to_ascii_uppercase()))))
        }
        "ALLCROSSFILTERED" => Some(Err(EvalError::new("ALLCROSSFILTERED can only be used as a CALCULATE or CALCULATETABLE modifier"))),
        "ALLSELECTEDAPPLY"
        | "ALLSELECTEDREMOVE"
        | "ALWAYSAPPLY"
        | "DEPENDON"
        | "FILTERCLUSTER"
        | "GROUPCROSSAPPLY"
        | "GROUPCROSSAPPLYTABLE"
        | "NONFILTER"
        | "SHADOWCLUSTER" => Some(Err(EvalError::new(format!("{} returns a table", name.to_ascii_uppercase())))),
        _ => None,
    }
}

pub(crate) fn call_table(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<TableValue, EvalError>> {
    match name.to_ascii_uppercase().as_str() {
        "ALLCROSSFILTERED" => Some(Err(EvalError::new("ALLCROSSFILTERED can only be used as a CALCULATE or CALCULATETABLE modifier"))),
        "ALLSELECTEDAPPLY" | "ALLSELECTEDREMOVE" | "ALWAYSAPPLY" | "NONFILTER" | "SHADOWCLUSTER" => Some(apply_wrapper(ev, name, args, ctx)),
        "DEPENDON" => Some(depend_on(ev, args, ctx)),
        "INDEX" => Some(index_table(ev, args, ctx)),
        "OFFSET" => Some(offset_table(ev, args, ctx)),
        "WINDOW" => Some(window_table(ev, args, ctx)),
        "FILTERCLUSTER" => Some(filter_cluster(ev, args, ctx)),
        "GROUPCROSSAPPLY" => Some(group_cross_apply(ev, args, ctx, false)),
        "GROUPCROSSAPPLYTABLE" => Some(group_cross_apply(ev, args, ctx, true)),
        "ORDERBY" | "PARTITIONBY" | "MATCHBY" => {
            Some(Err(EvalError::new(format!("{} is a clause and can only be used inside a window function", name.to_ascii_uppercase()))))
        }
        _ => None,
    }
}

/// How blank values are ordered by a window function. `DEFAULT` follows the documented DAX
/// ordering (numerical blanks just below zero, string blanks before every string); `FIRST` and
/// `LAST` pin blanks regardless of the sort direction.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BlankPlacement {
    Default,
    First,
    Last,
}

#[derive(Clone)]
enum OrderSource {
    Expr(BoundExpr),
    Position(usize),
}

#[derive(Clone)]
struct OrderKey {
    source: OrderSource,
    desc: bool,
}

#[derive(Clone)]
struct WindowClause {
    order: Vec<OrderKey>,
    partitions: Vec<(usize, usize)>,
    match_by: Vec<(usize, usize)>,
    blanks: BlankPlacement,
}

impl Default for WindowClause {
    fn default() -> Self {
        WindowClause { order: Vec::new(), partitions: Vec::new(), match_by: Vec::new(), blanks: BlankPlacement::Default }
    }
}

/// One relation row with the values used for partitioning and ordering.
struct RowEntry {
    row: Vec<Scalar>,
    partition: Vec<ScalarKey>,
    order: Vec<Scalar>,
    origin: Option<usize>,
}

fn push_entry_row(rows: &mut Vec<Vec<Scalar>>, origins: &mut Vec<usize>, origins_complete: &mut bool, entry: &RowEntry) {
    rows.push(entry.row.clone());
    match entry.origin {
        Some(origin) => origins.push(origin),
        None => *origins_complete = false,
    }
}

fn table_with_origins(relation: &TableValue, rows: Vec<Vec<Scalar>>, origins: Vec<usize>, origins_complete: bool) -> TableValue {
    let table = TableValue::new(relation.columns.clone(), rows)
        .with_lineage_if(relation.lineage)
        .with_column_identities_if(relation.column_identities.clone());
    if relation.row_origins.is_some() && origins_complete { table.with_row_origins(origins) } else { table }
}

// ---------------------------------------------------------------------------------------------
// Window functions: INDEX / OFFSET / WINDOW
// ---------------------------------------------------------------------------------------------

fn index_table(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let first = args.first().ok_or_else(|| EvalError::new("INDEX needs a position"))?;
    let position = whole_number(ev.eval(first, ctx)?, "INDEX position")?;
    let (relation, clause) = relation_and_clause(ev, args, 1, ctx)?;
    let entries = sorted_entries(ev, &relation, &clause, ctx)?;
    let ranges = partition_ranges(&entries);
    let mut rows = Vec::new();
    let mut origins = Vec::new();
    let mut origins_complete = true;
    if position != 0 {
        for range in ranges {
            let length = (range.end - range.start) as i64;
            let index = if position > 0 { position - 1 } else { length.saturating_add(position) };
            if index >= 0 && index < length {
                push_entry_row(&mut rows, &mut origins, &mut origins_complete, &entries[range.start + index as usize]);
            }
        }
    }
    Ok(table_with_origins(&relation, rows, origins, origins_complete))
}

fn offset_table(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let first = args.first().ok_or_else(|| EvalError::new("OFFSET needs a delta"))?;
    let delta = whole_number(ev.eval(first, ctx)?, "OFFSET delta")?;
    let (relation, clause) = relation_and_clause(ev, args, 1, ctx)?;
    let entries = sorted_entries(ev, &relation, &clause, ctx)?;
    let found = match current_entry(ev, &relation, &clause, &entries, ctx)? {
        WindowAnchor::At(found) => found,
        // A context that cannot name a row is a misuse; a row the relation simply does not
        // contain selects nothing, as the documented OFFSET returns an empty table.
        WindowAnchor::Unknown => return Err(EvalError::new("OFFSET needs a row context that identifies the current row")),
        WindowAnchor::Absent => return Ok(TableValue::new(relation.columns, Vec::new()).with_lineage_if(relation.lineage)),
    };
    let ranges = partition_ranges(&entries);
    let range = ranges
        .into_iter()
        .find(|range| found >= range.start && found < range.end)
        .ok_or_else(|| EvalError::new("OFFSET could not identify the current partition"))?;
    let length = (range.end - range.start) as i64;
    let index = (found - range.start) as i64;
    let index = index.saturating_add(delta);
    let mut rows = Vec::new();
    let mut origins = Vec::new();
    let mut origins_complete = true;
    if index >= 0 && index < length {
        push_entry_row(&mut rows, &mut origins, &mut origins_complete, &entries[range.start + index as usize]);
    }
    Ok(table_with_origins(&relation, rows, origins, origins_complete))
}

fn window_table(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    if args.len() < 2 {
        return Err(EvalError::new("WINDOW needs a start and an end boundary"));
    }
    // Two layouts exist: `WINDOW(<start>, <end>, <relation>…)` and the typed
    // `WINDOW(<start>, <type>, <end>, <type>, <relation>…)`. The typed form is the one whose
    // second argument is an `ABS`/`REL` keyword, or whose third argument cannot be a relation;
    // a non-keyword in a type position is then rejected with the documented error.
    let is_relation =
        |expr: &BoundExpr| matches!(expr, BoundExpr::Table(_) | BoundExpr::Call { .. } | BoundExpr::Variable { .. } | BoundExpr::TableConstructor(_));
    // The type word may be a keyword or a quoted string (`"ABS"`); both name a boundary type.
    let typed = args.len() >= 3
        && (window_type_word(&args[1]).is_some_and(|word| word.eq_ignore_ascii_case("ABS") || word.eq_ignore_ascii_case("REL"))
            || !args.get(2).is_some_and(is_relation));
    if typed && args.len() < 4 {
        return Err(EvalError::new("WINDOW needs an end boundary after its start type"));
    }
    let from_value = whole_number(ev.eval(&args[0], ctx)?, "WINDOW start")?;
    let from_type = if typed { boundary_type(&args[1])? } else { BoundaryType::Rel };
    let to_index = if typed { 2 } else { 1 };
    let to_value = whole_number(ev.eval(&args[to_index], ctx)?, "WINDOW end")?;
    let to_type = if typed { boundary_type(&args[3])? } else { BoundaryType::Rel };
    let relation_start = if typed { 4 } else { 2 };
    let (relation, clause) = relation_and_clause(ev, args, relation_start, ctx)?;
    let entries = sorted_entries(ev, &relation, &clause, ctx)?;
    let ranges = partition_ranges(&entries);
    let relative = from_type == BoundaryType::Rel || to_type == BoundaryType::Rel;
    // Only a relative boundary depends on the current row: an ABS/ABS window is the same for
    // every row, so a row context that cannot name the current row (an iterator over another
    // table) must not be resolved here.
    let anchored = if relative {
        match current_entry(ev, &relation, &clause, &entries, ctx)? {
            WindowAnchor::At(position) => Some(position),
            WindowAnchor::Absent => return Ok(TableValue::new(relation.columns, Vec::new()).with_lineage_if(relation.lineage)),
            WindowAnchor::Unknown => {
                return Err(EvalError::new("WINDOW with REL boundaries needs a row context that identifies the current row"));
            }
        }
    } else {
        None
    };

    let mut rows = Vec::new();
    let mut origins = Vec::new();
    let mut origins_complete = true;
    for range in ranges {
        if let Some(anchor) = anchored
            && !(anchor >= range.start && anchor < range.end)
        {
            continue;
        }
        let length = (range.end - range.start) as i64;
        let anchor_position = anchored.map(|anchor| (anchor - range.start) as i64);
        let start = boundary_position(from_value, from_type, length, anchor_position);
        let end = boundary_position(to_value, to_type, length, anchor_position);
        // A window wholly outside the partition (or with its start after its end) is empty;
        // otherwise the boundaries are clamped to the partition edges.
        if length == 0 || start > length - 1 || end < 0 || start > end {
            continue;
        }
        let start = start.max(0) as usize;
        let end = end.min(length - 1) as usize;
        for entry in &entries[range.start + start..=range.start + end] {
            push_entry_row(&mut rows, &mut origins, &mut origins_complete, entry);
        }
    }
    Ok(table_with_origins(&relation, rows, origins, origins_complete))
}

/// Ceiling for the cross-joined scan rows of `GROUPCROSSAPPLYTABLE`/`FILTERCLUSTER`, the same one
/// the other row-generating table functions use: an input-derived product must not exhaust memory.
const MAX_APPLY_ROWS: usize = 1_000_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoundaryType {
    Abs,
    Rel,
}

/// The word in a WINDOW boundary-type position: an unquoted keyword or a quoted string.
fn window_type_word(expr: &BoundExpr) -> Option<&str> {
    match expr {
        BoundExpr::Keyword(word) => Some(word.as_str()),
        BoundExpr::Literal(Literal::String(word)) => Some(word.as_str()),
        _ => None,
    }
}

fn boundary_type(expr: &BoundExpr) -> Result<BoundaryType, EvalError> {
    let word = match expr {
        BoundExpr::Keyword(word) => word.clone(),
        BoundExpr::Literal(Literal::String(word)) => word.clone(),
        _ => return Err(EvalError::new("WINDOW boundary type must be ABS or REL")),
    };
    if word.eq_ignore_ascii_case("ABS") {
        Ok(BoundaryType::Abs)
    } else if word.eq_ignore_ascii_case("REL") {
        Ok(BoundaryType::Rel)
    } else {
        Err(EvalError::new(format!("WINDOW boundary type must be ABS or REL, found `{word}`")))
    }
}

/// Zero-based position of one window boundary inside a partition.
fn boundary_position(value: i64, kind: BoundaryType, length: i64, anchor: Option<i64>) -> i64 {
    match kind {
        // ABS is 1-based, 0 is treated as 1, and negative positions count from the end.
        BoundaryType::Abs => {
            if value > 0 {
                value - 1
            } else if value < 0 {
                length.saturating_add(value)
            } else {
                0
            }
        }
        BoundaryType::Rel => anchor.unwrap_or(0).saturating_add(value),
    }
}

/// Parses the optional relation plus the `ORDERBY`, `PARTITIONBY`, `MATCHBY`, blanks and reset
/// slots of a window function. Slots are matched by their clause name, not by position, because
/// the documented syntax allows the relation and several clauses to be omitted.
fn relation_and_clause(ev: &Evaluator<'_>, args: &[BoundExpr], start: usize, ctx: &mut Context) -> Result<(TableValue, WindowClause), EvalError> {
    let mut relation: Option<TableValue> = None;
    let mut clause = WindowClause::default();
    for arg in args.iter().skip(start) {
        match arg {
            BoundExpr::Call { spec, .. } if spec.name.eq_ignore_ascii_case("ORDERBY") => clause.order = parse_order_by(arg)?,
            BoundExpr::Call { spec, .. } if spec.name.eq_ignore_ascii_case("PARTITIONBY") => {
                clause.partitions = parse_column_clause(arg, "PARTITIONBY")?
            }
            BoundExpr::Call { spec, .. } if spec.name.eq_ignore_ascii_case("MATCHBY") => clause.match_by = parse_column_clause(arg, "MATCHBY")?,
            BoundExpr::Keyword(word) => {
                if let Some(placement) = blank_placement(word)? {
                    clause.blanks = placement;
                }
            }
            BoundExpr::Literal(Literal::String(word)) => {
                if let Some(placement) = blank_placement(word)? {
                    clause.blanks = placement;
                }
            }
            _ => {
                if relation.is_some() {
                    return Err(EvalError::new("a window function accepts only one relation"));
                }
                relation = Some(support_eval_table(ev, arg, ctx)?);
            }
        }
    }
    let relation = match relation {
        Some(relation) => relation,
        None => default_relation(ev, &clause, &ctx.filters)?,
    };
    complete_window_ordering(ev, &relation, &mut clause, ctx)?;
    Ok((relation, clause))
}

fn order_source_value(ev: &Evaluator<'_>, key: &OrderKey, row: &[Scalar], ctx: &mut Context) -> Result<Scalar, EvalError> {
    match &key.source {
        OrderSource::Expr(expr) => ev.eval(expr, ctx),
        OrderSource::Position(position) => Ok(row.get(*position).cloned().unwrap_or(Scalar::Blank)),
    }
}

/// Builds the default ordering (by position, so relations without lineage work too) and selects
/// the smallest additional-column set that makes the evaluated ordering keys unique within each
/// partition. Exact duplicate rows cannot be uniquely ordered and are rejected.
fn complete_window_ordering(ev: &Evaluator<'_>, relation: &TableValue, clause: &mut WindowClause, ctx: &mut Context) -> Result<(), EvalError> {
    let partitions: BTreeSet<(usize, usize)> = clause.partitions.iter().copied().collect();
    let eligible = |position: usize| {
        let identity = column_model_identity(ev, relation, position);
        if relation.lineage.is_some() && identity.is_none() {
            return false;
        }
        !identity.is_some_and(|id| partitions.contains(&id))
    };
    if clause.order.is_empty() {
        for position in 0..relation.columns.len() {
            if eligible(position) {
                clause.order.push(OrderKey { source: OrderSource::Position(position), desc: false });
            }
        }
    }
    if !clause.match_by.is_empty() {
        let mut seen: BTreeSet<(Vec<ScalarKey>, Vec<ScalarKey>)> = BTreeSet::new();
        for (row_index, row) in relation.rows.iter().enumerate() {
            ctx.rows.push(frame_for(ev, relation, row, row_index));
            let computed = (|| -> Result<(Vec<ScalarKey>, Vec<ScalarKey>), EvalError> {
                let mut partition = Vec::with_capacity(clause.partitions.len());
                for (table, column) in &clause.partitions {
                    let value = ev.eval(&BoundExpr::Column { table: *table, column: *column }, ctx)?;
                    partition.push(folded_key(&ScalarKey::from(&value)));
                }
                let mut key = Vec::with_capacity(clause.match_by.len());
                for (table, column) in &clause.match_by {
                    let value = ev.eval(&BoundExpr::Column { table: *table, column: *column }, ctx)?;
                    key.push(folded_key(&ScalarKey::from(&value)));
                }
                Ok((partition, key))
            })();
            ctx.rows.pop();
            let key = computed?;
            if !seen.insert(key) {
                return Err(EvalError::new("MATCHBY columns must uniquely identify each row within its partition"));
            }
        }
        return Ok(());
    }
    let mut keyed: Vec<(Vec<ScalarKey>, Vec<Scalar>)> = Vec::with_capacity(relation.rows.len());
    for (row_index, row) in relation.rows.iter().enumerate() {
        ctx.rows.push(frame_for(ev, relation, row, row_index));
        let evaluated = (|| -> Result<(Vec<ScalarKey>, Vec<Scalar>), EvalError> {
            let mut partition = Vec::with_capacity(clause.partitions.len());
            for (table, column) in &clause.partitions {
                let value = ev.eval(&BoundExpr::Column { table: *table, column: *column }, ctx)?;
                partition.push(folded_key(&ScalarKey::from(&value)));
            }
            let mut order = Vec::with_capacity(clause.order.len());
            for key in &clause.order {
                order.push(order_source_value(ev, key, row, ctx)?);
            }
            Ok((partition, order))
        })();
        ctx.rows.pop();
        keyed.push(evaluated?);
    }
    const MAX_TIE_PAIRS: usize = 100_000;
    let mut order: Vec<usize> = (0..relation.rows.len()).collect();
    order.sort_by(|&a, &b| keyed[a].0.cmp(&keyed[b].0).then_with(|| compare_orders(&keyed[a].1, &keyed[b].1, clause)));
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut start = 0usize;
    while start < order.len() {
        let mut end = start + 1;
        while end < order.len()
            && same_partition(&keyed[order[start]].0, &keyed[order[end]].0)
            && compare_orders(&keyed[order[start]].1, &keyed[order[end]].1, clause) == Ordering::Equal
        {
            end += 1;
        }
        if end - start > 1 {
            groups.push(order[start..end].to_vec());
        }
        start = end;
    }
    let candidates: Vec<usize> = (0..relation.columns.len()).filter(|position| eligible(*position)).collect();
    let pair_count =
        groups.iter().try_fold(0usize, |total, group| total.checked_add(group.len().saturating_mul(group.len() - 1) / 2)).unwrap_or(usize::MAX);
    if pair_count > MAX_TIE_PAIRS {
        let selected = greedy_tie_columns(&candidates, &relation.rows, &groups, clause.blanks)?;
        for position in selected {
            clause.order.push(OrderKey { source: OrderSource::Position(position), desc: false });
        }
        return Ok(());
    }
    let mut pairs = Vec::with_capacity(pair_count);
    for group in &groups {
        for left in 0..group.len() {
            for right in (left + 1)..group.len() {
                pairs.push((group[left], group[right]));
            }
        }
    }
    let Some(selected) = smallest_tie_columns(&candidates, &relation.rows, &pairs, clause.blanks)? else {
        return Err(EvalError::new("window relation contains duplicate rows that cannot be uniquely ordered; add MATCHBY"));
    };
    for position in selected {
        clause.order.push(OrderKey { source: OrderSource::Position(position), desc: false });
    }
    Ok(())
}

fn greedy_tie_columns(
    candidates: &[usize],
    rows: &[Vec<Scalar>],
    initial_groups: &[Vec<usize>],
    blanks: BlankPlacement,
) -> Result<Vec<usize>, EvalError> {
    const MAX_GREEDY_WORK: usize = 5_000_000;
    let tied_pairs = |groups: &[Vec<usize>]| {
        groups.iter().fold(0usize, |total, group| total.saturating_add(group.len().saturating_mul(group.len().saturating_sub(1)) / 2))
    };
    let value = |row: usize, position: usize| rows.get(row).and_then(|row| row.get(position)).unwrap_or(&Scalar::Blank);
    let mut groups: Vec<Vec<usize>> = initial_groups.to_vec();
    let mut remaining: Vec<usize> = candidates.to_vec();
    let mut selected = Vec::new();
    let mut work = 0usize;
    while groups.iter().any(|group| group.len() > 1) {
        let current_pairs = tied_pairs(&groups);
        let mut best: Option<(usize, Vec<Vec<usize>>)> = None;
        for &position in &remaining {
            let mut refined: Vec<Vec<usize>> = Vec::new();
            for group in &groups {
                if group.len() <= 1 {
                    refined.push(group.clone());
                    continue;
                }
                work = work.saturating_add(group.len());
                if work > MAX_GREEDY_WORK {
                    return Err(EvalError::new("window tie ordering search exceeded its work budget; add MATCHBY to disambiguate the ordering"));
                }
                let mut sorted = group.clone();
                sorted.sort_by(|&left, &right| compare_window_values(Some(value(left, position)), Some(value(right, position)), false, blanks));
                let mut start = 0;
                for index in 1..=sorted.len() {
                    let boundary = index == sorted.len()
                        || compare_window_values(Some(value(sorted[start], position)), Some(value(sorted[index], position)), false, blanks)
                            != Ordering::Equal;
                    if boundary {
                        refined.push(sorted[start..index].to_vec());
                        start = index;
                    }
                }
            }
            let pairs = tied_pairs(&refined);
            if pairs < current_pairs && best.as_ref().is_none_or(|(_, best_groups)| pairs < tied_pairs(best_groups)) {
                best = Some((position, refined));
            }
        }
        let Some((position, refined)) = best else {
            return Err(EvalError::new("window relation contains duplicate rows that cannot be uniquely ordered; add MATCHBY"));
        };
        selected.push(position);
        remaining.retain(|&candidate| candidate != position);
        groups = refined;
    }
    selected.sort_unstable();
    Ok(selected)
}

fn smallest_tie_columns(
    candidates: &[usize],
    rows: &[Vec<Scalar>],
    pairs: &[(usize, usize)],
    blanks: BlankPlacement,
) -> Result<Option<Vec<usize>>, EvalError> {
    const MAX_TIE_SEARCH_STEPS: usize = 100_000;
    if pairs.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let mut seen_coverage: BTreeSet<Vec<usize>> = BTreeSet::new();
    let mut unique: Vec<(usize, Vec<usize>)> = Vec::new();
    for &position in candidates {
        let covers: Vec<usize> = pairs
            .iter()
            .enumerate()
            .filter(|(_, (left, right))| {
                let a = rows.get(*left).and_then(|row| row.get(position)).unwrap_or(&Scalar::Blank);
                let b = rows.get(*right).and_then(|row| row.get(position)).unwrap_or(&Scalar::Blank);
                compare_window_values(Some(a), Some(b), false, blanks) != Ordering::Equal
            })
            .map(|(index, _)| index)
            .collect();
        if !covers.is_empty() && seen_coverage.insert(covers.clone()) {
            unique.push((position, covers));
        }
    }
    let coverage: Vec<Vec<usize>> = unique.iter().map(|(_, covers)| covers.clone()).collect();
    let mut covered = vec![false; pairs.len()];
    let mut best: Option<Vec<usize>> = None;
    let mut steps = 0usize;
    let mut exhausted = false;
    #[allow(clippy::too_many_arguments)]
    fn search(
        coverage: &[Vec<usize>],
        chosen: &mut Vec<usize>,
        covered: &mut [bool],
        best: &mut Option<Vec<usize>>,
        steps: &mut usize,
        exhausted: &mut bool,
    ) {
        *steps += 1;
        if *steps > MAX_TIE_SEARCH_STEPS {
            *exhausted = true;
            return;
        }
        if *exhausted || best.as_ref().is_some_and(|current| chosen.len() >= current.len()) {
            return;
        }
        let Some(next) = covered.iter().position(|covered| !covered) else {
            *best = Some(chosen.clone());
            return;
        };
        for (column, covers) in coverage.iter().enumerate() {
            if chosen.contains(&column) || !covers.contains(&next) {
                continue;
            }
            let mut changed = Vec::new();
            for &pair in covers {
                if !covered[pair] {
                    covered[pair] = true;
                    changed.push(pair);
                }
            }
            chosen.push(column);
            search(coverage, chosen, covered, best, steps, exhausted);
            chosen.pop();
            for pair in changed {
                covered[pair] = false;
            }
            if *exhausted {
                return;
            }
        }
    }
    search(&coverage, &mut Vec::new(), &mut covered, &mut best, &mut steps, &mut exhausted);
    if exhausted {
        return Err(EvalError::new("window tie ordering search exceeded its work budget; add MATCHBY to disambiguate the ordering"));
    }
    Ok(best.map(|mut columns| {
        columns.sort_unstable();
        columns.into_iter().map(|column| unique[column].0).collect()
    }))
}

fn blank_placement(word: &str) -> Result<Option<BlankPlacement>, EvalError> {
    if word.eq_ignore_ascii_case("FIRST") {
        Ok(Some(BlankPlacement::First))
    } else if word.eq_ignore_ascii_case("LAST") {
        Ok(Some(BlankPlacement::Last))
    } else if word.eq_ignore_ascii_case("DEFAULT") || word.eq_ignore_ascii_case("KEEP") {
        Ok(Some(BlankPlacement::Default))
    } else if word.eq_ignore_ascii_case("NONE") || word.eq_ignore_ascii_case("LOWESTPARENT") || word.eq_ignore_ascii_case("HIGHESTPARENT") {
        // `reset` is a visual-calculation slot; the evaluator has no visual shape, so it is
        // accepted and ignored without disturbing the `blanks` placement.
        Ok(None)
    } else {
        Err(EvalError::new(format!("unknown window clause value `{word}`")))
    }
}

fn parse_order_by(expr: &BoundExpr) -> Result<Vec<OrderKey>, EvalError> {
    let BoundExpr::Call { args, .. } = expr else {
        return Err(EvalError::new("ORDERBY needs a call"));
    };
    let mut keys = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let key = args[index].clone();
        if matches!(key, BoundExpr::Keyword(_)) {
            return Err(EvalError::new("ORDERBY needs an expression before its direction"));
        }
        let next = args.get(index + 1).and_then(direction_of);
        match next {
            Some(desc) => {
                keys.push(OrderKey { source: OrderSource::Expr(key), desc });
                index += 2;
            }
            None => {
                keys.push(OrderKey { source: OrderSource::Expr(key), desc: false });
                index += 1;
            }
        }
    }
    Ok(keys)
}

fn direction_of(expr: &BoundExpr) -> Option<bool> {
    match expr {
        BoundExpr::Keyword(word) => direction_word(word),
        BoundExpr::Literal(Literal::String(word)) => direction_word(word),
        BoundExpr::Literal(Literal::Integer(0)) | BoundExpr::Literal(Literal::Boolean(false)) => Some(true),
        BoundExpr::Literal(Literal::Integer(1)) | BoundExpr::Literal(Literal::Boolean(true)) => Some(false),
        BoundExpr::Literal(Literal::Decimal(value)) if *value == 0.0 => Some(true),
        BoundExpr::Literal(Literal::Decimal(value)) if *value == 1.0 => Some(false),
        _ => None,
    }
}

fn direction_word(word: &str) -> Option<bool> {
    if word.eq_ignore_ascii_case("ASC") || word.eq_ignore_ascii_case("TRUE") {
        Some(false)
    } else if word.eq_ignore_ascii_case("DESC") || word.eq_ignore_ascii_case("FALSE") {
        Some(true)
    } else {
        None
    }
}

fn parse_column_clause(expr: &BoundExpr, name: &str) -> Result<Vec<(usize, usize)>, EvalError> {
    let BoundExpr::Call { args, .. } = expr else {
        return Err(EvalError::new(format!("{name} needs a call")));
    };
    args.iter().map(|arg| column_ref(arg, name)).collect()
}

fn column_ref(expr: &BoundExpr, context: &str) -> Result<(usize, usize), EvalError> {
    match expr {
        BoundExpr::Column { table, column } => Ok((*table, *column)),
        _ => Err(EvalError::new(format!("{context} needs a fully qualified column reference"))),
    }
}

/// `ALLSELECTED()` of the ordering and partitioning columns, used when a window function omits
/// its relation. This evaluator has no visual's query context to remove, so the active filters are
/// the whole filter context: they must still narrow the default relation, or
/// `CALCULATETABLE(INDEX(1, ORDERBY(Sales[OrderKey])), Sales[Region] = "West")` would index the
/// unfiltered table.
fn default_relation(ev: &Evaluator<'_>, clause: &WindowClause, filters: &FilterContext) -> Result<TableValue, EvalError> {
    let mut columns: Vec<(usize, usize)> = Vec::new();
    let mut seen_columns = BTreeSet::new();
    for key in &clause.order {
        let OrderSource::Expr(expr) = &key.source else {
            return Err(EvalError::new("an ORDERBY expression without a relation needs a fully qualified column reference"));
        };
        let column = column_ref(expr, "an ORDERBY expression without a relation")?;
        if seen_columns.insert(column) {
            columns.push(column);
        }
    }
    for column in &clause.partitions {
        if seen_columns.insert(*column) {
            columns.push(*column);
        }
    }
    let Some(&(table, _)) = columns.first() else {
        return Err(EvalError::new("a window function needs a relation or an ORDERBY clause"));
    };
    if columns.iter().any(|(candidate, _)| *candidate != table) {
        return Err(EvalError::new("ORDERBY and PARTITIONBY columns must come from one table when no relation is given"));
    }
    let model = ev.model();
    let Some(model_table) = model.tables.get(table) else {
        return Err(EvalError::new("window relation is out of range"));
    };
    let mut names = Vec::with_capacity(columns.len());
    let mut selected = Vec::with_capacity(columns.len());
    for (_, column) in &columns {
        let Some(model_column) = model_table.columns.get(*column) else {
            return Err(EvalError::new("window column is out of range"));
        };
        names.push(TableColumn { name: model_column.name.clone() });
        selected.push(*column);
    }
    let source = ev.table(table, filters);
    let tracks_origins = source.row_origins.is_some();
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    let mut origins = Vec::new();
    let mut origins_complete = true;
    for (row_index, row) in source.rows.iter().enumerate() {
        let projected: Vec<Scalar> = selected.iter().filter_map(|column| row.get(*column).cloned()).collect();
        if projected.len() != selected.len() {
            continue;
        }
        let key: Vec<ScalarKey> = projected.iter().map(distinct_key).collect();
        if seen.insert(key) {
            rows.push(projected);
            match source.model_index(row_index) {
                Some(origin) => origins.push(origin),
                None => origins_complete = false,
            }
        }
    }
    let table_value = TableValue::new(names, rows).with_lineage(table);
    Ok(if tracks_origins && origins_complete { table_value.with_row_origins(origins) } else { table_value })
}

fn sorted_entries(ev: &Evaluator<'_>, relation: &TableValue, clause: &WindowClause, ctx: &mut Context) -> Result<Vec<RowEntry>, EvalError> {
    let split = partition_values(clause, ctx);
    let mut entries = Vec::with_capacity(relation.rows.len());
    for (row_index, row) in relation.rows.iter().enumerate() {
        ctx.rows.push(frame_for(ev, relation, row, row_index));
        let computed = (|| -> Result<(Vec<ScalarKey>, Vec<Scalar>), EvalError> {
            let mut partition = Vec::with_capacity(clause.partitions.len());
            for (table, column) in &clause.partitions {
                let value = ev.eval(&BoundExpr::Column { table: *table, column: *column }, ctx)?;
                // Sorted, ranged and matched with the filter collation: storing the raw key would
                // split `East` and `east` into two partitions that `same_partition` calls one.
                partition.push(folded_key(&ScalarKey::from(&value)));
            }
            let mut order = Vec::with_capacity(clause.order.len());
            for key in &clause.order {
                order.push(order_source_value(ev, key, row, ctx)?);
            }
            Ok((partition, order))
        })();
        ctx.rows.pop();
        let (partition, order) = computed?;
        // An outer single value on a PARTITIONBY column selects that partition; the documented
        // engine returns the union of partitions only for the columns without an outer value.
        // Selection uses the filter collation, so `"east"` selects the partition keyed `"East"`.
        if let Some(split) = &split
            && !matches_partition(&partition, split)
        {
            continue;
        }
        entries.push(RowEntry { row: row.clone(), partition, order, origin: relation.model_index(row_index) });
    }
    entries.sort_by(|left, right| left.partition.cmp(&right.partition).then_with(|| compare_orders(&left.order, &right.order, clause)));
    Ok(entries)
}

/// Whether two partition keys name the same partition under the filter collation (`East` and
/// `east` are one member, as they are for a filter).
fn same_partition(left: &[ScalarKey], right: &[ScalarKey]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(a, b)| folded_key(a) == folded_key(b))
}

/// Whether a partition key agrees with every coordinate the outer filter pins; coordinates
/// without a singleton filter are represented as `None` and may take any value.
fn matches_partition(entry: &[ScalarKey], selector: &[Option<ScalarKey>]) -> bool {
    entry.len() == selector.len()
        && entry.iter().zip(selector).all(|(value, wanted)| wanted.as_ref().is_none_or(|wanted| folded_key(value) == folded_key(wanted)))
}

/// The partition selected by the outer filter context, when a `PARTITIONBY` column is filtered
/// down to exactly one value.
fn partition_values(clause: &WindowClause, ctx: &Context) -> Option<Vec<Option<ScalarKey>>> {
    if clause.partitions.is_empty() {
        return None;
    }
    let mut values = Vec::with_capacity(clause.partitions.len());
    let mut any_known = false;
    for (table, column) in &clause.partitions {
        let row_value = ctx.rows.iter().rev().find_map(|frame| frame.get_in(*table, *column)).map(ScalarKey::from);
        let known = if let Some(value) = row_value {
            any_known = true;
            Some(value)
        } else {
            match ctx.filters.filters.get(&(*table, *column)) {
                Some(keys) if !keys.is_empty() => {
                    let first = keys.iter().next()?.clone();
                    let folded = folded_key(&first);
                    if keys.iter().all(|key| folded_key(key) == folded) {
                        any_known = true;
                        Some(first)
                    } else {
                        None
                    }
                }
                _ => None,
            }
        };
        values.push(known);
    }
    // Coordinates without a singleton outer filter stay unspecified while the known ones still
    // select their partition, matching the documented union over unpinned coordinates.
    any_known.then_some(values)
}

fn compare_orders(left: &[Scalar], right: &[Scalar], clause: &WindowClause) -> Ordering {
    for (index, key) in clause.order.iter().enumerate() {
        let ordering = compare_window_values(left.get(index), right.get(index), key.desc, clause.blanks);
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

fn compare_window_values(left: Option<&Scalar>, right: Option<&Scalar>, desc: bool, blanks: BlankPlacement) -> Ordering {
    let left_blank = left.is_none_or(Scalar::is_blank);
    let right_blank = right.is_none_or(Scalar::is_blank);
    if left_blank && right_blank {
        return Ordering::Equal;
    }
    if left_blank || right_blank {
        let ordering = match blanks {
            BlankPlacement::First => {
                if left_blank {
                    Ordering::Less
                } else {
                    Ordering::Greater
                }
            }
            BlankPlacement::Last => {
                if left_blank {
                    Ordering::Greater
                } else {
                    Ordering::Less
                }
            }
            BlankPlacement::Default => {
                let other = if left_blank { right } else { left };
                let blank_first = other.is_none_or(|value| match value {
                    Scalar::String(_) => true,
                    _ => value.to_number().is_none_or(|number| number.is_nan() || number >= 0.0),
                });
                let ordering = if left_blank {
                    if blank_first { Ordering::Less } else { Ordering::Greater }
                } else if blank_first {
                    Ordering::Greater
                } else {
                    Ordering::Less
                };
                return if desc { ordering.reverse() } else { ordering };
            }
        };
        // FIRST/LAST pin blanks regardless of the sort direction.
        return ordering;
    }
    let ordering = left.zip(right).map_or(Ordering::Equal, |(left, right)| total_order(left, right));
    if desc { ordering.reverse() } else { ordering }
}

/// Contiguous entry ranges, one per partition (the entries are already partitioned-sorted).
fn partition_ranges(entries: &[RowEntry]) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for index in 1..=entries.len() {
        let boundary = index == entries.len() || entries[index].partition != entries[start].partition;
        if boundary && index > start {
            ranges.push(start..index);
            start = index;
        }
    }
    ranges
}

/// Where the row context sits in a window relation.
enum WindowAnchor {
    /// The context cannot name a row at all: `OFFSET` and relative `WINDOW` need one.
    Unknown,
    /// The row is identified but the relation does not contain it.
    Absent,
    /// The row's position in the sorted relation.
    At(usize),
}

/// Position of the current row in the sorted relation, identified by `MATCHBY` columns or by the
/// whole relation row.
fn current_entry(
    ev: &Evaluator<'_>,
    relation: &TableValue,
    clause: &WindowClause,
    entries: &[RowEntry],
    ctx: &mut Context,
) -> Result<WindowAnchor, EvalError> {
    if ctx.rows.is_empty() {
        return Ok(WindowAnchor::Unknown);
    }
    let mut needle: Vec<Scalar> = Vec::new();
    if clause.match_by.is_empty() {
        if ctx.rows.is_empty() {
            return Ok(WindowAnchor::Unknown);
        }
        if let Some(lineage) = relation.lineage {
            let has_lineage_frame = ctx.rows.iter().any(|frame| frame.lineage == Some(lineage));
            let has_identity_frame = relation.columns.iter().enumerate().any(|(position, _)| {
                column_model_identity(ev, relation, position)
                    .is_some_and(|(table, column)| ctx.rows.iter().any(|frame| frame.get_in(table, column).is_some()))
            });
            if !has_lineage_frame && !has_identity_frame {
                return Ok(WindowAnchor::Unknown);
            }
        }
        // Resolve each relation column through its model identity, including mixed-table frames
        // that have no single lineage. Unidentified computed columns fall back to the innermost
        // frame (or the innermost frame of the relation's lineage).
        for (position, column) in relation.columns.iter().enumerate() {
            let identity = column_model_identity(ev, relation, position)
                .or_else(|| relation.lineage.and_then(|lineage| ev.model().column_index(lineage, &column.name).map(|column| (lineage, column))));
            let value = if let Some((table, model_column)) = identity {
                ctx.rows.iter().rev().find_map(|frame| frame.get_in(table, model_column)).cloned()
            } else {
                let frame = match relation.lineage {
                    Some(lineage) => ctx.rows.iter().rev().find(|frame| frame.lineage == Some(lineage)),
                    None => ctx.rows.last(),
                };
                frame.and_then(|frame| frame.get_name(&column.name))
            };
            let Some(value) = value else {
                return Err(EvalError::new("window function could not identify the current row; add a MATCHBY clause"));
            };
            needle.push(value);
        }
    } else {
        for (table, column) in &clause.match_by {
            needle.push(ev.eval(&BoundExpr::Column { table: *table, column: *column }, ctx)?);
        }
    }

    // A key that is unique only across partitions still names one row inside the current
    // partition. Without this check `OFFSET`/relative `WINDOW` anchor on the first partition's
    // match, even when the current row belongs to another partition.
    let current_partition = if clause.partitions.is_empty() {
        None
    } else {
        let mut partition = Vec::with_capacity(clause.partitions.len());
        for (table, column) in &clause.partitions {
            partition.push(ScalarKey::from(&ev.eval(&BoundExpr::Column { table: *table, column: *column }, ctx)?));
        }
        Some(partition)
    };
    let in_partition = |entry: &RowEntry| current_partition.as_ref().is_none_or(|partition| same_partition(&entry.partition, partition));

    if clause.match_by.is_empty() {
        // UNION keeps a short row; comparing only the shared prefix would let `[1]` match the
        // current `[1, 10]`. Normalize missing cells to BLANK across the relation's width.
        let matches = |row: &[Scalar]| {
            let width = row.len().max(needle.len());
            (0..width).all(|index| same_window_member(row.get(index).unwrap_or(&Scalar::Blank), needle.get(index).unwrap_or(&Scalar::Blank)))
        };
        return Ok(entries.iter().position(|entry| in_partition(entry) && matches(&entry.row)).map_or(WindowAnchor::Absent, WindowAnchor::At));
    }
    let positions: Vec<usize> =
        clause.match_by.iter().map(|(table, column)| relation_position(ev, relation, *table, *column)).collect::<Result<_, _>>()?;
    Ok(entries
        .iter()
        .position(|entry| {
            in_partition(entry)
                && needle
                    .iter()
                    .enumerate()
                    .all(|(needle_index, value)| entry.row.get(positions[needle_index]).is_some_and(|candidate| same_window_member(candidate, value)))
        })
        .map_or(WindowAnchor::Absent, WindowAnchor::At))
}

fn same_window_member(left: &Scalar, right: &Scalar) -> bool {
    folded_key(&ScalarKey::from(left)) == folded_key(&ScalarKey::from(right))
}

fn relation_position(ev: &Evaluator<'_>, relation: &TableValue, table: usize, column: usize) -> Result<usize, EvalError> {
    // A relation can be a projection (`ALL(Sales[Region])`) that keeps the lineage but holds fewer
    // columns, so the model index is not a position: resolve by name, always.
    let name = ev
        .model()
        .tables
        .get(table)
        .and_then(|model_table| model_table.columns.get(column))
        .map(|column| column.name.as_str())
        .ok_or_else(|| EvalError::new("window column is out of range"))?;
    relation.column_index(name).ok_or_else(|| EvalError::new("window column is not part of the relation"))
}

// ---------------------------------------------------------------------------------------------
// LOOKUP / LOOKUPVALUE / LOOKUPWITHTOTALS
// ---------------------------------------------------------------------------------------------

fn lookup_value(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    if args.len() < 3 {
        return Err(EvalError::new("LOOKUPVALUE needs a result column and at least one search pair"));
    }
    let (result_table, result_column) = column_ref(&args[0], "LOOKUPVALUE result")?;
    let has_alternate = (args.len() - 1) % 2 == 1;
    let pair_end = if has_alternate { args.len() - 1 } else { args.len() };
    let mut pairs: Vec<(usize, Scalar)> = Vec::new();
    let mut index = 1;
    while index < pair_end {
        let (table, column) = column_ref(&args[index], "LOOKUPVALUE search column")?;
        if table != result_table {
            return Err(EvalError::new("LOOKUPVALUE search columns must belong to the result column's table"));
        }
        pairs.push((column, ev.eval(&args[index + 1], ctx)?));
        index += 2;
    }
    if pairs.is_empty() {
        return Err(EvalError::new("LOOKUPVALUE needs at least one search pair"));
    }

    let source = ev.table(result_table, &FilterContext::default());
    let mut found: Option<Scalar> = None;
    for row in &source.rows {
        let matches = pairs.iter().all(|(column, needle)| row.get(*column).is_some_and(|value| values_equal(value, needle)));
        if !matches {
            continue;
        }
        let value = row.get(result_column).cloned().unwrap_or(Scalar::Blank);
        match &found {
            Some(previous) if !previous.strict_eq(&value) => {
                return match alternate(args, has_alternate, ev, ctx) {
                    Some(value) => value,
                    None => Err(EvalError::new("LOOKUPVALUE found multiple different values; use an alternate result")),
                };
            }
            Some(_) => {}
            None => found = Some(value),
        }
    }
    match found {
        Some(value) => Ok(value),
        None => alternate(args, has_alternate, ev, ctx).unwrap_or(Ok(Scalar::Blank)),
    }
}

fn alternate(args: &[BoundExpr], has_alternate: bool, ev: &Evaluator<'_>, ctx: &mut Context) -> Option<Result<Scalar, EvalError>> {
    if has_alternate { args.last().map(|expr| ev.eval(expr, ctx)) } else { None }
}

fn lookup(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context, totals: bool) -> Result<Scalar, EvalError> {
    let name = if totals { "LOOKUPWITHTOTALS" } else { "LOOKUP" };
    if args.len() < 3 {
        return Err(EvalError::new(format!("{name} needs an expression and at least one search pair")));
    }
    let has_behavior = args.len().is_multiple_of(2);
    let pair_end = if has_behavior { args.len() - 1 } else { args.len() };
    let mut pairs: Vec<(usize, usize, Scalar)> = Vec::new();
    let mut index = 1;
    while index < pair_end {
        let (table, column) = column_ref(&args[index], &format!("{name} search column"))?;
        pairs.push((table, column, ev.eval(&args[index + 1], ctx)?));
        index += 2;
    }
    if pairs.is_empty() {
        return Err(EvalError::new(format!("{name} needs at least one search pair")));
    }
    let search_table = pairs[0].0;
    if pairs.iter().any(|(table, _, _)| *table != search_table) {
        return Err(EvalError::new(format!("{name} search columns must belong to one table")));
    }
    if has_behavior {
        let behavior = match args.last() {
            Some(BoundExpr::Keyword(word)) => word.clone(),
            Some(expr) => ev.eval(expr, ctx)?.to_text(),
            None => String::new(),
        };
        if !behavior.eq_ignore_ascii_case("EXPLICIT") && !behavior.eq_ignore_ascii_case("INFERRED") && !behavior.eq_ignore_ascii_case("DEFAULT") {
            return Err(EvalError::new("LOOKUP associated-columns behavior must be EXPLICIT or INFERRED"));
        }
        // INFERRED fills functionally determined axis columns; without a visual shape the
        // evaluator cannot infer additional columns, so EXPLICIT is the bounded behaviour.
    }

    // The search happens in the surviving filter context: a row another filter excludes cannot
    // supply the value. Filters on the searched columns themselves are replaced by the search
    // coordinates, so they must be removed before selecting rows (including tuple constraints).
    // LOOKUPWITHTOTALS deliberately starts from the unfiltered table.
    let mut surviving = if totals { FilterContext::default() } else { ctx.filters.clone() };
    for (_, column, _) in &pairs {
        surviving.remove_column(search_table, *column)?;
    }
    let source = ev.table(search_table, &surviving);
    let matches: Vec<usize> = source
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| pairs.iter().all(|(_, column, needle)| row.get(*column).is_some_and(|value| values_equal(value, needle))))
        .map(|(index, _)| index)
        .collect();
    let Some(&first_match) = matches.first() else {
        return Err(EvalError::new(format!("{name} did not match any row")));
    };
    let matched_rows: Vec<&Vec<Scalar>> = matches.iter().filter_map(|index| source.rows.get(*index)).collect();

    let mut filters = surviving;
    for (_, column, value) in &pairs {
        filters.set(search_table, *column, [ScalarKey::from(value)]);
    }

    // A result column needs a single row; an aggregate/measure is evaluated with the search
    // filters only, so its argument rows may be many (LOOKUP maps visual coordinates, not rows).
    match &args[0] {
        BoundExpr::Column { table, column } if *table != search_table => related_lookup(ev, search_table, &matched_rows, *table, *column, &filters),
        BoundExpr::Column { .. } if matches.len() > 1 => Err(EvalError::new(format!("{name} result column matches more than one row"))),
        BoundExpr::Column { column, .. } => Ok(source.rows.get(first_match).and_then(|row| row.get(*column)).cloned().unwrap_or(Scalar::Blank)),
        expression => eval_lookup_expression(ev, expression, ctx, search_table, filters),
    }
}

/// Evaluates a LOOKUP result expression under the search cells without letting a retained row
/// frame for the search table transition over those cells. Caller state is restored on every
/// outcome.
fn eval_lookup_expression(
    ev: &Evaluator<'_>,
    expr: &BoundExpr,
    ctx: &mut Context,
    search_table: usize,
    filters: FilterContext,
) -> Result<Scalar, EvalError> {
    let saved_filters = std::mem::replace(&mut ctx.filters, filters);
    let saved_rows = std::mem::take(&mut ctx.rows);
    ctx.rows = saved_rows.iter().filter_map(|frame| remove_table_coordinates(frame, search_table)).collect();
    let result = ev.eval(expr, ctx);
    ctx.rows = saved_rows;
    ctx.filters = saved_filters;
    result
}

/// Removes one table's coordinates from a frame while preserving unrelated coordinates in a
/// mixed-table frame. A frame left empty is dropped.
fn remove_table_coordinates(frame: &RowFrame, table: usize) -> Option<RowFrame> {
    let width = frame.values.len().min(frame.names.len()).min(frame.model_columns.len()).min(frame.model_tables.len());
    let keep: Vec<usize> = (0..width).filter(|&index| frame.model_tables.get(index) != Some(&Some(table))).collect();
    if keep.len() == width
        && width == frame.values.len()
        && width == frame.names.len()
        && width == frame.model_columns.len()
        && width == frame.model_tables.len()
    {
        return Some(frame.clone());
    }
    if keep.is_empty() {
        return None;
    }
    let mut filtered = frame.clone();
    filtered.names = keep.iter().map(|&index| frame.names[index].clone()).collect();
    filtered.values = keep.iter().map(|&index| frame.values[index].clone()).collect();
    filtered.model_columns = keep.iter().map(|&index| frame.model_columns[index]).collect();
    filtered.model_tables = keep.iter().map(|&index| frame.model_tables[index]).collect();
    if filtered.lineage == Some(table) {
        filtered.lineage = None;
    }
    filtered.model_index = None;
    Some(filtered)
}

/// Evaluates a result column that lives in a table related to the search table, using the same
/// active-relationship rules as `RELATED`.
fn related_lookup(
    ev: &Evaluator<'_>,
    search_table: usize,
    rows: &[&Vec<Scalar>],
    target_table: usize,
    target_column: usize,
    filters: &FilterContext,
) -> Result<Scalar, EvalError> {
    let model = ev.model();
    let mut found: Option<(usize, Scalar)> = None;
    let mut saw_relationship = false;
    for relationship in &model.relationships {
        if relationship.inactive {
            continue;
        }
        let from = model.table_index(&relationship.from_table);
        let to = model.table_index(&relationship.to_table);
        let (key_column, other, other_column) = if from == Some(search_table) && to == Some(target_table) {
            (&relationship.from_column, target_table, &relationship.to_column)
        } else if relationship.bidirectional && to == Some(search_table) && from == Some(target_table) {
            (&relationship.to_column, target_table, &relationship.from_column)
        } else {
            continue;
        };
        let Some(key_index) = model.column_index(search_table, key_column) else {
            continue;
        };
        let Some(other_key) = model.column_index(other, other_column) else {
            continue;
        };
        saw_relationship = true;
        let related = ev.table(other, filters);
        for row in rows {
            let Some(key) = row.get(key_index) else { continue };
            for (candidate_index, candidate) in related.rows.iter().enumerate() {
                if !candidate.get(other_key).is_some_and(|value| value.strict_eq(key)) {
                    continue;
                }
                let value = candidate.get(target_column).cloned().ok_or_else(|| EvalError::new("lookup result column is out of range"))?;
                // Several search rows may identify the same target cell; distinct target cells
                // are ambiguous even when they hold equal values.
                let target_row = related.model_index(candidate_index).unwrap_or(candidate_index);
                match &found {
                    Some((previous_row, _)) if *previous_row != target_row => {
                        return Err(EvalError::new("LOOKUP result column matches more than one related row"));
                    }
                    Some(_) => {}
                    None => found = Some((target_row, value)),
                }
            }
        }
    }
    if !saw_relationship {
        return Err(EvalError::new("LOOKUP result column needs an active relationship to the search table"));
    }
    found.map(|(_, value)| value).ok_or_else(|| EvalError::new("LOOKUP result column did not match a related row"))
}

fn values_equal(left: &Scalar, right: &Scalar) -> bool {
    if left.is_blank() || right.is_blank() {
        return left.is_blank() && right.is_blank();
    }
    left.strict_eq(right) || matches!(left.compare(right), Some(Ordering::Equal))
}

// ---------------------------------------------------------------------------------------------
// Apply/cluster forms
// ---------------------------------------------------------------------------------------------

fn apply_wrapper(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let expression = args.first().ok_or_else(|| EvalError::new(format!("{name} needs a table expression")))?;
    // These wrappers only change how the table participates in the filter context of the
    // enclosing GROUPCROSSAPPLY; the table rows themselves are unchanged.
    support_eval_table(ev, expression, ctx)
}

fn depend_on(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    if args.len() < 2 {
        return Err(EvalError::new("DEPENDON needs a table expression and at least one column"));
    }
    let table = support_eval_table(ev, &args[0], ctx)?;
    let mut needle = Vec::with_capacity(args.len() - 1);
    for arg in &args[1..] {
        needle.push(ev.eval(arg, ctx)?);
    }
    let width = needle.len();
    if table.columns.len() < width {
        return Err(EvalError::new("DEPENDON needs the table to start with the listed outer columns"));
    }
    let mut rows = Vec::new();
    for row in &table.rows {
        let matches = needle.iter().enumerate().all(|(index, value)| row.get(index).is_some_and(|candidate| candidate.strict_eq(value)));
        if matches {
            rows.push(row[width..].to_vec());
        }
    }
    Ok(TableValue::new(table.columns[width..].to_vec(), rows).with_lineage_if(table.lineage))
}

/// Whether a filter-table argument may be installed as a filter. `NONFILTER` keeps its table out
/// of the filter context permanently, so a `NONFILTER(FILTER(Sales, …))` argument contributes no
/// keys even though its table carries lineage.
fn installs_filter(expr: &BoundExpr) -> bool {
    !matches!(expr, BoundExpr::Call { spec, .. } if spec.name.eq_ignore_ascii_case("NONFILTER"))
}

fn is_allselected_apply(expr: &BoundExpr) -> bool {
    matches!(expr, BoundExpr::Call { spec, .. } if spec.name.eq_ignore_ascii_case("ALLSELECTEDAPPLY"))
}

fn hidden_filters_for(ev: &Evaluator<'_>, tables: &[TableValue]) -> FilterContext {
    let applied = applied_filter_keys(ev, tables);
    let mut hidden = FilterContext::default();
    install_applied_filters(&mut hidden, applied);
    hidden
}

/// Splits a `GROUPCROSSAPPLY`/`FILTERCLUSTER` argument list into group-by columns, filter tables,
/// and the optional separator/scan tail.
struct ApplyArgs<'a> {
    groups: Vec<(usize, usize)>,
    filters: Vec<&'a BoundExpr>,
    separator: Option<usize>,
}

fn split_apply_args<'a>(args: &'a [BoundExpr]) -> Result<ApplyArgs<'a>, EvalError> {
    let mut index = 0;
    let mut groups = Vec::new();
    while let Some(BoundExpr::Column { table, column }) = args.get(index) {
        groups.push((*table, *column));
        index += 1;
    }
    if groups.is_empty() {
        return Err(EvalError::new("the apply function needs at least one group-by column"));
    }
    let mut filters = Vec::new();
    let mut separator = None;
    while index < args.len() {
        if matches!(args[index], BoundExpr::Literal(Literal::String(_))) {
            separator = Some(index);
            break;
        }
        filters.push(&args[index]);
        index += 1;
    }
    Ok(ApplyArgs { groups, filters, separator })
}

fn group_cross_apply(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context, table_mode: bool) -> Result<TableValue, EvalError> {
    let name = if table_mode { "GROUPCROSSAPPLYTABLE" } else { "GROUPCROSSAPPLY" };
    let split = split_apply_args(args)?;
    let group_table = split.groups[0].0;
    if split.groups.iter().any(|(table, _)| *table != group_table) {
        return Err(EvalError::new(format!("{name} group-by columns must belong to one table")));
    }
    let mut filter_tables = Vec::with_capacity(split.filters.len());
    let mut hidden_tables = Vec::new();
    for expr in split.filters.iter().filter(|expr| installs_filter(expr)) {
        let table = support_eval_table(ev, expr, ctx)?;
        if is_allselected_apply(expr) {
            hidden_tables.push(table);
        } else {
            filter_tables.push(table);
        }
    }

    // Tail: either name/expression pairs (GROUPCROSSAPPLY) or a separator followed by table
    // expressions (GROUPCROSSAPPLYTABLE).
    let mut expressions: Vec<(String, BoundExpr)> = Vec::new();
    let mut scans: Vec<BoundExpr> = Vec::new();
    if table_mode {
        let mut index = split.separator.ok_or_else(|| EvalError::new(format!("{name} needs a separator before its table expressions")))?;
        while index < args.len() {
            let BoundExpr::Literal(Literal::String(_)) = &args[index] else {
                return Err(EvalError::new(format!("{name} needs string separators before its table expressions")));
            };
            let expression = args.get(index + 1).ok_or_else(|| EvalError::new(format!("{name} needs a table expression after each separator")))?;
            scans.push(expression.clone());
            index += 2;
        }
        if scans.is_empty() {
            return Err(EvalError::new(format!("{name} needs at least one table expression")));
        }
    } else if let Some(mut index) = split.separator {
        while index < args.len() {
            let BoundExpr::Literal(Literal::String(column_name)) = &args[index] else {
                return Err(EvalError::new(format!("{name} needs string column names")));
            };
            let expression = args.get(index + 1).ok_or_else(|| EvalError::new(format!("{name} needs an expression for `{column_name}`")))?;
            expressions.push((column_name.clone(), expression.clone()));
            index += 2;
        }
    }

    let model = ev.model();
    let group_columns: Vec<TableColumn> = split
        .groups
        .iter()
        .map(|(_, column)| {
            model
                .tables
                .get(group_table)
                .and_then(|table| table.columns.get(*column))
                .map(|column| TableColumn { name: column.name.clone() })
                .ok_or_else(|| EvalError::new("group-by column is out of range"))
        })
        .collect::<Result<_, _>>()?;
    let groups = distinct_group_values(ev, group_table, &split.groups)?;
    // The filter tables do not depend on the group, so install their restrictions once and only
    // touch the group-by columns between groups.
    let applied = applied_filter_keys(ev, &filter_tables);
    let mut filters = ctx.filters.clone();
    install_applied_filters(&mut filters, applied);
    let group_bases = group_filter_bases(&filters, &split.groups);
    let previous_hidden = std::mem::replace(&mut ctx.hidden_apply, hidden_filters_for(ev, &hidden_tables));
    let outcome = (|| -> Result<TableValue, EvalError> {
        let mut columns = group_columns;
        let mut scan_columns: Vec<Vec<TableColumn>> = Vec::new();
        let mut rows: Vec<Vec<Scalar>> = Vec::new();
        if groups.is_empty() && table_mode {
            for expression in &scans {
                let table = eval_table_with(ev, expression, ctx, &mut filters)?;
                if scan_columns.len() < scans.len() {
                    scan_columns.push(table.columns.clone());
                }
            }
        }
        for group in &groups {
            // The filter tables are cross-joined first; the group-by filter then intersects with the
            // group's own columns, so `ALL(Sales)` in a filter table cannot undo the grouping and an
            // ALWAYSAPPLY filter that allows no member stays empty.
            apply_group_filters(&mut filters, &split.groups, &group_bases, group);

            if table_mode {
                let mut combinations: Vec<Vec<Scalar>> = vec![Vec::new()];
                for expression in &scans {
                    let table = eval_table_with(ev, expression, ctx, &mut filters)?;
                    // Every scan table is cross-joined into the row, so every scan contributes its
                    // columns to the header (not just the first one).
                    if scan_columns.len() < scans.len() {
                        scan_columns.push(table.columns.clone());
                    }
                    let size = combinations.len().saturating_mul(table.rows.len());
                    if size > MAX_APPLY_ROWS || rows.len().saturating_add(size) > MAX_APPLY_ROWS {
                        return Err(EvalError::new(format!("{name} result is too large")));
                    }
                    let mut next = Vec::with_capacity(size);
                    for prefix in &combinations {
                        for row in &table.rows {
                            let mut combined = prefix.clone();
                            combined.extend(row.clone());
                            next.push(combined);
                        }
                    }
                    combinations = next;
                }
                for combination in combinations {
                    let mut row = group.clone();
                    row.extend(combination);
                    rows.push(row);
                }
            } else {
                let mut values = Vec::with_capacity(expressions.len());
                let mut all_blank = true;
                for (_, expression) in &expressions {
                    let value = eval_with(ev, expression, ctx, &mut filters)?;
                    all_blank &= value.is_blank();
                    values.push(value);
                }
                // Only rows where every supplied expression is blank are dropped; a call without
                // expressions simply lists the groups.
                if !expressions.is_empty() && all_blank {
                    continue;
                }
                let mut row = group.clone();
                row.extend(values);
                rows.push(row);
            }
        }
        if table_mode {
            for group in scan_columns {
                columns.extend(group);
            }
        } else {
            columns.extend(expressions.iter().map(|(name, _)| TableColumn { name: name.clone() }));
        }
        Ok(TableValue::new(columns, rows))
    })();
    ctx.hidden_apply = previous_hidden;
    outcome
}

fn distinct_group_values(ev: &Evaluator<'_>, table: usize, groups: &[(usize, usize)]) -> Result<Vec<Vec<Scalar>>, EvalError> {
    let source = ev.table(table, &FilterContext::default());
    let mut seen = BTreeSet::new();
    let mut values = Vec::new();
    for row in &source.rows {
        let mut group = Vec::with_capacity(groups.len());
        for (_, column) in groups {
            let Some(value) = row.get(*column) else { continue };
            group.push(value.clone());
        }
        if group.len() != groups.len() {
            continue;
        }
        let key: Vec<ScalarKey> = group.iter().map(distinct_key).collect();
        if seen.insert(key) {
            values.push(group);
        }
    }
    Ok(values)
}

fn filter_cluster(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let split = split_apply_args(args)?;
    let separator = split.separator.ok_or_else(|| EvalError::new("FILTERCLUSTER needs a separator between filter tables and table scans"))?;
    if separator + 1 >= args.len() {
        return Err(EvalError::new("FILTERCLUSTER needs at least one table scan after the separator"));
    }
    let group_table = split.groups[0].0;
    if split.groups.iter().any(|(table, _)| *table != group_table) {
        return Err(EvalError::new("FILTERCLUSTER group-by columns must belong to one table"));
    }
    let mut filter_tables = Vec::with_capacity(split.filters.len());
    let mut hidden_tables = Vec::new();
    for expr in split.filters.iter().filter(|expr| installs_filter(expr)) {
        let table = support_eval_table(ev, expr, ctx)?;
        if is_allselected_apply(expr) {
            hidden_tables.push(table);
        } else {
            filter_tables.push(table);
        }
    }
    let scans: Vec<BoundExpr> = args[separator + 1..].to_vec();
    if scans.iter().any(|scan| matches!(scan, BoundExpr::Literal(Literal::String(_)))) {
        return Err(EvalError::new("FILTERCLUSTER accepts table scans only after the separator"));
    }

    let model = ev.model();
    let group_columns: Vec<TableColumn> = split
        .groups
        .iter()
        .map(|(_, column)| {
            model
                .tables
                .get(group_table)
                .and_then(|table| table.columns.get(*column))
                .map(|column| TableColumn { name: column.name.clone() })
                .ok_or_else(|| EvalError::new("group-by column is out of range"))
        })
        .collect::<Result<_, _>>()?;
    let groups = distinct_group_values(ev, group_table, &split.groups)?;
    let applied = applied_filter_keys(ev, &filter_tables);
    let mut filters = ctx.filters.clone();
    install_applied_filters(&mut filters, applied);
    let group_bases = group_filter_bases(&filters, &split.groups);
    let previous_hidden = std::mem::replace(&mut ctx.hidden_apply, hidden_filters_for(ev, &hidden_tables));
    let outcome = (|| -> Result<TableValue, EvalError> {
        let mut columns = group_columns;
        let mut scan_columns: Vec<Vec<TableColumn>> = Vec::new();
        let mut rows = Vec::new();
        if groups.is_empty() {
            for scan in &scans {
                let table = eval_table_with(ev, scan, ctx, &mut filters)?;
                if let Some(first) = scan_columns.first()
                    && *first != table.columns
                {
                    return Err(EvalError::new("FILTERCLUSTER table scans must have the same columns"));
                }
                if scan_columns.len() < scans.len() {
                    scan_columns.push(table.columns.clone());
                }
            }
        }
        for group in &groups {
            apply_group_filters(&mut filters, &split.groups, &group_bases, group);
            let mut combinations: Vec<Vec<Scalar>> = vec![Vec::new()];
            for scan in &scans {
                let table = eval_table_with(ev, scan, ctx, &mut filters)?;
                if let Some(first) = scan_columns.first()
                    && *first != table.columns
                {
                    return Err(EvalError::new("FILTERCLUSTER table scans must have the same columns"));
                }
                if scan_columns.len() < scans.len() {
                    scan_columns.push(table.columns.clone());
                }
                let size = combinations.len().saturating_mul(table.rows.len());
                if size > MAX_APPLY_ROWS || rows.len().saturating_add(size) > MAX_APPLY_ROWS {
                    return Err(EvalError::new("FILTERCLUSTER result is too large"));
                }
                let mut next = Vec::with_capacity(size);
                for prefix in &combinations {
                    for row in &table.rows {
                        let mut combined = prefix.clone();
                        combined.extend(row.clone());
                        next.push(combined);
                    }
                }
                combinations = next;
            }
            for combination in combinations {
                let mut row = group.clone();
                row.extend(combination);
                rows.push(row);
            }
        }
        for group in scan_columns {
            columns.extend(group);
        }
        Ok(TableValue::new(columns, rows))
    })();
    ctx.hidden_apply = previous_hidden;
    outcome
}

/// What the apply filter tables restrict together: per-column key sets (for column-filter
/// consumers and the group intersection) and, for multi-column tables, the row combinations that
/// must survive as a whole.
#[derive(Default)]
struct AppliedFilters {
    columns: Vec<((usize, usize), BTreeSet<ScalarKey>)>,
    tuples: BTreeMap<usize, Vec<RowFilter>>,
}

/// The restrictions every filter table applies together. Tables that restrict the same column are
/// intersected, never replaced: one filter table's empty set must stay empty whichever filter
/// table comes last. A multi-column table is a set of row combinations, not independent column
/// filters: the diagonal rows `(1,1),(2,2)` must not also admit `(1,2)`. Each multi-column table
/// stays a separate restriction, so unrelated tables never materialize a Cartesian product.
fn applied_filter_keys(ev: &Evaluator<'_>, tables: &[TableValue]) -> AppliedFilters {
    let mut combined: BTreeMap<(usize, usize), BTreeSet<ScalarKey>> = BTreeMap::new();
    let mut tuples: BTreeMap<usize, Vec<RowFilter>> = BTreeMap::new();
    for table in tables {
        for (key, keys) in table_filter_keys(ev, table) {
            combined.entry(key).and_modify(|existing| *existing = fold_intersect(existing, &keys)).or_insert(keys);
        }
        let mut by_table: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
        for position in 0..table.columns.len() {
            if let Some((model_table, model_column)) = column_model_identity(ev, table, position) {
                by_table.entry(model_table).or_default().push((position, model_column));
            }
        }
        for (lineage, exposed) in by_table {
            if exposed.len() <= 1 {
                continue;
            }
            let columns: Vec<usize> = exposed.iter().map(|(_, model_column)| *model_column).collect();
            let rows: BTreeSet<Vec<ScalarKey>> = table
                .rows
                .iter()
                .map(|row| {
                    exposed
                        .iter()
                        .map(|(position, _)| row.get(*position).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank))
                        .collect()
                })
                .collect();
            tuples.entry(lineage).or_default().push(RowFilter { columns, rows });
        }
    }
    AppliedFilters { columns: combined.into_iter().collect(), tuples }
}

/// Installs the combined filter tables on a filter context once. Column filters replace the outer
/// ones; tuple restrictions are added alongside any already in context, so a row must match every
/// restriction.
fn install_applied_filters(filters: &mut FilterContext, applied: AppliedFilters) {
    for ((table, column), keys) in applied.columns {
        filters.set(table, column, keys);
    }
    for (table, restrictions) in applied.tuples {
        filters.tuples.entry(table).or_default().extend(restrictions);
    }
}

/// Applies a table expression as a CALCULATE filter: every column of its lineage is restricted to
/// the values present in the table.
fn table_filter_keys(ev: &Evaluator<'_>, table: &TableValue) -> Vec<((usize, usize), BTreeSet<ScalarKey>)> {
    let mut out = Vec::new();
    for position in 0..table.columns.len() {
        let Some((lineage, model_column)) = column_model_identity(ev, table, position) else { continue };
        let keys: BTreeSet<ScalarKey> = table.rows.iter().filter_map(|row| row.get(position)).map(ScalarKey::from).collect();
        out.push(((lineage, model_column), keys));
    }
    out
}

/// The filter on each group-by column before any group's key is applied.
fn group_filter_bases(filters: &FilterContext, groups: &[(usize, usize)]) -> Vec<Option<BTreeSet<ScalarKey>>> {
    groups.iter().map(|(table, column)| filters.filters.get(&(*table, *column)).cloned()).collect()
}

/// Restricts each group-by column to the group's value. A filter table that already restricts the
/// column (ALWAYSAPPLY's empty filter, ALL(Sales)) intersects with the group instead of being
/// replaced, so an empty filter stays empty; the group's key set stays local to the iteration.
fn apply_group_filters(filters: &mut FilterContext, groups: &[(usize, usize)], bases: &[Option<BTreeSet<ScalarKey>>], values: &[Scalar]) {
    for (index, ((table, column), value)) in groups.iter().zip(values).enumerate() {
        let key = ScalarKey::from(value);
        let keys = match bases.get(index).and_then(Option::as_ref) {
            Some(existing) if existing.is_empty() => BTreeSet::new(),
            Some(existing) if existing.contains(&key) => BTreeSet::from([key]),
            Some(existing) => {
                let wanted = folded_key(&key);
                existing.iter().find(|allowed| folded_key(allowed) == wanted).map(|allowed| BTreeSet::from([allowed.clone()])).unwrap_or_default()
            }
            None => BTreeSet::from([key]),
        };
        filters.set(*table, *column, keys);
    }
}

fn eval_with(ev: &Evaluator<'_>, expr: &BoundExpr, ctx: &mut Context, filters: &mut FilterContext) -> Result<Scalar, EvalError> {
    let saved = std::mem::replace(&mut ctx.filters, std::mem::take(filters));
    let result = ev.eval(expr, ctx);
    *filters = std::mem::replace(&mut ctx.filters, saved);
    result
}

fn eval_table_with(ev: &Evaluator<'_>, expr: &BoundExpr, ctx: &mut Context, filters: &mut FilterContext) -> Result<TableValue, EvalError> {
    let saved = std::mem::replace(&mut ctx.filters, std::mem::take(filters));
    let result = support_eval_table(ev, expr, ctx);
    *filters = std::mem::replace(&mut ctx.filters, saved);
    result
}

fn whole_number(value: Scalar, context: &str) -> Result<i64, EvalError> {
    let number = value.to_number().ok_or_else(|| EvalError::new(format!("{context} must be numeric")))?;
    if !number.is_finite() {
        return Err(EvalError::new(format!("{context} must be a finite number")));
    }
    let truncated = number.trunc();
    if (number - truncated).abs() > 1e-9 {
        return Err(EvalError::new(format!("{context} must be a whole number")));
    }
    Ok(truncated as i64)
}
