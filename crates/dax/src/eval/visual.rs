//! Visual-calculation functions.
//!
//! Visual calculations run over an ordered visual frame rather than over an arbitrary filter
//! context. The evaluator has no pivot engine, so the "visual row" is the innermost row frame of
//! the current evaluation (the row produced by an iterator such as `ADDCOLUMNS`, `FILTER` or
//! `SUMX`). The axis is that frame's model table restricted by the current filter context, in
//! model order; the current position is found by matching the frame's model columns against the
//! axis rows.
//!
//! `FIRST` and `LAST` honour the `ORDERBY` clause (each key's direction) and the `blanks`
//! placement. Without `ORDERBY` they sort by ascending model-table columns, which is this flat
//! axis's approximation of the documented "sorted by the grouping columns on the default axis"
//! (<https://learn.microsoft.com/dax/first-function-dax>,
//! <https://learn.microsoft.com/dax/last-function-dax>): a real visual's grouping columns can
//! order differently and select another row. The other navigation and aggregate functions accept
//! `orderBy`/`blanks` and keep model order; an omitted or `KEEP` ordering also keeps model order,
//! while an explicit ordering is applied. `reset` is a no-op for the zero, BLANK and `NONE` values
//! the flat axis has nothing to reset by; every other reset needs a column hierarchy the flat axis
//! does not model, so it is reported as an error.

use std::cell::Cell;
use std::cmp::Ordering;

use super::support::model_row_frame;
use super::*;

/// Error text shared by every function that needs a visual row. The contract asks for a
/// documented "no visual frame" error when a visual calculation runs outside a visual row.
const NO_FRAME: &str = "visual calculation requires a visual frame, but the current context has no row";

/// Hard cap on the visual-calculation steps one evaluation may spend, mirroring the
/// `MAX_GROUP_ROWS` cap of the grouping functions. Every call materializes the whole
/// axis and scans it, and inside a row iterator (`ADDCOLUMNS`, `FILTER`, `SUMX`) that happens once
/// per row, so an N-row table otherwise costs O(N²) row copies; the navigation functions add up to
/// N evaluations per row on top. Each call is charged one step per axis row it materializes and
/// scans plus one step per position it evaluates (the requested `MOVINGAVERAGE` window size, so an
/// explicit huge window is rejected without touching the axis), and the call that would cross the
/// budget fails instead of doing the work.
const MAX_VISUAL_STEPS: usize = 10_000_000;

thread_local! {
    /// Steps charged by visual-function calls in the current evaluation. Evaluation is
    /// single-threaded, so a thread-local counter is enough; it is not observable through the
    /// public API because it only bounds work.
    static VISUAL_STEPS: Cell<usize> = const { Cell::new(0) };
}

/// Starts a fresh visual step budget at the beginning of one top-level evaluation.
///
/// Visual functions run inside row iterators, so how often they are called is a property of the
/// evaluation, not of the call: `ADDCOLUMNS(Sales, "R", RUNNINGSUM([Total]))` calls `RUNNINGSUM`
/// once per row. The budget must therefore be scoped to the evaluation. The row position cannot
/// provide that boundary: duplicate axis rows all match position 0 and would restart the budget
/// repeatedly, while an iterator over a filtered subset never visits position 0 and would inherit
/// the steps of an earlier evaluation on the same thread. `Evaluator::evaluate`,
/// `evaluate_with`, `evaluate_table` and `evaluate_measure` are the places where a top-level
/// evaluation begins, so they reset the budget here; every visual call of that evaluation then
/// accumulates into the same counter.
pub(crate) fn reset_budget() {
    VISUAL_STEPS.with(|steps| steps.set(0));
}

/// Charges `steps` of visual-calculation work to the current evaluation's budget.
///
/// The charge happens before the work it pays for, so a call that would cross the budget fails
/// without materializing the axis or evaluating a window.
fn charge(name: &str, steps: usize) -> Result<(), EvalError> {
    let spent = VISUAL_STEPS.with(|budget| {
        let spent = budget.get().saturating_add(steps);
        // Record a rejected charge too: an iterator that catches the error with `IFERROR` must
        // not be able to spend the same budget again on the next row.
        budget.set(spent);
        spent
    });
    if spent > MAX_VISUAL_STEPS {
        return Err(EvalError::new(format!("{name} would exceed the {MAX_VISUAL_STEPS}-step visual calculation budget")));
    }
    Ok(())
}

/// The ordered axis a visual calculation navigates, plus the position of the current row.
struct Axis {
    table: usize,
    columns: Vec<TableColumn>,
    rows: Vec<Vec<Scalar>>,
    /// The original model row index of each axis row; reordered by OrderBy clauses.
    source_positions: Vec<usize>,
    current: usize,
    /// The fingerprint of the model-order axis before any OrderBy reordering.
    model_fingerprint: u64,
    /// The fingerprint of `rows`, computed once when the axis is built: every position evaluated
    /// against this axis would otherwise re-hash every cell of it.
    fingerprint: u64,
    /// The names of the computed columns the iterated table added, and their values for each axis
    /// row when the flat axis can supply them.
    extra_columns: Vec<String>,
    extra_rows: Vec<Option<Vec<Scalar>>>,
    /// For each axis row, the indices of `extra_columns` whose value the row cannot supply.
    extra_unavailable: Vec<Vec<usize>>,
    /// Cached table carrying the model columns plus computed columns, rebuilt after visual ordering.
    computed_table: std::cell::RefCell<Option<std::rc::Rc<TableValue>>>,
}

/// Resolves the model table of the innermost row frame, rejecting callers without one.
fn frame_table(ctx: &Context) -> Result<usize, EvalError> {
    let frame = ctx.rows.last().ok_or_else(|| EvalError::new(NO_FRAME))?;
    frame.lineage.ok_or_else(|| EvalError::new(NO_FRAME))
}

