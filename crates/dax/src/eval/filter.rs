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
use std::collections::BTreeSet;

use crate::ast::Literal;

use super::support::{eval_table as support_eval_table, frame_for, total_order};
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
struct OrderKey {
    expr: BoundExpr,
    desc: bool,
}

#[derive(Clone)]
struct WindowClause {
    order: Vec<OrderKey>,
    /// Relation column positions used as ascending keys when `ORDERBY` is omitted.
    default_order: Vec<usize>,
    partitions: Vec<(usize, usize)>,
    match_by: Vec<(usize, usize)>,
    blanks: BlankPlacement,
}

impl Default for WindowClause {
    fn default() -> Self {
        WindowClause { order: Vec::new(), default_order: Vec::new(), partitions: Vec::new(), match_by: Vec::new(), blanks: BlankPlacement::Default }
    }
}

/// One relation row with the values used for partitioning and ordering.
struct RowEntry {
    row: Vec<Scalar>,
    partition: Vec<ScalarKey>,
    order: Vec<Scalar>,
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
    if position != 0 {
        for range in ranges {
            let length = (range.end - range.start) as i64;
            let index = if position > 0 { position - 1 } else { length.saturating_add(position) };
            if index >= 0 && index < length {
                rows.push(entries[range.start + index as usize].row.clone());
            }
        }
    }
    Ok(TableValue::new(relation.columns, rows).with_lineage_if(relation.lineage).with_column_lineage_if(relation.column_lineage))
}

fn offset_table(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let first = args.first().ok_or_else(|| EvalError::new("OFFSET needs a delta"))?;
    let delta = whole_number(ev.eval(first, ctx)?, "OFFSET delta")?;
    let (relation, clause) = relation_and_clause(ev, args, 1, ctx)?;
    let entries = sorted_entries(ev, &relation, &clause, ctx)?;
    let Some(found) = current_entry(ev, &relation, &clause, &entries, ctx)? else {
        return Err(EvalError::new("OFFSET needs a row context that identifies the current row"));
    };
    let ranges = partition_ranges(&entries);
    let range = ranges
        .into_iter()
        .find(|range| found >= range.start && found < range.end)
        .ok_or_else(|| EvalError::new("OFFSET could not identify the current partition"))?;
    let length = (range.end - range.start) as i64;
    let index = (found - range.start) as i64;
    let index = index.saturating_add(delta);
    let rows = if index >= 0 && index < length { vec![entries[range.start + index as usize].row.clone()] } else { Vec::new() };
    Ok(TableValue::new(relation.columns, rows).with_lineage_if(relation.lineage).with_column_lineage_if(relation.column_lineage))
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
    let is_boundary_word = |expr: &BoundExpr| match expr {
        BoundExpr::Keyword(word) => word.eq_ignore_ascii_case("ABS") || word.eq_ignore_ascii_case("REL"),
        BoundExpr::Literal(Literal::String(word)) => word.eq_ignore_ascii_case("ABS") || word.eq_ignore_ascii_case("REL"),
        _ => false,
    };
    let typed = args.len() >= 3 && (args.get(1).is_some_and(is_boundary_word) || !args.get(2).is_some_and(is_relation));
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
    let anchored = if relative { current_entry(ev, &relation, &clause, &entries, ctx)? } else { None };
    if relative && anchored.is_none() {
        return Err(EvalError::new("WINDOW with REL boundaries needs a row context that identifies the current row"));
    }

    let mut rows = Vec::new();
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
            rows.push(entry.row.clone());
        }
    }
    Ok(TableValue::new(relation.columns, rows).with_lineage_if(relation.lineage).with_column_lineage_if(relation.column_lineage))
}

/// Ceiling for the cross-joined scan rows of `GROUPCROSSAPPLYTABLE`/`FILTERCLUSTER`, the same one
/// the other row-generating table functions use: an input-derived product must not exhaust memory.
const MAX_APPLY_ROWS: usize = 1_000_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoundaryType {
    Abs,
    Rel,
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
        None => default_relation(ev, &clause, ctx)?,
    };
    if clause.order.is_empty() {
        clause.default_order = default_order_positions(ev, &relation, &clause.partitions);
    }
    Ok((relation, clause))
}

