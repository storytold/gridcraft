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
use crate::value::{distinct_key, folded_key, relationship_key};

use super::support::{eval_table as support_eval_table, folded_order, frame_for_index, total_order};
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
        // `ALLCROSSFILTERED` is a modifier only: as a table expression it is invalid use, exactly
        // as the scalar handler reports. The CALCULATE/CALCULATETABLE modifier path stays.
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
    original_position: usize,
}

// ---------------------------------------------------------------------------------------------
// Window functions: INDEX / OFFSET / WINDOW
// ---------------------------------------------------------------------------------------------

fn index_table(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let first = args.first().ok_or_else(|| EvalError::new("INDEX needs a position"))?;
    let position = whole_number(ev.eval(first, ctx)?, "INDEX position")?;
    let (relation, clause) = relation_and_clause(ev, args, 1, ctx)?;
    // An omitted ORDERBY already sorts by every non-partition column, which identifies the rows;
    // an explicit ordering that cannot is extended with the least additional columns (INDEX
    // remarks).
    let (clause, precomputed) = match clause.order.is_empty() {
        true => (clause, None),
        false => disambiguated_clause(ev, &relation, clause, ctx)?,
    };
    let entries = sorted_entries(ev, &relation, &clause, precomputed.as_deref(), ctx)?;
    let ranges = partition_ranges(&entries);
    let mut rows = Vec::new();
    let mut selected_positions = Vec::new();
    if position != 0 {
        for range in ranges {
            let length = (range.end - range.start) as i64;
            let index = if position > 0 { position - 1 } else { length.saturating_add(position) };
            if index >= 0 && index < length {
                let entry = &entries[range.start + index as usize];
                rows.push(entry.row.clone());
                selected_positions.push(entry.original_position);
            }
        }
    }
    // Selecting rows does not change the columns, so the relation's column origins travel with
    // the result: a later filter can still map an output column back to its model column.
    let row_positions = relation.row_positions.clone();
    let row_position_axis = relation.row_position_axis;
    let row_unavailable = relation.row_unavailable.clone();
    let mut result = TableValue::new(relation.columns, rows)
        .with_lineage_if(relation.lineage)
        .with_column_origins(relation.origins)
        .with_cleared_filters(relation.cleared_filters.iter().copied());
    if let Some(cleared) = relation.row_cleared_filters.as_ref() {
        result =
            result.with_row_cleared_filters(selected_positions.iter().map(|&position| cleared.get(position).cloned().unwrap_or_default()).collect());
    }
    if let (Some(positions), Some((axis_fingerprint, axis_rows))) = (row_positions, row_position_axis) {
        let projected = selected_positions.iter().filter_map(|&position| positions.get(position).copied()).collect();
        result = result.with_row_positions(projected, axis_fingerprint, axis_rows);
    }
    if !row_unavailable.is_empty() {
        result = result
            .with_row_unavailable(selected_positions.iter().map(|&position| row_unavailable.get(position).cloned().unwrap_or_default()).collect());
    }
    Ok(result)
}

fn offset_table(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let first = args.first().ok_or_else(|| EvalError::new("OFFSET needs a delta"))?;
    let delta = whole_number(ev.eval(first, ctx)?, "OFFSET delta")?;
    let (relation, clause) = relation_and_clause(ev, args, 1, ctx)?;
    if !relation_column_origins(ev, &relation).iter().any(Option::is_some) {
        return Err(EvalError::new("OFFSET needs a relation with at least one model-backed column"));
    }
    // An omitted ORDERBY already sorts by every non-partition column, which identifies the rows;
    // an explicit plain-column ordering that does not gets the least additional relation columns
    // appended, for both the sort and the identity (OFFSET remarks).
    let (clause, precomputed) = match clause.order.is_empty() {
        true => (clause, None),
        false => disambiguated_clause(ev, &relation, clause, ctx)?,
    };
    let entries = sorted_entries(ev, &relation, &clause, precomputed.as_deref(), ctx)?;
    // Without a row frame the outer filter context names the current row. Columns it leaves open
    // take every existing combination in the parent context, and each evaluation contributes a
    // row to the union. A frame that names no relation row is an outer row outside `relation`, and
    // the documented result is an empty table; only a context without a frame of the relation's
    // own table is a missing row-context error.
    let positions: Vec<usize> = if ctx.rows.is_empty() {
        anchor_positions(ev, &relation, &clause, &entries, ctx)?
    } else {
        match current_entry(ev, &relation, &clause, &entries, ctx)? {
            Some(position) => vec![position],
            None if frame_of_relation(&relation, ctx) => Vec::new(),
            None => return Err(EvalError::new("OFFSET needs a row context that identifies the current row")),
        }
    };
    let ranges = partition_ranges(&entries);
    // Different parent combinations can name the same relation row (for example a parent key held
    // as `Integer(0)` and as `Decimal(0.0)`); the union emits each destination row once.
    let mut emitted = BTreeSet::new();
    let mut rows = Vec::new();
    let mut selected_positions = Vec::new();
    for found in positions {
        // The ranges are ordered and disjoint, so the anchor's range is a binary search away.
        let after = ranges.partition_point(|range| range.start <= found);
        let Some(range) = after.checked_sub(1).and_then(|index| ranges.get(index)) else { continue };
        if found >= range.end {
            continue;
        }
        let length = (range.end - range.start) as i64;
        let index = (found - range.start) as i64;
        let index = index.saturating_add(delta);
        if index >= 0 && index < length {
            let destination = range.start + index as usize;
            if emitted.insert(destination) {
                let entry = &entries[destination];
                rows.push(entry.row.clone());
                selected_positions.push(entry.original_position);
            }
        }
    }
    // Selecting rows does not change the columns, so the relation's column origins travel with
    // the result: a later filter can still map an output column back to its model column.
    let row_positions = relation.row_positions.clone();
    let row_position_axis = relation.row_position_axis;
    let row_unavailable = relation.row_unavailable.clone();
    let mut result = TableValue::new(relation.columns, rows)
        .with_lineage_if(relation.lineage)
        .with_column_origins(relation.origins)
        .with_cleared_filters(relation.cleared_filters.iter().copied());
    if let Some(cleared) = relation.row_cleared_filters.as_ref() {
        result =
            result.with_row_cleared_filters(selected_positions.iter().map(|&position| cleared.get(position).cloned().unwrap_or_default()).collect());
    }
    if let (Some(positions), Some((axis_fingerprint, axis_rows))) = (row_positions, row_position_axis) {
        let projected = selected_positions.iter().filter_map(|&position| positions.get(position).copied()).collect();
        result = result.with_row_positions(projected, axis_fingerprint, axis_rows);
    }
    if !row_unavailable.is_empty() {
        result = result
            .with_row_unavailable(selected_positions.iter().map(|&position| row_unavailable.get(position).cloned().unwrap_or_default()).collect());
    }
    Ok(result)
}