/// Builds the axis from the current filter context. With `locate`, it also locates the current
/// frame on the axis; `FIRST`/`LAST` only need the ordered axis and never read the position, so
/// they build it without matching (an axis with duplicate keys is fine for them).
fn axis(ev: &Evaluator<'_>, ctx: &Context, name: &str, locate: bool) -> Result<Axis, EvalError> {
    let Some(frame) = ctx.rows.last() else { return Err(EvalError::new(NO_FRAME)) };
    let Some(table) = frame.lineage else { return Err(EvalError::new(NO_FRAME)) };
    // An exhausted budget must fail before the axis is materialized, or an `IFERROR` inside an
    // iterator would materialize a fresh axis for every later row.
    charge(name, 0)?;
    let (value, blank_passes) = ev.table_with_blank(table, &ctx.filters, &mut std::collections::BTreeSet::new(), true);
    let mut rows = value.rows;
    let columns = value.columns;
    // The dimension's selected virtual all-BLANK member is a value of its columns even when no
    // physical row carries it (`VALUES(Dim[K])` under a BLANK filter). The axis mirrors that
    // value so a current frame on the virtual row locates instead of failing the lookup.
    // The computed columns of the iterated table travel with the axis: a visual calculation that
    // navigates to another row must evaluate them for that row, not read the caller's row.
    let mut extra_columns: Vec<String> = Vec::new();
    let mut extra_rows: Vec<Option<Vec<Scalar>>> = vec![None; rows.len()];
    let mut extra_unavailable: Vec<Vec<usize>> = vec![Vec::new(); rows.len()];
    if let Some(iterated) = frame.iterated_table.as_deref() {
        let extra_positions: Vec<usize> = (0..iterated.columns.len()).filter(|&position| iterated.column_origin(position).is_none()).collect();
        if !extra_positions.is_empty() {
            let values_for = |row: &[Scalar]| -> Vec<Scalar> {
                extra_positions.iter().map(|&position| row.get(position).cloned().unwrap_or(Scalar::Blank)).collect()
            };
            // A computed column the source row itself marks unavailable stays unavailable on the
            // axis row instead of turning its placeholder into a supplied value.
            let unavailable_for = |row_index: usize| -> Vec<usize> {
                let unavailable = iterated.unavailable_in_row(row_index);
                extra_positions.iter().enumerate().filter_map(|(local, &position)| unavailable.contains(&position).then_some(local)).collect()
            };
            // First use the validated source-axis positions when they describe this axis; this
            // preserves duplicate-key rows that carry known identity.
            let model_fingerprint = super::support::table_fingerprint(&rows);
            let source_aligned = iterated.row_positions.as_ref().and_then(|positions| {
                let (fingerprint, row_count) = iterated.row_position_axis?;
                if fingerprint != model_fingerprint || row_count != rows.len() || positions.len() != iterated.rows.len() {
                    return None;
                }
                if positions.iter().any(|position| *position >= rows.len()) {
                    return None;
                }
                let mut aligned = vec![None; rows.len()];
                let mut aligned_unavailable = vec![Vec::new(); rows.len()];
                for (row_index, (row, position)) in iterated.rows.iter().zip(positions).enumerate() {
                    if aligned[*position].is_some() {
                        return None;
                    }
                    aligned[*position] = Some(values_for(row));
                    aligned_unavailable[*position] = unavailable_for(row_index);
                }
                Some((aligned, aligned_unavailable))
            });
            if let Some((aligned, aligned_unavailable)) = source_aligned {
                extra_rows = aligned;
                extra_unavailable = aligned_unavailable;
                extra_columns = extra_positions.iter().map(|&position| iterated.columns[position].name.clone()).collect();
            } else {
                // Fall back to model-column identity alignment for reordered inputs without
                // source identity.
                let mut mapped: Vec<(usize, usize)> = Vec::new();
                for position in 0..iterated.columns.len() {
                    if let Some((origin_table, origin_column)) = iterated.column_origin(position)
                        && origin_table == table
                        && !mapped.iter().any(|(_, column)| *column == origin_column)
                    {
                        mapped.push((position, origin_column));
                    }
                }
                if !mapped.is_empty() {
                    let row_key = |row: &[Scalar], positions: &[(usize, usize)]| -> Vec<ScalarKey> {
                        positions
                            .iter()
                            .map(|(position, _)| row.get(*position).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank))
                            .collect()
                    };
                    let axis_positions: Vec<(usize, usize)> = mapped.iter().map(|(_, column)| (*column, *column)).collect();
                    let mut axis_index: BTreeMap<Vec<ScalarKey>, Option<usize>> = BTreeMap::new();
                    for (row_index, row) in rows.iter().enumerate() {
                        match axis_index.entry(row_key(row, &axis_positions)) {
                            std::collections::btree_map::Entry::Vacant(entry) => {
                                entry.insert(Some(row_index));
                            }
                            std::collections::btree_map::Entry::Occupied(mut entry) => {
                                entry.insert(None);
                            }
                        }
                    }
                    let mut assigned = vec![false; rows.len()];
                    let mut aligned = true;
                    let mut aligned_unavailable = vec![Vec::new(); rows.len()];
                    for (row_index, row) in iterated.rows.iter().enumerate() {
                        let Some(Some(axis_row)) = axis_index.get(&row_key(row, &mapped)) else {
                            aligned = false;
                            break;
                        };
                        if assigned[*axis_row] {
                            aligned = false;
                            break;
                        }
                        assigned[*axis_row] = true;
                        extra_rows[*axis_row] = Some(values_for(row));
                        aligned_unavailable[*axis_row] = unavailable_for(row_index);
                    }
                    if aligned {
                        extra_unavailable = aligned_unavailable;
                        extra_columns = extra_positions.iter().map(|&position| iterated.columns[position].name.clone()).collect();
                    } else {
                        extra_rows = vec![None; rows.len()];
                        extra_unavailable = vec![Vec::new(); rows.len()];
                    }
                }
            }
        }
    }
    let add_virtual_blank = blank_passes
        && !rows.iter().any(|row| row.iter().all(Scalar::is_blank))
        && ev.has_virtual_blank_member(table, &ctx.filters)
        && (0..columns.len()).any(|column| ev.selects_virtual_blank_member(table, column, &ctx.filters));
    if add_virtual_blank {
        rows.push(vec![Scalar::Blank; columns.len()]);
        extra_rows.push(None);
        extra_unavailable.push((0..extra_columns.len()).collect());
    }
    // Charge the axis rows before copying them into the axis, so a rejected charge leaves no
    // materialization behind.
    charge(name, rows.len())?;
    // The axis is hashed once here: `eval_at` hands the fingerprint to every frame it builds, and
    // hashing it per position made one call cost O(rows x cells).
    let fingerprint = super::support::table_fingerprint(&rows);
    if !locate {
        let source_positions = (0..rows.len()).collect();
        return Ok(Axis {
            table,
            columns,
            rows,
            source_positions,
            current: 0,
            model_fingerprint: fingerprint,
            fingerprint,
            extra_columns,
            extra_rows,
            extra_unavailable,
            computed_table: std::cell::RefCell::new(None),
        });
    }
    // Only model columns identify a row: computed columns added by ADDCOLUMNS/SELECTCOLUMNS are
    // skipped, exactly like context transition does.
    let key: Vec<(usize, Scalar)> = frame
        .model_columns
        .iter()
        .zip(frame.values.iter())
        .filter_map(|(cell, value)| match cell {
            Some((cell_table, column)) if *cell_table == table => Some((*column, value.clone())),
            _ => None,
        })
        .collect();
    if key.is_empty() {
        return Err(EvalError::new("visual calculation cannot locate the current row: the row carries no model columns"));
    }
    let matches = |row: &Vec<Scalar>| {
        key.iter().all(|(column, key)| {
            row.get(*column).is_some_and(|value| {
                same_value(key, value)
                    || (matches!(key, Scalar::Decimal(number) | Scalar::DateTime(number) if number.is_nan())
                        && matches!(value, Scalar::Decimal(number) | Scalar::DateTime(number) if number.is_nan()))
            })
        })
    };
    // A frame's position identifies an axis row only when the iterator walked the axis itself:
    // a derived table's index (after `FILTER` dropped rows) means nothing, and a reordered table
    // (a `TOPN` over the axis) holds the same rows in another order, so its position would point
    // at a different row. The fingerprint of the iterated table tells the two apart.
    let positioned = frame
        .source_axis
        .and_then(|(position, source_fingerprint, source_rows)| {
            (source_fingerprint == fingerprint && source_rows == rows.len() && position < rows.len()).then_some(position)
        })
        .or_else(|| {
            frame.position.filter(|position| {
                frame.table_fingerprint == Some(fingerprint) && frame.table_rows == Some(rows.len()) && rows.get(*position).is_some_and(matches)
            })
        });
    let current = match positioned {
        Some(position) => position,
        None => {
            let mut matching = rows.iter().enumerate().filter(|(_, row)| matches(row)).map(|(position, _)| position);
            match (matching.next(), matching.next()) {
                (Some(position), None) => position,
                (Some(_), Some(_)) => {
                    return Err(EvalError::new("visual calculation cannot tell duplicate axis rows apart; use a table with a key column"));
                }
                (None, _) => return Err(EvalError::new("the current row is not part of the visual axis")),
            }
        }
    };
    let source_positions = (0..rows.len()).collect();
    Ok(Axis {
        table,
        columns,
        rows,
        source_positions,
        current,
        model_fingerprint: fingerprint,
        fingerprint,
        extra_columns,
        extra_rows,
        extra_unavailable,
        computed_table: std::cell::RefCell::new(None),
    })
}

