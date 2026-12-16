//! SYLK (`.slk`) import. `craft_csv::sylk` reads the file (values, formulas rewritten from R1C1 to
//! A1, number formats, column widths); this module makes it a one-sheet workbook: formulas parsed
//! (a formula GridCraft can't parse is skipped and counted), error values recognised, formats
//! interned as styles and widths converted from characters, and the options record's calendar
//! flag kept so the file's dates survive.

use std::collections::HashMap;
use std::sync::Arc;

use craft_csv::sylk;
use gridcraft_core::{CellError, CellRef, DateSystem, Value};
use gridcraft_model::{Cell, Formula, NumFmt, Sheet, Style, Workbook};

use crate::{EngineError, Result};

/// Whether the file's options record selects the 1904 date system. Excel writes the flag in the
/// `O` record's `V` field: `V4` for a 1904 workbook and `V0` for a 1900 one (the field is a bit
/// mask, and bit 2 is the calendar). Keeping it makes the file's serials show the dates it shows;
/// read as 1900 dates, every one would be 1,462 days early.
fn uses_1904_calendar(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    for line in bytes.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let mut fields = line.split(|&b| b == b';');
        let Some(kind) = fields.next() else { continue };
        // The reader stops at the end record: don't honour an option past it.
        if kind == b"E" {
            return false;
        }
        if kind != b"O" {
            continue;
        }
        for field in fields {
            if let Some(arg) = field.strip_prefix(b"V")
                && let Ok(arg) = std::str::from_utf8(arg)
                && let Ok(flags) = arg.trim().parse::<u32>()
            {
                return flags & 4 != 0;
            }
        }
    }
    false
}

/// The offset of the comma in a comma-decimal number token, if the token is one: an optional
/// sign, digits, a comma, fraction digits, and an optional exponent. Surrounding whitespace is
/// ignored, as the reader's number parse tolerates it.
fn comma_decimal_offset(token: &[u8]) -> Option<usize> {
    let token = token.trim_ascii();
    let digits = |bytes: &[u8], mut i: usize| {
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        i
    };
    let mut i = 0;
    if i < token.len() && (token[i] == b'+' || token[i] == b'-') {
        i += 1;
    }
    i = digits(token, i);
    if i >= token.len() || token[i] != b',' {
        return None;
    }
    let comma = i;
    let fraction = digits(token, i + 1);
    if fraction == i + 1 {
        return None;
    }
    i = fraction;
    if i < token.len() && (token[i] == b'e' || token[i] == b'E') {
        i += 1;
        if i < token.len() && (token[i] == b'+' || token[i] == b'-') {
            i += 1;
        }
        let exponent = digits(token, i);
        if exponent == i {
            return None;
        }
        i = exponent;
    }
    (i == token.len()).then_some(comma)
}

