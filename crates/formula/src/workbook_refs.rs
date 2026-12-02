//! Numeric workbook-reference prefixes in Excel package formula text.

use std::ops::Range;

/// Locates each bracketed workbook ordinal in package order, including its brackets.
/// Zero is the current workbook. Positive ordinals refer to external workbook parts.
/// Quoted strings and numeric table columns do not contribute ordinals.
pub fn workbook_reference_ordinals(text: &str) -> impl Iterator<Item = (Range<usize>, usize)> + '_ {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut in_string = false;
    std::iter::from_fn(move || {
        while let Some(&byte) = bytes.get(i) {
            let start = i;
            i += 1;
            if byte == b'"' {
                in_string = !in_string;
            } else if !in_string && byte == b'[' {
                let mut close = i;
                while bytes.get(close).is_some_and(u8::is_ascii_digit) {
                    close += 1;
                }
                if close > i
                    && bytes.get(close) == Some(&b']')
                    && is_external_ordinal(text, start, close)
                    && let Ok(ordinal) = text[i..close].parse::<usize>()
                {
                    i = close + 1;
                    return Some((start..i, ordinal));
                }
            }
        }
        None
    })
}

/// True when `[digits]` at `open..=close` is an external-book ordinal (`[1]Sheet!A1`,
/// `'[1]Other Sheet'!A1`, `[1]!Name`) rather than a numeric structured-table column (`Sales[2024]`,
/// `Sales[[#Headers],[2024]]`).
fn is_external_ordinal(text: &str, open: usize, close: usize) -> bool {
    let bytes = text.as_bytes();
    let prev = open.checked_sub(1).map(|k| bytes[k]);
    if let Some(b) = prev
        && (b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'\\' | b']' | b'['))
    {
        return false;
    }
    let mut k = close + 1;
    if prev == Some(b'\'') {
        while k < bytes.len() {
            if bytes[k] == b'\'' {
                if bytes.get(k + 1) == Some(&b'\'') {
                    k += 2;
                    continue;
                }
                return bytes.get(k + 1) == Some(&b'!');
            }
            k += 1;
        }
        return false;
    }
    if bytes.get(k) == Some(&b'!') {
        return true;
    }
    let start = k;
    while k < bytes.len() && (bytes[k].is_ascii_alphanumeric() || matches!(bytes[k], b'_' | b'.') || bytes[k] >= 0x80) {
        k += 1;
    }
    k > start && bytes.get(k) == Some(&b'!')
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
}
