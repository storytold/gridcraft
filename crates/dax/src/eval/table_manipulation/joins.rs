//! Table manipulation: joins, generation and row shaping.
//!
//! The functions here are table-valued: `DETAILROWS`, `FILTERS`, `GENERATE`, `GENERATEALL`,
//! `GENERATESERIES`, the `NATURAL*` joins, `NATURALJOINUSAGE`, `SAMPLEAXISWITHLOCALMINMAX` and
//! `SUBSTITUTEWITHINDEX`. Every dispatcher returns `None` for names owned by another family.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use super::support::{eval_all, frame_for, total_order};
use super::*;
use crate::ast::Literal;
use crate::value::folded_key;

/// Hard ceiling for tables produced row-by-row by `GENERATE*`/`GENERATESERIES`. The limit keeps
/// a pathological argument from exhausting memory; real DAX results never approach it.
const MAX_GENERATED_ROWS: usize = 1_000_000;

/// Ceiling on the payload bytes a `GENERATE` result may materialize. A row ceiling alone does
/// not stop a wide left row from being copied once per right row past the memory limit.
const MAX_GENERATED_BYTES: usize = 256 * 1024 * 1024;

pub(crate) fn call(_ev: &Evaluator<'_>, _name: &str, _args: &[BoundExpr], _ctx: &mut Context) -> Option<Result<Scalar, EvalError>> {
    None
}

