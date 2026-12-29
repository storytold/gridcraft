//! Data Model (Power Pivot prototype) commands: load a JSON model, edit its measures and
//! relationships, evaluate DAX, and group a measure into a pivot-shaped table.
//!
//! The editing commands mutate `Session::dax_model` / `Session::dax_view` / `Session::dax_metadata`
//! — application state, not the workbook — so they record no undo step; each one revalidates the
//! whole model through [`DataModel::parse_formulas`] before it is stored, so a failed edit leaves
//! the model untouched. They store the new state through `Session::set_dax_model`,
//! `Session::set_dax_metadata` and `Session::edit_dax_view`, which hand the change to the undo
//! group open on the document, so a rollback takes them back (see `crate::daxstate`).
//!
//! `dataModel.sortTable`, `dataModel.setFilter` and their siblings change the window's *view*
//! state, never the model: they are not model data, are not saved and are reset by
//! `dataModel.load`. Hidden columns, date tables and default summarization are model metadata;
//! they travel in the model JSON (`hidden`, `date_column`, `summarize_by`) and are read and
//! validated by [`ModelMetadata`] at the load boundary.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use gridcraft_core::date::{datetime_from_serial, serial_from_ymd};
use gridcraft_core::{DateSystem, Value as CoreValue};
use gridcraft_dax::model::{ColumnMetadata, ModelMetadata, summarize_by_name};
use gridcraft_dax::value::{compare_scalars, is_nan_key, relationship_key_of};
use gridcraft_dax::{
    Binder, DataModel, Evaluator, Expr, ExprKind, Measure, NameRef, NameStyle, Relationship, Scalar, ScalarKey, parse_expression, pivot_cross,
    pivot_fields,
};
use gridcraft_numfmt::{NumberFormat, format_value};
use serde_json::{Value as Json, json};

use crate::daxstate::{ExplicitMeta, ExplicitModel, ExplicitView};

use super::{CommandSpec, EngineError, Result, Session, always, bad, bool_param, cmd, str_param};

/// The `dataModel.*` command table: each id with its ribbon group, usage line and handler.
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
            "{formula?, measure?, implicit?: bool, table?: bool|text} → scalar or table",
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
            "{name, formula, table?, format?} → status",
            has_model,
            add_measure
        ),
        cmd!(
            noundo
            "dataModel.updateMeasure",
            "Update Measure",
            ["Data", "Data Model"],
            None,
            "{name, formula?, format?, new_name?} → status",
            has_model,
            update_measure
        ),
        cmd!(noundo "dataModel.deleteMeasure", "Delete Measure", ["Data", "Data Model"], None, "{name} → status", has_model, delete_measure),
        cmd!(
            noundo
            "dataModel.addRelationship",
            "Create Relationship",
            ["Data", "Data Model"],
            None,
            "{from_table, from_column, to_table, to_column, bidirectional?, inactive?} → status",
            has_model,
            add_relationship
        ),
        cmd!(
            noundo
            "dataModel.deleteRelationship",
            "Delete Relationship",
            ["Data", "Data Model"],
            None,
            "{from_table, from_column, to_table, to_column} → status",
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
            "{query, table?, column?, case?} → {matches: [{table, column, row, value}]}",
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
            "{name, format?, preset?, decimals?} → status",
            has_model,
            set_format
        ),
        cmd!(
            noundo
            "dataModel.setColumnHidden",
            "Hide Column",
            ["Data", "Data Model"],
            None,
            "{table, column, hidden?: bool} → status",
            has_model,
            set_column_hidden
        ),
        cmd!(
            noundo
            "dataModel.setColumnType",
            "Data Type",
            ["Data", "Data Model"],
            None,
            "{table, column, data_type} → status (rejects a value the type cannot hold)",
            has_model,
            set_column_type
        ),
        cmd!(
            noundo
            "dataModel.setSummarizeBy",
            "Summarize By",
            ["Data", "Data Model"],
            None,
            "{table, column, summarize_by: Sum|Average|Count|Min|Max|None|null} → status",
            has_model,
            set_summarize_by
        ),
        cmd!(
            noundo
            "dataModel.markDateTable",
            "Mark as Date Table",
            ["Data", "Data Model"],
            None,
            "{table, column} → status (the column must be contiguous unique dates)",
            has_model,
            mark_date_table
        ),
        cmd!(
            noundo
            "dataModel.unmarkDateTable",
            "Unmark Date Table",
            ["Data", "Data Model"],
            None,
            "{table} → status",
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
    /// The related table's endpoint of the chosen relationship. A sort must keep the exact
    /// relationship it was set through: another relationship can share the local key column
    /// without mapping rows the same way (CodeRabbit, #3412).
    pub by_key_column: Option<String>,
    /// The chosen relationship's `from_table`, so the reverse orientation is a different
    /// relationship even though it joins the same endpoints (CodeRabbit, #3412).
    pub by_from_table: Option<String>,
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
/// The most matches `dataModel.find` returns.
const MAX_FIND_MATCHES: usize = 500;
/// The most allowed values one column filter keeps.
const MAX_FILTER_VALUES: usize = 1_000;
/// The longest format code `dataModel.setFormat` accepts.
const MAX_FORMAT_LEN: usize = 128;

/// The `sort` field of a view reply: the table's sort, `null` when it has none.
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

/// The `filters` field of a view reply: one `{column, values}` object per filtered column.
fn filters_json(filters: &[ColumnFilter]) -> Json {
    Json::Array(filters.iter().map(|filter| json!({"column": filter.column, "values": filter.values})).collect())
}

/// A model value as the Data View paints it and as a filter compares it: blank for BLANK, Excel
/// booleans, no trailing `.0`, and Currency as its decimal amount rather than its scaled integer.
fn scalar_text(value: &Scalar) -> String {
    match value {
        Scalar::Blank => String::new(),
        Scalar::Boolean(value) => if *value { "TRUE" } else { "FALSE" }.to_string(),
        Scalar::Integer(value) => value.to_string(),
        Scalar::Currency(value) => currency_text(*value),
        Scalar::Decimal(value) => number_text(*value),
        Scalar::DateTime(value) => number_text(*value),
        Scalar::String(value) => value.clone(),
    }
}

/// A Currency amount printed from its scaled integer, so two amounts that differ by 0.0001 stay
/// distinguishable even past the range where `f64` rounds them together (CodeRabbit, #3412).
fn currency_text(value: i64) -> String {
    let negative = value < 0;
    let abs = value.unsigned_abs();
    let whole = abs / 10_000;
    let fraction = abs % 10_000;
    let mut text = whole.to_string();
    if fraction != 0 {
        let digits = format!("{fraction:04}");
        text.push('.');
        text.push_str(digits.trim_end_matches('0'));
    }
    if negative {
        text.insert(0, '-');
    }
    text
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
    /// The type Excel's (or the model's) name for it maps to; `None` for an unknown name. The
    /// name is compared without punctuation or case, so `Fixed Decimal Number` maps to Currency.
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

    /// The name the model stores this type under.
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

    /// Whether one stored value can be held as this type. `dataModel.setColumnType` validates the
    /// whole column before it commits, so a rejected value leaves the type unchanged.
    fn accepts(self, value: &Scalar) -> bool {
        let integral_in_range = |number: f64| number.is_finite() && number.fract() == 0.0 && number >= -(2f64.powi(63)) && number < 2f64.powi(63);
        // Currency is a scaled integer with four decimal places: a value it cannot hold exactly
        // (1.23456 scales to 12345.6) is not a Currency, or the column would silently drop digits
        // (eliets2, #3412).
        let scaled_in_range = |number: f64| {
            let scaled = (number * 10_000.0).round();
            scaled.is_finite() && scaled >= -(2f64.powi(63)) && scaled < 2f64.powi(63) && scaled / 10_000.0 == number
        };
        match self {
            ModelType::String => true,
            ModelType::Boolean => match value {
                Scalar::Blank | Scalar::Boolean(_) => true,
                Scalar::Integer(number) => *number == 0 || *number == 1,
                Scalar::Decimal(number) => *number == 0.0 || *number == 1.0,
                _ => false,
            },
            ModelType::Int64 => match value {
                Scalar::Blank | Scalar::Integer(_) | Scalar::Boolean(_) => true,
                Scalar::Decimal(number) => integral_in_range(*number),
                Scalar::Currency(number) => number % 10_000 == 0,
                _ => false,
            },
            ModelType::Double | ModelType::Decimal => match value {
                Scalar::Blank | Scalar::Integer(_) | Scalar::Boolean(_) | Scalar::Currency(_) => true,
                Scalar::Decimal(number) => number.is_finite(),
                _ => false,
            },
            ModelType::Currency => match value {
                Scalar::Blank | Scalar::Currency(_) => true,
                Scalar::Integer(number) => number.checked_mul(10_000).is_some(),
                Scalar::Boolean(_) => true,
                Scalar::Decimal(number) => scaled_in_range(*number),
                _ => false,
            },
            ModelType::DateTime => match value {
                Scalar::Blank | Scalar::DateTime(_) => true,
                Scalar::String(text) => iso_date_serial(text).is_some(),
                _ => false,
            },
        }
    }
}

/// The OLE Automation serial of an ISO `YYYY-MM-DD` date (an optional midnight time part is
/// accepted), as a model file may store one. `None` for anything else, including an out-of-range
/// day such as `2024-02-31`.
fn iso_date_serial(text: &str) -> Option<f64> {
    let text = text.trim();
    let date = text.get(..10)?;
    let bytes = date.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: i64 = date.get(0..4)?.parse().ok()?;
    let month: i64 = date.get(5..7)?.parse().ok()?;
    let day: i64 = date.get(8..10)?.parse().ok()?;
    // Serial dates start in 1900; `serial_from_ymd` applies DATE()'s 1900 offset below that, which
    // would silently reinterpret an ISO year, so reject those.
    if !(1900..=9999).contains(&year) {
        return None;
    }
    // Excel's 1900 leap day is fictitious; an ISO string naming it is not a real date.
    if year == 1900 && month == 2 && day == 29 {
        return None;
    }
    if let Some(rest) = text.get(10..) {
        let rest = rest.strip_prefix('T').or_else(|| rest.strip_prefix(' ')).unwrap_or(rest);
        if !matches!(rest, "" | "00:00" | "00:00:00") {
            return None;
        }
    }
    let serial = serial_from_ymd(DateSystem::D1900, year, month, day)?;
    let parsed = datetime_from_serial(DateSystem::D1900, serial)?;
    if parsed.year != year as i32 || parsed.month != month as u32 || parsed.day != day as u32 {
        return None;
    }
    // The model's DateTime values use the OLE calendar while DATE()/`serial_from_ymd` uses
    // Excel's 1900 leap-day offset: before 1900-03-01 OLE is one day ahead (1900-01-01 is 2).
    // Converting here keeps an ISO value and a tagged `{"$dateTime":2}` the same calendar day
    // (CodeRabbit, #3412).
    Some(if serial < 60.0 { serial + 1.0 } else { serial })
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
    let core_value = match value {
        Scalar::Blank | Scalar::String(_) => return scalar_text(value),
        Scalar::Boolean(value) => CoreValue::Bool(*value),
        Scalar::Integer(value) => CoreValue::Number(*value as f64),
        Scalar::Currency(value) => CoreValue::Number(*value as f64 / 10_000.0),
        Scalar::Decimal(value) => CoreValue::Number(*value),
        Scalar::DateTime(value) => CoreValue::Number(*value),
    };
    let Some(format) = format.map(str::trim).filter(|format| !format.is_empty()) else {
        return scalar_text(value);
    };
    let number_format = NumberFormat::parse(preset_code(format).unwrap_or(format));
    if number_format.is_general() {
        return scalar_text(value);
    }
    // Only the calendar rendering shifts OLE's pre-1900 offset. The section is still chosen with
    // the original serial, so `[=2]` keeps selecting the same section, and elapsed totals keep
    // measuring the original serial (CodeRabbit, #3412).
    if let Scalar::DateTime(serial) = value
        && serial.floor() == 60.0
        && number_format.is_date()
        && !number_format.selected_has_calendar(*serial)
    {
        // A clock-only section has no calendar fields, so Excel's fictitious day 60 has nothing
        // to reject; render its clock from the fractional day while keeping elapsed totals.
        return number_format.format_serial(*serial, serial.fract(), *serial, DateSystem::D1900, false).0.text;
    }
    if let Scalar::DateTime(serial) = value
        && *serial < 61.0
        && number_format.selected_has_calendar(*serial)
    {
        // Round the floor fraction to the displayed unit, the same clock space the clock-only
        // branch uses, so the midpoint between two seconds shows the same clock in both (`-0.5s`
        // is `00:00:00`, not `23:59:59`). The day carry stays before the calendar shift, and a
        // serial that rounds up to 61 does not land before its own rounded day (CodeRabbit, #3412).
        let unit = number_format.selected_date_unit(*serial).unwrap_or(1_000) as f64;
        let step = unit / 86_400_000.0;
        let floor = serial.floor();
        let rounded = floor + (((*serial - floor) * 86_400_000.0) / unit).round() * step;
        let date = if rounded < 61.0 { rounded - 1.0 } else { rounded };
        // For a negative serial the elapsed-only path measures the magnitude with the renderer's
        // own rounding; pass the original serial so both paths agree exactly (CodeRabbit, #3412).
        let elapsed = if *serial < 0.0 { *serial } else { rounded };
        return number_format.format_serial(*serial, date, elapsed, DateSystem::D1900, false).0.text;
    }
    if let Scalar::DateTime(serial) = value
        && *serial < 0.0
        && number_format.date_shape(*serial).is_some()
    {
        // A negative serial's clock is the fraction of the day its floor leaves (`-0.25` is the
        // previous day at `18:00`), the same clock the calendar rendering above shows. Through
        // `format_value` the negative section would take the magnitude instead (`06:00`), and
        // passing the serial as the calendar input would trip the renderer's lower range; the
        // fraction keeps that input in range. Elapsed-time sections stay on the magnitude path,
        // since their other fields are durations, not a clock (CodeRabbit, #3412).
        return number_format.format_serial(*serial, serial - serial.floor(), *serial, DateSystem::D1900, false).0.text;
    }
    format_value(&core_value, &number_format, DateSystem::D1900).text
}

/// The characters of a format code's first section that are not inside a quoted literal, an
/// escaped/fill character, a bracket section or the exponent part. The returned positions are byte
/// offsets into `head`.
fn mantissa_chars(head: &str) -> Vec<(usize, char)> {
    let mut out = Vec::new();
    let mut quote = false;
    let mut bracket = false;
    let mut chars = head.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if quote {
            if c == '"' {
                quote = false;
            }
            continue;
        }
        if bracket {
            if c == ']' {
                bracket = false;
            }
            continue;
        }
        match c {
            '"' => quote = true,
            '[' => bracket = true,
            // Excel's escape, skip-width and fill markers consume the next literal character.
            '\\' | '_' | '*' => {
                let _ = chars.next();
            }
            'E' | 'e' if matches!(chars.peek(), Some((_, '+' | '-'))) => break,
            _ => out.push((index, c)),
        }
    }
    out
}

