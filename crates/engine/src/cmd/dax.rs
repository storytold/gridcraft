//! Data Model (Power Pivot prototype) commands: load a JSON model, edit its measures and
//! relationships, evaluate DAX, and group a measure into a pivot-shaped table.
//!
//! The editing commands mutate `Session::dax_model` / `Session::dax_view` / `Session::dax_metadata`
//! — application state, not the workbook — so they record no undo step; each one revalidates the
//! whole model through [`DataModel::parse_formulas`] before it is stored, so a failed edit leaves
//! the model untouched.
//!
//! `dataModel.sortTable`, `dataModel.setFilter` and their siblings change the window's *view*
//! state, never the model: they are not model data, are not saved and are reset by
//! `dataModel.load`. Hidden columns, date tables and default summarization are model metadata;
//! they travel in the model JSON (`hidden`, `date_column`, `summarize_by`) and are read and
//! validated by [`ModelMetadata`] at the load boundary.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use gridcraft_core::{DateSystem, Value as CoreValue};
use gridcraft_dax::model::{ColumnMetadata, ModelColumn, ModelMetadata, ModelTable, summarize_by_name};
use gridcraft_dax::{
    Binder, DataModel, Evaluator, Expr, ExprKind, KeywordSlot, Measure, Relationship, Scalar, ScalarKey, currency_major_of_cents, dax_datetime,
    dax_serial_from_ymd, keyword_slot, parse_expression, pivot_cross, pivot_fields,
};
use gridcraft_numfmt::{NumberFormat, format_value, format_value_selecting_date};
use serde_json::{Value as Json, json};

use super::{CommandSpec, EngineError, Result, Session, always, bad, bool_param, cmd, str_param};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "dataModel.status", "Data Model", ["Data", "Data Model"], None, "{} → {tables, measures}", always, status),
        cmd!("dataModel.load", "Load Data Model", ["Data", "Data Model"], None, "{path | json | model} → {tables, measures}", always, load),
        cmd!(
            query
            "dataModel.evaluate",
            "Evaluate DAX",
            ["Data", "Data Model"],
            None,
            "{formula?, measure?, table?: bool|text, column?: text} → scalar or table",
            always,
            evaluate
        ),
        cmd!(
            query
            "dataModel.pivot",
            "Data Model Pivot",
            ["Data", "Data Model"],
            None,
            "{measure, rows: [\"Sales[Region]\"]} → {columns, rows}",
            always,
            pivot_cmd
        ),
        cmd!(
            noundo
            "dataModel.addMeasure",
            "Add Measure",
            ["Data", "Data Model"],
            None,
            "{name, formula, table?, format?, revision?} → status",
            has_model,
            add_measure
        ),
        cmd!(
            noundo
            "dataModel.updateMeasure",
            "Update Measure",
            ["Data", "Data Model"],
            None,
            "{name, formula?, format?, new_name?, revision?} → status",
            has_model,
            update_measure
        ),
        cmd!(
            noundo
            "dataModel.deleteMeasure",
            "Delete Measure",
            ["Data", "Data Model"],
            None,
            "{name, revision?} → status",
            has_model,
            delete_measure
        ),
        cmd!(
            noundo
            "dataModel.addRelationship",
            "Create Relationship",
            ["Data", "Data Model"],
            None,
            "{from_table, from_column, to_table, to_column, bidirectional?, inactive?, revision?} → status",
            has_model,
            add_relationship
        ),
        cmd!(
            noundo
            "dataModel.deleteRelationship",
            "Delete Relationship",
            ["Data", "Data Model"],
            None,
            "{from_table, from_column, to_table, to_column, revision?} → status",
            has_model,
            delete_relationship
        ),
        // ---------------------------------------------------------------- view state
        cmd!(
            query
            "dataModel.view",
            "Data View Rows",
            ["Data", "Data Model"],
            None,
            "{table, show_hidden?} → {columns, rows, text_rows, row_numbers, hidden, sort, filters}",
            has_model,
            view
        ),
        cmd!(
            query
            "dataModel.find",
            "Find in Data Model",
            ["Data", "Data Model"],
            None,
            "{query, table?, column? (needs `table`), case?} → {matches: [{table, column, row, value}]}",
            has_model,
            find
        ),
        cmd!(
            noundo
            "dataModel.sortTable",
            "Sort Data View",
            ["Data", "Data Model"],
            None,
            "{table, column, descending?: bool} → view state (session only)",
            has_model,
            sort_table
        ),
        cmd!(
            noundo
            "dataModel.clearSort",
            "Clear Data View Sort",
            ["Data", "Data Model"],
            None,
            "{table} → view state (session only)",
            has_model,
            clear_sort
        ),
        cmd!(
            noundo
            "dataModel.setFilter",
            "Filter Data View",
            ["Data", "Data Model"],
            None,
            "{table, column, values: [text] (empty clears)} → view state (session only)",
            has_model,
            set_filter
        ),
        cmd!(
            noundo
            "dataModel.clearFilters",
            "Clear Data View Filters",
            ["Data", "Data Model"],
            None,
            "{table} → view state (session only)",
            has_model,
            clear_filters
        ),
        cmd!(
            noundo
            "dataModel.sortByColumn",
            "Sort by Column",
            ["Data", "Data Model"],
            None,
            "{table, by_table, by_column, column?, descending?: bool} → view state (session only)",
            has_model,
            sort_by_column
        ),
        cmd!(
            noundo
            "dataModel.setShowHidden",
            "Show Hidden Columns",
            ["Data", "Data Model"],
            None,
            "{show: bool} → status (window view state)",
            has_model,
            set_show_hidden
        ),
        cmd!(
            noundo
            "dataModel.setShowImplicitMeasures",
            "Show Implicit Measures",
            ["Data", "Data Model"],
            None,
            "{show: bool} → status (window view state)",
            has_model,
            set_show_implicit_measures
        ),
        // ---------------------------------------------------------------- model metadata
        cmd!(
            noundo
            "dataModel.setFormat",
            "Format Measure",
            ["Data", "Data Model"],
            None,
            "{name, format?, preset?, decimals?, revision?} → status",
            has_model,
            set_format
        ),
        cmd!(
            noundo
            "dataModel.setColumnHidden",
            "Hide Column",
            ["Data", "Data Model"],
            None,
            "{table, column, hidden?: bool, revision?} → status",
            has_model,
            set_column_hidden
        ),
        cmd!(
            noundo
            "dataModel.setColumnType",
            "Data Type",
            ["Data", "Data Model"],
            None,
            "{table, column, data_type, revision?} → status (rejects a value the type cannot hold)",
            has_model,
            set_column_type
        ),
        cmd!(
            noundo
            "dataModel.setSummarizeBy",
            "Summarize By",
            ["Data", "Data Model"],
            None,
            "{table, column, summarize_by: Sum|Average|Count|Min|Max|None|null, revision?} → status",
            has_model,
            set_summarize_by
        ),
        cmd!(
            noundo
            "dataModel.markDateTable",
            "Mark as Date Table",
            ["Data", "Data Model"],
            None,
            "{table, column, revision?} → status (the column must be contiguous unique dates)",
            has_model,
            mark_date_table
        ),
        cmd!(
            noundo
            "dataModel.unmarkDateTable",
            "Unmark Date Table",
            ["Data", "Data Model"],
            None,
            "{table, revision?} → status",
            has_model,
            unmark_date_table
        ),
        cmd!(
            query
            "dataModel.validate",
            "Validate Data Model",
            ["Data", "Data Model"],
            None,
            "{} → {tables, rows, relationships, findings}",
            has_model,
            validate
        ),
    ]
}

/// Measure and relationship commands need a model, exactly as the Power Pivot window does: they
/// are greyed out until `dataModel.load` (or a workbook adapter) fills `Session::dax_model`.
fn has_model(s: &Session) -> std::result::Result<(), String> {
    if s.dax_model.is_some() { Ok(()) } else { Err("no data model loaded".into()) }
}

// ---------------------------------------------------------------- window state

/// `Session::dax_view`: the Data View's sorts, filters and visibility toggles.
///
/// This is **view state, not model data**: it changes what the window shows and what
/// `dataModel.view` returns, never the model, and it is reset by `dataModel.load`. Nothing here is
/// saved in the workbook.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelView {
    /// Show columns marked hidden (`dataModel.setShowHidden`).
    pub show_hidden: bool,
    /// Expose implicit measures and resolve them in `dataModel.evaluate`
    /// (`dataModel.setShowImplicitMeasures`).
    pub show_implicit_measures: bool,
    /// Per table, keyed by lowercased name.
    pub tables: BTreeMap<String, TableView>,
}

/// One table's view settings; both are session state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableView {
    pub sort: Option<TableSort>,
    pub filters: Vec<ColumnFilter>,
}

/// How the Data View orders a table. With `by_table`/`by_column` set the sort key is a column of a
/// related table, reached through the relationship that joins the two (`dataModel.sortByColumn`).
#[derive(Clone, Debug, PartialEq)]
pub struct TableSort {
    /// The sorted table's column: the sort key itself, or the key column of the relationship when
    /// the sort follows a related table.
    pub column: String,
    pub by_table: Option<String>,
    pub by_column: Option<String>,
    /// The related table's join key column selected for this sort, so a later relationship
    /// deletion cannot silently make the sort follow a different relationship on the same key.
    pub by_key: Option<String>,
    pub descending: bool,
}

/// One column's allowed values. A row shows when every filter table keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnFilter {
    pub column: String,
    pub values: Vec<String>,
}

/// The most rows `dataModel.view` returns; the Data View draws fewer. Filters and the sort apply
/// first, so the cap never changes the order.
const MAX_VIEW_ROWS: usize = 5_000;
/// The grid paints this many returned rows in one page; an anchor must land inside that page.
const GRID_PAGE_ROWS: usize = 200;
/// The most matches `dataModel.find` returns.
const MAX_FIND_MATCHES: usize = 500;
/// The most allowed values one column filter keeps.
const MAX_FILTER_VALUES: usize = 1_000;
/// The longest format code `dataModel.setFormat` accepts.
const MAX_FORMAT_LEN: usize = 128;

fn sort_json(sort: Option<&TableSort>) -> Json {
    match sort {
        None => Json::Null,
        Some(sort) => json!({
            "column": sort.column,
            "by_table": sort.by_table,
            "by_column": sort.by_column,
            "descending": sort.descending,
        }),
    }
}

fn filters_json(filters: &[ColumnFilter]) -> Json {
    Json::Array(filters.iter().map(|filter| json!({"column": filter.column, "values": filter.values})).collect())
}

/// A model value as the Data View paints it and as a filter compares it: blank for BLANK, Excel
/// booleans, no trailing `.0`, Currency as its decimal amount rather than its scaled integer, and
/// a date as the ISO text [`date_text`] writes rather than its serial number.
fn scalar_text(value: &Scalar) -> String {
    match value {
        Scalar::Blank => String::new(),
        Scalar::Boolean(value) => if *value { "TRUE" } else { "FALSE" }.to_string(),
        Scalar::Integer(value) => value.to_string(),
        Scalar::Currency(_) => value.to_dax_text(),
        Scalar::Decimal(value) => number_text(*value),
        Scalar::DateTime(value) => date_text(*value),
        Scalar::String(value) => value.clone(),
    }
}

/// A `DateTime` serial as the Data View paints it, in the DAX calendar (`1899-12-30` is day 0,
/// so serial 60 is `1900-02-28`): ISO `YYYY-MM-DD`, with ` HH:MM:SS` when the serial carries a
/// time of day. This is the text a filter lists and a search matches, so a date column is
/// findable as `2024-01-01` rather than as its serial. A serial outside the calendar keeps its
/// number text.
fn date_text(serial: f64) -> String {
    let Some(parsed) = dax_datetime(serial) else { return number_text(serial) };
    let date = format!("{:04}-{:02}-{:02}", parsed.year, parsed.month, parsed.day);
    if parsed.hour == 0 && parsed.minute == 0 && parsed.second == 0 && parsed.milli == 0 {
        date
    } else {
        format!("{date} {:02}:{:02}:{:02}", parsed.hour, parsed.minute, parsed.second)
    }
}

/// A `DateTime` serial as a stored String conversion: ISO date and time with microseconds rounded
/// from the serial fraction, trimmed of trailing zeroes. This is precision-preserving enough to
/// convert back through [`iso_date_serial`] without losing subsecond data, unlike the display-only
/// [`date_text`]. A serial outside the calendar keeps its number text.
fn date_time_text(serial: f64) -> String {
    if !serial.is_finite() || serial < 0.0 {
        return number_text(serial);
    }
    let mut days = serial.floor() as i64;
    let mut micros = ((serial - serial.floor()) * 86_400.0 * 1_000_000.0).round() as i64;
    if micros >= 86_400_000_000 {
        micros -= 86_400_000_000;
        days += 1;
    }
    let Some(parsed) = dax_datetime(days as f64) else { return number_text(serial) };
    let whole = micros / 1_000_000;
    let fraction = micros % 1_000_000;
    let (hour, minute, second) = (whole / 3600, (whole / 60) % 60, whole % 60);
    let date = format!("{:04}-{:02}-{:02}", parsed.year, parsed.month, parsed.day);
    if fraction == 0 {
        if hour == 0 && minute == 0 && second == 0 { date } else { format!("{date} {hour:02}:{minute:02}:{second:02}") }
    } else {
        let fraction = format!("{fraction:06}");
        let fraction = fraction.trim_end_matches('0');
        format!("{date} {hour:02}:{minute:02}:{second:02}.{fraction}")
    }
}

/// Whether a serial is a whole day, with the tolerance the date-table contiguity check uses.
fn is_midnight(serial: f64) -> bool {
    (serial - serial.floor()).abs() <= 1e-9
}

/// A number the way the Data View prints it: integers without `.0`, everything else as Rust's
/// shortest round-trip text (the same text `serde_json` writes).
fn number_text(value: f64) -> String {
    if !value.is_finite() {
        return if value.is_nan() {
            "NaN".into()
        } else if value > 0.0 {
            "INF".into()
        } else {
            "-INF".into()
        };
    }
    if value.fract() == 0.0 && value.abs() < 1e15 { format!("{value:.0}") } else { value.to_string() }
}

/// The value of a row cell, `BLANK` when the row is shorter than the table's columns.
fn cell(rows: &[Vec<Scalar>], row: usize, column: usize) -> Scalar {
    rows.get(row).and_then(|row| row.get(column)).cloned().unwrap_or(Scalar::Blank)
}

// ---------------------------------------------------------------- model types

/// A model column type the engine can check stored values against. Model type names are a
/// different vocabulary from DAX expression types, and `parse` accepts Excel's names for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModelType {
    Int64,
    Double,
    Decimal,
    Currency,
    String,
    Boolean,
    DateTime,
}

impl ModelType {
    fn parse(name: &str) -> Option<ModelType> {
        let key: String = name.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
        Some(match key.as_str() {
            "int64" | "int" | "integer" | "wholenumber" => ModelType::Int64,
            "double" | "number" | "decimalnumber" | "float" | "real" => ModelType::Double,
            "decimal" | "fixeddecimal" => ModelType::Decimal,
            "currency" | "fixeddecimalnumber" | "money" => ModelType::Currency,
            "string" | "text" => ModelType::String,
            "boolean" | "bool" | "truefalse" => ModelType::Boolean,
            "datetime" | "date" => ModelType::DateTime,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            ModelType::Int64 => "Int64",
            ModelType::Double => "Double",
            ModelType::Decimal => "Decimal",
            ModelType::Currency => "Currency",
            ModelType::String => "String",
            ModelType::Boolean => "Boolean",
            ModelType::DateTime => "DateTime",
        }
    }

    /// Numbers default to Sum; text, dates and booleans default to Count (Excel's default
    /// summarization).
    fn is_numeric(self) -> bool {
        matches!(self, ModelType::Int64 | ModelType::Double | ModelType::Decimal | ModelType::Currency)
    }

    /// The stored value a column holds after `dataModel.setColumnType`, or `None` when the value
    /// cannot be represented as this type. `dataModel.setColumnType` converts the whole column
    /// before it commits, so a rejected value leaves the type, the rows and the view unchanged.
    fn convert(self, value: &Scalar) -> Option<Scalar> {
        let integral_in_range = |number: f64| number.is_finite() && number.fract() == 0.0 && number >= -(2f64.powi(63)) && number < 2f64.powi(63);
        let scaled_in_range = |number: f64| {
            let scaled = number * 10_000.0;
            scaled.is_finite() && scaled >= -(2f64.powi(63)) && scaled < 2f64.powi(63)
        };
        let finite = |text: &str| text.trim().parse::<f64>().ok().filter(|number| number.is_finite());
        match self {
            ModelType::String => Some(match value {
                Scalar::Blank => Scalar::Blank,
                Scalar::DateTime(serial) => Scalar::String(date_time_text(*serial)),
                other => Scalar::String(scalar_text(other)),
            }),
            ModelType::Boolean => match value {
                Scalar::Blank | Scalar::Boolean(_) => Some(value.clone()),
                Scalar::Integer(0) | Scalar::Decimal(0.0) => Some(Scalar::Boolean(false)),
                Scalar::Integer(1) | Scalar::Decimal(1.0) => Some(Scalar::Boolean(true)),
                Scalar::String(text) => {
                    let text = text.trim();
                    if text.eq_ignore_ascii_case("true") || text == "1" {
                        Some(Scalar::Boolean(true))
                    } else if text.eq_ignore_ascii_case("false") || text == "0" {
                        Some(Scalar::Boolean(false))
                    } else {
                        None
                    }
                }
                _ => None,
            },
            ModelType::Int64 => match value {
                Scalar::Blank | Scalar::Integer(_) => Some(value.clone()),
                Scalar::Boolean(flag) => Some(Scalar::Integer(i64::from(*flag))),
                Scalar::Decimal(number) if integral_in_range(*number) => Some(Scalar::Integer(*number as i64)),
                Scalar::Currency(number) if number % 10_000 == 0 => Some(Scalar::Integer(number / 10_000)),
                Scalar::String(text) => text.trim().parse::<i64>().ok().map(Scalar::Integer),
                _ => None,
            },
            ModelType::Double | ModelType::Decimal => match value {
                Scalar::Blank => Some(Scalar::Blank),
                Scalar::Decimal(number) if number.is_finite() => Some(Scalar::Decimal(*number)),
                Scalar::Integer(number) => Some(Scalar::Decimal(*number as f64)),
                Scalar::Boolean(flag) => Some(Scalar::Decimal(if *flag { 1.0 } else { 0.0 })),
                Scalar::Currency(number) => Some(Scalar::Decimal(currency_major_of_cents(*number))),
                Scalar::String(text) => finite(text).map(Scalar::Decimal),
                _ => None,
            },
            ModelType::Currency => match value {
                Scalar::Blank | Scalar::Currency(_) => Some(value.clone()),
                Scalar::Boolean(flag) => Some(Scalar::Currency(if *flag { 10_000 } else { 0 })),
                Scalar::Integer(number) => number.checked_mul(10_000).map(Scalar::Currency),
                Scalar::Decimal(number) if scaled_in_range(*number) => Some(Scalar::Currency((number * 10_000.0).round() as i64)),
                Scalar::String(text) => parse_currency_text(text).map(Scalar::Currency),
                _ => None,
            },
            ModelType::DateTime => match value {
                Scalar::Blank | Scalar::DateTime(_) => Some(value.clone()),
                Scalar::String(text) => iso_date_serial(text).map(Scalar::DateTime),
                _ => None,
            },
        }
    }
}

/// Parses decimal text into a Currency amount scaled by 10,000 without an `f64` intermediate:
/// every digit the text carries is kept, so `922337203685477.5807` is the exact maximum and
/// `10.1234` is 101234. More than four fractional digits round half away from zero (matching the
/// previous numeric conversion). `None` for text that is not a finite decimal or is out of range.
fn parse_currency_text(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (negative, rest) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (mantissa, exponent) = match rest.find(['e', 'E']) {
        Some(at) => (rest.get(..at)?, rest.get(at + 1..)?.parse::<i64>().ok()?),
        None => (rest, 0),
    };
    let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if (integer.is_empty() && fraction.is_empty())
        || !integer.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let (whole, frac) = (integer.as_bytes(), fraction.as_bytes());
    let digit = |index: usize| -> u8 { if index < whole.len() { whole[index] - b'0' } else { frac[index - whole.len()] - b'0' } };
    let total = whole.len() + frac.len();
    // Leading and trailing zeros change only the scale: strip them so the significant digits
    // decide underflow, rounding and range without ever accumulating a long mantissa.
    let Some(first) = (0..total).find(|&index| digit(index) != 0) else { return Some(0) };
    let mut last = total - 1;
    while last > first && digit(last) == 0 {
        last -= 1;
    }
    let digits = last - first + 1;
    let trailing = total - 1 - last;
    let scale = i128::from(exponent).checked_sub(i128::try_from(frac.len()).ok()?)?.checked_add(4)?.checked_add(i128::try_from(trailing).ok()?)?;
    if scale >= 0 {
        // Exact integer: 10^19 already exceeds i64::MAX, so more digits are out of range.
        if i128::try_from(digits).ok()?.checked_add(scale)? > 19 {
            return None;
        }
        let mut magnitude: u128 = 0;
        for index in first..=last {
            magnitude = magnitude * 10 + u128::from(digit(index));
        }
        let power = u32::try_from(scale).ok().and_then(|scale| 10_u128.checked_pow(scale))?;
        return signed_currency(negative, magnitude.checked_mul(power)?);
    }
    let shift = scale.unsigned_abs();
    if shift > digits as u128 {
        return Some(0); // Less than half of one stored unit: rounds to zero.
    }
    // Drop `shift` fractional digits. The first discarded digit decides half-away-from-zero
    // rounding (`>= 5` rounds up), whatever the digits after it are.
    let kept = digits - usize::try_from(shift).ok()?;
    if kept > 19 {
        return None;
    }
    let mut magnitude: u128 = 0;
    for index in first..(first + kept) {
        magnitude = magnitude * 10 + u128::from(digit(index));
    }
    if digit(first + kept) >= 5 {
        magnitude += 1;
    }
    signed_currency(negative, magnitude)
}

/// Applies the sign to a parsed Currency magnitude and checks that it fits `i64` (`i64::MIN` is
/// one unit larger in magnitude than `i64::MAX`).
fn signed_currency(negative: bool, magnitude: u128) -> Option<i64> {
    let magnitude = i128::try_from(magnitude).ok()?;
    i64::try_from(if negative { -magnitude } else { magnitude }).ok()
}

/// The DAX date serial of an ISO `YYYY-MM-DD` date with an optional time part (`HH:MM`,
/// `HH:MM:SS`, or seconds with up to nine fractional digits), as a model file or a DateTime->String
/// conversion may store one: the real Gregorian calendar counted from `1899-12-30`, so
/// `1900-02-28` is serial 60 and the fictitious `1900-02-29` is rejected. `None` for anything
/// else, including an out-of-range day such as `2024-02-31`.
fn iso_date_serial(text: &str) -> Option<f64> {
    // An integer field is digits only: `parse` would accept a leading `+`, so `"2024-+1-01"`
    // and `"2024-01-+1"` would otherwise pass as January 1.
    fn digits<T: std::str::FromStr>(field: &str) -> Option<T> {
        if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        field.parse().ok()
    }
    let text = text.trim();
    let date = text.get(..10)?;
    let bytes = date.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: i64 = digits(date.get(0..4)?)?;
    let month: i64 = digits(date.get(5..7)?)?;
    let day: i64 = digits(date.get(8..10)?)?;
    let serial = dax_serial_from_ymd(year, month, day)?;
    let tail = text.get(10..)?;
    let rest = if tail.is_empty() { "" } else { tail.strip_prefix(['T', ' '])?.trim_start_matches(['T', ' ']) };
    if rest.is_empty() {
        return Some(serial);
    }
    let (clock, fraction) = match rest.split_once('.') {
        Some((clock, fraction)) => {
            if fraction.is_empty() || fraction.len() > 9 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (clock, Some(fraction))
        }
        None => (rest, None),
    };
    let mut parts = clock.split(':');
    let hour: u32 = digits(parts.next()?)?;
    let minute: u32 = digits(parts.next()?)?;
    let (second, has_seconds) = match parts.next() {
        Some(second) => (digits(second)?, true),
        None => (0, false),
    };
    if parts.next().is_some() || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    if fraction.is_some() && !has_seconds {
        return None;
    }
    let fraction = match fraction {
        Some(text) => text.parse::<f64>().ok()? / 10f64.powi(text.len() as i32),
        None => 0.0,
    };
    let seconds = f64::from(hour * 3600 + minute * 60 + second) + fraction;
    if seconds >= 86_400.0 {
        return None;
    }
    let value = serial + seconds / 86_400.0;
    dax_datetime(value).map(|_| value)
}

// ---------------------------------------------------------------- formats

/// The Excel format code behind Excel's named model formats, or `None` when the value is not a
/// preset (the caller then treats it as a format code).
fn preset_code(name: &str) -> Option<&'static str> {
    let key: String = name.chars().filter(|c| !matches!(c, ' ' | '-' | '_')).collect::<String>().to_ascii_lowercase();
    match key.as_str() {
        "currency" => Some("$#,##0.00"),
        "percent" | "percentage" => Some("0.00%"),
        "comma" | "commastyle" => Some("#,##0.00"),
        "decimal" | "number" => Some("0.00"),
        "general" => Some("General"),
        _ => None,
    }
}