/// The blanks placement `FIRST`/`LAST` accept in their clause arguments.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BlanksOrder {
    Default,
    First,
    Last,
}

/// A clause keyword, written bare or as a quoted string.
fn keyword_text(expr: &BoundExpr) -> Option<String> {
    match expr {
        BoundExpr::Keyword(word) => Some(word.clone()),
        BoundExpr::Literal(Literal::String(word)) => Some(word.clone()),
        _ => None,
    }
}

/// Parses the optional OrderBy and Blanks slots of a visual navigation/window call, then sorts
/// the axis by those keys and maps the current row to its ordered position.
fn apply_visual_order(
    ev: &Evaluator<'_>,
    name: &str,
    args: &[BoundExpr],
    order_index: usize,
    blanks_index: usize,
    ctx: &mut Context,
    axis: &mut Axis,
) -> Result<(), EvalError> {
    let mut keys: Vec<(&BoundExpr, bool)> = Vec::new();
    if let Some(order) = args.get(order_index) {
        match order {
            BoundExpr::Call { spec, args: inner } if spec.name.eq_ignore_ascii_case("ORDERBY") => {
                let mut index = 0usize;
                while index < inner.len() {
                    let key = &inner[index];
                    index += 1;
                    if let Some(text) = keyword_text(key)
                        && let Some(direction) = direction_desc(&text)
                    {
                        match keys.last_mut() {
                            Some(entry) => entry.1 = direction,
                            None => return Err(EvalError::new(format!("{name} needs a sort expression before a direction"))),
                        }
                        continue;
                    }
                    let explicit = inner.get(index).and_then(scalar_direction);
                    if explicit.is_some() {
                        index += 1;
                    }
                    keys.push((key, explicit.unwrap_or(false)));
                }
            }
            BoundExpr::Keyword(word) | BoundExpr::Literal(Literal::String(word)) => match word.to_ascii_uppercase().as_str() {
                "KEEP" | "NONE" => {}
                _ => return Err(EvalError::new(format!("{name} does not support ordering clause `{word}`"))),
            },
            other => keys.push((other, false)),
        }
    }
    let mut blanks = BlanksOrder::Default;
    if let Some(blanks_arg) = args.get(blanks_index) {
        match blanks_arg {
            BoundExpr::Keyword(word) | BoundExpr::Literal(Literal::String(word)) => match word.to_ascii_uppercase().as_str() {
                "DEFAULT" => blanks = BlanksOrder::Default,
                "FIRST" => blanks = BlanksOrder::First,
                "LAST" => blanks = BlanksOrder::Last,
                "KEEP" | "NONE" => {}
                _ => return Err(EvalError::new(format!("{name} does not support blanks clause `{word}`"))),
            },
            _ => return Err(EvalError::new(format!("{name} Blanks must be DEFAULT, FIRST or LAST"))),
        }
    }
    if keys.is_empty() || axis.rows.is_empty() {
        return Ok(());
    }
    charge(name, axis.rows.len().saturating_mul(keys.len()))?;
    let mut ranked: Vec<(usize, Vec<Scalar>)> = Vec::with_capacity(axis.rows.len());
    for position in 0..axis.rows.len() {
        let mut values = Vec::with_capacity(keys.len());
        for (key, _) in &keys {
            values.push(eval_at(ev, key, ctx, axis, position)?);
        }
        ranked.push((position, values));
    }
    ranked.sort_by(|(_, left), (_, right)| {
        keys.iter()
            .enumerate()
            .map(|(index, (_, descending))| match (left.get(index), right.get(index)) {
                (Some(left), Some(right)) => axis_order(left, right, *descending, blanks),
                _ => Ordering::Equal,
            })
            .find(|ordering| *ordering != Ordering::Equal)
            .unwrap_or(Ordering::Equal)
    });
    let mut new_position = vec![0usize; axis.rows.len()];
    for (sorted_position, (original_position, _)) in ranked.iter().enumerate() {
        new_position[*original_position] = sorted_position;
    }
    let rows: Vec<Vec<Scalar>> = ranked.iter().map(|(original_position, _)| axis.rows[*original_position].clone()).collect();
    let source_positions: Vec<usize> = ranked.iter().map(|(original_position, _)| axis.source_positions[*original_position]).collect();
    let extra_rows: Vec<Option<Vec<Scalar>>> =
        ranked.iter().map(|(original_position, _)| axis.extra_rows.get(*original_position).cloned().unwrap_or(None)).collect();
    let extra_unavailable: Vec<Vec<usize>> =
        ranked.iter().map(|(original_position, _)| axis.extra_unavailable.get(*original_position).cloned().unwrap_or_default()).collect();
    axis.current = new_position.get(axis.current).copied().unwrap_or(axis.current);
    axis.rows = rows;
    axis.source_positions = source_positions;
    axis.extra_rows = extra_rows;
    axis.extra_unavailable = extra_unavailable;
    axis.computed_table.replace(None);
    axis.fingerprint = super::support::table_fingerprint(&axis.rows);
    Ok(())
}