/// Byte positions of the decimal placeholders after `dot` in the mantissa (quoted literals and the
/// exponent excluded, so `0.0" v0"` and `0.00E+00` keep their literals and exponent padding).
fn decimal_digits(head: &str, dot: usize) -> Vec<usize> {
    mantissa_chars(head).into_iter().filter(|(index, c)| *index > dot && matches!(c, '0' | '#' | '?')).map(|(index, _)| index).collect()
}

/// The byte position of the mantissa's decimal point, when it has one.
fn mantissa_dot(head: &str) -> Option<usize> {
    mantissa_chars(head).into_iter().find(|(_, c)| *c == '.').map(|(index, _)| index)
}

/// One more decimal place in the first format section.
fn increase_decimal(head: &mut String) {
    match mantissa_dot(head) {
        Some(dot) => {
            let digits = decimal_digits(head, dot);
            let at = digits.last().map(|index| index + 1).unwrap_or(dot + 1);
            head.insert(at, '0');
        }
        None => {
            let at = mantissa_chars(head)
                .into_iter()
                .filter(|(_, c)| matches!(c, '0' | '#' | '?'))
                .map(|(index, _)| index + 1)
                .next_back()
                .unwrap_or(head.len());
            head.insert_str(at, ".0");
        }
    }
}

/// One fewer decimal place in the first format section; at zero places the decimal point goes too,
/// as Excel does.
fn decrease_decimal(head: &mut String) {
    let Some(dot) = mantissa_dot(head) else { return };
    let digits = decimal_digits(head, dot);
    let Some(&last) = digits.last() else { return };
    head.remove(last);
    if decimal_digits(head, dot).is_empty() {
        head.remove(dot);
    }
}

/// Byte position of the first top-level `;` separating format sections.
fn first_section_end(code: &str) -> usize {
    let mut quote = false;
    let mut bracket = false;
    let mut chars = code.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if quote {
            if c == '"' {
                quote = false;
            }
            continue;
        }
        if bracket {
            if c == ']' {
                bracket = false;
            }
            continue;
        }
        match c {
            '"' => quote = true,
            '[' => bracket = true,
            '\\' | '_' | '*' => {
                let _ = chars.next();
            }
            ';' => return index,
            _ => {}
        }
    }
    code.len()
}

/// Excel's Increase/Decrease Decimal on a format code: `delta` places more (or fewer), the rest of
/// the format (currency sign, thousands separator, percent sign) unchanged.
fn adjust_decimals(format: &str, delta: i32) -> String {
    let code = preset_code(format).unwrap_or(format).to_string();
    let mut out = String::new();
    let mut rest = code.as_str();
    loop {
        let end = first_section_end(rest);
        let (section, tail) = rest.split_at(end);
        let mut section = section.to_string();
        // Classify by the parsed tokens: a colour name or a quoted suffix (`[Red]`, `" USD"`) is
        // not a date character, and a numeric section's placeholders still change (CodeRabbit, #3412).
        let parsed = NumberFormat::parse(&section);
        let numeric = !parsed.is_text() && !parsed.is_date() && section.chars().any(|c| matches!(c, '0' | '#' | '?'));
        if numeric {
            for _ in 0..delta.unsigned_abs().min(10) {
                if delta > 0 {
                    increase_decimal(&mut section);
                } else {
                    decrease_decimal(&mut section);
                }
            }
        }
        out.push_str(&section);
        if end == rest.len() {
            break;
        }
        out.push(';');
        rest = &tail[1..];
    }
    out
}

// ---------------------------------------------------------------- implicit measures

/// One of Excel's implicit measures: a column's default aggregate, exposed only while the window
/// shows implicit measures.
#[derive(Clone, Debug, PartialEq)]
struct ImplicitMeasure {
    /// Table-qualified identity: two tables can show the same `Count of Date` caption.
    id: String,
    name: String,
    table: String,
    column: String,
    aggregate: &'static str,
    formula: String,
}

/// The aggregate Excel summarises a column by when the model does not say: numbers sum,
/// everything else counts.
fn default_summarize(column: &gridcraft_dax::ModelColumn, metadata: Option<&ColumnMetadata>) -> &'static str {
    if let Some(name) = metadata.and_then(|metadata| metadata.summarize_by.as_deref())
        && let Some(canonical) = summarize_by_name(name)
    {
        return canonical;
    }
    match column.data_type.as_deref().and_then(ModelType::parse) {
        Some(kind) if kind.is_numeric() => "Sum",
        _ => "Count",
    }
}

/// Escapes one part of an implicit measure's id so a bracket or backslash in a table/column name
/// cannot be read as the id's delimiter. Ordinary names keep their `Table[Caption]` spelling.
fn escape_member_part(part: &str) -> String {
    part.replace('\\', "\\\\").replace('[', "\\[").replace(']', "\\]")
}

/// Every implicit measure the model exposes: one per visible column with a summarization other
/// than `None`.
fn implicit_measure_list(model: &DataModel, metadata: &ModelMetadata) -> Vec<ImplicitMeasure> {
    let mut out = Vec::new();
    for table in &model.tables {
        for column in &table.columns {
            let column_metadata = metadata.column(&table.name, &column.name);
            if column_metadata.is_some_and(|metadata| metadata.hidden) {
                continue;
            }
            let aggregate = default_summarize(column, column_metadata);
            if aggregate == "None" {
                continue;
            }
            // The formula the DAX crate gives a model PivotTable under this caption (`Count` is
            // COUNTA, so it counts the column's non-blank values).
            let Some(formula) = gridcraft_dax::implicit_measure_formula(aggregate, &table.name, &column.name) else {
                continue;
            };
            let name = format!("{aggregate} of {}", column.name);
            out.push(ImplicitMeasure {
                id: format!("{}[{}]", escape_member_part(&table.name), escape_member_part(&name)),
                name,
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
        return Ok(json!({"loaded": false, "tables": [], "measures": []}));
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
                    "id": measure.id,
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
    }))
}

/// `dataModel.load`: replaces the session's model from a file path, JSON text or model object,
/// re-parses its formulas and reads its metadata, then resets the Data View (the old sorts and
/// filters name tables the new model may not have). The status reply of the loaded model follows.
fn load(s: &mut Session, p: &Json) -> Result<Json> {
    // Inline model data replaces Session state without touching the filesystem, so it must not
    // cross the script/macro workbook boundary; a path load still passes io::read_file.
    if (p.get("json").is_some_and(|v| !v.is_null()) || p.get("model").is_some_and(|v| !v.is_null())) && crate::io::script_sandbox_active() {
        return Err(EngineError::Other("dataModel.load with inline JSON or a model object is not allowed inside a script or macro step".into()));
    }
    // Native hosts pass a path; browser hosts pass the JSON text or object they read from the
    // file picker (wasm has no filesystem).
    let text = if let Some(json) = p.get("json").and_then(Json::as_str) {
        json.to_string()
    } else if let Some(model) = p.get("model").filter(|value| !value.is_null()) {
        serde_json::to_string(model).map_err(|error| EngineError::Other(format!("invalid model JSON: {error}")))?
    } else if let Some(path) = p.get("path").and_then(Json::as_str) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            // A native path load is a file read like any other: it must pass the engine's
            // automation roots and the macro file-read policy (CodeRabbit, #3412).
            let bytes = crate::io::read_file(path).map_err(|error| EngineError::Other(format!("can't read {path}: {error}")))?;
            String::from_utf8(bytes).map_err(|error| EngineError::Other(format!("can't read {path}: {error}")))?
        }
        #[cfg(target_arch = "wasm32")]
        {
            return Err(EngineError::Other(format!("dataModel.load cannot read the filesystem path {path} in the browser; pass `json` or `model`")));
        }
    } else {
        return Err(EngineError::Other("dataModel.load needs `path`, `json` or `model`".into()));
    };
    let mut model: DataModel = serde_json::from_str(&text).map_err(|error| EngineError::Other(format!("invalid model JSON: {error}")))?;
    model.parse_formulas().map_err(|error| EngineError::Other(error.to_string()))?;
    // The same document carries the model metadata the binder does not use. A document written
    // before those keys existed yields defaults, so it loads exactly as it did.
    let metadata = ModelMetadata::from_model_json(&text).map_err(|error| EngineError::Other(error.to_string()))?;
    validate_loaded_date_tables(&model, &metadata)?;
    s.set_dax_model_load(Some(model));
    // A new model starts with a fresh window: old sorts and filters name tables that may be gone.
    // The whole view is replaced, so every view key any write has touched is claimed, including
    // keys whose current value is already absent (CodeRabbit, #3412).
    let view_targets = s.dax_view_reset_targets();
    s.edit_dax_view_explicit(&view_targets, |view| *view = ModelView::default());
    s.set_dax_metadata_load(metadata);
    status(s, &Json::Null)
}