pub(crate) fn call_table(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<TableValue, EvalError>> {
    let result = match name.to_ascii_uppercase().as_str() {
        "DETAILROWS" => detail_rows(ev, args, ctx),
        "FILTERS" => filters(ev, args, ctx),
        "GENERATE" => generate(ev, args, ctx, false),
        "GENERATEALL" => generate(ev, args, ctx, true),
        "GENERATESERIES" => generate_series(ev, args, ctx),
        "NATURALINNERJOIN" => natural_join(ev, args, ctx, false),
        "NATURALLEFTOUTERJOIN" => natural_join(ev, args, ctx, true),
        "NATURALJOINUSAGE" => natural_join_usage(ev, args, ctx),
        "SAMPLEAXISWITHLOCALMINMAX" => sample_axis_with_local_min_max(ev, args, ctx),
        "SUBSTITUTEWITHINDEX" => substitute_with_index(ev, args, ctx),
        _ => return None,
    };
    Some(result)
}

/// The model table and column behind a column argument. `None` means the argument is not a
/// column reference (for example a literal or a computed expression).
fn column_name(ev: &Evaluator<'_>, expr: &BoundExpr) -> Option<String> {
    match expr {
        BoundExpr::Column { table, column } => ev.model().tables.get(*table)?.columns.get(*column).map(|column| column.name.clone()),
        BoundExpr::UnqualifiedColumn { name } => Some(name.clone()),
        _ => None,
    }
}

/// Resolves a column argument against the columns of an already evaluated table. A qualified
/// reference resolves by recorded model origin or matching base-table lineage before the name
/// lookup, so two tables exposing the same column name stay distinguishable; an unqualified
/// reference keeps the name lookup.
fn column_position(ev: &Evaluator<'_>, table: &TableValue, expr: &BoundExpr) -> Result<usize, EvalError> {
    if let BoundExpr::Column { table: source, column } = expr {
        if let Some(position) = (0..table.columns.len()).find(|&index| table.column_origin(index) == Some((*source, *column))) {
            return Ok(position);
        }
        let name = ev
            .model()
            .tables
            .get(*source)
            .and_then(|model_table| model_table.columns.get(*column))
            .map(|column| column.name.clone())
            .ok_or_else(|| EvalError::new("column is out of range"))?;
        if table.lineage == Some(*source)
            && let Some(position) = table.column_index(&name)
        {
            return Ok(position);
        }
        return Err(EvalError::new(format!("column `{name}` is not part of the table")));
    }
    let name = column_name(ev, expr).ok_or_else(|| EvalError::new("expected a column reference"))?;
    table.column_index(&name).ok_or_else(|| EvalError::new(format!("column `{name}` is not part of the table")))
}

/// The model origin of one output column, resolved from its recorded origin or its table lineage.
fn resolved_origin(ev: &Evaluator<'_>, table: &TableValue, position: usize) -> Option<(usize, usize)> {
    if table.origins.iter().any(Option::is_some) {
        return table.column_origin(position);
    }
    table.column_origin(position).or_else(|| {
        let lineage = table.lineage?;
        let column = table.columns.get(position)?;
        ev.model().column_index(lineage, &column.name).map(|model_column| (lineage, model_column))
    })
}

/// `DETAILROWS(<Measure>)`: with no DetailRows expression in the model, DAX returns the entire
/// home table of the measure in the current filter context. The in-memory model cannot store a
/// DetailRows expression, so this fallback is the only path.
fn detail_rows(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let arg = args.first().ok_or_else(|| EvalError::new("DETAILROWS needs a measure reference"))?;
    let BoundExpr::Measure(index) = arg else {
        return Err(EvalError::new("DETAILROWS needs a measure reference"));
    };
    let measure = ev.model().measures.get(*index).ok_or_else(|| EvalError::new("DETAILROWS measure is out of range"))?;
    let home = measure.table.as_ref().ok_or_else(|| EvalError::new(format!("measure `{}` has no home table", measure.name)))?;
    let table = ev.model().table_index(home).ok_or_else(|| EvalError::new(format!("unknown table `{home}`")))?;
    Ok(ev.table(table, &ctx.filters))
}

/// `FILTERS(<Column>)`: the values a filter applies *directly* to the column. Cross-filters do
/// not count, and values that do not exist in the model are not considered filters
/// (<https://dax.guide/filters/>). Without a direct filter the whole column is returned, which is
/// also what the engine does for `COUNTROWS(FILTERS(col))`.
fn filters(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let arg = args.first().ok_or_else(|| EvalError::new("FILTERS needs a column reference"))?;
    let BoundExpr::Column { table, column } = arg else {
        return Err(EvalError::new("FILTERS needs a column reference"));
    };
    let name = ev
        .model()
        .tables
        .get(*table)
        .and_then(|model_table| model_table.columns.get(*column))
        .map(|model_column| model_column.name.clone())
        .ok_or_else(|| EvalError::new("FILTERS column is out of range"))?;
    // A multi-column filter restricts the column without a per-column entry, so the rows the
    // full filter context keeps decide the values `FILTERS` reports; without a direct filter the
    // whole column is returned.
    let rows = match ev.direct_filter_values(*table, *column, &ctx.filters) {
        Some(values) => values,
        None => {
            let source = ev.table(*table, &FilterContext::default());
            let mut seen = BTreeSet::new();
            source
                .rows
                .iter()
                .filter_map(|row| row.get(*column).cloned())
                // Text dedupes case-insensitively, like `VALUES`/`DISTINCTCOUNT`, so `FILTERS`
                // and `VALUES` agree on mixed-case columns.
                .filter(|value| seen.insert(folded_key(&ScalarKey::from(value))))
                .collect()
        }
    }
    .into_iter()
    .map(|value| vec![value])
    .collect();
    Ok(TableValue::new(vec![TableColumn { name }], rows).with_lineage(*table))
}

/// A later table's output schema and the model column each output column came from.
type ScanSchema = (Vec<TableColumn>, Vec<Option<(usize, usize)>>);

/// One GENERATE evaluation: the retained left row, the right rows, and the right table's
/// filter-removal provenance (table-wide and per row).
struct GeneratedEntry {
    left_row: Vec<Scalar>,
    right_rows: Vec<Vec<Scalar>>,
    right_cleared: Vec<(usize, usize)>,
    right_row_cleared: Option<Vec<Vec<(usize, usize)>>>,
    right_unavailable: Vec<Vec<usize>>,
}

fn extend_generate_schema(ev: &Evaluator<'_>, left: &TableValue, right: &TableValue, schema: &mut Option<ScanSchema>) -> Result<(), EvalError> {
    if right.columns.is_empty() {
        return Ok(());
    }
    match schema {
        None => {
            for column in &right.columns {
                if left.columns.iter().any(|candidate| candidate.name.eq_ignore_ascii_case(&column.name)) {
                    return Err(EvalError::new(format!("GENERATE column `{}` appears in both tables", column.name)));
                }
            }
            let origins: Vec<Option<(usize, usize)>> = (0..right.columns.len()).map(|position| resolved_origin(ev, right, position)).collect();
            *schema = Some((right.columns.clone(), origins));
        }
        Some((known, _)) => {
            let same = known.len() == right.columns.len() && known.iter().zip(&right.columns).all(|(a, b)| a.name.eq_ignore_ascii_case(&b.name));
            if !same {
                return Err(EvalError::new("GENERATE second table changed its columns between rows"));
            }
        }
    }
    Ok(())
}
/// `GENERATE`/`GENERATEALL`: evaluates the second table expression in the row context of every
/// first-table row. `GENERATE` drops rows whose second table is empty; `GENERATEALL` keeps them
/// with blanks in the second table's columns.
fn generate(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context, keep_empty: bool) -> Result<TableValue, EvalError> {
    let first = args.first().ok_or_else(|| EvalError::new("GENERATE needs two table arguments"))?;
    let second = args.get(1).ok_or_else(|| EvalError::new("GENERATE needs two table arguments"))?;
    let left = ev.eval_table(first, ctx)?;
    // The iterated table's filter-removal provenance survives the generation: a later context
    // transition from its rows still treats the cleared columns as removed.
    let left_cleared: Vec<(usize, usize)> = left.cleared_filters.clone();
    let mut evaluated: Vec<GeneratedEntry> = Vec::with_capacity(left.rows.len());
    let mut union_cleared: Vec<(usize, usize)> = left_cleared.clone();
    let mut per_row_cleared = left.row_cleared_filters.is_some();
    let mut schema: Option<ScanSchema> = None;
    let mut output_rows = 0usize;
    let mut evaluated_work = 0usize;
    let mut output_bytes = 0usize;
    for (position, row) in left.rows.iter().enumerate() {
        ctx.rows.push(frame_for_index(ev, &left, row, position));
        let right = ev.eval_table(second, ctx);
        ctx.rows.pop();
        let right = right?;
        extend_generate_schema(ev, &left, &right, &mut schema)?;
        if right.row_cleared_filters.is_some() {
            per_row_cleared = true;
        }
        for pair in &right.cleared_filters {
            if !union_cleared.contains(pair) {
                union_cleared.push(*pair);
            }
            per_row_cleared = true;
        }
        output_rows = output_rows.saturating_add(if right.rows.is_empty() && keep_empty { 1 } else { right.rows.len() });
        // Charge the work too: an empty right-hand table advances `output_rows` by nothing while
        // still costing one evaluation per left row, so the ceiling would never see it.
        evaluated_work = evaluated_work.saturating_add(right.rows.len().max(1));
        if output_rows > MAX_GENERATED_ROWS || evaluated_work > MAX_GENERATED_ROWS {
            return Err(EvalError::new("GENERATE result, or the work producing it, is too large"));
        }
        // Charge the retained payload before pushing: each right row may carry fresh strings, and
        // the left row is copied into the output once per right row, so the final check alone
        // would let the retained tables grow far past the ceiling first.
        // A row `GENERATE` drops (an empty second table without `keep_empty`) contributes nothing
        // to the result, so it is neither charged nor retained.
        let dropped = right.rows.is_empty() && !keep_empty;
        let left_bytes = row_bytes(row);
        let charge = if dropped {
            0
        } else if right.rows.is_empty() {
            left_bytes
        } else {
            right.rows.iter().map(|right_row| row_bytes(right_row)).sum::<usize>().saturating_add(left_bytes.saturating_mul(right.rows.len()))
        };
        output_bytes = output_bytes.saturating_add(charge);
        if output_bytes > MAX_GENERATED_BYTES {
            return Err(EvalError::new("GENERATE result is too large to materialize"));
        }
        // Drop the right table's schema immediately: the validated schema is retained once, so an
        // empty second table cannot retain one header per left row.
        evaluated.push(GeneratedEntry {
            left_row: if dropped { Vec::new() } else { row.clone() },
            right_rows: right.rows,
            right_cleared: right.cleared_filters,
            right_row_cleared: right.row_cleared_filters,
            right_unavailable: right.row_unavailable,
        });
    }

    // An empty first table never evaluates the second one, so its schema would be lost and a later
    // reference to a right-hand column would fail. Probe it once without a row frame; a second
    // table that needs the left row cannot be probed, and the left schema stands.
    let probe = if evaluated.is_empty() {
        ctx.rows.push(frame_for(ev, &left, &vec![Scalar::Blank; left.columns.len()]));
        let probed = ev.eval_table(second, ctx).ok();
        ctx.rows.pop();
        probed
    } else {
        None
    };
    if let Some(probe) = probe {
        extend_generate_schema(ev, &left, &probe, &mut schema)?;
    }

    let fill = schema.as_ref().map_or(0, |(columns, _)| columns.len());
    let mut columns = left.columns.clone();
    let mut origins: Vec<Option<(usize, usize)>> = (0..left.columns.len()).map(|position| resolved_origin(ev, &left, position)).collect();
    if let Some((schema_columns, schema_origins)) = &schema {
        columns.extend(schema_columns.iter().cloned());
        origins.extend(schema_origins.iter().copied());
    }
    // Known rows were charged before retention; `GENERATEALL` blank padding depends on the schema
    // width resolved above, so charge it before materializing those rows.
    for entry in &evaluated {
        if entry.right_rows.is_empty() && keep_empty {
            output_bytes = output_bytes.saturating_add(fill.saturating_mul(scalar_bytes(&Scalar::Blank)));
            if output_bytes > MAX_GENERATED_BYTES {
                return Err(EvalError::new("GENERATE result is too large to materialize"));
            }
        }
    }
    // When every emitted row carries exactly the first table's removal provenance, keep it
    // table-wide: a million generated rows must not each clone the same removal list.
    let uniform_provenance = left.row_cleared_filters.is_none()
        && evaluated.iter().all(|entry| entry.right_row_cleared.is_none() && entry.right_cleared.iter().all(|pair| left_cleared.contains(pair)));
    let mut rows = Vec::with_capacity(output_rows);
    let mut row_cleared: Vec<Vec<(usize, usize)>> = Vec::new();
    // A generated row holds the left row followed by the right table's columns: each operand's
    // unavailable computed cells shift to the output positions they occupy.
    let tracking_unavailable = !left.row_unavailable.is_empty() || evaluated.iter().any(|entry| !entry.right_unavailable.is_empty());
    let left_width = left.columns.len();
    let mut row_unavailable: Vec<Vec<usize>> = Vec::new();
    for (position, entry) in evaluated.into_iter().enumerate() {
        let GeneratedEntry { left_row, right_rows, right_cleared, right_row_cleared, right_unavailable } = entry;
        // The left row and the right table evaluated for that row can each have removed filters:
        // keep the association per emitted row instead of applying one blanket union.
        let left_base = left.row_cleared_filters.as_ref().and_then(|rows| rows.get(position).cloned()).unwrap_or_else(|| left_cleared.clone());
        if right_rows.is_empty() {
            if keep_empty {
                let mut row = left_row;
                row.extend(vec![Scalar::Blank; fill]);
                if tracking_unavailable {
                    // The padded right cells are ordinary blanks; only the left row's markers stay.
                    row_unavailable.push(left.unavailable_in_row(position).to_vec());
                }
                if !uniform_provenance {
                    let mut combined = left_base;
                    for pair in right_cleared {
                        if !combined.contains(&pair) {
                            combined.push(pair);
                        }
                    }
                    charge_provenance(&mut output_bytes, &combined)?;
                    row_cleared.push(combined);
                }
                rows.push(row);
            }
            continue;
        }
        for (right_position, right_row) in right_rows.into_iter().enumerate() {
            let mut row = left_row.clone();
            row.extend(right_row);
            if tracking_unavailable {
                let mut combined = left.unavailable_in_row(position).to_vec();
                for &column in right_unavailable.get(right_position).map(Vec::as_slice).unwrap_or(&[]) {
                    combined.push(left_width + column);
                }
                row_unavailable.push(combined);
            }
            if !uniform_provenance {
                let mut combined = left_base.clone();
                let right_specific =
                    right_row_cleared.as_ref().and_then(|cleared| cleared.get(right_position)).cloned().unwrap_or_else(|| right_cleared.clone());
                for pair in right_specific {
                    if !combined.contains(&pair) {
                        combined.push(pair);
                    }
                }
                charge_provenance(&mut output_bytes, &combined)?;
                row_cleared.push(combined);
            }
            rows.push(row);
        }
    }
    let mut result = TableValue::new(columns, rows).with_column_origins(origins).with_cleared_filters(union_cleared);
    if tracking_unavailable {
        result = result.with_row_unavailable(row_unavailable);
    }
    Ok(if !uniform_provenance && per_row_cleared { result.with_effective_row_cleared_filters(row_cleared) } else { result })
}

/// Charges retained per-row removal provenance against the generated-result byte ceiling before
/// the list is pushed.
fn charge_provenance(output_bytes: &mut usize, combined: &[(usize, usize)]) -> Result<(), EvalError> {
    *output_bytes = output_bytes.saturating_add(combined.len().saturating_mul(16).saturating_add(std::mem::size_of::<Vec<(usize, usize)>>()));
    if *output_bytes > MAX_GENERATED_BYTES {
        return Err(EvalError::new("GENERATE result is too large to materialize"));
    }
    Ok(())
}

/// The raw `(start, end, increment)` of a series whose arguments are all Currency. An omitted
/// increment is the default `1` in currency units (10,000 raw units).
fn currency_series_arguments(values: &[Scalar]) -> Option<(i64, i64, i64)> {
    let Scalar::Currency(start) = *values.first()? else { return None };
    let Scalar::Currency(end) = *values.get(1)? else { return None };
    let increment = match values.get(2) {
        Some(Scalar::Currency(increment)) => *increment,
        // A whole-number increment is a Currency step when it scales to raw units exactly.
        Some(Scalar::Integer(increment)) => increment.checked_mul(10_000)?,
        None => 10_000,
        _ => return None,
    };
    Some((start, end, increment))
}

fn generate_currency_series(start: i64, end: i64, increment: i64) -> Result<TableValue, EvalError> {
    let columns = vec![TableColumn { name: "Value".into() }];
    if increment <= 0 {
        return Err(EvalError::new("GENERATESERIES increment must be a positive value"));
    }
    if end < start {
        return Ok(TableValue::new(columns, Vec::new()));
    }
    let distance = i128::from(end) - i128::from(start);
    let steps = distance / i128::from(increment);
    if steps >= i128::from(MAX_GENERATED_ROWS as i64) {
        return Err(EvalError::new("GENERATESERIES result is too large"));
    }
    let count = usize::try_from(steps).unwrap_or(usize::MAX) + 1;
    if count > MAX_GENERATED_ROWS {
        return Err(EvalError::new("GENERATESERIES result is too large"));
    }
    let mut rows = Vec::with_capacity(count);
    for index in 0..count {
        let raw = i128::from(start) + i128::from(increment) * index as i128;
        let value = i64::try_from(raw).map_err(|_| EvalError::new("GENERATESERIES result is out of range"))?;
        rows.push(vec![Scalar::Currency(value)]);
    }
    Ok(TableValue::new(columns, rows))
}

/// `GENERATESERIES(<Start>, <End> [, <Increment>])`: a `Value` column from start to end in
/// positive increments (default 1). An end below the start yields an empty table.
fn generate_series(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    // Whole-number arguments take an exact `i64` path: `f64` cannot tell consecutive whole
    // numbers above 2^53 apart, so a decimal series would repeat one and drop the next.
    if let Some((start, end, increment)) = integer_series_arguments(&values) {
        return generate_integer_series(start, end, increment);
    }
    // Currency arguments use their scaled integers before any floating-point conversion: adjacent
    // Currency values around 2^53 can round to the same `f64` and collapse a one-unit series.
    if let Some((start, end, increment)) = currency_series_arguments(&values) {
        return generate_currency_series(start, end, increment);
    }
    let call_args = super::support::args("GENERATESERIES", &values);
    let start = call_args.number(0)?;
    let end = call_args.number(1)?;
    let increment = call_args.optional_number(2, 1.0)?;
    if !start.is_finite() || !end.is_finite() || !increment.is_finite() {
        return Err(EvalError::new("GENERATESERIES arguments must be finite numbers"));
    }
    if increment <= 0.0 {
        return Err(EvalError::new("GENERATESERIES increment must be a positive value"));
    }
    let columns = vec![TableColumn { name: "Value".into() }];
    if end < start {
        return Ok(TableValue::new(columns, Vec::new()));
    }
    // `0.3 / 0.1` is 2.9999999999999996; a tolerance of a few ulps keeps a step the series
    // actually reaches without admitting one whose value passes `end`. Divide the distance
    // first: dividing each endpoint by a subnormal increment overflows to `inf - inf` and
    // rejects even `GENERATESERIES(1, 1, 1e-309)`.
    let mut raw = (end - start) / increment;
    if !raw.is_finite() {
        // A distance too large for `f64` can still be a short series when the increment is
        // huge; the divided endpoints are the only finite measurement in that case.
        raw = (end / increment) - (start / increment);
    }
    let tolerance = raw.abs().max(1.0) * f64::EPSILON * 4.0;
    let steps = (raw + tolerance).floor();
    if !steps.is_finite() || steps < 0.0 || steps > MAX_GENERATED_ROWS as f64 {
        return Err(EvalError::new("GENERATESERIES result is too large"));
    }
    let count = steps as usize + 1;
    if count > MAX_GENERATED_ROWS {
        return Err(EvalError::new("GENERATESERIES result is too large"));
    }
    // The result type follows the arguments: dates stay dates, anything else is a decimal.
    let date = matches!(values.first(), Some(Scalar::DateTime(_)));
    let mut rows = Vec::with_capacity(count);
    for index in 0..count {
        // Compute each candidate from its index: repeated addition accumulates error, and
        // `GENERATESERIES(0, 1000, 0.1)` would otherwise drop its endpoint at 10,000 steps.
        let mut v = increment.mul_add(index as f64, start);
        // The sequence stops at `End`: a step whose value is `End` up to binary rounding
        // (`1.2 + 3 * 0.4` is `2.4000000000000004`) is the endpoint itself, and anything further
        // is past it.
        if v > end {
            let tolerance = end.abs().max(1.0) * f64::EPSILON * 4.0;
            if v - end > tolerance {
                break;
            }
            v = end;
        }
        let scalar = if date { Scalar::DateTime(v) } else { Scalar::Decimal(v) };
        rows.push(vec![scalar]);
    }
    Ok(TableValue::new(columns, rows))
}

/// The exact `i64` behind a whole-number scalar.
fn integer_argument(value: &Scalar) -> Option<i64> {
    match value {
        Scalar::Integer(integer) => Some(*integer),
        _ => None,
    }
}

/// The `(start, end, increment)` of an all-integer `GENERATESERIES` call, with the increment
/// defaulted to 1. Any non-integer argument sends the call down the decimal path instead.
fn integer_series_arguments(values: &[Scalar]) -> Option<(i64, i64, i64)> {
    let start = integer_argument(values.first()?)?;
    let end = integer_argument(values.get(1)?)?;
    let increment = match values.get(2) {
        None => 1,
        Some(value) => integer_argument(value)?,
    };
    Some((start, end, increment))
}

/// `GENERATESERIES` over `i64` arguments, measuring the range in `i128` so the distance between
/// the bounds cannot overflow before the row cap rejects it.
fn generate_integer_series(start: i64, end: i64, increment: i64) -> Result<TableValue, EvalError> {
    if increment <= 0 {
        return Err(EvalError::new("GENERATESERIES increment must be a positive value"));
    }
    let columns = vec![TableColumn { name: "Value".into() }];
    if end < start {
        return Ok(TableValue::new(columns, Vec::new()));
    }
    let steps = (i128::from(end) - i128::from(start)) / i128::from(increment);
    let count = usize::try_from(steps + 1)
        .ok()
        .filter(|count| *count <= MAX_GENERATED_ROWS)
        .ok_or_else(|| EvalError::new("GENERATESERIES result is too large"))?;
    let mut rows = Vec::with_capacity(count);
    let mut value = start;
    for step in 0..count {
        rows.push(vec![Scalar::Integer(value)]);
        // Every value but the last stays far enough below `end` for one more exact step.
        if step + 1 < count {
            value += increment;
        }
    }
    Ok(TableValue::new(columns, rows))
}

/// Matching column index pairs and the flags for right columns holding a common column.
type NaturalJoinPlan = (Vec<(usize, usize)>, Vec<usize>);

/// Matches the natural-join columns and returns the matched pairs plus the right-only columns.
///
/// The engine compares columns with the same name, the same data type and a compatible lineage,
/// using strict (no coercion) semantics. Lineage is tracked per table here. Two model tables with
/// a same-named column share a lineage only through an active relationship between them: that
/// relationship's key makes the columns the same key, so they join. Without one the lineages are
/// incompatible and the call raises an error. A column with lineage and one without are ignored
/// as join keys (as documented for the natural joins).
fn natural_join_columns(ev: &Evaluator<'_>, left: &TableValue, right: &TableValue) -> Result<NaturalJoinPlan, EvalError> {
    natural_join_columns_with(ev, left, right, false)
}

/// [`natural_join_columns`] with the `SUBSTITUTEWITHINDEX` ignore rule: a common-name column
/// whose origins are incompatible is skipped instead of rejecting the call, because an index
/// substitution never appends right-only columns and so cannot duplicate a header.
fn natural_join_columns_with(
    ev: &Evaluator<'_>,
    left: &TableValue,
    right: &TableValue,
    ignore_incompatible: bool,
) -> Result<NaturalJoinPlan, EvalError> {
    let mut common = Vec::new();
    let mut right_common = vec![false; right.columns.len()];
    for (left_index, left_column) in left.columns.iter().enumerate() {
        let Some(right_index) = right.columns.iter().position(|candidate| candidate.name.eq_ignore_ascii_case(&left_column.name)) else {
            continue;
        };
        // The effective model origin identifies the column even when neither side has table-wide
        // lineage (a summary or a lineage table): a recorded origin, otherwise the table lineage
        // and column name. Different origins are not one join key; an active relationship key
        // remains the documented exception, as in the base-table path below.
        let left_origin = resolved_origin(ev, left, left_index);
        let right_origin = resolved_origin(ev, right, right_index);
        let incompatible = match (left_origin, right_origin) {
            (Some(left_origin), Some(right_origin)) => {
                left_origin != right_origin && !related_key_column(ev, left_origin.0, right_origin.0, &left_column.name)
            }
            // A sourced column and an anonymous column cannot be the same key, and leaving both
            // under one name would duplicate the header.
            (left_origin, right_origin) => left_origin.is_some() || right_origin.is_some(),
        };
        let type_mismatch = ignore_incompatible
            && matches!(
                (column_type_key(ev, left, left_index), column_type_key(ev, right, right_index)),
                (Some(left_type), Some(right_type)) if left_type != right_type
            );
        if incompatible || type_mismatch {
            if ignore_incompatible {
                continue;
            }
            return Err(EvalError::new(format!("natural join column `{}` has a different lineage (origin) on each side", left_column.name)));
        }
        right_common[right_index] = true;
        common.push((left_index, right_index));
    }
    if common.is_empty() {
        return Err(EvalError::new("natural join requires at least one column with a matching name"));
    }
    let right_only = (0..right.columns.len()).filter(|index| !right_common[*index]).collect();
    Ok((common, right_only))
}

/// The column's model data type when it has an origin, otherwise the type of its first non-blank
/// value. `SUBSTITUTEWITHINDEX` uses this to ignore common-name columns with different types.
fn column_type_key(ev: &Evaluator<'_>, table: &TableValue, position: usize) -> Option<String> {
    if let Some(data_type) = resolved_origin(ev, table, position)
        .and_then(|(origin_table, origin_column)| ev.model().tables.get(origin_table).and_then(|table| table.columns.get(origin_column)))
        .and_then(|column| column.data_type.as_deref())
        .filter(|data_type| !data_type.is_empty())
    {
        let lower = data_type.to_ascii_lowercase();
        return Some(canonical_type(&lower).to_string());
    }
    let mut kind: Option<&'static str> = None;
    for value in table.rows.iter().filter_map(|row| row.get(position)) {
        let Some(name) = scalar_type_name(value) else { continue };
        match kind {
            None => kind = Some(name),
            Some(existing) if existing != name => return Some("mixed".to_string()),
            Some(_) => {}
        }
    }
    kind.map(str::to_string)
}

fn canonical_type(lower: &str) -> &'static str {
    if lower.contains("int") || lower == "whole number" {
        "integer"
    } else if lower.contains("double") || lower.contains("decimal") || lower.contains("single") || lower.contains("float") || lower == "number" {
        "decimal"
    } else if lower.contains("string") || lower.contains("text") {
        "string"
    } else if lower.contains("bool") || lower.contains("true/false") {
        "boolean"
    } else if lower.contains("date") || lower.contains("time") {
        "datetime"
    } else if lower.contains("currency") {
        "currency"
    } else {
        "other"
    }
}

