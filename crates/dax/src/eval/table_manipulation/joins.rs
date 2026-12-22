//! Table manipulation: joins, generation and row shaping.
//!
//! The functions here are table-valued: `DETAILROWS`, `FILTERS`, `GENERATE`, `GENERATEALL`,
//! `GENERATESERIES`, the `NATURAL*` joins, `NATURALJOINUSAGE`, `SAMPLEAXISWITHLOCALMINMAX` and
//! `SUBSTITUTEWITHINDEX`. Every dispatcher returns `None` for names owned by another family.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use super::support::{eval_all, frame_for, synthesized_frame_for, total_order};
use super::*;
use crate::ast::Literal;
use crate::value::distinct_key;

/// Hard ceiling for tables produced row-by-row by `GENERATE*`/`GENERATESERIES`. The limit keeps
/// a pathological argument from exhausting memory; real DAX results never approach it.
const MAX_GENERATED_ROWS: usize = 1_000_000;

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

/// Resolves a column argument against the columns of an already evaluated table.
fn column_position(ev: &Evaluator<'_>, table: &TableValue, expr: &BoundExpr) -> Result<usize, EvalError> {
    let name = column_name(ev, expr).ok_or_else(|| EvalError::new("expected a column reference"))?;
    table.column_index(&name).ok_or_else(|| EvalError::new(format!("column `{name}` is not part of the table")))
}

/// The model identity of one source column, or `None` for a computed column.
fn column_identity(ev: &Evaluator<'_>, table: &TableValue, index: usize) -> Option<(usize, usize)> {
    if let Some(identities) = &table.column_identities {
        return identities.get(index).copied().flatten();
    }
    let lineage = table.lineage?;
    let name = &table.columns.get(index)?.name;
    ev.model().column_index(lineage, name).map(|column| (lineage, column))
}

fn column_identities(ev: &Evaluator<'_>, table: &TableValue) -> Vec<Option<(usize, usize)>> {
    (0..table.columns.len()).map(|index| column_identity(ev, table, index)).collect()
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
    let source = ev.table(*table, &FilterContext::default());
    let direct = ctx.filters.filters.get(&(*table, *column));
    let mut seen = BTreeSet::new();
    let rows = source
        .column(*column)
        .into_iter()
        .filter(|value| {
            // Filters match with the model's collation: a key set from `"east"` keeps `"East"`.
            direct.is_none_or(|keys| {
                let wanted = ScalarKey::from(value);
                keys.contains(&wanted) || keys.iter().any(|allowed| crate::value::folded_key(allowed) == crate::value::folded_key(&wanted))
            })
        })
        .filter(|value| seen.insert(distinct_key(value)))
        .map(|value| vec![value])
        .collect();
    Ok(TableValue::new(vec![TableColumn { name }], rows).with_lineage(*table))
}

/// Fits `row` to `width` cells. A table expression can hold a row shorter than its header (a
/// `UNION` keeps the first `ROW`'s width and a short later row), so appending another table's
/// cells to an unfitted row would put them under the wrong columns; a longer row is trimmed the
/// same way so every output row matches the headers.
fn fit_to(row: &mut Vec<Scalar>, width: usize) {
    row.resize(width, Scalar::Blank);
}