/// DAX equality for locating a row: blanks only equal blanks; everything else uses `compare`
/// so that `Integer`/`Decimal` keys and case-insensitive strings still match.
fn same_value(left: &Scalar, right: &Scalar) -> bool {
    match (left.is_blank(), right.is_blank()) {
        (true, true) => true,
        (true, false) | (false, true) => false,
        _ => left.compare(right) == Some(Ordering::Equal),
    }
}

/// The most cells the cached computed table may hold: the cache is dense, so a wide axis with
/// many rows would otherwise allocate a row-by-column payload for rows that supply no computed
/// value at all.
const MAX_COMPUTED_TABLE_CELLS: usize = 4_000_000;

/// The table carrying the axis model columns plus its computed extra columns for nested visual
/// calls; built once per axis ordering and reused by every frame.
fn axis_computed_table(axis: &Axis) -> Option<std::rc::Rc<TableValue>> {
    if axis.extra_columns.is_empty() {
        return None;
    }
    if let Some(cached) = axis.computed_table.borrow().as_ref() {
        return Some(std::rc::Rc::clone(cached));
    }
    let mut columns = axis.columns.clone();
    columns.extend(axis.extra_columns.iter().map(|name| TableColumn { name: name.clone() }));
    let mut origins: Vec<Option<(usize, usize)>> = (0..axis.columns.len()).map(|column| Some((axis.table, column))).collect();
    origins.extend(axis.extra_columns.iter().map(|_| None));
    // The dense cache holds every row and every column, so its size is bounded before it is
    // materialized: a wide axis must not allocate a row-by-column payload for rows that supply no
    // computed value at all.
    if axis.rows.len().saturating_mul(columns.len()) > MAX_COMPUTED_TABLE_CELLS {
        return None;
    }
    let rows: Vec<Vec<Scalar>> = axis
        .rows
        .iter()
        .zip(axis.extra_rows.iter())
        .map(|(row, extra)| {
            let mut combined = row.clone();
            match extra {
                Some(extra) => combined.extend(extra.iter().cloned()),
                // A row the axis cannot supply keeps the schema rectangular; its computed cells stay
                // unavailable instead of turning into ordinary blanks.
                None => combined.resize(combined.len() + axis.extra_columns.len(), Scalar::Blank),
            }
            combined
        })
        .collect();
    let row_unavailable: Vec<Vec<usize>> = axis
        .extra_rows
        .iter()
        .enumerate()
        .map(|(index, extra)| {
            let mut unavailable: Vec<usize> = match extra {
                Some(_) => axis.extra_unavailable.get(index).cloned().unwrap_or_default(),
                None => (0..axis.extra_columns.len()).collect(),
            };
            unavailable.iter_mut().for_each(|slot| *slot += axis.columns.len());
            unavailable
        })
        .collect();
    let mut table = TableValue::new(columns, rows).with_lineage_if(Some(axis.table)).with_column_origins(origins).with_row_positions(
        axis.source_positions.clone(),
        axis.model_fingerprint,
        axis.rows.len(),
    );
    if row_unavailable.iter().any(|row| !row.is_empty()) {
        table = table.with_row_unavailable(row_unavailable);
    }
    let table = std::rc::Rc::new(table);
    *axis.computed_table.borrow_mut() = Some(std::rc::Rc::clone(&table));
    Some(table)
}

/// Evaluates an expression with the axis row at `position` as the row context.
fn eval_at(ev: &Evaluator<'_>, expr: &BoundExpr, ctx: &mut Context, axis: &Axis, position: usize) -> Result<Scalar, EvalError> {
    let Some(row) = axis.rows.get(position) else { return Ok(Scalar::Blank) };
    let mut frame = model_row_frame(ev, axis.table, row.clone());
    // The selected row carries the computed columns the axis can supply, and it hides the caller's
    // computed columns: an outer iterator's value belongs to the caller's row, not this one.
    let mut supplied: Vec<String> = Vec::new();
    let unavailable_extras: Vec<usize> = match axis.extra_rows.get(position) {
        Some(Some(_)) => axis.extra_unavailable.get(position).cloned().unwrap_or_default(),
        // The axis row supplies no computed value at all: every computed column is unavailable.
        _ => (0..axis.extra_columns.len()).collect(),
    };
    if let Some(values) = axis.extra_rows.get(position).and_then(|values| values.clone()) {
        for (extra_index, (name, value)) in axis.extra_columns.iter().zip(values).enumerate() {
            if unavailable_extras.contains(&extra_index) {
                continue;
            }
            frame.names.push(name.clone());
            frame.values.push(value);
            frame.model_columns.push(None);
            supplied.push(name.clone());
        }
    }
    // The caller's computed columns that this row cannot supply must not resolve to the caller's
    // own values: the axis row is a different row. A computed column this row marks unavailable is
    // reported rather than treated as a supplied placeholder.
    let mut unavailable: Vec<String> = ctx
        .rows
        .last()
        .map(|caller| {
            caller
                .names
                .iter()
                .zip(caller.model_columns.iter())
                .filter(|(_, origin)| origin.is_none())
                .map(|(name, _)| name.clone())
                .filter(|name| !supplied.iter().any(|extra| extra.eq_ignore_ascii_case(name)))
                .collect()
        })
        .unwrap_or_default();
    for extra_index in &unavailable_extras {
        if let Some(name) = axis.extra_columns.get(*extra_index)
            && !supplied.iter().any(|extra| extra.eq_ignore_ascii_case(name))
            && !unavailable.iter().any(|existing| existing.eq_ignore_ascii_case(name))
        {
            unavailable.push(name.clone());
        }
    }
    frame.unavailable_columns = unavailable;
    // Nested visual calls read the full computed schema so another selected row can still supply
    // its own computed values; the shared table is built once per axis ordering.
    frame.iterated_table = axis_computed_table(axis);
    // The enclosing visual call already knows which axis row it selected, so carry that identity
    // into the nested evaluation: otherwise a nested lookup has to match by value and fails on an
    // axis with duplicate keys. Ordinary model iteration leaves both fields unset.
    frame.position = Some(position);
    frame.table_rows = Some(axis.rows.len());
    frame.table_fingerprint = Some(axis.fingerprint);
    frame.source_axis = axis.source_positions.get(position).copied().map(|source| (source, axis.model_fingerprint, axis.rows.len()));
    ctx.rows.push(frame);
    let result = ev.eval(expr, ctx);
    ctx.rows.pop();
    result
}