fn window_table(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    if args.len() < 2 {
        return Err(EvalError::new("WINDOW needs a start and an end boundary"));
    }
    // Either boundary type may be omitted on its own: `WINDOW(from[, from_type], to[, to_type]…)`.
    // A type is consumed only where an `ABS`/`REL` keyword or string sits directly after a
    // boundary; an omitted type falls back to `Rel`, and the relation arguments start after the
    // last consumed boundary argument.
    let is_type_word = |expr: Option<&BoundExpr>| match expr {
        Some(BoundExpr::Keyword(word)) | Some(BoundExpr::Literal(Literal::String(word))) => {
            word.eq_ignore_ascii_case("ABS") || word.eq_ignore_ascii_case("REL")
        }
        _ => false,
    };
    let from_value = whole_number(ev.eval(&args[0], ctx)?, "WINDOW start")?;
    let mut cursor = 1;
    let from_type = if is_type_word(args.get(cursor)) {
        let kind = boundary_type(&args[cursor])?;
        cursor += 1;
        kind
    } else {
        BoundaryType::Rel
    };
    let to_expr = args.get(cursor).ok_or_else(|| EvalError::new("WINDOW needs an end boundary"))?;
    let to_value = whole_number(ev.eval(to_expr, ctx)?, "WINDOW end")?;
    cursor += 1;
    let to_type = if is_type_word(args.get(cursor)) {
        let kind = boundary_type(&args[cursor])?;
        cursor += 1;
        kind
    } else {
        BoundaryType::Rel
    };
    let relation_start = cursor;
    let (relation, clause) = relation_and_clause(ev, args, relation_start, ctx)?;
    // Same ordering rules as INDEX/OFFSET: an omitted ORDERBY sorts by every non-partition
    // column, and an explicit ordering that cannot identify the rows is extended.
    let (clause, precomputed) = match clause.order.is_empty() {
        true => (clause, None),
        false => disambiguated_clause(ev, &relation, clause, ctx)?,
    };
    let entries = sorted_entries(ev, &relation, &clause, precomputed.as_deref(), ctx)?;
    let ranges = partition_ranges(&entries);
    let relative = from_type == BoundaryType::Rel || to_type == BoundaryType::Rel;
    // A relative window is evaluated once per anchor. A row frame names the anchor directly;
    // without one the outer filter context can name it, and its open identity columns contribute
    // every existing combination in the parent context (the union of the results is the output).
    let mut anchors: Vec<usize> = if !relative {
        Vec::new()
    } else if ctx.rows.is_empty() {
        anchor_positions(ev, &relation, &clause, &entries, ctx)?
    } else {
        match current_entry(ev, &relation, &clause, &entries, ctx)? {
            Some(anchor) => vec![anchor],
            // A row the relation does not hold has no window: the documented result is an empty
            // window, as `OFFSET` answers for such a row.
            None if frame_of_relation(&relation, ctx) => Vec::new(),
            None => return Err(EvalError::new("WINDOW with REL boundaries needs a row context that identifies the current row")),
        }
    };
    anchors.sort_unstable();

    let mut emitted = BTreeSet::new();
    let mut rows = Vec::new();
    let mut selected_positions = Vec::new();
    // The anchors are sorted and the ranges are contiguous, so each partition's anchors are
    // found by walking the two lists once instead of scanning every anchor for every partition.
    let mut anchor_cursor = 0usize;
    for range in &ranges {
        let length = (range.end - range.start) as i64;
        // An absolute window has no anchor; a relative one runs once per anchor of the partition.
        let mut window_anchors: Vec<Option<i64>> = Vec::new();
        if relative {
            while anchor_cursor < anchors.len() && anchors[anchor_cursor] < range.start {
                anchor_cursor += 1;
            }
            let mut probe = anchor_cursor;
            while probe < anchors.len() && anchors[probe] < range.end {
                window_anchors.push(Some((anchors[probe] - range.start) as i64));
                probe += 1;
            }
        } else {
            window_anchors.push(None);
        }
        // The windows of one partition overlap heavily when the anchors are close together:
        // merging them visits every row of the partition once instead of once per anchor.
        let mut intervals: Vec<(usize, usize)> = Vec::with_capacity(window_anchors.len());
        for anchor_position in window_anchors {
            let start = boundary_position(from_value, from_type, length, anchor_position);
            let end = boundary_position(to_value, to_type, length, anchor_position);
            // A window wholly outside the partition (or with its start after its end) is empty;
            // otherwise the boundaries are clamped to the partition edges.
            if length == 0 || start > length - 1 || end < 0 || start > end {
                continue;
            }
            intervals.push((start.max(0) as usize, end.min(length - 1) as usize));
        }
        intervals.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::with_capacity(intervals.len());
        for (start, end) in intervals {
            match merged.last_mut() {
                // Only overlapping ranges merge: two windows that merely touch keep their own
                // rows apart.
                Some(last) if start <= last.1 => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }
        for (start, end) in merged {
            // Parent combinations can share a row; the union emits it once.
            for (position, entry) in entries.iter().enumerate().skip(range.start + start).take(end - start + 1) {
                if emitted.insert(position) {
                    rows.push(entry.row.clone());
                    selected_positions.push(entry.original_position);
                }
            }
        }
    }
    // Selecting rows does not change the columns, so the relation's column origins travel with
    // the result: a later filter can still map an output column back to its model column.
    let row_positions = relation.row_positions.clone();
    let row_position_axis = relation.row_position_axis;
    let row_unavailable = relation.row_unavailable.clone();
    let mut result = TableValue::new(relation.columns, rows)
        .with_lineage_if(relation.lineage)
        .with_column_origins(relation.origins)
        .with_cleared_filters(relation.cleared_filters.iter().copied());
    if let Some(cleared) = relation.row_cleared_filters.as_ref() {
        result =
            result.with_row_cleared_filters(selected_positions.iter().map(|&position| cleared.get(position).cloned().unwrap_or_default()).collect());
    }
    if let (Some(positions), Some((axis_fingerprint, axis_rows))) = (row_positions, row_position_axis) {
        let projected = selected_positions.iter().filter_map(|&position| positions.get(position).copied()).collect();
        result = result.with_row_positions(projected, axis_fingerprint, axis_rows);
    }
    if !row_unavailable.is_empty() {
        result = result
            .with_row_unavailable(selected_positions.iter().map(|&position| row_unavailable.get(position).cloned().unwrap_or_default()).collect());
    }
    Ok(result)
}

/// Ceiling for the cross-joined scan rows of `GROUPCROSSAPPLYTABLE`/`FILTERCLUSTER`, the same one
/// the other row-generating table functions use: an input-derived product must not exhaust memory.
const MAX_APPLY_ROWS: usize = 1_000_000;

/// Ceiling on the cell payload a `GROUPCROSSAPPLYTABLE` result may materialize over all groups. A
/// row ceiling alone does not stop a wide cell from being copied into every combined row.
const MAX_APPLY_BYTES: usize = 256 * 1024 * 1024;

/// Ceiling on candidates examined while cross-joining filtered domains, including candidates
/// rejected by a correlation or tuple projection, so pruning cannot hide unbounded work.
const MAX_APPLY_WORK: usize = MAX_APPLY_ROWS * 4;

/// Charges per-group scan work (materializing a scan and building its join index) against the
/// call's work allowance, so a group domain whose scans are not restricted cannot repeat that
/// work unboundedly even when the keys never match and no output row is produced.
fn charge_apply_work(work: &mut usize, rows: usize, name: &str) -> Result<(), EvalError> {
    *work = work.saturating_add(rows.max(1));
    if *work > MAX_APPLY_WORK {
        return Err(EvalError::new(format!("{name} result is too large")));
    }
    Ok(())
}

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
        None => {
            let filters = ctx.window_filters.as_deref().unwrap_or(&ctx.filters);
            // The saved window selection skipped the check of a correlated filter table because it
            // is wider than the context the filter was evaluated in; the inferred relation reads
            // the selection's rows, so the filter must now hold every combination they admit.
            if let Some(selection) = ctx.window_filters.as_deref() {
                ev.validate_window_selection(selection)?;
            }
            default_relation(ev, &clause, filters)?
        }
    };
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
        // `reset` is a visual-calculation slot; the evaluator has no visual shape, so `NONE` is
        // accepted and ignored without disturbing the `blanks` placement.
        Ok(None)
    } else if word.eq_ignore_ascii_case("LOWESTPARENT") || word.eq_ignore_ascii_case("HIGHESTPARENT") {
        // A hierarchy reset needs a column hierarchy the flat relation does not model: answering
        // as if no reset was asked would present unsupported behaviour as a result.
        Err(EvalError::new(format!("window functions cannot apply reset {word}: the relation has no column hierarchy")))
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

/// Whether a clause entry is a sort direction, and whether it sorts descending. `ASC`/`DESC` and
/// their quoted spellings are accepted, as are the documented `1`/`TRUE` (ascending) and
/// `0`/`FALSE` (descending).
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
        BoundExpr::Literal(Literal::Boolean(value)) => Some(!*value),
        BoundExpr::Literal(Literal::Integer(value)) => Some(*value == 0),
        BoundExpr::Literal(Literal::Decimal(value)) => Some(*value == 0.0),
        // A zero-argument `TRUE()`/`FALSE()` call is the same direction flag as the literal.
        BoundExpr::Call { spec, args } if args.is_empty() && spec.name.eq_ignore_ascii_case("TRUE") => Some(false),
        BoundExpr::Call { spec, args } if args.is_empty() && spec.name.eq_ignore_ascii_case("FALSE") => Some(true),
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
/// its relation. The caller supplies the iterator's outer selection (explicit filters only, not
/// the current row's transitioned filters or the current group's row filters); outside an
/// iterator that selection is the current filter context itself.
fn default_relation(ev: &Evaluator<'_>, clause: &WindowClause, filters: &FilterContext) -> Result<TableValue, EvalError> {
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
    // A `MATCHBY` column identifies the current row, so the default relation keeps it: without
    // it `relation_position` cannot resolve the identity column and the window function errors.
    for column in &clause.match_by {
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
    // The applicable explicit filters stay in force (the bounded ALLSELECTED equivalent): an
    // inferred relation must not widen past a filter the caller already applied.
    let source = ev.table(table, filters);
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for row in &source.rows {
        let projected: Vec<Scalar> = selected.iter().filter_map(|column| row.get(*column).cloned()).collect();
        if projected.len() != selected.len() {
            continue;
        }
        let key: Vec<ScalarKey> = projected.iter().map(|value| folded_key(&ScalarKey::from(value))).collect();
        if seen.insert(key) {
            rows.push(projected);
        }
    }
    Ok(TableValue::new(names, rows).with_lineage(table))
}

fn sorted_entries(
    ev: &Evaluator<'_>,
    relation: &TableValue,
    clause: &WindowClause,
    precomputed_order: Option<&[Vec<Scalar>]>,
    ctx: &mut Context,
) -> Result<Vec<RowEntry>, EvalError> {
    let split = partition_values(clause, ctx);
    let open_partitions: Vec<usize> = split.iter().enumerate().filter(|(_, value)| value.is_none()).map(|(index, _)| index).collect();
    let allowed_partitions = parent_partitions(ev, relation, clause, &open_partitions, ctx);
    // An omitted ORDERBY defaults to every relation column that is not a `PARTITIONBY` column.
    let default_order = clause.order.is_empty().then(|| default_order_positions(ev, relation, clause));
    let order_len = default_order.as_ref().map_or(clause.order.len(), Vec::len);
    let mut entries = Vec::with_capacity(relation.rows.len());
    for (position, row) in relation.rows.iter().enumerate() {
        ctx.rows.push(frame_for_index(ev, relation, row, position));
        let computed = (|| -> Result<(Vec<ScalarKey>, Vec<Scalar>), EvalError> {
            let mut partition = Vec::with_capacity(clause.partitions.len());
            for (table, column) in &clause.partitions {
                let value = ev.eval(&BoundExpr::Column { table: *table, column: *column }, ctx)?;
                // Partition keys follow the model collation like the filter keys they are
                // compared with below: fold text so "East" and "east" form one partition.
                partition.push(folded_key(&ScalarKey::from(&value)));
            }
            let mut order = Vec::with_capacity(order_len);
            match &default_order {
                Some(positions) => {
                    for position in positions {
                        order.push(row.get(*position).cloned().unwrap_or(Scalar::Blank));
                    }
                }
                None => {
                    for (key_index, key) in clause.order.iter().enumerate() {
                        if let Some(value) = precomputed_order.and_then(|rows| rows.get(position)).and_then(|values| values.get(key_index)) {
                            order.push(value.clone());
                        } else {
                            order.push(ev.eval(&key.expr, ctx)?);
                        }
                    }
                }
            }
            Ok((partition, order))
        })();
        ctx.rows.pop();
        let (partition, order) = computed?;
        // An outer single value on a PARTITIONBY column selects that partition; only the columns
        // without one are unioned. Filter keys are folded (lower-cased) for text, so the row's key
        // is folded too.
        if split.iter().zip(&partition).any(|(outer, row)| outer.as_ref().is_some_and(|outer| folded_key(outer) != folded_key(row))) {
            continue;
        }
        if let Some(allowed) = &allowed_partitions {
            let key: Vec<ScalarKey> = open_partitions.iter().map(|index| partition[*index].clone()).collect();
            if !allowed.contains(&key) {
                continue;
            }
        }
        entries.push(RowEntry { row: row.clone(), partition, order, original_position: position });
    }
    entries.sort_by(|left, right| left.partition.cmp(&right.partition).then_with(|| compare_orders(&left.order, &right.order, order_len, clause)));
    Ok(entries)
}

/// Position of each `ORDERBY` key that an omitted clause defaults to: every relation column that
/// is not a `PARTITIONBY` column, in relation order. Positions (not model columns) keep the
/// default usable for a relation without lineage, whose columns are not model columns.
fn default_order_positions(ev: &Evaluator<'_>, relation: &TableValue, clause: &WindowClause) -> Vec<usize> {
    relation
        .columns
        .iter()
        .enumerate()
        .filter(|(_, column)| {
            let Some(lineage) = relation.lineage else { return true };
            let Some(model_column) = ev.model().column_index(lineage, &column.name) else { return true };
            !clause.partitions.contains(&(lineage, model_column))
        })
        .map(|(position, _)| position)
        .collect()
}

/// The partition tuples the parent context holds for the `PARTITIONBY` columns without an outer
/// value. Each such column is enumerated over the values that exist in the parent context, and
/// only partition tuples that occur there stay eligible (INDEX/OFFSET/WINDOW remarks). `None`
/// means every partition stays eligible: nothing is open, or the relation cannot be read from the
/// parent context (a partition column of a related table).
fn parent_partitions(
    ev: &Evaluator<'_>,
    relation: &TableValue,
    clause: &WindowClause,
    open: &[usize],
    ctx: &Context,
) -> Option<BTreeSet<Vec<ScalarKey>>> {
    if open.is_empty() {
        return None;
    }
    let first_table = clause.partitions.get(open[0])?.0;
    let lineage = match relation.lineage {
        Some(lineage) => lineage,
        None => {
            // An origin-preserving relation without table lineage (a CROSSJOIN over ALL(table),
            // say) still names its parent table through the recorded column origins.
            let recorded =
                (0..relation.columns.len()).any(|index| relation.column_origin(index).is_some_and(|(origin_table, _)| origin_table == first_table));
            if !recorded {
                return None;
            }
            first_table
        }
    };
    let derived = relation.lineage.is_none();
    let mut columns = Vec::with_capacity(open.len());
    for index in open {
        let (table, column) = *clause.partitions.get(*index)?;
        if table != lineage {
            return None;
        }
        if derived && !(0..relation.columns.len()).any(|position| relation.column_origin(position) == Some((lineage, column))) {
            return None;
        }
        columns.push(column);
    }
    let source = ev.table(lineage, &ctx.filters);
    let mut combinations = BTreeSet::new();
    for row in &source.rows {
        let mut key = Vec::with_capacity(columns.len());
        for column in &columns {
            let value = row.get(*column).cloned().unwrap_or(Scalar::Blank);
            key.push(folded_key(&ScalarKey::from(&value)));
        }
        combinations.insert(key);
    }
    Some(combinations)
}

/// The partition selected by the outer filter context, when a `PARTITIONBY` column is filtered
/// down to exactly one value.
/// One optional outer value per `PARTITIONBY` column: `Some` pins that column's partition, `None`
/// leaves it open. Microsoft unions the partitions of the columns without an outer value only, so
/// the decision is per column rather than for the whole clause.
fn partition_values(clause: &WindowClause, ctx: &Context) -> Vec<Option<ScalarKey>> {
    clause
        .partitions
        .iter()
        .map(|(table, column)| {
            // A row frame of the partition table is the most specific current-row partition; an
            // outer single-value filter is the fallback when no frame cell supplies it.
            if let Some(value) = ctx.rows.iter().rev().find_map(|frame| frame.get_in(*table, *column).cloned()) {
                return Some(ScalarKey::from(&value));
            }
            match ctx.filters.filters.get(&(*table, *column)) {
                Some(keys) if keys.len() == 1 => keys.iter().next().cloned(),
                _ => None,
            }
        })
        .collect()
}

fn compare_orders(left: &[Scalar], right: &[Scalar], order_len: usize, clause: &WindowClause) -> Ordering {
    for index in 0..order_len {
        // Default keys (beyond `clause.order`) are ascending and use the clause's blank placement.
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
                // Decide against zero with the same total order the non-blank comparison uses, so
                // NaN (which the total order puts after every number) cannot sort both before and
                // after BLANK and make the comparator cyclic.
                let other = if left_blank { right } else { left };
                let blank_first = other.is_none_or(|value| total_order(value, &Scalar::Decimal(0.0)) != Ordering::Less);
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
    let ordering = left.zip(right).map_or(Ordering::Equal, |(left, right)| folded_order(left, right));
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

/// The model origin of each output column of a relation: the recorded origin first, the
/// relation's table lineage second. A derived table with recorded origins keeps them even when
/// it has no table-wide lineage.
fn relation_column_origins(ev: &Evaluator<'_>, relation: &TableValue) -> Vec<Option<(usize, usize)>> {
    (0..relation.columns.len()).map(|position| recorded_column_origin(ev, relation, position)).collect()
}

/// The model columns that identify the current row of `relation` without a row frame: the
/// `MATCHBY` columns when the call has them, otherwise the plain-column `ORDERBY` keys (or every
/// relation column when a key is not a column), together with the `PARTITIONBY` columns.
fn identity_columns(ev: &Evaluator<'_>, relation: &TableValue, clause: &WindowClause) -> Result<Vec<(usize, usize)>, EvalError> {
    let mut columns: Vec<(usize, usize)> = Vec::new();
    if !clause.match_by.is_empty() {
        columns.extend(clause.match_by.iter().copied());
    } else if clause.order.is_empty() {
        // Without `MATCHBY` or `ORDERBY` the default ordering uses every non-partition column; a
        // partition pin alone must not stand in for the row identity, or two rows in one partition
        // make every anchor ambiguous.
        columns.extend(relation_column_origins(ev, relation).into_iter().flatten().filter(|column| !clause.partitions.contains(column)));
    } else {
        let mut non_column_key = false;
        for key in &clause.order {
            match key.expr {
                BoundExpr::Column { table, column } => columns.push((table, column)),
                // A non-column `ORDERBY` key cannot name a row, and a partition pin alone must
                // not stand in for one: identify the current entry by its whole relation row.
                // Plain-column keys keep identifying the row only by themselves and the
                // partitions, so both forms agree whenever the keys are columns.
                _ => {
                    columns.clear();
                    non_column_key = true;
                    break;
                }
            }
        }
        if non_column_key {
            columns.extend(relation_column_origins(ev, relation).into_iter().flatten());
        }
    }
    // A partition is part of the identity: two partitions can hold the same value.
    for (table, column) in &clause.partitions {
        if !columns.contains(&(*table, *column)) {
            columns.push((*table, *column));
        }
    }
    Ok(columns)
}

/// The single entry `identity` (relation position, value) matches, `None` when the values do not
/// exist in the relation, and an error when they still match several entries.
fn entry_matches(entries: &[RowEntry], identity: &[(usize, Scalar)]) -> Result<Option<usize>, EvalError> {
    let mut matching = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            identity.iter().all(|(position, value)| entry.row.get(*position).is_some_and(|candidate| identity_key(candidate) == identity_key(value)))
        })
        .map(|(index, _)| index);
    match (matching.next(), matching.next()) {
        (Some(index), None) => Ok(Some(index)),
        (Some(_), Some(_)) => Err(EvalError::new("the window function's filters match more than one row; add a MATCHBY clause")),
        (None, _) => Ok(None),
    }
}

/// The key every identity comparison shares: text folds to the model collation, numbers compare by
/// value across variants (`Integer(2)` / `Decimal(2.0)`) without rounding integers beyond `f64`'s
/// exact range, and `BLANK` stays distinct from zero.
fn identity_key(value: &Scalar) -> ScalarKey {
    relationship_key(value)
}

/// The relation entries keyed by the identity columns at `positions`, built once so enumerating
/// parent combinations does not rescan the relation for every candidate. A key several entries
/// share is recorded as ambiguous, so a lookup still distinguishes no match, one match and
/// several matches.
fn identity_index(entries: &[RowEntry], positions: &[usize]) -> BTreeMap<Vec<ScalarKey>, Option<usize>> {
    let mut index: BTreeMap<Vec<ScalarKey>, Option<usize>> = BTreeMap::new();
    for (entry_index, entry) in entries.iter().enumerate() {
        let key: Vec<ScalarKey> =
            positions.iter().map(|position| entry.row.get(*position).map_or_else(|| identity_key(&Scalar::Blank), identity_key)).collect();
        match index.entry(key) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(Some(entry_index));
            }
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                slot.insert(None);
            }
        }
    }
    index
}

/// The entry an identity names in `index`, with the same no-match/ambiguous outcomes as
/// [`entry_matches`]. `identity` must list its columns in the order the index was built with.
fn indexed_match(index: &BTreeMap<Vec<ScalarKey>, Option<usize>>, identity: &[(usize, Scalar)]) -> Result<Option<usize>, EvalError> {
    let key: Vec<ScalarKey> = identity.iter().map(|(_, value)| identity_key(value)).collect();
    match index.get(&key) {
        None => Ok(None),
        Some(Some(position)) => Ok(Some(*position)),
        Some(None) => Err(EvalError::new("the window function's filters match more than one row; add a MATCHBY clause")),
    }
}

/// `ORDERBY` gets the least additional relation columns appended when its columns (together with
/// `PARTITIONBY`) do not uniquely identify every relation row. The documented OFFSET rule is to
/// sort each partition by that extended set and to use it to identify the current row; an already
/// unique ordering, a `MATCHBY` clause and an expression key are left unchanged, and an ordering
/// no schema column can make unique is an error.
type DisambiguatedClause = (WindowClause, Option<Vec<Vec<Scalar>>>);

