//! A single locale's diagnostic lookup, shared by the UI and the coverage report.

use craft_i18n::{I18n, Lang, MessageMatch};

const MARKER: char = '\u{e000}';

pub(super) struct MessageCatalog {
    pub i18n: I18n,
    pub locale: Lang,
    marked: Option<I18n>,
    sources: Vec<String>,
}

impl MessageCatalog {
    pub fn new(code: &str, common: &str, app: &str) -> Result<Self, String> {
        let (i18n, problems) = I18n::from_owned([(code.to_owned(), common.to_owned(), app.to_owned())], &[code]);
        if !problems.is_empty() {
            return Err(problems.join("\n"));
        }
        let locale = i18n.from_code(code).ok_or_else(|| format!("unsupported craft-i18n locale {code}"))?;
        let mut sources = Vec::new();
        let (common, app) = (marked_messages(common, &mut sources), marked_messages(app, &mut sources));
        let marked = (!common.is_empty() || !app.is_empty()).then(|| I18n::from_owned([(code.to_owned(), common, app)], &[code]).0);
        Ok(Self { i18n, locale, marked, sources })
    }

    pub fn exact(&self, message: &str) -> Option<String> {
        self.i18n.get(self.locale, "", message).map(str::to_owned).or_else(|| self.i18n.message_exact(self.locale, message))
    }

    pub fn message_sources(&self) -> &[String] {
        &self.sources
    }

    /// None means no match; Some(message) is a match even if it preserves the English.
    pub fn template(&self, message: &str, values: &dyn Fn(&MessageMatch<'_>, &str, &str) -> Option<String>) -> Option<String> {
        let source = self.selected_source(message)?;
        if unfill(source, message).is_some_and(|captures| ambiguous(source, &captures)) {
            return None;
        }
        Some(self.i18n.message_with(self.locale, message, values))
    }

    fn selected_source(&self, message: &str) -> Option<&str> {
        // The pinned callback skips quoted captures. A marker on the selected row reports
        // the match even when its rendered translation is identical to the English.
        let marked = self.marked.as_ref()?.message_with(self.locale, message, &|_, _, value| Some(value.to_owned()));
        if marked == message {
            return None;
        }
        let tagged = marked.strip_prefix(MARKER)?;
        let (index, _) = tagged.split_once(MARKER)?;
        self.message_sources().get(index.parse::<usize>().ok()?).map(String::as_str)
    }
}

fn marked_messages(rows: &str, sources: &mut Vec<String>) -> String {
    use std::fmt::Write as _;

    let mut marked = String::new();
    for row in rows.strip_prefix('\u{feff}').unwrap_or(rows).lines() {
        let Some((context, rest)) = row.split_once('\t') else { continue };
        let Some((source, translation)) = rest.split_once('\t') else { continue };
        if context.is_empty() && !source.contains('{') {
            sources.push(unescape_tsv(source).unwrap_or_else(|| source.to_owned()));
        }
        let forms: Vec<_> = match context {
            "@msg" => vec![translation],
            "@msgplural" => translation.split('|').collect(),
            _ => continue,
        };
        if forms.iter().any(|form| form.is_empty()) {
            continue;
        }
        let index = sources.len();
        sources.push(unescape_tsv(source).unwrap_or_else(|| source.to_owned()));
        // Keep the original escaped TSV fields and row order so the matcher sees the same sources.
        let _ = write!(marked, "{context}\t{source}\t");
        let mut forms = forms.into_iter();
        if let Some(first) = forms.next() {
            let _ = write!(marked, "{MARKER}{index}{MARKER}{first}");
        }
        for form in forms {
            let _ = write!(marked, "|{MARKER}{index}{MARKER}{form}");
        }
        marked.push('\n');
    }
    marked
}

fn unescape_tsv(field: &str) -> Option<String> {
    let mut out = String::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next()? {
            'n' => '\n',
            't' => '\t',
            '\\' => '\\',
            _ => return None,
        });
    }
    Some(out)
}

pub(super) fn ambiguous(source: &str, values: &[(&str, &str)]) -> bool {
    values.iter().any(|(name, value)| {
        let slot = format!("{{{name}}}");
        value.contains('`') && (source.contains(&format!("`{slot}")) || source.contains(&format!("{slot}`")))
    })
}

/// Fills in the `{name}` placeholders of a translated template in one pass, so a value that itself
/// holds `{…}` (a macro or sheet name) is shown as it is and never filled again. A placeholder
/// without a value stays as written.
pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let value = after.split_once('}').and_then(|(name, tail)| values.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value, tail)));
        match value {
            Some((value, tail)) => {
                out.push_str(value);
                rest = tail;
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The values that [`fill`] puts into `template` to give `text`, or `None` when `text` has
/// another shape. A `{name}` of lowercase letters and `_` is a placeholder; any other `{` is
/// text. Each placeholder takes the text up to the first copy of the literal after it (the last
/// one takes the rest), and a match counts only when filling the values back in gives `text`.
pub fn unfill<'a>(template: &'a str, text: &'a str) -> Option<Vec<(&'a str, &'a str)>> {
    enum Part<'a> {
        Text(String),
        Value(&'a str),
    }
    let mut parts = Vec::new();
    let mut literal = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        literal.push_str(before);
        match after.split_once('}').filter(|(name, _)| !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')) {
            Some((name, tail)) => {
                parts.push(Part::Text(std::mem::take(&mut literal)));
                parts.push(Part::Value(name));
                rest = tail;
            }
            None => {
                literal.push('{');
                rest = after;
            }
        }
    }
    literal.push_str(rest);
    parts.push(Part::Text(literal));

    // `parts` alternates text and placeholder, starting and ending with (maybe empty) text.
    let mut values = Vec::new();
    let mut rest = text;
    for (i, part) in parts.iter().enumerate() {
        match part {
            Part::Text(literal) => rest = rest.strip_prefix(literal.as_str())?,
            Part::Value(name) => {
                let Some(Part::Text(next)) = parts.get(i + 1) else { return None };
                let len = if i + 2 == parts.len() { rest.strip_suffix(next.as_str())?.len() } else { rest.find(next.as_str())? };
                values.push((*name, &rest[..len]));
                rest = &rest[len..];
            }
        }
    }
    (rest.is_empty() && fill(template, &values) == text).then_some(values)
}