/// `dataModel.evaluate`: a scalar for `formula` or `measure`, or with `table: true` the table the
/// formula evaluates to. A stored measure wins over an implicit one, which is resolved by its
/// table-qualified id, by its name plus `table`, or by an unqualified name only when it is unique.
/// `implicit: true` selects the advertised implicit id explicitly, so a stored measure named the
/// same as that id cannot answer a request for the implicit measure (CodeRabbit, #3412).
fn evaluate(s: &mut Session, p: &Json) -> Result<Json> {
    let model = s.dax_model.as_ref().ok_or_else(|| EngineError::Other("no data model loaded".into()))?;
    let evaluator = Evaluator::new(model).map_err(|error| EngineError::Other(error.to_string()))?;
    let implicit_id = p.get("implicit").and_then(Json::as_bool).unwrap_or(false);
    if let Some(measure) = p.get("measure").and_then(Json::as_str) {
        if !implicit_id && let Some(index) = find_measure(model, measure) {
            let value =
                evaluator.evaluate_measure(&model.measures[index].name, Default::default()).map_err(|error| EngineError::Other(error.to_string()))?;
            let format = model.measures[index].format.clone();
            return Ok(json!({
                "value": value_json(&value),
                "display": display_scalar(&value, format.as_deref()),
                "format": format,
            }));
        }
        // Implicit measures are not stored, so an explicit measure of the same name always wins.
        if s.dax_view.show_implicit_measures {
            let list = implicit_measure_list(model, &s.dax_metadata);
            let implicit = if implicit_id {
                find_implicit_id(&list, measure, p.get("table").and_then(Json::as_str))?
            } else {
                find_implicit(&list, measure, p.get("table").and_then(Json::as_str))?
            };
            let expr = parse_expression(&implicit.formula).map_err(|error| EngineError::Other(error.to_string()))?;
            let bound = Binder::new(model).bind_expression(&expr).map_err(|error| EngineError::Other(error.to_string()))?;
            let value = evaluator.evaluate(&bound).map_err(|error| EngineError::Other(error.to_string()))?;
            return Ok(json!({
                "value": value_json(&value),
                "display": display_scalar(&value, None),
                "implicit": true,
                "id": implicit.id.clone(),
                "aggregate": implicit.aggregate,
                "formula": implicit.formula.clone(),
            }));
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

/// Resolves an advertised implicit id without letting a stored measure of the same name answer:
/// the caller asked for the id shown by `status`, not for a measure expression (CodeRabbit, #3412).
fn find_implicit_id<'a>(list: &'a [ImplicitMeasure], id: &str, table: Option<&str>) -> Result<&'a ImplicitMeasure> {
    let matches: Vec<&ImplicitMeasure> = list
        .iter()
        .filter(|entry| table.is_none_or(|name| entry.table.eq_ignore_ascii_case(name)))
        .filter(|entry| entry.id.eq_ignore_ascii_case(id))
        .collect();
    match matches.as_slice() {
        [only] => Ok(only),
        [] => Err(EngineError::Other(format!("unknown implicit measure id `{id}`"))),
        _ => Err(EngineError::Other(format!("implicit measure id `{id}` is ambiguous; pass `table`"))),
    }
}

/// Finds the implicit measure named by a caller: a qualified id, a bare name narrowed by `table`,
/// or a bare name that belongs to only one table. Two tables can show the same caption, so the
/// first match is never a valid answer (CodeRabbit, #3412).
fn find_implicit<'a>(list: &'a [ImplicitMeasure], measure: &str, table: Option<&str>) -> Result<&'a ImplicitMeasure> {
    let matches: Vec<&ImplicitMeasure> = list
        .iter()
        .filter(|entry| table.is_none_or(|name| entry.table.eq_ignore_ascii_case(name)))
        .filter(|entry| entry.id.eq_ignore_ascii_case(measure) || entry.name.eq_ignore_ascii_case(measure))
        .collect();
    match matches.as_slice() {
        [only] => Ok(only),
        [] => Err(EngineError::Other(format!("unknown measure `{measure}`"))),
        _ => Err(EngineError::Other(format!(
            "implicit measure `{measure}` is ambiguous; pass `table` or the qualified id {}",
            matches.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>().join(", ")
        ))),
    }
}

/// `dataModel.pivot`: cross-tabulates `measure` over `rows` (and `columns` when given). The
/// measure's format is applied to a parallel `display_rows` grid so the numeric rows stay exact.
fn pivot_cmd(s: &mut Session, p: &Json) -> Result<Json> {
    let model = s.dax_model.as_ref().ok_or_else(|| EngineError::Other("no data model loaded".into()))?;
    let measure = p.get("measure").and_then(Json::as_str).ok_or_else(|| EngineError::Other("dataModel.pivot needs `measure`".into()))?;
    let rows = pivot_field_names(p, "rows", true)?;
    let fields = pivot_fields(model, &rows).map_err(|error| EngineError::Other(error.to_string()))?;
    let columns = pivot_field_names(p, "columns", false)?;
    let column_fields = pivot_fields(model, &columns).map_err(|error| EngineError::Other(error.to_string()))?;
    let table = pivot_cross(model, measure, &fields, &column_fields).map_err(|error| EngineError::Other(error.to_string()))?;
    let mut out = table_json(&table);
    // The measure's format is applied to a parallel grid, so the numeric `rows` stay exact for
    // agents while the window and a reader of `display_rows` see what Excel would paint. Only the
    // measure's cells take it: a row field's group label — a date key, an id — is not a measure,
    // and painting it with the measure's format mislabels the group (eliets2, #3412).
    if let Some(index) = find_measure(model, measure) {
        let format = model.measures[index].format.clone();
        let labels = fields.len();
        let display: Vec<Json> = table
            .rows
            .iter()
            .map(|row| {
                Json::Array(
                    row.iter()
                        .enumerate()
                        .map(|(position, value)| Json::String(display_scalar(value, format.as_deref().filter(|_| position >= labels))))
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

/// A pivot's `rows` or `columns` parameter: an array of column references. Every entry must be a
/// string — a non-string used to be dropped, so the pivot grouped by fewer fields than the caller
/// asked for and answered with a successful but wrong table, and a non-array `columns` silently
/// became no columns at all (eliets2, #3412).
fn pivot_field_names(p: &Json, key: &str, required: bool) -> Result<Vec<String>> {
    let missing = || EngineError::Other(format!("dataModel.pivot needs `{key}`"));
    let Some(value) = p.get(key) else {
        return if required { Err(missing()) } else { Ok(Vec::new()) };
    };
    if value.is_null() {
        return if required { Err(missing()) } else { Ok(Vec::new()) };
    }
    let list = value.as_array().ok_or_else(|| EngineError::Other(format!("dataModel.pivot `{key}` must be an array of column references")))?;
    list.iter()
        .enumerate()
        .map(|(at, entry)| match entry.as_str() {
            Some(name) => Ok(name.to_string()),
            None => Err(EngineError::Other(format!("dataModel.pivot `{key}[{at}]` must be a column reference, not {entry}"))),
        })
        .collect()
}

// ---------------------------------------------------------------- model editing

/// Every editing command takes the current model, applies the edit to a copy, revalidates it
/// (which re-parses every measure formula) and only then stores it. A rejected edit — a duplicate
/// name, an unknown table, an unparsable formula — therefore leaves the model exactly as it was.
fn commit(s: &mut Session, cmd: &str, model: DataModel) -> Result<Json> {
    store_model(s, cmd, model)?;
    status(s, &Json::Null)
}
fn commit_explicit(s: &mut Session, cmd: &str, model: DataModel, explicit: &[ExplicitModel]) -> Result<Json> {
    store_model_explicit(s, cmd, model, explicit)?;
    status(s, &Json::Null)
}

/// [`store_model`] with explicit writes recorded even when their values stayed the same.
fn store_model_explicit(s: &mut Session, cmd: &str, mut model: DataModel, explicit: &[ExplicitModel]) -> Result<()> {
    model.parse_formulas().map_err(|error| bad(cmd, error.to_string()))?;
    s.set_dax_model_explicit(Some(model), explicit);
    Ok(())
}

/// [`commit`] without the status reply, for a command that also stores metadata and builds the
/// status after both are in place.
fn store_model(s: &mut Session, cmd: &str, mut model: DataModel) -> Result<()> {
    model.parse_formulas().map_err(|error| bad(cmd, error.to_string()))?;
    s.set_dax_model(Some(model));
    Ok(())
}

/// Like [`store_model`], but records an explicit write for the changed column type (CodeRabbit,
/// #3412).
fn store_model_column_type(s: &mut Session, cmd: &str, mut model: DataModel, table: &str, column: &str) -> Result<()> {
    model.parse_formulas().map_err(|error| bad(cmd, error.to_string()))?;
    s.set_dax_model_explicit(Some(model), &[ExplicitModel::ColumnType { table: table.to_string(), column: column.to_string() }]);
    Ok(())
}

/// A copy of the loaded model, or the "no model" error for a caller that skipped the enabled check.
fn edit_model(s: &Session, cmd: &str) -> Result<DataModel> {
    s.dax_model.clone().ok_or_else(|| bad(cmd, "no data model loaded"))
}

/// A required, non-blank string parameter, trimmed.
fn required_str<'a>(p: &'a Json, cmd: &str, key: &str) -> Result<&'a str> {
    str_param(p, key).map(str::trim).filter(|value| !value.is_empty()).ok_or_else(|| bad(cmd, format!("`{key}` is required")))
}

/// A required identifier parameter: blank input is refused, but surrounding spaces are kept so an
/// existing measure named `" M "` is not confused with `M`.
fn required_identifier<'a>(p: &'a Json, cmd: &str, key: &str) -> Result<&'a str> {
    str_param(p, key).filter(|value| !value.trim().is_empty()).ok_or_else(|| bad(cmd, format!("`{key}` is required")))
}

/// An optional string parameter; absent and JSON `null` both mean "none".
fn optional_string(p: &Json, key: &str) -> Option<String> {
    p.get(key).and_then(Json::as_str).map(str::to_string)
}

/// A measure's `format` parameter: absent and JSON `null` clear it, a string is the trimmed code
/// (a blank one clears), and any other value is refused the way `dataModel.setFormat` refuses it —
/// a number used to clear an existing format and succeed, or to add a measure without one
/// (eliets2, #3412).
fn format_param(p: &Json, cmd: &str) -> Result<Option<String>> {
    let Some(value) = p.get("format") else { return Ok(None) };
    if value.is_null() {
        return Ok(None);
    }
    let Some(code) = value.as_str() else {
        return Err(bad(cmd, "`format` must be a format code or null"));
    };
    let code = code.trim();
    if code.is_empty() {
        return Ok(None);
    }
    if code.chars().count() > MAX_FORMAT_LEN {
        return Err(bad(cmd, format!("a format code holds at most {MAX_FORMAT_LEN} characters")));
    }
    Ok(Some(code.to_string()))
}

/// The model's own spelling of a table name (names match case-insensitively).
/// The model table `name` stands for: an exact (case-insensitive) match wins, and the trimmed
/// spelling matches only when no table of that exact name exists — so a table called `" Sales "`
/// is not confused with `Sales` (CodeRabbit, #3412).
fn find_table(model: &DataModel, name: &str) -> Option<usize> {
    model.table_index(name).or_else(|| {
        let trimmed = name.trim();
        (trimmed != name).then(|| model.table_index(trimmed)).flatten()
    })
}

/// The column `name` stands for within `table`, with the same exact-first, trimmed-fallback rule
/// [`find_table`] uses.
fn find_column(model: &DataModel, table: usize, name: &str) -> Option<usize> {
    model.column_index(table, name).or_else(|| {
        let trimmed = name.trim();
        (trimmed != name).then(|| model.column_index(table, trimmed)).flatten()
    })
}

/// The measure `name` stands for: exact first, then a unique trimmed spelling.
fn find_measure(model: &DataModel, name: &str) -> Option<usize> {
    if let Some(index) = model.measure_index(name) {
        return Some(index);
    }
    let trimmed = name.trim();
    let mut matches = model.measures.iter().enumerate().filter(|(_, measure)| measure.name.trim().eq_ignore_ascii_case(trimmed));
    let first = matches.next().map(|(index, _)| index)?;
    matches.next().is_none().then_some(first)
}

fn known_table(model: &DataModel, cmd: &str, table: &str) -> Result<String> {
    let index = find_table(model, table).ok_or_else(|| bad(cmd, format!("unknown table `{table}`")))?;
    Ok(model.tables[index].name.clone())
}

/// Whether a value can be stored under a declared model type name.
pub(crate) fn model_value_fits(name: &str, value: &Scalar) -> bool {
    ModelType::parse(name).is_none_or(|kind| kind.accepts(value))
}

/// The model's own spelling of a column, rejecting an unknown table or column.
fn known_column(model: &DataModel, cmd: &str, table: &str, column: &str) -> Result<String> {
    let table_index = find_table(model, table).ok_or_else(|| bad(cmd, format!("unknown table `{table}`")))?;
    let name = &model.tables[table_index].name;
    let column_index = find_column(model, table_index, column).ok_or_else(|| bad(cmd, format!("unknown column `{column}` in table `{name}`")))?;
    Ok(model.tables[table_index].columns[column_index].name.clone())
}

/// The index of measure `name`, or the command's unknown-measure error.
fn measure_or_error(model: &DataModel, cmd: &str, name: &str) -> Result<usize> {
    // A loaded name may carry surrounding spaces; commands trim their argument, so match the
    // original identifier by its trimmed spelling before failing the lookup.
    if let Some(index) = model.measure_index(name) {
        return Ok(index);
    }
    let matches: Vec<usize> = model
        .measures
        .iter()
        .enumerate()
        .filter(|(_, measure)| measure.name.trim().eq_ignore_ascii_case(name.trim()))
        .map(|(index, _)| index)
        .collect();
    match matches.as_slice() {
        [index] => Ok(*index),
        [] => Err(bad(cmd, format!("unknown measure `{name}`"))),
        _ => Err(bad(cmd, format!("measure name `{name}` is ambiguous among measures with surrounding spaces"))),
    }
}

/// The table-qualified bracketed references in `formula` that do not resolve in `model`;
/// unqualified names may be derived row columns or were already unresolved at load time.
pub(crate) fn formula_missing_references(model: &DataModel, formula: &str) -> Vec<(String, String)> {
    let Ok(expr) = parse_expression(formula) else { return Vec::new() };
    let upper = formula.to_ascii_uppercase();
    let decoded_upper = upper.replace("''", "'");
    let adds_columns = ["ADDCOLUMNS", "SUMMARIZE", "SELECTCOLUMNS", "GROUPBY"].iter().any(|function| upper.contains(function));
    let row_context = [
        "ADDCOLUMNS",
        "SUMMARIZE",
        "SELECTCOLUMNS",
        "GROUPBY",
        "SUMX",
        "FILTER",
        "MAXX",
        "MINX",
        "AVERAGEX",
        "COUNTX",
        "CONCATENATEX",
        "RANKX",
        "TOPN",
        "GENERATE",
        "GENERATESERIES",
    ]
    .iter()
    .any(|function| upper.contains(function));
    let mut missing = Vec::new();
    walk_names_scoped(&expr, &mut Vec::new(), &mut |reference| {
        if reference.name.style != NameStyle::Bracketed {
            return;
        }
        if let Some(table) = &reference.table {
            if let Some(index) = model.table_index(&table.text) {
                let found = model.column_index(index, &reference.name.text).is_some()
                    || model
                        .measure_index(&reference.name.text)
                        .is_some_and(|measure| model.measures[measure].table.as_deref().and_then(|home| model.table_index(home)) == Some(index));
                if !found {
                    missing.push((table.text.clone(), reference.name.text.clone()));
                }
            }
        } else {
            let is_measure = model.measure_index(&reference.name.text).is_some();
            let is_column = row_context
                && model.tables.iter().any(|table| {
                    (upper.contains(&table.name.to_ascii_uppercase()) || decoded_upper.contains(&table.name.to_ascii_uppercase()))
                        && table.columns.iter().any(|column| column.name.eq_ignore_ascii_case(&reference.name.text))
                });
            let derived = adds_columns
                && (formula.contains(&format!("\"{}\"", reference.name.text)) || formula.contains(&format!("'{}'", reference.name.text)));
            if !is_measure && !is_column && !derived {
                missing.push((String::new(), reference.name.text.clone()));
            }
        }
    });
    missing
}

/// Measures that reference `target` from their formulas. Renaming or deleting the target would
/// leave those references pointing at an unknown name (which the binder would otherwise read as
/// an unqualified column), so edits must be rejected while dependents exist.
fn dependents(model: &DataModel, cmd: &str, target: &str) -> Result<BTreeSet<String>> {
    let binder = Binder::new(model);
    let mut found = BTreeSet::new();
    let home = model.measure_index(target).and_then(|index| model.measures[index].table.clone());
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
                // an unrelated broken measure does not block the edit. A table-qualified
                // reference counts when the binder would select the measure: the table must have
                // no column of the same name, and the measure must be homed on that table
                // (CodeRabbit, #3412).
                if measure.expr.as_ref().is_some_and(|expr| references_measure(expr, target, home.as_deref(), model)) {
                    found.insert(measure.name.clone());
                }
            }
        }
    }
    let _ = cmd;
    Ok(found)
}