fn disambiguated_clause(
    ev: &Evaluator<'_>,
    relation: &TableValue,
    clause: WindowClause,
    ctx: &mut Context,
) -> Result<DisambiguatedClause, EvalError> {
    if !clause.match_by.is_empty() {
        return Ok((clause, None));
    }
    let origins = relation_column_origins(ev, relation);
    let mut columns: Vec<(usize, usize)> = Vec::new();
    let mut has_expression_key = false;
    for key in &clause.order {
        match key.expr {
            BoundExpr::Column { table, column } => columns.push((table, column)),
            _ => has_expression_key = true,
        }
    }
    // A relation with no model-backed column cannot be disambiguated by model identity, but an
    // expression ordering (`ORDERBY([Seq])` over a computed relation) still appends the relation's
    // uniquely named derived columns as tie-breakers.
    if !origins.iter().any(Option::is_some) && !has_expression_key {
        return Ok((clause, None));
    }
    let unique = |positions: &[usize]| {
        let mut seen = BTreeSet::new();
        relation.rows.iter().all(|row| {
            let key: Vec<ScalarKey> =
                positions.iter().map(|position| row.get(*position).map_or_else(|| identity_key(&Scalar::Blank), identity_key)).collect();
            seen.insert(key)
        })
    };
    if has_expression_key {
        // Evaluate the ordering expressions once per row first: when their values (together with
        // any partition columns) already identify every row, no tie-breaker is appended and a
        // derived column never becomes an identity constraint.
        let mut base_positions = Vec::with_capacity(columns.len());
        for (table, column) in &columns {
            base_positions.push(relation_position(ev, relation, *table, *column)?);
        }
        let mut excluded: Vec<(usize, usize)> = columns.clone();
        excluded.extend(clause.partitions.iter().copied());
        // Partition identity distinguishes rows across partitions even though partition columns
        // are not appended as sort keys; a related-table partition has no physical position.
        for (table, column) in &clause.partitions {
            if let Ok(position) = relation_position(ev, relation, *table, *column) {
                base_positions.push(position);
            }
        }
        let mut precomputed_order = Vec::with_capacity(relation.rows.len());
        for (row_position, row) in relation.rows.iter().enumerate() {
            ctx.rows.push(frame_for_index(ev, relation, row, row_position));
            let computed: Result<Vec<Scalar>, EvalError> = clause.order.iter().map(|order| ev.eval(&order.expr, ctx)).collect();
            ctx.rows.pop();
            precomputed_order.push(computed?);
        }
        let unique_with = |positions: &[usize]| -> bool {
            let mut seen = BTreeSet::new();
            relation.rows.iter().enumerate().all(|(row_position, row)| {
                let mut key: Vec<ScalarKey> = precomputed_order.get(row_position).into_iter().flatten().map(identity_key).collect();
                for &position in positions {
                    key.push(identity_key(row.get(position).unwrap_or(&Scalar::Blank)));
                }
                seen.insert(key)
            })
        };
        if unique_with(&base_positions) {
            return Ok((clause, Some(precomputed_order)));
        }
        // The ordering alone is ambiguous: append every relation column not already used as a
        // tie-breaker (model columns by origin, derived columns by unique name).
        let mut positions = base_positions;
        let mut appended: Vec<TieBreaker> = Vec::new();
        for (breaker, position) in tie_breaker_candidates(relation, &origins) {
            if positions.contains(&position) {
                continue;
            }
            if let TieBreaker::Model(origin) = &breaker
                && excluded.contains(origin)
            {
                continue;
            }
            appended.push(breaker);
            positions.push(position);
        }
        if !unique_with(&positions) {
            return Err(EvalError::new(
                "the window function cannot identify every relation row from its ORDERBY and PARTITIONBY columns; add a MATCHBY clause",
            ));
        }
        return Ok((extended_clause(clause, &appended), Some(precomputed_order)));
    }
    // The order columns alone decide this first: an order that already identifies every row needs
    // no partition lookup (a related-table `PARTITIONBY` column stays out of this path).
    let order_positions: Vec<usize> =
        columns.iter().map(|(table, column)| relation_position(ev, relation, *table, *column)).collect::<Result<_, _>>()?;
    if unique(&order_positions) {
        return Ok((clause, None));
    }
    let mut positions = order_positions;
    for (table, column) in &clause.partitions {
        if columns.contains(&(*table, *column)) {
            continue;
        }
        // A partition column of a related table has no physical column in `relation`; the relation
        // navigation resolves those per row, so the extension search leaves the clause alone.
        let Ok(position) = relation_position(ev, relation, *table, *column) else { return Ok((clause, None)) };
        columns.push((*table, *column));
        positions.push(position);
    }
    if unique(&positions) {
        return Ok((clause, None));
    }
    // The candidates that can still be appended, in recorded schema order. A model column is
    // identified by its recorded origin; a derived relation column (no origin) by its unique name,
    // so an origin-preserving relation can still disambiguate rows.
    let mut candidates: Vec<(TieBreaker, usize)> = Vec::new();
    for (breaker, position) in tie_breaker_candidates(relation, &origins) {
        match &breaker {
            TieBreaker::Model(origin) => {
                if columns.contains(origin) || clause.partitions.contains(origin) {
                    continue;
                }
            }
            TieBreaker::Derived(_) => {
                if positions.contains(&position) {
                    continue;
                }
            }
        }
        candidates.push((breaker, position));
    }
    // A single distinguishing column beats a longer prefix: try each one before combining.
    for (index, (_, position)) in candidates.iter().enumerate() {
        let mut probe = positions.clone();
        probe.push(*position);
        if unique(&probe) {
            return Ok((extended_clause(clause, std::slice::from_ref(&candidates[index].0)), None));
        }
    }
    // No single column suffices: start from every candidate and drop each column the ordering does
    // not need, so the extension is irredundant.
    let mut chosen: Vec<(TieBreaker, usize)> = candidates;
    let mut probe = positions.clone();
    probe.extend(chosen.iter().map(|(_, position)| *position));
    if !unique(&probe) {
        return Err(EvalError::new(
            "the window function cannot identify every relation row from its ORDERBY and PARTITIONBY columns; add a MATCHBY clause",
        ));
    }
    let mut index = 0usize;
    while index < chosen.len() {
        let mut without = positions.clone();
        without.extend(chosen.iter().enumerate().filter(|(other, _)| *other != index).map(|(_, (_, position))| *position));
        if unique(&without) {
            chosen.remove(index);
        } else {
            index += 1;
        }
    }
    let keys: Vec<TieBreaker> = chosen.into_iter().map(|(breaker, _)| breaker).collect();
    Ok((extended_clause(clause, &keys), None))
}

/// One relation column that can be appended as an ordering tie-breaker: a model column (resolved
/// by its recorded origin) or a derived column (resolved by its unique relation name).
#[derive(Clone, Debug, PartialEq)]
enum TieBreaker {
    Model((usize, usize)),
    Derived(String),
}

/// The relation columns that can serve as ordering tie-breakers, in schema order: model columns
/// by their recorded origins (deduplicated), and derived columns without an origin when their name
/// is unique in the relation.
fn tie_breaker_candidates(relation: &TableValue, origins: &[Option<(usize, usize)>]) -> Vec<(TieBreaker, usize)> {
    let mut candidates: Vec<(TieBreaker, usize)> = Vec::new();
    for (position, origin) in origins.iter().enumerate() {
        match origin {
            Some(origin) => {
                if candidates.iter().any(|(existing, _)| existing == &TieBreaker::Model(*origin)) {
                    continue;
                }
                candidates.push((TieBreaker::Model(*origin), position));
            }
            None => {
                let Some(column) = relation.columns.get(position) else { continue };
                let unique = relation.columns.iter().filter(|other| other.name.eq_ignore_ascii_case(&column.name)).count() == 1;
                if unique {
                    candidates.push((TieBreaker::Derived(column.name.clone()), position));
                }
            }
        }
    }
    candidates
}

/// The clause with the chosen relation columns appended as ascending `ORDERBY` keys.
fn extended_clause(mut clause: WindowClause, keys: &[TieBreaker]) -> WindowClause {
    for key in keys {
        let expr = match key {
            TieBreaker::Model((table, column)) => BoundExpr::Column { table: *table, column: *column },
            TieBreaker::Derived(name) => BoundExpr::UnqualifiedColumn { name: name.clone() },
        };
        clause.order.push(OrderKey { expr, desc: false });
    }
    clause
}

/// The current row of a window function evaluated without a row frame, identified from the outer
/// filter context. Every identifying column must be pinned to a single value; anything less leaves
/// the row unresolved, and a pin that still matches several rows is ambiguous rather than guessed.
fn pinned_entry(
    ev: &Evaluator<'_>,
    relation: &TableValue,
    clause: &WindowClause,
    entries: &[RowEntry],
    ctx: &Context,
) -> Result<Option<usize>, EvalError> {
    let mut pinned: Vec<(usize, Scalar)> = Vec::new();
    for (table, column) in identity_columns(ev, relation, clause)? {
        let Some(value) = single_filter_value(ctx, table, column) else { return Ok(None) };
        pinned.push((relation_position(ev, relation, table, column)?, value));
    }
    if pinned.is_empty() {
        let Some(lineage) = relation.lineage else { return Ok(None) };
        for (position, column) in relation.columns.iter().enumerate() {
            let Some(model_column) = ev.model().column_index(lineage, &column.name) else { return Ok(None) };
            let Some(value) = single_filter_value(ctx, lineage, model_column) else { return Ok(None) };
            pinned.push((position, value));
        }
    }
    if pinned.is_empty() {
        return Ok(None);
    }
    entry_matches(entries, &pinned)
}

/// The entries that identify the current row when there is no row frame, for `OFFSET` and a
/// relative `WINDOW`. A column the outer context does not pin takes every combination of existing
/// values the parent context holds, and the function is evaluated for each combination and unions
/// the results (the documented behavior for a missing corresponding outer column).
fn anchor_positions(
    ev: &Evaluator<'_>,
    relation: &TableValue,
    clause: &WindowClause,
    entries: &[RowEntry],
    ctx: &Context,
) -> Result<Vec<usize>, EvalError> {
    let mut columns = identity_columns(ev, relation, clause)?;
    if columns.is_empty() {
        // The clause names no identity column: the whole relation row identifies it.
        let Some(lineage) = relation.lineage else {
            return Err(EvalError::new("the window function needs a row context that identifies the current row"));
        };
        columns.extend(
            relation.columns.iter().filter_map(|column| ev.model().column_index(lineage, &column.name).map(|model_column| (lineage, model_column))),
        );
    }
    let mut pinned: Vec<((usize, usize), Scalar, usize)> = Vec::new();
    let mut open: Vec<((usize, usize), usize)> = Vec::new();
    for (table, column) in columns {
        let position = relation_position(ev, relation, table, column)?;
        match single_filter_value(ctx, table, column) {
            Some(value) => pinned.push(((table, column), value, position)),
            None => open.push(((table, column), position)),
        }
    }
    // The identity is built in this order for every lookup, so one index serves them all.
    let identity_positions: Vec<usize> = pinned.iter().map(|(_, _, position)| *position).chain(open.iter().map(|(_, position)| *position)).collect();
    let index = identity_index(entries, &identity_positions);
    if open.is_empty() {
        let identity: Vec<(usize, Scalar)> = pinned.iter().map(|(_, value, position)| (*position, value.clone())).collect();
        return Ok(indexed_match(&index, &identity)?.into_iter().collect());
    }
    let lineage = match relation.lineage {
        Some(lineage) => lineage,
        None => {
            // An origin-preserving relation without table lineage (a CROSSJOIN over ALL(table),
            // say) still names its parent table through the identity columns' recorded origins.
            let table = open
                .first()
                .map(|((table, _), _)| *table)
                .ok_or_else(|| EvalError::new("the window function needs a row context that identifies the current row"))?;
            let recorded = open
                .iter()
                .all(|((table, column), _)| (0..relation.columns.len()).any(|position| relation.column_origin(position) == Some((*table, *column))));
            if !recorded {
                return Err(EvalError::new("the window function needs a row context that identifies the current row"));
            }
            table
        }
    };
    if open.iter().any(|((table, _), _)| *table != lineage) {
        return Err(EvalError::new("the window function needs a row context that identifies the current row"));
    }
    // Every combination of the open columns' existing values in the parent context, with the
    // pinned columns fixed: a combination the parent context does not hold yields no row.
    let parent = ev.table(lineage, &ctx.filters);
    let mut seen: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
    let mut combinations: Vec<Vec<Scalar>> = Vec::new();
    for row in &parent.rows {
        // The parent table is read under the outer filters, so a pinned column of another table is
        // already enforced through relationship propagation; a pinned column of this table is
        // re-checked here.
        let keeps_pinned = pinned.iter().all(|((table, column), value, _)| {
            *table != lineage || row.get(*column).is_some_and(|candidate| identity_key(candidate) == identity_key(value))
        });
        if !keeps_pinned {
            continue;
        }
        let combination: Vec<Scalar> = open.iter().map(|((_, column), _)| row.get(*column).cloned().unwrap_or(Scalar::Blank)).collect();
        let key: Vec<ScalarKey> = combination.iter().map(identity_key).collect();
        if seen.insert(key) {
            combinations.push(combination);
        }
    }
    let mut found = Vec::new();
    for combination in combinations {
        let mut identity: Vec<(usize, Scalar)> = pinned.iter().map(|(_, value, position)| (*position, value.clone())).collect();
        for ((_, position), value) in open.iter().zip(&combination) {
            identity.push((*position, value.clone()));
        }
        if let Some(position) = indexed_match(&index, &identity)? {
            found.push(position);
        }
    }
    Ok(found)
}

/// Whether the row context holds a frame of the relation's own table, so an unresolved anchor
/// means "the outer row is not part of this relation" rather than "no usable row context".
fn frame_of_relation(relation: &TableValue, ctx: &Context) -> bool {
    match relation.lineage {
        Some(lineage) => ctx.rows.iter().any(|frame| frame.lineage == Some(lineage)),
        None => ctx.rows.last().is_some(),
    }
}

