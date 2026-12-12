//! The explicit text format in the companion style sheet of an Excel worksheet HTML file.

use std::collections::HashSet;

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn stylesheet(path: &str, html_head: &str) -> Option<String> {
    use std::io::Read as _;

    const MAX_STYLESHEET_BYTES: u64 = 256 * 1024;
    if !crate::clip_html::links_excel_stylesheet(html_head) {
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

/// Excel gives a text-formatted cell a simple class such as `.xl65`, whose declaration is
/// `mso-number-format:"\@"`. Other selectors and formats do not identify these literal cells.
pub(super) fn text_classes(css: &str) -> HashSet<&str> {
    let mut classes = HashSet::new();
    for rule in split_css(css, b'}') {
        let mut parts = split_css(rule, b'{');
        let Some(class) = parts.next().and_then(|selector| trim_comments(selector).strip_prefix('.')) else { continue };
        if class.is_empty() || !class.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            continue;
        }
        let Some(declarations) = parts.next() else { continue };
        for decl in split_css(declarations, b';') {
            if let Some((name, value)) = trim_comments(decl).split_once(':')
                && name.trim().eq_ignore_ascii_case("mso-number-format")
            {
                let value = value.trim();
                let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value);
                if matches!(value, "@" | r"\@") {
                    classes.insert(class);
                } else {
                    classes.remove(class);
                }
            }
        }
    }
    classes
}

fn trim_comments(mut css: &str) -> &str {
    css = css.trim();
    while let Some(comment) = css.strip_prefix("/*") {
        css = comment.split_once("*/").map_or("", |(_, rest)| rest.trim());
    }
    css
}

/// Split the simple Excel rules and declarations outside CSS strings, comments and escapes.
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