fn scalar_type_name(value: &Scalar) -> Option<&'static str> {
    match value {
        Scalar::Blank => None,
        Scalar::Boolean(_) => Some("boolean"),
        Scalar::Integer(_) => Some("integer"),
        Scalar::Currency(_) => Some("currency"),
        Scalar::Decimal(_) => Some("decimal"),
        Scalar::DateTime(_) => Some("datetime"),
        Scalar::String(_) => Some("string"),
    }
}

/// Whether an active relationship joins the two model tables through `column`, in either
/// direction. Only a relationship key column is the same column on both sides; a same-named
/// non-key column keeps its own lineage.
fn related_key_column(ev: &Evaluator<'_>, left: usize, right: usize, column: &str) -> bool {
    let Some(left_table) = ev.model().tables.get(left) else { return false };
    let Some(right_table) = ev.model().tables.get(right) else { return false };
    ev.model().relationships.iter().any(|relationship| {
        if relationship.inactive {
            return false;
        }
        let key = relationship.from_column.eq_ignore_ascii_case(column) && relationship.to_column.eq_ignore_ascii_case(column);
        let forward = relationship.from_table.eq_ignore_ascii_case(&left_table.name) && relationship.to_table.eq_ignore_ascii_case(&right_table.name);
        let backward =
            relationship.from_table.eq_ignore_ascii_case(&right_table.name) && relationship.to_table.eq_ignore_ascii_case(&left_table.name);
        key && (forward || backward)
    })
}

