//! Statistical aggregates and iterators: combinatorics, geometric mean, median, percentiles,
//! variance/standard deviation and ranking.
//!
//! Numeric semantics follow Excel/DAX: the column forms ignore BLANK, logical and text values,
//! while the iterator (X) forms evaluate the expression in row context. MEDIANX and the
//! PERCENTILEX forms include BLANK results (they sort before numbers and stay BLANK when the
//! requested position lands on them); MEDIAN and PERCENTILE.EXC/INC ignore BLANK rows.
#![allow(unused_imports)]

use std::cmp::Ordering;

use super::super::support::{eval_all, frame_for, total_order};
use super::*;

pub(crate) fn call(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<Scalar, EvalError>> {
    let upper = name.to_ascii_uppercase();
    let result = match upper.as_str() {
        "COMBIN" => combinatoric(ev, args, ctx, Combinatoric::Combin),
        "COMBINA" => combinatoric(ev, args, ctx, Combinatoric::Combina),
        "PERMUT" => combinatoric(ev, args, ctx, Combinatoric::Permut),
        "GEOMEAN" => column_statistic(ev, args, ctx, Statistic::GeoMean),
        "GEOMEANX" => iterator_statistic(ev, args, ctx, Statistic::GeoMean),
        "MEDIAN" => column_statistic(ev, args, ctx, Statistic::Median),
        "MEDIANX" => iterator_statistic(ev, args, ctx, Statistic::Median),
        "PERCENTILE.EXC" => percentile_column(ev, args, ctx, true),
        "PERCENTILE.INC" => percentile_column(ev, args, ctx, false),
        "PERCENTILEX.EXC" => percentile_iterator(ev, args, ctx, true),
        "PERCENTILEX.INC" => percentile_iterator(ev, args, ctx, false),
        "STDEV.P" => column_statistic(ev, args, ctx, Statistic::StdevP),
        "STDEV.S" => column_statistic(ev, args, ctx, Statistic::StdevS),
        "STDEVX.P" => iterator_statistic(ev, args, ctx, Statistic::StdevP),
        "STDEVX.S" => iterator_statistic(ev, args, ctx, Statistic::StdevS),
        "VAR.P" => column_statistic(ev, args, ctx, Statistic::VarP),
        "VAR.S" => column_statistic(ev, args, ctx, Statistic::VarS),
        "VARX.P" => iterator_statistic(ev, args, ctx, Statistic::VarP),
        "VARX.S" => iterator_statistic(ev, args, ctx, Statistic::VarS),
        "RANK.EQ" => rank_eq(ev, args, ctx),
        "RANKX" => rank_x(ev, args, ctx),
        _ => return None,
    };
    Some(result)
}

pub(crate) fn call_table(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<TableValue, EvalError>> {
    match name.to_ascii_uppercase().as_str() {
        "SAMPLE" => Some(sample(ev, args, ctx)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Combinatorics
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Combinatoric {
    Combin,
    Combina,
    Permut,
}

impl Combinatoric {
    fn name(self) -> &'static str {
        match self {
            Combinatoric::Combin => "COMBIN",
            Combinatoric::Combina => "COMBINA",
            Combinatoric::Permut => "PERMUT",
        }
    }
}

fn combinatoric(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context, kind: Combinatoric) -> Result<Scalar, EvalError> {
    let name = kind.name();
    let values = eval_all(ev, args, ctx)?;
    let arguments = super::super::support::args(name, &values);
    let number_value = arguments.number(0)?;
    let chosen_value = arguments.number(1)?;
    let number =
        if matches!(kind, Combinatoric::Combina) { rounded_argument(number_value, name, 1)? } else { truncated_argument(number_value, name, 1)? };
    let chosen =
        if matches!(kind, Combinatoric::Combina) { rounded_argument(chosen_value, name, 2)? } else { truncated_argument(chosen_value, name, 2)? };
    match kind {
        Combinatoric::Combin => {
            if number < 0 || chosen < 0 || number < chosen {
                return Err(EvalError::new("COMBIN requires Number >= Number_chosen >= 0"));
            }
            combinations_to_integer(number, chosen, name)
        }
        Combinatoric::Combina => {
            if number < 0 || chosen < 0 {
                return Err(EvalError::new("COMBINA requires Number >= 0 and Number_chosen >= 0"));
            }
            // C(N+M-1, M); choosing nothing from nothing is the single empty selection, while
            // choosing items from no types has no selections.
            if number == 0 {
                return Ok(Scalar::Integer(i64::from(chosen == 0)));
            }
            let total =
                number.checked_add(chosen).and_then(|value| value.checked_sub(1)).ok_or_else(|| EvalError::new("COMBINA result is too large"))?;
            combinations_to_integer(total, chosen, name)
        }
        Combinatoric::Permut => {
            if number <= 0 || chosen < 0 || chosen > number {
                return Err(EvalError::new("PERMUT requires Number > 0, Number_chosen >= 0 and Number >= Number_chosen"));
            }
            if chosen > 1_000_000 {
                return Err(EvalError::new("PERMUT result is too large"));
            }
            let mut result = 1.0_f64;
            for index in 0..chosen {
                result *= (number - index) as f64;
                if !result.is_finite() {
                    return Err(EvalError::new("PERMUT result is too large"));
                }
            }
            Ok(Scalar::Decimal(result))
        }
    }
}

/// Truncates like DAX: `COMBIN(8.9, 3.9)` counts 8 choose 3, not 9 choose 4.
fn truncated_argument(value: f64, name: &str, position: usize) -> Result<i64, EvalError> {
    if !value.is_finite() || value.abs() > 9.0e15 {
        return Err(EvalError::new(format!("{name} argument {position} must be a finite number")));
    }
    Ok(value.trunc() as i64)
}

/// Rounds to nearest like COMBINA: `COMBINA(4.6, 2)` counts C(5, 2) = 15.
fn rounded_argument(value: f64, name: &str, position: usize) -> Result<i64, EvalError> {
    if !value.is_finite() || value.abs() > 9.0e15 {
        return Err(EvalError::new(format!("{name} argument {position} must be a finite number")));
    }
    Ok(value.round() as i64)
}

/// Exact combination count for small k, accumulated in `u128` so integer results within the
/// `Integer` range are not rounded by floating-point arithmetic.
fn combinations_to_integer(number: i64, chosen: i64, name: &str) -> Result<Scalar, EvalError> {
    let k = chosen.min(number - chosen);
    if k > 1_000_000 {
        return Err(EvalError::new(format!("{name} result is too large")));
    }
    let n = number as u128;
    let k = k as u128;
    let mut result: u128 = 1;
    for index in 1..=k {
        // C(n, k) partial products are always divisible by `index`.
        result = result.checked_mul(n - k + index).ok_or_else(|| EvalError::new(format!("{name} result is too large")))? / index;
    }
    match i64::try_from(result) {
        Ok(value) => Ok(Scalar::Integer(value)),
        Err(_) => {
            let value = result as f64;
            if value.is_finite() { Ok(Scalar::Decimal(value)) } else { Err(EvalError::new(format!("{name} result is too large"))) }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Value collection
// ---------------------------------------------------------------------------------------------

/// One observation of a statistical function. Blanks are kept as their own variant because the
/// iterator forms include them while the column forms filter them out first.
#[derive(Clone, Copy, Debug, PartialEq)]
enum StatValue {
    Blank,
    Integer(i64),
    Number(f64),
}

impl StatValue {
    fn from_scalar(value: &Scalar) -> Option<Self> {
        match value {
            Scalar::Blank => Some(StatValue::Blank),
            Scalar::Integer(number) => Some(StatValue::Integer(*number)),
            // Logical values and text are ignored by MEDIANX, PERCENTILEX and the X statistics.
            Scalar::Boolean(_) | Scalar::String(_) => None,
            _ => value.to_number().filter(|number| number.is_finite()).map(StatValue::Number),
        }
    }

    fn number(self) -> f64 {
        match self {
            StatValue::Blank => 0.0,
            StatValue::Integer(number) => number as f64,
            StatValue::Number(number) => number,
        }
    }

    fn scalar(self) -> Scalar {
        match self {
            StatValue::Blank => Scalar::Blank,
            StatValue::Integer(number) => Scalar::Integer(number),
            StatValue::Number(number) => Scalar::Decimal(number),
        }
    }
}

fn stat_order(left: &StatValue, right: &StatValue) -> Ordering {
    match (left, right) {
        (StatValue::Blank, StatValue::Blank) => Ordering::Equal,
        (StatValue::Blank, _) => Ordering::Less,
        (_, StatValue::Blank) => Ordering::Greater,
        _ => left.scalar().compare(&right.scalar()).unwrap_or_else(|| left.number().total_cmp(&right.number())),
    }
}

/// Numeric column values, ignoring BLANK, logical and text values.
fn numeric_values(values: &[Scalar]) -> Vec<f64> {
    values
        .iter()
        .filter_map(|value| match value {
            Scalar::Blank | Scalar::Boolean(_) | Scalar::String(_) => None,
            _ => value.to_number().filter(|number| number.is_finite()),
        })
        .collect()
}

/// Numeric values of a column argument, honouring the current filter context.
fn column_values(ev: &Evaluator<'_>, expr: &BoundExpr, ctx: &mut Context, name: &str) -> Result<Vec<Scalar>, EvalError> {
    match expr {
        BoundExpr::Column { table, column } => Ok(ev.table(*table, &ctx.filters).column(*column)),
        BoundExpr::UnqualifiedColumn { name: column } => {
            let tables = ev.model().tables_with_column(column);
            if tables.len() != 1 {
                return Err(EvalError::new(format!("{name} column `[{column}]` is ambiguous")));
            }
            let table = tables[0];
            let index = ev.model().column_index(table, column).ok_or_else(|| EvalError::new(format!("{name} is missing column `[{column}]`")))?;
            Ok(ev.table(table, &ctx.filters).column(index))
        }
        _ => Err(EvalError::new(format!("{name} needs a column reference"))),
    }
}

/// Evaluates the iterator's expression once per row of the table argument.
fn iterate_values(
    ev: &Evaluator<'_>,
    table_expr: &BoundExpr,
    value_expr: &BoundExpr,
    ctx: &mut Context,
    name: &str,
) -> Result<Vec<Scalar>, EvalError> {
    let table = ev.eval_table(table_expr, ctx).map_err(|error| EvalError::new(format!("{name}: {error}")))?;
    let mut values = Vec::with_capacity(table.rows.len());
    for row in &table.rows {
        ctx.rows.push(frame_for(ev, &table, row));
        let value = ev.eval(value_expr, ctx);
        ctx.rows.pop();
        values.push(value?);
    }
    Ok(values)
}

// ---------------------------------------------------------------------------------------------
// GEOMEAN / MEDIAN / VAR / STDEV
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Statistic {
    GeoMean,
    Median,
    VarP,
    VarS,
    StdevP,
    StdevS,
}

impl Statistic {
    fn name(self) -> &'static str {
        match self {
            Statistic::GeoMean => "GEOMEAN",
            Statistic::Median => "MEDIAN",
            Statistic::VarP => "VAR.P",
            Statistic::VarS => "VAR.S",
            Statistic::StdevP => "STDEV.P",
            Statistic::StdevS => "STDEV.S",
        }
    }

    fn sample(self) -> bool {
        matches!(self, Statistic::VarS | Statistic::StdevS)
    }

    fn standard_deviation(self) -> bool {
        matches!(self, Statistic::StdevP | Statistic::StdevS)
    }
}

fn column_statistic(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context, statistic: Statistic) -> Result<Scalar, EvalError> {
    let name = statistic.name();
    let column = args.first().ok_or_else(|| EvalError::new(format!("{name} needs a column")))?;
    // Storage supplies the same finite observations straight from the column; `numeric_values`
    // stays the fallback for models that cannot be stored faithfully (ragged or promoted
    // columns).
    let observations: Vec<StatValue> = if matches!(statistic, Statistic::Median) {
        column_values(ev, column, ctx, name)?
            .iter()
            .filter(|value| !matches!(value, Scalar::Blank | Scalar::Boolean(_) | Scalar::String(_)))
            .filter_map(StatValue::from_scalar)
            .collect()
    } else {
        let numbers = match ev.storage_numeric_values(column, ctx) {
            Some(numbers) => numbers,
            None => numeric_values(&column_values(ev, column, ctx, name)?),
        };
        numbers.into_iter().map(StatValue::Number).collect()
    };
    statistic_result(statistic, observations)
}

fn iterator_statistic(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context, statistic: Statistic) -> Result<Scalar, EvalError> {
    let name = statistic.name();
    if args.len() < 2 {
        return Err(EvalError::new(format!("{name} needs a table and an expression")));
    }
    let values = iterate_values(ev, &args[0], &args[1], ctx, name)?;
    let observations: Vec<StatValue> = values.iter().filter_map(StatValue::from_scalar).collect();
    statistic_result(statistic, observations)
}

fn statistic_result(statistic: Statistic, mut observations: Vec<StatValue>) -> Result<Scalar, EvalError> {
    let name = statistic.name();
    match statistic {
        Statistic::Median => {
            if observations.is_empty() {
                return Ok(Scalar::Blank);
            }
            observations.sort_by(stat_order);
            let count = observations.len();
            if count % 2 == 1 {
                return Ok(scalar_from_stat(&observations[count / 2]));
            }
            let lower = observations[count / 2 - 1];
            let upper = observations[count / 2];
            match (lower, upper) {
                (StatValue::Blank, StatValue::Blank) => Ok(Scalar::Blank),
                _ if stat_order(&lower, &upper) == Ordering::Equal => Ok(lower.scalar()),
                _ => Ok(Scalar::Decimal(lower.number() / 2.0 + upper.number() / 2.0)),
            }
        }
        Statistic::GeoMean => {
            // dax.guide/Microsoft: only positive numbers contribute; the geometric mean is
            // undefined (BLANK) when no positive observation exists.
            let mut log_sum = 0.0;
            let mut count = 0usize;
            for observation in &observations {
                let number = match *observation {
                    StatValue::Number(number) => number,
                    StatValue::Integer(number) => number as f64,
                    StatValue::Blank => continue,
                };
                if number <= 0.0 {
                    continue;
                }
                log_sum += number.ln();
                count += 1;
            }
            if count == 0 {
                return Ok(Scalar::Blank);
            }
            let mean = (log_sum / count as f64).exp();
            if !mean.is_finite() {
                return Err(EvalError::new("GEOMEAN result is not a finite number"));
            }
            Ok(Scalar::Decimal(mean))
        }
        _ => {
            let numbers: Vec<f64> = observations
                .iter()
                .filter_map(|observation| match observation {
                    StatValue::Number(number) => Some(*number),
                    StatValue::Integer(number) => Some(*number as f64),
                    StatValue::Blank => None,
                })
                .collect();
            if numbers.is_empty() {
                return Err(EvalError::new(format!("{name} requires at least one non-blank numeric value")));
            }
            if numbers.len() < 2 {
                return Err(EvalError::new(format!("{name} requires at least two non-blank numeric values")));
            }
            let count = numbers.len() as f64;
            let max_abs = |values: &[f64], map: &dyn Fn(&f64) -> f64| {
                values
                    .iter()
                    .map(|value| map(value).abs())
                    .reduce(|left, right| if left.is_nan() || right.is_nan() { f64::NAN } else { left.max(right) })
                    .unwrap_or(0.0)
            };
            // Center before scaling: subtracting close large observations is exact (Sterbenz),
            // while dividing them first loses the low bits that carry their difference. Opposite
            // near-maximum observations cannot be subtracted, so those fall back to an exact
            // power-of-two scale in which the centered residuals remain finite.
            let reference = numbers[0];
            let centered_diff = |number: &f64| *number - reference;
            let centered = numbers.iter().all(|number| centered_diff(number).is_finite());
            let (normalized, residual_scale, unit) = if centered {
                let mean = numbers.iter().map(|number| centered_diff(number) / count).sum::<f64>();
                let residual = |number: &f64| centered_diff(number) - mean;
                let scale = max_abs(&numbers, &|number| residual(number));
                if scale == 0.0 {
                    (0.0, scale, 1.0)
                } else if scale.is_nan() {
                    (f64::NAN, scale, 1.0)
                } else {
                    let sum_squares: f64 = numbers
                        .iter()
                        .map(|number| {
                            let scaled = residual(number) / scale;
                            scaled * scaled
                        })
                        .sum();
                    let normalized = if statistic.sample() { sum_squares / (count - 1.0) } else { sum_squares / count };
                    (normalized, scale, 1.0)
                }
            } else {
                let magnitude = max_abs(&numbers, &|number| *number);
                if !magnitude.is_finite() || magnitude == 0.0 {
                    return Err(EvalError::new(format!("{name} result is not a finite number")));
                }
                // A power of two divides every binary64 value exactly. Cap the exponent so
                // rounding log2(f64::MAX) to 1024 cannot produce an infinite unit.
                let exponent = magnitude.log2().floor().min(1023.0) as i32;
                let unit = 2f64.powi(exponent);
                let scaled_mean = numbers.iter().map(|number| (number / unit) / count).sum::<f64>();
                let residual = |number: &f64| (number / unit) - scaled_mean;
                let scale = max_abs(&numbers, &|number| residual(number));
                if scale == 0.0 {
                    (0.0, scale, unit)
                } else if scale.is_nan() {
                    (f64::NAN, scale, unit)
                } else {
                    let sum_squares: f64 = numbers
                        .iter()
                        .map(|number| {
                            let scaled = residual(number) / scale;
                            scaled * scaled
                        })
                        .sum();
                    let normalized = if statistic.sample() { sum_squares / (count - 1.0) } else { sum_squares / count };
                    (normalized, scale, unit)
                }
            };
            let result = if normalized.is_nan() || residual_scale.is_nan() {
                f64::NAN
            } else if normalized == 0.0 || residual_scale == 0.0 {
                0.0
            } else if statistic.standard_deviation() {
                // Take the square root before scaling so a representable standard deviation does
                // not overflow through an unrepresentable variance.
                (normalized.sqrt() * residual_scale) * unit
            } else {
                ((normalized * residual_scale) * residual_scale) * unit * unit
            };
            if !result.is_finite() {
                return Err(EvalError::new(format!("{name} result is not a finite number")));
            }
            Ok(Scalar::Decimal(result))
        }
    }
}

fn scalar_from_stat(value: &StatValue) -> Scalar {
    match value {
        StatValue::Blank => Scalar::Blank,
        StatValue::Integer(number) => Scalar::Integer(*number),
        StatValue::Number(number) => Scalar::Decimal(*number),
    }
}

// ---------------------------------------------------------------------------------------------
// Percentiles
// ---------------------------------------------------------------------------------------------

fn percentile_column(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context, exclusive: bool) -> Result<Scalar, EvalError> {
    let name = if exclusive { "PERCENTILE.EXC" } else { "PERCENTILE.INC" };
    let column = args.first().ok_or_else(|| EvalError::new(format!("{name} needs a column")))?;
    let values = column_values(ev, column, ctx, name)?;
    let k = percentile_k(ev, args, 1, ctx, name)?;
    let mut observations: Vec<StatValue> = numeric_values(&values).into_iter().map(StatValue::Number).collect();
    percentile_result(&mut observations, k, exclusive, name)
}

fn percentile_iterator(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context, exclusive: bool) -> Result<Scalar, EvalError> {
    let name = if exclusive { "PERCENTILEX.EXC" } else { "PERCENTILEX.INC" };
    if args.len() < 3 {
        return Err(EvalError::new(format!("{name} needs a table, an expression and K")));
    }
    let k = percentile_k(ev, args, 2, ctx, name)?;
    let values = iterate_values(ev, &args[0], &args[1], ctx, name)?;
    let mut observations: Vec<StatValue> = values.iter().filter_map(StatValue::from_scalar).collect();
    percentile_result(&mut observations, k, exclusive, name)
}

fn percentile_k(ev: &Evaluator<'_>, args: &[BoundExpr], index: usize, ctx: &mut Context, name: &str) -> Result<f64, EvalError> {
    let expr = args.get(index).ok_or_else(|| EvalError::new(format!("{name} needs K")))?;
    let value = ev.eval(expr, ctx)?;
    value.to_number().filter(|number| number.is_finite()).ok_or_else(|| EvalError::new(format!("{name} K must be numeric")))
}

fn percentile_result(observations: &mut [StatValue], k: f64, exclusive: bool, name: &str) -> Result<Scalar, EvalError> {
    let count = observations.len();
    if count == 0 {
        return Ok(Scalar::Blank);
    }
    if !(0.0..=1.0).contains(&k) {
        return Err(EvalError::new(format!("{name} K must be between 0 and 1")));
    }
    if exclusive {
        let lower = 1.0 / (count as f64 + 1.0);
        let upper = count as f64 / (count as f64 + 1.0);
        // A tiny tolerance keeps exact boundaries such as K = 1/(n+1) from failing on rounding.
        let tolerance = 1e-12;
        if k < lower - tolerance || k > upper + tolerance {
            return Err(EvalError::new(format!("{name} K must be between {lower} and {upper} for {count} values")));
        }
    }
    observations.sort_by(stat_order);
    let position = if exclusive { k * (count as f64 + 1.0) - 1.0 } else { k * (count as f64 - 1.0) };
    let position = position.clamp(0.0, count as f64 - 1.0);
    let lower_index = position.floor() as usize;
    let upper_index = position.ceil() as usize;
    let lower = observations[lower_index];
    if lower_index == upper_index {
        return Ok(match lower {
            StatValue::Blank => Scalar::Blank,
            _ => Scalar::Decimal(lower.number()),
        });
    }
    let upper = observations[upper_index.min(count - 1)];
    let fraction = position - position.floor();
    match (lower, upper) {
        (StatValue::Blank, StatValue::Blank) => Ok(Scalar::Blank),
        _ => Ok(Scalar::Decimal(lower.number() * (1.0 - fraction) + upper.number() * fraction)),
    }
}

// ---------------------------------------------------------------------------------------------
// Ranking
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum SortOrder {
    Ascending,
    Descending,
}

impl SortOrder {
    fn from_scalar(value: Option<&Scalar>, name: &str) -> Result<Self, EvalError> {
        let Some(value) = value else { return Ok(SortOrder::Descending) };
        if value.is_blank() {
            return Ok(SortOrder::Descending);
        }
        if let Scalar::String(text) = value {
            let text = text.trim();
            if text.eq_ignore_ascii_case("ASC") || text.eq_ignore_ascii_case("TRUE") {
                return Ok(SortOrder::Ascending);
            }
            if text.eq_ignore_ascii_case("DESC") || text.eq_ignore_ascii_case("FALSE") {
                return Ok(SortOrder::Descending);
            }
            return Err(EvalError::new(format!("{name} Order must be 0, 1, ASC or DESC")));
        }
        match value.to_number() {
            Some(number) => {
                if number == 1.0 {
                    Ok(SortOrder::Ascending)
                } else if number == 0.0 {
                    Ok(SortOrder::Descending)
                } else {
                    Err(EvalError::new(format!("{name} Order must be 0, 1, ASC or DESC")))
                }
            }
            None => Err(EvalError::new(format!("{name} Order must be 0, 1, ASC or DESC"))),
        }
    }

    fn better(self, candidate: &Scalar, reference: &Scalar) -> bool {
        match candidate.compare(reference) {
            Some(Ordering::Less) => self == SortOrder::Ascending,
            Some(Ordering::Greater) => self == SortOrder::Descending,
            _ => false,
        }
    }
}

fn rank_of(value: &Scalar, values: &[Scalar], order: SortOrder, dense: bool) -> i64 {
    if dense {
        let better: std::collections::BTreeSet<ScalarKey> =
            values.iter().filter(|candidate| order.better(candidate, value)).map(crate::value::distinct_key).collect();
        1 + better.len() as i64
    } else {
        let count = values.iter().filter(|candidate| order.better(candidate, value)).count();
        1 + count as i64
    }
}

fn rank_eq(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let name = "RANK.EQ";
    let value_expr = args.first().ok_or_else(|| EvalError::new("RANK.EQ needs a value"))?;
    let column_expr = args.get(1).ok_or_else(|| EvalError::new("RANK.EQ needs a column"))?;
    let value = ev.eval(value_expr, ctx)?;
    let order = match args.get(2) {
        Some(expr) => SortOrder::from_scalar(Some(&ev.eval(expr, ctx)?), name)?,
        None => SortOrder::Descending,
    };
    // A BLANK value can never match the column, so RANK.EQ returns BLANK (Microsoft docs).
    if value.is_blank() {
        return Ok(Scalar::Blank);
    }
    let value = rank_key(&value, "RANK.EQ value")?;
    let column = column_values(ev, column_expr, ctx, name)?;
    let values: Vec<Scalar> = column
        .iter()
        .filter_map(|value| match value {
            Scalar::Blank | Scalar::Boolean(_) | Scalar::String(_) => None,
            _ => rank_key(value, "RANK.EQ column").ok(),
        })
        .collect();
    if !values.iter().any(|candidate| candidate.compare(&value) == Some(Ordering::Equal)) {
        return Ok(Scalar::Blank);
    }
    Ok(Scalar::Integer(rank_of(&value, &values, order, false)))
}

fn rank_x(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let name = "RANKX";
    if args.len() < 2 {
        return Err(EvalError::new("RANKX needs a table and an expression"));
    }
    let table = ev.eval_table(&args[0], ctx)?;
    let expression = &args[1];
    let mut results = Vec::with_capacity(table.rows.len());
    for row in &table.rows {
        ctx.rows.push(frame_for(ev, &table, row));
        let value = ev.eval(expression, ctx);
        ctx.rows.pop();
        results.push(value?);
    }
    // A BLANK value or expression result counts as 0 for numeric ranks; non-numeric results are
    // rejected instead of silently ranking as zero.
    let values: Vec<Scalar> = results.iter().map(|value| rank_key(value, "RANKX expression")).collect::<Result<_, _>>()?;
    let value = match args.get(2) {
        Some(expr) => rank_key(&ev.eval(expr, ctx)?, "RANKX value")?,
        // Without an explicit value, RANKX ranks the expression at the current row.
        None => rank_key(&ev.eval(expression, ctx)?, "RANKX value")?,
    };
    let order = match args.get(3) {
        Some(expr) => SortOrder::from_scalar(Some(&ev.eval(expr, ctx)?), name)?,
        None => SortOrder::Descending,
    };
    let dense = match args.get(4) {
        Some(expr) => {
            let value = ev.eval(expr, ctx)?;
            dense_ties(&value)?
        }
        None => false,
    };
    Ok(Scalar::Integer(rank_of(&value, &values, order, dense)))
}

fn rank_key(value: &Scalar, context: &str) -> Result<Scalar, EvalError> {
    if value.is_blank() {
        return Ok(Scalar::Integer(0));
    }
    match value {
        Scalar::Integer(_) | Scalar::Currency(_) | Scalar::Decimal(_) | Scalar::DateTime(_) => {
            if value.to_number().is_some_and(f64::is_finite) {
                Ok(value.clone())
            } else {
                Err(EvalError::new(format!("{context} must be numeric")))
            }
        }
        Scalar::Boolean(flag) => Ok(Scalar::Integer(i64::from(*flag))),
        Scalar::String(_) => value
            .to_number()
            .filter(|number| number.is_finite())
            .map(Scalar::Decimal)
            .ok_or_else(|| EvalError::new(format!("{context} must be numeric"))),
        Scalar::Blank => Ok(Scalar::Integer(0)),
    }
}

fn dense_ties(value: &Scalar) -> Result<bool, EvalError> {
    if value.is_blank() {
        return Ok(false);
    }
    match value {
        Scalar::String(text) if text.trim().eq_ignore_ascii_case("Dense") => Ok(true),
        Scalar::String(text) if text.trim().eq_ignore_ascii_case("Skip") => Ok(false),
        Scalar::Boolean(flag) => Ok(*flag),
        _ => {
            let number = value.to_number().ok_or_else(|| EvalError::new("RANKX Ties must be Dense or Skip"))?;
            if number == 1.0 {
                Ok(true)
            } else if number == 0.0 {
                Ok(false)
            } else {
                Err(EvalError::new("RANKX Ties must be Dense or Skip"))
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// SAMPLE
// ---------------------------------------------------------------------------------------------

fn sample(ev: &Evaluator<'_>, args: &[BoundExpr], ctx: &mut Context) -> Result<TableValue, EvalError> {
    if args.len() < 3 {
        return Err(EvalError::new("SAMPLE needs a size, a table and an order-by expression"));
    }
    let size_value = ev.eval(&args[0], ctx)?;
    let size_number = size_value.to_number().filter(|number| number.is_finite()).ok_or_else(|| EvalError::new("SAMPLE size must be numeric"))?;
    let table = ev.eval_table(&args[1], ctx)?;

    // The arguments after the table are `(expression, optional Order)` pairs; each Order is a
    // constant (0/1/FALSE/TRUE/ASC/DESC) belonging to the preceding expression.
    let mut pairs: Vec<(&BoundExpr, SortOrder)> = Vec::new();
    let mut index = 2;
    while index < args.len() {
        let expression = &args[index];
        if let Some(direction) = args.get(index + 1).and_then(constant_order) {
            pairs.push((expression, direction));
            index += 2;
        } else {
            pairs.push((expression, SortOrder::Descending));
            index += 1;
        }
    }
    if pairs.is_empty() {
        return Err(EvalError::new("SAMPLE needs at least one order-by expression"));
    }

    let mut keys: Vec<Vec<Scalar>> = Vec::with_capacity(table.rows.len());
    for row in &table.rows {
        ctx.rows.push(frame_for(ev, &table, row));
        let row_keys = pairs.iter().map(|(expression, _)| ev.eval(expression, ctx)).collect::<Result<Vec<_>, _>>();
        ctx.rows.pop();
        keys.push(row_keys?);
    }
    let directions: Vec<SortOrder> = pairs.iter().map(|(_, direction)| *direction).collect();

    let mut indices: Vec<usize> = (0..table.rows.len()).collect();
    indices.sort_by(|left, right| {
        for (key_index, (a, b)) in keys[*left].iter().zip(keys[*right].iter()).enumerate() {
            let ordering = total_order(a, b);
            let ordering = if directions.get(key_index) == Some(&SortOrder::Descending) { ordering.reverse() } else { ordering };
            if ordering != Ordering::Equal {
                return ordering;
            }
        }
        Ordering::Equal
    });

    let available = indices.len();
    let requested = if size_number <= 0.0 { 0 } else { size_number.trunc().min(available as f64) as usize };
    let mut rows = Vec::with_capacity(requested);
    if requested > 0 && available > 0 {
        for position in 0..requested {
            let index = if requested == 1 {
                0
            } else {
                let raw = position as f64 * (available - 1) as f64 / (requested - 1) as f64;
                raw.round().min((available - 1) as f64) as usize
            };
            if let Some(&row_index) = indices.get(index)
                && let Some(row) = table.rows.get(row_index)
            {
                rows.push(row.clone());
            }
        }
    }
    Ok(TableValue::from_rows(table.columns.clone(), rows, table.lineage).with_column_lineage_if(table.column_lineage.clone()))
}

/// Reads a literal Order argument without evaluating arbitrary expressions, so a column-valued
/// order-by expression is never mistaken for the sort direction.
fn constant_order(expr: &BoundExpr) -> Option<SortOrder> {
    match expr {
        BoundExpr::Literal(Literal::Integer(0)) => Some(SortOrder::Descending),
        BoundExpr::Literal(Literal::Integer(1)) => Some(SortOrder::Ascending),
        BoundExpr::Literal(Literal::Boolean(false)) => Some(SortOrder::Descending),
        BoundExpr::Literal(Literal::Boolean(true)) => Some(SortOrder::Ascending),
        BoundExpr::Literal(Literal::String(text)) | BoundExpr::Keyword(text) => {
            if text.eq_ignore_ascii_case("ASC") {
                Some(SortOrder::Ascending)
            } else if text.eq_ignore_ascii_case("DESC") {
                Some(SortOrder::Descending)
            } else {
                None
            }
        }
        _ => None,
    }
}