/// The single value an outer filter pins on a column; several values leave it open. A column can
/// also be pinned through a multi-column filter, which restricts it without a per-column entry.
pub(crate) fn single_filter_value(ctx: &Context, table: usize, column: usize) -> Option<Scalar> {
    let groups = ctx.filters.tuples.get(&table).filter(|groups| groups.iter().any(|group| group.columns.contains(&column)));
    let Some(groups) = groups else {
        let keys = ctx.filters.filters.get(&(table, column))?;
        if keys.len() != 1 {
            return None;
        }
        return keys.iter().next().map(ScalarKey::to_scalar);
    };
    // Every filter on the column narrows the values it admits; the column is pinned when their
    // intersection leaves exactly one.
    let mut allowed: Option<BTreeSet<ScalarKey>> = ctx.filters.filters.get(&(table, column)).map(|keys| keys.iter().map(folded_key).collect());
    for group in groups {
        let Some(position) = group.columns.iter().position(|candidate| *candidate == column) else { continue };
        let values: BTreeSet<ScalarKey> = group.rows.iter().filter_map(|row| row.get(position).map(folded_key)).collect();
        allowed = Some(match allowed {
            Some(existing) => existing.intersection(&values).cloned().collect(),
            None => values,
        });
    }
    let allowed = allowed?;
    if allowed.len() != 1 {
        return None;
    }
    allowed.into_iter().next().map(|key| key.to_scalar())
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
    if ctx.rows.is_empty() {
        // No row frame: an outer filter context can still name the current row, provided every
        // column that identifies it is pinned to a single value.
        return pinned_entry(ev, relation, clause, entries, ctx);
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
        // Columns added by table functions (no model origin) do not identify the current row; a
        // relation with no model-backed column at all still matches its derived columns by name.
        let origins = relation_column_origins(ev, relation);
        let has_model_columns = origins.iter().any(Option::is_some);
        let mut model_identity: Vec<(usize, Scalar)> = Vec::new();
        let recorded_origins = relation.origins.iter().any(Option::is_some);
        for (position, column) in relation.columns.iter().enumerate() {
            let value = if let Some((origin_table, origin_column)) = origins.get(position).copied().flatten() {
                // A mixed-origin relation's columns come from several active frames: resolve each
                // model-backed column by its recorded origin across the whole stack.
                ctx.rows.iter().rev().find_map(|candidate| candidate.get_in(origin_table, origin_column).cloned())
            } else if recorded_origins {
                // An explicitly computed column has no model origin even when the table keeps a
                // lineage; do not restore one by matching its name.
                continue;
            } else if let Some(lineage) = relation.lineage
                && frame.lineage == Some(lineage)
                && let Some(model_column) = ev.model().column_index(lineage, &column.name)
            {
                frame.get(model_column).cloned()
            } else if has_model_columns {
                continue;
            } else {
                frame.get_name(&column.name)
            };
            let Some(value) = value else {
                return Err(EvalError::new("window function could not identify the current row; add a MATCHBY clause"));
            };
            model_identity.push((position, value));
        }
        let matches_model: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                model_identity
                    .iter()
                    .all(|(position, needle)| entry.row.get(*position).is_some_and(|value| identity_key(value) == identity_key(needle)))
            })
            .map(|(index, _)| index)
            .collect();
        // The model columns alone identify the current row whenever they do: a computed column that
        // only the relation carries is then never read from the caller's frame.
        if matches_model.len() == 1 {
            return Ok(Some(matches_model[0]));
        }
        // A derived relation column appended as a tie-breaker names itself with an unqualified
        // ORDERBY key; the caller's frame carries it only when it iterates the same relation, so it
        // narrows the model matches without ever removing them all.
        let mut derived_identity: Vec<(usize, Scalar)> = Vec::new();
        for key in &clause.order {
            if let BoundExpr::UnqualifiedColumn { name } = &key.expr
                && let Some(position) = relation.columns.iter().position(|column| column.name.eq_ignore_ascii_case(name))
                && !model_identity.iter().any(|(existing, _)| *existing == position)
                && let Some(value) = frame.get_name(name)
            {
                derived_identity.push((position, value));
            }
        }
        let matches_derived: Vec<usize> = matches_model
            .iter()
            .copied()
            .filter(|&index| {
                let entry = &entries[index];
                derived_identity
                    .iter()
                    .all(|(position, needle)| entry.row.get(*position).is_some_and(|value| identity_key(value) == identity_key(needle)))
            })
            .collect();
        if matches_derived.len() == 1 {
            return Ok(Some(matches_derived[0]));
        }
        // The model columns do not identify the current row: an ordering expression does. Its value
        // was computed while sorting, so the stored value is compared instead of evaluating the
        // expression on every candidate row again.
        let expression_positions: Vec<usize> = clause
            .order
            .iter()
            .enumerate()
            .filter(|(_, key)| !matches!(key.expr, BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. }))
            .map(|(index, _)| index)
            .collect();
        let mut matches = matches_derived;
        if !expression_positions.is_empty() {
            let mut needles = Vec::with_capacity(expression_positions.len());
            for position in &expression_positions {
                needles.push(ev.eval(&clause.order[*position].expr, ctx)?);
            }
            let mut matched = BTreeSet::new();
            for (index, entry) in entries.iter().enumerate() {
                if expression_positions
                    .iter()
                    .zip(&needles)
                    .all(|(position, needle)| entry.order.get(*position).is_some_and(|value| identity_key(value) == identity_key(needle)))
                {
                    matched.insert(index);
                }
            }
            // The ordering expression narrows the derived-column matches; the intersection is what
            // identifies the current row.
            matches.retain(|index| matched.contains(index));
        }
        // The derived columns and the ordering expression together identify the current row when
        // there is no MATCHBY. Identical rows still match more than one entry, and taking the first
        // would give both the same successor: report the ambiguity instead.
        return match matches.as_slice() {
            [] => Ok(None),
            [only] => Ok(Some(*only)),
            _ => Err(EvalError::new("window function could not identify the current row; add a MATCHBY clause")),
        };
    }
    // `MATCHBY` names columns of the relation. `PARTITIONBY` is matched through the partition keys
    // `sorted_entries` computed, so a partition column of a related table needs no physical column
    // in the relation; the two partitions that hold the same `MATCHBY` value stay distinguishable.
    for (table, column) in &clause.match_by {
        needle.push(ev.eval(&BoundExpr::Column { table: *table, column: *column }, ctx)?);
    }
    let positions: Vec<usize> =
        clause.match_by.iter().map(|(table, column)| relation_position(ev, relation, *table, *column)).collect::<Result<_, _>>()?;
    let mut partition: Vec<ScalarKey> = Vec::with_capacity(clause.partitions.len());
    for (table, column) in &clause.partitions {
        let value = ev.eval(&BoundExpr::Column { table: *table, column: *column }, ctx)?;
        partition.push(folded_key(&ScalarKey::from(&value)));
    }
    let mut matching = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            entry.partition == partition
                && needle
                    .iter()
                    .enumerate()
                    .all(|(index, value)| entry.row.get(positions[index]).is_some_and(|candidate| identity_key(candidate) == identity_key(value)))
        })
        .map(|(index, _)| index);
    match (matching.next(), matching.next()) {
        (Some(index), None) => Ok(Some(index)),
        (Some(_), Some(_)) => Err(EvalError::new("the window function's MATCHBY and PARTITIONBY columns do not identify a single row")),
        (None, _) => Ok(None),
    }
}

fn relation_position(ev: &Evaluator<'_>, relation: &TableValue, table: usize, column: usize) -> Result<usize, EvalError> {
    // Two disconnected tables can expose same-named columns in one relation. Resolve the model
    // identity first; only projections without explicit origins fall back to the column name.
    if let Some(position) = (0..relation.columns.len()).find(|&index| relation.column_origin(index) == Some((table, column))) {
        return Ok(position);
    }
    // A relation with recorded model origins (or a known other lineage) does not substitute
    // another model column by name: the requested column must be present under its own origin.
    if relation.origins.iter().any(Option::is_some) || relation.lineage.is_some_and(|lineage| lineage != table) {
        return Err(EvalError::new("window column is not part of the relation"));
    }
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
    enum SearchTerm {
        Direct { column: usize, needle: Scalar },
        Related { matchers: Vec<(usize, BTreeSet<ScalarKey>)> },
    }
    let mut pairs: Vec<SearchTerm> = Vec::new();
    // Search columns of the same related table are applied together: one row of that table must
    // satisfy every criterion, so its relationship keys come from the rows that match them all.
    let mut related: BTreeMap<usize, Vec<(usize, Scalar)>> = BTreeMap::new();
    let mut index = 1;
    while index < pair_end {
        let (table, column) = column_ref(&args[index], "LOOKUPVALUE search column")?;
        let needle = ev.eval(&args[index + 1], ctx)?;
        if table == result_table {
            pairs.push(SearchTerm::Direct { column, needle });
        } else {
            related.entry(table).or_default().push((column, needle));
        }
        index += 2;
    }
    for (table, criteria) in related {
        let model = ev.model();
        let mut matchers: Vec<(usize, BTreeSet<ScalarKey>)> = Vec::new();
        let rows = ev.table(table, &FilterContext::default()).rows;
        for (relationship_index, relationship) in model.relationships.iter().enumerate() {
            let pair = (result_table.min(table), result_table.max(table));
            let allowed = match ctx.filters.lookup_selection.get(&pair) {
                Some(selected) => relationship_index == *selected,
                None => !relationship.inactive,
            };
            if !allowed || relationship.inactive && ctx.filters.lookup_selection.get(&pair) != Some(&relationship_index) {
                continue;
            }
            let flow = ctx
                .filters
                .relationships
                .get(&relationship_index)
                .copied()
                .unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
            let from = model.table_index(&relationship.from_table);
            let to = model.table_index(&relationship.to_table);
            let (result_key_name, search_key_name) = if from == Some(result_table) && to == Some(table) {
                // Result is the many side, search table the one side: a search filter propagates
                // to the result rows through one-to-many flow.
                if !flow.one_to_many {
                    continue;
                }
                (&relationship.from_column, &relationship.to_column)
            } else if from == Some(table) && to == Some(result_table) {
                if !flow.many_to_one {
                    continue;
                }
                (&relationship.to_column, &relationship.from_column)
            } else {
                continue;
            };
            let Some(result_key) = model.column_index(result_table, result_key_name) else { continue };
            let Some(search_key) = model.column_index(table, search_key_name) else { continue };
            let mut keys = BTreeSet::new();
            for row in &rows {
                if criteria.iter().all(|(column, needle)| row.get(*column).is_some_and(|value| search_equal(value, needle)))
                    && let Some(key) = row.get(search_key).map(relationship_key)
                    && !crate::value::is_nan_key(&key)
                {
                    keys.insert(key);
                }
            }
            matchers.push((result_key, keys));
        }
        if matchers.is_empty() {
            return Err(EvalError::new("LOOKUPVALUE search columns must belong to the result column's table or a related table"));
        }
        pairs.push(SearchTerm::Related { matchers });
    }
    if pairs.is_empty() {
        return Err(EvalError::new("LOOKUPVALUE needs at least one search pair"));
    }

    // The alternate is an ordinary scalar argument, so it is evaluated before the lookup: an
    // alternate that raises an error raises it even when the search finds a match.
    let alternate = match args.last() {
        Some(expr) if has_alternate => Some(ev.eval(expr, ctx)?),
        _ => None,
    };
    // The result table's own filters are cleared, but a filter on another table still propagates
    // through an active relationship: a lookup for a row the relationship excludes has no match.
    let mut visible = ctx.filters.clone();
    visible.remove_table(result_table);
    let source = ev.table(result_table, &visible);
    let mut found: Option<Scalar> = None;
    for row in &source.rows {
        let matches = pairs.iter().all(|term| match term {
            SearchTerm::Direct { column, needle } => row.get(*column).is_some_and(|value| search_equal(value, needle)),
            SearchTerm::Related { matchers } => matchers.iter().any(|(result_key, keys)| {
                row.get(*result_key).map(relationship_key).is_some_and(|key| !crate::value::is_nan_key(&key) && keys.contains(&key))
            }),
        });
        if !matches {
            continue;
        }
        let value = row.get(result_column).cloned().unwrap_or(Scalar::Blank);
        match &found {
            // The search folds text, so two results that differ only in case are the same value:
            // comparing them strictly would report an ambiguity the search never had.
            Some(previous) if !search_equal(previous, &value) => {
                return match alternate {
                    Some(value) => Ok(value),
                    None => Err(EvalError::new("LOOKUPVALUE found multiple different values; use an alternate result")),
                };
            }
            Some(_) => {}
            None => found = Some(value),
        }
    }
    match found {
        Some(value) => Ok(value),
        None => Ok(alternate.unwrap_or(Scalar::Blank)),
    }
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
    let multi_table = pairs.iter().any(|(table, _, _)| *table != search_table);
    if multi_table {
        // Every coordinate table must have a row matching its own coordinates; the cell exists
        // when the combined coordinates identify a visible row.
        let tables: BTreeSet<usize> = pairs.iter().map(|(table, _, _)| *table).collect();
        for table in tables {
            let source = ev.table(table, &FilterContext::default());
            let matched = source.rows.iter().any(|row| {
                pairs
                    .iter()
                    .filter(|(pair_table, _, _)| *pair_table == table)
                    .all(|(_, column, needle)| row.get(*column).is_some_and(|value| search_equal(value, needle)))
            });
            if !matched {
                return Err(EvalError::new(format!("{name} did not match any row")));
            }
        }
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
        // evaluator cannot infer additional columns, so the call says so instead of answering as
        // EXPLICIT.
        if behavior.eq_ignore_ascii_case("INFERRED") {
            return Err(EvalError::new("LOOKUP INFERRED behavior needs a visual shape, which this evaluator does not have"));
        }
    }

    let source = ev.table(search_table, &FilterContext::default());
    let matches: Vec<usize> = source
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            pairs
                .iter()
                .filter(|(table, _, _)| *table == search_table)
                .all(|(_, column, needle)| row.get(*column).is_some_and(|value| search_equal(value, needle)))
        })
        .map(|(index, _)| index)
        .collect();
    if matches.is_empty() {
        return Err(EvalError::new(format!("{name} did not match any row")));
    }

    let mut filters = ev.transitioned_filters(ctx);
    if totals {
        // Totals mode drops the column, tuple and membership filters and scalar provenance, but the
        // relationship overrides stay: `USERELATIONSHIP` inside the surrounding CALCULATE still
        // names the relationship the lookup reads.
        filters.clear();
    }
    let mut inherited = filters.clone();
    inherited.mark_inherited();
    filters.mark_inherited();
    for (table, column, value) in &pairs {
        // A search coordinate replaces the filter on its column, including that column's part in
        // a multi-column filter: an inherited tuple that still constrains the searched column
        // would reject every visible row. Restrictions on columns the search does not name stay.
        filters.drop_column_from_tuples(*table, *column, false);
        filters.set_argument(&inherited, *table, *column, [ScalarKey::from(value)]);
    }
    // The saved window selection gets the same lookup coordinates (and totals removals), without
    // restoring the caller's transitioned row filters, so a nested inferred window evaluates the
    // lookup cell rather than the caller's pre-lookup selection.
    let lookup_selection = ctx.window_filters.as_deref().map(|selection| {
        let mut selected = selection.clone();
        if totals {
            selected.clear();
        }
        let mut selected_inherited = selected.clone();
        selected_inherited.mark_inherited();
        selected.mark_inherited();
        for (table, column, value) in &pairs {
            selected.drop_column_from_tuples(*table, *column, false);
            selected.set_argument(&selected_inherited, *table, *column, [ScalarKey::from(value)]);
        }
        // A search coordinate replaces its column's filter, so a deferred correlation on that
        // column no longer applies to the saved selection: retire it before a nested window
        // relation validates the selection, as CALCULATE retires its replaced columns.
        let replaced: BTreeSet<(usize, usize)> = pairs.iter().map(|(table, column, _)| (*table, *column)).collect();
        selected.retire_deferred_correlations(&replaced);
        selected
    });
    // The visual coordinates are the search pairs plus every filter the call did not override, so
    // the matched rows are resolved under those coordinates and not under the unfiltered source.
    // A coordinate combination that excludes every matched row is a cell that does not exist in
    // the matrix: the documented result is BLANK, not the value of an invisible row.
    let visible = ev.table(search_table, &filters);
    let visible_rows: Vec<&Vec<Scalar>> = visible
        .rows
        .iter()
        .filter(|row| {
            pairs
                .iter()
                .filter(|(table, _, _)| *table == search_table)
                .all(|(_, column, needle)| row.get(*column).is_some_and(|value| search_equal(value, needle)))
        })
        .collect();
    // The coordinates of a lookup name one cell of the matrix. With one coordinate table the cell
    // exists when a visible row matches it; with several it exists when every coordinate table
    // holds a row that matches its own coordinates and two related coordinate tables hold rows
    // that join on their relationship. A coordinate value that exists on its own but names no cell
    // together with the other coordinates leaves the cell empty, and the check does not depend
    // on the order the pairs are written in.
    let cell_exists =
        if multi_table { !visible_rows.is_empty() && combined_coordinates_exist(ev, &filters, &pairs) } else { !visible_rows.is_empty() };

    // A result column needs a single visible row; an aggregate/measure is evaluated with the
    // search filters only, so its argument rows may be many (LOOKUP maps visual coordinates, not
    // rows).
    match &args[0] {
        BoundExpr::Column { table, column } if !multi_table && *table != search_table => {
            // Each visible fact row can reach a different related row; the result must be a single
            // value, so distinct answers are ambiguous rather than first-row-wins. The related
            // table is the same for every row, so it is read once and each relationship's key
            // index is built once instead of rescanning the dimension for every fact row.
            let related = ev.table(*table, &filters);
            let mut lookup = RelatedLookup {
                search_table,
                target_table: *table,
                target_column: *column,
                name,
                filters: &filters,
                related_table: &related,
                related_indexes: BTreeMap::new(),
            };
            let mut found: Option<Scalar> = None;
            for row in visible_rows.iter().copied() {
                let value = lookup.value(ev, row)?;
                match &found {
                    Some(previous) if !lookup_results_equal(previous, &value) => {
                        return Err(EvalError::new(format!("{name} result column matches more than one row")));
                    }
                    Some(_) => {}
                    None => found = Some(value),
                }
            }
            Ok(found.unwrap_or(Scalar::Blank))
        }
        BoundExpr::Column { table, column } => {
            if multi_table && *table != search_table {
                if !cell_exists {
                    return Ok(Scalar::Blank);
                }
                let result = ev.table(*table, &filters);
                let rows: Vec<&Vec<Scalar>> = result
                    .rows
                    .iter()
                    .filter(|row| {
                        pairs
                            .iter()
                            .filter(|(pair_table, _, _)| *pair_table == *table)
                            .all(|(_, search_column, needle)| row.get(*search_column).is_some_and(|value| search_equal(value, needle)))
                    })
                    .collect();
                return match rows.as_slice() {
                    [row] => Ok(row.get(*column).cloned().unwrap_or(Scalar::Blank)),
                    [] => Ok(Scalar::Blank),
                    _ => Err(EvalError::new(format!("{name} result column matches more than one row"))),
                };
            }
            if !cell_exists {
                return Ok(Scalar::Blank);
            }
            match visible_rows.as_slice() {
                [row] => Ok(row.get(*column).cloned().unwrap_or(Scalar::Blank)),
                [] => Ok(Scalar::Blank),
                _ => Err(EvalError::new(format!("{name} result column matches more than one row"))),
            }
        }
        expression => {
            if !cell_exists {
                Ok(Scalar::Blank)
            } else {
                // Context transition has already folded the caller's row into the search
                // coordinates; evaluate without row frames so a measure cannot transition the
                // caller's row again over those coordinates.
                let mut inner = Context {
                    filters: filters.clone(),
                    rows: Vec::new(),
                    vars: ctx.vars.clone(),
                    grouping_scope: ctx.grouping_scope.clone(),
                    window_filters: lookup_selection.map(std::rc::Rc::new).or_else(|| ctx.window_filters.clone()),
                    depth: ctx.depth,
                };
                ev.eval(expression, &mut inner)
            }
        }
    }
}