/// Evaluates `expr` over `start..=end` and returns the numeric values.
fn window(ev: &Evaluator<'_>, expr: &BoundExpr, ctx: &mut Context, axis: &Axis, start: usize, end: usize) -> Result<Vec<f64>, EvalError> {
    if start > end || axis.rows.is_empty() {
        return Ok(Vec::new());
    }
    let last = end.min(axis.rows.len() - 1);
    if start > last {
        return Ok(Vec::new());
    }
    let mut values = Vec::with_capacity(last - start + 1);
    for position in start..=last {
        let value = eval_at(ev, expr, ctx, axis, position)?;
        // Only numeric observations count, as in the ordinary aggregates: Boolean and text cells
        // are ignored rather than coerced into numbers.
        if value.is_numeric()
            && let Some(number) = value.to_number()
        {
            values.push(number);
        }
    }
    Ok(values)
}

/// Reads an optional positive step/window argument. `FIRST`-style functions default to one and
/// require at least one, matching "Steps defaults to 1 and must be at least 1".
fn positive_count(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context, index: usize, label: &str) -> Result<usize, EvalError> {
    let Some(expr) = args.get(index) else { return Ok(1) };
    let value = ev.eval(expr, ctx)?;
    let number = value.to_number().ok_or_else(|| EvalError::new(format!("{label} must be a number")))?;
    if !number.is_finite() || number < 1.0 {
        return Err(EvalError::new(format!("{label} must be at least 1")));
    }
    Ok(if number >= usize::MAX as f64 { usize::MAX } else { number.trunc() as usize })
}

/// Reads an optional Boolean argument.
fn boolean_arg(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context, index: usize, default: bool) -> Result<bool, EvalError> {
    let Some(expr) = args.get(index) else { return Ok(default) };
    let value = ev.eval(expr, ctx)?;
    value.to_bool().ok_or_else(|| EvalError::new("expected a Boolean argument"))
}

/// Validates the Reset argument at `position` (the last optional argument of the visual call).
/// Zero, `NONE` and BLANK are documented no-ops; a nonzero number or keyword needs a column
/// hierarchy the flat axis does not model. Only the Reset slot is inspected, so an earlier bare
/// `OrderBy` column is never mistaken for a reset expression.
fn validate_reset_argument(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], position: usize, ctx: &mut Context) -> Result<(), EvalError> {
    let Some(arg) = args.get(position) else { return Ok(()) };
    let reject = |value: &str| EvalError::new(format!("{name} cannot apply reset {value}: the flat axis has no column hierarchy"));
    match arg {
        BoundExpr::Literal(Literal::Integer(value)) => {
            if *value != 0 {
                return Err(reject(&value.to_string()));
            }
            return Ok(());
        }
        BoundExpr::Literal(Literal::Decimal(value)) => {
            if *value != 0.0 {
                return Err(reject(&value.to_string()));
            }
            return Ok(());
        }
        BoundExpr::Keyword(word) | BoundExpr::Literal(Literal::String(word)) => match word.to_ascii_uppercase().as_str() {
            "LOWESTPARENT" | "HIGHESTPARENT" => return Err(reject(word)),
            // `NONE` is the documented no-op; every other word or text is validated as a value
            // below, so a quoted reset such as `"1"` fails like its VAR spelling.
            "NONE" => return Ok(()),
            _ => {}
        },
        BoundExpr::Unary { op, expr } if matches!(op, UnaryOp::Neg | UnaryOp::Plus) => match &**expr {
            BoundExpr::Literal(Literal::Integer(value)) if *value != 0 => {
                let sign = if matches!(op, UnaryOp::Neg) { "-" } else { "" };
                return Err(reject(&format!("{sign}{value}")));
            }
            BoundExpr::Literal(Literal::Decimal(value)) if *value != 0.0 => {
                let sign = if matches!(op, UnaryOp::Neg) { "-" } else { "" };
                return Err(reject(&format!("{sign}{value}")));
            }
            BoundExpr::Literal(Literal::Integer(_)) | BoundExpr::Literal(Literal::Decimal(_)) => return Ok(()),
            _ => {}
        },
        _ => {}
    }
    let value = ev.eval(arg, ctx)?;
    if !value.is_blank() && value.to_number().is_none_or(|number| number != 0.0) {
        return Err(EvalError::new(format!("{name} cannot apply reset: the flat axis has no column hierarchy")));
    }
    Ok(())
}

