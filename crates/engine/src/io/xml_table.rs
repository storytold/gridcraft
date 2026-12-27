//! A document element enclosing like-named records. Each attribute or simple
//! child maps to a column. Without a schema every value stays literal text.
use std::collections::HashMap;

use craft_xml::{Doctype, Limits, Options};
use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS, MAX_TEXT_CHARS, Value};
use gridcraft_model::Workbook;

use crate::{EngineError, Result};

pub(super) fn read(bytes: &[u8]) -> Result<(Workbook, Vec<String>)> {
    let limits = Limits { max_input: 16 * 1024 * 1024, max_depth: 3, max_nodes: 750_000, max_attrs_total: 250_000, ..Limits::DEFAULT };
    let options = Options { limits, ns_decls: false, doctype: Doctype::Reject, ..Options::default() }.strict();
    let root = options.parse(bytes).map_err(|e| EngineError::Other(format!("Can't read this XML table: {e}")))?;
    if !root.text().trim().is_empty() {
        return Err(EngineError::Other("An XML table must contain records without surrounding text.".into()));
    }
    let first = root.elements().next().ok_or_else(|| EngineError::Other("This XML file contains no records.".into()))?;
    let mut wb = Workbook::new();
    let sheet = wb.sheet_mut(0).ok_or_else(|| EngineError::Other("Can't create a sheet for the XML table.".into()))?;
    // Keep the last row seen for each column to detect duplicates even when a field is empty.
    let mut columns = HashMap::<String, (u32, u32)>::new();
    for (row, record) in (1u32..).zip(root.elements()) {
        if record.name != first.name || !record.text().trim().is_empty() {
            return Err(EngineError::Other("XML records must have the same tag and contain only attributes and simple fields.".into()));
        }
        if record.attrs.is_empty() && record.elements().next().is_none() {
            return Err(EngineError::Other("An XML record has no fields.".into()));
        }
        let mut write = |name: String, value: &str| -> Result<()> {
            if name.encode_utf16().count() > MAX_TEXT_CHARS || value.encode_utf16().count() > MAX_TEXT_CHARS {
                return Err(EngineError::Other("An XML field name or value is too long for a cell.".into()));
            }
            let next = columns.len() as u32;
            let (col, last) = columns.entry(name.clone()).or_insert((next, 0));
            if row >= MAX_ROWS || *col >= MAX_COLS {
                return Err(EngineError::Other("The XML table exceeds the sheet's row or column limit.".into()));
            }
            if *last == row {
                return Err(EngineError::Other("An XML record contains more than one field with the same name.".into()));
            }
            if *last == 0 {
                sheet.set_value(CellRef::new(0, *col), Value::text(name));
            }
            *last = row;
            sheet.set_value(CellRef::new(row, *col), Value::text(value));
            Ok(())
        };
        for (key, value) in &record.attrs {
            write(format!("@{key}"), value)?;
        }
        for field in record.elements() {
            if !field.attrs.is_empty() || field.elements().next().is_some() {
                return Err(EngineError::Other("XML fields must contain only text, without attributes or nested elements.".into()));
            }
            write(field.name.clone(), &field.text())?;
        }
        // A different field per row can turn a tiny document into a huge rectangle.
        if (u64::from(row) + 1) * columns.len() as u64 > 10_000_000 {
            return Err(EngineError::Other("The XML table spans more than 10,000,000 cells.".into()));
        }
    }
    let mut warnings = Vec::new();
    if !root.attrs.is_empty() {
        warnings.push("Only records were imported. Attributes on the XML document root were skipped.".into());
    }
    Ok((wb, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_and_sparse_fields_keep_distinct_columns_and_literal_values() {
        let xml = br#"<rows><r id="001"><id>=2+2</id></r><r><label>A &amp; B</label><id>3</id></r></rows>"#;
        let (wb, _) = read(xml).unwrap();
        let sheet = wb.sheet(0).unwrap();
        let at = |addr| sheet.value(CellRef::parse(addr).unwrap());
        assert_eq!(at("A1"), Value::text("@id"));
        assert_eq!(at("A2"), Value::text("001"));
        assert_eq!(at("B2"), Value::text("=2+2"));
        assert_eq!(at("A3"), Value::Empty);
        assert_eq!(at("B3"), Value::text("3"));
        assert_eq!(at("C3"), Value::text("A & B"));
    }

    #[test]
    fn rejects_ambiguous_tables_and_unsafe_markup() {
        for xml in [
            "<rows><r><a/><a>2</a></r></rows>",
            "<rows><r><a><b/></a></r></rows>",
            "<rows><r id='1'/><s id='2'/></rows>",
            "<rows><r id='1'></rows>",
            "<!DOCTYPE rows><rows><r id='1'/></rows>",
            "<rows><r><a>&unknown;</a></r></rows>",
        ] {
            assert!(read(xml.as_bytes()).is_err(), "{xml}");
        }
        // The limit counts UTF-16 units, of which an emoji takes two.
        for long in ["x".repeat(MAX_TEXT_CHARS + 1), "😀".repeat(MAX_TEXT_CHARS / 2 + 1)] {
            assert!(read(format!("<rows><r id='{long}'/></rows>").as_bytes()).is_err());
        }
    }
}
