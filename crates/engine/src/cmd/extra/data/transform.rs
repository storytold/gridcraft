//! Value-only operations on a detached import. No formulas are evaluated and
//! joins can read only visible worksheets in the current document.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gridcraft_core::{CellError, MAX_COLS, MAX_ROWS, MAX_TEXT_CHARS, sort_compare};
use gridcraft_model::{StyleId, Visibility};
use serde::Deserialize;

use super::{Cell, CellRef, EngineError, Json, RangeRef, Result, Source, Value, Workbook, bad, json};

const MAX_CELLS: usize = 500_000;
const MAX_STEPS: usize = 32;
const MAX_TEXT_BYTES: usize = 32 << 20;

fn invalid(message: impl Into<String>) -> EngineError {
    bad("data.getData", message)
}

pub(super) fn preview(wb: &Workbook, source: &Source) -> Result<Json> {
    let sheet = wb.sheet(source.sheet).ok_or(EngineError::NoDocument)?;
    let range = source.range;
    let (rows, cols) = (range.height(), range.width());
    let mut truncated = rows > 32 || cols > 24;
    let mut values = Vec::new();
    for r in 0..rows.min(32) {
        let mut row = Vec::new();
        for c in 0..cols.min(24) {
            let value = sheet.value(CellRef::new(range.start.row + r, range.start.col + c));
            let mut text = value.display();
            if let Some((end, _)) = text.char_indices().nth(128) {
                text.truncate(end);
                text.push('…');
                truncated = true;
            }
            row.push(text);
        }
        values.push(row);
    }
    Ok(json!({"values":values,"rows":rows,"cols":cols,"truncated":truncated}))
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Step {
    Skip {
        count: usize,
    },
    Select {
        columns: Vec<String>,
    },
    Rename {
        column: String,
        name: String,
    },
    Filter {
        column: String,
        operator: String,
        value: String,
    },
    Sort {
        column: String,
        #[serde(default)]
        descending: bool,
    },
    Type {
        column: String,
        #[serde(rename = "type")]
        kind: Kind,
    },
    Calculate {
        name: String,
        left: String,
        operator: String,
        right: String,
    },
    RemoveDuplicates {
        column: String,
    },
    Append {
        sheet: String,
    },
    Merge {
        sheet: String,
        column: String,
        key: String,
    },
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Number,
    Text,
    Boolean,
}

type Row = Vec<Cell>;

fn check_size(rows: usize, cols: usize) -> Result<()> {
    if rows == 0 || cols == 0 || rows > MAX_ROWS as usize || cols > MAX_COLS as usize || rows.saturating_mul(cols) > MAX_CELLS {
        return Err(invalid("Edit import steps needs a nonempty table of up to 500,000 cells."));
    }
    Ok(())
}

fn read_rows(wb: &Workbook, sheet: usize, range: RangeRef) -> Result<Vec<Row>> {
    check_size(range.height() as usize, range.width() as usize)?;
    let sh = wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let mut rows = Vec::new();
    let mut text_left = MAX_TEXT_BYTES;
    for r in range.start.row..=range.end.row {
        let mut row = Vec::new();
        for col in range.start.col..=range.end.col {
            let pos = CellRef::new(r, col);
            let value = sh.value(pos);
            if matches!(value, Value::Array(_)) {
                return Err(invalid("Edit import steps requires scalar cell values."));
            }
            if let Value::Text(s) = &value {
                text_left = text_left.checked_sub(s.len()).ok_or_else(|| invalid("Edit import steps exceeds 32 MiB of text."))?;
            }
            row.push(Cell::styled(value, sh.style_id(pos)));
        }
        rows.push(row);
    }
    Ok(rows)
}

fn column(header: &Row, name: &str) -> Result<usize> {
    let mut indices = header.iter().enumerate().filter(|(_, cell)| cell.value.display() == name);
    let Some((index, _)) = indices.next() else { return Err(invalid(format!("Column '{name}' was not found."))) };
    if indices.next().is_some() {
        return Err(invalid(format!("Column '{name}' is ambiguous.")));
    }
    Ok(index)
}

fn name_cell(header: &Row, name: String) -> Result<Cell> {
    if name.trim().is_empty() || name.chars().count() > MAX_TEXT_CHARS || header.iter().any(|c| c.value.display() == name) {
        return Err(invalid("Use a unique, nonempty column name that fits a cell."));
    }
    Ok(Cell::value(Value::from(name)))
}

fn convert(value: &Value, kind: Kind) -> Result<Value> {
    if value.is_empty() {
        return Ok(Value::Empty);
    }
    let text = value.display();
    match kind {
        Kind::Text => Ok(Value::from(text)),
        Kind::Boolean if text.trim().eq_ignore_ascii_case("true") => Ok(Value::Bool(true)),
        Kind::Boolean if text.trim().eq_ignore_ascii_case("false") => Ok(Value::Bool(false)),
        Kind::Number => value
            .as_f64()
            .or_else(|| text.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .map(Value::number)
            .ok_or_else(|| invalid("A value cannot be converted to a number.")),
        _ => Err(invalid("A value cannot be converted to TRUE or FALSE.")),
    }
}

#[derive(PartialEq, Eq, Hash)]
enum Key {
    Blank,
    Number(u64),
    Text(Arc<str>),
    Bool(bool),
    Error(CellError),
}

fn key(value: &Value) -> Result<Key> {
    Ok(match value {
        Value::Empty => Key::Blank,
        Value::Number(n) => Key::Number(if *n == 0. { 0 } else { n.to_bits() }),
        Value::Text(s) => Key::Text(s.clone()),
        Value::Bool(v) => Key::Bool(*v),
        Value::Error(e) => Key::Error(*e),
        Value::Array(_) => return Err(invalid("Expected a scalar key.")),
    })
}

fn related(current: &Workbook, wb: &mut Workbook, name: &str) -> Result<Vec<Row>> {
    let index = current.sheet_index(name).ok_or_else(|| invalid("The related sheet is missing."))?;
    let sh = current.sheet(index).ok_or(EngineError::NoDocument)?;
    if sh.visibility != Visibility::Visible {
        return Err(invalid("Select a visible related sheet."));
    }
    let range = sh.used_range().ok_or_else(|| invalid("The related sheet is empty."))?;
    let mut rows = read_rows(current, index, range)?;
    let mut styles = HashMap::<StyleId, StyleId>::new();
    for cell in rows.iter_mut().flatten() {
        cell.style = *styles.entry(cell.style).or_insert_with(|| wb.styles.intern(current.styles.get(cell.style).clone()));
    }
    Ok(rows)
}

fn matches_filter(value: &Value, op: &str, operand: &str) -> bool {
    if op == "contains" {
        return value.display().contains(operand);
    }
    let cmp = match value {
        Value::Number(number) => operand.parse::<f64>().ok().and_then(|rhs| number.partial_cmp(&rhs)),
        _ => Some(value.display().as_str().cmp(operand)),
    };
    match op {
        "=" => cmp.is_some_and(|c| c.is_eq()),
        "!=" => !cmp.is_some_and(|c| c.is_eq()),
        "<" => cmp.is_some_and(|c| c.is_lt()),
        "<=" => cmp.is_some_and(|c| c.is_le()),
        ">" => cmp.is_some_and(|c| c.is_gt()),
        ">=" => cmp.is_some_and(|c| c.is_ge()),
        _ => false,
    }
}

fn run(rows: &mut Vec<Row>, step: Step, wb: &mut Workbook, current: &Workbook) -> Result<()> {
    let (header, data) = rows.split_first_mut().ok_or_else(|| invalid("No header remains."))?;
    match step {
        Step::Skip { count } => {
            if count >= rows.len() {
                return Err(invalid("Skipping these rows leaves no header."));
            }
            rows.drain(..count);
        }
        Step::Select { columns } => {
            check_size(rows.len(), columns.len())?;
            let mut fields = HashMap::new();
            for (i, cell) in rows[0].iter().enumerate() {
                fields.entry(cell.value.display()).and_modify(|id| *id = None).or_insert(Some(i));
            }
            let indices = columns
                .into_iter()
                .map(|field| fields.remove(&field).flatten().ok_or_else(|| invalid("Use unique, existing column names.")))
                .collect::<Result<Vec<_>>>()?;
            for row in rows {
                *row = indices.iter().map(|i| row[*i].clone()).collect();
            }
        }
        Step::Rename { column: field, name } => {
            let i = column(header, &field)?;
            if name != field {
                header[i] = name_cell(header, name)?;
            }
        }
        Step::Filter { column: field, operator, value } => {
            let i = column(header, &field)?;
            if !matches!(operator.as_str(), "=" | "!=" | "<" | ">" | "<=" | ">=" | "contains") {
                return Err(invalid("Unsupported filter comparison."));
            }
            let mut first = true;
            rows.retain(|row| std::mem::take(&mut first) || matches_filter(&row[i].value, &operator, &value));
        }
        Step::Sort { column: field, descending } => {
            let i = column(header, &field)?;
            data.sort_by(|a, b| {
                let (x, y) = (&a[i].value, &b[i].value);
                if descending && !x.is_empty() && !y.is_empty() { sort_compare(y, x) } else { sort_compare(x, y) }
            });
        }
        Step::Type { column: field, kind } => {
            let i = column(header, &field)?;
            for row in data {
                row[i] = Cell::value(convert(&row[i].value, kind)?);
            }
        }
        Step::Calculate { name, left, right, operator } => {
            check_size(data.len() + 1, header.len() + 1)?;
            let (a, b) = (column(header, &left)?, column(header, &right)?);
            let f: fn(f64, f64) -> f64 = match operator.as_str() {
                "+" => |x, y| x + y,
                "-" => |x, y| x - y,
                "*" => |x, y| x * y,
                "/" => |x, y| x / y,
                _ => return Err(invalid("Choose +, -, * or / for a calculated column.")),
            };
            header.push(name_cell(header, name)?);
            for row in data {
                let value = match (&row[a].value, &row[b].value) {
                    (Value::Empty, _) | (_, Value::Empty) => Value::Empty,
                    (Value::Number(_), Value::Number(y)) if operator == "/" && *y == 0. => Value::Error(CellError::Div0),
                    (Value::Number(x), Value::Number(y)) => Value::number(f(*x, *y)),
                    _ => return Err(invalid("Calculated columns require numbers. Convert the input columns first.")),
                };
                row.push(Cell::value(value));
            }
        }
        Step::RemoveDuplicates { column: field } => {
            let i = column(header, &field)?;
            let mut seen = HashSet::new();
            let mut first = true;
            rows.retain(|row| std::mem::take(&mut first) || key(&row[i].value).is_ok_and(|k| seen.insert(k)));
        }
        Step::Append { sheet } => {
            let mut more = related(current, wb, &sheet)?;
            let (fields, _) = more.split_first().ok_or_else(|| invalid("Missing header."))?;
            if fields.len() != header.len() || !fields.iter().zip(header.iter()).all(|(a, b)| a.value == b.value) {
                return Err(invalid("Append needs matching headers in the same order."));
            }
            check_size(data.len() + more.len(), header.len())?;
            rows.extend(more.drain(1..));
        }
        Step::Merge { sheet, column: field, key: lookup } => {
            let mut other = related(current, wb, &sheet)?;
            let i = column(header, &field)?;
            let mut fields = other.remove(0);
            let j = column(&fields, &lookup)?;
            fields.remove(j);
            check_size(data.len() + 1, header.len() + fields.len())?;
            let mut names = header.iter().map(|c| c.value.display()).collect::<HashSet<_>>();
            for c in &fields {
                if !names.insert(c.value.display()) {
                    return Err(invalid("Rename conflicting columns before merging."));
                }
            }
            let mut index = HashMap::new();
            for mut row in other {
                let k = key(&row.remove(j).value)?;
                if k == Key::Blank || index.insert(k, row).is_some() {
                    return Err(invalid("Merge requires nonblank, unique lookup keys."));
                }
            }
            let width = fields.len();
            header.extend(fields);
            for row in data {
                if let Some(extra) = index.get(&key(&row[i].value)?) {
                    row.extend_from_slice(extra);
                } else {
                    row.resize_with(row.len() + width, || Cell::value(Value::Empty));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn apply(mut wb: Workbook, source: Source, p: &Json, current: &Workbook) -> Result<(Workbook, Source)> {
    let steps = match p.get("steps") {
        None | Some(Json::Null) => return Ok((wb, source)),
        Some(Json::Array(a)) if a.is_empty() => return Ok((wb, source)),
        Some(Json::Array(a)) if a.len() <= MAX_STEPS => a,
        _ => return Err(invalid("Provide an array of up to 32 transformation steps.")),
    };
    let mut rows = read_rows(&wb, source.sheet, source.range)?;
    for (i, step) in steps.iter().enumerate() {
        let step = Step::deserialize(step).map_err(|e| invalid(format!("Invalid transformation step {}: {e}", i + 1)))?;
        run(&mut rows, step, &mut wb, current).map_err(|e| invalid(format!("Transformation step {}: {e}", i + 1)))?;
        if rows.iter().flatten().map(|c| c.value.as_text().map_or(0, str::len)).fold(0usize, usize::saturating_add) > MAX_TEXT_BYTES {
            return Err(invalid("Transformed table exceeds 32 MiB of text."));
        }
    }
    let range = RangeRef::new(CellRef::new(0, 0), CellRef::new(rows.len() as u32 - 1, rows[0].len() as u32 - 1));
    let mut out = Workbook::new();
    out.date_system = wb.date_system;
    out.styles = wb.styles;
    let sh = out.sheet_mut(0).ok_or(EngineError::NoDocument)?;
    for (r, row) in rows.into_iter().enumerate() {
        for (c, cell) in row.into_iter().enumerate() {
            if !cell.value.is_empty() {
                sh.set_cell(CellRef::new(r as u32, c as u32), cell);
            }
        }
    }
    Ok((out, Source { sheet: 0, range, table_header: true }))
}