/// Whether the coordinates of a multi-table lookup name a cell that exists.
///
/// The completed lookup filters carry every search coordinate, the outer restrictions and the
/// relationship propagation between the coordinate tables. A cell exists only when every
/// coordinate table still has a visible row under those filters: an outer slicer can hide one
/// coordinate table's cell, and a relationship propagates the selected BLANK member to orphan
/// keys of the other table. The check reads the same filtered rows as the lookup result, so it
/// does not depend on the order the pairs are written in and never rescans a model table for
/// each key pair.
fn combined_coordinates_exist(ev: &Evaluator<'_>, filters: &FilterContext, pairs: &[(usize, usize, Scalar)]) -> bool {
    let mut tables: BTreeSet<usize> = BTreeSet::new();
    for (table, _, _) in pairs {
        tables.insert(*table);
    }
    tables.iter().all(|table| !ev.table(*table, filters).rows.is_empty())
}

/// Per-call state for resolving a `LOOKUP` result column through the active relationship into
/// `target_table`.
/// Per-call state for resolving a `LOOKUP` result column through the active relationship into
/// `target_table`.
struct RelatedLookup<'a> {
    search_table: usize,
    target_table: usize,
    target_column: usize,
    /// The name of the call, for the ambiguity message.
    name: &'a str,
    filters: &'a FilterContext,
    related_table: &'a TableValue,
    /// The related rows of each relationship, by the key they join on. Every row is kept: a key
    /// with two different results is ambiguous, and the first row alone would hide it.
    related_indexes: BTreeMap<usize, BTreeMap<ScalarKey, Vec<usize>>>,
}

impl RelatedLookup<'_> {
    /// Evaluates the result column for one visible search-table row, using the same
    /// active-relationship rules as `RELATED`.
    fn value(&mut self, ev: &Evaluator<'_>, row: &[Scalar]) -> Result<Scalar, EvalError> {
        let model = ev.model();
        let mut linked = false;
        let pair = (self.search_table.min(self.target_table), self.search_table.max(self.target_table));
        let selected = self.filters.lookup_selection.get(&pair).copied();
        for (index, relationship) in model.relationships.iter().enumerate() {
            // `USERELATIONSHIP` selects the lookup link even when a nested `CROSSFILTER(..., NONE)`
            // stops its propagation, exactly as `RELATED` does; without a selection only the
            // model-active links qualify.
            let allowed = match selected {
                Some(selected) => index == selected,
                None => !relationship.inactive,
            };
            if !allowed {
                continue;
            }
            // The effective flow, not the model default: `CROSSFILTER` can turn propagation off
            // while the selected many-to-one link still answers the lookup. A reverse lookup
            // keeps the flow check.
            let flow = self
                .filters
                .relationships
                .get(&index)
                .copied()
                .unwrap_or_else(|| RelationshipFlow::from_flags(relationship.inactive, relationship.bidirectional));
            let from = model.table_index(&relationship.from_table);
            let to = model.table_index(&relationship.to_table);
            let (key_column, other, other_column) = if from == Some(self.search_table) && to == Some(self.target_table) {
                (&relationship.from_column, self.target_table, &relationship.to_column)
            } else if flow.many_to_one && to == Some(self.search_table) && from == Some(self.target_table) {
                (&relationship.to_column, self.target_table, &relationship.from_column)
            } else {
                continue;
            };
            let Some(key_index) = model.column_index(self.search_table, key_column) else {
                continue;
            };
            let Some(key) = row.get(key_index) else {
                continue;
            };
            let Some(other_key) = model.column_index(other, other_column) else {
                continue;
            };
            linked = true;
            // The related row is matched under the model relationship key, the same identity
            // `RELATED` uses: text folds and the numeric variants share a key, and a NaN key joins
            // nothing, exactly as `RELATED`/`RELATEDTABLE` treat it.
            let lookup = relationship_key(key);
            if crate::value::is_nan_key(&lookup) {
                continue;
            }
            // First matching row in table order wins, and a NaN key joins nothing: build the bucket
            // once per relationship and keep the first non-NaN row for each key.
            let index = self.related_indexes.entry(index).or_insert_with(|| {
                let mut index: BTreeMap<ScalarKey, Vec<usize>> = BTreeMap::new();
                for (position, related) in self.related_table.rows.iter().enumerate() {
                    if let Some(value) = related.get(other_key) {
                        let candidate = relationship_key(value);
                        if !crate::value::is_nan_key(&candidate) {
                            index.entry(candidate).or_default().push(position);
                        }
                    }
                }
                index
            });
            if let Some(positions) = index.get(&lookup) {
                // Every related row that joins on the key is a candidate result: two rows with
                // different results make the lookup ambiguous, and the first row alone would
                // answer with a row order dependency.
                let mut result: Option<Scalar> = None;
                for position in positions {
                    let Some(value) = self.related_table.rows.get(*position).and_then(|related| related.get(self.target_column)).cloned() else {
                        return Err(EvalError::new("lookup result column is out of range"));
                    };
                    match &result {
                        Some(previous) if !lookup_results_equal(previous, &value) => {
                            return Err(EvalError::new(format!("{} result column matches more than one row", self.name)));
                        }
                        Some(_) => {}
                        None => result = Some(value),
                    }
                }
                return result.ok_or_else(|| EvalError::new("lookup result column is out of range"));
            }
        }
        // A relationship that reaches no related row answers BLANK, the way `RELATED` does; only
        // a result column with no relationship at all is an error.
        if linked { Ok(Scalar::Blank) } else { Err(EvalError::new("LOOKUP result column needs an active relationship to the search table")) }
    }
}

/// Lookup ambiguity equality: exact type/value equality, with case-folded text and without the
/// coercive cross-type comparison that treats BLANK and zero as the same result.
fn lookup_results_equal(left: &Scalar, right: &Scalar) -> bool {
    left.strict_eq(right) || matches!((left, right), (Scalar::String(left), Scalar::String(right)) if left.to_lowercase() == right.to_lowercase())
}