/// The key a natural join compares: text folds to the model collation, every other type keeps its
/// exact scalar key. A join does not coerce, so `Integer(2)` and `Decimal(2.0)` do not match.
fn join_key(value: &Scalar) -> ScalarKey {
    match ScalarKey::from(value) {
        ScalarKey::String(text) => ScalarKey::String(text.to_lowercase()),
        key => key,
    }
}

/// Whether a row cannot supply one of its key columns: an unavailable computed cell holds a
/// placeholder BLANK, which must not join or index a genuine BLANK key.
fn key_cell_unavailable(table: &TableValue, row_index: usize, columns: impl IntoIterator<Item = usize>) -> bool {
    let unavailable = table.unavailable_in_row(row_index);
    !unavailable.is_empty() && columns.into_iter().any(|column| unavailable.contains(&column))
}

/// `NATURALINNERJOIN`/`NATURALLEFTOUTERJOIN`. The result keeps every left column and appends the
/// right columns that did not take part in the join.
fn natural_join(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context, outer: bool) -> Result<TableValue, EvalError> {
    let left_expr = args.first().ok_or_else(|| EvalError::new("natural join needs two tables"))?;
    let right_expr = args.get(1).ok_or_else(|| EvalError::new("natural join needs two tables"))?;
    let left = ev.eval_table(left_expr, ctx)?;
    let right = ev.eval_table(right_expr, ctx)?;
    let (common, right_only) = natural_join_columns(ev, &left, &right)?;

    let mut origins: Vec<Option<(usize, usize)>> = (0..left.columns.len()).map(|position| resolved_origin(ev, &left, position)).collect();
    origins.extend(right_only.iter().map(|&index| resolved_origin(ev, &right, index)));
    let mut columns = left.columns.clone();
    columns.extend(right_only.iter().map(|index| right.columns[*index].clone()));

    let mut matches: BTreeMap<Vec<ScalarKey>, Vec<usize>> = BTreeMap::new();
    for (index, row) in right.rows.iter().enumerate() {
        // A key cell the row cannot supply holds a placeholder BLANK: it must not join a genuine
        // BLANK key.
        if key_cell_unavailable(&right, index, common.iter().map(|(_, right_column)| *right_column)) {
            continue;
        }
        let key: Vec<ScalarKey> = common.iter().map(|(_, right_column)| row.get(*right_column).map(join_key).unwrap_or(ScalarKey::Blank)).collect();
        // A NaN key never joins, so it must not match a left row carrying the same bits.
        if key.iter().any(crate::value::is_nan_key) {
            continue;
        }
        matches.entry(key).or_default().push(index);
    }

    let matched_cleared = crate::eval::filter::cleared_filters_of([&left, &right]);
    // Uniform removals stay in the table-wide fallback; per-row provenance is only retained when
    // the joined rows can actually differ.
    let varying_removals =
        left.row_cleared_filters.is_some() || right.row_cleared_filters.is_some() || (outer && left.cleared_filters != matched_cleared);
    let mut rows = Vec::new();
    let mut row_cleared: Vec<Vec<(usize, usize)>> = Vec::new();
    // A joined row keeps every left column and appends the right-only columns: the operands'
    // unavailable computed cells move to the output positions they occupy, and a common column
    // the right operand contributes is dropped with its marker.
    let tracking_unavailable = !left.row_unavailable.is_empty() || !right.row_unavailable.is_empty();
    let left_width = left.columns.len();
    let mut row_unavailable: Vec<Vec<usize>> = Vec::new();
    let mut output_bytes = 0usize;
    let blank = Scalar::Blank;
    for (left_index, left_row) in left.rows.iter().enumerate() {
        let key: Vec<ScalarKey> =
            common.iter().map(|(left_column, _)| left_row.get(*left_column).map(join_key).unwrap_or(ScalarKey::Blank)).collect();
        let left_bytes = crate::eval::row_bytes(left_row);
        let matched =
            if key_cell_unavailable(&left, left_index, common.iter().map(|(left_column, _)| *left_column)) { None } else { matches.get(&key) };
        match matched {
            Some(indices) => {
                if rows.len() + indices.len() > MAX_GENERATED_ROWS {
                    return Err(EvalError::new("natural join result is too large"));
                }
                for index in indices {
                    // Charge the copied payload before allocating the output row, so a wide left
                    // value repeated across many right rows cannot grow past the byte ceiling.
                    let right_bytes: usize =
                        right_only.iter().map(|column| crate::eval::scalar_bytes(right.rows[*index].get(*column).unwrap_or(&blank))).sum();
                    output_bytes = output_bytes.saturating_add(left_bytes.saturating_add(right_bytes));
                    if output_bytes > MAX_GENERATED_BYTES {
                        return Err(EvalError::new("natural join result is too large"));
                    }
                    let mut row = left_row.clone();
                    row.extend(right_only.iter().map(|column| right.rows[*index].get(*column).cloned().unwrap_or(Scalar::Blank)));
                    rows.push(row);
                    if tracking_unavailable {
                        let mut combined = left.unavailable_in_row(left_index).to_vec();
                        let right_row = right.unavailable_in_row(*index);
                        if !right_row.is_empty() {
                            for (slot, &column) in right_only.iter().enumerate() {
                                if right_row.contains(&column) {
                                    combined.push(left_width + slot);
                                }
                            }
                        }
                        row_unavailable.push(combined);
                    }
                    if varying_removals {
                        let mut removals = left.row_removals(left_index);
                        for removal in right.row_removals(*index) {
                            if !removals.contains(&removal) {
                                removals.push(removal);
                            }
                        }
                        output_bytes = output_bytes.saturating_add(removals.len().saturating_mul(std::mem::size_of::<(usize, usize)>()));
                        if output_bytes > MAX_GENERATED_BYTES {
                            return Err(EvalError::new("natural join result is too large"));
                        }
                        row_cleared.push(removals);
                    }
                }
            }
            None if outer => {
                output_bytes = output_bytes.saturating_add(left_bytes.saturating_add(right_only.len() * crate::eval::scalar_bytes(&Scalar::Blank)));
                if output_bytes > MAX_GENERATED_BYTES {
                    return Err(EvalError::new("natural join result is too large"));
                }
                let mut row = left_row.clone();
                row.extend(vec![Scalar::Blank; right_only.len()]);
                rows.push(row);
                if tracking_unavailable {
                    // The padded right cells are ordinary blanks; only the left row's markers stay.
                    row_unavailable.push(left.unavailable_in_row(left_index).to_vec());
                }
                if varying_removals {
                    let removals = left.row_removals(left_index);
                    output_bytes = output_bytes.saturating_add(removals.len().saturating_mul(std::mem::size_of::<(usize, usize)>()));
                    if output_bytes > MAX_GENERATED_BYTES {
                        return Err(EvalError::new("natural join result is too large"));
                    }
                    row_cleared.push(removals);
                }
            }
            None => {}
        }
        if rows.len() > MAX_GENERATED_ROWS {
            return Err(EvalError::new("natural join result is too large"));
        }
    }
    let mut result = TableValue::new(columns, rows).with_column_origins(origins).with_cleared_filters(matched_cleared);
    if tracking_unavailable {
        result = result.with_row_unavailable(row_unavailable);
    }
    Ok(if varying_removals { result.with_effective_row_cleared_filters(row_cleared) } else { result })
}