/// `FIRST`/`LAST`: the expression at the first or last row of the axis, in the order the
/// `ORDERBY`-style arguments name when they are supplied (model order otherwise).
fn first_last(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let axis = axis(ev, ctx, name, false)?;
    let expr = args.first().ok_or_else(|| EvalError::new(format!("{name} needs a column")))?;
    charge(name, 1)?;
    validate_reset_argument(ev, name, args, 4, ctx)?;
    let mut keys: Vec<(&BoundExpr, bool)> = Vec::new();
    let mut blanks = BlanksOrder::Default;
    // The clause arguments after the expression: an `ORDERBY(...)` clause (sort keys with their
    // own direction), the axis hint (`ROWS`/`COLUMNS`), and the blanks policy. A bare expression
    // is accepted as an ascending key.
    let check_reset = |ev: &Evaluator<'_>, name: &str, expr: &BoundExpr, ctx: &mut Context| -> Result<(), EvalError> {
        let value = ev.eval(expr, ctx)?;
        if !value.is_blank() && value.to_number().is_none_or(|number| number != 0.0) {
            return Err(EvalError::new(format!("{name} cannot apply reset: the flat axis has no column hierarchy")));
        }
        Ok(())
    };
    for (offset, arg) in args.iter().skip(1).enumerate() {
        let position = offset + 1;
        if position == 4 {
            continue;
        }
        match arg {
            BoundExpr::Call { spec, args: inner } if spec.name.eq_ignore_ascii_case("ORDERBY") => {
                let mut index = 0usize;
                while index < inner.len() {
                    let key = &inner[index];
                    index += 1;
                    if let Some(text) = keyword_text(key)
                        && let Some(direction) = direction_desc(&text)
                    {
                        match keys.last_mut() {
                            Some(entry) => entry.1 = direction,
                            None => return Err(EvalError::new(format!("{name} needs a sort expression before a direction"))),
                        }
                        continue;
                    }
                    let explicit = inner.get(index).and_then(scalar_direction);
                    if explicit.is_some() {
                        index += 1;
                    }
                    let direction = explicit.unwrap_or(false);
                    keys.push((key, direction));
                }
            }
            BoundExpr::Keyword(word) | BoundExpr::Literal(Literal::String(word)) => {
                if position == 4 {
                    // The Reset slot accepts only its documented no-ops; a quoted value such as
                    // `"1"` must be validated instead of silently ignored as an unknown clause.
                    match word.to_ascii_uppercase().as_str() {
                        "NONE" => {}
                        "HIGHESTPARENT" | "LOWESTPARENT" => {
                            return Err(EvalError::new(format!("{name} cannot apply reset {word}: the flat axis has no column hierarchy")));
                        }
                        _ => check_reset(ev, name, arg, ctx)?,
                    }
                } else {
                    match word.to_ascii_uppercase().as_str() {
                        "ROWS" | "COLUMNS" | "COLUMN" | "NONE" | "KEEP" => {}
                        "DEFAULT" => blanks = BlanksOrder::Default,
                        "FIRST" => blanks = BlanksOrder::First,
                        "LAST" => blanks = BlanksOrder::Last,
                        // `HIGHESTPARENT`/`LOWESTPARENT` reset at a hierarchy level. A flat visual axis
                        // has no hierarchy to reset by, so the clause is reported instead of ranking the
                        // whole axis and returning a row from another partition.
                        "HIGHESTPARENT" | "LOWESTPARENT" => {
                            return Err(EvalError::new(format!("{name} cannot apply reset {word}: the flat axis has no column hierarchy")));
                        }
                        _ => {
                            let Some(direction) = direction_desc(word) else {
                                return Err(EvalError::new(format!("{name} does not support blanks clause `{word}`")));
                            };
                            match keys.last_mut() {
                                Some(entry) => entry.1 = direction,
                                None => return Err(EvalError::new(format!("{name} needs a sort expression before a direction"))),
                            }
                        }
                    }
                }
            }
            BoundExpr::Literal(Literal::Integer(value)) => {
                // A numeric literal after the axis is the documented `reset` argument. Zero is the
                // documented no-op; any other reset needs the column hierarchy this flat axis does
                // not model, so it is rejected instead of silently returning a boundary row.
                if *value != 0 {
                    return Err(EvalError::new(format!("{name} cannot apply reset {value}: the flat axis has no column hierarchy")));
                }
            }
            BoundExpr::Literal(Literal::Decimal(value)) => {
                if *value != 0.0 {
                    return Err(EvalError::new(format!("{name} cannot apply reset {value}: the flat axis has no column hierarchy")));
                }
            }
            BoundExpr::Unary { op, expr } if matches!(op, UnaryOp::Neg | UnaryOp::Plus) => match &**expr {
                // A signed numeric literal (`-1`, `+1`) is a reset; it must not become a constant
                // sort key. A reset of zero asks for none and is ignored.
                BoundExpr::Literal(Literal::Integer(value)) if *value != 0 => {
                    let sign = if matches!(op, UnaryOp::Neg) { "-" } else { "" };
                    return Err(EvalError::new(format!("{name} cannot apply reset {sign}{value}: the flat axis has no column hierarchy")));
                }
                BoundExpr::Literal(Literal::Decimal(value)) if *value != 0.0 => {
                    let sign = if matches!(op, UnaryOp::Neg) { "-" } else { "" };
                    return Err(EvalError::new(format!("{name} cannot apply reset {sign}{value}: the flat axis has no column hierarchy")));
                }
                BoundExpr::Literal(Literal::Integer(_)) | BoundExpr::Literal(Literal::Decimal(_)) => {}
                _ if position == 4 => check_reset(ev, name, arg, ctx)?,
                _ => keys.push((arg, false)),
            },
            other if position == 4 => check_reset(ev, name, other, ctx)?,
            other => keys.push((other, false)),
        }
    }
    if axis.rows.is_empty() {
        return Ok(Scalar::Blank);
    }
    // Without an `ORDERBY` the documented default is ascending order on the axis grouping columns,
    // not on the value the call returns: `FIRST(Amount)` returns the amount of the first axis row.
    // The axis table's columns are the grouping columns this evaluator knows.
    let default_axis_order = keys.is_empty();
    let directions: Vec<bool> =
        if default_axis_order { vec![false; axis.columns.len()] } else { keys.iter().map(|(_, descending)| *descending).collect() };
    // Charge the per-key work (or the default order's row copies) before allocating the ranking.
    charge(name, axis.rows.len().saturating_mul(keys.len().max(1)))?;
    let mut ranked: Vec<(usize, Vec<Scalar>)> = Vec::with_capacity(axis.rows.len());
    for position in 0..axis.rows.len() {
        let values = if default_axis_order {
            axis.rows[position].clone()
        } else {
            let mut values = Vec::with_capacity(keys.len());
            for (key, _) in &keys {
                values.push(eval_at(ev, key, ctx, &axis, position)?);
            }
            values
        };
        ranked.push((position, values));
    }
    ranked.sort_by(|(_, left), (_, right)| {
        directions
            .iter()
            .enumerate()
            .map(|(index, descending)| match (left.get(index), right.get(index)) {
                (Some(left), Some(right)) => axis_order(left, right, *descending, blanks),
                _ => Ordering::Equal,
            })
            .find(|ordering| *ordering != Ordering::Equal)
            .unwrap_or(Ordering::Equal)
    });
    let position = if name.eq_ignore_ascii_case("FIRST") { ranked[0].0 } else { ranked[ranked.len() - 1].0 };
    eval_at(ev, expr, ctx, &axis, position)
}

/// The documented direction spellings: `ASC`/`1`/`TRUE` ascending, `DESC`/`0`/`FALSE` descending.
fn direction_desc(text: &str) -> Option<bool> {
    if text.eq_ignore_ascii_case("ASC") {
        Some(false)
    } else if text.eq_ignore_ascii_case("DESC") {
        Some(true)
    } else {
        None
    }
}