/// The columns a table expression produces, when they can be read without evaluating it.
///
/// Only the shapes that carry their schema in the expression are handled; everything else falls
/// back to the blank-frame probe in [`generate_schema`].
fn static_table_schema(ev: &Evaluator<'_>, expr: &BoundExpr) -> Option<Vec<TableColumn>> {
    match expr {
        BoundExpr::Table(table) => {
            ev.model().tables.get(*table).map(|table| table.columns.iter().map(|column| TableColumn { name: column.name.clone() }).collect())
        }
        BoundExpr::TableConstructor(_) => Some(vec![TableColumn { name: "Value".into() }]),
        BoundExpr::Call { spec, args } => match spec.name.to_ascii_uppercase().as_str() {
            "ROW" => {
                let mut columns = Vec::new();
                for pair in args.chunks(2) {
                    match pair.first() {
                        Some(BoundExpr::Literal(Literal::String(name))) => columns.push(TableColumn { name: name.clone() }),
                        _ => return None,
                    }
                }
                Some(columns)
            }
            "ADDCOLUMNS" => {
                let mut columns = static_table_schema(ev, args.first()?)?;
                for pair in args[1..].chunks(2) {
                    match pair.first() {
                        Some(BoundExpr::Literal(Literal::String(name))) => columns.push(TableColumn { name: name.clone() }),
                        _ => return None,
                    }
                }
                Some(columns)
            }
            "SELECTCOLUMNS" => {
                let mut columns = Vec::new();
                for pair in args[1..].chunks(2) {
                    let name = match pair.first() {
                        Some(BoundExpr::Literal(Literal::String(name))) => name.clone(),
                        Some(expr) => column_name(ev, expr)?,
                        None => return None,
                    };
                    columns.push(TableColumn { name });
                }
                Some(columns)
            }
            // These return the source table's columns unchanged (or a subset of its rows).
            "FILTER"
            | "ALL"
            | "ALLEXCEPT"
            | "ALLNOBLANKROW"
            | "ALLSELECTED"
            | "CALCULATETABLE"
            | "DISTINCT"
            | "VALUES"
            | "TOPNSKIP"
            | "TOPNPERLEVEL"
            | "SAMPLEAXISWITHLOCALMINMAX" => static_table_schema(ev, args.first()?),
            _ => None,
        },
        _ => None,
    }
}

/// The schema of GENERATE's second expression for an empty first table.
///
/// The static route never evaluates `second`. When the expression's shape is unknown, evaluate it
/// once with a blank frame for the empty left table so a column reference still resolves; the
/// result itself is discarded.
fn generate_schema(ev: &Evaluator<'_>, left: &TableValue, second: &BoundExpr, ctx: &mut Context) -> Option<Vec<TableColumn>> {
    if let Some(schema) = static_table_schema(ev, second) {
        return Some(schema);
    }
    let blank = vec![Scalar::Blank; left.columns.len()];
    ctx.rows.push(synthesized_frame_for(ev, left, &blank));
    let right = ev.eval_table(second, ctx);
    ctx.rows.pop();
    right.ok().map(|table| table.columns).filter(|columns| !columns.is_empty())
}

