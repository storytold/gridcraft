//! Numeric workbook-reference prefixes in Excel package formula text.

use std::ops::Range;

/// Locates each bracketed workbook ordinal in package order, including its brackets.
/// Zero is the current workbook. Positive ordinals refer to external workbook parts.
/// Quoted strings and numeric table columns do not contribute ordinals.
pub fn workbook_reference_ordinals(text: &str) -> impl Iterator<Item = (Range<usize>, usize)> + '_ {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut sheet_checked_until = 0;
    std::iter::from_fn(move || {
        while let Some(&byte) = bytes.get(i) {
            let start = i;
            i += 1;
            match byte {
                b'"' => {
                    // At the start of an operand `@` is an implicit-intersection operator.
                    let previous = bytes[..start].iter().rev().find(|&&b| b != b'@');
                    let after_paren = bytes.get(start.wrapping_sub(1)) == Some(&b'(');
                    let string_end = if after_paren { after_quote(bytes, i, byte) } else { None };
                    // Prefer a complete function argument or group over an ambiguous sheet prefix.
                    let inside_sheet = if after_paren {
                        !string_end.is_some_and(|end| can_follow_string(bytes, end))
                    } else {
                        previous.is_some_and(|&b| unquoted_sheet_byte(b) && !matches!(b, b'(' | b'{' | b'}' | b';'))
                    };
                    if inside_sheet && start >= sheet_checked_until {
                        match unquoted_sheet_prefix_end(bytes, start) {
                            Ok(end) => {
                                i = end;
                                continue;
                            }
                            // A later quote in the same failed first name cannot start a sheet prefix.
                            Err(end) => sheet_checked_until = end,
                        }
                    }
                    i = if after_paren { string_end } else { after_quote(bytes, i, byte) }.unwrap_or(i);
                }
                b'\'' => {
                    let open = i;
                    i = after_quote(bytes, i, byte).unwrap_or(bytes.len());
                    if bytes.get(i) == Some(&b'!')
                        && let Some((end, ordinal)) = ordinal_at(text, open)
                    {
                        return Some((open..end, ordinal));
                    }
                }
                b'[' => {
                    if let Some((end, ordinal)) = ordinal_at(text, start)
                        && let Some(prefix_end) = unquoted_workbook_prefix_end(bytes, start, end)
                    {
                        i = prefix_end;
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

/// A parsed sheet or name qualifier has no quoting left around its workbook prefix.
pub fn is_external_workbook_qualifier(qualifier: &str) -> bool {
    ordinal_at(qualifier, 0).is_some_and(|(_, ordinal)| ordinal > 0)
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

fn after_quote(bytes: &[u8], mut i: usize, quote: u8) -> Option<usize> {
    while let Some(&byte) = bytes.get(i) {
        i += 1;
        if byte == quote {
            if bytes.get(i) != Some(&quote) {
                return Some(i);
            }
            i += 1;
        }
    }
    None
}

fn can_follow_string(bytes: &[u8], end: usize) -> bool {
    bytes[end..].iter().find(|b| !b.is_ascii_whitespace()).is_none_or(|b| b")};,:^*/+-&=<>%".contains(b))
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

/// Returns the end of a workbook prefix qualifying a name, a sheet or a sheet range.
fn unquoted_workbook_prefix_end(bytes: &[u8], open: usize, end: usize) -> Option<usize> {
    if open
        .checked_sub(1)
        .and_then(|k| bytes.get(k))
        .is_some_and(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'\\' | b']' | b'[') || b >= 0x80)
    {
        return None;
    }
    if bytes.get(end) == Some(&b'!') {
        return Some(end + 1);
    }
    unquoted_sheet_prefix_end(bytes, end).ok()
}

fn unquoted_sheet_prefix_end(bytes: &[u8], start: usize) -> Result<usize, usize> {
    let first_end = unquoted_sheet_end(bytes, start);
    if first_end == start {
        return Err(first_end);
    }
    match bytes.get(first_end) {
        Some(b'!') => Ok(first_end + 1),
        Some(b':') => {
            let second = first_end + 1;
            let second_end = unquoted_sheet_end(bytes, second);
            if second_end > second && bytes.get(second_end) == Some(&b'!') { Ok(second_end + 1) } else { Err(first_end) }
        }
        _ => Err(first_end),
    }
}

fn unquoted_sheet_end(bytes: &[u8], start: usize) -> usize {
    start + bytes[start..].iter().take_while(|&&byte| unquoted_sheet_byte(byte)).count()
}

fn unquoted_sheet_byte(byte: u8) -> bool {
    // MS-XLSX sheet-name-character excludes formula operators, apostrophes, brackets, backslash
    // and question marks. A bang ends the prefix.
    const DELIMITERS: &[u8] = br#" !,:^*/+-&=<>%'[]\?"#;
    !byte.is_ascii_control() && !DELIMITERS.contains(&byte)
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
    fn unquoted_sheet_names_keep_following_strings_out_of_workbook_ordinals() {
        assert!(workbook_reference_ordinals(r#"=A"B!A1&"[2]Fake!A1""#).next().is_none());

        let text = r#"=[1]A"B:Last!A1&"[2]Fake!A1"&[3]Real!B1"#;
        let actual: Vec<_> = workbook_reference_ordinals(text).map(|(span, ordinal)| (&text[span], ordinal)).collect();
        assert_eq!(actual, [("[1]", 1), ("[3]", 3)]);

        let text = r#"=LEN("X!A1")&"[2]Fake!A1"&[3]Real!B1"#;
        let actual: Vec<_> = workbook_reference_ordinals(text).map(|(span, ordinal)| (&text[span], ordinal)).collect();
        assert_eq!(actual, [("[3]", 3)]);
    }

    #[test]
    fn implicit_intersection_keeps_its_string_operand_out_of_workbook_ordinals() {
        for text in [r#"=@"X!+[2]Fake!A1"&[3]Real!B1"#, r#"=LEN(@@"X!+[2]Fake!A1")&[3]Real!B1"#, r#"=A@"B!A1&"[2]Fake!A1"&[3]Real!B1"#] {
            let actual: Vec<_> = workbook_reference_ordinals(text).map(|(span, ordinal)| (&text[span], ordinal)).collect();
            assert_eq!(actual, [("[3]", 3)], "{text}");
        }
    }

    #[test]
    fn unquoted_sheet_names_can_contain_an_open_parenthesis_before_a_quote() {
        let text = r#"=A("B!A1+[2]Real!B1"#;
        assert_eq!(workbook_reference_ordinals(text).map(|(_, ordinal)| ordinal).collect::<Vec<_>>(), [2]);

        let text = r#"=A("B!A1&"[2]Fake!A1""#;
        assert!(workbook_reference_ordinals(text).next().is_none());

        let text = r#"=LEN("X!+[2]Fake!A1")&[3]Real!B1"#;
        assert_eq!(workbook_reference_ordinals(text).map(|(_, ordinal)| ordinal).collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn unterminated_double_quotes_do_not_hide_later_workbook_ordinals() {
        for (text, expected) in [(r#"=A"B C!A1+[2]Real!B1"#, 2), (r#"=A"B"C:D"E:F!A1+[2]X!A1"#, 2)] {
            let actual: Vec<_> = workbook_reference_ordinals(text).map(|(_, ordinal)| ordinal).collect();
            assert_eq!(actual, [expected], "{text}");
        }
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