/// A model value as the window shows it under a measure's format. Text and BLANK are unchanged;
/// a number goes through the workbook's number-format engine, which is what the grid uses.
fn display_scalar(value: &Scalar, format: Option<&str>) -> String {
    let Some(format) = format.filter(|format| !format.trim().is_empty()) else {
        return scalar_text(value);
    };
    let number_format = NumberFormat::parse(preset_code(format).unwrap_or(format));
    if number_format.is_general() {
        return scalar_text(value);
    }
    // DAX's calendar is the real Gregorian calendar (serial 0 is 1899-12-30, 60 is 1900-02-28),
    // while the worksheet D1900 calendar has day 0 and the fictitious 1900-02-29 at serial 60.
    // Render calendar sections of early serials with the DAX date and its Gregorian weekday;
    // numeric, clock-only and elapsed-time formats keep the normal path, and negative serials are
    // not dates (they format as numbers).
    if let Scalar::DateTime(serial) = value
        && *serial < 61.0
        && number_format.date_shape(*serial).is_some()
    {
        if *serial < 0.0 {
            return number_text(*serial);
        }
        return match dax_datetime(serial.floor()) {
            Some(dt) => {
                format_value_selecting_date(&CoreValue::Number(*serial), &number_format, DateSystem::D1900, *serial, (dt.year, dt.month, dt.day)).text
            }
            None => number_text(*serial),
        };
    }
    let core_value = match value {
        Scalar::Blank | Scalar::String(_) => return scalar_text(value),
        Scalar::Boolean(value) => CoreValue::Bool(*value),
        Scalar::Integer(value) => CoreValue::Number(*value as f64),
        Scalar::Currency(value) => CoreValue::Number(currency_major_of_cents(*value)),
        Scalar::Decimal(value) => CoreValue::Number(*value),
        Scalar::DateTime(value) => CoreValue::Number(*value),
    };
    format_value(&core_value, &number_format, DateSystem::D1900).text
}

/// True when a format-code byte sits outside a quoted literal (`"..."`), any `[...]` condition or
/// colour/locale clause, and the operand of a `_` padding or `*` fill: a condition's decimal point
/// or a padding/fill operand is not a numeric decimal place.
fn outside_quotes(text: &str, at: usize) -> bool {
    let (mut quoted, mut bracket, mut escaped) = (false, false, false);
    for (index, c) in text.char_indices() {
        if index >= at {
            break;
        }
        if escaped {
            escaped = false;
            continue;
        }
        if (c == '\\' || matches!(c, '_' | '*')) && !quoted && !bracket {
            escaped = true;
            continue;
        }
        match c {
            '"' if !bracket => quoted = !quoted,
            '[' if !quoted => bracket = true,
            ']' if !quoted => bracket = false,
            _ => {}
        }
    }
    // A character escaped by a preceding backslash or consumed as a padding/fill operand (the
    // loop stopped before consuming it) is a literal, not a format point.
    !quoted && !bracket && !escaped
}

fn decimal_digits(head: &str, dot: usize) -> Vec<usize> {
    let mut digits = Vec::new();
    let (mut quoted, mut bracket, mut escaped) = (false, false, false);
    for (index, c) in head.char_indices().filter(|(index, _)| *index > dot) {
        if escaped {
            escaped = false;
            continue;
        }
        if (c == '\\' || matches!(c, '_' | '*')) && !quoted && !bracket {
            escaped = true;
            continue;
        }
        match c {
            '"' if !bracket => quoted = !quoted,
            '[' if !quoted => bracket = true,
            ']' if !quoted => bracket = false,
            _ if !quoted && !bracket && matches!(c, 'E' | 'e') => break,
            _ if !quoted && !bracket && matches!(c, '0' | '#' | '?') => digits.push(index),
            _ => {}
        }
    }
    digits
}

/// One more decimal place in the first format section.
fn increase_decimal(head: &mut String) {
    let dot = head.char_indices().find(|(index, c)| *c == '.' && outside_quotes(head, *index)).map(|(index, _)| index);
    match dot {
        Some(dot) => {
            let digits = decimal_digits(head, dot);
            let at = digits.last().map(|index| index + 1).unwrap_or(dot + 1);
            head.insert(at, '0');
        }
        None => {
            // Only the mantissa takes decimal places; an unquoted `E+00` exponent keeps its
            // sign and placeholders (`0E+00` with one decimal is `0.0E+00`).
            let (mut quoted, mut bracket, mut escaped) = (false, false, false);
            let mantissa_end = head
                .char_indices()
                .find(|(_, c)| {
                    if escaped {
                        escaped = false;
                        return false;
                    }
                    if (*c == '\\' || matches!(*c, '_' | '*')) && !quoted && !bracket {
                        escaped = true;
                        return false;
                    }
                    match c {
                        '"' if !bracket => quoted = !quoted,
                        '[' if !quoted => bracket = true,
                        ']' if !quoted => bracket = false,
                        _ => {}
                    }
                    !quoted && !bracket && matches!(c, 'E' | 'e')
                })
                .map_or(head.len(), |(index, _)| index);
            let at = head[..mantissa_end]
                .char_indices()
                .rev()
                .find(|(index, c)| matches!(c, '0' | '#' | '?') && outside_quotes(head, *index))
                .map(|(index, _)| index + 1)
                .unwrap_or(mantissa_end);
            head.insert_str(at, ".0");
        }
    }
}

/// One fewer decimal place in the first format section; at zero places the decimal point goes too,
/// as Excel does.
fn decrease_decimal(head: &mut String) {
    let Some(dot) = head.char_indices().find(|(index, c)| *c == '.' && outside_quotes(head, *index)).map(|(index, _)| index) else {
        return;
    };
    let digits = decimal_digits(head, dot);
    let Some(&last) = digits.last() else { return };
    head.remove(last);
    if decimal_digits(head, dot).is_empty() {
        head.remove(dot);
    }
}