/// Rewrites a comma decimal separator to a dot in unquoted `K` number fields. SYLK separates
/// fields with semicolons, so a writer in a comma-decimal locale can write `K0,125`; the reader
/// parses numbers with a dot, so that token would fall back to text. A quoted `K` value is text
/// and keeps its comma, as do commas anywhere else (formula arguments, quoted strings).
fn normalize_comma_decimals(bytes: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let mut in_quotes = false;
    let mut field_start = true;
    // Whether the next byte can open a quoted field: at a field's start, or right after its
    // single field letter (allowing spaces). A quote elsewhere, such as in `Kfoo"bar`, is
    // part of an unquoted value and does not open one.
    let mut value_start = true;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            // A record boundary ends any quoted field and starts a new record, so a stray
            // quote in one record cannot suppress the next record's fields. The parser splits
            // records on LF/CRLF (`lines()`), so a bare CR is part of the record, not a boundary.
            in_quotes = false;
            field_start = true;
            value_start = true;
            i += 1;
            continue;
        }
        if in_quotes {
            // Inside a quoted value a semicolon or `K` is part of the text, not a field.
            // A doubled quote is an escaped quote and keeps the value quoted.
            if b == b'"' {
                if bytes.get(i + 1) == Some(&b'"') {
                    i += 2;
                    continue;
                }
                in_quotes = false;
                value_start = false;
            }
            i += 1;
            continue;
        }
        if b == b';' {
            if bytes.get(i + 1) == Some(&b';') {
                // `;;` is an escaped semicolon in the value, not a field separator, so what
                // follows it is still part of the same field.
                field_start = false;
                value_start = false;
                i += 2;
                continue;
            }
            field_start = true;
            value_start = true;
            i += 1;
            continue;
        }
        if b == b'"' && value_start {
            in_quotes = true;
            field_start = false;
            value_start = false;
            i += 1;
            continue;
        }
        if field_start && b == b'K' && bytes.get(i + 1).is_some_and(|&next| next != b'"') {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() {
                match bytes[end] {
                    b'\n' => break,
                    b';' if bytes.get(end + 1) == Some(&b';') => end += 2,
                    b';' => break,
                    _ => end += 1,
                }
            }
            let token = &bytes[start..end];
            let leading = token.len() - token.trim_ascii_start().len();
            if let Some(offset) = comma_decimal_offset(token) {
                // The reader rejects a non-finite number and falls back to the supplied text, so
                // rewriting `1,0e999` to `1.0e999` would change the text without making it numeric.
                // Only rewrite a comma whose token parses as a finite number with a dot.
                let trimmed = token.trim_ascii();
                let mut normalized = trimmed.to_vec();
                normalized[offset] = b'.';
                let finite = std::str::from_utf8(&normalized)
                    .ok()
                    .and_then(|text| text.parse::<f64>().ok())
                    .is_some_and(|n| n.is_finite());
                if finite {
                    out[start + leading + offset] = b'.';
                    i = end;
                    field_start = false;
                    value_start = false;
                    continue;
                }
            }
        }
        if field_start {
            field_start = false;
            value_start = b.is_ascii_alphabetic() || b == b' ' || b == b'\t';
        } else if value_start && b != b' ' && b != b'\t' {
            value_start = false;
        }
        i += 1;
    }
    out
}

/// Reads a SYLK file into a one-sheet workbook. Returns the workbook and its warnings.
pub fn read(name: &str, bytes: &[u8]) -> Result<(Workbook, Vec<String>)> {
    if bytes.len() > sylk::MAX_BYTES {
        return Err(EngineError::Other(format!("We can't open '{name}': the SYLK file is larger than {} MB.", sylk::MAX_BYTES >> 20)));
    }
    let normalized = normalize_comma_decimals(bytes);
    let file = sylk::read(&normalized).map_err(|e| match e {
        sylk::Error::TooLarge => EngineError::Other(format!("We can't open '{name}': the SYLK file is larger than {} MB.", sylk::MAX_BYTES >> 20)),
        _ => EngineError::Other(format!("We can't open '{name}': it isn't a SYLK file (it doesn't start with an ID record).")),
    })?;
    let mut wb = Workbook::new();
    if uses_1904_calendar(bytes) {
        wb.date_system = DateSystem::D1904;
    }
    let mut sheet = Sheet::new("Sheet1");
    let mut skipped = file.skipped;
    let mut styles = HashMap::new();
    for (&(row, col), c) in &file.cells {
        let value = match &c.value {
            sylk::Value::Number(n) => Value::Number(*n),
            sylk::Value::Text(s) => Value::Text(Arc::from(s.as_str())),
            sylk::Value::Bool(b) => Value::Bool(*b),
            sylk::Value::Error(s) => CellError::parse(s).map_or_else(|| Value::Text(Arc::from(s.as_str())), Value::Error),
            _ => Value::Empty,
        };
        let mut cell = Cell::value(value);
        if let Some(a1) = &c.formula {
            let f = Formula::new(a1);
            if f.expr.is_some() {
                cell.formula = Some(Arc::new(f));
            } else {
                skipped += 1;
            }
        }
        if let Some(code) = &c.format {
            cell.style = *styles
                .entry(code.as_str())
                .or_insert_with(|| wb.styles.intern(Style { num_fmt: NumFmt(Arc::from(code.as_str())), ..Style::default() }));
        }
        sheet.set_cell(CellRef::new(row, col), cell);
    }
    for w in &file.column_widths {
        let size = crate::cmd::format::chars_to_points(w.width) as f32;
        for c in w.first..=w.last {
            sheet.cols.entry(c).or_default().size = Some(size);
        }
    }
    if let Some(first) = wb.sheet_mut(0) {
        sheet.name = std::mem::take(&mut first.name);
        *first = sheet;
    }
    let mut warnings = Vec::new();
    if skipped > 0 {
        warnings.push(format!("{name}: {skipped} SYLK records GridCraft couldn't read were skipped"));
    }
    Ok((wb, warnings))
}