/// The equality a lookup search uses: text folds under the model collation, the numeric variants
/// compare by value, and BLANK is only BLANK. A blank cell is not the number zero, so a search
/// for `0` does not find a blank row.
fn search_equal(left: &Scalar, right: &Scalar) -> bool {
    match (left, right) {
        (Scalar::Blank, Scalar::Blank) => true,
        (Scalar::String(left), Scalar::String(right)) => left.to_lowercase() == right.to_lowercase(),
        (Scalar::Boolean(left), Scalar::Boolean(right)) => left == right,
        (left, right) if left.is_numeric() && right.is_numeric() => left.compare(right) == Some(Ordering::Equal),
        _ => false,
    }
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
    let effective_origins: Vec<Option<(usize, usize)>> =
        (0..table.columns.len()).map(|position| recorded_column_origin(ev, &table, position)).collect();
    let mut needle = Vec::with_capacity(args.len() - 1);
    for arg in &args[1..] {
        needle.push(ev.eval(arg, ctx)?);
    }
    let width = needle.len();
    if table.columns.len() < width {
        return Err(EvalError::new("DEPENDON needs the table to start with the listed outer columns"));
    }
    let mut rows = Vec::new();
    let mut kept_indices = Vec::new();
    for (row_index, row) in table.rows.iter().enumerate() {
        let matches = needle.iter().enumerate().all(|(index, value)| {
            let needle_key = ScalarKey::from(value);
            if crate::value::is_nan_key(&needle_key) {
                return false;
            }
            row.get(index).is_some_and(|candidate| {
                let candidate_key = ScalarKey::from(candidate);
                !crate::value::is_nan_key(&candidate_key) && folded_key(&candidate_key) == folded_key(&needle_key)
            })
        });
        if matches {
            rows.push(row[width..].to_vec());
            kept_indices.push(row_index);
        }
    }
    let origins: Vec<Option<(usize, usize)>> = effective_origins.into_iter().skip(width).collect();
    let lineage = if origins.iter().any(Option::is_some) { table.lineage } else { None };
    // A marker on a dropped leading column goes with it; the remaining positions shift down by
    // the number of removed columns, so a later lookup still reports the unavailable cell.
    Ok(TableValue::new(table.columns[width..].to_vec(), rows)
        .with_lineage_if(lineage)
        .with_column_origins(origins)
        .with_cleared_filters(table.cleared_filters.iter().copied())
        .with_projected_row_cleared_filters(&table, &kept_indices)
        .with_remapped_row_unavailable(&table, &kept_indices, |column| column.checked_sub(width)))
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
    let filter_tables = eval_filter_tables(ev, &split.filters, ctx)?;

    // Tail: either name/expression pairs (GROUPCROSSAPPLY) or a separator followed by table
    // expressions (GROUPCROSSAPPLYTABLE).
    let mut expressions: Vec<(String, BoundExpr)> = Vec::new();
    let mut scans: Vec<BoundExpr> = Vec::new();
    if table_mode {
        if let Some(mut index) = split.separator {
            while index < args.len() {
                let BoundExpr::Literal(Literal::String(_)) = &args[index] else {
                    return Err(EvalError::new(format!("{name} needs string separators before its table expressions")));
                };
                let expression =
                    args.get(index + 1).ok_or_else(|| EvalError::new(format!("{name} needs a table expression after each separator")))?;
                scans.push(expression.clone());
                index += 2;
            }
            // A separator with no following table expression is rejected.
            if split.separator.is_some() && scans.is_empty() {
                return Err(EvalError::new(format!("{name} needs a table expression after each separator")));
            }
        }
        // An omitted scan tail (two-argument overload) returns the group rows.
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

    let group_columns: Vec<TableColumn> = split
        .groups
        .iter()
        .map(|(table, column)| {
            ev.model()
                .tables
                .get(*table)
                .and_then(|table| table.columns.get(*column))
                .map(|column| TableColumn { name: column.name.clone() })
                .ok_or_else(|| EvalError::new("group-by column is out of range"))
        })
        .collect::<Result<_, _>>()?;

    // The filter tables are cross-joined first, and their values restrict the group domain before
    // the cross-join/auto-exist (GROUPCROSSAPPLYTABLE remarks); the group pin then follows so an
    // `ALL(Sales)` filter table cannot undo the grouping.
    let (base, loop_base, window_selection) = filter_context(ev, ctx, &filter_tables)?;
    let window_selection = window_selection.map(std::rc::Rc::new);
    // The selection an inferred relation restores is captured before the group's own filter is
    // installed: the group values are set per group below, so a relation read inside a group
    // expression must not see them. A saved selection keeps its own contents; without one the
    // caller's own filters (before the row transition) are the selection. Share it by `Rc`: a
    // group loop must not clone the whole filter context for every group.
    let selection = match &window_selection {
        Some(saved) => std::rc::Rc::clone(saved),
        None => {
            let mut selected = ctx.filters.clone();
            let mut inherited = selected.clone();
            inherited.mark_inherited();
            selected.mark_inherited();
            for table in &filter_tables {
                apply_table_filter(ev, table, &mut selected, &inherited)?;
            }
            std::rc::Rc::new(selected)
        }
    };
    // A filter table that spans several source tables keeps its rows together: the group domain
    // holds only the tuples the table holds, and a group restricts the remaining filter columns to
    // the values from the rows that match it.
    let correlations = filter_correlations(ev, &filter_tables);
    let correlation_indexes: Vec<CorrelationIndex> = correlations.iter().map(|correlation| correlation.index(&split.groups)).collect();
    let mut work = 0usize;
    let mut constraints = group_tuple_constraints(&base, &split.groups);
    let (correlation_constraints_list, correlation_matches) = correlation_constraints(ev, &correlations, &split.groups, &base, name, &mut work)?;
    constraints.extend(correlation_constraints_list);
    let groups: Vec<Vec<Scalar>> = group_domain(ev, &split.groups, &base, name, false, &constraints, &mut work)?;

    let mut columns = group_columns;
    let mut origins: Vec<Option<(usize, usize)>> = split.groups.iter().map(|column| Some(*column)).collect();
    let mut scan_columns: Vec<Vec<TableColumn>> = Vec::new();
    let mut scan_origins: Vec<Vec<Option<(usize, usize)>>> = Vec::new();
    let mut rows: Vec<Vec<Scalar>> = Vec::new();
    if table_mode && groups.is_empty() {
        // The group loop is the only place that collects scan headers, so an empty group domain
        // would return the group columns alone. Resolve the scan schema once from the outer
        // context so an empty result keeps the same columns, and their model origins, as a
        // non-empty one.
        for expression in &scans {
            let schema = eval_table_without_rows(ev, expression, ctx, &base, window_selection.clone())?;
            scan_columns.push(schema.columns.clone());
            scan_origins.push(table_origins(ev, &schema));
        }
    }
    let mut output_bytes = 0usize;
    for group in &groups {
        let mut filters = loop_base.clone();
        for ((table, column), value) in split.groups.iter().zip(group) {
            filters.set(*table, *column, [ScalarKey::from(value)]);
        }
        for ((correlation, index), resolved) in correlations.iter().zip(&correlation_indexes).zip(&correlation_matches) {
            let matching = match resolved {
                Some(matches) => correlation.matching_resolved(matches, group),
                None => correlation.matching(index, group),
            };
            charge_apply_work(&mut work, matching.len(), name)?;
            correlation.restrict_matching(index, &matching, &mut filters)?;
        }

        if table_mode {
            // Evaluate every scan once before charging or multiplying the product: a later empty
            // scan means the Cartesian product has no rows even when earlier scans exceed the cap.
            let mut scan_tables: Vec<TableValue> = Vec::with_capacity(scans.len());
            // The scans are retained until the join runs, so their payload is bounded before the
            // first one is stored: a wide payload repeated across scans must not exhaust memory.
            let mut retained_bytes = 0usize;
            for expression in &scans {
                let table = eval_table_without_rows(ev, expression, ctx, &filters, Some(std::rc::Rc::clone(&selection)))?;
                charge_apply_work(&mut work, table.rows.len(), name)?;
                retained_bytes = table.rows.iter().fold(retained_bytes, |total, row| total.saturating_add(row_bytes(row)));
                if retained_bytes > MAX_APPLY_BYTES {
                    return Err(EvalError::new(format!("{name} retained scan payload is too large")));
                }
                scan_tables.push(table);
            }
            for table in &scan_tables {
                if scan_columns.len() < scans.len() {
                    scan_columns.push(table.columns.clone());
                    scan_origins.push(table_origins(ev, table));
                }
            }
            if scan_tables.iter().any(|table| table.rows.is_empty()) {
                continue;
            }
            // Size the whole product, in rows and copied bytes, before any of it is allocated.
            let mut size = 1usize;
            for table in &scan_tables {
                size = size.saturating_mul(table.rows.len());
                if size > MAX_APPLY_ROWS || rows.len().saturating_add(size) > MAX_APPLY_ROWS {
                    return Err(EvalError::new(format!("{name} result is too large")));
                }
            }
            // Every row carries the group values, and each scan row repeats once per combination
            // of the other scans.
            let mut bytes = size.saturating_mul(row_bytes(group));
            for table in &scan_tables {
                let table_bytes = table.rows.iter().fold(0usize, |total, row| total.saturating_add(row_bytes(row)));
                bytes = bytes.saturating_add(table_bytes.saturating_mul(size / table.rows.len()));
            }
            output_bytes = output_bytes.saturating_add(bytes);
            if output_bytes > MAX_APPLY_BYTES {
                return Err(EvalError::new(format!("{name} result is too large to materialize")));
            }
            let mut combinations: Vec<Vec<Scalar>> = vec![Vec::new()];
            for table in &scan_tables {
                let mut next = Vec::with_capacity(combinations.len().saturating_mul(table.rows.len()));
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
                let value = eval_without_rows(ev, expression, ctx, &filters, Some(std::rc::Rc::clone(&selection)))?;
                all_blank &= value.is_blank();
                values.push(value);
            }
            // Only rows where every supplied expression is blank are dropped; a call without
            // expressions simply lists the groups.
            if !expressions.is_empty() && all_blank {
                continue;
            }
            // A computed text value repeats in every group, so the row ceiling alone does not
            // bound what the result copies.
            output_bytes = output_bytes.saturating_add(row_bytes(group)).saturating_add(row_bytes(&values));
            if output_bytes > MAX_APPLY_BYTES {
                return Err(EvalError::new(format!("{name} result is too large to materialize")));
            }
            let mut row = group.clone();
            row.extend(values);
            rows.push(row);
        }
    }
    if table_mode {
        for (group, group_origins) in scan_columns.into_iter().zip(scan_origins) {
            columns.extend(group);
            origins.extend(group_origins);
        }
    } else {
        columns.extend(expressions.iter().map(|(name, _)| TableColumn { name: name.clone() }));
        origins.extend(expressions.iter().map(|_| None));
    }
    let (sources, _) = group_sources(&split.groups);
    // Computed apply columns have no model origin: keeping the group table's lineage would let
    // downstream name fallbacks interpret a computed column as a model column of the same name.
    let lineage = (!table_mode && expressions.is_empty() && sources.len() == 1 && scans.is_empty()).then(|| sources[0]);
    Ok(TableValue::new(columns, rows).with_lineage_if(lineage).with_column_origins(origins))
}

/// Evaluates the filter-table arguments of an apply call. A `NONFILTER` wrapper is consumed here:
/// its table is still evaluated (an error inside it must not be swallowed) but never reaches the
/// filter context, exactly as the modifier documents.
fn eval_filter_tables(ev: &Evaluator<'_>, expressions: &[&BoundExpr], ctx: &mut Context) -> Result<Vec<TableValue>, EvalError> {
    let mut tables = Vec::with_capacity(expressions.len());
    for expression in expressions {
        // ALLSELECTEDAPPLY starts hidden and only activates for ALLSELECTED inside CALCULATE; the
        // evaluator has no hidden-filter state, so treating it as an ordinary filter would return
        // wrong totals. Report the unsupported modifier instead.
        if matches!(expression, BoundExpr::Call { spec, .. } if spec.name.eq_ignore_ascii_case("ALLSELECTEDAPPLY") || spec.name.eq_ignore_ascii_case("SHADOWCLUSTER") || spec.name.eq_ignore_ascii_case("ALLSELECTEDREMOVE"))
        {
            return Err(EvalError::new(
                "apply filter uses a hidden-filter modifier (ALLSELECTEDAPPLY/SHADOWCLUSTER/ALLSELECTEDREMOVE), which this evaluator does not support",
            ));
        }
        let table = support_eval_table(ev, expression, ctx)?;
        if !is_nonfilter(expression) {
            tables.push(table);
        }
    }
    Ok(tables)
}

fn is_nonfilter(expr: &BoundExpr) -> bool {
    matches!(expr, BoundExpr::Call { spec, .. } if spec.name.eq_ignore_ascii_case("NONFILTER"))
}

/// The outer context with every filter table cross-joined into it. Returns the full domain
/// context, the lighter per-group loop context, and the saved window selection. The loop context
/// omits multi-table filter projections (the correlation constraints and per-group matching
/// replace them) so cloning it per group does not copy every row of a huge filter table; the
/// domain context keeps them because relationship propagation narrows the group domain.
fn filter_context(
    ev: &Evaluator<'_>,
    ctx: &Context,
    filter_tables: &[TableValue],
) -> Result<(FilterContext, FilterContext, Option<FilterContext>), EvalError> {
    let mut filters = ev.transitioned_filters(ctx);
    let mut inherited = filters.clone();
    inherited.mark_inherited();
    filters.mark_inherited();
    let mut loop_filters = filters.clone();
    for table in filter_tables {
        let origins = filter_table_origins(ev, table);
        let sources: BTreeSet<usize> = origins.iter().map(|(_, source, _)| *source).collect();
        apply_table_filter(ev, table, &mut filters, &inherited)?;
        if sources.len() < 2 {
            apply_table_filter(ev, table, &mut loop_filters, &inherited)?;
            continue;
        }
        let mut by_source: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (_, source, column) in &origins {
            by_source.entry(*source).or_default().push(*column);
        }
        for (source, columns) in by_source {
            loop_filters.replace_columns(&inherited, source, &columns);
        }
    }
    let window_selection = if let Some(source) = ctx.window_filters.as_deref() {
        let mut selected = source.clone();
        let mut selected_inherited = selected.clone();
        selected_inherited.mark_inherited();
        selected.mark_inherited();
        for table in filter_tables {
            apply_table_filter(ev, table, &mut selected, &selected_inherited)?;
        }
        Some(selected)
    } else {
        None
    };
    Ok((filters, loop_filters, window_selection))
}

fn eval_without_rows(
    ev: &Evaluator<'_>,
    expr: &BoundExpr,
    ctx: &Context,
    filters: &FilterContext,
    window_selection: Option<std::rc::Rc<FilterContext>>,
) -> Result<Scalar, EvalError> {
    let mut inner = Context {
        filters: filters.clone(),
        rows: Vec::new(),
        vars: ctx.vars.clone(),
        grouping_scope: ctx.grouping_scope.clone(),
        window_filters: window_selection.or_else(|| ctx.window_filters.clone()),
        depth: ctx.depth,
    };
    ev.eval(expr, &mut inner)
}

fn eval_table_without_rows(
    ev: &Evaluator<'_>,
    expr: &BoundExpr,
    ctx: &Context,
    filters: &FilterContext,
    window_selection: Option<std::rc::Rc<FilterContext>>,
) -> Result<TableValue, EvalError> {
    let mut inner = Context {
        filters: filters.clone(),
        rows: Vec::new(),
        vars: ctx.vars.clone(),
        grouping_scope: ctx.grouping_scope.clone(),
        window_filters: window_selection.or_else(|| ctx.window_filters.clone()),
        depth: ctx.depth,
    };
    ev.eval_table(expr, &mut inner)
}

/// The distinct group tuples of an apply call: when `auto_exist` is set, each source table
/// contributes its own tuple domain (same-table auto-exist); otherwise each group column is its
/// own domain. The domains are cross-joined, so group columns may come from different tables.
/// Explicit tuple filters and filter-table correlations constrain the groups. Candidates are
/// generated from the indexed projections of those constraints so rejected combinations are not
/// enumerated, and both ceilings apply to the candidates kept.
fn group_domain(
    ev: &Evaluator<'_>,
    groups: &[(usize, usize)],
    filters: &FilterContext,
    name: &str,
    auto_exist: bool,
    constraints: &[GroupConstraint],
    work: &mut usize,
) -> Result<Vec<Vec<Scalar>>, EvalError> {
    let (sources, positions) = if auto_exist {
        group_sources(groups)
    } else {
        (groups.iter().map(|(table, _)| *table).collect::<Vec<_>>(), (0..groups.len()).map(|index| vec![index]).collect::<Vec<_>>())
    };
    let mut domains: Vec<Vec<Vec<Scalar>>> = Vec::with_capacity(sources.len());
    // The retained domains are kept until the candidates are expanded, so their payload is
    // charged as it is stored: a wide value repeated over many domains must not be allocated
    // before a limit stops it.
    let mut domain_bytes = 0usize;
    for (table, positions) in sources.iter().zip(&positions) {
        let columns: Vec<(usize, usize)> = positions.iter().map(|&index| groups[index]).collect();
        let domain = distinct_group_values(ev, *table, &columns, filters, name, work, &mut domain_bytes)?;
        // Any empty domain makes the product empty: stop before materializing the remaining
        // sources, so no domain allocation is retained once the result is known to be empty.
        if domain.is_empty() {
            return Ok(Vec::new());
        }
        domains.push(domain);
    }
    // Expand domains in an order where each added domain is connected by a constraint to an
    // already-placed one, so a selective correlation is applied before an unconstrained prefix
    // grows past the row cap. The final rows are restored to the original domain order below.
    let mut domain_order: Vec<usize> = Vec::with_capacity(domains.len());
    let mut placed_positions: BTreeSet<usize> = BTreeSet::new();
    let mut remaining: Vec<usize> = (0..domains.len()).collect();
    while !remaining.is_empty() {
        let pick = remaining
            .iter()
            .position(|&domain_index| {
                let own: BTreeSet<usize> = positions[domain_index].iter().copied().collect();
                own.iter().any(|position| {
                    constraints.iter().any(|constraint| {
                        constraint.positions.contains(position)
                            && constraint.positions.iter().any(|other| placed_positions.contains(other) && !own.contains(other))
                    })
                })
            })
            .unwrap_or(0);
        let domain_index = remaining.remove(pick);
        placed_positions.extend(positions[domain_index].iter().copied());
        domain_order.push(domain_index);
    }
    let mut rows: Vec<Vec<Scalar>> = vec![vec![Scalar::Blank; groups.len()]];
    // The positions of the group tuple that hold a domain value so far; the rest still hold the
    // `Blank` placeholder, which no filter row may be compared against.
    let mut filled = vec![false; groups.len()];
    let mut examined = 0usize;
    for &domain_index in &domain_order {
        let domain = &domains[domain_index];
        let positions = &positions[domain_index];
        let filled_before = filled.clone();
        for position in positions {
            filled[*position] = true;
        }
        // For this step, project every constraint onto the positions filled so far; an unset
        // position is omitted, so an actual `Blank` stays distinct from a placeholder.
        let projected: Vec<(Vec<usize>, BTreeSet<Vec<ScalarKey>>)> = constraints
            .iter()
            .map(|constraint| {
                let active: Vec<usize> =
                    constraint.positions.iter().enumerate().filter(|(_, position)| filled[**position]).map(|(index, _)| index).collect();
                let mut set = BTreeSet::new();
                for tuple in &constraint.tuples {
                    let mut key = Vec::with_capacity(active.len());
                    for &index in &active {
                        key.push(tuple[index].clone());
                    }
                    set.insert(key);
                }
                (active, set)
            })
            .collect();
        let matches_all = |group: &[Scalar]| {
            constraints.iter().zip(&projected).all(|(constraint, (active, set))| {
                let key: Vec<ScalarKey> = active.iter().map(|&index| folded_key(&ScalarKey::from(&group[constraint.positions[index]]))).collect();
                set.contains(&key)
            })
        };
        // Use the most selective constraint covering this domain as the generator, so candidate
        // extensions come from its indexed projections instead of the full Cartesian product.
        let generator = constraints
            .iter()
            .enumerate()
            .filter_map(|(constraint_index, constraint)| {
                let new_indices: Vec<usize> =
                    constraint.positions.iter().enumerate().filter(|(_, position)| positions.contains(position)).map(|(index, _)| index).collect();
                (!new_indices.is_empty()).then_some((constraint_index, new_indices))
            })
            .min_by_key(|(constraint_index, _)| constraints[*constraint_index].tuples.len());
        let mut next = Vec::new();
        let mut next_bytes = 0usize;
        if let Some((constraint_index, new_indices)) = generator {
            let constraint = &constraints[constraint_index];
            let prior_indices: Vec<usize> =
                constraint.positions.iter().enumerate().filter(|(_, position)| filled_before[**position]).map(|(index, _)| index).collect();
            let mut lookup: BTreeMap<Vec<ScalarKey>, BTreeSet<Vec<ScalarKey>>> = BTreeMap::new();
            for tuple in &constraint.tuples {
                let prior_key: Vec<ScalarKey> = prior_indices.iter().map(|&index| tuple[index].clone()).collect();
                let new_key: Vec<ScalarKey> = new_indices.iter().map(|&index| tuple[index].clone()).collect();
                lookup.entry(prior_key).or_default().insert(new_key);
            }
            let domain_new: Vec<usize> = new_indices
                .iter()
                .map(|&index| {
                    let position = constraint.positions[index];
                    positions.iter().position(|candidate| *candidate == position)
                })
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| EvalError::new(format!("{name} constraint position is outside its domain")))?;
            let mut domain_index: BTreeMap<Vec<ScalarKey>, Vec<usize>> = BTreeMap::new();
            for (index, values) in domain.iter().enumerate() {
                let key: Vec<ScalarKey> = domain_new.iter().map(|&position| folded_key(&ScalarKey::from(&values[position]))).collect();
                domain_index.entry(key).or_default().push(index);
            }
            // A sibling filter can narrow the domain far below the tuple keys; discard absent
            // keys before every prefix probes the bucket.
            lookup.retain(|_, keys| {
                keys.retain(|key| domain_index.contains_key(key));
                !keys.is_empty()
            });
            for prefix in &rows {
                let prior_key: Vec<ScalarKey> =
                    prior_indices.iter().map(|&index| folded_key(&ScalarKey::from(&prefix[constraint.positions[index]]))).collect();
                let Some(new_keys) = lookup.get(&prior_key) else { continue };
                for new_key in new_keys {
                    let Some(entries) = domain_index.get(new_key) else { continue };
                    for &entry in entries {
                        examined = examined.saturating_add(1);
                        if examined > MAX_APPLY_WORK {
                            return Err(EvalError::new(format!("{name} result is too large")));
                        }
                        let mut combined = prefix.clone();
                        for (position, value) in positions.iter().zip(&domain[entry]) {
                            combined[*position] = value.clone();
                        }
                        if !matches_all(&combined) {
                            continue;
                        }
                        if next.len() >= MAX_APPLY_ROWS {
                            return Err(EvalError::new(format!("{name} result is too large")));
                        }
                        next_bytes = next_bytes.saturating_add(row_bytes(&combined));
                        if next_bytes > MAX_APPLY_BYTES {
                            return Err(EvalError::new(format!("{name} result is too large to materialize")));
                        }
                        next.push(combined);
                    }
                }
            }
        } else {
            for prefix in &rows {
                for values in domain {
                    examined = examined.saturating_add(1);
                    if examined > MAX_APPLY_WORK {
                        return Err(EvalError::new(format!("{name} result is too large")));
                    }
                    let mut combined = prefix.clone();
                    for (position, value) in positions.iter().zip(values) {
                        combined[*position] = value.clone();
                    }
                    if !matches_all(&combined) {
                        continue;
                    }
                    if next.len() >= MAX_APPLY_ROWS {
                        return Err(EvalError::new(format!("{name} result is too large")));
                    }
                    next_bytes = next_bytes.saturating_add(row_bytes(&combined));
                    if next_bytes > MAX_APPLY_BYTES {
                        return Err(EvalError::new(format!("{name} result is too large to materialize")));
                    }
                    next.push(combined);
                }
            }
        }
        rows = next;
    }
    if domain_order.iter().enumerate().any(|(position, &domain)| position != domain) {
        let ranks: Vec<BTreeMap<Vec<ScalarKey>, usize>> = (0..domains.len())
            .map(|domain_index| {
                domains[domain_index].iter().enumerate().map(|(rank, values)| (values.iter().map(distinct_key).collect(), rank)).collect()
            })
            .collect();
        rows.sort_by_key(|row| -> Vec<usize> {
            (0..domains.len())
                .map(|domain_index| {
                    let key: Vec<ScalarKey> = positions[domain_index].iter().map(|&position| distinct_key(&row[position])).collect();
                    ranks[domain_index].get(&key).copied().unwrap_or(usize::MAX)
                })
                .collect()
        });
    }
    Ok(rows)
}