/// `NATURALJOINUSAGE(<Table>)` only has meaning as a value filter of `SUMMARIZECOLUMNS`, where it
/// marks the table as participating in the natural join. Standalone, the argument is already the
/// table that the filter would add, so returning it is the identity behavior.
fn natural_join_usage(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let arg = args.first().ok_or_else(|| EvalError::new("NATURALJOINUSAGE needs a table expression"))?;
    ev.eval_table(arg, ctx)
}

/// One point of the sampled axis: its position in the source table plus the numeric axis and
/// measure values.
struct AxisPoint {
    row: usize,
    axis: f64,
    measure: f64,
}

/// Picks, inside every bin of the global axis range, the rows holding the local minimum and the
/// local maximum of the measure for each series.
fn sample_bins(groups: &[Vec<AxisPoint>], bins: usize, min_axis: f64, max_axis: f64) -> Vec<Vec<usize>> {
    let width = max_axis - min_axis;
    // A span that overflows to infinity still has finite bounds: scale the bounds and point
    // before subtracting so the relative positions stay meaningful instead of every point
    // collapsing into one bin.
    let scale = max_axis.abs().max(min_axis.abs());
    let relative = |value: f64| -> f64 {
        if width <= 0.0 || width.is_nan() {
            0.0
        } else if width.is_finite() {
            (value - min_axis) / width
        } else if scale.is_finite() && scale > 0.0 {
            ((value / scale) - (min_axis / scale)) / ((max_axis / scale) - (min_axis / scale))
        } else {
            0.0
        }
    };
    groups
        .iter()
        .map(|points| {
            let mut buckets: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
            for (index, point) in points.iter().enumerate() {
                let raw = (relative(point.axis) * bins as f64).floor();
                let bin = (raw.max(0.0) as usize).min(bins.saturating_sub(1));
                buckets
                    .entry(bin)
                    .and_modify(|(min_index, max_index)| {
                        if point.measure < points[*min_index].measure {
                            *min_index = index;
                        }
                        if point.measure > points[*max_index].measure {
                            *max_index = index;
                        }
                    })
                    .or_insert((index, index));
            }
            let mut selected = Vec::with_capacity(buckets.len() * 2);
            for (min_index, max_index) in buckets.values() {
                selected.push(points[*min_index].row);
                if min_index != max_index {
                    selected.push(points[*max_index].row);
                }
            }
            selected
        })
        .collect()
}

