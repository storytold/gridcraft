//! The explicit text format in the companion style sheet of a worksheet HTML file.

use std::collections::HashMap;

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn stylesheet(path: &str, html: &str) -> Option<String> {
    use std::io::Read as _;

    const MAX_STYLESHEET_BYTES: u64 = 256 * 1024;
    if !crate::clip_html::links_worksheet_stylesheet(html) {
        return None;
    }
    super::script_sandbox_check(path).ok()?;
    let file = crate::file_access::open_read_sibling(path, "stylesheet.css")?;
    let mut bytes = Vec::new();
    file.take(MAX_STYLESHEET_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_STYLESHEET_BYTES).then(|| gridcraft_xlsx::decode_text(&bytes))
}

#[cfg(target_arch = "wasm32")]
pub(super) fn stylesheet(_: &str, _: &str) -> Option<String> {
    None
}

/// Track the winning format per simple class, including non-text overrides.
pub(super) fn class_formats(css: &str) -> HashMap<&str, (bool, usize, bool)> {
    let mut classes = HashMap::new();
    for (order, rule) in split_css(css, b'}').enumerate() {
        let mut parts = split_css(rule, b'{');
        let Some(class) = parts.next().and_then(|selector| trim_comments(selector).strip_prefix('.')) else { continue };
        if class.is_empty() || !class.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            continue;
        }
        let Some(declarations) = parts.next() else { continue };
        for decl in split_css(declarations, b';') {
            if let Some((name, value)) = trim_comments(decl).split_once(':')
                && trim_comments(name).eq_ignore_ascii_case("mso-number-format")
            {
                let mut parts = split_css(value, b'!');
                let format = trim_comments(parts.next().unwrap_or_default());
                let important = match parts.next() {
                    None => false,
                    Some(flag) if trim_comments(flag).eq_ignore_ascii_case("important") && parts.next().is_none() => true,
                    _ => continue,
                };
                if !important && classes.get(class).is_some_and(|(priority, _, _)| *priority) {
                    continue;
                }
                let format = match format.as_bytes() {
                    [b'"', .., b'"'] | [b'\'', .., b'\''] => &format[1..format.len() - 1],
                    _ => format,
                };
                classes.insert(class, (important, order, matches!(format, "@" | r"\@")));
            }
        }
    }
    classes
}

fn trim_comments(css: &str) -> &str {
    let whitespace = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c');
    let css = css.trim_matches(whitespace);
    if !css.starts_with("/*") && !css.ends_with("*/") {
        return css;
    }
    // Only exterior trivia is removed. Comment-like text in a quoted format stays intact.
    let mut start = None;
    let mut end = 0;
    for (at, bytes) in css_chunks(css) {
        if !bytes.starts_with(b"/*") && !matches!(bytes, [byte] if whitespace(*byte as char)) {
            start.get_or_insert(at);
            end = at + bytes.len();
        }
    }
    start.map_or("", |at| &css[at..end])
}

/// Split the simple rules and declarations outside CSS strings, comments and escapes.
fn split_css(input: &str, delimiter: u8) -> impl Iterator<Item = &str> {
    let mut rest = Some(input);
    std::iter::from_fn(move || {
        let part = rest.take()?;
        if let Some((at, _)) = css_chunks(part).find(|(_, bytes)| *bytes == [delimiter]) {
            rest = Some(&part[at + 1..]);
            Some(&part[..at])
        } else {
            Some(part)
        }
    })
}

// Group strings, escapes and comments so a separator or trivia check cannot split one.
fn css_chunks(css: &str) -> impl Iterator<Item = (usize, &[u8])> {
    let bytes = css.as_bytes();
    let mut pos = 0;
    std::iter::from_fn(move || {
        let rest = &bytes[pos..];
        let len = match rest {
            [] => return None,
            [b'/', b'*', tail @ ..] => tail.windows(2).position(|pair| pair == b"*/").map_or(rest.len(), |at| at + 4),
            [quote @ (b'"' | b'\''), contents @ ..] => {
                let mut contents = contents.iter().enumerate();
                loop {
                    match contents.next() {
                        Some((_, b'\\')) => {
                            contents.next();
                        }
                        Some((at, byte)) if byte == quote => break at + 2,
                        None => break rest.len(),
                        _ => {}
                    }
                }
            }
            [b'\\', _, ..] => 2,
            _ => 1,
        };
        let at = pos;
        pos += len;
        Some((at, &rest[..len]))
    })
}

#[cfg(test)]
mod tests {
    use super::class_formats;

    #[test]
    fn stylesheet_format_ignores_opening_markers_inside_comments() {
        let css = r#"
            .selector /* words containing /* literal characters */ { mso-number-format: '\@'; }
            .value { mso-number-format: '\@' /* words containing /* literal characters */; }
            .quoted { mso-number-format: '@/*inside*/'; }
        "#;
        let formats = class_formats(css);
        assert_eq!(formats["selector"], (false, 0, true));
        assert_eq!(formats["value"], (false, 1, true));
        assert_eq!(formats["quoted"], (false, 2, false));
    }
}