/// Splits a format code at semicolons outside quoted literals, `[...]` clauses and padding/fill
/// operands. A `[` opens a clause only when a `]` follows it, exactly as the number-format
/// parser reads it; an unclosed `[` is a literal, so a later `;` still separates sections.
fn format_sections(code: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let (mut quoted, mut bracket, mut escaped) = (false, false, false);
    let last_close = code.rfind(']');
    for (index, c) in code.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if (c == '\\' || matches!(c, '_' | '*')) && !quoted && !bracket {
            escaped = true;
            continue;
        }
        match c {
            '"' if !bracket => quoted = !quoted,
            '[' if !quoted && !bracket && last_close.is_some_and(|close| close > index) => bracket = true,
            ']' if !quoted && bracket => bracket = false,
            ';' if !quoted && !bracket => {
                out.push(&code[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    out.push(&code[start..]);
    out
}

/// Whether a section carries numeric placeholders outside quoted literals, `[...]` clauses (a
/// condition's `10` or a locale tag is not a numeric skeleton) and the `@` text slot.
fn has_numeric_placeholder(section: &str) -> bool {
    let (mut quoted, mut bracket, mut escaped) = (false, false, false);
    for c in section.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if (c == '\\' || matches!(c, '_' | '*')) && !quoted && !bracket {
            escaped = true;
            continue;
        }
        match c {
            '"' if !bracket => quoted = !quoted,
            '[' if !quoted => bracket = true,
            ']' if !quoted => bracket = false,
            _ if !quoted && !bracket && matches!(c, '0' | '#' | '?') => return true,
            _ => {}
        }
    }
    false
}

/// Excel's Increase/Decrease Decimal on a format code: `delta` places more (or fewer) in every
/// numeric section, preserving conditions, colours, literals and any text section.
fn adjust_decimals(format: &str, delta: i32) -> String {
    // `General` has no numeric skeleton; adjust the default two-decimal code like an absent format.
    let code = if format.eq_ignore_ascii_case("General") { "0.00" } else { preset_code(format).unwrap_or(format) };
    format_sections(code)
        .into_iter()
        .map(|section| {
            let mut section = section.to_string();
            if has_numeric_placeholder(&section) {
                for _ in 0..delta.unsigned_abs().min(10) {
                    if delta > 0 {
                        increase_decimal(&mut section);
                    } else {
                        decrease_decimal(&mut section);
                    }
                }
            }
            section
        })
        .collect::<Vec<_>>()
        .join(";")
}

// ---------------------------------------------------------------- implicit measures

/// One of Excel's implicit measures: a column's default aggregate, exposed only while the window
/// shows implicit measures.
#[derive(Clone, Debug, PartialEq)]
struct ImplicitMeasure {
    name: String,
    table: String,
    column: String,
    aggregate: &'static str,
    formula: String,
}

/// The aggregate Excel summarises a column by when the model does not say: numbers sum,
/// everything else counts.
fn default_summarize(table: &ModelTable, column_index: usize, column: &ModelColumn, metadata: Option<&ColumnMetadata>) -> &'static str {
    if let Some(name) = metadata.and_then(|metadata| metadata.summarize_by.as_deref())
        && let Some(canonical) = summarize_by_name(name)
    {
        return canonical;
    }
    let numeric = match column.data_type.as_deref().and_then(ModelType::parse) {
        Some(kind) => kind.is_numeric(),
        // An untyped column follows its stored values: numbers sum, anything else counts.
        None => {
            let mut values = table.rows.iter().filter_map(|row| row.get(column_index)).filter(|value| !value.is_blank()).peekable();
            values.peek().is_some() && values.all(|value| matches!(value, Scalar::Integer(_) | Scalar::Decimal(_) | Scalar::Currency(_)))
        }
    };
    if numeric { "Sum" } else { "Count" }
}

/// Every implicit measure the model exposes: one per visible column with a summarization other
/// than `None`.
fn implicit_measure_list(model: &DataModel, metadata: &ModelMetadata) -> Vec<ImplicitMeasure> {
    let mut out = Vec::new();
    for table in &model.tables {
        for (column_index, column) in table.columns.iter().enumerate() {
            let column_metadata = metadata.column(&table.name, &column.name);
            if column_metadata.is_some_and(|metadata| metadata.hidden) {
                continue;
            }
            let aggregate = default_summarize(table, column_index, column, column_metadata);
            if aggregate == "None" {
                continue;
            }
            // The same formula a model PivotTable shows under this caption (`Count` is COUNTA:
            // it counts the column's non-blank values of any type).
            let Some(formula) = gridcraft_dax::implicit_measure_formula(aggregate, &table.name, &column.name) else {
                continue;
            };
            out.push(ImplicitMeasure {
                name: format!("{aggregate} of {}", column.name),
                table: table.name.clone(),
                column: column.name.clone(),
                aggregate,
                formula,
            });
        }
    }
    out
}

/// The model's status: tables, columns with their model metadata, measures, relationships, the
/// implicit measures when the window shows them, and the window's display toggles.
fn status(s: &mut Session, _: &Json) -> Result<Json> {
    let Some(model) = &s.dax_model else {
        return Ok(json!({"loaded": false, "tables": [], "measures": [], "revision": s.dax_revision}));
    };
    let model_metadata = &s.dax_metadata;
    let view = &s.dax_view;
    let tables: Vec<Json> = model
        .tables
        .iter()
        .map(|table| {
            let metadata = model_metadata.table(&table.name);
            json!({
                "name": table.name,
                "columns": table
                    .columns
                    .iter()
                    .map(|column| {
                        let column_metadata = model_metadata.column(&table.name, &column.name);
                        json!({
                            "name": column.name,
                            "type": column.data_type,
                            "hidden": column_metadata.is_some_and(|metadata| metadata.hidden),
                            "summarize_by": column_metadata.and_then(|metadata| metadata.summarize_by.clone()),
                        })
                    })
                    .collect::<Vec<_>>(),
                "rows": table.rows.len(),
                "date_column": metadata.and_then(|metadata| metadata.date_column.clone()),
            })
        })
        .collect();
    let measures: Vec<Json> = model
        .measures
        .iter()
        .map(|measure| json!({"name": measure.name, "table": measure.table, "formula": measure.formula, "format": measure.format}))
        .collect();
    let relationships: Vec<Json> = model
        .relationships
        .iter()
        .map(|relationship| {
            json!({
                "from_table": relationship.from_table,
                "from_column": relationship.from_column,
                "to_table": relationship.to_table,
                "to_column": relationship.to_column,
                "bidirectional": relationship.bidirectional,
                "inactive": relationship.inactive,
            })
        })
        .collect();
    let implicit: Vec<Json> = if view.show_implicit_measures {
        implicit_measure_list(model, model_metadata)
            .into_iter()
            .map(|measure| {
                json!({
                    "name": measure.name,
                    "table": measure.table,
                    "column": measure.column,
                    "aggregate": measure.aggregate,
                    "formula": measure.formula,
                    "format": Json::Null,
                    "implicit": true,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(json!({
        "loaded": true,
        "tables": tables,
        "measures": measures,
        "relationships": relationships,
        "implicit_measures": implicit,
        "view": {"show_hidden": view.show_hidden, "show_implicit_measures": view.show_implicit_measures},
        "revision": s.dax_revision,
    }))
}

fn load(s: &mut Session, p: &Json) -> Result<Json> {
    // A path and inline model text are two different sources; a replayed journal entry must not
    // silently load a different model from the one that was opened.
    let has_path = p.get("path").is_some_and(|path| !path.is_null());
    if has_path && (p.get("json").is_some() || p.get("model").is_some()) {
        return Err(EngineError::Other("dataModel.load takes either `path` or inline `json`/`model`, not both".into()));
    }
    // Native hosts pass a path; browser hosts pass the JSON text or object they read from the
    // file picker (wasm has no filesystem).
    let text = if let Some(json) = p.get("json").and_then(Json::as_str) {
        json.to_string()
    } else if let Some(model) = p.get("model") {
        serde_json::to_string(model).map_err(|error| EngineError::Other(format!("invalid model JSON: {error}")))?
    } else if let Some(path) = p.get("path").and_then(Json::as_str) {
        // The guarded reader refuses access inside a macro's ScriptSandbox, so a path load needs
        // explicit file-read permission; inline JSON loads are unaffected.
        let bytes = crate::io::read_file(path)?;
        let text = String::from_utf8(bytes).map_err(|error| EngineError::Other(format!("{path}: invalid UTF-8 model: {error}")))?;
        // A leading UTF-8 BOM is valid UTF-8 but not JSON whitespace; the browser picker strips
        // it before loading the same file, so the native path does too.
        if text.starts_with('\u{feff}') { text['\u{feff}'.len_utf8()..].to_string() } else { text }
    } else {
        return Err(EngineError::Other("dataModel.load needs `path`, `json` or `model`".into()));
    };
    let mut model: DataModel = serde_json::from_str(&text).map_err(|error| EngineError::Other(format!("invalid model JSON: {error}")))?;
    model.parse_formulas().map_err(|error| EngineError::Other(error.to_string()))?;
    validate_model_names(&model).map_err(EngineError::Other)?;
    // The same document carries the model metadata the binder does not use. A document written
    // before those keys existed yields defaults, so it loads exactly as it did.
    let metadata = ModelMetadata::from_model_json(&text).map_err(|error| EngineError::Other(error.to_string()))?;
    s.dax_model = Some(model);
    // A new model starts with a fresh window: old sorts and filters name tables that may be gone.
    s.dax_view = ModelView::default();
    s.dax_metadata = metadata;
    bump_model_revision(s);
    status(s, &Json::Null)
}

/// Table, column and measure names must not be blank: every later command names them.
fn validate_model_names(model: &DataModel) -> std::result::Result<(), String> {
    for table in &model.tables {
        if table.name.trim().is_empty() {
            return Err("a table name must not be blank".to_string());
        }
        for column in &table.columns {
            if column.name.trim().is_empty() {
                return Err(format!("a column of table `{}` must not be blank", table.name));
            }
        }
    }
    for measure in &model.measures {
        if measure.name.trim().is_empty() {
            return Err("a measure name must not be blank".to_string());
        }
    }
    Ok(())
}

/// A measure must return a value: a formula whose result kind is a table (a table reference, a
/// table constructor or a table-returning call) cannot be evaluated.
fn reject_table_formula(model: &DataModel, cmd: &str, name: &str, expr: &Expr) -> Result<()> {
    if let Ok(bound) = Binder::new(model).bind_expression(expr)
        && bound.is_table_result()
    {
        return Err(bad(cmd, format!("measure `{name}` must return a value, not a table")));
    }
    Ok(())
}

/// Evaluates one implicit measure from its formula, with the same reply shape as the explicit path.
fn implicit_result(model: &DataModel, evaluator: &Evaluator<'_>, implicit: &ImplicitMeasure) -> Result<Json> {
    let expr = parse_expression(&implicit.formula).map_err(|error| EngineError::Other(error.to_string()))?;
    let bound = Binder::new(model).bind_expression(&expr).map_err(|error| EngineError::Other(error.to_string()))?;
    let value = evaluator.evaluate(&bound).map_err(|error| EngineError::Other(error.to_string()))?;
    Ok(json!({
        "value": value_json(&value),
        "display": display_scalar(&value, None),
        "implicit": true,
        "aggregate": implicit.aggregate,
        "formula": implicit.formula,
    }))
}

fn evaluate(s: &mut Session, p: &Json) -> Result<Json> {
    let model = s.dax_model.as_ref().ok_or_else(|| EngineError::Other("no data model loaded".into()))?;
    let evaluator = Evaluator::new(model).map_err(|error| EngineError::Other(error.to_string()))?;
    if let Some(measure) = p.get("measure").and_then(Json::as_str) {
        let selector = p.get("table").and_then(Json::as_str).zip(p.get("column").and_then(Json::as_str));
        // A selected implicit measure carries its table and column. Resolve that entry before an
        // explicit measure with the same caption; caption-only requests keep explicit precedence.
        if s.dax_view.show_implicit_measures
            && let Some((table, column)) = selector
        {
            let implicit = implicit_measure_list(model, &s.dax_metadata).into_iter().find(|entry| {
                entry.name.eq_ignore_ascii_case(measure) && entry.table.eq_ignore_ascii_case(table) && entry.column.eq_ignore_ascii_case(column)
            });
            let Some(implicit) = implicit else {
                return Err(EngineError::Other(format!("no implicit measure `{measure}` for that table and column")));
            };
            return implicit_result(model, &evaluator, &implicit);
        }
        if selector.is_some() && !s.dax_view.show_implicit_measures {
            return Err(EngineError::Other(format!("no implicit measure `{measure}`: Show Implicit Measures is off")));
        }
        if let Some(index) = model.measure_index(measure) {
            let value =
                evaluator.evaluate_measure(&model.measures[index].name, Default::default()).map_err(|error| EngineError::Other(error.to_string()))?;
            let format = model.measures[index].format.clone();
            return Ok(json!({
                "value": value_json(&value),
                "display": display_scalar(&value, format.as_deref()),
                "format": format,
            }));
        }
        if s.dax_view.show_implicit_measures {
            let matches: Vec<_> =
                implicit_measure_list(model, &s.dax_metadata).into_iter().filter(|entry| entry.name.eq_ignore_ascii_case(measure)).collect();
            if selector.is_some() {
                return Err(EngineError::Other(format!("no implicit measure `{measure}` for that table and column")));
            }
            let implicit = if matches.len() == 1 {
                matches.into_iter().next()
            } else if !matches.is_empty() {
                return Err(EngineError::Other(format!("ambiguous implicit measure `{measure}`; pass its table and column")));
            } else {
                None
            };
            if let Some(implicit) = implicit {
                return implicit_result(model, &evaluator, &implicit);
            }
        }
        return Err(EngineError::Other(format!("unknown measure `{measure}`")));
    }
    let formula =
        p.get("formula").and_then(Json::as_str).ok_or_else(|| EngineError::Other("dataModel.evaluate needs `formula` or `measure`".into()))?;
    let expr = parse_expression(formula).map_err(|error| EngineError::Other(error.to_string()))?;
    let bound = Binder::new(model).bind_expression(&expr).map_err(|error| EngineError::Other(error.to_string()))?;
    if p.get("table").and_then(Json::as_bool).unwrap_or(false) {
        let table = evaluator.evaluate_table(&bound).map_err(|error| EngineError::Other(error.to_string()))?;
        return Ok(table_json(&table));
    }
    let value = evaluator.evaluate(&bound).map_err(|error| EngineError::Other(error.to_string()))?;
    Ok(json!({"value": value_json(&value), "display": display_scalar(&value, None)}))
}

/// The `rows` / `columns` field list of `dataModel.pivot`: an array of `Table[Column]` strings.
/// `None` for an absent or `null` key. A non-string entry is a type error, so a mixed array can
/// never pivot on a shorter field list than the caller asked for.
fn pivot_field_list(p: &Json, cmd: &str, key: &str) -> Result<Option<Vec<String>>> {
    match p.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                item.as_str().map(str::to_string).ok_or_else(|| bad(cmd, format!("`{key}[{index}]` must be a `Table[Column]` string")))
            })
            .collect::<Result<Vec<String>>>()
            .map(Some),
        Some(_) => Err(bad(cmd, format!("`{key}` must be an array of `Table[Column]` strings"))),
    }
}

fn pivot_cmd(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.pivot";
    let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
    let measure = p.get("measure").and_then(Json::as_str).ok_or_else(|| bad(CMD, "dataModel.pivot needs `measure`"))?;
    let rows = pivot_field_list(p, CMD, "rows")?.ok_or_else(|| bad(CMD, "dataModel.pivot needs `rows`"))?;
    let fields = pivot_fields(model, &rows).map_err(|error| EngineError::Other(error.to_string()))?;
    let columns = pivot_field_list(p, CMD, "columns")?.unwrap_or_default();
    let column_fields = pivot_fields(model, &columns).map_err(|error| EngineError::Other(error.to_string()))?;
    let table = pivot_cross(model, measure, &fields, &column_fields).map_err(|error| EngineError::Other(error.to_string()))?;
    let mut out = table_json(&table);
    // The measure's format is applied to a parallel grid, so the numeric `rows` stay exact for
    // agents while the window and a reader of `display_rows` see what Excel would paint.
    if let Some(index) = model.measure_index(measure) {
        let format = model.measures[index].format.clone();
        // Row keys come first (the row fields); the measure format applies only to the measure
        // value cells after them, so a group key such as `2024` stays `2024`.
        let key_cells = fields.len();
        let display: Vec<Json> = table
            .rows
            .iter()
            .map(|row| {
                Json::Array(
                    row.iter()
                        .enumerate()
                        .map(|(column, value)| {
                            let text = if column < key_cells { scalar_text(value) } else { display_scalar(value, format.as_deref()) };
                            Json::String(text)
                        })
                        .collect(),
                )
            })
            .collect();
        if let Some(object) = out.as_object_mut() {
            object.insert("format".into(), format.map(Json::String).unwrap_or(Json::Null));
            object.insert("display_rows".into(), Json::Array(display));
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- model editing

/// Every editing command takes the current model, applies the edit to a copy, revalidates it
/// (which re-parses every measure formula) and only then stores it. A rejected edit — a duplicate
/// name, an unknown table, an unparsable formula — therefore leaves the model exactly as it was.
fn commit(s: &mut Session, cmd: &str, model: DataModel) -> Result<Json> {
    store_model(s, cmd, model)?;
    status(s, &Json::Null)
}

/// [`commit`] without the status reply, for a command that also stores metadata and builds the
/// status after both are in place.
fn store_model(s: &mut Session, cmd: &str, mut model: DataModel) -> Result<()> {
    model.parse_formulas().map_err(|error| bad(cmd, error.to_string()))?;
    s.dax_model = Some(model);
    bump_model_revision(s);
    Ok(())
}

/// Counts every change to the model document (rows, formulas and metadata) so a caller can pass
/// `dataModel.status`'s `revision` back as an edit precondition. View-state changes do not bump
/// it: sorting or filtering changes the window, not the model's data.
fn bump_model_revision(s: &mut Session) {
    s.dax_revision = s.dax_revision.wrapping_add(1);
}

/// The stale-draft refusal shared by model edits selected from the window's cached status.
const STALE_SELECTION: &str = "the data model changed since this selection was made; refresh the Data Model";

/// Checks an optional `revision` edit precondition against the current model revision.
fn require_current_revision(s: &Session, p: &Json, cmd: &str, stale: &str) -> Result<()> {
    if let Some(value) = p.get("revision").filter(|value| !value.is_null()) {
        let expected = value.as_u64().ok_or_else(|| bad(cmd, "`revision` must be the model revision from `dataModel.status`"))?;
        if expected != s.dax_revision {
            return Err(bad(cmd, stale));
        }
    }
    Ok(())
}

/// A copy of the loaded model, or the "no model" error for a caller that skipped the enabled check.
fn edit_model(s: &Session, cmd: &str) -> Result<DataModel> {
    s.dax_model.clone().ok_or_else(|| bad(cmd, "no data model loaded"))
}

/// Rejects an edit whose formulas parse but cannot bind. `Evaluator::new` binds every stored
/// Every stored measure is bound before evaluation, but a model that already has broken measures
/// must still allow one of them to be repaired.
fn unbindable_measures(model: &DataModel) -> BTreeSet<String> {
    let binder = Binder::new(model);
    let mut broken: BTreeSet<String> = model
        .measures
        .iter()
        .filter(|measure| measure.expr.as_ref().is_none_or(|expr| binder.bind_expression(expr).is_err()))
        .map(|measure| measure.name.to_ascii_lowercase())
        .collect();
    let graph: BTreeMap<String, BTreeSet<String>> =
        model.measures.iter().filter_map(|measure| binder.bind_measure(&measure.name).ok().map(|bound| (bound.name, bound.dependencies))).collect();
    for member in cycle_members(&graph) {
        broken.insert(format!("*cycle:{}*", member.to_ascii_lowercase()));
    }
    broken
}

/// The measures that can reach themselves through the dependency graph.
fn cycle_members(graph: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<String> {
    // Kosaraju's algorithm: a finish order, then the components of the reversed graph. Every
    // measure is visited once, so a long chain costs one traversal instead of one per measure.
    let mut visited: BTreeSet<&str> = BTreeSet::new();
    let mut order: Vec<&str> = Vec::new();
    for start in graph.keys() {
        if visited.contains(start.as_str()) {
            continue;
        }
        visited.insert(start.as_str());
        let mut stack: Vec<(&str, Vec<&str>)> =
            vec![(start.as_str(), graph.get(start).map(|edges| edges.iter().map(String::as_str).collect()).unwrap_or_default())];
        while let Some((node, mut rest)) = stack.pop() {
            if let Some(next) = rest.pop() {
                stack.push((node, rest));
                if visited.insert(next) {
                    let children: Vec<&str> = graph.get(next).map(|edges| edges.iter().map(String::as_str).collect()).unwrap_or_default();
                    stack.push((next, children));
                }
            } else {
                order.push(node);
            }
        }
    }
    let mut reverse: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (node, edges) in graph {
        reverse.entry(node.as_str()).or_default();
        for edge in edges {
            reverse.entry(edge.as_str()).or_default().push(node.as_str());
        }
    }
    let mut assigned: BTreeSet<&str> = BTreeSet::new();
    let mut members: BTreeSet<String> = BTreeSet::new();
    for start in order.iter().rev() {
        if assigned.contains(*start) {
            continue;
        }
        let mut component: Vec<&str> = Vec::new();
        let mut stack = vec![*start];
        assigned.insert(*start);
        while let Some(node) = stack.pop() {
            component.push(node);
            if let Some(parents) = reverse.get(node) {
                for parent in parents {
                    if assigned.insert(parent) {
                        stack.push(parent);
                    }
                }
            }
        }
        let self_loop = component.len() == 1 && graph.get(component[0]).is_some_and(|edges| edges.contains(component[0]));
        if component.len() > 1 || self_loop {
            members.extend(component.into_iter().map(str::to_string));
        }
    }
    members
}

/// Rejects an edit that introduces a broken formula, but allows repairing one broken measure in a
/// model that already has others: the pre-existing failures stay exactly as they were.
fn validate_evaluable(before: &BTreeSet<String>, after: &DataModel, cmd: &str, name: &str, formula_changed: bool) -> Result<()> {
    let broken = unbindable_measures(after);
    let edited = name.to_ascii_lowercase();
    let cycle_marker = format!("*cycle:{edited}*");
    let edited_broken = formula_changed && (broken.contains(&edited) || broken.contains(&cycle_marker));
    if broken.is_subset(before) && !edited_broken {
        return Ok(());
    }
    let added = if edited_broken {
        if broken.contains(&edited) { edited } else { cycle_marker }
    } else {
        broken.difference(before).next().map_or("model", String::as_str).to_string()
    };
    if added.starts_with("*cycle:") {
        Err(bad(cmd, format!("measure `{name}` would make the model unevaluable: its measures would depend on each other in a cycle")))
    } else {
        Err(bad(cmd, format!("measure `{name}` would make the model unevaluable: `{added}` does not bind")))
    }
}

/// A required, non-blank text parameter. Surrounding whitespace is preserved so model names
/// such as `" Total "` remain distinct and Find queries can include trailing spaces.
fn required_str<'a>(p: &'a Json, cmd: &str, key: &str) -> Result<&'a str> {
    str_param(p, key).filter(|value| !value.trim().is_empty()).ok_or_else(|| bad(cmd, format!("`{key}` is required")))
}

/// An optional string parameter; absent and JSON `null` both mean "none".
fn optional_string(p: &Json, key: &str) -> Option<String> {
    p.get(key).and_then(Json::as_str).map(str::to_string)
}

/// The `format` parameter of `dataModel.addMeasure` / `dataModel.updateMeasure`: a format code, or
/// JSON `null` for none. A non-string value is a type error, exactly as `dataModel.setFormat`
/// treats it, so a stray number can never silently clear or skip a measure's format.
fn measure_format(p: &Json, cmd: &str) -> Result<Option<String>> {
    match p.get("format") {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(text)) => {
            if text.trim().is_empty() {
                return Ok(None);
            }
            if text.chars().count() > MAX_FORMAT_LEN {
                return Err(bad(cmd, format!("a format code holds at most {MAX_FORMAT_LEN} characters")));
            }
            Ok(Some(text.to_string()))
        }
        Some(_) => Err(bad(cmd, "`format` must be a format code or null")),
    }
}

/// The model's own spelling of a table name (names match case-insensitively).
fn known_table(model: &DataModel, cmd: &str, table: &str) -> Result<String> {
    let index = model.table_index(table).ok_or_else(|| bad(cmd, format!("unknown table `{table}`")))?;
    Ok(model.tables[index].name.clone())
}

/// The model's own spelling of a column, rejecting an unknown table or column.
fn known_column(model: &DataModel, cmd: &str, table: &str, column: &str) -> Result<String> {
    let table_index = model.table_index(table).ok_or_else(|| bad(cmd, format!("unknown table `{table}`")))?;
    let name = &model.tables[table_index].name;
    let column_index = model.column_index(table_index, column).ok_or_else(|| bad(cmd, format!("unknown column `{column}` in table `{name}`")))?;
    Ok(model.tables[table_index].columns[column_index].name.clone())
}

fn measure_or_error(model: &DataModel, cmd: &str, name: &str) -> Result<usize> {
    model.measure_index(name).ok_or_else(|| bad(cmd, format!("unknown measure `{name}`")))
}

/// Measures that reference `target` from their formulas. Renaming or deleting the target would
/// leave those references pointing at an unknown name (which the binder would otherwise read as
/// an unqualified column), so edits must be rejected while dependents exist.
fn dependents(model: &DataModel, cmd: &str, target: &str) -> Result<BTreeSet<String>> {
    let binder = Binder::new(model);
    let mut found = BTreeSet::new();
    for measure in &model.measures {
        if measure.name.eq_ignore_ascii_case(target) {
            continue;
        }
        match binder.bind_measure(&measure.name) {
            Ok(bound) => {
                if bound.dependencies.iter().any(|dependency| dependency.eq_ignore_ascii_case(target)) {
                    found.insert(measure.name.clone());
                }
            }
            Err(_) => {
                // A broken formula can still contain `[Target]` after the error point. Scan the
                // parsed AST so a rename/delete cannot leave a dangling reference behind, while
                // an unrelated broken measure does not block the edit.
                if measure.expr.as_ref().is_some_and(|expr| references_measure(expr, target, model)) {
                    found.insert(measure.name.clone());
                }
            }
        }
    }
    let _ = cmd;
    Ok(found)
}

/// Whether a parsed expression contains a reference to measure `name` under the binder's
/// resolution rules: an unqualified `[name]` (a measure wins over a row-context column), or a
/// table-qualified `Table[name]` when that table has no same-named column and the measure is
/// homed on it. Used when a formula cannot bind, so a broken formula that still names the
/// measure blocks a rename or delete while an unrelated broken formula does not.
fn references_measure(expr: &Expr, name: &str, model: &DataModel) -> bool {
    fn walk(expr: &Expr, name: &str, model: &DataModel, vars: &[String]) -> bool {
        match &expr.kind {
            ExprKind::Name(reference) => {
                if !reference.name.text.eq_ignore_ascii_case(name) {
                    return false;
                }
                if let Some(table) = &reference.table {
                    let Some(table_index) = model.table_index(&table.text) else { return false };
                    if model.column_index(table_index, &reference.name.text).is_some() {
                        return false;
                    }
                    return model
                        .measure_index(&reference.name.text)
                        .is_some_and(|index| model.measures[index].table.as_deref().and_then(|home| model.table_index(home)) == Some(table_index));
                }
                if reference.name.style == gridcraft_dax::NameStyle::Bracketed {
                    return model.measure_index(&reference.name.text).is_some();
                }
                // Bare names resolve to variables first, then tables, then measures (binder order).
                if vars.iter().any(|var| var.eq_ignore_ascii_case(&reference.name.text)) {
                    return false;
                }
                if model.table_index(&reference.name.text).is_some() {
                    return false;
                }
                model.measure_index(&reference.name.text).is_some()
            }
            ExprKind::Call(call) => {
                // Keyword slots accept bare names (`DATATABLE` types, `CONVERT` types, `DATEDIFF`
                // intervals and the order/enum words) even when a measure shares the spelling;
                // the binder and this scan use one classifier so they cannot drift apart.
                let function = call.name.text.to_ascii_uppercase();
                call.args.iter().enumerate().any(|(index, arg)| {
                    let bare = match &arg.kind {
                        ExprKind::Name(reference)
                            if reference.table.is_none() && reference.name.style == gridcraft_dax::NameStyle::Bare =>
                        {
                            Some(reference.name.text.as_str())
                        }
                        _ => None,
                    };
                    let keyword = bare.is_some_and(|word| match keyword_slot(&function, index, call.args.len()) {
                        Some(KeywordSlot::AnyBare) => true,
                        Some(KeywordSlot::Words(allowed)) => allowed.iter().any(|candidate| word.eq_ignore_ascii_case(candidate)),
                        None => false,
                    });
                    !keyword && walk(arg, name, model, vars)
                })
            }
            ExprKind::Unary { expr, .. } => walk(expr, name, model, vars),
            ExprKind::Binary { left, right, .. } => walk(left, name, model, vars) || walk(right, name, model, vars),
            ExprKind::Table(items) | ExprKind::Tuple(items) => items.iter().any(|item| walk(item, name, model, vars)),
            ExprKind::VarReturn { vars: declarations, body } => {
                let mut scope = vars.to_vec();
                for declaration in declarations {
                    if walk(&declaration.expr, name, model, &scope) {
                        return true;
                    }
                    scope.push(declaration.name.text.clone());
                }
                walk(body, name, model, &scope)
            }
            ExprKind::Literal(_) => false,
        }
    }
    walk(expr, name, model, &[])
}

fn dangling_reference_error(cmd: &str, action: &str, target: &str, dependent: &BTreeSet<String>) -> EngineError {
    let names: Vec<&str> = dependent.iter().map(String::as_str).collect();
    bad(cmd, format!("cannot {action} measure `{target}`: referenced by {}", names.join(", ")))
}

/// Relationship identity: the four endpoint names, compared the way the model compares names.
fn same_ends(r: &Relationship, from_table: &str, from_column: &str, to_table: &str, to_column: &str) -> bool {
    r.from_table.eq_ignore_ascii_case(from_table)
        && r.from_column.eq_ignore_ascii_case(from_column)
        && r.to_table.eq_ignore_ascii_case(to_table)
        && r.to_column.eq_ignore_ascii_case(to_column)
}

fn add_measure(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.addMeasure";
    let name = required_str(p, CMD, "name")?;
    let formula = required_str(p, CMD, "formula")?.trim();
    let mut model = edit_model(s, CMD)?;
    require_current_revision(s, p, CMD, "the data model changed while this dialog was open; reopen Add Measure")?;
    if model.measure_index(name).is_some() {
        return Err(bad(CMD, format!("a measure named `{name}` already exists")));
    }
    let table = match str_param(p, "table") {
        Some(table) => Some(known_table(&model, CMD, table)?),
        None => None,
    };
    let expr = parse_expression(formula).map_err(|error| bad(CMD, format!("measure `{name}`: {error}")))?;
    reject_table_formula(&model, CMD, name, &expr)?;
    let before = unbindable_measures(&model);
    model.measures.push(Measure { name: name.to_string(), formula: formula.to_string(), table, format: measure_format(p, CMD)?, expr: Some(expr) });
    validate_evaluable(&before, &model, CMD, name, true)?;
    commit(s, CMD, model)
}

fn update_measure(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.updateMeasure";
    let name = required_str(p, CMD, "name")?;
    let mut model = edit_model(s, CMD)?;
    require_current_revision(s, p, CMD, "the data model changed while this draft was open; reopen Update Measure")?;
    let before = unbindable_measures(&model);
    let index = measure_or_error(&model, CMD, name)?;
    let old_name = model.measures[index].name.clone();
    if p.get("new_name").is_some() {
        let new_name = required_str(p, CMD, "new_name")?;
        if model.measure_index(new_name).is_some_and(|other| other != index) {
            return Err(bad(CMD, format!("a measure named `{new_name}` already exists")));
        }
        if !new_name.eq_ignore_ascii_case(&old_name) {
            let dependent = dependents(&model, CMD, &old_name)?;
            if !dependent.is_empty() {
                return Err(dangling_reference_error(CMD, "rename", &old_name, &dependent));
            }
        }
        model.measures[index].name = new_name.to_string();
    }
    let formula_changed = p.get("formula").is_some();
    if formula_changed {
        let formula = required_str(p, CMD, "formula")?.trim();
        let expr = parse_expression(formula).map_err(|error| bad(CMD, format!("measure `{}`: {error}", model.measures[index].name)))?;
        reject_table_formula(&model, CMD, &model.measures[index].name, &expr)?;
        model.measures[index].formula = formula.to_string();
        model.measures[index].expr = Some(expr);
    }
    validate_evaluable(&before, &model, CMD, &model.measures[index].name, formula_changed)?;
    if p.get("format").is_some() {
        model.measures[index].format = measure_format(p, CMD)?;
    }
    commit(s, CMD, model)
}

fn delete_measure(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.deleteMeasure";
    let name = required_str(p, CMD, "name")?;
    let mut model = edit_model(s, CMD)?;
    require_current_revision(s, p, CMD, "the data model changed since this measure was listed; refresh the Data Model")?;
    let index = measure_or_error(&model, CMD, name)?;
    let dependent = dependents(&model, CMD, name)?;
    if !dependent.is_empty() {
        return Err(dangling_reference_error(CMD, "delete", name, &dependent));
    }
    model.measures.remove(index);
    commit(s, CMD, model)
}

fn add_relationship(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.addRelationship";
    let from_table = required_str(p, CMD, "from_table")?;
    let from_column = required_str(p, CMD, "from_column")?;
    let to_table = required_str(p, CMD, "to_table")?;
    let to_column = required_str(p, CMD, "to_column")?;
    let mut model = edit_model(s, CMD)?;
    require_current_revision(s, p, CMD, STALE_SELECTION)?;
    let from_table = known_table(&model, CMD, from_table)?;
    let from_column = known_column(&model, CMD, &from_table, from_column)?;
    let to_table = known_table(&model, CMD, to_table)?;
    let to_column = known_column(&model, CMD, &to_table, to_column)?;
    if model.relationships.iter().any(|existing| same_ends(existing, &from_table, &from_column, &to_table, &to_column)) {
        return Err(bad(CMD, format!("a relationship from {from_table}[{from_column}] to {to_table}[{to_column}] already exists")));
    }
    model.relationships.push(Relationship {
        from_table,
        from_column,
        to_table,
        to_column,
        bidirectional: bool_param(p, "bidirectional").unwrap_or(false),
        inactive: bool_param(p, "inactive").unwrap_or(false),
    });
    commit(s, CMD, model)
}

fn delete_relationship(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.deleteRelationship";
    let from_table = required_str(p, CMD, "from_table")?;
    let from_column = required_str(p, CMD, "from_column")?;
    let to_table = required_str(p, CMD, "to_table")?;
    let to_column = required_str(p, CMD, "to_column")?;
    let mut model = edit_model(s, CMD)?;
    require_current_revision(s, p, CMD, STALE_SELECTION)?;
    let index = model
        .relationships
        .iter()
        .position(|existing| same_ends(existing, from_table, from_column, to_table, to_column))
        .ok_or_else(|| bad(CMD, format!("no relationship from {from_table}[{from_column}] to {to_table}[{to_column}]")))?;
    model.relationships.remove(index);
    store_model(s, CMD, model)?;
    // A related sort that used the deleted relationship no longer has a key to follow; drop it
    // instead of silently ordering by an unrelated fallback. Ordinary column sorts stay.
    if let Some(model) = s.dax_model.as_ref() {
        drop_stale_related_sorts(&mut s.dax_view, model);
    }
    status(s, &Json::Null)
}

/// Drops related-column sorts whose relationship is no longer in the model.
fn drop_stale_related_sorts(view: &mut ModelView, model: &DataModel) {
    for (table_key, state) in view.tables.iter_mut() {
        let Some(sort) = state.sort.as_ref() else { continue };
        let (Some(by_table), Some(by_column)) = (sort.by_table.as_deref(), sort.by_column.as_deref()) else { continue };
        // The sort's key column must still join the related table (in either direction), and the
        // related sort column must still exist there. The relationship's own related column is
        // its join key, not `by_column`: requiring them to match would clear the sort whenever
        // any unrelated relationship was deleted.
        let valid = (|| {
            let table = model.table_index(table_key)?;
            let key_index = model.column_index(table, &sort.column)?;
            let by_index = model.table_index(by_table)?;
            model.column_index(by_index, by_column)?;
            related_key_column(model, table, key_index, by_index, sort.by_key.as_deref())
        })()
        .is_some();
        if !valid {
            state.sort = None;
        }
    }
}

// ---------------------------------------------------------------- Data View (session view state)

/// `dataModel.view`: one table as the Data View shows it — hidden columns applied, the table's
/// filters kept and its sort applied — plus the text the grid paints, the original row numbers and
/// the view settings in force. View state only: the model is untouched.
fn view(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.view";
    let table = required_str(p, CMD, "table")?;
    let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
    let name = known_table(model, CMD, table)?;
    let show_hidden = bool_param(p, "show_hidden").unwrap_or(s.dax_view.show_hidden);
    view_json(model, &s.dax_view, &s.dax_metadata, &name, show_hidden, p.get("row").and_then(Json::as_u64))
}

/// Builds the Data View table. Filters are applied per column (a row shows when every filter
/// keeps it), then the sort orders what is left, then the size cap applies, so the order the cap
/// sees is the final one.
fn view_json(model: &DataModel, view: &ModelView, metadata: &ModelMetadata, table: &str, show_hidden: bool, anchor: Option<u64>) -> Result<Json> {
    let index = model.table_index(table).ok_or_else(|| EngineError::Other(format!("unknown table `{table}`")))?;
    let model_table = &model.tables[index];
    let state = view.tables.get(&model_table.name.to_ascii_lowercase());
    let hidden_flags: Vec<bool> =
        model_table.columns.iter().map(|column| metadata.column(&model_table.name, &column.name).is_some_and(|metadata| metadata.hidden)).collect();
    let shown: Vec<usize> = (0..model_table.columns.len()).filter(|index| show_hidden || !hidden_flags[*index]).collect();
    let hidden: Vec<String> =
        model_table.columns.iter().zip(&hidden_flags).filter(|(_, hidden)| **hidden).map(|(column, _)| column.name.clone()).collect();
    let filters = state.map(|state| state.filters.as_slice()).unwrap_or(&[]);
    let active: Vec<(usize, BTreeSet<&str>)> = filters
        .iter()
        .filter_map(|filter| {
            let column = model.column_index(index, &filter.column)?;
            Some((column, filter.values.iter().map(String::as_str).collect()))
        })
        .collect();
    let rows = &model_table.rows;
    // Filter candidates come from every model row, not just the page the grid paints, so a value
    // beyond the page (or hidden by another active filter) is still offered by the header menu.
    let filter_values: BTreeMap<&str, Vec<String>> = shown
        .iter()
        .map(|&column| {
            let mut values = BTreeSet::new();
            for row in 0..rows.len() {
                values.insert(scalar_text(&cell(rows, row, column)));
                if values.len() >= MAX_FILTER_VALUES {
                    break;
                }
            }
            (model_table.columns[column].name.as_str(), values.into_iter().collect())
        })
        .collect();
    let mut order: Vec<usize> = (0..rows.len())
        .filter(|row| active.iter().all(|(column, values)| values.contains(scalar_text(&cell(rows, *row, *column)).as_str())))
        .collect();
    let sort = state.and_then(|state| state.sort.as_ref());
    if let Some(sort) = sort
        && let Some(column) = model.column_index(index, &sort.column)
    {
        let related: Option<BTreeMap<ScalarKey, ScalarKey>> = match (&sort.by_table, &sort.by_column) {
            (Some(by_table), Some(by_column)) => related_sort_map(model, index, column, by_table, by_column, sort.by_key.as_deref()),
            _ => None,
        };
        let key_of = |row: usize| -> Option<ScalarKey> {
            let key = rows.get(row).map(|_| ScalarKey::from(&cell(rows, row, column)));
            match &related {
                None => key,
                Some(map) => key.map(|key| map.get(&key.relationship()).cloned().unwrap_or_else(|| ScalarKey::from(&Scalar::Blank))),
            }
        };
        order.sort_by(|left, right| {
            let ordering = match (key_of(*left), key_of(*right)) {
                (Some(left), Some(right)) => left.sort_cmp(&right),
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Less,
                (Some(_), None) => Ordering::Greater,
            };
            if sort.descending { ordering.reverse() } else { ordering }
        });
    }
    let mut skipped_leading = false;
    if let Some(target) = anchor
        && let Some(position) = order.iter().position(|&row| row as u64 == target)
    {
        let start = position.saturating_sub(GRID_PAGE_ROWS - 1);
        skipped_leading = start > 0;
        order.drain(..start);
    }
    let total_rows = rows.len();
    let truncated = skipped_leading || order.len() > MAX_VIEW_ROWS;
    order.truncate(MAX_VIEW_ROWS);
    let mut values = Vec::with_capacity(order.len());
    let mut texts = Vec::with_capacity(order.len());
    let mut row_numbers = Vec::with_capacity(order.len());
    for row in &order {
        let mut row_values = Vec::with_capacity(shown.len());
        let mut row_texts = Vec::with_capacity(shown.len());
        for column in &shown {
            let value = cell(rows, *row, *column);
            row_texts.push(Json::String(scalar_text(&value)));
            row_values.push(value_json(&value));
        }
        values.push(Json::Array(row_values));
        texts.push(Json::Array(row_texts));
        row_numbers.push(json!(row));
    }
    Ok(json!({
        "table": model_table.name,
        "columns": shown.iter().map(|index| model_table.columns[*index].name.clone()).collect::<Vec<_>>(),
        "column_indexes": shown,
        "rows": values,
        "text_rows": texts,
        "row_numbers": row_numbers,
        "hidden": hidden,
        "sort": sort_json(sort),
        "filters": filters_json(filters),
        "filter_values": filter_values,
        "total_rows": total_rows,
        "visible_rows": order.len(),
        "truncated": truncated,
        "view_state": true,
    }))
}

/// A sort key map for a sort that follows a relationship: each of the sorted table's key values
/// maps to the related table's sort-key value. `None` when the relationship or column is gone.
fn related_sort_map(
    model: &DataModel,
    table: usize,
    key_column: usize,
    by_table: &str,
    by_column: &str,
    by_key_column: Option<&str>,
) -> Option<BTreeMap<ScalarKey, ScalarKey>> {
    let by_index = model.table_index(by_table)?;
    let by_column = model.column_index(by_index, by_column)?;
    let by_key = related_key_column(model, table, key_column, by_index, by_key_column)?;
    let mut map = BTreeMap::new();
    let rows = &model.tables[by_index].rows;
    for row_index in 0..rows.len() {
        // A missing trailing cell is BLANK, as storage and evaluation read it, so the join key of
        // such a row is BLANK rather than no row at all.
        let key = cell(rows, row_index, by_key);
        // Relationship joins refuse NaN keys, so a NaN related key is an unmatched BLANK key here.
        if matches!(&key, Scalar::Decimal(value) | Scalar::DateTime(value) if value.is_nan()) {
            continue;
        }
        let value = cell(rows, row_index, by_column);
        // RELATED returns the first matching row, so keep the first sort key for a repeated key.
        map.entry(ScalarKey::from(&key).relationship()).or_insert_with(|| ScalarKey::from(&value));
    }
    Some(map)
}

/// The column of `by_table` that joins it to `table`'s `key_column`, from the first relationship
/// that connects the two on that column.
fn related_key_column(model: &DataModel, table: usize, key_column: usize, by_index: usize, by_key: Option<&str>) -> Option<usize> {
    let wanted = match by_key {
        Some(name) => Some(model.column_index(by_index, name)?),
        None => None,
    };
    for relationship in &model.relationships {
        let Some(from) = model.table_index(&relationship.from_table) else { continue };
        let Some(to) = model.table_index(&relationship.to_table) else { continue };
        let Some(from_column) = model.column_index(from, &relationship.from_column) else { continue };
        let Some(to_column) = model.column_index(to, &relationship.to_column) else { continue };
        if from == table && to == by_index && from_column == key_column && wanted.is_none_or(|wanted| to_column == wanted) {
            return Some(to_column);
        }
        if to == table && from == by_index && to_column == key_column && wanted.is_none_or(|wanted| from_column == wanted) {
            return Some(from_column);
        }
    }
    None
}

/// `dataModel.find`: case-insensitive (or case-sensitive) text search over model rows, scoped to
/// one table and/or one column. Hidden columns are searched too: `find` looks at the model.
fn find(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.find";
    let query = required_str(p, CMD, "query")?;
    let case = bool_param(p, "case").unwrap_or(false);
    let needle = if case { query.to_string() } else { query.to_lowercase() };
    let table_scope = optional_string(p, "table").filter(|name| !name.trim().is_empty());
    let column_scope = optional_string(p, "column").filter(|name| !name.trim().is_empty());
    if column_scope.is_some() && table_scope.is_none() {
        return Err(bad(CMD, "`column` needs `table`"));
    }
    let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
    let table_scope = match &table_scope {
        Some(name) => Some(known_table(model, CMD, name)?),
        None => None,
    };
    let column_scope = match (&table_scope, &column_scope) {
        (Some(table), Some(column)) => Some(known_column(model, CMD, table, column)?),
        _ => None,
    };
    let mut matches = Vec::new();
    let mut truncated = false;
    'tables: for table in &model.tables {
        if table_scope.as_deref().is_some_and(|name| !table.name.eq_ignore_ascii_case(name)) {
            continue;
        }
        for (column_index, column) in table.columns.iter().enumerate() {
            if column_scope.as_deref().is_some_and(|name| !column.name.eq_ignore_ascii_case(name)) {
                continue;
            }
            for (row, values) in table.rows.iter().enumerate() {
                let text = scalar_text(&values.get(column_index).cloned().unwrap_or(Scalar::Blank));
                let haystack = if case { text.clone() } else { text.to_lowercase() };
                if !haystack.contains(&needle) {
                    continue;
                }
                if matches.len() == MAX_FIND_MATCHES {
                    truncated = true;
                    break 'tables;
                }
                matches.push(json!({"table": table.name, "column": column.name, "row": row, "value": text}));
            }
        }
    }
    Ok(json!({"query": query, "matches": matches, "truncated": truncated}))
}

/// The view settings in force for one table: the small reply of a view-state command. It is
/// session view state, not model data, so the reply says so.
fn view_state_json(view: &ModelView, table: &str) -> Json {
    let state = view.tables.get(&table.to_ascii_lowercase());
    json!({
        "table": table,
        "sort": sort_json(state.and_then(|state| state.sort.as_ref())),
        "filters": filters_json(state.map(|state| state.filters.as_slice()).unwrap_or(&[])),
        "view_state": true,
    })
}

fn sort_table(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.sortTable";
    let table_name = required_str(p, CMD, "table")?;
    let column_name = required_str(p, CMD, "column")?;
    let descending = bool_param(p, "descending").unwrap_or(false);
    let (table, column) = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        let table = known_table(model, CMD, table_name)?;
        let column = known_column(model, CMD, &table, column_name)?;
        (table, column)
    };
    s.dax_view.tables.entry(table.to_ascii_lowercase()).or_default().sort =
        Some(TableSort { column, by_table: None, by_column: None, by_key: None, descending });
    Ok(view_state_json(&s.dax_view, &table))
}

fn clear_sort(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.clearSort";
    let table = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        known_table(model, CMD, required_str(p, CMD, "table")?)?
    };
    if let Some(state) = s.dax_view.tables.get_mut(&table.to_ascii_lowercase()) {
        state.sort = None;
    }
    Ok(view_state_json(&s.dax_view, &table))
}

fn set_filter(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setFilter";
    let values = filter_values(p, CMD)?;
    let table_name = required_str(p, CMD, "table")?;
    let column_name = required_str(p, CMD, "column")?;
    let (table, column) = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        let table = known_table(model, CMD, table_name)?;
        let column = known_column(model, CMD, &table, column_name)?;
        (table, column)
    };
    let state = s.dax_view.tables.entry(table.to_ascii_lowercase()).or_default();
    state.filters.retain(|filter| !filter.column.eq_ignore_ascii_case(&column));
    if !values.is_empty() {
        state.filters.push(ColumnFilter { column, values });
    }
    Ok(view_state_json(&s.dax_view, &table))
}

fn clear_filters(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.clearFilters";
    let table = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        known_table(model, CMD, required_str(p, CMD, "table")?)?
    };
    if let Some(state) = s.dax_view.tables.get_mut(&table.to_ascii_lowercase()) {
        state.filters.clear();
    }
    Ok(view_state_json(&s.dax_view, &table))
}