/// Visits the names an expression resolves outside local `VAR` scopes. A bare name bound by a
/// `VAR` declaration or a previous declaration's scope is not a measure reference; a bracketed
/// `[Name]` stays a measure reference even when a local variable has the same spelling
/// (CodeRabbit, #3412).
fn walk_names_scoped(expr: &Expr, scope: &mut Vec<String>, visit: &mut impl FnMut(&NameRef)) {
    match &expr.kind {
        ExprKind::Literal(_) => {}
        ExprKind::Name(reference) => {
            let shadowed = reference.table.is_none()
                && reference.name.style != NameStyle::Bracketed
                && scope.iter().any(|local| local.eq_ignore_ascii_case(&reference.name.text));
            if !shadowed {
                visit(reference);
            }
        }
        ExprKind::Call(call) => {
            for (index, argument) in call.args.iter().enumerate() {
                // A bare interval argument of DATEDIFF is a keyword; a bracketed name is a real
                // reference and stays in the scan.
                if index == 2
                    && call.name.text.eq_ignore_ascii_case("DATEDIFF")
                    && matches!(&argument.kind, ExprKind::Name(name) if name.table.is_none() && name.name.style == NameStyle::Bare)
                {
                    continue;
                }
                walk_names_scoped(argument, scope, visit);
            }
        }
        ExprKind::Unary { expr, .. } => walk_names_scoped(expr, scope, visit),
        ExprKind::Binary { left, right, .. } => {
            walk_names_scoped(left, scope, visit);
            walk_names_scoped(right, scope, visit);
        }
        ExprKind::Table(items) | ExprKind::Tuple(items) => {
            for item in items {
                walk_names_scoped(item, scope, visit);
            }
        }
        ExprKind::VarReturn { vars, body } => {
            let mut inner = scope.clone();
            for declaration in vars {
                walk_names_scoped(&declaration.expr, &mut inner, visit);
                inner.push(declaration.name.text.clone());
            }
            walk_names_scoped(body, &mut inner, visit);
        }
    }
}

/// Whether a parsed expression references measure `name` the way the binder would resolve it.
fn references_measure(expr: &Expr, name: &str, home: Option<&str>, model: &DataModel) -> bool {
    let mut found = false;
    walk_names_scoped(expr, &mut Vec::new(), &mut |reference| {
        if let Some(table) = &reference.table {
            if !reference.name.text.eq_ignore_ascii_case(name) {
                return;
            }
            let Some(table_index) = model.table_index(&table.text) else { return };
            if model.column_index(table_index, &reference.name.text).is_some() {
                return;
            }
            if home.is_some_and(|home| model.table_index(home) == Some(table_index)) {
                found = true;
            }
        } else if reference.name.text.eq_ignore_ascii_case(name)
            && (reference.name.style == NameStyle::Bracketed || model.table_index(&reference.name.text).is_none())
        {
            found = true;
        }
    });
    found
}

/// The measure indices an expression references, following the binder's rules: a table-qualified
/// name is a column when the table has one, and otherwise a measure homed on that table.
fn referenced_measures(model: &DataModel, expr: &Expr) -> BTreeSet<usize> {
    let mut found = BTreeSet::new();
    walk_names_scoped(expr, &mut Vec::new(), &mut |reference| {
        if let Some(table) = &reference.table {
            let Some(table_index) = model.table_index(&table.text) else { return };
            if model.column_index(table_index, &reference.name.text).is_some() {
                return;
            }
            if let Some(index) = model.measure_index(&reference.name.text)
                && model.measures[index].table.as_deref().and_then(|home| model.table_index(home)) == Some(table_index)
            {
                found.insert(index);
            }
        } else if let Some(index) = model.measure_index(&reference.name.text)
            && (reference.name.style == NameStyle::Bracketed || model.table_index(&reference.name.text).is_none())
        {
            found.insert(index);
        }
    });
    found
}

/// Whether the measure `name`'s formula can reach itself through measure references: a cycle this
/// edit introduces (or leaves) makes every later evaluation fail when the graph is validated.
pub(crate) fn introduces_measure_cycle(model: &DataModel, name: &str) -> bool {
    if model.measure_index(name).is_none() {
        return false;
    }
    let binder = Binder::new(model);
    let dependencies = |measure: &str| -> Vec<String> {
        match binder.bind_measure(measure) {
            Ok(bound) => bound.dependencies.into_iter().collect(),
            Err(_) => model
                .measure_index(measure)
                .and_then(|index| model.measures[index].expr.as_ref())
                .map(|expr| {
                    referenced_measures(model, expr).into_iter().filter_map(|index| model.measures.get(index).map(|m| m.name.clone())).collect()
                })
                .unwrap_or_default(),
        }
    };
    let mut stack = dependencies(name);
    let mut seen = BTreeSet::new();
    while let Some(next) = stack.pop() {
        if next.eq_ignore_ascii_case(name) {
            return true;
        }
        if !seen.insert(next.to_ascii_lowercase()) {
            continue;
        }
        stack.extend(dependencies(&next));
    }
    false
}

/// Whether a declared model type name is a date type (used when restoring a date-table mark).
pub(crate) fn model_type_is_date(name: &str) -> bool {
    ModelType::parse(name) == Some(ModelType::DateTime)
}

/// Whether `expr` references measure `target` by a table-qualified or unqualified name, using
/// the binder's column-precedence rule (used when a rollback would remove the measure).
pub(crate) fn measure_references_target(model: &DataModel, expr: &Expr, target: &str) -> bool {
    let home = model.measure_index(target).and_then(|index| model.measures[index].table.clone());
    references_measure(expr, target, home.as_deref(), model)
}

/// The error a rename or delete of `target` reports: `action` names what was refused and the
/// dependents that still reference the measure are listed.
fn dangling_reference_error(cmd: &str, action: &str, target: &str, dependent: &BTreeSet<String>) -> EngineError {
    let names: Vec<&str> = dependent.iter().map(String::as_str).collect();
    bad(cmd, format!("cannot {action} measure `{target}`: referenced by {}", names.join(", ")))
}

/// Binds a measure's stored formula against the candidate model, rejecting a formula the binder
/// cannot resolve (unknown function, column or measure) before the edit commits.
fn bind_measure_or_error(model: &DataModel, cmd: &str, name: &str) -> Result<()> {
    Binder::new(model).bind_measure(name).map(|_| ()).map_err(|error| bad(cmd, format!("measure `{name}`: {error}")))
}

/// Relationship identity: the four endpoint names, compared the way the model compares names.
fn same_ends(r: &Relationship, from_table: &str, from_column: &str, to_table: &str, to_column: &str) -> bool {
    r.from_table.eq_ignore_ascii_case(from_table)
        && r.from_column.eq_ignore_ascii_case(from_column)
        && r.to_table.eq_ignore_ascii_case(to_table)
        && r.to_column.eq_ignore_ascii_case(to_column)
}