fn scalar_direction(expr: &BoundExpr) -> Option<bool> {
    match expr {
        BoundExpr::Literal(Literal::Boolean(value)) => Some(!*value),
        BoundExpr::Literal(Literal::Integer(value)) => Some(*value == 0),
        BoundExpr::Literal(Literal::Decimal(value)) => Some(*value == 0.0),
        BoundExpr::Literal(Literal::String(text)) => direction_desc(text),
        BoundExpr::Keyword(text) => direction_desc(text),
        // A zero-argument `TRUE()`/`FALSE()` call is the same direction flag as the literal.
        BoundExpr::Call { spec, args } if args.is_empty() && spec.name.eq_ignore_ascii_case("TRUE") => Some(false),
        BoundExpr::Call { spec, args } if args.is_empty() && spec.name.eq_ignore_ascii_case("FALSE") => Some(true),
        _ => None,
    }
}

/// Orders two axis values for `FIRST`/`LAST`: the blanks policy pins blanks, everything else
/// follows the model's total order with the key's own direction.
fn axis_order(left: &Scalar, right: &Scalar, descending: bool, blanks: BlanksOrder) -> Ordering {
    let (left_blank, right_blank) = (left.is_blank(), right.is_blank());
    if left_blank || right_blank {
        match (left_blank, right_blank, blanks) {
            (true, true, _) => return Ordering::Equal,
            (_, _, BlanksOrder::First) => return if left_blank { Ordering::Less } else { Ordering::Greater },
            (_, _, BlanksOrder::Last) => return if left_blank { Ordering::Greater } else { Ordering::Less },
            _ => {}
        }
        // DEFAULT orders a blank between zero and the negative values, like the window functions.
        let ordering = match total_order(left, right) {
            Ordering::Equal => {
                if left_blank {
                    Ordering::Less
                } else {
                    Ordering::Greater
                }
            }
            other => other,
        };
        return if descending { ordering.reverse() } else { ordering };
    }
    let ordering = super::support::folded_order(left, right);
    if descending { ordering.reverse() } else { ordering }
}

/// `PREVIOUS`/`NEXT`: the expression `steps` rows before/after the current row. Rows outside the
/// axis return BLANK, matching the documented visual-calculation navigation behavior.
fn previous_next(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let mut axis = axis(ev, ctx, name, true)?;
    let expr = args.first().ok_or_else(|| EvalError::new(format!("{name} needs a column")))?;
    charge(name, 1)?;
    let steps = positive_count(ev, args, ctx, 1, "Steps")?;
    validate_reset_argument(ev, name, args, 5, ctx)?;
    apply_visual_order(ev, name, args, 3, 4, ctx, &mut axis)?;
    let position = if name.eq_ignore_ascii_case("PREVIOUS") { axis.current.checked_sub(steps) } else { axis.current.checked_add(steps) };
    match position {
        Some(position) => eval_at(ev, expr, ctx, &axis, position),
        None => Ok(Scalar::Blank),
    }
}

/// `RUNNINGSUM`: the cumulative sum from the first axis row through the current row.
fn running_sum(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let mut axis = axis(ev, ctx, "RUNNINGSUM", true)?;
    let expr = args.first().ok_or_else(|| EvalError::new("RUNNINGSUM needs a column"))?;
    // A hierarchy reset needs a column hierarchy the flat axis does not model; the Reset slot is
    // the fifth argument (Column, Axis, OrderBy, Blanks, Reset).
    validate_reset_argument(ev, "RUNNINGSUM", args, 4, ctx)?;
    apply_visual_order(ev, "RUNNINGSUM", args, 2, 3, ctx, &mut axis)?;
    // The window is the axis prefix through the current row.
    charge("RUNNINGSUM", axis.current.saturating_add(1))?;
    let values = window(ev, expr, ctx, &axis, 0, axis.current)?;
    if values.is_empty() { Ok(Scalar::Blank) } else { Ok(Scalar::Decimal(values.iter().sum())) }
}

/// `MOVINGAVERAGE`: the average of a window of `windowSize` rows. With `includeCurrent` (the
/// default) the window ends at the current row; otherwise it ends at the previous row.
fn moving_average(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let expr = args.first().ok_or_else(|| EvalError::new("MOVINGAVERAGE needs a column"))?;
    if args.len() < 2 {
        return Err(EvalError::new("MOVINGAVERAGE needs a window size"));
    }
    validate_reset_argument(ev, "MOVINGAVERAGE", args, 6, ctx)?;
    let window_size = positive_count(ev, args, ctx, 1, "WindowSize")?;
    let include_current = boolean_arg(ev, args, ctx, 2, true)?;
    // Charge the requested window before the axis exists, not the part of it the axis actually
    // covers: an explicit huge window is exactly the shape that must be rejected without
    // materializing or scanning the axis at all. The axis materialization is charged after it is
    // known.
    charge("MOVINGAVERAGE", window_size)?;
    let mut axis = axis(ev, ctx, "MOVINGAVERAGE", true)?;
    apply_visual_order(ev, "MOVINGAVERAGE", args, 4, 5, ctx, &mut axis)?;
    let end = if include_current {
        axis.current
    } else {
        match axis.current.checked_sub(1) {
            Some(end) => end,
            None => return Ok(Scalar::Blank),
        }
    };
    let start = end.saturating_add(1).saturating_sub(window_size);
    let values = window(ev, expr, ctx, &axis, start, end)?;
    // Sum first and divide once, so equal observations average exactly; only when that sum
    // overflows (two finite 1e308 values have a finite mean, their sum does not) fall back to
    // scaling each observation. Blank rows are already excluded by `window`.
    if values.is_empty() {
        Ok(Scalar::Blank)
    } else {
        let divisor = values.len() as f64;
        let sum: f64 = values.iter().sum();
        // A plain sum overflows even when the mean is finite, and dividing each observation first
        // can overflow again through rounding, so the fallback scales every value by the largest
        // magnitude before adding and scales the result back. The recovery applies to finite
        // observations only: a NaN stays a NaN and an infinity stays infinite.
        let mean = if !sum.is_finite() && values.iter().all(|value| value.is_finite()) {
            // Equal observations have an exact mean: dividing each observation by the count can
            // round it (nine `1e308` values would average to `1.0000000000000002e308`).
            if values.iter().all(|value| *value == values[0]) {
                values[0]
            } else {
                // The observations are finite but their sum overflowed. Dividing each observation
                // first keeps every term below the largest magnitude, so the residual of the small
                // values survives the cancellation of the large ones; the magnitude-scaled mean is
                // the last resort, for the case where even that sum overflows.
                let mut sum = 0.0_f64;
                let mut compensation = 0.0_f64;
                for value in &values {
                    let term = value / divisor;
                    let total = sum + term;
                    if sum.abs() >= term.abs() {
                        compensation += (sum - total) + term;
                    } else {
                        compensation += (term - total) + sum;
                    }
                    sum = total;
                }
                let divided = sum + compensation;
                if divided.is_finite() {
                    divided
                } else {
                    let scale = values.iter().fold(0.0f64, |largest, value| largest.max(value.abs()));
                    if scale > 0.0 { (values.iter().map(|value| value / scale).sum::<f64>() / divisor) * scale } else { 0.0 }
                }
            }
        } else {
            sum / divisor
        };
        Ok(Scalar::Decimal(mean))
    }
}