/// The `values` parameter of `dataModel.setFilter`: an array of strings, or null/absent for "clear
/// this column's filter".
fn filter_values(p: &Json, cmd: &str) -> Result<Vec<String>> {
    match p.get("values") {
        None | Some(Json::Null) => Ok(Vec::new()),
        Some(Json::Array(items)) if items.len() <= MAX_FILTER_VALUES => {
            items.iter().map(|value| value.as_str().map(str::to_string).ok_or_else(|| bad(cmd, "`values` must be an array of strings"))).collect()
        }
        Some(Json::Array(_)) => Err(bad(cmd, format!("`values` keeps at most {MAX_FILTER_VALUES} values"))),
        Some(_) => Err(bad(cmd, "`values` must be an array of strings or null")),
    }
}

/// `dataModel.sortByColumn`: order a table by a column of a related table, through the
/// relationship that joins them (Power Pivot's "Sort by Column", across the model).
fn sort_by_column(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.sortByColumn";
    let table_name = required_str(p, CMD, "table")?;
    let by_table_name = required_str(p, CMD, "by_table")?;
    let by_column_name = required_str(p, CMD, "by_column")?;
    let descending = bool_param(p, "descending").unwrap_or(false);
    let key_name = optional_string(p, "column").filter(|name| !name.trim().is_empty());
    let (table, by_table, by_column, key_column, key_by_column) = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        let table = known_table(model, CMD, table_name)?;
        let by_table = known_table(model, CMD, by_table_name)?;
        let by_column = known_column(model, CMD, &by_table, by_column_name)?;
        if table.eq_ignore_ascii_case(&by_table) {
            return Err(bad(CMD, "sort a table by a related table's column, not by its own"));
        }
        let table_index = model.table_index(&table).ok_or_else(|| bad(CMD, format!("unknown table `{table}`")))?;
        let by_index = model.table_index(&by_table).ok_or_else(|| bad(CMD, format!("unknown table `{by_table}`")))?;
        let candidates = relationship_candidates(model, table_index, by_index);
        if candidates.is_empty() {
            return Err(bad(CMD, format!("no relationship connects `{table}` and `{by_table}`")));
        }
        let chosen = match &key_name {
            Some(name) => {
                let column = known_column(model, CMD, &table, name)?;
                let index = model.column_index(table_index, &column).ok_or_else(|| bad(CMD, format!("unknown column `{column}`")))?;
                let matching: Vec<_> = candidates.iter().copied().filter(|(table_column, _)| *table_column == index).collect();
                match matching.as_slice() {
                    [chosen] => *chosen,
                    [] => return Err(bad(CMD, format!("no relationship joins `{table}` and `{by_table}` on `{column}`"))),
                    _ => return Err(bad(CMD, format!("more than one relationship joins `{table}` and `{by_table}` on `{column}`"))),
                }
            }
            None => candidates.first().copied().ok_or_else(|| bad(CMD, "no relationship to sort by"))?,
        };
        if key_name.is_none() && candidates.len() > 1 {
            return Err(bad(CMD, format!("more than one relationship connects `{table}` and `{by_table}`; pass `column` to choose the key column")));
        }
        let key_column =
            model.tables[table_index].columns.get(chosen.0).map(|column| column.name.clone()).ok_or_else(|| bad(CMD, "no key column"))?;
        let key_by_column =
            model.tables[by_index].columns.get(chosen.1).map(|column| column.name.clone()).ok_or_else(|| bad(CMD, "no related key column"))?;
        (table, by_table, by_column, key_column, key_by_column)
    };
    s.dax_view.tables.entry(table.to_ascii_lowercase()).or_default().sort =
        Some(TableSort { column: key_column, by_table: Some(by_table), by_column: Some(by_column), by_key: Some(key_by_column), descending });
    Ok(view_state_json(&s.dax_view, &table))
}

/// The `(table key column, other table's key column)` pairs of relationships connecting two
/// tables, in the model's relationship order.
fn relationship_candidates(model: &DataModel, table: usize, by_table: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for relationship in &model.relationships {
        let Some(from) = model.table_index(&relationship.from_table) else { continue };
        let Some(to) = model.table_index(&relationship.to_table) else { continue };
        let Some(from_column) = model.column_index(from, &relationship.from_column) else { continue };
        let Some(to_column) = model.column_index(to, &relationship.to_column) else { continue };
        if from == table && to == by_table {
            out.push((from_column, to_column));
        } else if to == table && from == by_table {
            out.push((to_column, from_column));
        }
    }
    out
}

fn set_show_hidden(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setShowHidden";
    let show = p.get("show").and_then(Json::as_bool).ok_or_else(|| bad(CMD, "`show` is required (true or false)"))?;
    // The spec greys the toggle out with no model; a direct run must refuse it like its siblings.
    if s.dax_model.is_none() {
        return Err(bad(CMD, "no data model loaded"));
    }
    s.dax_view.show_hidden = show;
    status(s, &Json::Null)
}

fn set_show_implicit_measures(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setShowImplicitMeasures";
    let show = p.get("show").and_then(Json::as_bool).ok_or_else(|| bad(CMD, "`show` is required (true or false)"))?;
    if s.dax_model.is_none() {
        return Err(bad(CMD, "no data model loaded"));
    }
    s.dax_view.show_implicit_measures = show;
    status(s, &Json::Null)
}

// ---------------------------------------------------------------- model metadata

fn set_format(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setFormat";
    let name = required_str(p, CMD, "name")?;
    let mut model = edit_model(s, CMD)?;
    require_current_revision(s, p, CMD, STALE_SELECTION)?;
    let index = measure_or_error(&model, CMD, name)?;
    let current = model.measures[index].format.clone();
    let next = if let Some(format) = p.get("format") {
        match format.as_str() {
            Some(text) => {
                if text.trim().is_empty() {
                    None
                } else {
                    if text.chars().count() > MAX_FORMAT_LEN {
                        return Err(bad(CMD, format!("a format code holds at most {MAX_FORMAT_LEN} characters")));
                    }
                    Some(text.to_string())
                }
            }
            None if format.is_null() => None,
            None => return Err(bad(CMD, "`format` must be a format code or null")),
        }
    } else if let Some(preset) = str_param(p, "preset") {
        let code =
            preset_code(preset).ok_or_else(|| bad(CMD, format!("unknown format preset `{preset}`; use Currency, Percent, Comma or Decimal")))?;
        if code.eq_ignore_ascii_case("General") { None } else { Some(code.to_string()) }
    } else if let Some(decimals) = p.get("decimals").and_then(Json::as_i64) {
        if !(-10..=10).contains(&decimals) {
            return Err(bad(CMD, "`decimals` is a change of at most 10 places"));
        }
        if decimals == 0 {
            current
        } else {
            let adjusted = adjust_decimals(current.as_deref().unwrap_or("0.00"), decimals as i32);
            if adjusted.chars().count() > MAX_FORMAT_LEN {
                return Err(bad(CMD, format!("a format code holds at most {MAX_FORMAT_LEN} characters")));
            }
            Some(adjusted)
        }
    } else {
        return Err(bad(CMD, "setFormat needs `format`, `preset` or `decimals`"));
    };
    model.measures[index].format = next;
    commit(s, CMD, model)
}

fn set_column_hidden(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setColumnHidden";
    let table_name = required_str(p, CMD, "table")?;
    let column_name = required_str(p, CMD, "column")?;
    let hidden = bool_param(p, "hidden").unwrap_or(true);
    require_current_revision(s, p, CMD, STALE_SELECTION)?;
    let (table, column) = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        let table = known_table(model, CMD, table_name)?;
        let column = known_column(model, CMD, &table, column_name)?;
        (table, column)
    };
    let mut metadata = s.dax_metadata.clone();
    let entry = metadata.column_mut(&table, &column).ok_or_else(|| bad(CMD, format!("no metadata for `{table}[{column}]`")))?;
    entry.hidden = hidden;
    s.dax_metadata = metadata;
    bump_model_revision(s);
    status(s, &Json::Null)
}

fn set_column_type(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setColumnType";
    let table_name = required_str(p, CMD, "table")?;
    let column_name = required_str(p, CMD, "column")?;
    let type_name = required_str(p, CMD, "data_type")?.trim();
    let target = ModelType::parse(type_name)
        .ok_or_else(|| bad(CMD, format!("unknown model type `{type_name}`; use Int64, Double, Decimal, Currency, String, Boolean or DateTime")))?;
    let mut model = edit_model(s, CMD)?;
    require_current_revision(s, p, CMD, STALE_SELECTION)?;
    let table_index = model.table_index(table_name).ok_or_else(|| bad(CMD, format!("unknown table `{table_name}`")))?;
    let column = known_column(&model, CMD, table_name, column_name)?;
    let column_index = model.column_index(table_index, &column).ok_or_else(|| bad(CMD, format!("unknown column `{column}`")))?;
    let table = model.tables[table_index].name.clone();
    if s.dax_metadata.table(&table).and_then(|metadata| metadata.date_column.as_deref()).is_some_and(|date| date.eq_ignore_ascii_case(&column))
        && target != ModelType::DateTime
    {
        return Err(bad(CMD, format!("unmark `{table}` as a date table (dataModel.unmarkDateTable) before changing `{column}` away from DateTime")));
    }
    let mut text_changed = false;
    for (row, values) in model.tables[table_index].rows.iter_mut().enumerate() {
        let old = values.get(column_index).cloned().unwrap_or(Scalar::Blank);
        let Some(converted) = target.convert(&old) else {
            return Err(bad(
                CMD,
                format!("row {} of `{table}[{column}]` holds `{}`, which is not a valid {}", row + 1, scalar_text(&old), target.name()),
            ));
        };
        if converted != old {
            text_changed |= scalar_text(&old) != scalar_text(&converted);
            values[column_index] = converted;
        }
    }
    // Only a conversion that changes a cell's filter text invalidates the column's active filter;
    // reapplying the same type (or a change that keeps the text) leaves the view alone.
    if text_changed && let Some(state) = s.dax_view.tables.get_mut(&table.to_ascii_lowercase()) {
        state.filters.retain(|filter| !filter.column.eq_ignore_ascii_case(&column));
    }
    model.tables[table_index].columns[column_index].data_type = Some(target.name().to_string());
    commit(s, CMD, model)
}

fn set_summarize_by(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setSummarizeBy";
    let table_name = required_str(p, CMD, "table")?;
    let column_name = required_str(p, CMD, "column")?;
    let summarize = match p.get("summarize_by") {
        None => return Err(bad(CMD, "`summarize_by` is required; use null to reset the type default")),
        Some(Json::Null) => None,
        Some(Json::String(name)) => Some(
            summarize_by_name(name)
                .ok_or_else(|| bad(CMD, format!("unknown summarization `{name}`; use Sum, Average, Count, Min, Max or None")))?
                .to_string(),
        ),
        Some(_) => return Err(bad(CMD, "`summarize_by` must be a string or null")),
    };
    require_current_revision(s, p, CMD, STALE_SELECTION)?;
    let (table, column) = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        let table = known_table(model, CMD, table_name)?;
        let column = known_column(model, CMD, &table, column_name)?;
        (table, column)
    };
    let mut metadata = s.dax_metadata.clone();
    let entry = metadata.column_mut(&table, &column).ok_or_else(|| bad(CMD, format!("no metadata for `{table}[{column}]`")))?;
    entry.summarize_by = summarize;
    s.dax_metadata = metadata;
    bump_model_revision(s);
    status(s, &Json::Null)
}