/// `GENERATE`/`GENERATEALL`: evaluates the second table expression in the row context of every
/// first-table row. `GENERATE` drops rows whose second table is empty; `GENERATEALL` keeps them
/// with blanks in the second table's columns.
fn generate(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context, keep_empty: bool) -> Result<TableValue, EvalError> {
    let first = args.first().ok_or_else(|| EvalError::new("GENERATE needs two table arguments"))?;
    let second = args.get(1).ok_or_else(|| EvalError::new("GENERATE needs two table arguments"))?;
    let left = ev.eval_table(first, ctx)?;
    let mut evaluated = Vec::with_capacity(left.rows.len());
    let mut output_rows = 0usize;
    for (row_index, row) in left.rows.iter().enumerate() {
        ctx.rows.push(frame_for(ev, &left, row, row_index));
        let right = ev.eval_table(second, ctx);
        ctx.rows.pop();
        let right = right?;
        output_rows = output_rows.saturating_add(if right.rows.is_empty() && keep_empty { 1 } else { right.rows.len() });
        if output_rows > MAX_GENERATED_ROWS {
            return Err(EvalError::new("GENERATE result is too large"));
        }
        evaluated.push((row.clone(), right));
    }

    // The second table's schema is the same for every row. Take it from the first evaluation that
    // produced columns (an empty result still carries its columns).
    let mut schema: Option<Vec<TableColumn>> = None;
    let mut schema_identities: Option<Vec<Option<(usize, usize)>>> = None;
    for (_, right) in &evaluated {
        if right.columns.is_empty() {
            continue;
        }
        match &schema {
            None => {
                for column in &right.columns {
                    if left.columns.iter().any(|candidate| candidate.name.eq_ignore_ascii_case(&column.name)) {
                        return Err(EvalError::new(format!("GENERATE column `{}` appears in both tables", column.name)));
                    }
                }
                schema = Some(right.columns.clone());
                schema_identities = Some(column_identities(ev, right));
            }
            Some(known) => {
                let same = known.len() == right.columns.len() && known.iter().zip(&right.columns).all(|(a, b)| a.name.eq_ignore_ascii_case(&b.name));
                if !same {
                    return Err(EvalError::new("GENERATE second table changed its columns between rows"));
                }
            }
        }
    }

    // An empty first table never evaluated the second expression, so its columns were unknown.
    // Resolve them from the expression's shape first: a ROW/ADDCOLUMNS/FILTER over columns names
    // its schema without evaluating row expressions (which need a row frame), and a table
    // reference is not materialized. Only an expression whose schema cannot be read statically is
    // probed once with a blank frame for the empty left table.
    if evaluated.is_empty()
        && let Some(schema_columns) = generate_schema(ev, &left, second, ctx)
        && !schema_columns.is_empty()
    {
        for column in &schema_columns {
            if left.columns.iter().any(|candidate| candidate.name.eq_ignore_ascii_case(&column.name)) {
                return Err(EvalError::new(format!("GENERATE column `{}` appears in both tables", column.name)));
            }
        }
        schema = Some(schema_columns);
    }

    let left_width = left.columns.len();
    let fill = schema.as_ref().map_or(0, Vec::len);
    let mut columns = left.columns.clone();
    let mut identities = column_identities(ev, &left);
    if let Some(schema) = &schema {
        columns.extend(schema.iter().cloned());
        identities.extend(schema_identities.unwrap_or_else(|| vec![None; schema.len()]));
    } else {
        identities.resize(columns.len(), None);
    }
    let mut rows = Vec::with_capacity(output_rows);
    for (left_row, right) in evaluated {
        let mut left_row = left_row;
        fit_to(&mut left_row, left_width);
        if right.rows.is_empty() {
            if keep_empty {
                left_row.resize(left_width + fill, Scalar::Blank);
                rows.push(left_row);
            }
            continue;
        }
        for right_row in right.rows {
            let mut right_row = right_row;
            fit_to(&mut right_row, fill);
            let mut row = left_row.clone();
            row.extend(right_row);
            rows.push(row);
        }
    }
    Ok(TableValue::new(columns, rows).with_column_identities(identities))
}