/// `COLLAPSE`, `COLLAPSEALL`, `EXPAND`, `EXPANDALL`: changing the visual context to a higher or
/// lower hierarchy level cannot be represented by this flat-axis evaluator, so with a visual
/// frame they report the unsupported operation instead of returning the unchanged current value.
fn layout(_ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    frame_table(ctx)?;
    let _ = args.first().ok_or_else(|| EvalError::new(format!("{name} needs an expression or an axis")))?;
    Err(EvalError::new(format!("{name} needs a visual hierarchy to change the context, which this flat-axis evaluator does not support")))
}

/// `RANGE`: the axis rows relative to the current row. A negative step selects the `-step` rows
/// before the current row; a non-negative step selects the `step` rows after it. `includeCurrent`
/// defaults to TRUE, so `RANGE(-5, ...)` is the current row plus the previous five. See
/// <https://learn.microsoft.com/dax/range-function-dax>.
fn range_table(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let mut axis = axis(ev, ctx, "RANGE", true)?;
    let step_expr = args.first().ok_or_else(|| EvalError::new("RANGE needs a step"))?;
    let step_value = ev.eval(step_expr, ctx)?;
    let number = step_value.to_number().ok_or_else(|| EvalError::new("RANGE step must be a number"))?;
    if !number.is_finite() {
        return Err(EvalError::new("RANGE step must be finite"));
    }
    let step = number.trunc().clamp(-(i64::MAX as f64), i64::MAX as f64) as i64;
    let include_current = boolean_arg(ev, args, ctx, 1, true)?;
    validate_reset_argument(ev, "RANGE", args, 5, ctx)?;
    apply_visual_order(ev, "RANGE", args, 3, 4, ctx, &mut axis)?;
    let current = axis.current as i64;
    let (start, end) = if step < 0 {
        let end = if include_current { current } else { current.saturating_sub(1) };
        (current.saturating_add(step), end)
    } else {
        let start = if include_current { current } else { current.saturating_add(1) };
        (start, current.saturating_add(step))
    };
    let lowest = start.max(0);
    let highest = end.min(axis.rows.len() as i64 - 1);
    let positions: Vec<usize> = if lowest > highest { Vec::new() } else { (lowest as usize..=highest as usize).collect() };
    let source_positions: Vec<usize> = positions.iter().filter_map(|&position| axis.source_positions.get(position).copied()).collect();
    if axis.extra_columns.is_empty() {
        let rows: Vec<Vec<Scalar>> = positions.iter().filter_map(|&position| axis.rows.get(position).cloned()).collect();
        return Ok(TableValue::new(axis.columns, rows).with_lineage(axis.table).with_row_positions(
            source_positions,
            axis.model_fingerprint,
            axis.rows.len(),
        ));
    }
    // The aligned computed columns travel with the RANGE rows so a visual calculation over the
    // range reads the navigated row's computed value, not the caller's. Rows stay rectangular; a
    // row the axis cannot supply keeps placeholder cells and marks those columns unavailable, so a
    // lookup fails instead of reading the enclosing row's value.
    let mut columns = axis.columns.clone();
    columns.extend(axis.extra_columns.iter().map(|name| TableColumn { name: name.clone() }));
    let mut origins: Vec<Option<(usize, usize)>> = (0..axis.columns.len()).map(|index| Some((axis.table, index))).collect();
    origins.extend(axis.extra_columns.iter().map(|_| None));
    let missing_slots: Vec<usize> = (axis.columns.len()..columns.len()).collect();
    let mut rows = Vec::with_capacity(positions.len());
    let mut row_unavailable = Vec::with_capacity(positions.len());
    for &position in &positions {
        let Some(row) = axis.rows.get(position) else { continue };
        let mut combined = row.clone();
        match axis.extra_rows.get(position) {
            Some(Some(extra)) => {
                combined.extend(extra.iter().cloned());
                // The axis row's unavailable computed columns stay unavailable in the range.
                let unavailable: Vec<usize> =
                    axis.extra_unavailable.get(position).cloned().unwrap_or_default().into_iter().map(|slot| slot + axis.columns.len()).collect();
                row_unavailable.push(unavailable);
            }
            _ => {
                combined.resize(columns.len(), Scalar::Blank);
                row_unavailable.push(missing_slots.clone());
            }
        }
        rows.push(combined);
    }
    let result = TableValue::new(columns, rows).with_lineage(axis.table).with_column_origins(origins).with_row_positions(
        source_positions,
        axis.model_fingerprint,
        axis.rows.len(),
    );
    Ok(if row_unavailable.iter().any(|row| !row.is_empty()) { result.with_row_unavailable(row_unavailable) } else { result })
}

pub(crate) fn call(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<Scalar, EvalError>> {
    let result = match name.to_ascii_uppercase().as_str() {
        "COLLAPSE" | "COLLAPSEALL" | "EXPAND" | "EXPANDALL" => layout(ev, name, args, ctx),
        "FIRST" | "LAST" => first_last(ev, name, args, ctx),
        "PREVIOUS" | "NEXT" => previous_next(ev, name, args, ctx),
        "RUNNINGSUM" => running_sum(ev, args, ctx),
        "MOVINGAVERAGE" => moving_average(ev, args, ctx),
        "RANGE" => Err(EvalError::new("RANGE returns a table and cannot be used as a scalar")),
        _ => return None,
    };
    Some(result)
}

pub(crate) fn call_table(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<TableValue, EvalError>> {
    match name.to_ascii_uppercase().as_str() {
        "RANGE" => Some(range_table(ev, args, ctx)),
        _ => None,
    }
}
