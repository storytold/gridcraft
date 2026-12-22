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

use gridcraft_core::date::{datetime_from_serial, serial_from_ymd};
use gridcraft_core::{DateSystem, Value as CoreValue};
use gridcraft_dax::model::{ColumnMetadata, ModelMetadata, summarize_by_name};
use gridcraft_dax::value::relationship_key_of_value;
use gridcraft_dax::{
    Binder, DataModel, Evaluator, Expr, ExprKind, Measure, Relationship, Scalar, ScalarKey, parse_expression, pivot_cross, pivot_fields,
};
use gridcraft_numfmt::{NumberFormat, format_value};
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
            "{formula?, measure?, table?: bool} → scalar or table",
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
/// booleans, no trailing `.0`, and Currency as its decimal amount rather than its scaled integer.
fn scalar_text(value: &Scalar) -> String {
    match value {
        Scalar::Blank => String::new(),
        Scalar::Boolean(value) => if *value { "TRUE" } else { "FALSE" }.to_string(),
        Scalar::Integer(value) => value.to_string(),
        Scalar::Currency(value) => Scalar::Currency(*value).to_dax_text(),
        Scalar::Decimal(value) => number_text(*value),
        Scalar::DateTime(value) => number_text(*value),
        Scalar::String(value) => value.clone(),
    }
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

    /// Whether one stored value can be held as this type. `dataModel.setColumnType` validates the
    /// whole column before it commits, so a rejected value leaves the type unchanged.
    fn accepts(self, value: &Scalar) -> bool {
        let integral_in_range = |number: f64| number.is_finite() && number.fract() == 0.0 && number >= -(2f64.powi(63)) && number < 2f64.powi(63);
        let scaled_in_range = |number: f64| {
            // Currency is stored as a scaled i64. Formatting to four decimals and parsing back
            // checks the representable value without binary scaling error deciding the answer
            // (CodeRabbit, #3422 follow-ups).
            let rounded = format!("{number:.4}").parse::<f64>().ok();
            rounded.is_some_and(|value| value == number)
                && (number * 10_000.0).is_finite()
                && number >= -(2f64.powi(63)) / 10_000.0
                && number < 2f64.powi(63) / 10_000.0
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
    if let Some(rest) = text.get(10..) {
        let rest = rest.trim_start_matches(['T', ' ']);
        if !matches!(rest, "" | "00:00" | "00:00:00") {
            return None;
        }
    }
    let serial = serial_from_ymd(DateSystem::D1900, year, month, day)?;
    let parsed = datetime_from_serial(DateSystem::D1900, serial)?;
    if parsed.year != year as i32 || parsed.month != month as u32 || parsed.day != day as u32 {
        return None;
    }
    Some(serial)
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
    format_value(&core_value, &number_format, DateSystem::D1900).text
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FormatTokenKind {
    Placeholder,
    Literal,
}

struct FormatToken {
    start: usize,
    end: usize,
    ch: char,
    kind: FormatTokenKind,
}

/// Splits a format-code section into active numeric characters and quoted/escaped literals.
fn format_tokens(text: &str) -> Vec<FormatToken> {
    let mut tokens = Vec::new();
    let last_close = text.rfind(']');
    let mut chars = text.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        let end = start + ch.len_utf8();
        let (kind, end) = match ch {
            '"' => {
                let mut quoted_end = end;
                for (index, next) in chars.by_ref() {
                    quoted_end = index + next.len_utf8();
                    if next == '"' {
                        break;
                    }
                }
                (FormatTokenKind::Literal, quoted_end)
            }
            '\\' | '_' | '*' => {
                let mut skipped_end = end;
                if let Some((index, next)) = chars.next() {
                    skipped_end = index + next.len_utf8();
                }
                (FormatTokenKind::Literal, skipped_end)
            }
            '[' => {
                if last_close.is_some_and(|close| close > start) {
                    let mut bracket_end = end;
                    for (index, next) in chars.by_ref() {
                        bracket_end = index + next.len_utf8();
                        if next == ']' {
                            break;
                        }
                    }
                    (FormatTokenKind::Literal, bracket_end)
                } else {
                    (FormatTokenKind::Literal, end)
                }
            }
            '0' | '#' | '?' => (FormatTokenKind::Placeholder, end),
            _ => (FormatTokenKind::Literal, end),
        };
        tokens.push(FormatToken { start, end, ch, kind });
    }
    tokens
}

fn active_dot(head: &str) -> Option<usize> {
    format_tokens(head).into_iter().find(|token| token.ch == '.' && token.kind == FormatTokenKind::Literal).map(|token| token.start)
}

/// Byte positions of the decimal placeholders after the decimal point (format codes are ASCII).
fn decimal_digits(head: &str, dot: usize) -> Vec<usize> {
    let mut digits = Vec::new();
    let mut after_dot = false;
    let mut previous_end = dot + 1;
    for token in format_tokens(head) {
        if !after_dot {
            if token.start == dot && token.ch == '.' && token.kind == FormatTokenKind::Literal {
                after_dot = true;
            }
            continue;
        }
        if token.start != previous_end || token.kind != FormatTokenKind::Placeholder {
            break;
        }
        digits.push(token.start);
        previous_end = token.end;
    }
    digits
}

/// One more decimal place in the first format section.
fn increase_decimal(head: &mut String) {
    match active_dot(head) {
        Some(dot) => {
            let digits = decimal_digits(head, dot);
            let at = digits.last().map(|index| index + 1).unwrap_or(dot + 1);
            head.insert(at, '0');
        }
        None => {
            let tokens = format_tokens(head);
            let exponent =
                tokens.iter().position(|token| token.kind == FormatTokenKind::Literal && token.ch.eq_ignore_ascii_case(&'E')).unwrap_or(tokens.len());
            let at =
                tokens[..exponent].iter().rev().find(|token| token.kind == FormatTokenKind::Placeholder).map(|token| token.end).unwrap_or(head.len());
            head.insert_str(at, ".0");
        }
    }
}

/// One fewer decimal place in the first format section; at zero places the decimal point goes too,
/// as Excel does.
fn decrease_decimal(head: &mut String) {
    let Some(dot) = active_dot(head) else { return };
    let digits = decimal_digits(head, dot);
    let Some(&last) = digits.last() else { return };
    head.remove(last);
    if decimal_digits(head, dot).is_empty() {
        head.remove(dot);
    }
}

/// Excel's Increase/Decrease Decimal on a format code: `delta` places more (or fewer), the rest of
/// the format (currency sign, thousands separator, percent sign) unchanged.
fn adjust_decimals(format: &str, delta: i32) -> String {
    let code = if format.eq_ignore_ascii_case("general") { "0.00".to_string() } else { preset_code(format).unwrap_or(format).to_string() };
    let first_end = format_tokens(&code)
        .into_iter()
        .find(|token| token.kind == FormatTokenKind::Literal && token.ch == ';')
        .map(|token| token.start)
        .unwrap_or(code.len());
    let (head, tail) = code.split_at(first_end);
    let mut head = head.to_string();
    for _ in 0..delta.unsigned_abs().min(10) {
        if delta > 0 {
            increase_decimal(&mut head);
        } else {
            decrease_decimal(&mut head);
        }
    }
    format!("{head}{tail}")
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

fn split_qualified_implicit_measure(measure: &str) -> Option<(String, String)> {
    let measure = measure.trim();
    if let Some(rest) = measure.strip_prefix('\'') {
        let mut table = String::new();
        let mut chars = rest.char_indices().peekable();
        while let Some((index, ch)) = chars.next() {
            if ch == '\'' {
                if matches!(chars.peek(), Some((_, '\''))) {
                    chars.next();
                    table.push('\'');
                    continue;
                }
                let after = rest.get(index + 1..)?;
                let caption = after.strip_prefix('[')?.strip_suffix(']')?;
                return Some((table, caption.replace("]]", "]")));
            }
            table.push(ch);
        }
        return None;
    }
    let open = measure.find('[')?;
    let table = measure[..open].trim_end();
    let caption = measure.get(open + 1..)?.strip_suffix(']')?;
    (!table.is_empty()).then(|| (table.to_string(), caption.replace("]]", "]")))
}

fn select_implicit_measure(entries: &[ImplicitMeasure], requested: &str) -> Result<Option<ImplicitMeasure>> {
    let requested = requested.trim();
    let matches: Vec<&ImplicitMeasure> = entries.iter().filter(|entry| entry.name.eq_ignore_ascii_case(requested)).collect();
    match matches.as_slice() {
        [single] => return Ok(Some((*single).clone())),
        [first, ..] => {
            return Err(EngineError::Other(format!("implicit measure `{requested}` is ambiguous; qualify it as `{}[{}]`", first.table, first.name)));
        }
        [] => {}
    }
    if let Some((table, caption)) = split_qualified_implicit_measure(requested) {
        return Ok(entries.iter().find(|entry| entry.table.eq_ignore_ascii_case(&table) && entry.name.eq_ignore_ascii_case(&caption)).cloned());
    }
    Ok(None)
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
            // The same formula a model PivotTable shows under this caption (`Count` is COUNT,
            // so both count the column's non-blank values).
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

fn load(s: &mut Session, p: &Json) -> Result<Json> {
    // Native hosts pass a path; browser hosts pass the JSON text or object they read from the
    // file picker (wasm has no filesystem).
    let text = if let Some(json) = p.get("json").and_then(Json::as_str) {
        json.to_string()
    } else if let Some(model) = p.get("model") {
        serde_json::to_string(model).map_err(|error| EngineError::Other(format!("invalid model JSON: {error}")))?
    } else if let Some(path) = p.get("path").and_then(Json::as_str) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            // The ordinary file reader's bounds apply here too: the path must stay inside the
            // configured automation roots and only a regular file of at most 2 GB is read before
            // decoding, so a huge file cannot be buffered to EOF first (CodeRabbit, #3422).
            let bytes = crate::io::read_file(path)?;
            String::from_utf8(bytes).map_err(|_| EngineError::Other(format!("{path}: the model file is not valid UTF-8")))?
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
    s.dax_model = Some(model);
    // A new model starts with a fresh window: old sorts and filters name tables that may be gone.
    s.dax_view = ModelView::default();
    s.dax_metadata = metadata;
    status(s, &Json::Null)
}

fn evaluate(s: &mut Session, p: &Json) -> Result<Json> {
    let model = s.dax_model.as_ref().ok_or_else(|| EngineError::Other("no data model loaded".into()))?;
    let evaluator = Evaluator::new(model).map_err(|error| EngineError::Other(error.to_string()))?;
    if let Some(measure) = p.get("measure").and_then(Json::as_str) {
        let explicit = model.measure_index(measure).or_else(|| {
            let (table, caption) = split_qualified_implicit_measure(measure)?;
            model.measures.iter().position(|candidate| {
                candidate.name.eq_ignore_ascii_case(&caption) && candidate.table.as_deref().is_some_and(|home| home.eq_ignore_ascii_case(&table))
            })
        });
        if let Some(index) = explicit {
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
            let entries = implicit_measure_list(model, &s.dax_metadata);
            if let Some(implicit) = select_implicit_measure(&entries, measure)? {
                let expr = parse_expression(&implicit.formula).map_err(|error| EngineError::Other(error.to_string()))?;
                let bound = Binder::new(model).bind_expression(&expr).map_err(|error| EngineError::Other(error.to_string()))?;
                let value = evaluator.evaluate(&bound).map_err(|error| EngineError::Other(error.to_string()))?;
                return Ok(json!({
                    "value": value_json(&value),
                    "display": display_scalar(&value, None),
                    "implicit": true,
                    "aggregate": implicit.aggregate,
                    "formula": implicit.formula,
                }));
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

/// Reads a string array parameter. A present-but-wrong value is an error: dropping entries would
/// quietly return a pivot over fewer fields than the caller asked for.
fn string_array(p: &Json, key: &str, required: bool) -> Result<Vec<String>> {
    let Some(value) = p.get(key) else {
        if required {
            return Err(EngineError::Other(format!("dataModel.pivot needs `{key}`")));
        }
        return Ok(Vec::new());
    };
    let items = value.as_array().ok_or_else(|| EngineError::Other(format!("dataModel.pivot `{key}` must be an array of strings")))?;
    items
        .iter()
        .map(|item| item.as_str().map(str::to_string).ok_or_else(|| EngineError::Other(format!("dataModel.pivot `{key}` entries must be strings"))))
        .collect()
}

fn pivot_cmd(s: &mut Session, p: &Json) -> Result<Json> {
    let model = s.dax_model.as_ref().ok_or_else(|| EngineError::Other("no data model loaded".into()))?;
    let measure = p.get("measure").and_then(Json::as_str).ok_or_else(|| EngineError::Other("dataModel.pivot needs `measure`".into()))?;
    let rows = string_array(p, "rows", true)?;
    let fields = pivot_fields(model, &rows).map_err(|error| EngineError::Other(error.to_string()))?;
    let columns = string_array(p, "columns", false)?;
    let column_fields = pivot_fields(model, &columns).map_err(|error| EngineError::Other(error.to_string()))?;
    let table = pivot_cross(model, measure, &fields, &column_fields).map_err(|error| EngineError::Other(error.to_string()))?;
    let mut out = table_json(&table);
    // The measure's format is applied only to the value cells. Row labels keep their own column
    // format (a year is `2024`, not `$2,024.00`), while the numeric `rows` stay exact for agents.
    if let Some(index) = model.measure_index(measure) {
        let format = model.measures[index].format.clone();
        let label_columns = fields.len();
        let display: Vec<Json> = table
            .rows
            .iter()
            .map(|row| {
                Json::Array(
                    row.iter()
                        .enumerate()
                        .map(|(column, value)| {
                            let cell_format = if column < label_columns { None } else { format.as_deref() };
                            Json::String(display_scalar(value, cell_format))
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

/// An optional string parameter; absent and JSON `null` both mean "none".
fn optional_string(p: &Json, key: &str) -> Option<String> {
    p.get(key).and_then(Json::as_str).map(str::to_string)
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
                // A broken formula can still contain `[Target]` or `Sales[Target]` after the error
                // point. Scan the parsed AST so a rename/delete cannot leave a dangling reference
                // behind, while an unrelated broken measure does not block the edit.
                if measure.expr.as_ref().is_some_and(|expr| references_measure(expr, model, target)) {
                    found.insert(measure.name.clone());
                }
            }
        }
    }
    let _ = cmd;
    Ok(found)
}

/// Whether a parsed expression contains a reference to the measure `name`, resolving each name
/// node independently against the model when the full formula cannot bind.
fn references_measure(expr: &Expr, model: &DataModel, name: &str) -> bool {
    let target = model.measures.iter().find(|measure| measure.name.eq_ignore_ascii_case(name));
    let mut found = false;
    expr.walk(&mut |node| {
        if let ExprKind::Name(reference) = &node.kind
            && reference.name.text.eq_ignore_ascii_case(name)
        {
            match &reference.table {
                None => found = true,
                Some(table_ref) => {
                    let table = model.table_index(&table_ref.text);
                    let is_column = table.and_then(|index| model.column_index(index, &reference.name.text)).is_some();
                    let measure_table = target.and_then(|measure| measure.table.as_deref()).and_then(|home| model.table_index(home));
                    if !is_column && table.is_some() && table == measure_table {
                        found = true;
                    }
                }
            }
        }
    });
    found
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
    let formula = required_str(p, CMD, "formula")?;
    let mut model = edit_model(s, CMD)?;
    if model.measure_index(name).is_some() {
        return Err(bad(CMD, format!("a measure named `{name}` already exists")));
    }
    let table = match str_param(p, "table") {
        Some(table) => Some(known_table(&model, CMD, table.trim())?),
        None => None,
    };
    let expr = parse_expression(formula).map_err(|error| bad(CMD, format!("measure `{name}`: {error}")))?;
    model.measures.push(Measure {
        name: name.to_string(),
        formula: formula.to_string(),
        table,
        format: optional_string(p, "format"),
        expr: Some(expr),
    });
    commit(s, CMD, model)
}

fn update_measure(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.updateMeasure";
    let name = required_str(p, CMD, "name")?;
    let mut model = edit_model(s, CMD)?;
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
    if p.get("formula").is_some() {
        let formula = required_str(p, CMD, "formula")?;
        let expr = parse_expression(formula).map_err(|error| bad(CMD, format!("measure `{}`: {error}", model.measures[index].name)))?;
        model.measures[index].formula = formula.to_string();
        model.measures[index].expr = Some(expr);
    }
    if p.get("format").is_some() {
        model.measures[index].format = optional_string(p, "format");
    }
    commit(s, CMD, model)
}

fn delete_measure(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.deleteMeasure";
    let name = required_str(p, CMD, "name")?;
    let mut model = edit_model(s, CMD)?;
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
    let index = model
        .relationships
        .iter()
        .position(|existing| same_ends(existing, from_table, from_column, to_table, to_column))
        .ok_or_else(|| bad(CMD, format!("no relationship from {from_table}[{from_column}] to {to_table}[{to_column}]")))?;
    model.relationships.remove(index);
    let mut view = s.dax_view.clone();
    for (table_key, state) in view.tables.iter_mut() {
        let clear = match state.sort.as_ref() {
            Some(sort) if sort.by_table.is_some() && sort.by_column.is_some() => {
                let sort = sort.clone();
                let valid = (|| -> Option<()> {
                    let table_index = model.table_index(table_key)?;
                    let column_index = model.column_index(table_index, &sort.column)?;
                    let by_index = model.table_index(sort.by_table.as_deref()?)?;
                    model.column_index(by_index, sort.by_column.as_deref()?)?;
                    related_key_column(&model, table_index, column_index, by_index)?;
                    Some(())
                })()
                .is_some();
                !valid
            }
            _ => false,
        };
        if clear {
            state.sort = None;
        }
    }
    store_model(s, CMD, model)?;
    s.dax_view = view;
    status(s, &Json::Null)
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
    let sort = state.and_then(|state| state.sort.as_ref());
    if let Some(sort) = sort
        && let Some(column) = model.column_index(index, &sort.column)
    {
        let related: Option<BTreeMap<ScalarKey, Scalar>> = match (&sort.by_table, &sort.by_column) {
            (Some(by_table), Some(by_column)) => related_sort_map(model, index, column, by_table, by_column),
            _ => None,
        };
        let key_of = |row: usize| -> Option<Scalar> {
            let key = rows.get(row)?.get(column)?.clone();
            match &related {
                None => Some(key),
                Some(map) => map.get(&relationship_key_of_value(&key)).cloned(),
            }
        };
        order.sort_by(|left, right| {
            let ordering = match (key_of(*left), key_of(*right)) {
                (Some(left), Some(right)) => view_sort_cmp(&left, &right),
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
        "sort": sort_json(sort),
        "filters": filters_json(filters),
        "total_rows": total_rows,
        "visible_rows": order.len(),
        "truncated": truncated,
        "view_state": true,
    }))
}

/// Compares a Currency amount's exact integer units (`1/10000`) with a Decimal value without
/// rounding the Decimal to Currency units.
fn currency_decimal_cmp(currency: i64, decimal: f64) -> Ordering {
    if decimal.is_nan() || decimal == f64::INFINITY {
        return Ordering::Less;
    }
    if decimal == f64::NEG_INFINITY {
        return Ordering::Greater;
    }
    if decimal == 0.0 {
        return currency.cmp(&0);
    }
    let decimal_negative = decimal.is_sign_negative();
    if currency == 0 {
        return if decimal_negative { Ordering::Greater } else { Ordering::Less };
    }
    if currency.is_negative() != decimal_negative {
        return if currency.is_negative() { Ordering::Less } else { Ordering::Greater };
    }
    let left = u128::from(currency.unsigned_abs());
    let bits = decimal.abs().to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1u64 << 52) - 1);
    let (mantissa, power) = if exponent == 0 { (fraction, 1 - 1023 - 52) } else { (fraction | (1u64 << 52), exponent - 1023 - 52) };
    let right = u128::from(mantissa) * 10_000;
    let magnitude = if power >= 0 {
        let shift = power as u32;
        if shift >= 128 || right > (u128::MAX >> shift) { Ordering::Less } else { left.cmp(&(right << shift)) }
    } else {
        let shift = (-power) as u32;
        if shift >= 128 || left > (u128::MAX >> shift) { Ordering::Greater } else { (left << shift).cmp(&right) }
    };
    if currency.is_negative() { magnitude.reverse() } else { magnitude }
}

/// Compares an exact Currency amount with an Integer using scaled integer arithmetic.
fn currency_integer_cmp(currency: i64, integer: i64) -> Ordering {
    i128::from(currency).cmp(&(i128::from(integer) * 10_000))
}

/// Numeric-aware comparison for view sort values; nonnumeric values and blanks keep the key order.
fn view_sort_cmp(left: &Scalar, right: &Scalar) -> Ordering {
    if left.is_numeric() && right.is_numeric() {
        let left_nan = left.to_number().is_some_and(f64::is_nan);
        let right_nan = right.to_number().is_some_and(f64::is_nan);
        if left_nan || right_nan {
            return left_nan.cmp(&right_nan);
        }
        match (left, right) {
            (Scalar::Currency(currency), Scalar::Decimal(decimal) | Scalar::DateTime(decimal)) => {
                return currency_decimal_cmp(*currency, *decimal);
            }
            (Scalar::Decimal(decimal) | Scalar::DateTime(decimal), Scalar::Currency(currency)) => {
                return currency_decimal_cmp(*currency, *decimal).reverse();
            }
            (Scalar::Currency(currency), Scalar::Integer(integer)) => {
                return currency_integer_cmp(*currency, *integer);
            }
            (Scalar::Integer(integer), Scalar::Currency(currency)) => {
                return currency_integer_cmp(*currency, *integer).reverse();
            }
            _ => {}
        }
        if let Some(ordering) = left.compare(right) {
            return ordering;
        }
    }
    ScalarKey::from(left).cmp(&ScalarKey::from(right))
}

/// A sort key map for a sort that follows a relationship: each of the sorted table's key values
/// maps to the related table's sort-key value. `None` when the relationship or column is gone.
fn related_sort_map(model: &DataModel, table: usize, key_column: usize, by_table: &str, by_column: &str) -> Option<BTreeMap<ScalarKey, Scalar>> {
    let by_index = model.table_index(by_table)?;
    let by_column = model.column_index(by_index, by_column)?;
    let by_key = related_key_column(model, table, key_column, by_index)?;
    let mut map = BTreeMap::new();
    for row in &model.tables[by_index].rows {
        if let (Some(key), Some(value)) = (row.get(by_key), row.get(by_column)) {
            if key.to_number().is_some_and(f64::is_nan) {
                continue;
            }
            map.insert(relationship_key_of_value(key), value.clone());
        }
    }
    Some(map)
}

/// The column of `by_table` that joins it to `table`'s `key_column`, from the first relationship
/// that connects the two on that column.
fn related_key_column(model: &DataModel, table: usize, key_column: usize, by_index: usize) -> Option<usize> {
    for relationship in &model.relationships {
        let Some(from) = model.table_index(&relationship.from_table) else { continue };
        let Some(to) = model.table_index(&relationship.to_table) else { continue };
        let Some(from_column) = model.column_index(from, &relationship.from_column) else { continue };
        let Some(to_column) = model.column_index(to, &relationship.to_column) else { continue };
        if from == table && to == by_index && from_column == key_column {
            return Some(to_column);
        }
        if to == table && from == by_index && to_column == key_column {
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
    let table_scope = optional_string(p, "table").map(|name| name.trim().to_string()).filter(|name| !name.is_empty());
    let column_scope = optional_string(p, "column").map(|name| name.trim().to_string()).filter(|name| !name.is_empty());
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
    s.dax_view.tables.entry(table.to_ascii_lowercase()).or_default().sort = Some(TableSort { column, by_table: None, by_column: None, descending });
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
    let key_name = optional_string(p, "column").map(|name| name.trim().to_string()).filter(|name| !name.is_empty());
    let (table, by_table, by_column, key_column) = {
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
                candidates
                    .iter()
                    .copied()
                    .find(|(table_column, _)| *table_column == index)
                    .ok_or_else(|| bad(CMD, format!("no relationship joins `{table}` and `{by_table}` on `{column}`")))?
            }
            None => candidates.first().copied().ok_or_else(|| bad(CMD, "no relationship to sort by"))?,
        };
        if key_name.is_none() && candidates.len() > 1 {
            return Err(bad(CMD, format!("more than one relationship connects `{table}` and `{by_table}`; pass `column` to choose the key column")));
        }
        let key_column =
            model.tables[table_index].columns.get(chosen.0).map(|column| column.name.clone()).ok_or_else(|| bad(CMD, "no key column"))?;
        (table, by_table, by_column, key_column)
    };
    s.dax_view.tables.entry(table.to_ascii_lowercase()).or_default().sort =
        Some(TableSort { column: key_column, by_table: Some(by_table), by_column: Some(by_column), descending });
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
    s.dax_view.show_hidden = show;
    status(s, &Json::Null)
}

fn set_show_implicit_measures(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setShowImplicitMeasures";
    let show = p.get("show").and_then(Json::as_bool).ok_or_else(|| bad(CMD, "`show` is required (true or false)"))?;
    s.dax_view.show_implicit_measures = show;
    status(s, &Json::Null)
}

// ---------------------------------------------------------------- model metadata

fn set_format(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setFormat";
    let name = required_str(p, CMD, "name")?;
    let mut model = edit_model(s, CMD)?;
    let index = measure_or_error(&model, CMD, name)?;
    let current = model.measures[index].format.clone();
    let next = if let Some(format) = p.get("format") {
        match format.as_str() {
            Some(text) => {
                let text = text.trim();
                if text.is_empty() || text.eq_ignore_ascii_case("General") {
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
        if decimals == 0 { current } else { Some(adjust_decimals(current.as_deref().unwrap_or("0.00"), decimals as i32)) }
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
    status(s, &Json::Null)
}

fn set_column_type(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.setColumnType";
    let table_name = required_str(p, CMD, "table")?;
    let column_name = required_str(p, CMD, "column")?;
    let type_name = required_str(p, CMD, "data_type")?;
    let target = ModelType::parse(type_name)
        .ok_or_else(|| bad(CMD, format!("unknown model type `{type_name}`; use Int64, Double, Decimal, Currency, String, Boolean or DateTime")))?;
    let mut model = edit_model(s, CMD)?;
    let table_index = model.table_index(table_name).ok_or_else(|| bad(CMD, format!("unknown table `{table_name}`")))?;
    let column = known_column(&model, CMD, table_name, column_name)?;
    let column_index = model.column_index(table_index, &column).ok_or_else(|| bad(CMD, format!("unknown column `{column}`")))?;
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
    status(s, &Json::Null)
}

/// `dataModel.markDateTable`: marks a column as the table's date table after proving it is a
/// contiguous run of unique dates, in any row order. Time-of-day and gaps both reject the command.
fn mark_date_table(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "dataModel.markDateTable";
    let table_name = required_str(p, CMD, "table")?;
    let column_name = required_str(p, CMD, "column")?;
    let mut model = edit_model(s, CMD)?;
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
            Scalar::DateTime(serial) if serial.is_finite() && serial.fract() == 0.0 && datetime_from_serial(DateSystem::D1900, serial).is_some() => {
                serials.push((serial, row))
            }
            Scalar::DateTime(_) => {
                return Err(bad(CMD, format!("row {} of `{table}[{column}]` holds a time-of-day value, not a whole date", row + 1)));
            }
            Scalar::String(text) => match iso_date_serial(&text) {
                Some(serial) => serials.push((serial, row)),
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
    let mut metadata = s.dax_metadata.clone();
    let entry = metadata.table_mut(&table).ok_or_else(|| bad(CMD, format!("no metadata for table `{table}`")))?;
    if entry.date_column.is_none() {
        return Err(bad(CMD, format!("`{table}` is not marked as a date table")));
    }
    entry.date_column = None;
    s.dax_metadata = metadata;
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

    #[test]
    fn currency_type_rejects_values_beyond_four_decimal_places() {
        let (path, dir) = write_model(
            "currency-scale",
            r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[1.23456]]}],"relationships":[],"measures":[]}"#,
        );
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let error = s
            .execute("dataModel.setColumnType", json!({"table": "Sales", "column": "Amount", "data_type": "Currency"}))
            .expect_err("a value with five decimals is not currency-scaled");
        assert!(error.to_string().contains("not a valid Currency"), "{error}");
        let _ = std::fs::remove_dir_all(dir);

        let (path, dir) = write_model(
            "currency-scale-ok",
            r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[1.2345],[0.0003],[-0.0003]]}],"relationships":[],"measures":[]}"#,
        );
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        s.execute("dataModel.setColumnType", json!({"table": "Sales", "column": "Amount", "data_type": "Currency"}))
            .expect("four decimals fit despite binary scaling error");
        let _ = std::fs::remove_dir_all(dir);
    }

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

    #[test]
    fn a_failed_group_does_not_discard_another_workbooks_data_model_change() {
        let (path, dir) = write_model("other-workbook-model", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load A's model");
        let token = s.group_begin("Debug Macro").expect("group on A");
        s.new_workbook();
        let other = r#"{"tables":[{"name":"Other","columns":[{"name":"Value"}],"rows":[[42]]}],"relationships":[],"measures":[{"name":"Other Total","formula":"SUM(Other[Value])","table":"Other"}]}"#;
        s.execute("dataModel.load", json!({"json": other})).expect("B's accepted model load");
        // A's group never changed the model: rolling it back must leave B's accepted model in place.
        s.group_rollback(token).expect("rollback A");
        assert_eq!(s.execute("dataModel.evaluate", json!({"measure": "Other Total"})).expect("B's model")["value"], 42.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_group_that_changed_the_model_restores_it_even_after_its_document_closes() {
        let (path, dir) = write_model("closed-doc-rollback", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let before = s.dax_model.clone();
        let token = s.group_begin("Debug Macro").expect("group");
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("model edit");
        assert_eq!(
            s.dax_model.as_ref().expect("model").measures.len(),
            before.as_ref().expect("before").measures.len() + 1,
            "the model changed inside the group"
        );
        s.close_document(s.active_index());
        s.group_rollback(token).expect("rollback after close");
        assert_eq!(s.dax_model, before, "the closed group's rollback restores its Data Model snapshot");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn completing_a_group_after_its_document_closes_keeps_the_model_change() {
        let (path, dir) = write_model("closed-doc-end", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let token = s.group_begin("Debug Macro").expect("group");
        let (id, doc) = (token.id, token.doc());
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("model edit");
        let changed = s.dax_model.clone();
        s.close_document(s.active_index());
        assert!(!s.group_end(token).expect("completion after close"), "no step for a closed document");
        assert_eq!(s.dax_model, changed, "completing the group keeps the model change");
        assert!(s.group_end(crate::GroupToken { id, doc }).is_err(), "the token is spent");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn another_workbook_cannot_change_a_model_a_group_owns() {
        let (path, dir) = write_model("owned-model-group", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load A's model");
        let token = s.group_begin("Debug Macro").expect("group");
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("model edit");
        s.new_workbook();
        let error = s
            .execute("dataModel.load", json!({"json": r#"{"tables":[],"relationships":[],"measures":[]}"#}))
            .expect_err("another workbook's model write waits while A's group owns the model");
        assert!(error.to_string().contains("holding Data Model changes"), "{error:?}");
        s.group_rollback(token).expect("rollback");
        assert_eq!(s.execute("dataModel.evaluate", json!({"measure": "Total Sales"})).expect("model restored")["value"], 60.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_closed_group_can_be_stopped_after_the_last_workbook_closes() {
        let (path, dir) = fixture("closed-last-stop");
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let before = s.dax_model.clone();
        let token = s.group_begin("Closed Macro").expect("group");
        let group = token.id;
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("model edit");
        s.close_document(s.active_index());
        assert!(s.documents().is_empty());
        assert_eq!(s.reclaim_closed_groups(), 0, "a group holding model changes stays retained");
        let stopped = s.execute("automate.stopAction", json!({"group": group})).expect("stop with no open workbook");
        assert_eq!(stopped["stopped"], json!(true));
        assert_eq!(s.dax_model, before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_closed_group_holding_the_data_model_can_be_stopped_by_group_id() {
        let (path, dir) = fixture("closed-group-stop");
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let before = s.dax_model.clone();
        let token = s.group_begin("Closed Macro").expect("group on A");
        let group = token.id;
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("model edit");
        s.close_document(s.active_index());
        s.new_workbook();
        let active_uid = s.doc().expect("active doc").uid;
        let active_token = s.group_begin("Unrelated").expect("unrelated active group");
        let error = s
            .execute("dataModel.load", json!({"json": r#"{"tables":[],"relationships":[],"measures":[]}"#}))
            .expect_err("the closed owner blocks model writes");
        let text = error.to_string();
        assert!(text.contains("holding Data Model changes"), "{text}");
        assert!(text.contains(&format!("group {group}")), "{text}");
        let stopped = s.execute("automate.stopAction", json!({"group": group})).expect("stop the closed group by id");
        assert_eq!(stopped["stopped"], json!(true));
        assert_eq!(s.dax_model, before, "the closed group's rollback restored its Data Model snapshot");
        assert!(s.in_group(active_uid), "the unrelated action on the active workbook stays open");
        s.execute(
            "dataModel.load",
            json!({"json": r#"{"tables":[{"name":"Other","columns":[{"name":"Value"}],"rows":[[1]]}],"relationships":[],"measures":[]}"#}),
        )
        .expect("model writes are accepted after the closed group is stopped");
        s.group_rollback(active_token).expect("cleanup the unrelated group");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rolling_back_a_closed_group_removes_its_recorded_steps() {
        let (path, dir) = write_model("closed-doc-recording", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        s.start_recording();
        let token = s.group_begin("Debug Macro").expect("group");
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("model edit");
        s.close_document(s.active_index());
        s.group_rollback(token).expect("rollback after close");
        let recording = s.stop_recording().expect("recording");
        assert!(
            recording.steps.iter().all(|step| step.id != "dataModel.addMeasure"),
            "the reverted model edit left the recording: {:?}",
            recording.steps
        );
        assert!(s.dax_model.as_ref().is_some_and(|model| model.measure_index("Extra").is_none()), "the model reverted");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rolling_back_a_closed_group_removes_reverted_model_steps_but_keeps_workbook_steps() {
        let (path, dir) = write_model("closed-doc-model-and-workbook", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        s.start_recording();
        let token = s.group_begin("Debug Macro").expect("group");
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("model edit");
        s.execute("cell.set", json!({"cell":"A1","input":"kept"})).expect("workbook edit");
        s.close_document(s.active_index());
        s.group_rollback(token).expect("rollback after close");
        let recording = s.stop_recording().expect("recording");
        assert!(
            recording.steps.iter().all(|step| step.id != "dataModel.addMeasure"),
            "the reverted model step left the recording: {:?}",
            recording.steps
        );
        assert!(
            recording.steps.iter().any(|step| step.id == "cell.set"),
            "the workbook step survived close and stays recorded: {:?}",
            recording.steps
        );
        assert!(s.dax_model.as_ref().is_some_and(|model| model.measure_index("Extra").is_none()), "the model reverted");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rolling_back_a_closed_group_clears_reverted_model_steps_after_recorder_resume() {
        let (path, dir) = write_model("closed-doc-paused-recording", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        s.start_recording();
        let token = s.group_begin("Debug Macro").expect("group");
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("model edit");
        let paused = s.recorder.take().expect("recording buffer");
        s.close_document(s.active_index());
        s.recorder = Some(paused);
        s.group_rollback(token).expect("rollback after close");
        let recording = s.stop_recording().expect("recording");
        assert!(
            recording.steps.iter().all(|step| step.id != "dataModel.addMeasure"),
            "the restored action buffer drops the reverted model step: {:?}",
            recording.steps
        );
        assert!(s.dax_model.as_ref().is_some_and(|model| model.measure_index("Extra").is_none()), "the model reverted");
        let _ = std::fs::remove_dir_all(dir);

        let (path, dir) = write_model("closed-doc-other-close-buffer", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        s.start_recording();
        let token = s.group_begin("Debug Macro").expect("group");
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("model edit");
        let action = s.recorder.take().expect("action buffer");
        s.start_recording();
        s.close_document(s.active_index());
        s.recorder = Some(action);
        s.group_rollback(token).expect("rollback after close");
        let recording = s.stop_recording().expect("recording");
        assert!(
            recording.steps.iter().all(|step| step.id != "dataModel.addMeasure"),
            "a different buffer's close mark does not suppress the action buffer's cleanup: {:?}",
            recording.steps
        );
        assert!(s.dax_model.as_ref().is_some_and(|model| model.measure_index("Extra").is_none()), "the model reverted");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_closed_group_blocks_model_writes_to_its_reattached_same_uid_document() {
        use crate::{DocState, Trust};
        use gridcraft_model::Workbook;

        let (path, dir) = write_model("closed-doc-same-uid-model-write", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let before = s.dax_model.clone();
        let uid = s.doc().expect("document").uid;
        let token = s.group_begin("Model action").expect("group");
        let group = token.id;
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("model edit");
        s.close_document(s.active_index());
        let mut reattached = DocState::new(Workbook::new(), None, "Book1".into(), Trust::Local);
        reattached.uid = uid;
        s.add_document(reattached);
        let error = s
            .execute("dataModel.addMeasure", json!({"name": "Accepted", "formula": "2", "table": "Sales"}))
            .expect_err("the retained group still owns the Data Model");
        assert!(error.to_string().contains("holding Data Model changes"), "{error:?}");
        let stopped = s.execute("automate.stopAction", json!({"group": group})).expect("stop closed group");
        assert_eq!(stopped["stopped"], json!(true));
        assert_eq!(s.dax_model, before, "the old snapshot restores only what it owned");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ending_a_closed_group_after_reattach_keeps_the_new_history() {
        use crate::{DocState, Trust};
        use gridcraft_model::Workbook;

        let mut s = Session::new();
        s.new_workbook();
        let uid = s.doc().expect("document").uid;
        let token = s.group_begin("Closed action").expect("group");
        s.execute("cell.set", json!({"cell":"A1","input":"during"})).expect("edit during group");
        s.close_document(0);
        let mut reattached = DocState::new(Workbook::new(), None, "Book1".into(), Trust::Local);
        reattached.uid = uid;
        s.add_document(reattached);
        s.execute("cell.set", json!({"cell":"A2","input":"after"})).expect("edit after reattach");
        let before = {
            let d = s.doc().expect("document");
            (d.undo.len(), d.redo.len(), d.wb.clone())
        };
        assert!(!s.group_end(token).expect("ending the closed group is inert"));
        let after = {
            let d = s.doc().expect("document");
            (d.undo.len(), d.redo.len(), d.wb.clone())
        };
        assert_eq!(after.0, before.0, "the new undo history is untouched");
        assert_eq!(after.1, before.1, "the new redo history is untouched");
        assert!(std::sync::Arc::ptr_eq(&after.2, &before.2), "the reattached workbook is untouched");
    }

    #[test]
    fn rolling_back_a_closed_group_cuts_only_steps_entered_after_resuming_a_buffer() {
        let (path, dir) = write_model("closed-doc-resumed-buffer-bound", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        s.start_recording();
        s.execute("dataModel.addMeasure", json!({"name": "Earlier", "formula": "1", "table": "Sales"})).expect("pre-group model edit");
        let recorder_b = s.recorder.take().expect("recorder B");
        s.start_recording();
        let token = s.group_begin("Action").expect("group with recorder A");
        s.recorder = Some(recorder_b);
        s.execute("dataModel.addMeasure", json!({"name": "Action", "formula": "2", "table": "Sales"})).expect("group edit in resumed B");
        s.close_document(s.active_index());
        s.group_rollback(token).expect("rollback after close");
        let recording = s.stop_recording().expect("recorder B");
        let names: Vec<&str> = recording.steps.iter().filter_map(|step| step.params.get("name").and_then(Json::as_str)).collect();
        assert_eq!(names, vec!["Earlier"], "only the group's step is removed from the resumed buffer: {names:?}");
        assert!(
            s.dax_model.as_ref().is_some_and(|model| model.measure_index("Earlier").is_some() && model.measure_index("Action").is_none()),
            "the model retains Earlier and removes Action"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rolling_back_a_live_group_cuts_only_steps_entered_after_resuming_a_buffer() {
        let (path, dir) = write_model("live-resumed-buffer-bound", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        s.start_recording();
        s.execute("dataModel.addMeasure", json!({"name": "Earlier", "formula": "1", "table": "Sales"})).expect("pre-group model edit");
        let recorder_b = s.recorder.take().expect("recorder B");
        s.start_recording();
        let token = s.group_begin("Action").expect("group with recorder A");
        s.recorder = Some(recorder_b);
        s.execute("dataModel.addMeasure", json!({"name": "Action", "formula": "2", "table": "Sales"})).expect("group edit in resumed B");
        s.group_rollback(token).expect("rollback live group");
        let recording = s.stop_recording().expect("recorder B");
        let names: Vec<&str> = recording.steps.iter().filter_map(|step| step.params.get("name").and_then(Json::as_str)).collect();
        assert_eq!(names, vec!["Earlier"], "only the group's step is removed from the resumed buffer: {names:?}");
        assert!(
            s.dax_model.as_ref().is_some_and(|model| model.measure_index("Earlier").is_some() && model.measure_index("Action").is_none()),
            "the model retains Earlier and removes Action"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rolling_back_a_closed_group_does_not_trim_an_unowned_newer_recorder() {
        let (path, dir) = write_model("closed-doc-unowned-recorder", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        s.start_recording();
        let recorder_a = s.recorder.take().expect("recorder A");
        s.start_recording();
        s.execute("dataModel.addMeasure", json!({"name": "Earlier", "formula": "1", "table": "Sales"})).expect("pre-group model edit");
        let recorder_b = s.recorder.take().expect("recorder B");
        s.recorder = Some(recorder_a);
        let token = s.group_begin("Action").expect("group");
        s.execute("dataModel.addMeasure", json!({"name": "Action", "formula": "2", "table": "Sales"})).expect("action edit");
        s.recorder = Some(recorder_b);
        s.close_document(s.active_index());
        s.group_rollback(token).expect("rollback after close");
        let recording = s.stop_recording().expect("recorder B");
        let names: Vec<&str> = recording.steps.iter().filter_map(|step| step.params.get("name").and_then(Json::as_str)).collect();
        assert_eq!(names, vec!["Earlier"], "the newer recorder's pre-group step is not removed: {names:?}");
        assert!(
            s.dax_model.as_ref().is_some_and(|model| model.measure_index("Earlier").is_some() && model.measure_index("Action").is_none()),
            "only the group's model edit reverted"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recording_started_on_another_workbook_registers_with_an_open_group() {
        let (path, dir) = write_model("open-group-other-workbook-recording", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let before = s.dax_model.clone();
        let group_doc = s.doc().expect("document A").uid;
        let token = s.group_begin("Group on A").expect("group on A");
        s.new_workbook();
        s.start_recording();
        let a_index = s.document_index(group_doc).expect("A still open");
        s.set_active(a_index);
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("edit on A");
        let a_index = s.document_index(group_doc).expect("A still open");
        s.close_document(a_index);
        s.group_rollback(token).expect("rollback closed group A");
        let recording = s.stop_recording().expect("recording started on B");
        assert!(
            recording.steps.iter().all(|step| step.id != "dataModel.addMeasure"),
            "the group on A owns the recorder started while another workbook was active: {:?}",
            recording.steps
        );
        assert_eq!(s.dax_model, before, "the group's model edit reverted");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn consuming_a_retained_group_keeps_a_successor_attachments_retained_group() {
        use crate::{DocState, Trust};
        use gridcraft_model::Workbook;

        let (path, dir) = write_model("closed-doc-successor-group", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let before = s.dax_model.clone();
        let uid = s.doc().expect("document").uid;
        s.start_recording();
        let first = s.group_begin("Old action").expect("old group");
        s.close_document(s.active_index());

        let mut reattached = DocState::new(Workbook::new(), None, "Book1".into(), Trust::Local);
        reattached.uid = uid;
        s.add_document(reattached);
        s.start_recording();
        let second = s.group_begin("New action").expect("new group");
        let second_id = second.id;
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("successor model edit");
        s.close_document(s.active_index());

        assert!(!s.group_end(first).expect("old completion is inert"));
        assert!(s.has_retained_groups(), "the successor attachment's group remains retained");
        let stopped = s.execute("automate.stopAction", json!({"group": second_id})).expect("stop successor group");
        assert_eq!(stopped["stopped"], json!(true), "the successor rollback handle survived the old completion");
        assert_eq!(s.dax_model, before, "the successor model edit is reverted by its own group");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rolling_back_a_closed_group_removes_steps_from_a_recording_restarted_inside_it() {
        let (path, dir) = write_model("closed-doc-restarted-recording", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        s.start_recording();
        let token = s.group_begin("Debug Macro").expect("group");
        s.start_recording();
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("model edit");
        s.close_document(s.active_index());
        s.group_rollback(token).expect("rollback after close");
        let recording = s.stop_recording().expect("restarted recording");
        assert!(
            recording.steps.iter().all(|step| step.id != "dataModel.addMeasure"),
            "the reverted step is removed from the recording started inside the group: {:?}",
            recording.steps
        );
        assert!(s.dax_model.as_ref().is_some_and(|model| model.measure_index("Extra").is_none()), "the model reverted");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rolling_back_a_closed_group_does_not_trim_a_swapped_recorder_buffer() {
        let (path, dir) = write_model("closed-doc-swapped-buffer", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        s.start_recording();
        s.execute("dataModel.addMeasure", json!({"name": "Earlier", "formula": "1", "table": "Sales"})).expect("earlier accepted edit");
        let earlier_buffer = s.recorder.take().expect("earlier buffer");
        s.start_recording();
        let token = s.group_begin("Action").expect("group");
        s.execute("dataModel.addMeasure", json!({"name": "Action", "formula": "2", "table": "Sales"})).expect("action edit");
        s.recorder = Some(earlier_buffer);
        s.close_document(s.active_index());
        s.group_rollback(token).expect("rollback after close");
        let recording = s.stop_recording().expect("recording");
        assert!(
            recording.steps.iter().any(|step| step.id == "dataModel.addMeasure"),
            "the earlier accepted step stays recorded: {:?}",
            recording.steps
        );
        let names: Vec<&str> = recording.steps.iter().filter_map(|step| step.params.get("name").and_then(Json::as_str)).collect();
        assert_eq!(names, vec!["Earlier"], "the swapped buffer keeps its earlier step and the action buffer is untouched");
        assert!(s.dax_model.as_ref().is_some_and(|model| model.measure_index("Earlier").is_some() && model.measure_index("Action").is_none()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rolling_back_a_closed_group_without_model_changes_keeps_later_model_steps() {
        use crate::{DocState, Trust};
        use gridcraft_model::Workbook;

        let (path, dir) = write_model("closed-doc-no-model-change", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        let uid = s.doc().expect("document").uid;
        s.start_recording();
        let token = s.group_begin("No model changes").expect("group");
        let paused = s.recorder.take().expect("recording buffer");
        s.close_document(s.active_index());
        let mut reattached = DocState::new(Workbook::new(), None, "Book1".into(), Trust::Local);
        reattached.uid = uid;
        s.add_document(reattached);
        s.recorder = Some(paused);
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "Sales"})).expect("accepted model update");
        s.group_rollback(token).expect("rollback closed group");
        assert!(s.dax_model.as_ref().is_some_and(|model| model.measure_index("Extra").is_some()), "the group had no model snapshot to restore");
        let recording = s.stop_recording().expect("recording");
        assert!(
            recording.steps.iter().any(|step| step.id == "dataModel.addMeasure"),
            "the accepted model step stays recorded: {:?}",
            recording.steps
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rolling_back_a_closed_group_keeps_a_reattached_workbooks_later_steps() {
        use crate::{DocState, Trust};
        use gridcraft_model::Workbook;

        let mut s = Session::new();
        s.new_workbook();
        let uid = s.doc().expect("document").uid;
        s.start_recording();
        let token = s.group_begin("Closed macro").expect("group");
        s.execute("cell.set", json!({"cell":"A1","input":"during"})).expect("edit during group");
        s.close_document(0);
        let mut reattached = DocState::new(Workbook::new(), None, "Book1".into(), Trust::Local);
        reattached.uid = uid;
        s.add_document(reattached);
        s.execute("cell.set", json!({"cell":"A2","input":"after"})).expect("edit after reattach");
        let after_wb = s.doc().expect("reattached document").wb.clone();
        s.group_rollback(token).expect("rollback retained group");
        assert!(
            std::sync::Arc::ptr_eq(&s.doc().expect("reattached document").wb, &after_wb),
            "rollback after close leaves the reattached workbook alone"
        );
        let recording = s.stop_recording().expect("recording");
        let inputs: Vec<&str> = recording.steps.iter().filter_map(|step| step.params.get("input").and_then(Json::as_str)).collect();
        assert!(inputs.contains(&"during"), "the workbook step survived close and stays recorded: {inputs:?}");
        assert!(inputs.contains(&"after"), "the reattached workbook's later recording step stays: {inputs:?}");
    }

    #[test]
    fn recorded_scripts_omit_steps_playback_refuses_and_report_them() {
        let (path, dir) = write_model("record-boundary", SALES_MODEL);
        let mut s = Session::new();
        s.new_workbook();
        s.execute("automate.recordActions", json!({})).expect("start recording");
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load model");
        s.execute("cell.set", json!({"cell": "A1", "input": "kept"})).expect("edit");
        let saved = s.execute("automate.recordActions", json!({"stop": true, "name": "OnlyCell"})).expect("save script");
        assert_eq!(saved["steps"], json!(1), "{saved}");
        assert_eq!(saved["skipped"], json!(["dataModel.load"]), "{saved}");
        // The saved script plays back: the refused step was not left behind to stop the run.
        s.execute("automate.runScript", json!({"name": "OnlyCell"})).expect("recorded script runs");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn inline_model_loads_stay_out_of_the_journal_and_recordings() {
        let (path, dir) = write_model("journal-load", SALES_MODEL);
        let mut s = Session::new();
        s.start_recording();
        s.execute("dataModel.load", json!({"json": SALES_MODEL, "path": path.to_string_lossy()})).expect("inline load");
        let recording = s.stop_recording().expect("recording");
        assert!(recording.steps.is_empty(), "an inline model load is not recorded: {:?}", recording.steps);
        assert!(s.journal.is_empty(), "an inline model load is not journaled: {:?}", s.journal);

        // A path load keeps its path in the journal and recording.
        s.start_recording();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("path load");
        let recording = s.stop_recording().expect("recording");
        assert_eq!(recording.steps.len(), 1);
        assert_eq!(recording.steps[0].id, "dataModel.load");
        assert!(recording.steps[0].params.get("path").is_some_and(|v| v.is_string()), "{:?}", recording.steps[0].params);
        assert!(s.journal.iter().any(|(id, p)| id == "dataModel.load" && p.get("path").is_some_and(|v| v.is_string())), "{:?}", s.journal);

        // An ignored non-string json beside a valid path is not retained in the journal or a
        // recording, while the path still replays the same load.
        s.start_recording();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy(), "json": 123})).expect("path load with ignored json");
        let recording = s.stop_recording().expect("recording");
        let step = recording.steps.last().expect("path load recorded");
        assert_eq!(step.id, "dataModel.load");
        assert!(step.params.get("path").is_some_and(|v| v.is_string()), "{:?}", step.params);
        assert!(step.params.get("json").is_none() && step.params.get("model").is_none(), "{:?}", step.params);
        let (_, journaled) = s.journal.iter().rev().find(|(id, _)| id == "dataModel.load").expect("path load journaled");
        assert!(journaled.get("path").is_some_and(|v| v.is_string()), "{journaled:?}");
        assert!(journaled.get("json").is_none() && journaled.get("model").is_none(), "{journaled:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn load_refuses_an_oversized_model_file_before_reading_it() {
        let dir = std::env::temp_dir().join(format!("gridcraft-dax-oversized-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("model.json");
        let file = std::fs::File::create(&path).expect("create sparse file");
        file.set_len(2 * 1024 * 1024 * 1024 + 1).expect("sparse file length");
        drop(file);
        let mut s = Session::new();
        let error = s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect_err("oversized file must be refused");
        assert!(error.to_string().contains("2 GB"), "{error}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn load_respects_confined_file_access() {
        let base = std::env::temp_dir().join(format!("gridcraft-dax-confine-{}", std::process::id()));
        let allowed = base.join("allowed");
        let outside = base.join("outside");
        std::fs::create_dir_all(&allowed).expect("allowed dir");
        std::fs::create_dir_all(&outside).expect("outside dir");
        let json = r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[10]]}],"relationships":[],"measures":[]}"#;
        std::fs::write(allowed.join("model.json"), json).expect("allowed model");
        std::fs::write(outside.join("model.json"), json).expect("outside model");
        let roots = crate::file_access::AutomationRoots::new(Some(&allowed), None).expect("roots").expect("read root");
        crate::file_access::confine(Some(&roots), || {
            let mut s = Session::new();
            let error = s
                .execute("dataModel.load", json!({"path": outside.join("model.json").to_string_lossy()}))
                .expect_err("a confined agent cannot read outside the read root");
            assert!(error.to_string().contains("outside the read root"), "{error}");
            let status = s.execute("dataModel.load", json!({"path": allowed.join("model.json").to_string_lossy()})).expect("authorized path");
            assert_eq!(status["tables"][0]["name"], "Sales");
        });
        let _ = std::fs::remove_dir_all(base);
    }
    #[test]
    fn currency_type_rejects_values_that_do_not_survive_a_round_trip() {
        let (path, dir) = write_model(
            "currency-roundtrip",
            r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[300000000000.00006]]}],"relationships":[],"measures":[]}"#,
        );
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        assert!(s.execute("dataModel.setColumnType", json!({"table": "Sales", "column": "Amount", "data_type": "Currency"})).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn currency_type_accepts_four_decimals_at_large_magnitudes() {
        let (path, dir) = write_model(
            "currency-large",
            r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount"}],"rows":[[450359962737.0488],[-450359962737.0488]]}],"relationships":[],"measures":[]}"#,
        );
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        s.execute("dataModel.setColumnType", json!({"table": "Sales", "column": "Amount", "data_type": "Currency"}))
            .expect("four decimals are representable at this magnitude");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn decimal_adjustment_ignores_literal_sections() {
        assert_eq!(adjust_decimals("0.00 \"v0\"", 1), "0.000 \"v0\"");
        assert_eq!(adjust_decimals("0.00 \"v0\"", -2), "0 \"v0\"");
        assert_eq!(adjust_decimals("0.00E+00", 1), "0.000E+00");
        assert_eq!(adjust_decimals("0E+00", 1), "0.0E+00");
        assert_eq!(adjust_decimals("0.0E+00", -2), "0E+00");
        assert_eq!(adjust_decimals(r#"";"0.00"#, 1), r#"";"0.000"#);
        assert_eq!(adjust_decimals("0.00\\0", 1), "0.000\\0");
        assert_eq!(adjust_decimals("[0.00;0.00", 1), "[0.000;0.00");
    }

    #[test]
    fn broken_formula_qualified_measure_and_column_references_stay_distinct() {
        let (path, dir) = write_model(
            "broken-qualified-reference",
            r#"{
                "tables": [{"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"}],"rows":[["East",10]]}],
                "relationships": [],
                "measures": [
                    {"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"},
                    {"name":"Broken","formula":"Missing[Value] + Sales[Total]","table":"Sales"},
                    {"name":"Amount","formula":"1","table":"Sales"},
                    {"name":"BrokenColumn","formula":"Missing[Value] + Sales[Amount]","table":"Sales"}
                ]
            }"#,
        );
        let mut s = Session::new();
        s.execute("dataModel.load", json!({"path": path.to_string_lossy()})).expect("load");
        assert!(s.execute("dataModel.deleteMeasure", json!({"name":"Total"})).is_err(), "qualified measure reference must block delete");
        assert!(
            s.execute("dataModel.updateMeasure", json!({"name":"Total","new_name":"Renamed"})).is_err(),
            "qualified measure reference must block rename"
        );
        assert!(
            s.execute("dataModel.deleteMeasure", json!({"name":"Amount"})).is_ok(),
            "Sales[Amount] is a real column, not a reference to the measure named Amount"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn implicit_measure_literal_caption_wins_over_qualified_parse() {
        let entries = vec![ImplicitMeasure {
            name: "Sum of Amount [USD]".into(),
            table: "Sales".into(),
            column: "Amount [USD]".into(),
            aggregate: "Sum",
            formula: "SUM(Sales[[Amount [USD]]])".into(),
        }];
        let selected = select_implicit_measure(&entries, "Sum of Amount [USD]").expect("selection").expect("entry");
        assert_eq!(selected.column, "Amount [USD]");
    }

    #[test]
    fn related_sort_keeps_nan_keys_unmatched() {
        let mut s = Session::new();
        s.execute(
            "dataModel.load",
            json!({"json": r#"{
                "tables": [
                    {"name":"A","columns":[{"name":"Key"}],"rows":[[{"$decimal":"NaN"}],[1]]},
                    {"name":"B","columns":[{"name":"Key"},{"name":"Rank"}],"rows":[[{"$decimal":"NaN"},20],[1,10]]}
                ],
                "relationships": [{"from_table":"A","from_column":"Key","to_table":"B","to_column":"Key"}],
                "measures": []
            }"#}),
        )
        .expect("load");
        s.execute("dataModel.sortByColumn", json!({"table":"A","by_table":"B","by_column":"Rank","descending":false})).expect("related sort");
        let view = s.execute("dataModel.view", json!({"table":"A"})).expect("related view");
        assert_eq!(view["row_numbers"], json!([0, 1]), "the NaN key stays unmatched instead of joining B's NaN row");
    }

    #[test]
    fn data_view_sorts_numeric_values_and_clears_invalid_related_sort() {
        let mut s = Session::new();
        s.execute(
            "dataModel.load",
            json!({"json": r#"{
                "tables": [
                    {"name":"Local","columns":[{"name":"Value"}],"rows":[[2],[1.5]]},
                    {"name":"A","columns":[{"name":"Key"}],"rows":[[1],[2]]},
                    {"name":"B","columns":[{"name":"Key"},{"name":"Rank"}],"rows":[[1.0,20],[2.0,10]]}
                ],
                "relationships": [{"from_table":"A","from_column":"Key","to_table":"B","to_column":"Key"}],
                "measures": []
            }"#}),
        )
        .expect("load");

        s.execute("dataModel.sortTable", json!({"table":"Local","column":"Value"})).expect("sort local");
        let view = s.execute("dataModel.view", json!({"table":"Local"})).expect("local view");
        assert_eq!(view["row_numbers"], json!([1, 0]), "1.5 sorts before 2 despite the mixed Decimal/Integer variants");

        s.execute("dataModel.sortByColumn", json!({"table":"A","by_table":"B","by_column":"Rank"})).expect("related sort");
        let view = s.execute("dataModel.view", json!({"table":"A"})).expect("related view");
        assert_eq!(view["row_numbers"], json!([1, 0]), "Integer A keys join Decimal B keys and sort by Rank");

        s.execute("dataModel.deleteRelationship", json!({"from_table":"A","from_column":"Key","to_table":"B","to_column":"Key"}))
            .expect("delete relationship");
        let view = s.execute("dataModel.view", json!({"table":"A"})).expect("view after delete");
        assert!(view["sort"].is_null(), "deleting the relationship clears the dependent sort: {view}");
        assert_eq!(view["row_numbers"], json!([0, 1]), "the view no longer silently sorts by the local key");
    }

    #[test]
    fn mixed_currency_and_decimal_view_sort_uses_exact_currency_order() {
        let one = Scalar::Currency(10_000);
        let first = Scalar::Decimal(1.00001);
        let second = Scalar::Decimal(1.00002);
        assert_eq!(view_sort_cmp(&one, &first), std::cmp::Ordering::Less);
        assert_eq!(view_sort_cmp(&first, &second), std::cmp::Ordering::Less);
        assert_eq!(view_sort_cmp(&one, &second), std::cmp::Ordering::Less);
        let a = Scalar::Currency(9_007_199_254_740_992);
        let b = Scalar::Currency(9_007_199_254_740_993);
        let d = Scalar::Decimal(900_719_925_474.099_2);
        assert_eq!(view_sort_cmp(&a, &b), std::cmp::Ordering::Less);
        assert_eq!(view_sort_cmp(&a, &d), std::cmp::Ordering::Less);
        assert_eq!(view_sort_cmp(&d, &b), std::cmp::Ordering::Less);
        let mut values = vec![b, d, a];
        values.sort_by(view_sort_cmp);
        assert_eq!(view_sort_cmp(&values[0], &values[1]), std::cmp::Ordering::Less);
        assert!(matches!(values[0], Scalar::Currency(9_007_199_254_740_992)), "{values:?}");
        assert!(matches!(values[2], Scalar::Currency(9_007_199_254_740_993)), "{values:?}");

        let low = Scalar::Decimal(1_000_000_000_000.000_1);
        let high = Scalar::Decimal(1_000_000_000_000.000_2);
        let currency = Scalar::Currency(10_000_000_000_000_002);
        assert_eq!(view_sort_cmp(&low, &high), std::cmp::Ordering::Less);
        assert_eq!(view_sort_cmp(&low, &currency), std::cmp::Ordering::Less);
        assert_eq!(view_sort_cmp(&currency, &high), std::cmp::Ordering::Less);
        let mut values = [high, currency, low];
        values.sort_by(view_sort_cmp);
        assert!(matches!(values[0], Scalar::Decimal(_)));
        assert_eq!(view_sort_cmp(&values[0], &values[1]), std::cmp::Ordering::Less);

        let c = Scalar::Currency(9_007_199_254_750_001);
        let i = Scalar::Integer(900_719_925_475);
        let d = Scalar::Decimal(900_719_925_475.0);
        assert_eq!(view_sort_cmp(&c, &i), std::cmp::Ordering::Greater);
        assert_eq!(view_sort_cmp(&i, &c), std::cmp::Ordering::Less);
        assert_eq!(view_sort_cmp(&c, &d), std::cmp::Ordering::Greater);
        assert_eq!(view_sort_cmp(&i, &d), std::cmp::Ordering::Equal);

        assert_eq!(scalar_text(&Scalar::Currency(9_007_199_254_740_992)), "900719925474.0992");
        assert_eq!(scalar_text(&Scalar::Currency(9_007_199_254_740_993)), "900719925474.0993");
    }

    #[test]
    fn data_view_sort_places_nan_after_numeric_values() {
        let mut s = Session::new();
        s.execute(
            "dataModel.load",
            json!({"json": r#"{
                "tables": [{"name":"Nums","columns":[{"name":"Value"}],"rows":[[1.5],[{"$decimal":"NaN"}],[{"$dateTime":1}]]}],
                "relationships": [],
                "measures": []
            }"#}),
        )
        .expect("load");
        s.execute("dataModel.sortTable", json!({"table":"Nums","column":"Value"})).expect("sort");
        let view = s.execute("dataModel.view", json!({"table":"Nums"})).expect("view");
        assert_eq!(view["row_numbers"], json!([2, 0, 1]), "DateTime(1) < Decimal(1.5) < NaN");
    }

    #[test]
    fn mark_date_table_rejects_time_fractions_and_accepts_whole_days() {
        let mut s = Session::new();
        s.execute(
            "dataModel.load",
            json!({"json": r#"{
                "tables": [
                    {"name":"Bad","columns":[{"name":"Date"}],"rows":[[{"$dateTime":45000.5}],[{"$dateTime":45001.5}]]},
                    {"name":"One","columns":[{"name":"Date"}],"rows":[[{"$dateTime":45000.25}]]},
                    {"name":"Good","columns":[{"name":"Date"}],"rows":[[{"$dateTime":45001}],[{"$dateTime":45000}]]}
                ],
                "relationships": [],
                "measures": []
            }"#}),
        )
        .expect("load");
        assert!(s.execute("dataModel.markDateTable", json!({"table":"Bad","column":"Date"})).is_err());
        assert!(s.execute("dataModel.markDateTable", json!({"table":"One","column":"Date"})).is_err());
        assert!(s.execute("dataModel.markDateTable", json!({"table":"Good","column":"Date"})).is_ok());
    }

    #[test]
    fn recording_refuses_file_new_workbook_switch() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("automate.recordActions", json!({})).expect("start recording");
        s.execute("cell.set", json!({"cell":"A1","input":"A"})).expect("edit A");
        s.execute("file.new", json!({})).expect("new workbook B");
        s.execute("cell.set", json!({"cell":"A2","input":"B"})).expect("edit B");
        let error = s.execute("automate.recordActions", json!({"stop":true,"name":"CrossNew"})).expect_err("file.new switch refused");
        assert!(error.to_string().contains("switches workbooks"), "{error}");
    }

    #[test]
    fn recording_refuses_workbook_switches() {
        let mut s = Session::new();
        s.new_workbook();
        s.new_workbook();
        s.execute("automate.recordActions", json!({})).expect("start recording");
        s.execute("cell.set", json!({"cell":"A1","input":"A"})).expect("edit A");
        s.execute("window.activate", json!({"index":1})).expect("switch to B");
        s.execute("cell.set", json!({"cell":"A1","input":"B"})).expect("edit B");
        s.execute("window.activate", json!({"index":0})).expect("switch back to A");
        let error = s.execute("automate.recordActions", json!({"stop":true,"name":"Cross"})).expect_err("workbook switch refused");
        assert!(error.to_string().contains("switches workbooks"), "{error}");
    }
}