/// `SAMPLEAXISWITHLOCALMINMAX(<Size>, <Table>, <Axis>, <Measure>, <MinResolution>, ...)`.
///
/// The axis is divided into `Size` equal bins over its global range; every bin keeps the rows with
/// the local minimum and maximum measure for each series. `MinResolution`/`MaxResolution` bound
/// the number of rows selected per series, and the bin count is adjusted for a few iterations to
/// satisfy them. Series selection accepts the documented `NONE`/`ALPHABETICAL` criteria and the
/// ascending/descending order. The remaining engine-only tuning arguments are validated and
/// bounded but do not change the result.
fn sample_axis_with_local_min_max(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    if args.len() < 5 {
        return Err(EvalError::new("SAMPLEAXISWITHLOCALMINMAX needs at least five arguments"));
    }
    let size_value = ev.eval(&args[0], ctx)?.to_number().ok_or_else(|| EvalError::new("SAMPLEAXISWITHLOCALMINMAX Size must be numeric"))?;
    if !size_value.is_finite() || size_value < 1.0 {
        return Err(EvalError::new("SAMPLEAXISWITHLOCALMINMAX Size must be a positive integer"));
    }
    let size = (size_value.floor() as usize).min(MAX_GENERATED_ROWS);

    let table = ev.eval_table(&args[1], ctx)?;
    let axis_index = column_position(ev, &table, &args[2])?;
    let measure_expr = &args[3];
    let min_resolution_value =
        ev.eval(&args[4], ctx)?.to_number().ok_or_else(|| EvalError::new("SAMPLEAXISWITHLOCALMINMAX MinResolution must be numeric"))?;
    if !min_resolution_value.is_finite() || min_resolution_value < 1.0 {
        return Err(EvalError::new("SAMPLEAXISWITHLOCALMINMAX MinResolution must be a positive integer"));
    }
    let min_resolution = (min_resolution_value.floor() as usize).min(MAX_GENERATED_ROWS);

    // Optional dynamic series is a column argument; any other trailing argument is an option. A
    // qualified reference resolves by model origin or matching lineage, not the first same name;
    // a column argument that fails to resolve reports that error instead of becoming an option.
    let dynamic_series = match args.get(5) {
        Some(expr) if matches!(expr, BoundExpr::Column { .. } | BoundExpr::UnqualifiedColumn { .. }) => Some(column_position(ev, &table, expr)?),
        _ => None,
    };
    let mut option_index = if dynamic_series.is_some() { 6 } else { 5 };
    let mut take_option = |ctx: &mut Context| -> Option<Result<Scalar, EvalError>> {
        let value = args.get(option_index).map(|expr| ev.eval(expr, ctx));
        option_index += 1;
        value
    };

    let mut criteria = String::from("NONE");
    let mut ascending = true;
    let mut max_resolution: Option<usize> = None;
    let mut max_series: Option<usize> = None;
    let mut max_iterations = 10usize;

    if let Some(value) = take_option(ctx) {
        let value = value?;
        if !value.is_blank() {
            criteria = value.to_text().to_ascii_uppercase();
            if criteria != "NONE" && criteria != "ALPHABETICAL" {
                return Err(EvalError::new("SAMPLEAXISWITHLOCALMINMAX DynamicSeriesSelectionCriteria must be NONE or ALPHABETICAL"));
            }
        }
    }
    if let Some(value) = take_option(ctx) {
        let value = value?;
        if !value.is_blank() {
            ascending = value.to_bool().ok_or_else(|| EvalError::new("SAMPLEAXISWITHLOCALMINMAX DynamicSeriesSelectionOrder must be Boolean"))?;
        }
    }
    if let Some(value) = take_option(ctx) {
        let value = value?;
        if !value.is_blank() {
            let number = value.to_number().ok_or_else(|| EvalError::new("SAMPLEAXISWITHLOCALMINMAX MaxResolution must be numeric"))?;
            let number = (number.floor() as usize).max(1);
            max_resolution = Some(number);
        }
    }
    if let Some(value) = take_option(ctx) {
        let value = value?;
        if !value.is_blank() {
            let number = value.to_number().ok_or_else(|| EvalError::new("SAMPLEAXISWITHLOCALMINMAX MaxDynamicSeries must be numeric"))?;
            max_series = Some((number.floor() as usize).max(1));
        }
    }
    if let Some(value) = take_option(ctx) {
        let value = value?;
        if !value.is_blank() {
            let number = value.to_number().ok_or_else(|| EvalError::new("SAMPLEAXISWITHLOCALMINMAX MaxIterations must be numeric"))?;
            max_iterations = (number.floor() as usize).clamp(1, 10_000);
        }
    }

    // Evaluate the axis and measure once per row; a blank axis row cannot be binned and is
    // ignored, matching the chart behavior of dropping empty points.
    let mut point_rows: Vec<Option<AxisPoint>> = Vec::with_capacity(table.rows.len());
    for (row_index, row) in table.rows.iter().enumerate() {
        // A cell the row cannot supply is unavailable, not BLANK: report it instead of treating
        // the point as an empty axis value and dropping it.
        if table.unavailable_in_row(row_index).contains(&axis_index) {
            return Err(EvalError::new("SAMPLEAXISWITHLOCALMINMAX axis value is unavailable"));
        }
        let axis = row.get(axis_index).filter(|value| !value.is_blank()).and_then(Scalar::to_number);
        let Some(axis) = axis else {
            point_rows.push(None);
            continue;
        };
        ctx.rows.push(frame_for_index(ev, &table, row, row_index));
        let measure = ev.eval(measure_expr, ctx);
        ctx.rows.pop();
        let measure = measure?.to_number().ok_or_else(|| EvalError::new("SAMPLEAXISWITHLOCALMINMAX Measure must be numeric"))?;
        point_rows.push(Some(AxisPoint { row: row_index, axis, measure }));
    }

    // Partition the points by the dynamic series, in first-seen order, with a key index so
    // grouping is linear rather than scanning every earlier series for each point.
    let mut groups: Vec<(ScalarKey, Vec<AxisPoint>)> = Vec::new();
    let mut group_positions: BTreeMap<ScalarKey, usize> = BTreeMap::new();
    for (row_index, point) in point_rows.into_iter().enumerate() {
        let Some(point) = point else { continue };
        let key = match dynamic_series {
            Some(column) => {
                if table.unavailable_in_row(row_index).contains(&column) {
                    return Err(EvalError::new("SAMPLEAXISWITHLOCALMINMAX dynamic series value is unavailable"));
                }
                table.rows.get(row_index).and_then(|row| row.get(column)).map(|value| folded_key(&ScalarKey::from(value))).unwrap_or(ScalarKey::Blank)
            }
            None => ScalarKey::Blank,
        };
        if let Some(&position) = group_positions.get(&key) {
            groups[position].1.push(point);
        } else {
            group_positions.insert(key.clone(), groups.len());
            groups.push((key, vec![point]));
        }
    }
    if criteria == "ALPHABETICAL" {
        groups.sort_by(|a, b| a.0.cmp(&b.0));
    }
    if !ascending {
        groups.reverse();
    }
    if let Some(limit) = max_series {
        groups.truncate(limit);
    }
    let groups: Vec<Vec<AxisPoint>> = groups.into_iter().map(|(_, points)| points).collect();
    if groups.is_empty() {
        return Ok(TableValue::new(table.columns, Vec::new())
            .with_lineage_if(table.lineage)
            .with_column_origins(table.origins.clone())
            .with_cleared_filters(table.cleared_filters.iter().copied()));
    }
    if max_resolution.is_some_and(|limit| limit < min_resolution) {
        return Err(EvalError::new("SAMPLEAXISWITHLOCALMINMAX MaxResolution cannot be lower than MinResolution"));
    }

    let (Some(min_axis), Some(max_axis)) =
        (groups.iter().flatten().map(|point| point.axis).reduce(f64::min), groups.iter().flatten().map(|point| point.axis).reduce(f64::max))
    else {
        return Ok(TableValue::new(table.columns, Vec::new())
            .with_lineage_if(table.lineage)
            .with_column_origins(table.origins.clone())
            .with_cleared_filters(table.cleared_filters.iter().copied()));
    };

    let row_total: usize = groups.iter().map(Vec::len).sum();
    let mut rows: Vec<usize> = if row_total < size {
        // Below Size no binning happens: every plotted row is returned.
        groups.iter().flatten().map(|point| point.row).collect()
    } else {
        let start = size.min(row_total.max(1)).max(1);
        let mut selected = sample_bins(&groups, start, min_axis, max_axis);
        let feasible = |selected: &[Vec<usize>]| {
            let counts: Vec<usize> = selected.iter().map(Vec::len).collect();
            let smallest = counts.iter().copied().min().unwrap_or(0);
            let largest = counts.iter().copied().max().unwrap_or(0);
            smallest >= min_resolution && max_resolution.is_none_or(|limit| largest <= limit)
        };
        if !feasible(&selected) {
            // The selected row count is not monotone in the bin count: two tied measures in one bin
            // select a single row, so doubling and halving from `Size` can alternate between two
            // counts and never try the one in between (2, 4, 3, 4 rows for 1..4 bins). Try the
            // nearest counts on both sides, then the doubling chain that reaches a large
            // MinResolution, and keep the first count that satisfies both bounds. `MaxIterations`
            // bounds how many counts are tried.
            // Count the actual sampling calls against `MaxIterations` and never retry a bin count
            // (a clamped `row_total` candidate would otherwise be sampled thousands of times).
            let mut attempted: BTreeSet<usize> = BTreeSet::from([start]);
            let mut samples = 0usize;
            'search: for step in 1..=max_iterations {
                let candidates = [start.saturating_add(step), start.saturating_sub(step), start.saturating_mul(1 << step.min(20)).min(row_total)];
                for candidate in candidates {
                    if candidate == 0 || candidate > row_total || !attempted.insert(candidate) {
                        continue;
                    }
                    if samples >= max_iterations {
                        break 'search;
                    }
                    samples += 1;
                    let attempt = sample_bins(&groups, candidate, min_axis, max_axis);
                    if feasible(&attempt) {
                        selected = attempt;
                        break 'search;
                    }
                }
            }
        }
        selected.into_iter().flatten().collect()
    };
    rows.sort_unstable();
    rows.dedup();
    let indices = rows;
    let rows = indices.iter().filter_map(|&index| table.rows.get(index).cloned()).collect();
    Ok(TableValue::new(table.columns.clone(), rows)
        .with_lineage_if(table.lineage)
        .with_column_origins(table.origins.clone())
        .with_cleared_filters(table.cleared_filters.iter().copied())
        .with_projected_row_positions(&table, &indices)
        .with_projected_row_cleared_filters(&table, &indices)
        .with_projected_row_unavailable(&table, &indices))
}