/// An explicit tuple filter or multi-source filter-table correlation projected onto the group
/// positions it constrains. `tuples` holds folded keys in the same order as `positions`.
struct GroupConstraint {
    positions: Vec<usize>,
    tuples: BTreeSet<Vec<ScalarKey>>,
}

fn group_tuple_constraints(filters: &FilterContext, groups: &[(usize, usize)]) -> Vec<GroupConstraint> {
    let mut constraints = Vec::new();
    for (table, tuple_groups) in &filters.tuples {
        for tuple in tuple_groups {
            let pairs: Vec<(usize, usize)> = tuple
                .columns
                .iter()
                .enumerate()
                .filter_map(|(offset, column)| groups.iter().position(|pair| pair == &(*table, *column)).map(|position| (offset, position)))
                .collect();
            if pairs.is_empty() {
                continue;
            }
            let positions = pairs.iter().map(|(_, position)| *position).collect();
            let tuples: BTreeSet<Vec<ScalarKey>> = tuple
                .rows
                .iter()
                .filter_map(|row| {
                    let mut key = Vec::with_capacity(pairs.len());
                    for (offset, _) in &pairs {
                        key.push(folded_key(row.get(*offset)?));
                    }
                    Some(key)
                })
                .collect();
            constraints.push(GroupConstraint { positions, tuples });
        }
    }
    constraints
}

fn correlation_constraints(
    ev: &Evaluator<'_>,
    correlations: &[FilterCorrelation],
    groups: &[(usize, usize)],
    filters: &FilterContext,
    name: &str,
    work: &mut usize,
) -> Result<(Vec<GroupConstraint>, Vec<Option<CorrelationMatches>>), EvalError> {
    let mut constraints = Vec::with_capacity(correlations.len());
    let mut matches: Vec<Option<CorrelationMatches>> = Vec::with_capacity(correlations.len());
    for correlation in correlations {
        let mut positions: Vec<usize> = Vec::new();
        let mut selectors: Vec<CorrelationSelector> = Vec::new();
        // One selector per grouped table: a direct group column pins its position from the
        // correlation row; a table with any non-group correlated column resolves all its grouped
        // columns jointly through the same model row, with the model-row lookup indexed once.
        let mut grouped_tables: Vec<usize> = Vec::new();
        for (table, _) in groups {
            if !grouped_tables.contains(table) {
                grouped_tables.push(*table);
            }
        }
        for table in grouped_tables {
            let grouped: Vec<(usize, usize)> = groups
                .iter()
                .enumerate()
                .filter(|(_, (candidate, _))| *candidate == table)
                .map(|(position, (_, column))| (position, *column))
                .collect();
            let columns: Vec<(usize, usize)> = correlation
                .columns
                .iter()
                .enumerate()
                .filter(|(_, (candidate, _))| *candidate == table)
                .map(|(index, (_, column))| (index, *column))
                .collect();
            if columns.is_empty() {
                continue;
            }
            let all_direct = columns.iter().all(|(_, column)| grouped.iter().any(|(_, group_column)| group_column == column));
            if all_direct {
                for (index, column) in columns {
                    let position = grouped
                        .iter()
                        .find(|(_, group_column)| *group_column == column)
                        .map(|(position, _)| *position)
                        .ok_or_else(|| EvalError::new(format!("{name} correlation column is not grouped")))?;
                    positions.push(position);
                    selectors.push(CorrelationSelector::Direct { column: index });
                }
                continue;
            }
            // The correlated columns of one table must come from the same model row: a pair of
            // values from different rows cannot be combined into a group tuple.
            let group_columns: Vec<usize> = grouped.iter().map(|(_, column)| *column).collect();
            for (position, _) in &grouped {
                positions.push(*position);
            }
            let visible = ev.table(table, filters);
            let rows = visible.rows.as_slice();
            // Building the projection index is real work even before any group is produced.
            charge_apply_work(work, rows.len(), name)?;
            let mut index: BTreeMap<Vec<ScalarKey>, BTreeSet<Vec<ScalarKey>>> = BTreeMap::new();
            for model_row in rows {
                let mut key = Vec::with_capacity(columns.len());
                let mut complete = true;
                for (_, column) in &columns {
                    match model_row.get(*column) {
                        Some(value) => key.push(folded_key(&ScalarKey::from(value))),
                        None => {
                            complete = false;
                            break;
                        }
                    }
                }
                if !complete {
                    continue;
                }
                let values: Vec<ScalarKey> = group_columns
                    .iter()
                    .map(|column| model_row.get(*column).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank))
                    .collect();
                index.entry(key).or_default().insert(values);
            }
            selectors.push(CorrelationSelector::Resolved { columns, index });
        }
        // A correlation with no group position leaves nothing to constrain: the group loop's
        // `restrict_matching` still applies the open columns or refuses when their pairing cannot
        // be preserved.
        if selectors.is_empty() {
            matches.push(None);
            continue;
        }
        let mut tuples: BTreeSet<Vec<ScalarKey>> = BTreeSet::new();
        let mut tuples_bytes = 0usize;
        let mut by_group: BTreeMap<Vec<ScalarKey>, BTreeSet<usize>> = BTreeMap::new();
        {
            for (row_index, row) in correlation.rows.iter().enumerate() {
                charge_apply_work(work, 1, name)?;
                let mut partial: Vec<Vec<ScalarKey>> = vec![Vec::new()];
                let mut resolvable = true;
                for selector in &selectors {
                    let values: Vec<Vec<ScalarKey>> = match selector {
                        CorrelationSelector::Direct { column } => {
                            let Some(value) = row.get(*column) else {
                                resolvable = false;
                                break;
                            };
                            vec![vec![folded_key(&ScalarKey::from(value))]]
                        }
                        CorrelationSelector::Resolved { columns, index } => {
                            let mut key = Vec::with_capacity(columns.len());
                            for (column, _) in columns {
                                let Some(value) = row.get(*column) else {
                                    resolvable = false;
                                    break;
                                };
                                key.push(folded_key(&ScalarKey::from(value)));
                            }
                            if !resolvable {
                                break;
                            }
                            match index.get(&key) {
                                Some(found) if !found.is_empty() => found.iter().cloned().collect(),
                                _ => {
                                    resolvable = false;
                                    break;
                                }
                            }
                        }
                    };
                    let mut combined = Vec::new();
                    let mut combined_bytes = 0usize;
                    if values.len() > 1 {
                        charge_apply_work(work, values.len().saturating_mul(partial.len()), name)?;
                    }
                    for prefix in &partial {
                        for value in &values {
                            let bytes: usize = prefix.iter().chain(value.iter()).fold(0usize, |total, key| {
                                total.saturating_add(match key {
                                    ScalarKey::String(text) => text.len() + 24,
                                    _ => 32,
                                })
                            });
                            if combined_bytes.saturating_add(bytes) > MAX_APPLY_BYTES {
                                return Err(EvalError::new(format!("{name} result is too large to materialize")));
                            }
                            let mut next = prefix.clone();
                            next.extend(value.iter().cloned());
                            if next.len() > MAX_APPLY_ROWS {
                                return Err(EvalError::new(format!("{name} result is too large")));
                            }
                            combined_bytes = combined_bytes.saturating_add(bytes);
                            combined.push(next);
                            if combined.len() > MAX_APPLY_ROWS {
                                return Err(EvalError::new(format!("{name} result is too large")));
                            }
                        }
                    }
                    partial = combined;
                    if partial.is_empty() {
                        resolvable = false;
                        break;
                    }
                }
                if resolvable {
                    let partial_bytes: usize = partial.iter().flat_map(|tuple| tuple.iter()).fold(0usize, |total, key| {
                        total.saturating_add(match key {
                            ScalarKey::String(text) => text.len() + 24,
                            _ => 32,
                        })
                    });
                    if tuples_bytes.saturating_add(partial_bytes) > MAX_APPLY_BYTES {
                        return Err(EvalError::new(format!("{name} result is too large to materialize")));
                    }
                    tuples_bytes = tuples_bytes.saturating_add(partial_bytes);
                    for tuple in &partial {
                        by_group.entry(tuple.clone()).or_default().insert(row_index);
                    }
                    tuples.extend(partial);
                    if tuples.len() > MAX_APPLY_ROWS {
                        return Err(EvalError::new(format!("{name} result is too large")));
                    }
                }
            }
        }
        constraints.push(GroupConstraint { positions: positions.clone(), tuples });
        matches.push(Some(CorrelationMatches { positions, by_group }));
    }
    Ok((constraints, matches))
}

/// For one correlation, the group positions its selectors pin and the correlation rows that
/// admit each folded group tuple at those positions.
struct CorrelationMatches {
    positions: Vec<usize>,
    by_group: BTreeMap<Vec<ScalarKey>, BTreeSet<usize>>,
}

/// One selector of a correlation constraint, projected onto the group positions it constrains.
enum CorrelationSelector {
    /// The correlation column is itself a group column; its row value pins the group position.
    Direct { column: usize },
    /// The table carries non-group correlated columns: the grouped values are resolved jointly
    /// through the model row that matches every correlated column.
    Resolved { columns: Vec<(usize, usize)>, index: BTreeMap<Vec<ScalarKey>, BTreeSet<Vec<ScalarKey>>> },
}

/// The source tables of the group-by columns, with the positions of their columns in the group
/// tuple, in first-use order.
fn group_sources(groups: &[(usize, usize)]) -> (Vec<usize>, Vec<Vec<usize>>) {
    let mut sources = Vec::new();
    for (table, _) in groups {
        if !sources.contains(table) {
            sources.push(*table);
        }
    }
    let positions = sources
        .iter()
        .map(|table| groups.iter().enumerate().filter(|(_, (candidate, _))| candidate == table).map(|(index, _)| index).collect())
        .collect();
    (sources, positions)
}