/// `dataModel.addMeasure`: appends a measure, rejecting a duplicate name, an unknown table and an
/// unparsable formula (so a rejected add leaves the model as it was).
fn add_measure(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.addMeasure";
    let name = required_str(p, CMD, "name")?;
    let formula = required_str(p, CMD, "formula")?;
    let mut model = edit_model(s, CMD)?;
    if find_measure(&model, name).is_some() {
        return Err(bad(CMD, format!("a measure named `{name}` already exists")));
    }
    let table = match str_param(p, "table") {
        Some(table) => Some(known_table(&model, CMD, table)?),
        None => None,
    };
    let expr = parse_expression(formula).map_err(|error| bad(CMD, format!("measure `{name}`: {error}")))?;
    model.measures.push(Measure { name: name.to_string(), formula: formula.to_string(), table, format: format_param(p, CMD)?, expr: Some(expr) });
    if introduces_measure_cycle(&model, name) {
        return Err(bad(CMD, format!("measure `{name}` has a circular dependency through its formula")));
    }
    bind_measure_or_error(&model, CMD, name)?;
    commit(s, CMD, model)
}

/// `dataModel.updateMeasure`: renames, re-formats or re-formulas an existing measure. A rename is
/// refused while another measure's formula still references the old name.
fn update_measure(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.updateMeasure";
    let name = required_identifier(p, CMD, "name")?;
    let mut model = edit_model(s, CMD)?;
    let index = measure_or_error(&model, CMD, name)?;
    let old_name = model.measures[index].name.clone();
    if p.get("new_name").is_some() {
        let new_name = required_identifier(p, CMD, "new_name")?;
        if find_measure(&model, new_name).is_some_and(|other| other != index) {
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
    if p.get("formula").is_some() {
        let formula = required_str(p, CMD, "formula")?;
        let expr = parse_expression(formula).map_err(|error| bad(CMD, format!("measure `{}`: {error}", model.measures[index].name)))?;
        model.measures[index].formula = formula.to_string();
        model.measures[index].expr = Some(expr);
    }
    if p.get("format").is_some() {
        model.measures[index].format = format_param(p, CMD)?;
    }
    let final_name = model.measures[index].name.clone();
    let renamed = !final_name.eq_ignore_ascii_case(&old_name);
    if (p.get("formula").is_some() || renamed) && introduces_measure_cycle(&model, &final_name) {
        return Err(bad(CMD, format!("measure `{final_name}` has a circular dependency through its formula")));
    }
    if p.get("formula").is_some() {
        bind_measure_or_error(&model, CMD, &final_name)?;
    }
    let mut explicit = Vec::new();
    if p.get("new_name").is_some() {
        explicit.push(ExplicitModel::MeasureName(final_name.clone()));
    }
    if p.get("formula").is_some() {
        explicit.push(ExplicitModel::MeasureFormula(final_name.clone()));
    }
    if p.get("format").is_some() {
        explicit.push(ExplicitModel::MeasureFormat(final_name.clone()));
    }
    commit_explicit(s, CMD, model, &explicit)
}

/// `dataModel.deleteMeasure`: removes a measure, refusing while another measure's formula still
/// references it.
fn delete_measure(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.deleteMeasure";
    let name = required_identifier(p, CMD, "name")?;
    let mut model = edit_model(s, CMD)?;
    let index = measure_or_error(&model, CMD, name)?;
    let stored = model.measures[index].name.clone();
    let dependent = dependents(&model, CMD, &stored)?;
    if !dependent.is_empty() {
        return Err(dangling_reference_error(CMD, "delete", &stored, &dependent));
    }
    model.measures.remove(index);
    commit(s, CMD, model)
}

/// `dataModel.addRelationship`: appends a relationship between two known columns, in the model's
/// own spelling, refusing the same four endpoints twice.
fn add_relationship(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.addRelationship";
    let from_table = required_identifier(p, CMD, "from_table")?;
    let from_column = required_identifier(p, CMD, "from_column")?;
    let to_table = required_identifier(p, CMD, "to_table")?;
    let to_column = required_identifier(p, CMD, "to_column")?;
    let mut model = edit_model(s, CMD)?;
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

/// `dataModel.deleteRelationship`: removes the relationship with these four endpoints, refusing
/// when there is none.
fn delete_relationship(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.deleteRelationship";
    let from_table = required_identifier(p, CMD, "from_table")?;
    let from_column = required_identifier(p, CMD, "from_column")?;
    let to_table = required_identifier(p, CMD, "to_table")?;
    let to_column = required_identifier(p, CMD, "to_column")?;
    let mut model = edit_model(s, CMD)?;
    let index = model
        .relationships
        .iter()
        .position(|existing| same_ends(existing, from_table, from_column, to_table, to_column))
        .ok_or_else(|| bad(CMD, format!("no relationship from {from_table}[{from_column}] to {to_table}[{to_column}]")))?;
    model.relationships.remove(index);
    commit(s, CMD, model)
}

// ---------------------------------------------------------------- Data View (session view state)

/// `dataModel.view`: one table as the Data View shows it — hidden columns applied, the table's
/// filters kept and its sort applied — plus the text the grid paints, the original row numbers and
/// the view settings in force. View state only: the model is untouched.
fn view(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.view";
    let table = required_identifier(p, CMD, "table")?;
    let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
    let name = known_table(model, CMD, table)?;
    let show_hidden = bool_param(p, "show_hidden").unwrap_or(s.dax_view.show_hidden);
    view_json(model, &s.dax_view, &s.dax_metadata, &name, show_hidden)
}

/// Builds the Data View table. Filters are applied per column (a row shows when every filter
/// keeps it), then the sort orders what is left, then the size cap applies, so the order the cap
/// sees is the final one.
fn view_json(model: &DataModel, view: &ModelView, metadata: &ModelMetadata, table: &str, show_hidden: bool) -> Result<Json> {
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
    let mut order: Vec<usize> = (0..rows.len())
        .filter(|row| active.iter().all(|(column, values)| values.contains(scalar_text(&cell(rows, *row, *column)).as_str())))
        .collect();
    // The map of a sort that follows a relationship: `Some(None)` when the relationship (or the
    // column it names) is gone. Such a sort drops instead of falling back to the sorted table's
    // own key column — `dataModel.deleteRelationship` leaves the view state as it was, and the
    // key column's own order is the wrong column to sort by (eliets2, #3412).
    let (sort, related) = effective_sort(model, view, &model_table.name);
    if let Some(sort) = sort.as_ref()
        && let Some(column) = model.column_index(index, &sort.column)
    {
        let key_of = |row: usize| -> Option<ScalarKey> {
            let key = rows.get(row).map(|cells| ScalarKey::from(cells.get(column).unwrap_or(&Scalar::Blank)));
            match &related {
                Some(Some(map)) => key.filter(eligible_relationship_key).map(|key| relationship_key_of(&key)).and_then(|key| map.get(&key).cloned()),
                _ => key,
            }
        };
        order.sort_by(|left, right| {
            let ordering = match (key_of(*left), key_of(*right)) {
                (Some(left), Some(right)) => compare_scalars(&left.to_scalar(), &right.to_scalar()),
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Less,
                (Some(_), None) => Ordering::Greater,
            };
            if sort.descending { ordering.reverse() } else { ordering }
        });
    }
    let total_rows = rows.len();
    let truncated = order.len() > MAX_VIEW_ROWS;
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
        "sort": sort_json(sort.as_ref()),
        "filters": filters_json(
            &filters
                .iter()
                .filter(|filter| model_table.columns.iter().any(|column| column.name.eq_ignore_ascii_case(&filter.column)))
                .cloned()
                .collect::<Vec<_>>(),
        ),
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
    by_from_table: Option<&str>,
) -> Option<BTreeMap<ScalarKey, ScalarKey>> {
    let by_index = model.table_index(by_table)?;
    let by_column = model.column_index(by_index, by_column)?;
    let by_key = related_key_column(model, table, key_column, by_index, by_key_column, by_from_table)?;
    let mut map = BTreeMap::new();
    for row in &model.tables[by_index].rows {
        if let (Some(key), Some(value)) = (row.get(by_key), row.get(by_column)) {
            let key = ScalarKey::from(key);
            // Blank and NaN keys never join: the evaluator rejects them before lookup, and the
            // related sort must leave those rows unmatched too (CodeRabbit, #3412).
            if !eligible_relationship_key(&key) {
                continue;
            }
            map.insert(relationship_key_of(&key), ScalarKey::from(value));
        }
    }
    Some(map)
}

/// Whether a relationship key can join: BLANK and NaN never do.
fn eligible_relationship_key(key: &ScalarKey) -> bool {
    *key != ScalarKey::Blank && !is_nan_key(key)
}

/// The column of `by_table` that joins it to `table`'s `key_column`, from the first relationship
/// that connects the two on that column.
fn related_key_column(
    model: &DataModel,
    table: usize,
    key_column: usize,
    by_index: usize,
    by_key_column: Option<&str>,
    by_from_table: Option<&str>,
) -> Option<usize> {
    for relationship in &model.relationships {
        if by_from_table.is_some_and(|from| !from.eq_ignore_ascii_case(&relationship.from_table)) {
            continue;
        }
        let Some(from) = model.table_index(&relationship.from_table) else { continue };
        let Some(to) = model.table_index(&relationship.to_table) else { continue };
        let Some(from_column) = model.column_index(from, &relationship.from_column) else { continue };
        let Some(to_column) = model.column_index(to, &relationship.to_column) else { continue };
        if from == table && to == by_index && from_column == key_column {
            let name = &model.tables[to].columns[to_column].name;
            if by_key_column.is_none_or(|chosen| name.eq_ignore_ascii_case(chosen)) {
                return Some(to_column);
            }
        }
        if to == table && from == by_index && to_column == key_column {
            let name = &model.tables[from].columns[from_column].name;
            if by_key_column.is_none_or(|chosen| name.eq_ignore_ascii_case(chosen)) {
                return Some(from_column);
            }
        }
    }
    None
}

/// `dataModel.find`: case-insensitive (or case-sensitive) text search over model rows, scoped to
/// one table and/or one column. Hidden columns are searched too: `find` looks at the model.
fn find(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.find";
    let query = required_identifier(p, CMD, "query")?;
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
/// session view state, not model data, so the reply says so. The sort uses the same validity
/// check as `dataModel.view`, so a related sort whose relationship was deleted is reported as
/// inactive here too (CodeRabbit, #3412).
fn view_state_json(model: Option<&DataModel>, view: &ModelView, table: &str) -> Json {
    let state = view.tables.get(&table.to_ascii_lowercase());
    let sort = match model {
        Some(model) => effective_sort(model, view, table).0,
        None => state.and_then(|state| state.sort.clone()),
    };
    let filters = state.map(|state| state.filters.as_slice()).unwrap_or(&[]);
    let live: Vec<ColumnFilter> = filters
        .iter()
        .filter(|filter| {
            model.is_none_or(|model| {
                model
                    .table_index(table)
                    .is_some_and(|index| model.tables[index].columns.iter().any(|column| column.name.eq_ignore_ascii_case(&filter.column)))
            })
        })
        .cloned()
        .collect();
    json!({
        "table": table,
        "sort": sort_json(sort.as_ref()),
        "filters": filters_json(&live),
        "view_state": true,
    })
}

/// The sort in force for `table` and, when it follows a related table, the map from the table's
/// key values to the related sort-key values. A sort whose relationship or column is gone returns
/// as inactive (`None`) instead of falling back to the table's own key column.
fn effective_sort(model: &DataModel, view: &ModelView, table: &str) -> (Option<TableSort>, Option<Option<BTreeMap<ScalarKey, ScalarKey>>>) {
    let Some(index) = model.table_index(table) else { return (None, None) };
    let state = view.tables.get(&table.to_ascii_lowercase());
    let sort = state.and_then(|state| state.sort.clone());
    let related = sort.as_ref().filter(|sort| sort.by_table.is_some() && sort.by_column.is_some()).and_then(|sort| {
        let column = model.column_index(index, &sort.column)?;
        let by_table = sort.by_table.as_deref().unwrap_or_default();
        let by_column = sort.by_column.as_deref().unwrap_or_default();
        Some(related_sort_map(model, index, column, by_table, by_column, sort.by_key_column.as_deref(), sort.by_from_table.as_deref()))
    });
    // A sort whose local column disappeared with a model rollback is not in force either.
    let sort = sort.filter(|sort| model.column_index(index, &sort.column).is_some());
    let sort = sort.filter(|_| !matches!(related, Some(None)));
    (sort, related)
}

/// `dataModel.sortTable`: sets a table's view sort to one of its columns. The model is untouched.
fn sort_table(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.sortTable";
    let table_name = required_identifier(p, CMD, "table")?;
    let column_name = required_identifier(p, CMD, "column")?;
    let descending = bool_param(p, "descending").unwrap_or(false);
    let (table, column) = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        let table = known_table(model, CMD, table_name)?;
        let column = known_column(model, CMD, &table, column_name)?;
        (table, column)
    };
    s.edit_dax_view_explicit(&[ExplicitView::TableSort(table.clone())], |view| {
        view.tables.entry(table.to_ascii_lowercase()).or_default().sort =
            Some(TableSort { column, by_table: None, by_column: None, by_key_column: None, by_from_table: None, descending });
    });
    Ok(view_state_json(s.dax_model.as_ref(), &s.dax_view, &table))
}

/// `dataModel.clearSort`: drops a table's view sort, leaving its filters in place.
fn clear_sort(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.clearSort";
    let table = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        known_table(model, CMD, required_identifier(p, CMD, "table")?)?
    };
    s.edit_dax_view_explicit(&[ExplicitView::TableSort(table.clone())], |view| {
        if let Some(state) = view.tables.get_mut(&table.to_ascii_lowercase()) {
            state.sort = None;
        }
    });
    Ok(view_state_json(s.dax_model.as_ref(), &s.dax_view, &table))
}

/// `dataModel.setFilter`: keeps only the rows whose value in a column is one of `values`, replacing
/// that column's earlier filter. An empty or absent `values` clears it.
fn set_filter(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setFilter";
    let values = filter_values(p, CMD)?;
    let table_name = required_identifier(p, CMD, "table")?;
    let column_name = required_identifier(p, CMD, "column")?;
    let (table, column) = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        let table = known_table(model, CMD, table_name)?;
        let column = known_column(model, CMD, &table, column_name)?;
        (table, column)
    };
    let target = ExplicitView::TableFilter(table.clone(), column.clone());
    s.edit_dax_view_explicit(&[target], |view| {
        let state = view.tables.entry(table.to_ascii_lowercase()).or_default();
        state.filters.retain(|filter| !filter.column.eq_ignore_ascii_case(&column));
        if !values.is_empty() {
            state.filters.push(ColumnFilter { column, values });
        }
    });
    Ok(view_state_json(s.dax_model.as_ref(), &s.dax_view, &table))
}

/// `dataModel.clearFilters`: drops every column filter a table has, leaving its sort in place.
fn clear_filters(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.clearFilters";
    let table = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        known_table(model, CMD, required_identifier(p, CMD, "table")?)?
    };
    let targets = s.dax_filter_targets(&table);
    s.edit_dax_view_explicit(&targets, |view| {
        if let Some(state) = view.tables.get_mut(&table.to_ascii_lowercase()) {
            state.filters.clear();
        }
    });
    Ok(view_state_json(s.dax_model.as_ref(), &s.dax_view, &table))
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
    let table_name = required_identifier(p, CMD, "table")?;
    let by_table_name = required_identifier(p, CMD, "by_table")?;
    let by_column_name = required_identifier(p, CMD, "by_column")?;
    let descending = bool_param(p, "descending").unwrap_or(false);
    let key_name = optional_string(p, "column").filter(|name| !name.trim().is_empty());
    let (table, by_table, by_column, key_column, by_key_column, by_from_table) = {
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
                let matching: Vec<(usize, usize, String)> =
                    candidates.iter().filter(|(table_column, _, _)| *table_column == index).cloned().collect();
                match matching.as_slice() {
                    [] => return Err(bad(CMD, format!("no relationship joins `{table}` and `{by_table}` on `{column}`"))),
                    [only] => only.clone(),
                    _ => {
                        return Err(bad(
                            CMD,
                            format!(
                                "more than one relationship joins `{table}` and `{by_table}` on `{column}`; pass a column that selects one relationship"
                            ),
                        ));
                    }
                }
            }
            None => candidates.first().cloned().ok_or_else(|| bad(CMD, "no relationship to sort by"))?,
        };
        if key_name.is_none() && candidates.len() > 1 {
            return Err(bad(CMD, format!("more than one relationship connects `{table}` and `{by_table}`; pass `column` to choose the key column")));
        }
        let key_column =
            model.tables[table_index].columns.get(chosen.0).map(|column| column.name.clone()).ok_or_else(|| bad(CMD, "no key column"))?;
        let by_key_column = model.tables[by_index].columns.get(chosen.1).map(|column| column.name.clone());
        (table, by_table, by_column, key_column, by_key_column, Some(chosen.2.clone()))
    };
    s.edit_dax_view_explicit(&[ExplicitView::TableSort(table.clone())], |view| {
        view.tables.entry(table.to_ascii_lowercase()).or_default().sort =
            Some(TableSort { column: key_column, by_table: Some(by_table), by_column: Some(by_column), by_key_column, by_from_table, descending });
    });
    Ok(view_state_json(s.dax_model.as_ref(), &s.dax_view, &table))
}