/// `GENERATESERIES(<Start>, <End> [, <Increment>])`: a `Value` column from start to end in
/// positive increments (default 1). An end below the start yields an empty table.
fn generate_series(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    let values = eval_all(ev, args, ctx)?;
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
    // The result type follows the arguments: dates stay dates, all-integer arguments stay
    // integers, anything else is a decimal. Check the exact integer branch before converting to
    // f64: large i64 endpoints round and would otherwise estimate one extra row.
    let date = matches!(values.first(), Some(Scalar::DateTime(_)));
    let integer = matches!(values.first(), Some(Scalar::Integer(_)))
        && matches!(values.get(1), Some(Scalar::Integer(_)))
        && values.get(2).is_none_or(|value| matches!(value, Scalar::Integer(_)));
    if integer {
        // `i64` bounds are exact; going through `f64` collapses 9007199254740992 and
        // 9007199254740993 onto the same value and loses the endpoint.
        let (Some(Scalar::Integer(start)), Some(Scalar::Integer(end))) = (values.first(), values.get(1)) else {
            return Err(EvalError::new("GENERATESERIES arguments must be numbers"));
        };
        let step = match values.get(2) {
            Some(Scalar::Integer(step)) => *step,
            None => 1,
            _ => return Err(EvalError::new("GENERATESERIES increment must be an integer")),
        };
        if step <= 0 {
            return Err(EvalError::new("GENERATESERIES increment must be a positive value"));
        }
        let columns = vec![TableColumn { name: "Value".into() }];
        if end < start {
            return Ok(TableValue::new(columns, Vec::new()));
        }
        let span = i128::from(*end) - i128::from(*start);
        let count = span / i128::from(step) + 1;
        if count > MAX_GENERATED_ROWS as i128 {
            return Err(EvalError::new("GENERATESERIES result is too large"));
        }
        let mut rows = Vec::with_capacity(count as usize);
        for index in 0..count {
            let value = i128::from(*start) + index * i128::from(step);
            let value = i64::try_from(value).map_err(|_| EvalError::new("GENERATESERIES value is out of range"))?;
            rows.push(vec![Scalar::Integer(value)]);
        }
        return Ok(TableValue::new(columns, rows));
    }
    let columns = vec![TableColumn { name: "Value".into() }];
    if end < start {
        return Ok(TableValue::new(columns, Vec::new()));
    }
    // `0.3 / 0.1` is 2.9999999999999996; a relative tolerance keeps an end value the series
    // actually reaches.
    let raw = (end - start) / increment;
    let steps = (raw + raw.abs().max(1.0) * 1e-12).floor();
    if !steps.is_finite() || steps < 0.0 || steps > MAX_GENERATED_ROWS as f64 {
        return Err(EvalError::new("GENERATESERIES result is too large"));
    }
    let count = steps as usize + 1;
    if count > MAX_GENERATED_ROWS {
        return Err(EvalError::new("GENERATESERIES result is too large"));
    }
    let mut rows = Vec::with_capacity(count);
    for step in 0..count {
        let value = start + step as f64 * increment;
        let scalar = if date { Scalar::DateTime(value) } else { Scalar::Decimal(value) };
        rows.push(vec![scalar]);
    }
    Ok(TableValue::new(columns, rows))
}