/// `dataModel.markDateTable`: marks a column as the table's date table after proving it is a
/// contiguous run of unique dates, in any row order. Time-of-day and gaps both reject the command.
fn mark_date_table(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.markDateTable";
    let table_name = required_str(p, CMD, "table")?;
    let column_name = required_str(p, CMD, "column")?;
    let mut model = edit_model(s, CMD)?;
    require_current_revision(s, p, CMD, STALE_SELECTION)?;
    let table_index = model.table_index(table_name).ok_or_else(|| bad(CMD, format!("unknown table `{table_name}`")))?;
    let column = known_column(&model, CMD, table_name, column_name)?;
    let column_index = model.column_index(table_index, &column).ok_or_else(|| bad(CMD, format!("unknown column `{column}`")))?;
    let table = model.tables[table_index].name.clone();
    if let Some(declared) = model.tables[table_index].columns[column_index].data_type.clone()
        && ModelType::parse(&declared) != Some(ModelType::DateTime)
    {
        return Err(bad(CMD, format!("`{table}[{column}]` is `{declared}`, not a date column; set its data type to DateTime first")));
    }
    let rows = &model.tables[table_index].rows;
    if rows.is_empty() {
        return Err(bad(CMD, format!("`{table}[{column}]` has no rows to validate")));
    }
    // Excel does not care about the row order: the column is a date table's date key whatever
    // order the rows arrived in. Collect each serial with its row so a rejection still names rows.
    let mut serials: Vec<(f64, usize)> = Vec::with_capacity(rows.len());
    for (row, values) in rows.iter().enumerate() {
        let value = values.get(column_index).cloned().unwrap_or(Scalar::Blank);
        match value {
            Scalar::DateTime(serial) if serial.is_finite() && dax_datetime(serial).is_some() => {
                // A stored serial may carry a time of day, which the ISO text path already
                // rejects; a date table's key is midnight-to-midnight dates only.
                if !is_midnight(serial) {
                    return Err(bad(
                        CMD,
                        format!(
                            "row {} of `{table}[{column}]` holds `{}`, which carries a time of day; a date table needs dates only",
                            row + 1,
                            date_text(serial)
                        ),
                    ));
                }
                serials.push((serial, row));
            }
            Scalar::String(text) => match iso_date_serial(&text) {
                Some(serial) if is_midnight(serial) => serials.push((serial, row)),
                Some(_) => {
                    return Err(bad(
                        CMD,
                        format!("row {} of `{table}[{column}]` holds `{text}`, which carries a time of day; a date table needs dates only", row + 1),
                    ));
                }
                None => return Err(bad(CMD, format!("row {} of `{table}[{column}]` holds `{text}`, which is not a date", row + 1))),
            },
            other => {
                return Err(bad(CMD, format!("row {} of `{table}[{column}]` holds `{}`, which is not a date", row + 1, scalar_text(&other))));
            }
        }
    }
    serials.sort_by(|left, right| left.0.total_cmp(&right.0));
    for pair in serials.windows(2) {
        let (Some(first), Some(second)) = (pair.first(), pair.get(1)) else { continue };
        let step = second.0 - first.0;
        if step == 0.0 {
            return Err(bad(
                CMD,
                format!("`{table}[{column}]` repeats the date at rows {} and {}; a date table needs one row per date", first.1 + 1, second.1 + 1),
            ));
        }
        if (step - 1.0).abs() > 1e-9 {
            return Err(bad(
                CMD,
                format!("`{table}[{column}]` is not contiguous between rows {} and {}; a date table needs every date", first.1 + 1, second.1 + 1),
            ));
        }
    }
    if model.tables[table_index].columns[column_index].data_type.is_none() {
        model.tables[table_index].columns[column_index].data_type = Some("DateTime".to_string());
    }
    let mut metadata = s.dax_metadata.clone();
    let entry = metadata.table_mut(&table).ok_or_else(|| bad(CMD, format!("no metadata for table `{table}`")))?;
    entry.date_column = Some(column);
    store_model(s, CMD, model)?;
    s.dax_metadata = metadata;
    status(s, &Json::Null)
}

fn unmark_date_table(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.unmarkDateTable";
    let table = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        known_table(model, CMD, required_str(p, CMD, "table")?)?
    };
    require_current_revision(s, p, CMD, STALE_SELECTION)?;
    let mut metadata = s.dax_metadata.clone();
    let entry = metadata.table_mut(&table).ok_or_else(|| bad(CMD, format!("no metadata for table `{table}`")))?;
    if entry.date_column.is_none() {
        return Err(bad(CMD, format!("`{table}` is not marked as a date table")));
    }
    entry.date_column = None;
    s.dax_metadata = metadata;
    bump_model_revision(s);
    status(s, &Json::Null)
}

/// `dataModel.validate`: referential integrity and relationship cardinality, read from the model's
/// own rows. Read-only: the report is not stored and the model is not touched.
fn validate(s: &mut Session, _: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.validate";
    let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
    serde_json::to_value(gridcraft_dax::validate_model(model)).map_err(|error| bad(CMD, format!("cannot serialize the report: {error}")))
}

fn value_json(value: &gridcraft_dax::Scalar) -> Json {
    serde_json::to_value(value).unwrap_or(Json::Null)
}