/// The `(table key column, other table's key column, relationship.from_table)` triples of
/// relationships connecting two tables, in the model's relationship order.
fn relationship_candidates(model: &DataModel, table: usize, by_table: usize) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    for relationship in &model.relationships {
        let Some(from) = model.table_index(&relationship.from_table) else { continue };
        let Some(to) = model.table_index(&relationship.to_table) else { continue };
        let Some(from_column) = model.column_index(from, &relationship.from_column) else { continue };
        let Some(to_column) = model.column_index(to, &relationship.to_column) else { continue };
        if from == table && to == by_table {
            out.push((from_column, to_column, relationship.from_table.clone()));
        } else if to == table && from == by_table {
            out.push((to_column, from_column, relationship.from_table.clone()));
        }
    }
    out
}

/// `dataModel.setShowHidden`: the Data View's Show Hidden Columns toggle; replies with the status
/// so the window and the tables agree after one round trip.
fn set_show_hidden(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setShowHidden";
    let show = p.get("show").and_then(Json::as_bool).ok_or_else(|| bad(CMD, "`show` is required (true or false)"))?;
    s.edit_dax_view_explicit(&[ExplicitView::ShowHidden], |view| view.show_hidden = show);
    status(s, &Json::Null)
}

/// `dataModel.setShowImplicitMeasures`: whether the Data View lists a measure for every numeric
/// column of a table; replies with the status, as [`set_show_hidden`] does.
fn set_show_implicit_measures(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setShowImplicitMeasures";
    let show = p.get("show").and_then(Json::as_bool).ok_or_else(|| bad(CMD, "`show` is required (true or false)"))?;
    s.edit_dax_view_explicit(&[ExplicitView::ShowImplicitMeasures], |view| view.show_implicit_measures = show);
    status(s, &Json::Null)
}

// ---------------------------------------------------------------- model metadata

/// `dataModel.setFormat`: sets a measure's format from a code, one of the presets, or a change to
/// the current code's decimal places. `format: null` clears it (General).
fn set_format(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setFormat";
    let name = required_identifier(p, CMD, "name")?;
    let mut model = edit_model(s, CMD)?;
    let index = measure_or_error(&model, CMD, name)?;
    let current = model.measures[index].format.clone();
    let mut explicit = true;
    let next = if p.get("format").is_some() {
        format_param(p, CMD)?
    } else if let Some(preset) = str_param(p, "preset") {
        let code =
            preset_code(preset).ok_or_else(|| bad(CMD, format!("unknown format preset `{preset}`; use Currency, Percent, Comma or Decimal")))?;
        if code.eq_ignore_ascii_case("General") { None } else { Some(code.to_string()) }
    } else if let Some(decimals) = p.get("decimals").and_then(Json::as_i64) {
        if !(-10..=10).contains(&decimals) {
            return Err(bad(CMD, "`decimals` is a change of at most 10 places"));
        }
        if decimals == 0 {
            // A zero-decimal request is a no-op: it owns no format write, even when a `preset`
            // key is present as null (CodeRabbit, #3412).
            explicit = false;
            current
        } else {
            let base = current.as_deref().filter(|code| !code.eq_ignore_ascii_case("general")).unwrap_or("0.00");
            Some(adjust_decimals(base, decimals as i32))
        }
    } else {
        return Err(bad(CMD, "setFormat needs `format`, `preset` or `decimals`"));
    };
    if let Some(code) = &next
        && code.chars().count() > MAX_FORMAT_LEN
    {
        return Err(bad(CMD, format!("a format code holds at most {MAX_FORMAT_LEN} characters")));
    }
    model.measures[index].format = next;
    // `decimals: 0` changes nothing and records no write; every other assignment owns the
    // format write even when it stores the same code, so an older group's rollback cannot undo
    // a later command's explicit format (CodeRabbit, #3412).
    let measure_name = model.measures[index].name.clone();
    if explicit { commit_explicit(s, CMD, model, &[ExplicitModel::MeasureFormat(measure_name)]) } else { commit(s, CMD, model) }
}

/// `dataModel.setColumnHidden`: hides a column in the Data View (metadata, saved with the model
/// document). `hidden` defaults to true.
fn set_column_hidden(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setColumnHidden";
    let table_name = required_identifier(p, CMD, "table")?;
    let column_name = required_identifier(p, CMD, "column")?;
    let hidden = bool_param(p, "hidden").unwrap_or(true);
    let (table, column) = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        let table = known_table(model, CMD, table_name)?;
        let column = known_column(model, CMD, &table, column_name)?;
        (table, column)
    };
    let mut metadata = s.dax_metadata.clone();
    let entry = metadata.column_mut(&table, &column).ok_or_else(|| bad(CMD, format!("no metadata for `{table}[{column}]`")))?;
    entry.hidden = hidden;
    s.set_dax_metadata_explicit(metadata, &[ExplicitMeta::ColumnHidden(table.clone(), column.clone())]);
    status(s, &Json::Null)
}

/// `dataModel.setColumnType`: declares a column's model type after proving every stored value can
/// hold it, so a rejected change leaves the type unchanged. A marked date column must stay DateTime.
fn set_column_type(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setColumnType";
    let table_name = required_identifier(p, CMD, "table")?;
    let column_name = required_identifier(p, CMD, "column")?;
    let type_name = required_str(p, CMD, "data_type")?;
    let target = ModelType::parse(type_name)
        .ok_or_else(|| bad(CMD, format!("unknown model type `{type_name}`; use Int64, Double, Decimal, Currency, String, Boolean or DateTime")))?;
    let mut model = edit_model(s, CMD)?;
    let table_index = find_table(&model, table_name).ok_or_else(|| bad(CMD, format!("unknown table `{table_name}`")))?;
    let column = known_column(&model, CMD, &model.tables[table_index].name, column_name)?;
    let column_index = find_column(&model, table_index, &column).ok_or_else(|| bad(CMD, format!("unknown column `{column}`")))?;
    let table = model.tables[table_index].name.clone();
    if s.dax_metadata.table(&table).and_then(|metadata| metadata.date_column.as_deref()).is_some_and(|date| date.eq_ignore_ascii_case(&column))
        && target != ModelType::DateTime
    {
        return Err(bad(CMD, format!("unmark `{table}` as a date table (dataModel.unmarkDateTable) before changing `{column}` away from DateTime")));
    }
    for (row, values) in model.tables[table_index].rows.iter().enumerate() {
        let value = values.get(column_index).cloned().unwrap_or(Scalar::Blank);
        if !target.accepts(&value) {
            return Err(bad(
                CMD,
                format!("row {} of `{table}[{column}]` holds `{}`, which is not a valid {}", row + 1, scalar_text(&value), target.name()),
            ));
        }
    }
    model.tables[table_index].columns[column_index].data_type = Some(target.name().to_string());
    store_model_column_type(s, CMD, model, &table, &column)?;
    status(s, &Json::Null)
}