/// Matches the natural-join columns and returns the matched pairs plus the right-only columns.
///
/// The engine compares columns with the same name, the same data type and a compatible lineage,
/// using strict (no coercion) semantics. Lineage is tracked per table here: two model tables with
/// a same-named column have different lineage and therefore raise an error, while a column with
/// lineage and one without are ignored as join keys (as documented for the natural joins).
#[allow(clippy::type_complexity)]
// The pair is (matching column index pairs, ones holding a common column on the right).
fn natural_join_columns(left: &TableValue, right: &TableValue) -> Result<(Vec<(usize, usize)>, Vec<usize>), EvalError> {
    let mut common = Vec::new();
    let mut right_common = vec![false; right.columns.len()];
    for (left_index, left_column) in left.columns.iter().enumerate() {
        let Some(right_index) = right.columns.iter().position(|candidate| candidate.name.eq_ignore_ascii_case(&left_column.name)) else {
            continue;
        };
        let identity = |table: &TableValue, index: usize| -> Option<usize> {
            if let Some(identities) = &table.column_identities {
                return identities.get(index).and_then(|identity| identity.map(|(table, _)| table));
            }
            table.lineage
        };
        match (identity(left, left_index), identity(right, right_index)) {
            (Some(a), Some(b)) if a == b => {}
            (Some(_), Some(_)) => {
                return Err(EvalError::new(format!("natural join column `{}` has a different lineage on each side", left_column.name)));
            }
            (Some(_), None) | (None, Some(_)) => continue,
            (None, None) => {}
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

/// `NATURALINNERJOIN`/`NATURALLEFTOUTERJOIN`. The result keeps every left column and appends the
/// right columns that did not take part in the join.
fn natural_join(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context, outer: bool) -> Result<TableValue, EvalError> {
    let left_expr = args.first().ok_or_else(|| EvalError::new("natural join needs two tables"))?;
    let right_expr = args.get(1).ok_or_else(|| EvalError::new("natural join needs two tables"))?;
    let left = ev.eval_table(left_expr, ctx)?;
    let right = ev.eval_table(right_expr, ctx)?;
    let (common, right_only) = natural_join_columns(&left, &right)?;

    let mut columns = left.columns.clone();
    columns.extend(right_only.iter().map(|index| right.columns[*index].clone()));
    let mut identities = column_identities(ev, &left);
    identities.extend(right_only.iter().map(|index| column_identity(ev, &right, *index)));

    let mut matches: BTreeMap<Vec<ScalarKey>, Vec<usize>> = BTreeMap::new();
    for (index, row) in right.rows.iter().enumerate() {
        let key: Vec<ScalarKey> =
            common.iter().map(|(_, right_column)| row.get(*right_column).map(ScalarKey::from).unwrap_or(ScalarKey::Blank)).collect();
        matches.entry(key).or_default().push(index);
    }

    let mut rows = Vec::new();
    for left_row in &left.rows {
        let key: Vec<ScalarKey> =
            common.iter().map(|(left_column, _)| left_row.get(*left_column).map(ScalarKey::from).unwrap_or(ScalarKey::Blank)).collect();
        match matches.get(&key) {
            Some(indices) => {
                // The bucket is known before it is copied: refuse it as a whole instead of
                // overshooting the cap row by row.
                if rows.len().saturating_add(indices.len()) > MAX_GENERATED_ROWS {
                    return Err(EvalError::new("natural join result is too large"));
                }
                for index in indices {
                    let mut row = left_row.clone();
                    // A ragged source row must match the declared left schema before right cells
                    // are appended.
                    fit_to(&mut row, left.columns.len());
                    row.extend(right_only.iter().map(|column| right.rows[*index].get(*column).cloned().unwrap_or(Scalar::Blank)));
                    rows.push(row);
                }
            }
            None if outer => {
                let mut row = left_row.clone();
                fit_to(&mut row, left.columns.len());
                row.extend(vec![Scalar::Blank; right_only.len()]);
                rows.push(row);
            }
            None => {}
        }
    }
    Ok(TableValue::new(columns, rows).with_column_identities(identities))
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
    groups
        .iter()
        .map(|points| {
            let mut buckets: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
            for (index, point) in points.iter().enumerate() {
                let raw = if width > 0.0 { ((point.axis - min_axis) / width * bins as f64).floor() } else { 0.0 };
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

    // Optional dynamic series is a column argument; any other trailing argument is an option.
    let dynamic_series = args.get(5).and_then(|expr| {
        let name = column_name(ev, expr)?;
        table.column_index(&name)
    });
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
    let mut max_iterations = 32usize;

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

    // Evaluate the axis and measure once per row; a blank axis row cannot be binned, and a blank
    // measure is not a local min or max, so both are dropped like a chart drops empty points.
    let mut point_rows: Vec<Option<AxisPoint>> = Vec::with_capacity(table.rows.len());
    for (row_index, row) in table.rows.iter().enumerate() {
        let axis = row.get(axis_index).filter(|value| !value.is_blank()).and_then(Scalar::to_number);
        let Some(axis) = axis else {
            point_rows.push(None);
            continue;
        };
        ctx.rows.push(frame_for(ev, &table, row, row_index));
        let measure = ev.eval(measure_expr, ctx);
        ctx.rows.pop();
        let measure = measure?;
        if measure.is_blank() {
            point_rows.push(None);
            continue;
        }
        let measure = measure.to_number().ok_or_else(|| EvalError::new("SAMPLEAXISWITHLOCALMINMAX Measure must be numeric"))?;
        point_rows.push(Some(AxisPoint { row: row_index, axis, measure }));
    }

    // Partition the points by the dynamic series, in first-seen order.
    let mut groups: Vec<(ScalarKey, Vec<AxisPoint>)> = Vec::new();
    // Key-to-position map alongside the vector: first-seen order is preserved, but a new point
    // does not scan every existing series before MaxDynamicSeries can truncate them.
    let mut group_positions: BTreeMap<ScalarKey, usize> = BTreeMap::new();
    for (row_index, point) in point_rows.into_iter().enumerate() {
        let Some(point) = point else { continue };
        let key = match dynamic_series {
            Some(column) => table.rows.get(row_index).and_then(|row| row.get(column)).map(ScalarKey::from).unwrap_or(ScalarKey::Blank),
            None => ScalarKey::Blank,
        };
        match group_positions.get(&key).copied() {
            Some(index) => groups[index].1.push(point),
            None => {
                group_positions.insert(key.clone(), groups.len());
                groups.push((key, vec![point]));
            }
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
        return Ok(TableValue::new(table.columns, Vec::new()).with_lineage_if(table.lineage));
    }
    if max_resolution.is_some_and(|limit| limit < min_resolution) {
        return Err(EvalError::new("SAMPLEAXISWITHLOCALMINMAX MaxResolution cannot be lower than MinResolution"));
    }
    // A series with fewer points than MinResolution can never put one point in every bin: reject
    // the impossible minimum before sampling visits every point on every candidate bin count.
    if let Some(short) = groups.iter().find(|group| group.len() < min_resolution) {
        return Err(EvalError::new(format!(
            "SAMPLEAXISWITHLOCALMINMAX MinResolution {min_resolution} needs that many points in every series, but one series has only {}",
            short.len()
        )));
    }

    let (Some(min_axis), Some(max_axis)) =
        (groups.iter().flatten().map(|point| point.axis).reduce(f64::min), groups.iter().flatten().map(|point| point.axis).reduce(f64::max))
    else {
        return Ok(TableValue::new(table.columns, Vec::new()).with_lineage_if(table.lineage));
    };

    let row_total: usize = groups.iter().map(Vec::len).sum();
    let initial_bins = size.min(row_total.max(1)).max(1);
    let mut selected = sample_bins(&groups, initial_bins, min_axis, max_axis);
    let resolution_counts = |selected: &[Vec<usize>]| {
        let counts = selected.iter().map(Vec::len);
        (counts.clone().min().unwrap_or(0), counts.max().unwrap_or(0))
    };
    let (smallest, largest) = resolution_counts(&selected);
    let in_bounds = |smallest: usize, largest: usize| smallest >= min_resolution && max_resolution.is_none_or(|limit| largest <= limit);
    if !in_bounds(smallest, largest) {
        // The number of selected points is not monotone in the bin count: increasing it moves
        // every boundary, so a bin can hold two points while its successors hold one each (one
        // through five bins select 2, 3, 5, 4 and 5 points). Enumerating the counts instead of
        // bisecting finds the fewest bins inside both bounds; `MaxIterations` bounds the work and
        // the bounds are checked again before the sample is accepted.
        let mut found: Option<Vec<Vec<usize>>> = None;
        for bins in 1..=row_total {
            if bins == initial_bins {
                continue;
            }
            if max_iterations == 0 {
                break;
            }
            max_iterations -= 1;
            let candidate = sample_bins(&groups, bins, min_axis, max_axis);
            let (candidate_smallest, candidate_largest) = resolution_counts(&candidate);
            if in_bounds(candidate_smallest, candidate_largest) {
                found = Some(candidate);
                break;
            }
        }
        let Some(candidate) = found else {
            return Err(EvalError::new("SAMPLEAXISWITHLOCALMINMAX cannot satisfy the resolution bounds"));
        };
        selected = candidate;
        let (smallest, largest) = resolution_counts(&selected);
        if !in_bounds(smallest, largest) {
            return Err(EvalError::new("SAMPLEAXISWITHLOCALMINMAX cannot satisfy the resolution bounds"));
        }
    }

    let mut selected_rows: Vec<usize> = selected.into_iter().flatten().collect();
    selected_rows.sort_unstable();
    selected_rows.dedup();
    let mut rows = Vec::with_capacity(selected_rows.len());
    let mut origins = Vec::with_capacity(selected_rows.len());
    let mut origins_complete = true;
    for index in selected_rows {
        let Some(row) = table.rows.get(index) else { continue };
        rows.push(row.clone());
        match table.model_index(index) {
            Some(origin) => origins.push(origin),
            None => origins_complete = false,
        }
    }
    let sampled = TableValue::new(table.columns, rows).with_lineage_if(table.lineage).with_column_identities_if(table.column_identities.clone());
    Ok(if table.row_origins.is_some() && origins_complete { sampled.with_row_origins(origins) } else { sampled })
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
    let (common, _) = natural_join_columns(&table, &index_table)?;

    // The remaining arguments alternate an order expression and an optional order flag.
    let mut order_specs: Vec<(&BoundExpr, bool)> = Vec::new();
    let mut index = 3;
    while index < args.len() {
        // Only a literal flag is an `Order`; anything else is the next order expression, so
        // `SUBSTITUTEWITHINDEX(T, "Idx", I, I[A], I[B])` sorts by both columns.
        let flag = match args.get(index + 1) {
            Some(BoundExpr::Literal(Literal::Boolean(value))) => Some(*value),
            Some(BoundExpr::Literal(Literal::Integer(value))) => Some(*value != 0),
            Some(BoundExpr::Literal(Literal::Decimal(value))) => Some(*value != 0.0),
            _ => None,
        };
        order_specs.push((&args[index], flag.unwrap_or(true)));
        index += if flag.is_some() { 2 } else { 1 };
    }

    let mut order: Vec<usize> = (0..index_table.rows.len()).collect();
    if !order_specs.is_empty() {
        let mut keys: Vec<Vec<Scalar>> = Vec::with_capacity(index_table.rows.len());
        for (row_index, row) in index_table.rows.iter().enumerate() {
            ctx.rows.push(frame_for(ev, &index_table, row, row_index));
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
        let key: Vec<ScalarKey> =
            common.iter().map(|(_, right_column)| row.get(*right_column).map(ScalarKey::from).unwrap_or(ScalarKey::Blank)).collect();
        positions.entry(key).or_insert(position);
    }

    let dropped: BTreeSet<usize> = common.iter().map(|(left_column, _)| *left_column).collect();
    let mut columns: Vec<TableColumn> =
        table.columns.iter().enumerate().filter(|(column, _)| !dropped.contains(column)).map(|(_, column)| column.clone()).collect();
    columns.push(TableColumn { name });
    let mut identities: Vec<Option<(usize, usize)>> = table
        .columns
        .iter()
        .enumerate()
        .filter(|(column, _)| !dropped.contains(column))
        .map(|(index, _)| column_identity(ev, &table, index))
        .collect();
    identities.push(None);

    let mut rows = Vec::new();
    for row in &table.rows {
        let key: Vec<ScalarKey> =
            common.iter().map(|(left_column, _)| row.get(*left_column).map(ScalarKey::from).unwrap_or(ScalarKey::Blank)).collect();
        let Some(position) = positions.get(&key) else { continue };
        let mut output: Vec<Scalar> = table
            .columns
            .iter()
            .enumerate()
            .filter(|(column, _)| !dropped.contains(column))
            .map(|(index, _)| row.get(index).cloned().unwrap_or(Scalar::Blank))
            .collect();
        output.push(Scalar::Integer(*position as i64));
        rows.push(output);
    }
    Ok(TableValue::new(columns, rows).with_column_identities(identities))
}