fn table_json(table: &gridcraft_dax::TableValue) -> Json {
    json!({
        "columns": table.columns.iter().map(|column| column.name.clone()).collect::<Vec<_>>(),
        "rows": table.rows.iter().map(|row| row.iter().map(value_json).collect::<Vec<_>>()).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model in its own temp directory, so tests that run in parallel can't delete each other's
    /// model file.
    fn write_model(name: &str, json: &str) -> (std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("gridcraft-dax-model-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("model.json");
        std::fs::write(&path, json).expect("write model");
        (path, dir.to_string_lossy().into_owned())
    }

    /// [`write_model`] with the standard one-table model.
    fn fixture(name: &str) -> (std::path::PathBuf, String) {
        write_model(name, SALES_MODEL)
    }

    /// The one-table model the load/evaluate/pivot tests run against.
    const SALES_MODEL: &str = r#"{
        "tables": [{"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"}],
                    "rows":[["East",10],["West",20],["East",30]]}],
        "relationships": [],
        "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
    }"#;

    /// A model with a blank table, column or measure name is refused before it replaces the model.
    #[test]
    fn a_model_with_blank_identifiers_is_refused() {
        let mut s = Session::new();
        let blank_table = r#"{"tables":[{"name":" ","columns":[{"name":"X"}],"rows":[[1]]}],"relationships":[],"measures":[]}"#;
        let error = s.execute("dataModel.load", json!({"json": blank_table})).expect_err("a blank table name");
        assert!(error.to_string().contains("blank"), "{error}");
        let blank_column = r#"{"tables":[{"name":"T","columns":[{"name":" "}],"rows":[[1]]}],"relationships":[],"measures":[]}"#;
        let error = s.execute("dataModel.load", json!({"json": blank_column})).expect_err("a blank column name");
        assert!(error.to_string().contains("blank"), "{error}");
    }

    /// A measure whose formula is a table cannot be evaluated, so it is refused when it is added
    /// or updated — table references, table constructors and table-returning calls alike.
    #[test]
    fn a_table_valued_measure_formula_is_refused() {
        let json = r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10]]}],"relationships":[],"measures":[]}"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        for formula in ["Sales", "{1}", "FILTER(Sales, Sales[Amount] > 0)"] {
            let error =
                s.execute("dataModel.addMeasure", json!({"name": "Total", "formula": formula, "table": "Sales"})).expect_err("a table formula");
            assert!(error.to_string().contains("must return a value"), "{formula}: {error}");
        }
        s.execute("dataModel.addMeasure", json!({"name": "Total", "formula": "SUM(Sales[Amount])", "table": "Sales"}))
            .expect("a scalar formula still works");
        for formula in ["{1}", "FILTER(Sales, Sales[Amount] > 0)"] {
            let error = s.execute("dataModel.updateMeasure", json!({"name": "Total", "formula": formula})).expect_err("a table formula");
            assert!(error.to_string().contains("must return a value"), "{formula}: {error}");
        }
    }

    /// A UTF-8 model file with a leading BOM loads through `path`, as the browser picker does.
    #[test]
    fn a_path_load_strips_a_leading_utf8_bom() {
        let dir = std::env::temp_dir().join(format!("gridcraft-dax-bom-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("bom.json");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(SALES_MODEL.as_bytes());
        std::fs::write(&path, bytes).expect("write model");
        let mut s = Session::new();
        let status = s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load BOM-prefixed model");
        assert_eq!(status["tables"][0]["name"], "Sales");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_accepts_json_text_and_objects() {
        let mut s = Session::new();
        let text = r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10]]}],"relationships":[],"measures":[]}"#;
        let status = s.execute("dataModel.load", json!({"json": text})).expect("load json text");
        assert_eq!(status["tables"][0]["name"], "Sales");
        let object: Json = serde_json::from_str(text).expect("json");
        let status = s.execute("dataModel.load", json!({"model": object})).expect("load model object");
        assert_eq!(status["tables"][0]["name"], "Sales");
        assert!(s.execute("dataModel.load", json!({"json": "{not json"})).is_err());
        assert!(s.execute("dataModel.load", json!({})).is_err());
    }

    #[test]
    fn load_status_evaluate_and_pivot() {
        let (path, dir) = fixture("load-status-evaluate-pivot");
        let mut s = Session::new();
        let status = s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        assert_eq!(status["tables"][0]["name"], "Sales");
        assert_eq!(s.execute("dataModel.status", json!({})).expect("status")["measures"][0]["name"], "Total Sales");

        let value = s.execute("dataModel.evaluate", json!({"formula": "SUM(Sales[Amount])"})).expect("eval");
        assert_eq!(value["value"], 60.0);
        let value = s.execute("dataModel.evaluate", json!({"measure": "Total Sales"})).expect("measure");
        assert_eq!(value["value"], 60.0);

        let table = s.execute("dataModel.evaluate", json!({"formula": "FILTER(Sales, Sales[Amount] > 10)", "table": true})).expect("table");
        assert_eq!(table["rows"].as_array().expect("rows").len(), 2);

        let pivot = s.execute("dataModel.pivot", json!({"measure": "Total Sales", "rows": ["Sales[Region]"]})).expect("pivot");
        assert_eq!(pivot["rows"][0][0], "East");
        assert_eq!(pivot["rows"][0][1], 40.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A field list is the list the caller asked for: a non-string entry rejects the command
    /// rather than pivoting on the fields that happened to be strings.
    #[test]
    fn pivot_rejects_a_non_string_field_entry() {
        let (path, dir) = fixture("pivot-field-list");
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let error = s.execute("dataModel.pivot", json!({"measure": "Total Sales", "rows": ["Sales[Region]", 3]})).expect_err("a number is no field");
        assert!(error.to_string().contains("`rows[1]`"), "{error}");
        let error =
            s.execute("dataModel.pivot", json!({"measure": "Total Sales", "rows": ["Sales[Region]"], "columns": 3})).expect_err("columns is a list");
        assert!(error.to_string().contains("`columns`"), "{error}");
        assert!(
            s.execute("dataModel.pivot", json!({"measure": "Total Sales", "rows": [1]})).is_err(),
            "an all-invalid list is an error, not a grand total"
        );
        // The valid lists still pivot.
        let pivot = s.execute("dataModel.pivot", json!({"measure": "Total Sales", "rows": ["Sales[Region]"], "columns": []})).expect("pivot");
        assert_eq!(pivot["rows"][0][0], "East");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_model_and_bad_formula_report_errors() {
        let mut s = Session::new();
        assert!(s.execute("dataModel.evaluate", json!({"formula": "1"})).is_err());
        let (path, dir) = fixture("missing-model-and-bad-formula");
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        assert!(s.execute("dataModel.evaluate", json!({"formula": "SUM(Missing[Amount])"})).is_err());
        assert!(s.execute("dataModel.pivot", json!({"measure": "Missing", "rows": ["Sales[Region]"]})).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn model_edits_add_no_workbook_undo_steps() {
        // The model lives on the session, not in the workbook, so an edit cannot be an undo step:
        // undoing a later workbook edit must not silently discard a measure or a relationship.
        let (path, dir) = write_model(
            "model-edits-undo",
            r#"{
                "tables": [
                    {"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"},{"name":"DateKey"}],
                     "rows":[["East",10,1],["West",20,2]]},
                    {"name":"Date","columns":[{"name":"DateKey"}],"rows":[[1],[2]]}
                ],
                "relationships": [],
                "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
            }"#,
        );
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let undo = s.doc().expect("doc").undo.len();
        s.execute("dataModel.addMeasure", json!({"name": "Double Sales", "formula": "1", "table": "Sales"})).expect("add measure");
        s.execute("dataModel.updateMeasure", json!({"name": "Double Sales", "formula": "2"})).expect("update measure");
        s.execute("dataModel.deleteMeasure", json!({"name": "Double Sales"})).expect("delete measure");
        s.execute("dataModel.addRelationship", json!({"from_table": "Sales", "from_column": "DateKey", "to_table": "Date", "to_column": "DateKey"}))
            .expect("add relationship");
        s.execute(
            "dataModel.deleteRelationship",
            json!({"from_table": "Sales", "from_column": "DateKey", "to_table": "Date", "to_column": "DateKey"}),
        )
        .expect("delete relationship");
        assert_eq!(s.doc().expect("doc").undo.len(), undo, "model edits are not workbook undo steps");
        let _ = std::fs::remove_dir_all(dir);
    }

    fn measure<'a>(status: &'a Json, name: &str) -> &'a Json {
        status["measures"].as_array().expect("measures").iter().find(|m| m["name"] == name).expect("measure")
    }

    #[allow(clippy::cognitive_complexity)] // Add, update and delete of a measure, each with its error cases.
    #[test]
    fn measure_add_update_and_delete() {
        let (path, dir) = write_model(
            "measure-edit",
            r#"{
                "tables": [{"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"}],
                            "rows":[["East",10],["West",20],["East",30]]}],
                "relationships": [],
                "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
            }"#,
        );
        let mut s = Session::new();
        assert!(s.execute("dataModel.addMeasure", json!({"name": "Double Sales", "formula": "1"})).is_err(), "no model loaded yet");
        assert!(s.commands().iter().any(|c| c.id == "dataModel.addMeasure" && !c.enabled), "the edit commands are greyed out with no model");
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        assert!(s.commands().iter().any(|c| c.id == "dataModel.addMeasure" && c.enabled), "the edit commands are live with a model");

        let status = s
            .execute(
                "dataModel.addMeasure",
                json!({"name": "Double Sales", "formula": "SUM(Sales[Amount]) * 2", "table": "sales", "format": "#,##0"}),
            )
            .expect("add");
        assert_eq!(status["measures"].as_array().expect("measures").len(), 2);
        assert_eq!(measure(&status, "Double Sales")["table"], "Sales", "the measure keeps the model's spelling of the table");
        assert_eq!(measure(&status, "Double Sales")["format"], "#,##0");
        assert!(measure(&status, "Total Sales")["format"].is_null());
        assert_eq!(s.execute("dataModel.evaluate", json!({"measure": "Double Sales"})).expect("eval")["value"], 120.0);
        assert_eq!(s.execute("dataModel.pivot", json!({"measure": "Double Sales", "rows": ["Sales[Region]"]})).expect("pivot")["rows"][0][1], 80.0);

        assert!(s.execute("dataModel.addMeasure", json!({"name": "double sales", "formula": "1"})).is_err(), "duplicate name");
        assert!(s.execute("dataModel.addMeasure", json!({"name": "Bad", "formula": "1", "table": "Missing"})).is_err(), "unknown table");
        assert!(s.execute("dataModel.addMeasure", json!({"name": "Bad", "formula": "SUM("})).is_err(), "unparsable formula");
        assert!(s.execute("dataModel.addMeasure", json!({"formula": "1"})).is_err(), "`name` is required");
        assert!(s.execute("dataModel.addMeasure", json!({"name": "Bad", "formula": "  "})).is_err(), "a blank formula is required too");
        let error =
            s.execute("dataModel.addMeasure", json!({"name": "Bad Format", "formula": "1", "format": 3})).expect_err("a number is no format code");
        assert!(error.to_string().contains("`format`"), "{error}");
        assert_eq!(
            s.execute("dataModel.status", json!({})).expect("status")["measures"].as_array().expect("measures").len(),
            2,
            "a rejected add changes nothing"
        );

        let status = s
            .execute(
                "dataModel.updateMeasure",
                json!({"name": "double sales", "formula": "SUM(Sales[Amount]) * 3", "new_name": "Triple Sales", "format": "0.00"}),
            )
            .expect("update");
        assert_eq!(measure(&status, "Triple Sales")["format"], "0.00");
        assert_eq!(measure(&status, "Triple Sales")["formula"], "SUM(Sales[Amount]) * 3");
        assert_eq!(s.execute("dataModel.evaluate", json!({"measure": "Triple Sales"})).expect("eval")["value"], 180.0);
        assert!(s.execute("dataModel.evaluate", json!({"measure": "Double Sales"})).is_err(), "the old name is gone");
        assert!(s.execute("dataModel.updateMeasure", json!({"name": "Missing", "formula": "1"})).is_err(), "unknown measure");
        assert!(s.execute("dataModel.updateMeasure", json!({"name": "Triple Sales", "new_name": "Total Sales"})).is_err(), "duplicate new name");
        assert!(s.execute("dataModel.updateMeasure", json!({"name": "Triple Sales", "formula": "SUM("})).is_err(), "unparsable formula");
        assert!(s.execute("dataModel.updateMeasure", json!({"name": "Triple Sales", "new_name": "  "})).is_err(), "blank new name");
        assert_eq!(
            s.execute("dataModel.evaluate", json!({"measure": "Triple Sales"})).expect("eval")["value"],
            180.0,
            "a rejected update keeps the old formula"
        );
        let status = s.execute("dataModel.updateMeasure", json!({"name": "Triple Sales", "format": null})).expect("clear format");
        assert!(measure(&status, "Triple Sales")["format"].is_null(), "`format: null` clears the format");

        // A non-string format is a type error, as `dataModel.setFormat` treats it, so it can never
        // clear the format an update did not mean to touch.
        s.execute("dataModel.updateMeasure", json!({"name": "Triple Sales", "format": "0.00"})).expect("set a format");
        let error = s.execute("dataModel.updateMeasure", json!({"name": "Triple Sales", "format": 3})).expect_err("a number is no format code");
        assert!(error.to_string().contains("`format`"), "{error}");
        let status = s.execute("dataModel.status", json!({})).expect("status");
        assert_eq!(measure(&status, "Triple Sales")["format"], "0.00", "the rejected update kept the format");
        s.execute("dataModel.updateMeasure", json!({"name": "Triple Sales", "format": null})).expect("clear format again");

        let status = s.execute("dataModel.deleteMeasure", json!({"name": "triple sales"})).expect("delete");
        assert_eq!(status["measures"].as_array().expect("measures").len(), 1);
        assert!(s.execute("dataModel.evaluate", json!({"measure": "Triple Sales"})).is_err(), "the deleted measure is gone");
        assert!(s.execute("dataModel.deleteMeasure", json!({"name": "Triple Sales"})).is_err(), "already deleted");
        assert!(s.execute("dataModel.deleteMeasure", json!({"name": "Total Sales"})).is_ok(), "the last measure can go");
        assert!(s.execute("dataModel.status", json!({})).expect("status")["measures"].as_array().expect("measures").is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn relationship_add_and_delete_with_status_types() {
        let (path, dir) = write_model(
            "relationship-edit",
            r#"{
                "tables": [
                    {"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Product","data_type":"String"},{"name":"Amount","data_type":"Double"}],
                     "rows":[["East","Widget",10],["West","Gadget",20]]},
                    {"name":"Products","columns":[{"name":"Name","data_type":"String"},{"name":"Price","data_type":"Double"}],
                     "rows":[["Widget",3],["Gadget",5]]}
                ],
                "relationships": [],
                "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
            }"#,
        );
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");

        let status = s.execute("dataModel.status", json!({})).expect("status");
        assert_eq!(status["tables"][0]["columns"][2]["type"], "Double", "a column reports its declared model type");
        assert_eq!(status["tables"][1]["columns"][0]["name"], "Name");
        assert!(status["relationships"].as_array().expect("relationships").is_empty());

        let status = s
            .execute(
                "dataModel.addRelationship",
                json!({"from_table": "sales", "from_column": "product", "to_table": "Products", "to_column": "name"}),
            )
            .expect("add relationship");
        let relationship = &status["relationships"][0];
        assert_eq!(relationship["from_table"], "Sales", "the relationship keeps the model's spelling");
        assert_eq!(relationship["from_column"], "Product");
        assert_eq!(relationship["to_table"], "Products");
        assert_eq!(relationship["to_column"], "Name");
        assert!(!relationship["bidirectional"].as_bool().expect("bool"));
        assert!(!relationship["inactive"].as_bool().expect("bool"));

        assert!(
            s.execute(
                "dataModel.addRelationship",
                json!({"from_table": "Sales", "from_column": "Product", "to_table": "Products", "to_column": "Name"})
            )
            .is_err(),
            "duplicate relationship"
        );
        assert!(
            s.execute(
                "dataModel.addRelationship",
                json!({"from_table": "Sales", "from_column": "Nope", "to_table": "Products", "to_column": "Name"})
            )
            .is_err(),
            "unknown column"
        );
        assert!(
            s.execute("dataModel.addRelationship", json!({"from_table": "Missing", "from_column": "X", "to_table": "Products", "to_column": "Name"}))
                .is_err(),
            "unknown table"
        );
        assert!(
            s.execute("dataModel.addRelationship", json!({"from_table": "Sales", "from_column": "Product", "to_table": "Products"})).is_err(),
            "`to_column` is required"
        );
        assert_eq!(s.execute("dataModel.status", json!({})).expect("status")["relationships"].as_array().expect("relationships").len(), 1);
        // Evaluate while the only relationship is one-directional: the evaluator's filter
        // propagation recurses forever on a bidirectional relationship (see `dax::eval::table`),
        // which is a pre-existing dax-crate bug, not something this command introduces.
        assert_eq!(s.execute("dataModel.evaluate", json!({"measure": "Total Sales"})).expect("eval")["value"], 30.0);

        let status = s
            .execute(
                "dataModel.addRelationship",
                json!({"from_table": "Sales", "from_column": "Region", "to_table": "Products", "to_column": "Name", "bidirectional": true, "inactive": true}),
            )
            .expect("second relationship");
        assert!(status["relationships"][1]["bidirectional"].as_bool().expect("bool"));
        assert!(status["relationships"][1]["inactive"].as_bool().expect("bool"));

        let status = s
            .execute(
                "dataModel.deleteRelationship",
                json!({"from_table": "sales", "from_column": "product", "to_table": "products", "to_column": "name"}),
            )
            .expect("delete relationship");
        assert_eq!(status["relationships"].as_array().expect("relationships").len(), 1);
        assert_eq!(status["relationships"][0]["from_column"], "Region", "the other relationship survives");
        assert!(
            s.execute(
                "dataModel.deleteRelationship",
                json!({"from_table": "Sales", "from_column": "Product", "to_table": "Products", "to_column": "Name"})
            )
            .is_err(),
            "already deleted"
        );
        assert!(
            s.execute(
                "dataModel.deleteRelationship",
                json!({"from_table": "Sales", "from_column": "Region", "to_table": "Products", "to_column": "Name"})
            )
            .is_ok()
        );
        assert!(s.execute("dataModel.status", json!({})).expect("status")["relationships"].as_array().expect("relationships").is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn broken_formulas_still_protect_their_references() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"}],
                        "rows":[["East",10]]}],
            "relationships": [],
            "measures": [
                {"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"},
                {"name":"Broken","formula":"Missing[Value] + [Total]","table":"Sales"},
                {"name":"Unrelated","formula":"SUM(Sales[Amount])","table":"Sales"}
            ]
        }"#;
        let (path, dir) = write_model("broken-reference", json);
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");

        // The broken formula never binds, but it still contains `[Total]`.
        assert!(s.execute("dataModel.updateMeasure", json!({"name":"Total","new_name":"Renamed"})).is_err());
        assert!(s.execute("dataModel.deleteMeasure", json!({"name":"Total"})).is_err());
        // An unrelated broken measure does not block deleting another measure.
        assert!(s.execute("dataModel.deleteMeasure", json!({"name":"Unrelated"})).is_ok());
        // Removing the broken formula releases the reference.
        assert!(s.execute("dataModel.deleteMeasure", json!({"name":"Broken"})).is_ok());
        assert!(s.execute("dataModel.updateMeasure", json!({"name":"Total","new_name":"Renamed"})).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn measure_edits_reject_dangling_references() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"}],
                        "rows":[["East",10],["West",20]]}],
            "relationships": [],
            "measures": [
                {"name":"Base","formula":"SUM(Sales[Amount])","table":"Sales"},
                {"name":"Derived","formula":"[Base] * 2","table":"Sales"}
            ]
        }"#;
        let (path, dir) = write_model("dangling", json);
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");

        let error = s.execute("dataModel.updateMeasure", json!({"name":"Base","new_name":"Renamed"})).expect_err("rename must fail");
        assert!(error.to_string().contains("Derived"), "{error}");
        assert!(s.execute("dataModel.deleteMeasure", json!({"name":"Base"})).is_err());

        // Removing the dependent first makes the rename and deletion valid.
        assert!(s.execute("dataModel.deleteMeasure", json!({"name":"Derived"})).is_ok());
        assert!(s.execute("dataModel.updateMeasure", json!({"name":"Base","new_name":"Renamed"})).is_ok());
        assert!(s.execute("dataModel.deleteMeasure", json!({"name":"Renamed"})).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Two tables can expose the same implicit-measure caption. A caption-only request must be
    /// refused; the UI sends the table and column of the entry the person selected.
    #[test]
    fn an_ambiguous_implicit_measure_needs_its_table_and_column() {
        let json = r#"{
            "tables": [
                {"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]},
                {"name":"Returns","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[2]]}
            ],
            "relationships": [],"measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.setShowImplicitMeasures", json!({"show": true})).expect("show implicit measures");
        let measure = "Sum of Amount";
        let error = s.execute("dataModel.evaluate", json!({"measure": measure})).expect_err("ambiguous caption");
        assert!(error.to_string().contains("ambiguous"), "{error}");
        let sales = s.execute("dataModel.evaluate", json!({"measure": measure, "table": "Sales", "column": "Amount"})).expect("Sales entry");
        assert_eq!(sales["value"], 10.0, "{sales}");
        let returns = s.execute("dataModel.evaluate", json!({"measure": measure, "table": "Returns", "column": "Amount"})).expect("Returns entry");
        assert_eq!(returns["value"], 2.0, "{returns}");
        let wrong = s.execute("dataModel.evaluate", json!({"measure": measure, "table": "Missing", "column": "Amount"}));
        assert!(wrong.is_err(), "a selector that matches no entry is not a silent fallback");
    }

    /// Parsing a formula is not enough: `Evaluator::new` binds every stored measure, so one bad
    /// edit would break every later evaluation. The model must be left untouched on rejection.
    #[test]
    fn a_measure_edit_that_cannot_bind_is_rejected() {
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": SALES_MODEL})).expect("load");
        let before = s.execute("dataModel.status", json!({})).expect("status");
        let bad = "SUM(Missing[Amount])";
        let error = s.execute("dataModel.addMeasure", json!({"name": "Broken", "formula": bad})).expect_err("unbindable add");
        assert!(error.to_string().contains("unevaluable"), "{error}");
        assert_eq!(s.execute("dataModel.status", json!({})).expect("status"), before, "a rejected add commits nothing");
        let error = s.execute("dataModel.updateMeasure", json!({"name": "Total Sales", "formula": bad})).expect_err("unbindable update");
        assert!(error.to_string().contains("unevaluable"), "{error}");
        assert_eq!(s.execute("dataModel.status", json!({})).expect("status"), before, "a rejected update commits nothing");
        assert_eq!(s.execute("dataModel.evaluate", json!({"formula": "1"})).expect("evaluation")["value"], 1.0);
        s.execute("dataModel.addMeasure", json!({"name": "Good", "formula": "1"})).expect("a valid add still works");
    }

    /// The model rows arrive inline, so neither the journal nor a recording may keep the payload.
    #[test]
    fn a_model_load_keeps_its_inline_rows_out_of_the_journal() {
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": SALES_MODEL})).expect("load");
        let (id, params) = s.journal.last().expect("journaled load");
        assert_eq!(id, "dataModel.load");
        assert_eq!(*params, json!({}), "{params}");
        assert!(!params.to_string().contains("Amount"), "no model rows in the journal");
        let record = s.journal_records().into_iter().last().expect("journal record");
        assert_eq!(record["command"], json!("dataModel.load"));
        assert_eq!(record["params"], json!({}));
        assert_eq!(record["replayable"], json!(false), "the redacted load is an audit entry: {record}");
        assert_eq!(record["requires"], json!(["json"]), "the external input is named: {record}");
        // Replaying the redacted entry through the ordinary command API is refused.
        let mut replay = Session::new();
        assert!(replay.execute("dataModel.load", record["params"].clone()).is_err());
    }

    /// A macro runs unapproved steps inside its file sandbox; the guarded reader enforces that
    /// even when the command is called directly with a valid native path.
    #[test]
    fn a_path_load_is_refused_inside_the_file_sandbox() {
        let (path, dir) = fixture("sandbox-model-load");
        let mut s = Session::new();
        let sandbox = crate::io::ScriptSandbox::enter();
        let error = s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect_err("no file reads in a script");
        assert!(error.to_string().contains("can't read or write files"), "{error}");
        drop(sandbox);
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("a direct native load still works");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A selected implicit entry beats an explicit measure with the same caption; caption-only
    /// requests still prefer the explicit measure.
    #[test]
    fn a_selected_implicit_measure_beats_an_explicit_caption() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [{"name":"Sum of Amount","formula":"99","table":"Sales"}]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.setShowImplicitMeasures", json!({"show": true})).expect("show implicit measures");
        let selected =
            s.execute("dataModel.evaluate", json!({"measure": "Sum of Amount", "table": "Sales", "column": "Amount"})).expect("selected implicit");
        assert_eq!(selected["value"], 10.0, "{selected}");
        assert_eq!(selected["implicit"], true);
        let caption = s.execute("dataModel.evaluate", json!({"measure": "Sum of Amount"})).expect("explicit caption");
        assert_eq!(caption["value"], 99.0, "{caption}");
    }

    /// One broken measure can be repaired while an unrelated broken one stays as it was.
    #[test]
    fn one_broken_measure_can_be_repaired_at_a_time() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [
                {"name":"First","formula":"SUM(Missing[One])","table":"Sales"},
                {"name":"Second","formula":"SUM(Missing[Two])","table":"Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.updateMeasure", json!({"name": "First", "formula": "1"})).expect("repair first");
        let status = s.execute("dataModel.status", json!({})).expect("status");
        assert_eq!(measure(&status, "First")["formula"], "1");
        assert_eq!(measure(&status, "Second")["formula"], "SUM(Missing[Two])");
        s.execute("dataModel.updateMeasure", json!({"name": "Second", "formula": "1"})).expect("repair second");
        assert_eq!(s.execute("dataModel.evaluate", json!({"formula": "1"})).expect("evaluation")["value"], 1.0);
    }

    /// Changing a declaration alone is not a type change: stored values must follow it.
    #[test]
    fn changing_a_column_type_converts_its_stored_values() {
        let json = r#"{
            "tables": [{"name":"Flags","columns":[{"name":"Flag","data_type":"Int64"}],"rows":[[0],[1]]}],
            "relationships": [],"measures": []
        }"#;
        let (path, dir) = write_model("type-conversion", json);
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        s.execute("dataModel.setFilter", json!({"table": "Flags", "column": "Flag", "values": ["0"]})).expect("filter");
        s.execute("dataModel.setColumnType", json!({"table": "Flags", "column": "Flag", "data_type": "Boolean"})).expect("convert");
        let view = s.execute("dataModel.view", json!({"table": "Flags"})).expect("view");
        assert_eq!(view["text_rows"], json!([["FALSE"], ["TRUE"]]), "{view}");
        assert_eq!(view["row_numbers"], json!([0, 1]), "a stale filter must not hide the converted rows");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Redaction applies to inline payloads only; a path-only entry stays replayable.
    #[test]
    fn a_path_only_load_keeps_its_path_in_the_journal() {
        let (path, dir) = fixture("journal-path");
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy(), "password": "secret"})).expect("load");
        let (id, params) = s.journal.last().expect("journaled load");
        assert_eq!(id, "dataModel.load");
        assert_eq!(params["path"], json!(path.to_string_lossy()), "{params}");
        assert!(params.get("json").is_none() && params.get("model").is_none() && params.get("password").is_none(), "{params}");
        let record = s.journal_records().into_iter().last().expect("journal record");
        assert_eq!(record["replayable"], json!(true), "a path-only load stays replayable: {record}");
        assert!(record.get("requires").is_none(), "{record}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A rename and a repair submitted together are validated once, after both are applied.
    #[test]
    fn a_broken_measure_can_be_renamed_and_repaired_in_one_edit() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [{"name":"Bad","formula":"SUM(Missing[Amount])","table":"Sales"}]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.updateMeasure", json!({"name": "Bad", "new_name": "Fixed", "formula": "1"})).expect("rename and repair");
        let status = s.execute("dataModel.status", json!({})).expect("status");
        assert_eq!(measure(&status, "Fixed")["formula"], "1");
        assert_eq!(s.execute("dataModel.evaluate", json!({"formula": "1"})).expect("evaluation")["value"], 1.0);
    }

    /// Reapplying a type or converting text to numbers leaves an active filter intact when the
    /// filter text does not change; stored values become the target scalar, not just the label.
    #[test]
    fn changing_a_column_type_round_trips_numeric_text_and_keeps_unchanged_filters() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount","data_type":"Int64"}],"rows":[[10],[20]]}],
            "relationships": [], "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.setFilter", json!({"table": "Sales", "column": "Amount", "values": ["10"]})).expect("filter");
        s.execute("dataModel.setColumnType", json!({"table": "Sales", "column": "Amount", "data_type": "Whole Number"})).expect("same type");
        let view = s.execute("dataModel.view", json!({"table": "Sales"})).expect("view");
        assert_eq!(view["row_numbers"], json!([0]), "reapplying the current type keeps the filter: {view}");
        s.execute("dataModel.setColumnType", json!({"table": "Sales", "column": "Amount", "data_type": "String"})).expect("to text");
        s.execute("dataModel.setColumnType", json!({"table": "Sales", "column": "Amount", "data_type": "Number"})).expect("text back to number");
        let status = s.execute("dataModel.status", json!({})).expect("status");
        assert_eq!(column_type(&status, "Sales", "Amount"), json!("Double"), "aliases store the canonical name");
        let view = s.execute("dataModel.view", json!({"table": "Sales"})).expect("view");
        assert_eq!(view["rows"], json!([[10.0]]), "the stored values are numbers: {view}");
        assert_eq!(view["row_numbers"], json!([0]), "the filter text stayed `10`: {view}");
    }

    fn column_type(status: &Json, table: &str, column: &str) -> Json {
        status["tables"]
            .as_array()
            .and_then(|tables| tables.iter().find(|entry| entry["name"] == table))
            .and_then(|entry| entry["columns"].as_array())
            .and_then(|columns| columns.iter().find(|entry| entry["name"] == column))
            .map(|entry| entry["type"].clone())
            .unwrap_or(Json::Null)
    }

    /// A one-day date table with a serial beyond year 9999 is rejected; a real one still marks.
    #[test]
    fn a_date_table_mark_rejects_a_serial_outside_the_calendar() {
        let out_of_range = r#"{
            "tables": [{"name":"Times","columns":[{"name":"Stamp","data_type":"DateTime"}],"rows":[[{"$dateTime":3000000}]]}],
            "relationships": [], "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": out_of_range})).expect("load");
        let error = s.execute("dataModel.markDateTable", json!({"table": "Times", "column": "Stamp"})).expect_err("outside the calendar");
        assert!(error.to_string().contains("not a date"), "{error}");
        let valid = r#"{
            "tables": [{"name":"Times","columns":[{"name":"Stamp","data_type":"DateTime"}],"rows":[[{"$dateTime":45292}]]}],
            "relationships": [], "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": valid})).expect("load");
        s.execute("dataModel.markDateTable", json!({"table": "Times", "column": "Stamp"})).expect("a valid one-day table still marks");
    }

    /// Significant trailing whitespace in format codes survives add/update/set and rendering.
    #[test]
    fn format_codes_keep_significant_whitespace() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[5]]}],
            "relationships": [],
            "measures": [{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"}]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let code = r"0\ ";
        let status = s.execute("dataModel.addMeasure", json!({"name":"Extra","formula":"1","table":"Sales","format": code})).expect("add");
        assert_eq!(measure(&status, "Extra")["format"], json!(code), "add keeps trailing whitespace");
        let status = s.execute("dataModel.updateMeasure", json!({"name":"Extra","format": code})).expect("update");
        assert_eq!(measure(&status, "Extra")["format"], json!(code), "update keeps trailing whitespace");
        let status = s.execute("dataModel.setFormat", json!({"name":"Total","format": code})).expect("set");
        assert_eq!(measure(&status, "Total")["format"], json!(code), "set keeps trailing whitespace");
        assert_eq!(display_scalar(&Scalar::Decimal(5.0), Some(code)), "5 ", "rendering keeps the literal space");
        let status = s.execute("dataModel.setFormat", json!({"name":"Total","format":"   "})).expect("blank clears");
        assert!(measure(&status, "Total")["format"].is_null(), "blank input still means no format");
    }

    /// Decimal adjustments leave the exponent section alone and a too-long result is rejected.
    #[test]
    fn decimal_adjustments_stop_at_the_exponent_and_enforce_the_format_limit() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"}]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.setFormat", json!({"name": "Total", "format": "0.00E+00"})).expect("exponent format");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total", "decimals": 1})).expect("increase");
        assert_eq!(measure(&status, "Total")["format"], json!("0.000E+00"));
        s.execute("dataModel.setFormat", json!({"name": "Total", "format": "General"})).expect("General");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total", "decimals": 1})).expect("increase from General");
        assert_eq!(measure(&status, "Total")["format"], json!("0.000"), "General adjusts like an absent format");
        s.execute("dataModel.setFormat", json!({"name": "Total", "format": "[>=1.5]0"})).expect("condition format");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total", "decimals": 1})).expect("increase condition");
        assert_eq!(measure(&status, "Total")["format"], json!("[>=1.5]0.0"), "the condition's decimal point is not the numeric one");
        s.execute("dataModel.setFormat", json!({"name": "Total", "format": "[>=1.5]0.0"})).expect("condition decimals");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total", "decimals": -2})).expect("decrease condition");
        assert_eq!(measure(&status, "Total")["format"], json!("[>=1.5]0"), "the condition text stays intact");
        s.execute("dataModel.setFormat", json!({"name": "Total", "format": "0.00;(0.00);\"0\";@"})).expect("sections");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total", "decimals": 1})).expect("increase sections");
        assert_eq!(measure(&status, "Total")["format"], json!("0.000;(0.000);\"0\";@"));
        let long = format!("0.{}", "0".repeat(126));
        s.execute("dataModel.setFormat", json!({"name": "Total", "format": long})).expect("128-char format");
        let error = s.execute("dataModel.setFormat", json!({"name": "Total", "decimals": 1})).expect_err("over the limit");
        assert!(error.to_string().contains("at most 128"), "{error}");
        let status = s.execute("dataModel.status", json!({})).expect("status");
        assert_eq!(measure(&status, "Total")["format"], json!(long), "the rejected adjustment leaves the old format");
    }

    /// Padding (`_`) and fill (`*`) operands are skipped as the parser consumes them, so decimal
    /// adjustments never count or remove them as decimal placeholders.
    #[test]
    fn decimal_adjustments_skip_padding_and_fill_operands() {
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": SALES_MODEL})).expect("load");
        s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "0.00_0"})).expect("padding");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": -1})).expect("decrease padding");
        assert_eq!(measure(&status, "Total Sales")["format"], json!("0.0_0"), "the padding operand is not a decimal placeholder");
        assert_eq!(display_scalar(&Scalar::Decimal(5.0), Some("0.0_0")), "5.0 ", "one decimal place and the padding stay");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": 1})).expect("increase padding");
        assert_eq!(measure(&status, "Total Sales")["format"], json!("0.00_0"));
        s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "0.00*0"})).expect("fill");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": -1})).expect("decrease fill");
        assert_eq!(measure(&status, "Total Sales")["format"], json!("0.0*0"), "the fill operand is not a decimal placeholder");
        s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "0_0"})).expect("integer padding");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": 1})).expect("increase integer padding");
        assert_eq!(measure(&status, "Total Sales")["format"], json!("0.0_0"), "the padded operand is not a placeholder");
        s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "0_;0"})).expect("padding semicolon");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": 1})).expect("adjust padded semicolon");
        assert_eq!(measure(&status, "Total Sales")["format"], json!("0_;0.0"), "a semicolon swallowed by padding is not a section split");
    }

    /// An escaped period is a literal, not a decimal point, and a `[...]` clause holds no numeric
    /// placeholders, so decimal adjustments leave such literals alone.
    #[test]
    fn escaped_periods_and_bracket_clauses_are_not_section_placeholders() {
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": SALES_MODEL})).expect("load");
        s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": r"0\.00"})).expect("escaped period");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": -1})).expect("decrease escaped");
        assert_eq!(measure(&status, "Total Sales")["format"], json!(r"0\.00"), "an escaped period is not a decimal point");
        s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "0.00"})).expect("decimal");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": -1})).expect("decrease decimal");
        assert_eq!(measure(&status, "Total Sales")["format"], json!("0.0"));
        s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": r#"[>=10]"none""#})).expect("literal-only condition");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": 1})).expect("increase literal-only");
        assert_eq!(measure(&status, "Total Sales")["format"], json!(r#"[>=10]"none""#), "a bracket condition is not a numeric placeholder");
    }

    /// A key shared by two relationships cannot disambiguate a related sort.
    #[test]
    fn a_related_sort_rejects_a_key_shared_by_two_relationships() {
        let json = r#"{
            "tables": [
                {"name":"A","columns":[{"name":"K"}],"rows":[[1],[2]]},
                {"name":"B","columns":[{"name":"K1"},{"name":"K2"},{"name":"Label"}],"rows":[[1,10,"a"],[2,20,"b"]]}
            ],
            "relationships": [
                {"from_table":"A","from_column":"K","to_table":"B","to_column":"K1"},
                {"from_table":"A","from_column":"K","to_table":"B","to_column":"K2"}
            ],
            "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let error = s
            .execute("dataModel.sortByColumn", json!({"table": "A", "by_table": "B", "by_column": "Label", "column": "K"}))
            .expect_err("ambiguous key");
        assert!(error.to_string().contains("more than one relationship"), "{error}");
    }

    /// Deleting the relationship a related sort followed clears that sort and keeps filters.
    #[test]
    fn deleting_a_relationship_drops_a_sort_that_followed_it() {
        let json = r#"{
            "tables": [
                {"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"}],"rows":[["East",10],["West",20],["East",30]]},
                {"name":"Regions","columns":[{"name":"Region"},{"name":"SortKey"}],"rows":[["East",2],["West",1]]}
            ],
            "relationships": [{"from_table":"Sales","from_column":"Region","to_table":"Regions","to_column":"Region"}],
            "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.setFilter", json!({"table": "Sales", "column": "Region", "values": ["East"]})).expect("filter");
        s.execute("dataModel.sortByColumn", json!({"table": "Sales", "by_table": "Regions", "by_column": "SortKey"})).expect("related sort");
        s.execute(
            "dataModel.deleteRelationship",
            json!({"from_table": "Sales", "from_column": "Region", "to_table": "Regions", "to_column": "Region"}),
        )
        .expect("delete");
        let view = s.execute("dataModel.view", json!({"table": "Sales"})).expect("view");
        assert!(view["sort"].is_null(), "the sort followed the deleted relationship: {view}");
        assert_eq!(view["filters"][0]["column"], json!("Region"), "unrelated filters stay: {view}");
    }

    /// An untyped column with numeric rows defaults to Sum, like a declared numeric column.
    #[test]
    fn implicit_measures_sum_an_untyped_numeric_column() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10],[20],[30]]}],
            "relationships": [], "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.setShowImplicitMeasures", json!({"show": true})).expect("show implicit");
        let status = s.execute("dataModel.status", json!({})).expect("status");
        let names: Vec<&str> = status["implicit_measures"].as_array().expect("implicit").iter().filter_map(|m| m["name"].as_str()).collect();
        assert!(names.contains(&"Sum of Amount"), "{names:?}");
        let value = s.execute("dataModel.evaluate", json!({"measure": "Sum of Amount"})).expect("implicit sum");
        assert_eq!(value["value"], 60.0);
    }

    /// Currency text parses digit-for-digit into the scaled integer, including the i64 maximum.
    #[test]
    fn currency_text_converts_without_an_f64_intermediate() {
        let json = r#"{
            "tables": [{"name":"Money","columns":[{"name":"Amount","data_type":"String"}],
                        "rows":[["10.1234"],["900719925474.0993"],["922337203685477.5807"],["-10.12345"]]}],
            "relationships": [], "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.setColumnType", json!({"table": "Money", "column": "Amount", "data_type": "Currency"})).expect("currency");
        let view = s.execute("dataModel.view", json!({"table": "Money", "show_hidden": true})).expect("view");
        assert_eq!(view["rows"][0][0]["$currency"], json!(101_234), "10.1234 scales exactly: {view}");
        assert_eq!(view["rows"][1][0]["$currency"], json!(9_007_199_254_740_993_i64), "the low digit survives: {view}");
        assert_eq!(view["rows"][2][0]["$currency"], json!(9_223_372_036_854_775_807_i64), "the representable maximum loads: {view}");
        assert_eq!(view["rows"][3][0]["$currency"], json!(-101_235), "rounding stays half away from zero: {view}");

        // One hundredth beyond the max is rejected atomically.
        let over = r#"{"tables":[{"name":"Money","columns":[{"name":"Amount","data_type":"String"}],"rows":[["922337203685477.5808"]]}],"relationships":[],"measures":[]}"#;
        s.execute("dataModel.load", json!({"json": over})).expect("load");
        assert!(s.execute("dataModel.setColumnType", json!({"table": "Money", "column": "Amount", "data_type": "Currency"})).is_err());
        assert!(s.execute("dataModel.view", json!({"table": "Money"})).is_ok(), "the rejected conversion left the model usable");
    }

    /// Delete Measure checks the model revision the selection came from, so a replacement model
    /// with a same-named measure is not edited by a stale selection.
    #[test]
    fn a_delete_with_a_stale_revision_is_rejected() {
        let first = r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10],[20]]}],"relationships":[],"measures":[{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"}]}"#;
        let second = r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[30],[40]]}],"relationships":[],"measures":[{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"}]}"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": first})).expect("load");
        let revision = s.execute("dataModel.status", json!({})).expect("status")["revision"].as_u64().expect("revision");
        s.execute("dataModel.load", json!({"json": second})).expect("replace");
        let error = s.execute("dataModel.deleteMeasure", json!({"name": "Total", "revision": revision})).expect_err("stale selection");
        assert!(error.to_string().contains("changed since this measure was listed"), "{error}");
        assert_eq!(s.execute("dataModel.status", json!({})).expect("status")["measures"][0]["name"], "Total", "the replacement measure is untouched");
        let current = s.execute("dataModel.status", json!({})).expect("status")["revision"].as_u64().expect("revision");
        assert_ne!(current, revision, "loading the replacement bumped the revision");
        s.execute("dataModel.deleteMeasure", json!({"name": "Total", "revision": current})).expect("the current revision deletes");
        assert!(s.execute("dataModel.status", json!({})).expect("status")["measures"].as_array().expect("measures").is_empty());
    }

    /// Long currency mantissas round from their digits alone: a huge negative scale only rounds
    /// to zero when the significant digits are below half a stored unit, and a representable value
    /// with more than 38 significant digits still loads.
    #[test]
    fn long_currency_mantissas_round_without_an_f64_intermediate() {
        assert_eq!(parse_currency_text("500000000000000000000000000000000000001e-43"), Some(1), "0.5000…01 rounds to 1");
        let long = format!("1.{}1", "0".repeat(37));
        assert_eq!(parse_currency_text(&long), Some(10_000), "1.00…01 is the unit 10,000");
        assert_eq!(parse_currency_text("0.00005"), Some(1), "half rounds away from zero");
        assert_eq!(parse_currency_text("-0.00005"), Some(-1));
        assert_eq!(parse_currency_text("0.000049999"), Some(0), "below half rounds to zero");
        assert_eq!(parse_currency_text("1e-9999"), Some(0));
        assert_eq!(parse_currency_text("922337203685477.58075"), None, "rounding past the maximum is rejected");
        assert_eq!(parse_currency_text("-922337203685477.58075"), Some(i64::MIN), "i64::MIN is representable");

        let json = format!(
            r#"{{"tables":[{{"name":"Money","columns":[{{"name":"Amount","data_type":"String"}}],"rows":[["500000000000000000000000000000000000001e-43"],["{long}"]]}}],"relationships":[],"measures":[]}}"#
        );
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.setColumnType", json!({"table": "Money", "column": "Amount", "data_type": "Currency"})).expect("currency");
        let view = s.execute("dataModel.view", json!({"table": "Money"})).expect("view");
        assert_eq!(view["rows"][0][0]["$currency"], json!(1), "the 39-digit mantissa stores one unit: {view}");
        assert_eq!(view["rows"][1][0]["$currency"], json!(10_000), "the 39-digit unit value is representable: {view}");
    }

    /// Every model or metadata edit checks a supplied revision, so a cached selection cannot be
    /// applied to a replacement model with the same schema; a revision-guarded edit after an
    /// observable rollback is exported as an audit entry with `requires: ["revision"]`.
    #[test]
    fn revision_preconditions_cover_the_other_model_edits_and_rollback_journal_entries() {
        let first = r#"{
            "tables": [
                {"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"}],"rows":[["East",10],["West",20]]},
                {"name":"Regions","columns":[{"name":"Region"},{"name":"Manager"}],"rows":[["East","Ana"],["West","Bo"]]}
            ],
            "relationships": [{"from_table":"Sales","from_column":"Region","to_table":"Regions","to_column":"Region"}],
            "measures": [{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales","format":"0.0"}]
        }"#;
        let second = r#"{
            "tables": [
                {"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"}],"rows":[["North",30],["South",40]]},
                {"name":"Regions","columns":[{"name":"Region"},{"name":"Manager"}],"rows":[["North","Cy"],["South","Di"]]}
            ],
            "relationships": [{"from_table":"Sales","from_column":"Region","to_table":"Regions","to_column":"Region"}],
            "measures": [{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales","format":"0.0"}]
        }"#;
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"json": first})).expect("load");
        let opened = s.execute("dataModel.status", json!({})).expect("status");
        let stale = opened["revision"].as_u64().expect("revision");
        let column_type = opened["tables"][0]["columns"][1]["type"].clone();
        s.execute("dataModel.load", json!({"json": second})).expect("replace");
        for (id, params) in [
            ("dataModel.setFormat", json!({"name": "Total", "preset": "percent", "revision": stale})),
            (
                "dataModel.deleteRelationship",
                json!({"from_table": "Sales", "from_column": "Region", "to_table": "Regions", "to_column": "Region", "revision": stale}),
            ),
            (
                "dataModel.addRelationship",
                json!({"from_table": "Sales", "from_column": "Region", "to_table": "Regions", "to_column": "Region", "revision": stale}),
            ),
            ("dataModel.setColumnType", json!({"table": "Sales", "column": "Amount", "data_type": "Currency", "revision": stale})),
            ("dataModel.setColumnHidden", json!({"table": "Sales", "column": "Amount", "hidden": true, "revision": stale})),
            ("dataModel.setSummarizeBy", json!({"table": "Sales", "column": "Amount", "summarize_by": "Average", "revision": stale})),
            ("dataModel.addMeasure", json!({"name": "Double", "formula": "1", "revision": stale})),
        ] {
            let error = s.execute(id, params.clone()).expect_err("stale selection");
            assert!(error.to_string().contains("changed"), "{id}: {error}");
        }
        let status = s.execute("dataModel.status", json!({})).expect("status");
        assert_eq!(status["measures"][0]["format"], json!("0.0"), "the replacement measure is untouched");
        assert_eq!(status["relationships"].as_array().expect("relationships").len(), 1, "the replacement relationship is untouched");
        assert_eq!(status["tables"][0]["columns"][1]["type"], column_type, "the replacement column type is untouched");
        let current = status["revision"].as_u64().expect("revision");
        assert_ne!(current, stale, "the replacement load bumped the revision");

        // A group rollback bumps the revision without a journal entry; a revision-guarded edit
        // recorded after it is marked audit-only so replay does not advertise it as valid.
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"json": first})).expect("load");
        let token = s.group_begin("Draft").unwrap();
        s.execute("dataModel.updateMeasure", json!({"name": "Total", "formula": "SUM(Sales[Amount]) + 1"})).expect("update");
        s.group_rollback(token).unwrap();
        let now = s.execute("dataModel.status", json!({})).expect("status")["revision"].as_u64().expect("revision");
        s.execute("dataModel.deleteMeasure", json!({"name": "Total", "revision": now})).expect("delete");
        let records = s.journal_records();
        let delete = records.iter().find(|record| record["command"] == "dataModel.deleteMeasure").expect("delete record");
        assert_eq!(delete["replayable"], json!(false), "the rollback is not in the journal: {delete}");
        assert!(delete["requires"].as_array().expect("requires").contains(&json!("revision")), "{delete}");
        // A revision-guarded edit recorded without a rollback stays replayable.
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"json": first})).expect("load");
        let now = s.execute("dataModel.status", json!({})).expect("status")["revision"].as_u64().expect("revision");
        s.execute("dataModel.setFormat", json!({"name": "Total", "preset": "percent", "revision": now})).expect("set format");
        let record = s.journal_records().into_iter().rev().find(|record| record["command"] == "dataModel.setFormat").expect("format record");
        assert_eq!(record["replayable"], json!(true), "no rollback means the revision sequence replays: {record}");
        assert!(record.get("requires").is_none(), "{record}");
    }

    /// Journal audit metadata travels with its entry: clearing the public journal clears it too.
    #[test]
    fn journal_metadata_stays_attached_to_its_entry() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell": "A1", "input": "1"})).expect("edit");
        s.execute("dataModel.load", json!({"json": SALES_MODEL})).expect("load");
        s.execute("cell.set", json!({"cell": "A2", "input": "2"})).expect("edit");
        let records = s.journal_records();
        assert_eq!(records.len(), 3);
        assert_eq!(records[1]["command"], json!("dataModel.load"));
        assert_eq!(records[1]["replayable"], json!(false), "{records:?}");
        assert_eq!(records[1]["requires"], json!(["json"]), "the redacted load keeps its input requirement");
        assert_eq!(records[2]["replayable"], json!(true), "{records:?}");
        s.journal.clear();
        assert!(s.journal_records().is_empty(), "clearing the journal clears its audit metadata");
        assert_eq!(serde_json::to_value(&s.journal).expect("serialize"), json!([]));
    }

    /// A broken formula that still names a measure through its home table blocks rename/delete;
    /// an unrelated broken formula does not.
    #[test]
    fn a_broken_formula_with_a_qualified_measure_reference_blocks_rename_and_delete() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10],[20]]}],
            "relationships": [],
            "measures": [
                {"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"},
                {"name":"Broken","formula":"Missing[Value] + Sales[Total]","table":"Sales"},
                {"name":"Unrelated","formula":"Missing[Value] + 1","table":"Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let error = s.execute("dataModel.deleteMeasure", json!({"name": "Total"})).expect_err("qualified reference blocks delete");
        assert!(error.to_string().contains("Broken"), "{error}");
        let error =
            s.execute("dataModel.updateMeasure", json!({"name": "Total", "new_name": "Grand"})).expect_err("qualified reference blocks rename");
        assert!(error.to_string().contains("Broken"), "{error}");
        // Once the formula that names it is deleted, the unrelated broken formula does not block.
        s.execute("dataModel.deleteMeasure", json!({"name": "Broken"})).expect("delete Broken");
        s.execute("dataModel.deleteMeasure", json!({"name": "Total"})).expect("delete Total");
    }

    /// Update Measure checks the revision its draft was opened on against the current model.
    #[test]
    fn an_update_draft_with_a_stale_revision_is_rejected() {
        let first = r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10],[20]]}],"relationships":[],"measures":[{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"}]}"#;
        let second = r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[30],[40]]}],"relationships":[],"measures":[{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"}]}"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": first})).expect("load");
        let opened = s.execute("dataModel.status", json!({})).expect("status");
        let revision = opened["revision"].as_u64().expect("revision");
        // The replacement has the same tables, columns and measure formulas (the same status
        // schema) but different rows; only the revision distinguishes it.
        s.execute("dataModel.load", json!({"json": second})).expect("replace");
        let error = s.execute("dataModel.updateMeasure", json!({"name": "Total", "formula": "1", "revision": revision})).expect_err("stale draft");
        assert!(error.to_string().contains("changed while this draft was open"), "{error}");
        assert_eq!(s.execute("dataModel.evaluate", json!({"measure": "Total"})).expect("unchanged")["value"], 70.0, "the replacement is untouched");
        let current = s.execute("dataModel.status", json!({})).expect("status")["revision"].as_u64().expect("revision");
        assert_ne!(current, revision, "loading another model bumps the revision");
        s.execute("dataModel.updateMeasure", json!({"name": "Total", "formula": "1", "revision": current})).expect("current revision");
        // View-state changes do not invalidate a draft.
        let before = s.execute("dataModel.status", json!({})).expect("status")["revision"].as_u64().expect("revision");
        s.execute("dataModel.setFilter", json!({"table": "Sales", "column": "Amount", "values": ["30"]})).expect("filter");
        assert_eq!(s.execute("dataModel.status", json!({})).expect("status")["revision"].as_u64(), Some(before));
    }

    /// ISO text converts in the DAX calendar: 1900-02-28 is serial 60; the fictitious 1900-02-29
    /// does not exist.
    #[test]
    fn text_dates_convert_in_the_dax_calendar() {
        let json = r#"{
            "tables": [{"name":"Dates","columns":[{"name":"Date","data_type":"String"}],"rows":[["1900-02-28"],["1900-03-01"]]}],
            "relationships": [], "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.setColumnType", json!({"table": "Dates", "column": "Date", "data_type": "DateTime"})).expect("to dates");
        let view = s.execute("dataModel.view", json!({"table": "Dates"})).expect("view");
        assert_eq!(view["rows"][0][0]["$dateTime"].as_f64(), Some(60.0), "1900-02-28 is DAX serial 60: {view}");
        assert_eq!(view["rows"][1][0]["$dateTime"].as_f64(), Some(61.0), "1900-03-01 is serial 61: {view}");
        assert_eq!(view["text_rows"][0][0], json!("1900-02-28"), "serial 60 paints as 1900-02-28: {view}");
        let leap = r#"{"tables":[{"name":"Dates","columns":[{"name":"Date","data_type":"String"}],"rows":[["1900-02-29"]]}],"relationships":[],"measures":[]}"#;
        s.execute("dataModel.load", json!({"json": leap})).expect("load");
        assert!(
            s.execute("dataModel.setColumnType", json!({"table": "Dates", "column": "Date", "data_type": "DateTime"})).is_err(),
            "1900-02-29 is not a real date"
        );
    }

    /// A model command recorded inside a group that later rolls back is an audit entry that
    /// replay skips: the discarded addition no longer collides with a later unguarded addition.
    #[test]
    fn a_rolled_back_model_group_marks_its_journal_entries_discarded() {
        let model = r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10],[20]]}],"relationships":[],"measures":[{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"}]}"#;
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"json": model})).expect("load");
        let token = s.group_begin("Draft").unwrap();
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1"})).expect("add inside the group");
        s.group_rollback(token).unwrap();
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1"})).expect("the rolled-back add is gone, so the same add succeeds");

        let records = s.journal_records();
        let adds: Vec<_> = records.iter().filter(|record| record["command"] == "dataModel.addMeasure").collect();
        assert_eq!(adds.len(), 2, "{records:?}");
        assert_eq!(adds[0]["replayable"], json!(false), "the discarded edit must not advertise replay: {records:?}");
        assert_eq!(adds[0]["requires"], json!(["rollback"]), "{records:?}");
        assert_eq!(adds[1]["replayable"], json!(true), "the later unguarded add replays after the skipped entry: {records:?}");

        // Replay the journal as a consumer would: supply the load input, skip discarded entries,
        // and run the rest in order. The replay reaches the live model without a duplicate error.
        let mut replay = Session::new();
        replay.new_workbook();
        for record in &records {
            let requires: Vec<&str> =
                record.get("requires").and_then(Json::as_array).map(|items| items.iter().filter_map(Json::as_str).collect()).unwrap_or_default();
            if requires.contains(&"rollback") {
                continue;
            }
            let id = record["command"].as_str().expect("command");
            let params = if id == "dataModel.load" && requires.contains(&"json") { json!({"json": model}) } else { record["params"].clone() };
            replay.execute(id, params).unwrap_or_else(|error| panic!("{id}: {error}"));
        }
        assert_eq!(
            replay.execute("dataModel.status", json!({})).expect("replay status")["measures"],
            s.execute("dataModel.status", json!({})).expect("live status")["measures"],
            "the replayed model matches the live model"
        );
    }

    /// A rollback boundary is a journal sequence, so eviction of the oldest entries between the
    /// group's start and its rollback still marks the group's retained model commands.
    #[test]
    fn a_rollback_boundary_survives_journal_eviction() {
        let model = r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10],[20]]}],"relationships":[],"measures":[{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"}]}"#;
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"json": model})).expect("load");
        // Fill the journal near its 10,000-entry cap before the group opens.
        for step in 0..6_000 {
            s.execute("cell.set", json!({"cell": "A1", "input": step.to_string()})).expect("edit");
        }
        let token = s.group_begin("Mine").unwrap();
        // Capture the boundary before eviction: this is the case a vector offset could no longer
        // find after the oldest entries were pushed out.
        s.execute("dataModel.setFormat", json!({"name": "Total", "format": "0.0"})).expect("first model command captures the boundary");
        for step in 0..5_000 {
            s.execute("cell.set", json!({"cell": "A1", "input": step.to_string()})).expect("edit");
        }
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1"})).expect("add inside the group");
        s.group_rollback(token).unwrap();
        let record = s.journal_records().into_iter().find(|record| record["command"] == "dataModel.addMeasure").expect("the retained model command");
        assert_eq!(record["replayable"], json!(false), "{record}");
        assert!(record["requires"].as_array().expect("requires").contains(&json!("rollback")), "{record}");
    }

    /// Clearing the journal does not lose a boundary captured before it: the sequence counter keeps
    /// advancing, so a model command recorded after the clear is still inside the group.
    #[test]
    fn a_rollback_boundary_survives_journal_clear() {
        let model = r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10],[20]]}],"relationships":[],"measures":[{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"}]}"#;
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"json": model})).expect("load");
        let token = s.group_begin("Mine").unwrap();
        s.execute("dataModel.setFormat", json!({"name": "Total", "format": "0.0"})).expect("capture the boundary");
        s.journal.clear();
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1"})).expect("add after the clear");
        s.group_rollback(token).unwrap();
        let record = s.journal_records().into_iter().find(|record| record["command"] == "dataModel.addMeasure").expect("the retained model command");
        assert_eq!(record["replayable"], json!(false), "{record}");
        assert!(record["requires"].as_array().expect("requires").contains(&json!("rollback")), "{record}");
    }

    /// DAX's early serials use the DAX calendar, not the worksheet's day 0 / fictitious day.
    #[test]
    fn dax_early_serials_use_the_dax_calendar_under_date_formats() {
        for (serial, expected) in [
            (0.0, "1899-12-30"),
            (0.5, "1899-12-30"),
            (1.0, "1899-12-31"),
            (1.5, "1899-12-31"),
            (59.0, "1900-02-27"),
            (60.0, "1900-02-28"),
            (61.0, "1900-03-01"),
            (-1.0, "-1"),
        ] {
            assert_eq!(display_scalar(&Scalar::DateTime(serial), Some("yyyy-mm-dd")), expected, "serial {serial}");
        }
        // The selected format controls date order and time precision; numeric and elapsed-time
        // sections keep their normal rendering path.
        assert_eq!(display_scalar(&Scalar::DateTime(1.0), Some("dd/mm/yyyy")), "31/12/1899");
        assert_eq!(display_scalar(&Scalar::DateTime(0.5), Some("yyyy-mm-dd hh:mm")), "1899-12-30 12:00");
        assert_eq!(display_scalar(&Scalar::DateTime(1.5), Some("dd/mm/yyyy hh:mm:ss")), "31/12/1899 12:00:00");
        assert_eq!(display_scalar(&Scalar::DateTime(1.0), Some("[>=2]yyyy-mm-dd;0.0")), "1.0");
        assert_eq!(display_scalar(&Scalar::DateTime(1.5), Some("[h]:mm")), "36:00");
        // A value that rounds up to the next day carries the DAX calendar date with the clock.
        let almost_one = 1.0 - 0.25 / 86_400.0;
        assert_eq!(display_scalar(&Scalar::DateTime(almost_one), Some("yyyy-mm-dd hh:mm:ss")), "1899-12-31 00:00:00");
        // Numeric formats keep the serial and never reflect a negative date into a positive one.
        assert_eq!(display_scalar(&Scalar::DateTime(-1.0), Some("0.0")), "-1.0");
        // The early-date correction keeps the real Gregorian weekday, not the worksheet's
        // fictitious pre-March-1900 weekday.
        assert_eq!(display_scalar(&Scalar::DateTime(2.0), Some("dddd yyyy-mm-dd")), "Monday 1900-01-01");
        assert_eq!(display_scalar(&Scalar::DateTime(60.0), Some("dddd yyyy-mm-dd")), "Wednesday 1900-02-28");
        // An explicit DAX date is valid even under the B2 Hijri calendar's worksheet day-60 guard.
        assert_ne!(display_scalar(&Scalar::DateTime(60.0), Some("B2yyyy-mm-dd")), "########");
        assert_eq!(display_scalar(&Scalar::DateTime(60.0), Some("B2hh:mm")), "00:00");
    }

    /// The DAX early serials round-trip through text: converting DateTime(0)/DateTime(1) to String
    /// and back to DateTime keeps the supported epoch dates, while impossible and pre-epoch dates
    /// stay rejected.
    #[test]
    fn dax_early_serials_round_trip_through_iso_text() {
        for serial in [0.0, 1.0] {
            let text = scalar_text(&Scalar::DateTime(serial));
            assert_eq!(ModelType::DateTime.convert(&Scalar::String(text.clone())), Some(Scalar::DateTime(serial)), "{text}");
        }
        assert_eq!(ModelType::DateTime.convert(&Scalar::String("1899-12-29".into())), None);
        assert_eq!(ModelType::DateTime.convert(&Scalar::String("1900-02-29".into())), None);
        assert!(ModelType::DateTime.convert(&Scalar::String("9999-12-31 23:59:59".into())).is_some());
        assert_eq!(
            ModelType::DateTime.convert(&Scalar::String("9999-12-31 23:59:59.999999999".into())),
            None,
            "a time that rounds the serial outside the calendar is rejected"
        );
    }

    /// DateTime -> String conversion keeps subsecond precision and parses back to the serial.
    #[test]
    fn datetime_string_conversion_preserves_subseconds() {
        let serial = 45292.000005787035;
        let Some(Scalar::String(text)) = ModelType::String.convert(&Scalar::DateTime(serial)) else { panic!("DateTime to String") };
        assert_eq!(text, "2024-01-01 00:00:00.5");
        let Some(Scalar::DateTime(back)) = ModelType::DateTime.convert(&Scalar::String(text)) else { panic!("String to DateTime") };
        assert!((back - serial).abs() < 1e-9, "serial {serial} came back as {back}");
    }

    /// Loaded names with surrounding spaces stay distinct in measure, table and column lookups.
    #[test]
    fn identifiers_preserve_loaded_whitespace() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [
                {"name":"Total","formula":"1","table":"Sales"},
                {"name":" Total ","formula":"2","table":"Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.deleteMeasure", json!({"name": " Total "})).expect("delete the spaced measure");
        let status = s.execute("dataModel.status", json!({})).unwrap();
        let names: Vec<_> = status["measures"].as_array().unwrap().iter().filter_map(|m| m["name"].as_str()).collect();
        assert_eq!(names, ["Total"], "the unsuffixed measure survives: {status}");
        assert!(s.execute("dataModel.deleteMeasure", json!({"name": "Missing "})).is_err());
    }

    /// Find keeps trailing spaces in its query instead of trimming them.
    #[test]
    fn find_preserves_query_whitespace() {
        let json = r#"{
            "tables": [{"name":"T","columns":[{"name":"Value"}],"rows":[["East"],["East "]]}],
            "relationships": [], "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let found = s.execute("dataModel.find", json!({"query": "East "})).expect("find with trailing space");
        assert_eq!(found["matches"].as_array().map(Vec::len), Some(1), "{found}");
        assert_eq!(found["matches"][0]["row"], json!(1), "{found}");
        assert!(s.execute("dataModel.find", json!({"query": "   "})).is_err());
    }

    /// A related sort remembers the selected relationship's other endpoint, so deleting an
    /// unrelated relationship keeps it and deleting that relationship clears it.
    #[test]
    fn related_sort_keeps_its_relationship_identity() {
        let json = r#"{
            "tables": [
                {"name":"Sales","columns":[{"name":"Key1"},{"name":"Key2"}],"rows":[["a","x"]]},
                {"name":"Regions","columns":[{"name":"Region"},{"name":"Alt"},{"name":"SortKey"}],"rows":[["a","x",1]]}
            ],
            "relationships": [
                {"from_table":"Sales","from_column":"Key1","to_table":"Regions","to_column":"Region"},
                {"from_table":"Sales","from_column":"Key2","to_table":"Regions","to_column":"Alt"}
            ],
            "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.sortByColumn", json!({"table":"Sales","by_table":"Regions","by_column":"SortKey","column":"Key1"})).expect("sort");
        s.execute("dataModel.deleteRelationship", json!({"from_table":"Sales","from_column":"Key2","to_table":"Regions","to_column":"Alt"}))
            .expect("delete unrelated");
        let view = s.execute("dataModel.view", json!({"table":"Sales"})).expect("view");
        assert!(view["sort"].is_object(), "an unrelated relationship deletion keeps the sort: {view}");
        s.execute("dataModel.deleteRelationship", json!({"from_table":"Sales","from_column":"Key1","to_table":"Regions","to_column":"Region"}))
            .expect("delete chosen");
        let view = s.execute("dataModel.view", json!({"table":"Sales"})).expect("view");
        assert!(view["sort"].is_null(), "deleting the chosen relationship clears the sort: {view}");
    }

    /// A cycle among bindable measures is rejected even while another measure already fails to
    /// bind, so the model does not accept a new cycle that only surfaces after repairing it.
    #[test]
    fn a_cycle_is_rejected_while_another_measure_is_broken() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [
                {"name":"Broken","formula":"SUM(Missing[Amount])","table":"Sales"},
                {"name":"A","formula":"1","table":"Sales"},
                {"name":"B","formula":"2","table":"Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.updateMeasure", json!({"name": "B", "formula": "[A] + 1"})).expect("a dependency on A is valid");
        let error = s.execute("dataModel.updateMeasure", json!({"name": "A", "formula": "[B] + 1"})).expect_err("cycle must be rejected");
        assert!(error.to_string().contains("cycle"), "{error}");
        let status = s.execute("dataModel.status", json!({})).unwrap();
        let a = status["measures"].as_array().unwrap().iter().find(|m| m["name"] == json!("A")).unwrap();
        assert_eq!(a["formula"], json!("1"), "the rejected cycle left the model untouched");
    }

    /// A new cycle is rejected even when another cycle already exists, and repairing one is allowed.
    #[test]
    fn a_new_cycle_is_rejected_while_an_existing_cycle_remains() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [
                {"name":"A","formula":"[B]","table":"Sales"},
                {"name":"B","formula":"[A]","table":"Sales"},
                {"name":"C","formula":"1","table":"Sales"},
                {"name":"D","formula":"[C]","table":"Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let error = s.execute("dataModel.updateMeasure", json!({"name":"C","formula":"[D]"})).expect_err("new cycle must be rejected");
        assert!(error.to_string().contains("cycle"), "{error}");
        s.execute("dataModel.updateMeasure", json!({"name":"A","formula":"1"})).expect("repairing the existing cycle is allowed");
    }

    /// DATEDIFF's bare interval keyword is not a measure reference; a bracketed one is.
    #[test]
    fn a_broken_formula_datediff_interval_does_not_block_measure_edit() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [
                {"name":"MONTH","formula":"1","table":"Sales"},
                {"name":"Broken","formula":"Missing[Value] + DATEDIFF(DATE(2024,1,1),DATE(2024,2,1),MONTH)","table":"Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.deleteMeasure", json!({"name":"MONTH"})).expect("the interval keyword is not a reference");
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [
                {"name":"MONTH","formula":"1","table":"Sales"},
                {"name":"Broken","formula":"Missing[Value] + DATEDIFF(DATE(2024,1,1),DATE(2024,2,1),[MONTH])","table":"Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let error = s.execute("dataModel.deleteMeasure", json!({"name":"MONTH"})).expect_err("bracketed reference still blocks");
        assert!(error.to_string().contains("MONTH"), "{error}");
        let convert = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [
                {"name":"INTEGER","formula":"1","table":"Sales"},
                {"name":"Broken","formula":"Missing[Value] + CONVERT(1, INTEGER)","table":"Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": convert})).expect("load");
        s.execute("dataModel.deleteMeasure", json!({"name":"INTEGER"})).expect("CONVERT's type keyword is not a reference");
        let bracketed = convert.replace("CONVERT(1, INTEGER)", "CONVERT(1, [INTEGER])");
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": bracketed})).expect("load");
        let error = s.execute("dataModel.deleteMeasure", json!({"name":"INTEGER"})).expect_err("bracketed CONVERT type still blocks");
        assert!(error.to_string().contains("INTEGER"), "{error}");
        let order = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [
                {"name":"DESC","formula":"1","table":"Sales"},
                {"name":"Broken","formula":"Missing[Value] + COUNTROWS(TOPN(1, Sales, Sales[Amount], DESC))","table":"Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": order})).expect("load");
        s.execute("dataModel.deleteMeasure", json!({"name":"DESC"})).expect("order keyword is not a reference");
        let bracketed = order.replace(", DESC)", ", [DESC])");
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": bracketed})).expect("load");
        let error = s.execute("dataModel.deleteMeasure", json!({"name":"DESC"})).expect_err("bracketed order reference still blocks");
        assert!(error.to_string().contains("DESC"), "{error}");
    }

    /// A related row whose join cell is missing joins as BLANK instead of being skipped.
    #[test]
    fn a_related_sort_joins_a_missing_key_cell_as_blank() {
        let json = r#"{
            "tables": [
                {"name":"A","columns":[{"name":"K"}],"rows":[[null],[1]]},
                {"name":"B","columns":[{"name":"Sort"},{"name":"K"}],"rows":[["z"],["a",1]]}
            ],
            "relationships": [{"from_table":"A","from_column":"K","to_table":"B","to_column":"K"}],
            "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.sortByColumn", json!({"table":"A","by_table":"B","by_column":"Sort"})).expect("sort");
        let view = s.execute("dataModel.view", json!({"table":"A"})).expect("view");
        assert_eq!(view["row_numbers"], json!([1, 0]), "{view}");
    }

    /// A repeated related key uses the first matching row, as RELATED does.
    #[test]
    fn a_related_sort_keeps_the_first_row_for_a_duplicate_key() {
        let json = r#"{
            "tables": [
                {"name":"A","columns":[{"name":"K"}],"rows":[[1],[2]]},
                {"name":"B","columns":[{"name":"K"},{"name":"Sort"}],"rows":[[1,"a"],[2,"b"],[1,"z"]]}
            ],
            "relationships": [{"from_table":"A","from_column":"K","to_table":"B","to_column":"K"}],
            "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.sortByColumn", json!({"table":"A","by_table":"B","by_column":"Sort"})).expect("sort");
        let view = s.execute("dataModel.view", json!({"table":"A"})).expect("view");
        assert_eq!(view["row_numbers"], json!([0, 1]), "{view}");
    }

    /// A related row whose sort column cell is missing maps to BLANK instead of skipping the row.
    #[test]
    fn a_ragged_related_sort_cell_maps_to_blank() {
        let json = r#"{
            "tables": [
                {"name":"A","columns":[{"name":"K"}],"rows":[[1],[2]]},
                {"name":"B","columns":[{"name":"K"},{"name":"Sort"}],"rows":[[1,null],[2]]}
            ],
            "relationships": [{"from_table":"A","from_column":"K","to_table":"B","to_column":"K"}],
            "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.sortByColumn", json!({"table":"A","by_table":"B","by_column":"Sort"})).expect("sort");
        let view = s.execute("dataModel.view", json!({"table":"A"})).expect("view");
        assert_eq!(view["row_numbers"], json!([0, 1]), "{view}");
    }

    /// NaN related keys never join (relationship lookups refuse them) and sort as BLANK.
    #[test]
    fn a_nan_related_sort_key_maps_to_blank() {
        let json = r#"{
            "tables": [
                {"name":"A","columns":[{"name":"K"}],"rows":[[{"$decimal":"NaN"}],[1]]},
                {"name":"B","columns":[{"name":"K"},{"name":"Sort"}],"rows":[[{"$decimal":"NaN"},"z"],[1,"a"]]}
            ],
            "relationships": [{"from_table":"A","from_column":"K","to_table":"B","to_column":"K"}],
            "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.sortByColumn", json!({"table":"A","by_table":"B","by_column":"Sort"})).expect("sort");
        let view = s.execute("dataModel.view", json!({"table":"A"})).expect("view");
        assert_eq!(view["row_numbers"], json!([0, 1]), "{view}");
    }

    /// An orphan related key also sorts as BLANK, matching the repository's RELATED rule.
    #[test]
    fn an_unmatched_related_sort_key_maps_to_blank() {
        let json = r#"{
            "tables": [
                {"name":"A","columns":[{"name":"K"}],"rows":[[1],[2]]},
                {"name":"B","columns":[{"name":"K"},{"name":"Sort"}],"rows":[[1,null]]}
            ],
            "relationships": [{"from_table":"A","from_column":"K","to_table":"B","to_column":"K"}],
            "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.sortByColumn", json!({"table":"A","by_table":"B","by_column":"Sort"})).expect("sort");
        let view = s.execute("dataModel.view", json!({"table":"A"})).expect("view");
        assert_eq!(view["row_numbers"], json!([0, 1]), "{view}");
    }

    /// Missing cells sort as BLANK, matching how `cell` paints them and the evaluator reads them.
    #[test]
    fn missing_cells_sort_as_blank() {
        let json = r#"{
            "tables": [{"name":"T","columns":[{"name":"Value"}],"rows":[[null],[]]}],
            "relationships": [], "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.sortTable", json!({"table": "T", "column": "Value"})).expect("sort");
        let view = s.execute("dataModel.view", json!({"table": "T"})).expect("view");
        assert_eq!(view["row_numbers"], json!([0, 1]), "{view}");
    }

    /// DATATABLE type keywords in a broken formula are not measure references; bracketed ones are.
    #[test]
    fn a_broken_formula_datatable_type_does_not_block_measure_edit() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [
                {"name":"INTEGER","formula":"1","table":"Sales"},
                {"name":"Broken","formula":"Missing[Value] + COUNTROWS(DATATABLE(\"N\", INTEGER, {{1}}))","table":"Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.deleteMeasure", json!({"name":"INTEGER"})).expect("the type keyword is not a reference");
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [
                {"name":"INTEGER","formula":"1","table":"Sales"},
                {"name":"Broken","formula":"Missing[Value] + [INTEGER]","table":"Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let error = s.execute("dataModel.deleteMeasure", json!({"name":"INTEGER"})).expect_err("bracketed reference still blocks");
        assert!(error.to_string().contains("INTEGER"), "{error}");
    }

    /// A broken formula whose bare name is a local VAR does not reference the measure.
    #[test]
    fn a_broken_formula_local_variable_does_not_block_measure_edit() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [
                {"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"},
                {"name":"Broken","formula":"VAR Total = 1 RETURN Total + SUM(Missing[Amount])","table":"Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.updateMeasure", json!({"name": "Total", "new_name": "Grand"})).expect("a local variable is not a reference");
    }

    /// A content-only no-op model edit still advances the revision, so rolling its group back
    /// marks later revision-guarded journal entries as non-replayable.
    #[test]
    fn rollback_of_a_noop_model_edit_still_marks_revision_divergence() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"}]
        }"#;
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let token = s.group_begin("No-op").unwrap();
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1"})).expect("add");
        s.execute("dataModel.deleteMeasure", json!({"name": "Extra"})).expect("delete");
        s.group_rollback(token).unwrap();
        let revision = s.execute("dataModel.status", json!({})).unwrap()["revision"].as_u64().expect("revision");
        s.execute("dataModel.updateMeasure", json!({"name": "Total", "formula": "2", "revision": revision})).unwrap();
        let record = s.journal_records().into_iter().rev().find(|r| r["command"] == "dataModel.updateMeasure").unwrap();
        assert!(record["requires"].as_array().unwrap().contains(&json!("revision")), "{record}");
    }

    /// A rollback also marks existing revision-guarded records from another workbook whose
    /// revision prerequisite disappeared.
    #[test]
    fn rollback_marks_existing_guarded_records_from_another_workbook() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10]]}],
            "relationships": [],
            "measures": [{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"}]
        }"#;
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let token = s.group_begin("A").unwrap();
        s.execute("dataModel.updateMeasure", json!({"name": "Total"})).expect("advance revision");
        let revision = s.execute("dataModel.status", json!({})).unwrap()["revision"].as_u64().expect("revision");
        s.new_workbook();
        s.execute("dataModel.deleteMeasure", json!({"name": "Total", "revision": revision})).expect("guarded delete from B");
        s.group_rollback(token).unwrap();
        let record = s.journal_records().into_iter().rev().find(|r| r["command"] == "dataModel.deleteMeasure").expect("delete record");
        assert!(record["requires"].as_array().unwrap().contains(&json!("revision")), "{record}");
    }

    /// Date-table marking rejects a string date that carries a time of day without mutating the model.
    #[test]
    fn date_table_mark_rejects_noon_strings() {
        let json = r#"{
            "tables": [{"name":"Dates","columns":[{"name":"Date","data_type":"DateTime"}],"rows":[["2024-01-01 12:00:00"]]}],
            "relationships": [], "measures": []
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let before = s.execute("dataModel.status", json!({})).unwrap();
        let error = s.execute("dataModel.markDateTable", json!({"table":"Dates","column":"Date"})).expect_err("noon is not a date-only value");
        assert!(error.to_string().contains("time of day"), "{error}");
        let after = s.execute("dataModel.status", json!({})).unwrap();
        assert_eq!(after["revision"], before["revision"], "rejected mark leaves the revision unchanged");
        assert!(after["tables"][0]["date_column"].is_null(), "{after}");
    }

    /// A pivot's measure format applies only to value cells, not group-key cells.
    #[test]
    fn pivot_display_formats_only_value_cells() {
        let json = r#"{
            "tables": [{"name":"Sales","columns":[{"name":"Year"},{"name":"Amount"}],"rows":[[2024,1000],[2024,1024]]}],
            "relationships": [], "measures": [{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales","format":"$#,##0.00"}]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let pivot = s.execute("dataModel.pivot", json!({"measure": "Total", "rows": ["Sales[Year]"]})).expect("pivot");
        assert_eq!(pivot["display_rows"][0][0], json!("2024"), "the group key stays plain: {pivot}");
        assert_eq!(pivot["display_rows"][0][1], json!("$2,024.00"), "the value cell is formatted: {pivot}");
    }

    /// A Currency converts to Double with one rounding step from the exact ratio: the direct
    /// conversion agrees with converting the amount through its String text. `cents as f64 /
    /// 10_000.0` double-rounds 14_411_518_807_587 major units to 14_411_518_807_587.002.
    #[test]
    fn a_large_currency_converts_to_double_like_its_string_text() {
        let json = r#"{
            "tables": [{"name":"Money","columns":[{"name":"Amount","data_type":"String"}],"rows":[["14411518807587"]]}],
            "relationships": [], "measures": []
        }"#;
        let convert = |types: &[&str]| {
            let mut s = Session::new();
            s.execute("dataModel.load", json!({"json": json})).expect("load");
            s.execute("dataModel.setColumnType", json!({"table": "Money", "column": "Amount", "data_type": "Currency"})).expect("currency");
            for data_type in types {
                s.execute("dataModel.setColumnType", json!({"table": "Money", "column": "Amount", "data_type": data_type})).expect(data_type);
            }
            s.execute("dataModel.view", json!({"table": "Money"})).expect("view")
        };
        let direct = convert(&["Double"]);
        assert_eq!(direct["rows"][0][0], json!(14_411_518_807_587.0), "the direct conversion keeps every digit: {direct}");
        let through_text = convert(&["String", "Double"]);
        assert_eq!(through_text["rows"][0][0], direct["rows"][0][0], "direct and through-String agree: {through_text}");
    }

    /// A Currency column and the Double column converted from it hold the same amount: the
    /// formula coercion rounds the major units once, like the column conversion, so a comparison
    /// between them is true.
    #[test]
    fn a_currency_column_equals_its_converted_double_column() {
        let json = r#"{
            "tables": [{"name":"Money","columns":[
                {"name":"Amount","data_type":"Currency"},
                {"name":"Converted","data_type":"Currency"}],
                "rows":[[{"$currency":144115188075870000},{"$currency":144115188075870000}]]}],
            "relationships": [],
            "measures": [{"name":"Same","formula":"SUMX(Money, IF(Money[Amount] = Money[Converted], 1, 0))","table":"Money"}]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        s.execute("dataModel.setColumnType", json!({"table": "Money", "column": "Converted", "data_type": "Double"})).expect("double");
        let view = s.execute("dataModel.view", json!({"table": "Money"})).expect("view");
        assert_eq!(view["rows"][0][1], json!(14_411_518_807_587.0), "the converted column keeps every digit: {view}");
        let equal = s.execute("dataModel.evaluate", json!({"measure": "Same"})).expect("compare");
        assert_eq!(equal["value"], json!(1.0), "the Currency column equals its converted Double: {equal}");
        let sum = s.execute("dataModel.evaluate", json!({"formula": "SUM(Money[Amount])"})).expect("sum");
        assert_eq!(sum["value"], json!(14_411_518_807_587.0), "the aggregate over the Currency column rounds once too: {sum}");
    }

    /// ISO date fields are decimal digits: `parse` would accept a leading `+`, so a `+1` month or
    /// day is refused instead of becoming January 1, without changing the column.
    #[test]
    fn iso_date_fields_must_be_decimal_digits() {
        for bad in ["2024-+1-01", "2024-01-+1"] {
            let json = format!(
                r#"{{"tables":[{{"name":"Dates","columns":[{{"name":"Date","data_type":"String"}}],"rows":[["{bad}"]]}}],"relationships":[],"measures":[]}}"#
            );
            let mut s = Session::new();
            s.execute("dataModel.load", json!({"json": json})).expect("load");
            assert!(
                s.execute("dataModel.setColumnType", json!({"table": "Dates", "column": "Date", "data_type": "DateTime"})).is_err(),
                "{bad} is not an ISO date"
            );
            let status = s.execute("dataModel.status", json!({})).expect("status");
            assert_eq!(status["tables"][0]["columns"][0]["type"], json!("String"), "the column is unchanged: {status}");
        }
        let ok = r#"{"tables":[{"name":"Dates","columns":[{"name":"Date","data_type":"String"}],"rows":[["2024-01-01"]]}],"relationships":[],"measures":[]}"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": ok})).expect("load");
        s.execute("dataModel.setColumnType", json!({"table": "Dates", "column": "Date", "data_type": "DateTime"})).expect("2024-01-01 converts");
    }

    /// Bracket clauses run to their closing `]` when splitting format sections, as the number
    /// format parser reads them; an unclosed `[` stays a literal and `;` still separates.
    #[test]
    fn decimal_adjustments_keep_bracketed_clauses_intact() {
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": SALES_MODEL})).expect("load");
        s.execute("dataModel.setFormat", json!({"name": "Total", "format": "[$x;1.0]0"})).expect("bracket format");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total", "decimals": -1})).expect("decrease");
        assert_eq!(measure(&status, "Total")["format"], json!("[$x;1.0]0"), "decreasing at zero decimals keeps the code");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total", "decimals": 1})).expect("increase");
        assert_eq!(measure(&status, "Total")["format"], json!("[$x;1.0]0.0"), "the numeric placeholder gains a decimal place");
        s.execute("dataModel.setFormat", json!({"name": "Total", "format": "[0;0"})).expect("unclosed bracket");
        let status = s.execute("dataModel.setFormat", json!({"name": "Total", "decimals": 1})).expect("increase unclosed");
        assert_eq!(measure(&status, "Total")["format"], json!("[0;0.0"), "an unclosed bracket is a literal, so `;` still splits");
    }

    /// An update that supplies a formula must bind the edited measure; a replacement broken
    /// formula is rejected even when that measure was already broken before.
    #[test]
    fn updating_a_formula_requires_the_edited_measure_to_bind() {
        let json = r#"{
            "tables": [
                {"name": "Sales", "columns": [{"name": "Amount"}], "rows": [[1]]},
                {"name": "Other", "columns": [{"name": "B"}], "rows": [[2]]}
            ],
            "relationships": [],
            "measures": [{"name": "Bad", "formula": "SUM(Missing[A])", "table": "Sales"}]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let error = s
            .execute("dataModel.updateMeasure", json!({"name": "Bad", "formula": "SUM(Other[B])"}))
            .expect_err("the replacement formula does not bind either");
        assert!(error.to_string().contains("does not bind"), "{error}");
        let status = s.execute("dataModel.updateMeasure", json!({"name": "Bad", "format": "0.00"})).expect("format-only edit keeps the broken formula");
        assert_eq!(measure(&status, "Bad")["format"], json!("0.00"));
        let status = s.execute("dataModel.updateMeasure", json!({"name": "Bad", "formula": "SUM(Sales[Amount])"})).expect("repairing binds");
        assert_eq!(measure(&status, "Bad")["formula"], json!("SUM(Sales[Amount])"));
    }

    /// A broken formula's dependency scan uses the binder's keyword slots: a measure named
    /// `Direction` in TOPN's order slot is still a reference, `ASC` there is a keyword, and
    /// RANKX's order slot (3) is separate from its keyword ties slot (4).
    #[test]
    fn broken_formula_dependency_scans_match_binder_keyword_slots() {
        let json = r#"{
            "tables": [{"name": "Sales", "columns": [{"name": "Amount"}], "rows": [[1]]}],
            "relationships": [],
            "measures": [
                {"name": "Direction", "formula": "1", "table": "Sales"},
                {"name": "ASC", "formula": "1", "table": "Sales"},
                {"name": "Consumer", "formula": "Missing[Value] + COUNTROWS(TOPN(1, Sales, Sales[Amount], Direction))", "table": "Sales"},
                {"name": "Keyword", "formula": "Missing[Value] + COUNTROWS(TOPN(1, Sales, Sales[Amount], ASC))", "table": "Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let error = s.execute("dataModel.deleteMeasure", json!({"name": "Direction"})).expect_err("TOPN's order slot references the measure");
        assert!(error.to_string().contains("Consumer"), "{error}");
        s.execute("dataModel.deleteMeasure", json!({"name": "ASC"})).expect("ASC is TOPN's order keyword"); 

        let json = r#"{
            "tables": [{"name": "Sales", "columns": [{"name": "Amount"}], "rows": [[1]]}],
            "relationships": [],
            "measures": [
                {"name": "Direction", "formula": "1", "table": "Sales"},
                {"name": "Order", "formula": "Missing[Value] + RANKX(Sales, Sales[Amount], 42, Direction)", "table": "Sales"},
                {"name": "Ties", "formula": "Missing[Value] + RANKX(Sales, Sales[Amount], 42, 0, Direction)", "table": "Sales"}
            ]
        }"#;
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"json": json})).expect("load");
        let error = s.execute("dataModel.deleteMeasure", json!({"name": "Direction"})).expect_err("RANKX's order slot references the measure");
        let text = error.to_string();
        assert!(text.contains("Order"), "{text}");
        assert!(!text.contains("Ties"), "RANKX's ties slot is a keyword, not a reference: {text}");
    }
}