/// `dataModel.setSummarizeBy`: sets how a column's values are summarized in a data field
/// (metadata). `null` resets it to the type's default.
fn set_summarize_by(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setSummarizeBy";
    let table_name = required_identifier(p, CMD, "table")?;
    let column_name = required_identifier(p, CMD, "column")?;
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
    let (table, column) = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        let table = known_table(model, CMD, table_name)?;
        let column = known_column(model, CMD, &table, column_name)?;
        (table, column)
    };
    let mut metadata = s.dax_metadata.clone();
    let entry = metadata.column_mut(&table, &column).ok_or_else(|| bad(CMD, format!("no metadata for `{table}[{column}]`")))?;
    entry.summarize_by = summarize;
    s.set_dax_metadata_explicit(metadata, &[ExplicitMeta::ColumnSummarize(table.clone(), column.clone())]);
    status(s, &Json::Null)
}

/// `dataModel.markDateTable`: marks a column as the table's date table after proving it is a
/// contiguous run of unique dates, in any row order. Time-of-day and gaps both reject the command.
/// The error a measured date column fails with: it must hold a contiguous, unique run of midnight
/// dates. Shared by `dataModel.markDateTable` and the model load so an imported mark is judged by
/// the same rule the command enforces (CodeRabbit, #3412).
pub(crate) fn validate_date_column(model: &DataModel, cmd: &str, table_index: usize, column_index: usize) -> Result<()> {
    let table = model.tables[table_index].name.clone();
    let column = model.tables[table_index].columns.get(column_index).map(|column| column.name.clone()).unwrap_or_default();
    let rows = &model.tables[table_index].rows;
    if rows.is_empty() {
        return Err(bad(cmd, format!("`{table}[{column}]` has no rows to validate")));
    }
    // Excel does not care about the row order: the column is a date table's date key whatever
    // order the rows arrived in. Collect each serial with its row so a rejection still names rows.
    let mut serials: Vec<(f64, usize)> = Vec::with_capacity(rows.len());
    for (row, values) in rows.iter().enumerate() {
        let value = values.get(column_index).cloned().unwrap_or(Scalar::Blank);
        match value {
            Scalar::DateTime(serial) if serial.is_finite() && serial.fract() == 0.0 && (0.0..=2_958_465.0).contains(&serial) => {
                serials.push((serial, row))
            }
            Scalar::DateTime(serial) if serial.is_finite() => {
                return Err(bad(cmd, format!("row {} of `{table}[{column}]` holds a time of day ({serial}), not a midnight date", row + 1)));
            }
            Scalar::String(text) => match iso_date_serial(&text) {
                Some(serial) => serials.push((serial, row)),
                None => return Err(bad(cmd, format!("row {} of `{table}[{column}]` holds `{text}`, which is not a date", row + 1))),
            },
            other => {
                return Err(bad(cmd, format!("row {} of `{table}[{column}]` holds `{}`, which is not a date", row + 1, scalar_text(&other))));
            }
        }
    }
    serials.sort_by(|left, right| left.0.total_cmp(&right.0));
    for pair in serials.windows(2) {
        let (Some(first), Some(second)) = (pair.first(), pair.get(1)) else { continue };
        let step = second.0 - first.0;
        if step == 0.0 {
            return Err(bad(
                cmd,
                format!("`{table}[{column}]` repeats the date at rows {} and {}; a date table needs one row per date", first.1 + 1, second.1 + 1),
            ));
        }
        if (step - 1.0).abs() > 1e-9 {
            return Err(bad(
                cmd,
                format!("`{table}[{column}]` is not contiguous between rows {} and {}; a date table needs every date", first.1 + 1, second.1 + 1),
            ));
        }
    }
    Ok(())
}

/// Validates every date-table mark an imported model carries before the load commits it: a mark
/// the metadata parser accepted because the column exists must still name a valid contiguous run
/// of midnight dates (CodeRabbit, #3412).
pub(crate) fn validate_loaded_date_tables(model: &DataModel, metadata: &ModelMetadata) -> Result<()> {
    const CMD: &str = "dataModel.load";
    for table in &metadata.tables {
        let Some(date) = table.date_column.as_deref() else { continue };
        let table_index = model.table_index(&table.name).ok_or_else(|| bad(CMD, format!("date table `{}` is not in the model", table.name)))?;
        let column = known_column(model, CMD, &table.name, date)?;
        let column_index =
            model.column_index(table_index, &column).ok_or_else(|| bad(CMD, format!("unknown column `{column}` in table `{}`", table.name)))?;
        if let Some(declared) = model.tables[table_index].columns[column_index].data_type.clone()
            && ModelType::parse(&declared) != Some(ModelType::DateTime)
        {
            return Err(bad(CMD, format!("date table `{}` marks `{date}`, which is `{declared}`, not a date column", table.name)));
        }
        validate_date_column(model, CMD, table_index, column_index)?;
    }
    Ok(())
}

fn mark_date_table(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.markDateTable";
    let table_name = required_identifier(p, CMD, "table")?;
    let column_name = required_identifier(p, CMD, "column")?;
    let mut model = edit_model(s, CMD)?;
    let table_index = find_table(&model, table_name).ok_or_else(|| bad(CMD, format!("unknown table `{table_name}`")))?;
    let column = known_column(&model, CMD, table_name, column_name)?;
    let column_index = model.column_index(table_index, &column).ok_or_else(|| bad(CMD, format!("unknown column `{column}`")))?;
    let table = model.tables[table_index].name.clone();
    if let Some(declared) = model.tables[table_index].columns[column_index].data_type.clone()
        && ModelType::parse(&declared) != Some(ModelType::DateTime)
    {
        return Err(bad(CMD, format!("`{table}[{column}]` is `{declared}`, not a date column; set its data type to DateTime first")));
    }
    validate_date_column(&model, CMD, table_index, column_index)?;
    if model.tables[table_index].columns[column_index].data_type.is_none() {
        model.tables[table_index].columns[column_index].data_type = Some("DateTime".to_string());
    }
    let mut metadata = s.dax_metadata.clone();
    let entry = metadata.table_mut(&table).ok_or_else(|| bad(CMD, format!("no metadata for table `{table}`")))?;
    entry.date_column = Some(column);
    store_model(s, CMD, model)?;
    s.set_dax_metadata_explicit(metadata, &[ExplicitMeta::TableDate(table.clone())]);
    status(s, &Json::Null)
}

/// `dataModel.unmarkDateTable`: clears the table's date column (metadata), refusing a table that
/// is not marked.
fn unmark_date_table(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.unmarkDateTable";
    let table = {
        let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
        known_table(model, CMD, required_identifier(p, CMD, "table")?)?
    };
    let mut metadata = s.dax_metadata.clone();
    let entry = metadata.table_mut(&table).ok_or_else(|| bad(CMD, format!("no metadata for table `{table}`")))?;
    if entry.date_column.is_none() {
        return Err(bad(CMD, format!("`{table}` is not marked as a date table")));
    }
    entry.date_column = None;
    s.set_dax_metadata_explicit(metadata, &[ExplicitMeta::TableDate(table.clone())]);
    status(s, &Json::Null)
}

/// `dataModel.validate`: referential integrity and relationship cardinality, read from the model's
/// own rows. Read-only: the report is not stored and the model is not touched.
fn validate(s: &mut Session, _: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.validate";
    let model = s.dax_model.as_ref().ok_or_else(|| bad(CMD, "no data model loaded"))?;
    serde_json::to_value(gridcraft_dax::validate_model(model)).map_err(|error| bad(CMD, format!("cannot serialize the report: {error}")))
}

/// A scalar as JSON: its number, string or bool, `null` for BLANK and for a value JSON cannot
/// carry.
fn value_json(value: &gridcraft_dax::Scalar) -> Json {
    serde_json::to_value(value).unwrap_or(Json::Null)
}