/// The distinct value tuples `columns` takes over the rows of `table` that survive `filters`.
fn distinct_group_values(
    ev: &Evaluator<'_>,
    table: usize,
    columns: &[(usize, usize)],
    filters: &FilterContext,
    name: &str,
    work: &mut usize,
    bytes: &mut usize,
) -> Result<Vec<Vec<Scalar>>, EvalError> {
    // The materialized source is transient and already bounded by the model; what a later empty
    // domain or candidate cap does not govern is the retained clone of every distinct group tuple.
    // Each new tuple is charged before it is retained, so an oversized domain stops without
    // filling `seen` and `values` first.
    let source = ev.table(table, filters);
    let mut seen = BTreeSet::new();
    let mut values = Vec::new();
    for row in &source.rows {
        let mut group = Vec::with_capacity(columns.len());
        for (_, column) in columns {
            let Some(value) = row.get(*column) else { continue };
            group.push(value.clone());
        }
        if group.len() != columns.len() {
            continue;
        }
        let key: Vec<ScalarKey> = group.iter().map(|value| folded_key(&ScalarKey::from(value))).collect();
        if !seen.contains(&key) {
            charge_apply_work(work, 1, name)?;
            // The retained domain is kept until the candidates are expanded, so its payload is
            // charged as each value is retained: a wide value repeated over many domains must
            // not be allocated before a limit stops it.
            *bytes = bytes.saturating_add(crate::eval::row_bytes(&group));
            if *bytes > MAX_APPLY_BYTES {
                return Err(EvalError::new(format!("{name} result is too large to materialize")));
            }
            seen.insert(key);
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
    let filter_tables = eval_filter_tables(ev, &split.filters, ctx)?;
    let scans: Vec<BoundExpr> = args[separator + 1..].to_vec();
    if scans.iter().any(|scan| matches!(scan, BoundExpr::Literal(Literal::String(_)))) {
        return Err(EvalError::new("FILTERCLUSTER accepts table scans only after the separator"));
    }

    let group_columns: Vec<TableColumn> = split
        .groups
        .iter()
        .map(|(table, column)| {
            ev.model()
                .tables
                .get(*table)
                .and_then(|table| table.columns.get(*column))
                .map(|column| TableColumn { name: column.name.clone() })
                .ok_or_else(|| EvalError::new("group-by column is out of range"))
        })
        .collect::<Result<_, _>>()?;
    // The filter tables gate the group domain, and every scan runs in their context. The scans
    // are then natural-joined and grouped, so a group is returned once when the join has a row,
    // and the scan payload never reaches the result (FILTERCLUSTER return value).
    let (base, loop_base, window_selection) = filter_context(ev, ctx, &filter_tables)?;
    let window_selection = window_selection.map(std::rc::Rc::new);
    // A filter table that spans several source tables keeps its rows together: the group domain
    // holds only the tuples the table holds, and a group restricts the remaining filter columns to
    // the values from the rows that match it.
    let correlations = filter_correlations(ev, &filter_tables);
    let correlation_indexes: Vec<CorrelationIndex> = correlations.iter().map(|correlation| correlation.index(&split.groups)).collect();
    let mut work = 0usize;
    let (constraints, correlation_matches) = correlation_constraints(ev, &correlations, &split.groups, &base, "FILTERCLUSTER", &mut work)?;
    let groups: Vec<Vec<Scalar>> = group_domain(ev, &split.groups, &base, "FILTERCLUSTER", true, &constraints, &mut work)?;
    let mut rows = Vec::new();
    for group in &groups {
        let mut filters = loop_base.clone();
        for ((table, column), value) in split.groups.iter().zip(group) {
            filters.set(*table, *column, [ScalarKey::from(value)]);
        }
        for ((correlation, index), resolved) in correlations.iter().zip(&correlation_indexes).zip(&correlation_matches) {
            let matching = match resolved {
                Some(matches) => correlation.matching_resolved(matches, group),
                None => correlation.matching(index, group),
            };
            charge_apply_work(&mut work, matching.len(), "FILTERCLUSTER")?;
            correlation.restrict_matching(index, &matching, &mut filters)?;
        }
        if !join_scans(ev, &scans, ctx, &filters, window_selection.clone(), &mut work)?.rows.is_empty() {
            rows.push(group.clone());
        }
    }
    // Only the group columns are exposed, still attached to their model columns so a cluster
    // passed to an enclosing apply restricts it instead of being ignored.
    let origins: Vec<Option<(usize, usize)>> = split.groups.iter().map(|column| Some(*column)).collect();
    let (sources, _) = group_sources(&split.groups);
    let lineage = if sources.len() == 1 { sources.first().copied() } else { None };
    Ok(TableValue::new(group_columns, rows).with_lineage_if(lineage).with_column_origins(origins))
}

/// Evaluates the FILTERCLUSTER scans under `filters` and natural-joins them: rows pair when every
/// common column holds an equal value, and different payload columns are carried rather than
/// rejected.
fn join_scans(
    ev: &Evaluator<'_>,
    scans: &[BoundExpr],
    ctx: &mut Context,
    filters: &FilterContext,
    window_selection: Option<std::rc::Rc<FilterContext>>,
    work: &mut usize,
) -> Result<TableValue, EvalError> {
    let mut tables = Vec::with_capacity(scans.len());
    let mut retained_bytes = 0usize;
    for scan in scans {
        let table = eval_table_with(ev, scan, ctx, filters, window_selection.clone())?;
        // Materializing the scan and indexing it for the join is per-group work even when the
        // keys never match and no output row is produced: charge it against the call's allowance.
        charge_apply_work(work, table.rows.len(), "FILTERCLUSTER")?;
        // Scans are retained until a later empty scan is found, so bound the owned payload they
        // hold before storing each one instead of waiting for the join's own byte guard.
        retained_bytes = table.rows.iter().fold(retained_bytes, |total, row| total.saturating_add(row_bytes(row)));
        if retained_bytes > MAX_APPLY_BYTES {
            return Err(EvalError::new("FILTERCLUSTER retained scan payload is too large"));
        }
        tables.push(table);
    }
    // An empty scan makes the whole natural join empty: stop before materializing any join
    // prefix, so a large product of earlier scans never exceeds the row cap unnecessarily.
    if tables.iter().any(|table| table.rows.is_empty()) {
        let mut columns = tables.first().map(|first| first.columns.clone()).unwrap_or_default();
        for scan_table in &tables[1..] {
            for column in &scan_table.columns {
                if columns.iter().any(|existing| existing.name.eq_ignore_ascii_case(&column.name)) {
                    continue;
                }
                columns.push(column.clone());
            }
        }
        return Ok(TableValue::new(columns, Vec::new()));
    }
    let mut joined: Option<TableValue> = None;
    for table in tables {
        joined = Some(match joined {
            None => table,
            Some(prefix) => {
                charge_apply_work(work, prefix.rows.len().saturating_add(table.rows.len()), "FILTERCLUSTER")?;
                natural_join(prefix, table)?
            }
        });
    }
    Ok(joined.unwrap_or_else(|| TableValue::new(Vec::new(), Vec::new())))
}

/// The filter-removal provenance of several source tables, deduplicated in source order.
pub(crate) fn cleared_filters_of<'a>(sources: impl IntoIterator<Item = &'a TableValue>) -> Vec<(usize, usize)> {
    let mut cleared: Vec<(usize, usize)> = Vec::new();
    for source in sources {
        for pair in &source.cleared_filters {
            if !cleared.contains(pair) {
                cleared.push(*pair);
            }
        }
    }
    cleared
}

/// Natural join of two scans: only the columns they share must agree, so compatible projections
/// of the same rows pair while their different payload columns are both carried.
fn natural_join(left: TableValue, right: TableValue) -> Result<TableValue, EvalError> {
    let common: Vec<(usize, usize)> = left
        .columns
        .iter()
        .enumerate()
        .filter_map(|(left_index, column)| right.column_index(&column.name).map(|right_index| (left_index, right_index)))
        .collect();
    let extra: Vec<usize> = (0..right.columns.len()).filter(|right_index| !common.iter().any(|(_, index)| index == right_index)).collect();
    let mut columns = left.columns.clone();
    columns.extend(extra.iter().map(|index| right.columns[*index].clone()));
    // Index the right rows by their common keys using the join's equality rule. Two scans with
    // disjoint keys no longer compare every pair; a key with many matches still hits the cap.
    let mut index: BTreeMap<Vec<ScalarKey>, Vec<usize>> = BTreeMap::new();
    for (right_index, right_row) in right.rows.iter().enumerate() {
        let key: Vec<ScalarKey> =
            common.iter().map(|(_, right_column)| right_row.get(*right_column).map(distinct_key).unwrap_or(ScalarKey::Blank)).collect();
        if key.iter().any(crate::value::is_nan_key) {
            continue;
        }
        index.entry(key).or_default().push(right_index);
    }
    let mut rows = Vec::new();
    let mut output_bytes = 0usize;
    for left_row in &left.rows {
        let key: Vec<ScalarKey> =
            common.iter().map(|(left_column, _)| left_row.get(*left_column).map(distinct_key).unwrap_or(ScalarKey::Blank)).collect();
        if key.iter().any(crate::value::is_nan_key) {
            continue;
        }
        let Some(indices) = index.get(&key) else { continue };
        let left_bytes = row_bytes(left_row);
        for &right_index in indices {
            let right_row = &right.rows[right_index];
            // Charge the copied cells before cloning them: a row ceiling alone does not bound the
            // text a match repeats.
            let extra_bytes = extra.iter().fold(0usize, |total, index| total.saturating_add(right_row.get(*index).map_or(32, scalar_bytes)));
            output_bytes = output_bytes.saturating_add(left_bytes).saturating_add(extra_bytes);
            if output_bytes > MAX_APPLY_BYTES {
                return Err(EvalError::new("FILTERCLUSTER result is too large to materialize"));
            }
            let mut row = left_row.clone();
            row.extend(extra.iter().map(|index| right_row.get(*index).cloned().unwrap_or(Scalar::Blank)));
            rows.push(row);
            if rows.len() > MAX_APPLY_ROWS {
                return Err(EvalError::new("FILTERCLUSTER result is too large"));
            }
        }
    }
    Ok(TableValue::new(columns, rows).with_cleared_filters(cleared_filters_of([&left, &right])))
}

/// Applies a table expression as a CALCULATE filter: every column it carries restricts the model
/// column it came from. A base table maps its columns through its lineage and name (a table
/// expression can expose a subset or a reordering: VALUES, DATESMTD, SELECTCOLUMNS); a derived
/// table records each output column's model column in its origins and may mix tables (a
/// FILTERCLUSTER over several sources), so each source table gets its own restriction.
fn apply_table_filter(ev: &Evaluator<'_>, table: &TableValue, filters: &mut FilterContext, inherited: &FilterContext) -> Result<(), EvalError> {
    let resolved = filter_table_origins(ev, table);
    let mut sources: Vec<usize> = Vec::new();
    for (_, source, _) in &resolved {
        if !sources.contains(source) {
            sources.push(*source);
        }
    }
    for source in sources {
        let members: Vec<(usize, usize)> =
            resolved.iter().filter(|(_, candidate, _)| *candidate == source).map(|(position, _, model_column)| (*position, *model_column)).collect();
        if members.len() > 1 {
            // A multi-column filter table is a set of rows: projecting it into independent column
            // sets would admit combinations the table never held. It replaces the inherited
            // filters on its own columns, exactly as the single-column branch and the CALCULATE
            // paths do.
            let columns: Vec<usize> = members.iter().map(|(_, model_column)| *model_column).collect();
            filters.replace_columns(inherited, source, &columns);
            let rows = table.rows.iter().map(|row| members.iter().filter_map(|(position, _)| row.get(*position)).map(distinct_key).collect());
            filters.push_tuples(source, columns, rows)?;
        } else if let Some((position, model_column)) = members.first() {
            let keys: BTreeSet<ScalarKey> = table.rows.iter().filter_map(|row| row.get(*position)).map(ScalarKey::from).collect();
            // Two filter tables of one call restrict the same column: they are ANDed, so the
            // second one intersects the first instead of replacing it. A filter the call
            // inherited is replaced, as a CALCULATE filter argument replaces it.
            filters.set_argument(inherited, source, *model_column, keys);
        }
    }
    Ok(())
}

/// The model column each output column of a filter table came from: the recorded origin first,
/// the table's lineage second, and the name of the column last.
fn recorded_column_origin(ev: &Evaluator<'_>, table: &TableValue, position: usize) -> Option<(usize, usize)> {
    if let Some(origin) = table.column_origin(position) {
        return Some(origin);
    }
    if table.origins.iter().any(Option::is_some) {
        return None;
    }
    let column = table.columns.get(position)?;
    let lineage = table.lineage?;
    ev.model().column_index(lineage, &column.name).map(|model_column| (lineage, model_column))
}

fn filter_table_origins(ev: &Evaluator<'_>, table: &TableValue) -> Vec<(usize, usize, usize)> {
    let mut resolved: Vec<(usize, usize, usize)> = Vec::new();
    for position in 0..table.columns.len() {
        if let Some((source, model_column)) = recorded_column_origin(ev, table, position) {
            resolved.push((position, source, model_column));
        }
    }
    resolved
}

/// The model origin of each output column of a derived table, for result tables that keep the
/// source column identities.
fn table_origins(ev: &Evaluator<'_>, table: &TableValue) -> Vec<Option<(usize, usize)>> {
    (0..table.columns.len()).map(|position| recorded_column_origin(ev, table, position)).collect()
}

/// A filter table whose columns come from more than one source table: its rows are correlated
/// tuples, so the group domain must contain only the tuples the table holds and each group must
/// restrict the remaining filter columns to the values from the tuples that match it.
struct FilterCorrelation {
    /// `(source table, model column)` of each position in `rows`.
    columns: Vec<(usize, usize)>,
    /// The table's rows projected onto `columns`.
    rows: Vec<Vec<Scalar>>,
}

/// A correlation indexed by the group columns it carries: each surviving group looks up only the
/// tuples that can match it, so the original filter-table rows are walked once per call instead
/// of once per group.
struct CorrelationIndex {
    /// `(correlation column index, group position)` of every correlation column that is a group
    /// column, in correlation column order.
    group_columns: Vec<(usize, usize)>,
    /// The correlation columns the groups do not pin, kept together per source table.
    by_table: Vec<(usize, Vec<(usize, usize)>)>,
    /// Folded group values of each correlation row.
    by_key: BTreeMap<Vec<ScalarKey>, Vec<usize>>,
}

impl FilterCorrelation {
    fn index(&self, groups: &[(usize, usize)]) -> CorrelationIndex {
        let mut group_columns = Vec::new();
        let mut by_table: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
        for (index, (table, column)) in self.columns.iter().enumerate() {
            if let Some(position) = groups.iter().position(|candidate| candidate == &(*table, *column)) {
                group_columns.push((index, position));
            } else {
                by_table.entry(*table).or_default().push((index, *column));
            }
        }
        let mut by_key: BTreeMap<Vec<ScalarKey>, Vec<usize>> = BTreeMap::new();
        for (row_index, row) in self.rows.iter().enumerate() {
            let mut key = Vec::with_capacity(group_columns.len());
            for &(column, _) in &group_columns {
                let Some(value) = row.get(column) else {
                    key.clear();
                    break;
                };
                key.push(folded_key(&ScalarKey::from(value)));
            }
            if key.len() == group_columns.len() {
                by_key.entry(key).or_default().push(row_index);
            }
        }
        CorrelationIndex { group_columns, by_table: by_table.into_iter().collect(), by_key }
    }

    /// The correlation tuples agreeing with `group` on the columns the correlation carries.
    fn matching<'a>(&'a self, index: &CorrelationIndex, group: &[Scalar]) -> Vec<&'a Vec<Scalar>> {
        let mut key = Vec::with_capacity(index.group_columns.len());
        for &(_, position) in &index.group_columns {
            let Some(value) = group.get(position) else { return Vec::new() };
            key.push(folded_key(&ScalarKey::from(value)));
        }
        index.by_key.get(&key).map(|rows| rows.iter().map(|&row| &self.rows[row]).collect()).unwrap_or_default()
    }

    /// The correlation tuples whose resolved selectors admit `group`, used when the grouped label
    /// is not itself a correlation column and resolves through its model rows.
    fn matching_resolved<'a>(&'a self, matches: &CorrelationMatches, group: &[Scalar]) -> Vec<&'a Vec<Scalar>> {
        let mut key = Vec::with_capacity(matches.positions.len());
        for &position in &matches.positions {
            let Some(value) = group.get(position) else { return Vec::new() };
            key.push(folded_key(&ScalarKey::from(value)));
        }
        matches.by_group.get(&key).map(|rows| rows.iter().map(|&row| &self.rows[row]).collect()).unwrap_or_default()
    }

    /// Restricts the filters on columns the group does not pin to the values the matching tuples
    /// hold, intersecting with the filters already installed so separate filter tables still AND.
    /// Several remaining columns of one table stay together as one tuple filter, so a pair the
    /// matching rows never held is not admitted.
    fn restrict_matching(&self, index: &CorrelationIndex, matching: &[&Vec<Scalar>], filters: &mut FilterContext) -> Result<(), EvalError> {
        // The correlation ties the columns of several tables together, and the restriction below
        // can only keep one table's columns together (a tuple filter) or restrict a single column.
        // When the groups leave columns of two tables unpinned, the pairing between the tables is
        // lost unless the matching tuples are the full product of their per-table projections (a
        // single tuple or an uncorrelated grid): otherwise the per-table restrictions would admit
        // combinations the filter never held, so the call is refused instead of answering outside
        // the correlation it was given.
        if index.by_table.len() > 1 && !matching.is_empty() {
            let rows: Vec<&[Scalar]> = matching.iter().map(|row| row.as_slice()).collect();
            let open: Vec<Vec<usize>> = index.by_table.iter().map(|(_, columns)| columns.iter().map(|(position, _)| *position).collect()).collect();
            if !crate::eval::rows_are_product_of_projections(&rows, &open) {
                return Err(EvalError::new(
                    "a filter table that correlates columns of several tables cannot be applied while the groups leave columns of more than one table open",
                ));
            }
        }
        for (table, columns) in &index.by_table {
            if columns.len() > 1 {
                let model_columns: Vec<usize> = columns.iter().map(|(_, column)| *column).collect();
                let rows: Vec<Vec<ScalarKey>> = matching
                    .iter()
                    .map(|row| columns.iter().filter_map(|(index, _)| row.get(*index)).map(distinct_key).collect())
                    .filter(|row: &Vec<ScalarKey>| row.len() == columns.len())
                    .collect();
                filters.push_tuples(*table, model_columns, rows.into_iter())?;
            } else if let Some((index, column)) = columns.first() {
                // Keep the raw variant of the first matching row so a direct column read rebuilds
                // the original scalar (`column_value`); matching folds both sides under the model
                // collation.
                let mut values: BTreeSet<ScalarKey> = BTreeSet::new();
                let mut seen: BTreeSet<ScalarKey> = BTreeSet::new();
                for key in matching.iter().filter_map(|row| row.get(*index)).map(ScalarKey::from) {
                    if seen.insert(folded_key(&key)) {
                        values.insert(key);
                    }
                }
                // Keep the narrowed raw representatives: `existing` may hold several spellings of
                // one folded value, while `values` already holds one key per folded value, which
                // a direct column read requires. The context folds the restriction into a
                // membership on the column, when it has one.
                filters.intersect_column((*table, *column), values);
            }
        }
        Ok(())
    }
}

/// The filter tables whose columns come from more than one source table. A single-source filter
/// table keeps its columns together through the tuple filter; only a multi-source table needs a
/// correlation here.
fn filter_correlations(ev: &Evaluator<'_>, tables: &[TableValue]) -> Vec<FilterCorrelation> {
    let mut correlations = Vec::new();
    for table in tables {
        let origins = filter_table_origins(ev, table);
        let sources: BTreeSet<usize> = origins.iter().map(|(_, source, _)| *source).collect();
        if sources.len() < 2 {
            continue;
        }
        let columns: Vec<(usize, usize)> = origins.iter().map(|(_, source, column)| (*source, *column)).collect();
        let rows: Vec<Vec<Scalar>> = table
            .rows
            .iter()
            .filter_map(|row| {
                let values: Vec<Scalar> = origins.iter().filter_map(|(position, _, _)| row.get(*position).cloned()).collect();
                // A row that does not carry every covered value names no tuple.
                (values.len() == origins.len()).then_some(values)
            })
            .collect();
        correlations.push(FilterCorrelation { columns, rows });
    }
    correlations
}

fn eval_table_with(
    ev: &Evaluator<'_>,
    expr: &BoundExpr,
    ctx: &mut Context,
    filters: &FilterContext,
    window_selection: Option<std::rc::Rc<FilterContext>>,
) -> Result<TableValue, EvalError> {
    let saved = std::mem::replace(&mut ctx.filters, filters.clone());
    let saved_window = ctx.window_filters.clone();
    if let Some(selected) = window_selection {
        ctx.window_filters = Some(selected);
    }
    let result = support_eval_table(ev, expr, ctx);
    ctx.filters = saved;
    ctx.window_filters = saved_window;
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