/// `SUBSTITUTEWITHINDEX(<Table>, <Name>, <SemiJoinIndexTable>, <Expression> [, <Order>] ...)`.
///
/// Semijoins the two tables on their common columns, replacing those columns with a zero-based
/// index taken from the position of the matching row in the second table. The second table is
/// ordered by the supplied expressions before the index is assigned.
fn substitute_with_index(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    if args.len() < 4 {
        return Err(EvalError::new("SUBSTITUTEWITHINDEX needs at least four arguments"));
    }
    let table = ev.eval_table(&args[0], ctx)?;
    let name = match args.get(1) {
        Some(BoundExpr::Literal(Literal::String(name))) => name.clone(),
        _ => return Err(EvalError::new("SUBSTITUTEWITHINDEX needs a literal index column name")),
    };
    let index_table = ev.eval_table(&args[2], ctx)?;
    let (common, _) = natural_join_columns_with(ev, &table, &index_table, true)?;

    // The remaining arguments alternate an order expression and an optional order flag.
    let mut order_specs: Vec<(&BoundExpr, bool)> = Vec::new();
    let mut index = 3;
    while index < args.len() {
        // A literal flag or an `ASC`/`DESC` keyword is an `Order`; anything else is the next order
        // expression, so `SUBSTITUTEWITHINDEX(T, "Idx", I, I[A], I[B])` sorts by both columns.
        let flag = match args.get(index + 1) {
            Some(BoundExpr::Literal(Literal::Boolean(value))) => Some(*value),
            Some(BoundExpr::Literal(Literal::Integer(value))) => Some(*value != 0),
            Some(BoundExpr::Literal(Literal::Decimal(value))) => Some(*value != 0.0),
            Some(BoundExpr::Keyword(word)) if word.eq_ignore_ascii_case("ASC") => Some(true),
            Some(BoundExpr::Keyword(word)) if word.eq_ignore_ascii_case("DESC") => Some(false),
            // A zero-argument `TRUE()`/`FALSE()` call is the function spelling of the same flag.
            Some(BoundExpr::Call { spec, args }) if args.is_empty() && spec.name.eq_ignore_ascii_case("TRUE") => Some(true),
            Some(BoundExpr::Call { spec, args }) if args.is_empty() && spec.name.eq_ignore_ascii_case("FALSE") => Some(false),
            _ => None,
        };
        // An omitted order sorts descending, like RANKX and SUBSTITUTEWITHINDEX's documented
        // default; an explicit `0`/`FALSE`/`DESC` keeps that direction and `1`/`TRUE`/`ASC`
        // reverses it. A quoted `ASC`/`DESC` is not a flag: it is read as the next order
        // expression, which sorts by a constant.
        order_specs.push((&args[index], flag.unwrap_or(false)));
        index += if flag.is_some() { 2 } else { 1 };
    }

    let mut order: Vec<usize> = (0..index_table.rows.len()).collect();
    if !order_specs.is_empty() {
        let mut keys: Vec<Vec<Scalar>> = Vec::with_capacity(index_table.rows.len());
        for (position, row) in index_table.rows.iter().enumerate() {
            ctx.rows.push(frame_for_index(ev, &index_table, row, position));
            let row_keys = order_specs.iter().map(|(expr, _)| ev.eval(expr, ctx)).collect::<Result<Vec<_>, _>>();
            ctx.rows.pop();
            keys.push(row_keys?);
        }
        order.sort_by(|a, b| {
            for (position, (_, ascending)) in order_specs.iter().enumerate() {
                let ordering = match (keys[*a].get(position), keys[*b].get(position)) {
                    (Some(left), Some(right)) => total_order(left, right),
                    _ => Ordering::Equal,
                };
                match ordering {
                    Ordering::Equal => {}
                    other => return if *ascending { other } else { other.reverse() },
                }
            }
            Ordering::Equal
        });
    }

    let mut positions: BTreeMap<Vec<ScalarKey>, usize> = BTreeMap::new();
    for (position, row_index) in order.iter().enumerate() {
        let Some(row) = index_table.rows.get(*row_index) else { continue };
        // A key cell the index table row cannot supply holds a placeholder BLANK: it must not
        // receive an index.
        if key_cell_unavailable(&index_table, *row_index, common.iter().map(|(_, right_column)| *right_column)) {
            continue;
        }
        let key: Vec<ScalarKey> = common.iter().map(|(_, right_column)| row.get(*right_column).map(join_key).unwrap_or(ScalarKey::Blank)).collect();
        // A NaN key never joins, so it must not receive an index.
        if key.iter().any(crate::value::is_nan_key) {
            continue;
        }
        positions.entry(key).or_insert(position);
    }

    let dropped: BTreeSet<usize> = common.iter().map(|(left_column, _)| *left_column).collect();
    let mut columns: Vec<TableColumn> =
        table.columns.iter().enumerate().filter(|(column, _)| !dropped.contains(column)).map(|(_, column)| column.clone()).collect();
    let mut origins: Vec<Option<(usize, usize)>> =
        (0..table.columns.len()).filter(|column| !dropped.contains(column)).map(|position| resolved_origin(ev, &table, position)).collect();
    origins.push(None);
    if columns.iter().any(|column| column.name.eq_ignore_ascii_case(&name)) {
        return Err(EvalError::new(format!("SUBSTITUTEWITHINDEX index column `{name}` collides with a retained column")));
    }
    columns.push(TableColumn { name });

    let mut rows = Vec::new();
    let mut kept_indices = Vec::new();
    for (row_index, row) in table.rows.iter().enumerate() {
        // A key cell the row cannot supply holds a placeholder BLANK: it must not match an index.
        if key_cell_unavailable(&table, row_index, common.iter().map(|(left_column, _)| *left_column)) {
            continue;
        }
        let key: Vec<ScalarKey> = common.iter().map(|(left_column, _)| row.get(*left_column).map(join_key).unwrap_or(ScalarKey::Blank)).collect();
        let Some(position) = positions.get(&key) else { continue };
        let mut output: Vec<Scalar> = table
            .columns
            .iter()
            .enumerate()
            .filter(|(column, _)| !dropped.contains(column))
            .filter_map(|(index, _)| row.get(index).cloned())
            .collect();
        output.push(Scalar::Integer(*position as i64));
        rows.push(output);
        kept_indices.push(row_index);
    }
    // A retained source cell keeps its unavailable marker at the position it takes once the
    // replaced common columns are gone; a dropped column takes its marker with it, and the
    // appended index column is always available.
    let retained: Vec<usize> = (0..table.columns.len()).filter(|column| !dropped.contains(column)).collect();
    let unavailable =
        crate::value::project_row_unavailable(&table.row_unavailable, &kept_indices, |column| retained.iter().position(|&kept| kept == column));
    let mut result = TableValue::new(columns, rows)
        .with_column_origins(origins)
        .with_cleared_filters(table.cleared_filters.iter().copied())
        .with_projected_row_cleared_filters(&table, &kept_indices);
    if !unavailable.is_empty() {
        result = result.with_row_unavailable(unavailable);
    }
    Ok(result)
}
