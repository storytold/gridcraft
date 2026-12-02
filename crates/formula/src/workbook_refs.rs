//! Numeric workbook-reference prefixes in Excel package formula text.

use std::ops::Range;

/// Locates each bracketed workbook ordinal in package order, including its brackets.
/// Zero is the current workbook. Positive ordinals refer to external workbook parts.
/// Quoted strings and numeric table columns do not contribute ordinals.
pub fn workbook_reference_ordinals(text: &str) -> impl Iterator<Item = (Range<usize>, usize)> + '_ {
    let bytes = text.as_bytes();
    let mut i = 0;
    std::iter::from_fn(move || {
        while let Some(&byte) = bytes.get(i) {
            let start = i;
            i += 1;
            match byte {
                b'"' => i = after_quote(bytes, i, byte),
                b'\'' => {
                    let open = i;
                    i = after_quote(bytes, i, byte);
                    if bytes.get(i) == Some(&b'!') && let Some((end, ordinal)) = ordinal_at(text, open) {
                        return Some((open..end, ordinal));
                    }
                }
                b'[' => {
                    if let Some((end, ordinal)) = ordinal_at(text, start)
                        && unquoted_workbook_prefix(bytes, start, end)
                    {
                        i = end;
                        return Some((start..end, ordinal));
                    }
                    i = after_structured_reference(bytes, i);
                }
                _ => {}
            }
        }
        None
    })
}

fn ordinal_at(text: &str, start: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&b'[') {
        return None;
    }
    let first = start + 1;
    let end = first + bytes[first..].iter().take_while(|b| b.is_ascii_digit()).count();
    if first == end || bytes.get(end) != Some(&b']') {
        return None;
    }
    Some((end + 1, text[first..end].parse().ok()?))
}

fn after_quote(bytes: &[u8], mut i: usize, quote: u8) -> usize {
    while let Some(&byte) = bytes.get(i) {
        i += 1;
        if byte == quote {
            if bytes.get(i) != Some(&quote) {
                break;
            }
            i += 1;
        }
    }
    i
}

fn after_structured_reference(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1;
    while let Some(&byte) = bytes.get(i) {
        i += 1;
        match byte {
            b'\'' => i += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
    i
}

/// Recognizes a name prefix, a single sheet, or a sheet range ending in `!`.
fn unquoted_workbook_prefix(bytes: &[u8], open: usize, end: usize) -> bool {
    if open.checked_sub(1).and_then(|k| bytes.get(k)).is_some_and(|&b| {
        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'\\' | b']' | b'[') || b >= 0x80
    }) {
        return false;
    }
    if bytes.get(end) == Some(&b'!') {
        return true;
    }
    let first_end = unquoted_sheet_end(bytes, end);
    if first_end == end {
        return false;
    }
    if bytes.get(first_end) != Some(&b':') {
        return bytes.get(first_end) == Some(&b'!');
    }
    let second = first_end + 1;
    let second_end = unquoted_sheet_end(bytes, second);
    second_end > second && bytes.get(second_end) == Some(&b'!')
}

fn unquoted_sheet_end(bytes: &[u8], start: usize) -> usize {
    // MS-XLSX sheet-name-character excludes formula operators, apostrophes, brackets, backslash
    // and question marks. A bang ends the prefix.
    const DELIMITERS: &[u8] = br#" !,:^*/+-&=<>%'[]\?"#;
    start + bytes[start..].iter().take_while(|&&b| !b.is_ascii_control() && !DELIMITERS.contains(&b)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_workbook_ordinals_without_reading_text_or_table_columns() {
        let text = "SUM([12]\u{58f2}\u{4e0a}!A1,'[001]O''Brien'!B4,Sales[2024],Sales[[#Headers],[2025]],\"[8]X!A1\",[0]!Global)";
        let actual: Vec<_> = workbook_reference_ordinals(text).map(|(span, ordinal)| (&text[span], ordinal)).collect();
        assert_eq!(actual, [("[12]", 12), ("[001]", 1), ("[0]", 0)]);
    }

    #[test]
    fn sheet_quotes_keep_double_quotes_out_of_string_delimiter_handling() {
        let text = r#"='A"B''s'!A1&"[1]Other!A1"&'[2]A"B''s'!B1&"a""[3]X!A1""b""#;
        let actual: Vec<_> = workbook_reference_ordinals(text).map(|(span, ordinal)| (&text[span], ordinal)).collect();
        assert_eq!(actual, [("[2]", 2)]);
    }

    #[test]
    fn unquoted_sheet_ranges_require_two_names_and_ignore_table_columns() {
        let text = "SUM([1]Sheet1:Sheet3!A1,'[2]Other Sheet:Last Sheet'!B1,Sales[[#Headers],[2025]],Sales[A''B],[3]Sheet1:!A1)";
        let actual: Vec<_> = workbook_reference_ordinals(text).map(|(span, ordinal)| (&text[span], ordinal)).collect();
        assert_eq!(actual, [("[1]", 1), ("[2]", 2)]);
    }

    #[test]
    fn unquoted_sheet_names_accept_punctuation_without_crossing_operators() {
        let text = "SUM([1]Budget$!A1,[2]FY(2026)~:End#!A1,Sales[2025],[3]First-Last!A1,[4]First?Last!A1)";
        let actual: Vec<_> = workbook_reference_ordinals(text).map(|(span, ordinal)| (&text[span], ordinal)).collect();
        assert_eq!(actual, [("[1]", 1), ("[2]", 2)]);
    }
}
