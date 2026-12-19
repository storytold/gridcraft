//! Local JSON data files. These are values, never formulas or GridCraft workbook metadata.
//! Record fields become columns in order of discovery. Arrays of arrays have no synthetic header.

use std::collections::HashMap;

use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS, MAX_TEXT_CHARS, Value};
use gridcraft_model::{Sheet, Workbook};
use serde_json::Value as Json;

use crate::{EngineError, Result};

// Bound the JSON tree before deserializing. JSON Lines only needs one such tree at a time.
pub(super) const MAX_DOCUMENT_BYTES: usize = 8 << 20;
const MAX_LINES_BYTES: usize = 64 << 20;
const MAX_AREA: u64 = 10_000_000;
const MAX_VALUES: usize = 1_000_000;

pub(super) fn read(bytes: &[u8], lines: bool) -> Result<(Workbook, Vec<String>)> {
    let mut wb = Workbook::new();
    let mut table = Table {
        sheet: wb.sheet_mut(0).ok_or(EngineError::NoDocument)?,
        columns: HashMap::new(),
        records: None,
        height: 0,
        width: 0,
        remaining: MAX_VALUES,
        large_float: false,
    };
    let mut warnings = Vec::new();
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    if lines {
        if bytes.len() > MAX_LINES_BYTES {
            return Err(EngineError::Other("The JSON Lines file exceeds 64 MiB.".into()));
        }
        for (index, line) in bytes.split(|&byte| byte == b'\n').enumerate() {
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            parse(line).and_then(|row| table.push(row)).map_err(|e| EngineError::Other(format!("JSON line {}: {e}", index + 1)))?;
        }
    } else {
        let mut root = parse(bytes)?;
        if root.get("sheets").is_some() {
            return Err(EngineError::Other("The JSON workbook could not be read.".into()));
        }
        // Only unwrap a collection when every sibling is metadata. Never fetch a continuation URL.
        if root.get("value").is_some_and(Json::is_array) && root.as_object().is_some_and(|m| m.keys().all(|k| k == "value" || k.starts_with('@'))) {
            if root.get("@odata.nextLink").or_else(|| root.get("@nextLink")).is_some() {
                warnings.push("Only the records in this file were imported. The response links to another page.".into());
            }
            root = root["value"].take();
        }
        match root {
            Json::Array(rows) => {
                for row in rows {
                    table.push(row)?;
                }
            }
            row => table.push(row)?,
        }
    }
    if table.width == 0 {
        return Err(EngineError::Other("The JSON file has no fields to import.".into()));
    }
    if table.large_float {
        warnings.push("Some large JSON numbers may have lost precision. Quote long identifiers to import them as text.".into());
    }
    Ok((wb, warnings))
}

fn parse(bytes: &[u8]) -> Result<Json> {
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(EngineError::Other("A JSON document or individual JSON line exceeds 8 MiB.".into()));
    }
    serde_json::from_slice(bytes).map_err(|e| EngineError::Other(format!("Invalid JSON: {e}")))
}

struct Table<'a> {
    sheet: &'a mut Sheet,
    columns: HashMap<String, u32>,
    records: Option<bool>,
    height: u32,
    width: u32,
    remaining: usize,
    large_float: bool,
}