fn blank_placement(word: &str) -> Result<Option<BlankPlacement>, EvalError> {
    if word.eq_ignore_ascii_case("FIRST") {
        Ok(Some(BlankPlacement::First))
    } else if word.eq_ignore_ascii_case("LAST") {
        Ok(Some(BlankPlacement::Last))
    } else if word.eq_ignore_ascii_case("DEFAULT") || word.eq_ignore_ascii_case("KEEP") {
        Ok(Some(BlankPlacement::Default))
    } else if word.eq_ignore_ascii_case("NONE") {
        Ok(None)
    } else if word.eq_ignore_ascii_case("LOWESTPARENT") || word.eq_ignore_ascii_case("HIGHESTPARENT") {
        Err(EvalError::new(format!("reset mode `{word}` needs a visual parent hierarchy that is not available")))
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
                keys.push(OrderKey { expr: key, desc });
                index += 2;
            }
            None => {
                keys.push(OrderKey { expr: key, desc: false });
                index += 1;
            }
        }
    }
    Ok(keys)
}

fn direction_of(expr: &BoundExpr) -> Option<bool> {
    match expr {
        BoundExpr::Keyword(word) | BoundExpr::Literal(Literal::String(word)) => {
            if word.eq_ignore_ascii_case("ASC") {
                Some(false)
            } else if word.eq_ignore_ascii_case("DESC") {
                Some(true)
            } else {
                None
            }
        }
        // The documented alternatives: 1/TRUE mean ascending, 0/FALSE mean descending.
        BoundExpr::Literal(Literal::Integer(1)) | BoundExpr::Literal(Literal::Boolean(true)) => Some(false),
        BoundExpr::Literal(Literal::Integer(0)) | BoundExpr::Literal(Literal::Boolean(false)) => Some(true),
        BoundExpr::Literal(Literal::Decimal(value)) if *value == 1.0 => Some(false),
        BoundExpr::Literal(Literal::Decimal(value)) if *value == 0.0 => Some(true),
        _ => None,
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
/// its relation. `ALLSELECTED` keeps the outer filter context this evaluator has, so the caller's
/// filters are retained the same way the explicit `ALLSELECTED` path keeps them.
fn default_relation(ev: &Evaluator<'_>, clause: &WindowClause, ctx: &Context) -> Result<TableValue, EvalError> {
    let mut columns: Vec<(usize, usize)> = Vec::new();
    let mut seen_columns = BTreeSet::new();
    for key in &clause.order {
        let column = column_ref(&key.expr, "an ORDERBY expression without a relation")?;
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
    let source = ev.table(table, &ctx.filters);
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for row in &source.rows {
        let projected: Vec<Scalar> = selected.iter().filter_map(|column| row.get(*column).cloned()).collect();
        if projected.len() != selected.len() {
            continue;
        }
        let key: Vec<ScalarKey> = projected.iter().map(crate::value::distinct_key).collect();
        if seen.insert(key) {
            rows.push(projected);
        }
    }
    Ok(TableValue::new(names, rows).with_lineage(table))
}

/// Relation column positions used as ascending sort keys when `ORDERBY` is omitted: every
/// relation column outside `PARTITIONBY`. A relation can be a projection, so partition columns
/// are matched to the relation by column name.
fn default_order_positions(ev: &Evaluator<'_>, relation: &TableValue, partitions: &[(usize, usize)]) -> Vec<usize> {
    let mut excluded = BTreeSet::new();
    if let Some(lineage) = relation.lineage {
        let model = ev.model();
        for (table, column) in partitions {
            if *table != lineage {
                continue;
            }
            let Some(name) = model.tables.get(*table).and_then(|model_table| model_table.columns.get(*column)).map(|column| column.name.as_str())
            else {
                continue;
            };
            if let Some(position) = relation.column_index(name) {
                excluded.insert(position);
            }
        }
    }
    (0..relation.columns.len()).filter(|position| !excluded.contains(position)).collect()
}

fn sorted_entries(ev: &Evaluator<'_>, relation: &TableValue, clause: &WindowClause, ctx: &mut Context) -> Result<Vec<RowEntry>, EvalError> {
    let split = partition_values(clause, ctx);
    let mut entries = Vec::with_capacity(relation.rows.len());
    for row in &relation.rows {
        ctx.rows.push(frame_for(ev, relation, row));
        let computed = (|| -> Result<(Vec<ScalarKey>, Vec<Scalar>), EvalError> {
            let mut partition = Vec::with_capacity(clause.partitions.len());
            for (table, column) in &clause.partitions {
                let value = ev.eval(&BoundExpr::Column { table: *table, column: *column }, ctx)?;
                partition.push(crate::value::folded_key(&ScalarKey::from(&value)));
            }
            let mut order = Vec::with_capacity(clause.order.len().max(clause.default_order.len()));
            for key in &clause.order {
                order.push(ev.eval(&key.expr, ctx)?);
            }
            if clause.order.is_empty() {
                for position in &clause.default_order {
                    order.push(row.get(*position).cloned().unwrap_or(Scalar::Blank));
                }
            }
            Ok((partition, order))
        })();
        ctx.rows.pop();
        let (partition, order) = computed?;
        // An outer single value on a PARTITIONBY column pins that column; the documented engine
        // returns the union of partitions only for the columns without an outer value. Both the
        // stored keys and the pins are folded, so text case and numeric variants share one logical
        // partition.
        if let Some(split) = &split
            && split.iter().zip(&partition).any(|(pinned, value)| pinned.as_ref().is_some_and(|pinned| pinned != value))
        {
            continue;
        }
        entries.push(RowEntry { row: row.clone(), partition, order });
    }
    entries.sort_by(|left, right| left.partition.cmp(&right.partition).then_with(|| compare_orders(&left.order, &right.order, clause)));
    Ok(entries)
}

/// The partition columns the outer filter context pins to one value, aligned with
/// `clause.partitions`. A column without a single outer value is `None` and keeps every partition
/// it splits.
fn partition_values(clause: &WindowClause, ctx: &Context) -> Option<Vec<Option<ScalarKey>>> {
    if clause.partitions.is_empty() {
        return None;
    }
    let mut values = Vec::with_capacity(clause.partitions.len());
    for (table, column) in &clause.partitions {
        match ctx.filters.filters.get(&(*table, *column)) {
            Some(keys) if keys.len() == 1 => values.push(Some(crate::value::folded_key(keys.iter().next()?))),
            _ => values.push(None),
        }
    }
    Some(values)
}

fn compare_orders(left: &[Scalar], right: &[Scalar], clause: &WindowClause) -> Ordering {
    let key_count = if clause.order.is_empty() { left.len().min(right.len()) } else { clause.order.len() };
    for index in 0..key_count {
        let desc = clause.order.get(index).is_some_and(|key| key.desc);
        let ordering = compare_window_values(left.get(index), right.get(index), desc, clause.blanks);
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
                    _ => value.to_number().is_none_or(|number| number >= 0.0),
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

/// The current row's value for a model column, from the innermost matching row frame or a
/// single-value filter.
fn current_column(table: usize, column: usize, ctx: &Context) -> Option<Scalar> {
    if let Some(frame) = ctx.rows.iter().rev().find(|frame| frame.lineage == Some(table)) {
        return frame.get(column).cloned();
    }
    let keys = ctx.filters.filters.get(&(table, column))?;
    (keys.len() == 1).then(|| keys.iter().next().map(ScalarKey::to_scalar)).flatten()
}

/// Position of the current row in the sorted relation, identified by `MATCHBY` columns or by the
/// whole relation row.
fn current_entry(
    ev: &Evaluator<'_>,
    relation: &TableValue,
    clause: &WindowClause,
    entries: &[RowEntry],
    ctx: &mut Context,
) -> Result<Option<usize>, EvalError> {
    if ctx.rows.is_empty() && clause.match_by.is_empty() {
        return Ok(None);
    }
    let mut needle: Vec<Scalar> = Vec::new();
    if clause.match_by.is_empty() {
        // The relation's own row is the innermost frame of the relation's table; a frame from an
        // outer iterator (e.g. `Products` around a window over `Sales`) resolves model column
        // indexes against the wrong table. Relations without lineage can only use the innermost.
        let frame = match relation.lineage {
            Some(lineage) => ctx.rows.iter().rev().find(|frame| frame.lineage == Some(lineage)),
            None => ctx.rows.last(),
        };
        let Some(frame) = frame else { return Ok(None) };
        for column in &relation.columns {
            let value = if let Some(lineage) = relation.lineage
                && frame.lineage == Some(lineage)
                && let Some(model_column) = ev.model().column_index(lineage, &column.name)
            {
                frame.get(model_column).cloned()
            } else {
                frame.get_name(&column.name)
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

    let partition_needle: Vec<Option<Scalar>> = clause.partitions.iter().map(|(table, column)| current_column(*table, *column, ctx)).collect();
    let in_partition = |entry: &RowEntry| {
        partition_needle.iter().enumerate().all(|(index, expected)| match expected {
            Some(value) => entry.partition.get(index).is_some_and(|key| *key == crate::value::folded_key(&ScalarKey::from(value))),
            None => true,
        })
    };
    if clause.match_by.is_empty() {
        return Ok(entries
            .iter()
            .position(|entry| in_partition(entry) && entry.row.iter().zip(&needle).all(|(value, needle)| values_equal(value, needle))));
    }
    let positions: Vec<usize> =
        clause.match_by.iter().map(|(table, column)| relation_position(ev, relation, *table, *column)).collect::<Result<_, _>>()?;
    Ok(entries.iter().position(|entry| {
        in_partition(entry)
            && needle
                .iter()
                .enumerate()
                .all(|(needle_index, value)| entry.row.get(positions[needle_index]).is_some_and(|candidate| values_equal(candidate, value)))
    }))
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

/// One search pair of `LOOKUPVALUE`. A column outside the result table is resolved through an
/// active relationship from each candidate result row.
struct LookupValuePair {
    column: usize,
    needle: Scalar,
    related: Option<RelatedSearch>,
}

struct RelatedSearch {
    table: usize,
    row_key: usize,
    search_key: usize,
    rows: Vec<Vec<Scalar>>,
}

fn lookup_value(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    if args.len() < 3 {
        return Err(EvalError::new("LOOKUPVALUE needs a result column and at least one search pair"));
    }
    let (result_table, result_column) = column_ref(&args[0], "LOOKUPVALUE result")?;
    let has_alternate = (args.len() - 1) % 2 == 1;
    let pair_end = if has_alternate { args.len() - 1 } else { args.len() };
    let mut pairs: Vec<LookupValuePair> = Vec::new();
    let mut index = 1;
    while index < pair_end {
        let (table, column) = column_ref(&args[index], "LOOKUPVALUE search column")?;
        let needle = ev.eval(&args[index + 1], ctx)?;
        let related = if table == result_table {
            None
        } else {
            let Some((row_key, search_key)) = related_search_link(ev, result_table, table) else {
                return Err(EvalError::new("LOOKUPVALUE search columns must belong to the result column's table or a related table"));
            };
            Some(RelatedSearch { table, row_key, search_key, rows: ev.table(table, &FilterContext::default()).rows })
        };
        pairs.push(LookupValuePair { column, needle, related });
        index += 2;
    }
    if pairs.is_empty() {
        return Err(EvalError::new("LOOKUPVALUE needs at least one search pair"));
    }

    let source = ev.table(result_table, &FilterContext::default());
    let same_table_pairs: Vec<&LookupValuePair> = pairs.iter().filter(|pair| pair.related.is_none()).collect();
    let mut related_groups: Vec<(&RelatedSearch, Vec<(usize, &Scalar)>)> = Vec::new();
    for pair in pairs.iter().filter_map(|pair| pair.related.as_ref().map(|link| (pair, link))) {
        let (pair, link) = pair;
        if let Some((_, columns)) = related_groups
            .iter_mut()
            .find(|(group, _)| group.table == link.table && group.row_key == link.row_key && group.search_key == link.search_key)
        {
            columns.push((pair.column, &pair.needle));
        } else {
            related_groups.push((link, vec![(pair.column, &pair.needle)]));
        }
    }
    let mut found: Option<Scalar> = None;
    for row in &source.rows {
        let same_ok = same_table_pairs.iter().all(|pair| row.get(pair.column).is_some_and(|value| values_equal(value, &pair.needle)));
        let related_ok = related_groups.iter().all(|(link, columns)| {
            row.get(link.row_key).is_some_and(|key| {
                link.rows.iter().any(|related| {
                    related.get(link.search_key).is_some_and(|value| value.strict_eq(key))
                        && columns.iter().all(|(column, needle)| related.get(*column).is_some_and(|value| values_equal(value, needle)))
                })
            })
        });
        if !(same_ok && related_ok) {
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

/// Returns `(result-row key column, related-table search key column)` when an active relationship
/// connects `result_table` to `search_table` in a direction that can resolve a related value.
fn related_search_link(ev: &Evaluator<'_>, result_table: usize, search_table: usize) -> Option<(usize, usize)> {
    let model = ev.model();
    for relationship in &model.relationships {
        if relationship.inactive {
            continue;
        }
        let (Some(from), Some(to)) = (model.table_index(&relationship.from_table), model.table_index(&relationship.to_table)) else {
            continue;
        };
        if from == result_table && to == search_table {
            let row_key = model.column_index(result_table, &relationship.from_column)?;
            let search_key = model.column_index(search_table, &relationship.to_column)?;
            return Some((row_key, search_key));
        }
        if relationship.bidirectional && to == result_table && from == search_table {
            let row_key = model.column_index(result_table, &relationship.to_column)?;
            let search_key = model.column_index(search_table, &relationship.from_column)?;
            return Some((row_key, search_key));
        }
    }
    None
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

    let mut effective = if totals { FilterContext::default() } else { ctx.filters.clone() };
    // Search coordinates replace the outer filters on the search columns: clear those filters
    // before reading the source, while keeping filters on every other column.
    for (table, column, _) in &pairs {
        effective.filters.remove(&(*table, *column));
    }
    let source = ev.table(search_table, &effective);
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
    let row = source.rows.get(first_match).cloned().unwrap_or_default();

    let mut filters = effective;
    for (_, column, value) in &pairs {
        filters.set(search_table, *column, [ScalarKey::from(value)]);
    }

    // A result column needs a single row; an aggregate/measure is evaluated with the search
    // filters only, so its argument rows may be many (LOOKUP maps visual coordinates, not rows).
    match &args[0] {
        // A result column needs a single row, whichever table it lives in; the related-table case
        // used to fall through and return the first match's value.
        BoundExpr::Column { .. } if matches.len() > 1 => Err(EvalError::new(format!("{name} result column matches more than one row"))),
        BoundExpr::Column { table, column } if *table != search_table => related_lookup(ev, search_table, &row, *table, *column, &filters),
        BoundExpr::Column { column, .. } => Ok(source.rows.get(first_match).and_then(|row| row.get(*column)).cloned().unwrap_or(Scalar::Blank)),
        expression => eval_without_rows(ev, expression, ctx, &filters),
    }
}

/// Evaluates a result column that lives in a table related to the search table, using the same
/// active-relationship rules as `RELATED`.
fn related_lookup(
    ev: &Evaluator<'_>,
    search_table: usize,
    row: &[Scalar],
    target_table: usize,
    target_column: usize,
    filters: &FilterContext,
) -> Result<Scalar, EvalError> {
    let model = ev.model();
    let mut found: Option<Scalar> = None;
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
        let Some(key) = row.get(key_index) else {
            continue;
        };
        let Some(other_key) = model.column_index(other, other_column) else {
            continue;
        };
        for related in ev.table(other, filters).rows {
            if related.get(other_key).is_some_and(|value| value.strict_eq(key)) {
                // LOOKUP's result column must identify a single cell, not only a single search row:
                // a unique search row can still reach several related rows.
                if found.is_some() {
                    return Err(EvalError::new("LOOKUP result column matches more than one row"));
                }
                found = Some(related.get(target_column).cloned().ok_or_else(|| EvalError::new("lookup result column is out of range"))?);
            }
        }
    }
    match found {
        Some(value) => Ok(value),
        None => Err(EvalError::new("LOOKUP result column needs an active relationship to the search table")),
    }
}

fn values_equal(left: &Scalar, right: &Scalar) -> bool {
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
    let column_lineage = table.column_lineage.clone().map(|sources| sources.into_iter().skip(width).collect());
    Ok(TableValue::new(table.columns[width..].to_vec(), rows).with_lineage_if(table.lineage).with_column_lineage_if(column_lineage))
}

/// Whether a filter-table argument is wrapped in `NONFILTER`, whose lineage stays out of the
/// filter context even though the table rows participate normally.
fn is_nonfilter(expr: &BoundExpr) -> bool {
    matches!(
        expr,
        BoundExpr::Call { spec, .. } if spec.name.eq_ignore_ascii_case("NONFILTER") || spec.name.eq_ignore_ascii_case("ALLSELECTEDAPPLY")
    )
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
    for expr in &split.filters {
        let table = support_eval_table(ev, expr, ctx)?;
        if !is_nonfilter(expr) {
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

    let mut columns = group_columns;
    let mut scan_columns: Vec<Vec<TableColumn>> = Vec::new();
    let mut rows: Vec<Vec<Scalar>> = Vec::new();
    for group in &groups {
        let mut filters = ctx.filters.clone();
        // The filter tables are cross-joined first; the group-by filter then pins the group's own
        // columns, so `ALL(Sales)` in a filter table cannot undo the grouping.
        for table in &filter_tables {
            apply_table_filter(ev, table, &mut filters);
        }
        for ((table, column), value) in split.groups.iter().zip(group) {
            if filters.filters.get(&(*table, *column)).is_some_and(|keys| keys.is_empty()) {
                continue;
            }
            filters.set(*table, *column, [ScalarKey::from(value)]);
        }

        if table_mode {
            let combinations = scan_combinations(ev, group_table, &scans, ctx, &filters, rows.len(), &mut scan_columns)?;
            for combination in combinations {
                let mut row = group.clone();
                row.extend(combination);
                rows.push(row);
            }
        } else {
            let mut values = Vec::with_capacity(expressions.len());
            let mut all_blank = true;
            for (_, expression) in &expressions {
                let value = eval_with(ev, expression, ctx, &filters)?;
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
        let key: Vec<ScalarKey> = group.iter().map(ScalarKey::from).collect();
        if seen.insert(key) {
            values.push(group);
        }
    }
    Ok(values)
}

/// Evaluates and joins table scans under one group's filters. Scans of the group's model table
/// use the model rows after filters (auto-exist), so tuples that do not exist in the source table
/// are never generated; scans of other tables cross-join as before.
fn scan_combinations(
    ev: &Evaluator<'_>,
    group_table: usize,
    scans: &[BoundExpr],
    ctx: &mut Context,
    filters: &FilterContext,
    rows_so_far: usize,
    scan_columns: &mut Vec<Vec<TableColumn>>,
) -> Result<Vec<Vec<Scalar>>, EvalError> {
    let mut tables = Vec::with_capacity(scans.len());
    for scan in scans {
        let table = eval_table_with(ev, scan, ctx, filters)?;
        if scan_columns.len() < scans.len() {
            scan_columns.push(table.columns.clone());
        }
        tables.push(table);
    }
    let correlated = tables.iter().all(|table| table.lineage == Some(group_table))
        && tables.iter().flat_map(|table| &table.columns).all(|column| {
            ev.model()
                .tables
                .get(group_table)
                .is_some_and(|model_table| model_table.columns.iter().any(|candidate| candidate.name.eq_ignore_ascii_case(&column.name)))
        });
    let mut combinations = Vec::new();
    if correlated {
        let model = ev.model();
        let source = ev.table(group_table, filters);
        let mut positions: Vec<Vec<Option<usize>>> = Vec::with_capacity(tables.len());
        for table in &tables {
            let mut scan_positions = Vec::with_capacity(table.columns.len());
            for column in &table.columns {
                let index = model
                    .tables
                    .get(group_table)
                    .and_then(|model_table| model_table.columns.iter().position(|candidate| candidate.name.eq_ignore_ascii_case(&column.name)));
                scan_positions.push(index);
            }
            positions.push(scan_positions);
        }
        let scan_sets: Vec<BTreeSet<Vec<ScalarKey>>> =
            tables.iter().map(|table| table.rows.iter().map(|row| row.iter().map(crate::value::distinct_key).collect()).collect()).collect();
        let mut seen = BTreeSet::new();
        for row in &source.rows {
            let mut combined = Vec::new();
            let mut complete = true;
            for (scan_index, scan_positions) in positions.iter().enumerate() {
                let mut scan_key = Vec::with_capacity(scan_positions.len());
                for position in scan_positions {
                    let Some(value) = position.and_then(|index| row.get(index).cloned()) else {
                        complete = false;
                        break;
                    };
                    scan_key.push(crate::value::distinct_key(&value));
                    combined.push(value);
                }
                if !complete || !scan_sets[scan_index].contains(&scan_key) {
                    complete = false;
                    break;
                }
            }
            if !complete {
                continue;
            }
            let key: Vec<ScalarKey> = combined.iter().map(crate::value::distinct_key).collect();
            if seen.insert(key) {
                combinations.push(combined);
                if combinations.len().saturating_add(rows_so_far) > MAX_APPLY_ROWS {
                    return Err(EvalError::new("apply result is too large"));
                }
            }
        }
        return Ok(combinations);
    }
    combinations.push(Vec::new());
    for table in &tables {
        let size = combinations.len().saturating_mul(table.rows.len());
        if size > MAX_APPLY_ROWS || rows_so_far.saturating_add(size) > MAX_APPLY_ROWS {
            return Err(EvalError::new("apply result is too large"));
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
    Ok(combinations)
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
    for expr in &split.filters {
        let table = support_eval_table(ev, expr, ctx)?;
        if !is_nonfilter(expr) {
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

    let mut columns = group_columns;
    let mut scan_columns: Vec<Vec<TableColumn>> = Vec::new();
    let mut rows = Vec::new();
    for group in &groups {
        let mut filters = ctx.filters.clone();
        for table in &filter_tables {
            apply_table_filter(ev, table, &mut filters);
        }
        for ((table, column), value) in split.groups.iter().zip(group) {
            if filters.filters.get(&(*table, *column)).is_some_and(|keys| keys.is_empty()) {
                continue;
            }
            filters.set(*table, *column, [ScalarKey::from(value)]);
        }
        let combinations = scan_combinations(ev, group_table, &scans, ctx, &filters, rows.len(), &mut scan_columns)?;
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
}

/// Applies a table expression as a CALCULATE filter: every column of its lineage is restricted to
/// the values present in the table.
fn apply_table_filter(ev: &Evaluator<'_>, table: &TableValue, filters: &mut FilterContext) {
    let Some(lineage) = table.lineage else {
        return;
    };
    for (position, column) in table.columns.iter().enumerate() {
        // Map by name: a table expression can expose a subset or a reordering of the model
        // columns (VALUES, DATESMTD, SELECTCOLUMNS).
        let Some(model_column) = ev.model().column_index(lineage, &column.name) else { continue };
        let keys: BTreeSet<ScalarKey> = table.rows.iter().filter_map(|row| row.get(position)).map(ScalarKey::from).collect();
        filters.set(lineage, model_column, keys);
    }
}

fn eval_without_rows(ev: &Evaluator<'_>, expr: &BoundExpr, ctx: &mut Context, filters: &FilterContext) -> Result<Scalar, EvalError> {
    let saved = std::mem::replace(&mut ctx.filters, filters.clone());
    let rows = std::mem::take(&mut ctx.rows);
    let result = ev.eval(expr, ctx);
    ctx.rows = rows;
    ctx.filters = saved;
    result
}

fn eval_with(ev: &Evaluator<'_>, expr: &BoundExpr, ctx: &mut Context, filters: &FilterContext) -> Result<Scalar, EvalError> {
    let saved = std::mem::replace(&mut ctx.filters, filters.clone());
    let result = ev.eval(expr, ctx);
    ctx.filters = saved;
    result
}

fn eval_table_with(ev: &Evaluator<'_>, expr: &BoundExpr, ctx: &mut Context, filters: &FilterContext) -> Result<TableValue, EvalError> {
    let saved = std::mem::replace(&mut ctx.filters, filters.clone());
    let result = support_eval_table(ev, expr, ctx);
    ctx.filters = saved;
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
