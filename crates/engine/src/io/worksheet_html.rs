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

fn trim_comments(mut css: &str) -> &str {
    let whitespace = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c');
    css = css.trim_matches(whitespace);
    while let Some(comment) = css.strip_prefix("/*") {
        css = comment.split_once("*/").map_or("", |(_, rest)| rest.trim_matches(whitespace));
    }
    // Strip trivia at token boundaries only. A quoted format can itself contain /*...*/.
    while let Some(comment) = css.strip_suffix("*/") {
        let Some((before, _)) = comment.rsplit_once("/*") else { break };
        css = before.trim_end_matches(whitespace);
    }
    css
}

/// Split the simple rules and declarations outside CSS strings, comments and escapes.
fn split_css(input: &str, delimiter: u8) -> impl Iterator<Item = &str> {
    let mut rest = Some(input);
    std::iter::from_fn(move || {
        let part = rest.take()?;
        let mut quote = None;
        let mut bytes = part.bytes().enumerate().peekable();
        while let Some((i, byte)) = bytes.next() {
            match (quote, byte) {
                (_, b'\\') => {
                    bytes.next();
                }
                (Some(q), b) if b == q => quote = None,
                (None, b'"' | b'\'') => quote = Some(byte),
                (None, b'/') if bytes.peek().is_some_and(|&(_, b)| b == b'*') => {
                    let Some(end) = part[i + 2..].find("*/") else { break };
                    let close = i + 2 + end + 2;
                    while bytes.peek().is_some_and(|&(offset, _)| offset < close) {
                        bytes.next();
                    }
                }
                (None, b) if b == delimiter => {
                    rest = Some(&part[i + 1..]);
                    return Some(&part[..i]);
                }
                _ => {}
            }
        }
        Some(part)
    })
}