impl Table<'_> {
    fn push(&mut self, row: Json) -> Result<()> {
        let record = row.is_object();
        if self.records.is_none() {
            self.height = u32::from(record);
            self.records = Some(record);
        }
        if self.records != Some(record) || !(record || row.is_array()) {
            return Err(EngineError::Other("JSON rows must all be objects or all be arrays.".into()));
        }
        let index = self.height;
        self.height += 1;
        self.check_size()?;
        if let Json::Object(fields) = row {
            for (key, value) in fields {
                let col = if let Some(&col) = self.columns.get(&key) {
                    col
                } else {
                    let col = self.width;
                    self.width += 1;
                    self.check_size()?;
                    self.sheet.set_value(CellRef::new(0, col), text(&key)?);
                    self.columns.insert(key, col);
                    col
                };
                self.put(index, col, value)?;
            }
        } else if let Json::Array(fields) = row {
            self.width = self.width.max(fields.len() as u32);
            self.check_size()?;
            for (col, value) in fields.into_iter().enumerate() {
                self.put(index, col as u32, value)?;
            }
        }
        Ok(())
    }

    fn check_size(&self) -> Result<()> {
        if self.width > MAX_COLS || self.height > MAX_ROWS || u64::from(self.width) * u64::from(self.height) > MAX_AREA {
            return Err(EngineError::Other("The JSON table exceeds the sheet dimensions or the 10,000,000-cell import area.".into()));
        }
        Ok(())
    }

    fn put(&mut self, row: u32, col: u32, json: Json) -> Result<()> {
        let value = match json {
            Json::Null => return Ok(()),
            Json::Bool(b) => Value::Bool(b),
            Json::String(s) => text(&s)?,
            Json::Number(n) => {
                let number = n.as_f64().ok_or_else(|| EngineError::Other("Invalid JSON number.".into()))?;
                // Large integer identifiers cannot round-trip through a sheet number.
                if !n.is_f64() && number.abs() >= 1e15 {
                    Value::text(n.to_string())
                } else {
                    self.large_float |= number.abs() >= 1e15;
                    Value::Number(number)
                }
            }
            nested => text(&nested.to_string())?,
        };
        self.remaining =
            self.remaining.checked_sub(1).ok_or_else(|| EngineError::Other("The JSON table exceeds 1,000,000 non-null values.".into()))?;
        self.sheet.set_value(CellRef::new(row, col), value);
        Ok(())
    }
}

fn text(s: &str) -> Result<Value> {
    if s.encode_utf16().count() > MAX_TEXT_CHARS {
        return Err(EngineError::Other("A JSON field exceeds the text limit for one cell.".into()));
    }
    Ok(Value::text(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_add_columns_without_shifting_values_or_evaluating_text() {
        let (book, _) = read(b"\xef\xbb\xbf{\"id\":9007199254740993}\r\n\n{\"id\":null,\"a\":\"=1+1\"}\n{\"id\":2}", true).unwrap();
        let sheet = book.sheet(0).unwrap();
        let at = |r, c| sheet.value(CellRef::new(r, c));
        assert_eq!(at(0, 0), Value::text("id"));
        assert_eq!(at(0, 1), Value::text("a"));
        assert_eq!(at(1, 0), Value::text("9007199254740993"));
        assert_eq!(at(2, 0), Value::Empty);
        assert_eq!(at(2, 1), Value::text("=1+1"));
        assert!(sheet.cell(CellRef::new(2, 1)).unwrap().formula.is_none());
        assert_eq!(at(3, 0), Value::Number(2.0));
    }

    #[test]
    fn paginated_collection_keeps_nested_fields_and_reports_incomplete_results() {
        let (book, warnings) = read(br#"{"@odata.nextLink":"next","value":[{"item":[1,true]},{"item":false}]}"#, false).unwrap();
        assert!(!warnings.is_empty());
        let sheet = book.sheet(0).unwrap();
        assert_eq!(sheet.value(CellRef::new(1, 0)), Value::text("[1,true]"));
        assert_eq!(sheet.value(CellRef::new(2, 0)), Value::Bool(false));
    }

    #[test]
    fn arrays_have_no_added_header_and_invalid_rows_fail_the_whole_import() {
        let (book, _) = read(br#"[[null,3.5],["007"]]"#, false).unwrap();
        let sheet = book.sheet(0).unwrap();
        assert_eq!(sheet.value(CellRef::new(0, 1)), Value::Number(3.5));
        assert_eq!(sheet.value(CellRef::new(1, 0)), Value::text("007"));
        assert!(read(br#"[{"a":1},[]]"#, false).is_err());
        assert!(read(b"[1]\n[", true).unwrap_err().to_string().contains("line 2"));
        let wide = format!("[[{}0]]", "0,".repeat(MAX_COLS as usize));
        assert!(read(wide.as_bytes(), false).is_err());
    }
}