/// A table value as `{columns, rows}`: the column names and one array per row, cells through
/// [`value_json`].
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

    /// `dataModel.load` takes JSON text or a model object; malformed input and no source are
    /// errors.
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

    /// A loaded model answers status, evaluates a formula and a measure, returns a table and
    /// pivots it.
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

    /// Evaluating with no model, an unknown table reference or a missing measure is an error.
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

    /// A `dataModel.*` edit adds no workbook undo step, so Undo never discards a measure or a
    /// relationship.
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

    /// A rolled-back group puts the model, its metadata, the Data View, the workbook and the
    /// selection back as they were.
    #[test]
    fn a_failed_group_rolls_back_the_data_model_state() {
        // The model, its metadata and the Data View are session state, edited without an undo
        // step: a group that rolls back must put them back too, or a failed group leaves the model
        // changed while the workbook and selection revert (CodeRabbit, #3422).
        let (path, dir) = write_model(
            "group-rollback",
            r#"{
                "tables": [{"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"}],
                            "rows":[["East",10],["West",20]]}],
                "relationships": [],
                "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
            }"#,
        );
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let wb_before = s.doc().expect("doc").wb.clone();
        let selection_before = s.doc().expect("doc").selection.clone();
        let model_before = s.dax_model.clone();
        let metadata_before = s.dax_metadata.clone();
        let view_before = s.dax_view.clone();

        let token = s.group_begin("Doomed").expect("group");
        s.execute("dataModel.addMeasure", json!({"name": "Double Sales", "formula": "1", "table": "Sales"})).expect("first command");
        s.execute("dataModel.setColumnHidden", json!({"table": "Sales", "column": "Region"})).expect("metadata edit");
        s.execute("dataModel.sortTable", json!({"table": "Sales", "column": "Amount"})).expect("view edit");
        s.execute("home.insertSheet", json!({})).expect("workbook edit");
        // The second model command fails; the group's rollback takes back the first.
        assert!(s.execute("dataModel.addMeasure", json!({"name": "Double Sales", "formula": "2"})).is_err(), "duplicate measure");
        s.group_rollback(token).expect("rollback");

        assert_eq!(s.dax_model, model_before, "the model is back as it was");
        assert_eq!(s.dax_metadata, metadata_before, "the metadata is back as it was");
        assert_eq!(s.dax_view, view_before, "the Data View is back as it was");
        assert!(std::sync::Arc::ptr_eq(&s.doc().expect("doc").wb, &wb_before), "the workbook is back as it was");
        assert_eq!(s.doc().expect("doc").selection, selection_before, "the selection is back as it was");
        assert_eq!(s.execute("dataModel.evaluate", json!({"measure": "Total Sales"})).expect("eval")["value"], 30.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The status entry for `name`, panicking when the measure is not listed.
    fn measure<'a>(status: &'a Json, name: &str) -> &'a Json {
        status["measures"].as_array().expect("measures").iter().find(|m| m["name"] == name).expect("measure")
    }

    /// A group that closes its document and then fails still takes its data-model edits back.
    #[test]
    fn a_group_that_closes_its_document_and_fails_still_rolls_the_model_back() {
        // Closing the document takes the workbook away, but not the group: the call that opened it
        // is still running and has to take back the data-model edits it made before the close, or
        // a failed group leaves the model changed with nothing left to undo (CodeRabbit, #3412).
        let (path, dir) = fixture("group-close-fails");
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let uid = s.documents()[0].uid;
        let model_before = s.dax_model.clone();
        let metadata_before = s.dax_metadata.clone();
        let view_before = s.dax_view.clone();

        let failed: Result<()> = s.grouped("Doomed", |s| {
            s.execute("dataModel.addMeasure", json!({"name": "Double Sales", "formula": "1", "table": "Sales"}))?;
            s.execute("dataModel.setColumnHidden", json!({"table": "Sales", "column": "Region"}))?;
            s.execute("dataModel.sortTable", json!({"table": "Sales", "column": "Amount"}))?;
            s.execute("file.close", json!({"force": true, "document": true}))?;
            Err(EngineError::Other("the step after the close failed".into()))
        });
        assert!(failed.is_err(), "the closure's error is the one reported");
        assert!(s.documents().is_empty(), "the document closed");
        assert!(!s.in_group(uid), "the group ended with its rollback");
        assert_eq!(s.dax_model, model_before, "the model is back as it was");
        assert_eq!(s.dax_metadata, metadata_before, "the metadata is back as it was");
        assert_eq!(s.dax_view, view_before, "the Data View is back as it was");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A group that closes its document and then fails takes back the steps its recording kept
    /// for it, not just the edits.
    #[test]
    fn a_failed_group_that_closed_its_document_takes_back_its_recorded_steps() {
        // The recording outlives the document close, so the editor's buffer still holds the
        // `dataModel.*` step. Rolling the group back reverts the edit; a step left behind would be
        // replayed onto a model that no longer has the change, so it goes with the edit
        // (CodeRabbit, #3412).
        let (path, dir) = fixture("group-close-fails-recording");
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let uid = s.documents()[0].uid;
        let model_before = s.dax_model.clone();

        s.start_recording();
        let failed: Result<()> = s.grouped("Doomed", |s| {
            s.execute("dataModel.addMeasure", json!({"name": "Double Sales", "formula": "1", "table": "Sales"}))?;
            s.execute("file.close", json!({"force": true, "document": true}))?;
            Err(EngineError::Other("the step after the close failed".into()))
        });
        assert!(failed.is_err(), "the closure's error is the one reported");
        assert!(s.documents().is_empty(), "the document closed");
        assert!(!s.in_group(uid), "the group ended with its rollback");
        assert_eq!(s.dax_model, model_before, "the model is back as it was");
        let recorded: Vec<String> = s.recorder.as_ref().expect("the recording is still running").steps.iter().map(|step| step.id.clone()).collect();
        assert!(recorded.is_empty(), "no step of the failed group is left to replay: {recorded:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A group that closes its document and succeeds keeps its data-model edits and leaves no
    /// group open.
    #[test]
    fn a_group_that_closes_its_document_keeps_the_model_edits() {
        // The other half of the same rule: a group that succeeds leaves its data-model edits
        // alone, closed document or not, and is gone.
        let (path, dir) = fixture("group-close-succeeds");
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let uid = s.documents()[0].uid;

        let added = s.grouped("Closing", |s| {
            s.execute("dataModel.addMeasure", json!({"name": "Double Sales", "formula": "1", "table": "Sales"}))?;
            s.execute("file.close", json!({"force": true, "document": true}))?;
            Ok("done")
        });
        assert_eq!(added.expect("group ends"), "done");
        assert!(s.documents().is_empty(), "the document closed");
        assert!(!s.in_group(uid), "the group ended at the close");
        assert!(s.dax_model.as_ref().is_some_and(|model| model.measure_index("Double Sales").is_some()), "the measure stays");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A nested group hands its data-model edits to the outer group, whose rollback takes them
    /// back.
    #[test]
    fn a_nested_group_hands_its_model_edits_to_the_outer_group() {
        // A nested group ends on its own but makes no step of its own: if the outer group rolls
        // back, the measure the inner one added goes with it (CodeRabbit, #3412).
        let (path, dir) = fixture("nested-groups");
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let model_before = s.dax_model.clone();

        let failed: Result<()> = s.grouped("Outer", |s| {
            s.grouped("Inner", |s| s.execute("dataModel.addMeasure", json!({"name": "Inner Sales", "formula": "1", "table": "Sales"})))?;
            Err(EngineError::Other("the outer step failed".into()))
        });
        assert!(failed.is_err(), "the closure's error is the one reported");
        assert_eq!(s.dax_model, model_before, "the outer rollback took back the inner group's measure");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The same handover after the nested group closed its document: the outer rollback still
    /// takes its edits back.
    #[test]
    fn a_nested_group_that_closed_its_document_still_hands_back_its_edits() {
        // The same rule once the inner group has taken the workbook away: the close leaves no
        // undo step for the changes to fold into, but the outer group still owns them when it
        // rolls back (CodeRabbit, #3412).
        let (path, dir) = fixture("nested-groups-close");
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let uid = s.documents()[0].uid;
        let model_before = s.dax_model.clone();

        let failed: Result<()> = s.grouped("Outer", |s| {
            s.grouped("Inner", |s| {
                s.execute("dataModel.addMeasure", json!({"name": "Inner Sales", "formula": "1", "table": "Sales"}))?;
                s.execute("file.close", json!({"force": true, "document": true}))?;
                Ok(())
            })?;
            Err(EngineError::Other("the step after the inner group failed".into()))
        });
        assert!(failed.is_err(), "the closure's error is the one reported");
        assert!(s.documents().is_empty(), "the document closed");
        assert!(!s.in_group(uid), "the outer group ended with its rollback");
        assert_eq!(s.dax_model, model_before, "the outer rollback took back the inner group's measure");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Rolling back one document's group keeps the edit another document's open group made.
    #[test]
    fn rolling_back_one_documents_group_keeps_another_documents_edit() {
        // The model is session state: rolling back the group open on one document must take back
        // that group's edits only, not the ones a group open on another document made since
        // (CodeRabbit, #3412).
        let (path, dir) = fixture("two-groups");
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let model_before = s.dax_model.clone();

        let first = s.group_begin("First").expect("group on the first document");
        s.execute("dataModel.addMeasure", json!({"name": "Sales A", "formula": "1", "table": "Sales"})).expect("edit on A");
        s.new_workbook();
        let second = s.group_begin("Second").expect("group on the second document");
        s.execute("dataModel.addMeasure", json!({"name": "Sales B", "formula": "2", "table": "Sales"})).expect("edit on B");

        s.group_rollback(first).expect("roll back A");
        assert!(s.group_is_open(&second), "the other document's group is still open");
        let measures = s.dax_model.as_ref().expect("model").measures.clone();
        assert!(measures.iter().any(|measure| measure.name == "Sales B"), "B's edit survives A's rollback: {measures:?}");
        assert!(!measures.iter().any(|measure| measure.name == "Sales A"), "A's own edit went");

        s.group_rollback(second).expect("roll back B");
        assert_eq!(s.dax_model, model_before, "both groups' edits are gone");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Two documents' groups edit the same measure: the failed command's bulk rollback must
    /// revert their writes newest first, not leave the newer group's intermediate value behind
    /// (CodeRabbit, #3412).
    #[test]
    fn a_bulk_rollback_reverts_two_documents_edits_newest_first() {
        let (path, dir) = fixture("bulk-rollback-order");
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let model_before = s.dax_model.clone();

        let first = s.group_begin("A").expect("group on the first document");
        s.execute("dataModel.updateMeasure", json!({"name": "Total Sales", "formula": "1"})).expect("A's edit");
        s.new_workbook();
        let second = s.group_begin("B").expect("group on the second document");
        s.execute("dataModel.updateMeasure", json!({"name": "Total Sales", "formula": "2"})).expect("B's first edit");

        s.rollback_groups_from(first.id);
        assert!(!s.group_is_open(&first) && !s.group_is_open(&second), "both groups went");
        assert_eq!(s.dax_model, model_before, "the measure is back at its original formula");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Rolling back one group leaves another document's later write to the same measure alone even
    /// when that write happens to restore the value the first group left (CodeRabbit, #3412).
    #[test]
    fn a_rollback_keeps_another_documents_equal_later_write() {
        let (path, dir) = fixture("equal-later-write");
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let model_before = s.dax_model.clone();
        let formula = |s: &Session| {
            s.dax_model.as_ref().expect("model").measures.iter().find(|measure| measure.name == "Total Sales").expect("measure").formula.clone()
        };

        let first = s.group_begin("A").expect("group on the first document");
        s.execute("dataModel.updateMeasure", json!({"name": "Total Sales", "formula": "1"})).expect("A's edit");
        s.new_workbook();
        let second = s.group_begin("B").expect("group on the second document");
        s.execute("dataModel.updateMeasure", json!({"name": "Total Sales", "formula": "2"})).expect("B's first edit");
        s.execute("dataModel.updateMeasure", json!({"name": "Total Sales", "formula": "1"})).expect("B's second edit");

        s.group_rollback(first).expect("roll back A");
        assert_eq!(formula(&s), "1", "B's final write stays though its value equals A's");
        s.group_rollback(second).expect("roll back B");
        assert_eq!(s.dax_model, model_before, "B's own rollback restores the original measure");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Add, update (rename and format included) and delete a measure, each with its error cases.
    #[allow(clippy::cognitive_complexity)]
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

        let status = s.execute("dataModel.deleteMeasure", json!({"name": "triple sales"})).expect("delete");
        assert_eq!(status["measures"].as_array().expect("measures").len(), 1);
        assert!(s.execute("dataModel.evaluate", json!({"measure": "Triple Sales"})).is_err(), "the deleted measure is gone");
        assert!(s.execute("dataModel.deleteMeasure", json!({"name": "Triple Sales"})).is_err(), "already deleted");
        assert!(s.execute("dataModel.deleteMeasure", json!({"name": "Total Sales"})).is_ok(), "the last measure can go");
        assert!(s.execute("dataModel.status", json!({})).expect("status")["measures"].as_array().expect("measures").is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Add and delete relationships, with the model's spelling and the declared column types in
    /// the status reply.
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
        // The default flags are one-directional and active.
        assert_eq!(s.execute("dataModel.evaluate", json!({"measure": "Total Sales"})).expect("eval")["value"], 30.0);

        let status = s
            .execute(
                "dataModel.addRelationship",
                json!({"from_table": "Sales", "from_column": "Region", "to_table": "Products", "to_column": "Name", "bidirectional": true, "inactive": true}),
            )
            .expect("second relationship");
        assert!(status["relationships"][1]["bidirectional"].as_bool().expect("bool"));
        assert!(status["relationships"][1]["inactive"].as_bool().expect("bool"));
        // A bidirectional relationship no longer makes filter propagation recurse forever: the
        // evaluator stops when propagation revisits a table on the current path.
        assert_eq!(s.execute("dataModel.evaluate", json!({"measure": "Total Sales"})).expect("bidirectional eval")["value"], 30.0);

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

    /// A measure with an unparsable formula still blocks a rename or delete of the measure it
    /// names, while an unrelated broken measure blocks nothing.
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

    /// A rename or delete is refused while another measure's formula references the target, and
    /// succeeds once the dependent is gone.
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
    #[test]
    fn an_unchanged_measure_assignment_is_still_its_own_write() {
        let (path, dir) = fixture("unchanged-measure-write");
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let original = measure(&s.execute("dataModel.status", json!({})).expect("status"), "Total Sales")["formula"].clone();
        let formula = |s: &Session| {
            s.dax_model.as_ref().expect("model").measures.iter().find(|measure| measure.name == "Total Sales").expect("measure").formula.clone()
        };

        let first = s.group_begin("First").expect("group A");
        s.execute("dataModel.updateMeasure", json!({"name": "Total Sales", "formula": "1"})).expect("A sets 1");
        s.new_workbook();
        let second = s.group_begin("Second").expect("group B on another document");
        s.execute("dataModel.updateMeasure", json!({"name": "Total Sales", "formula": "1"})).expect("B sets 1 again");

        // Roll back A while B's equal assignment is still open: B's write must survive.
        s.group_rollback(first).expect("roll back A");
        assert_eq!(formula(&s), "1", "B's equal later assignment survives A's rollback");
        s.group_rollback(second).expect("roll back B");
        assert_eq!(measure(&s.execute("dataModel.status", json!({})).expect("status"), "Total Sales")["formula"], original, "both writes went back");
        let _ = std::fs::remove_dir_all(dir);
    }
}
