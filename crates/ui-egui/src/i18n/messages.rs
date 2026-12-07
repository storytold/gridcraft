//! A single locale's diagnostic lookup, shared by the UI and the coverage report.

use craft_i18n::{I18n, Lang, MessageMatch};

const MARKER: char = '\u{e000}';

pub(super) struct MessageCatalog {
    pub i18n: I18n,
    pub locale: Lang,
    marked: Option<I18n>,
}

impl MessageCatalog {
    pub fn new(code: &str, common: &str, app: &str) -> Result<Self, String> {
        let (i18n, problems) = I18n::from_owned([(code.to_owned(), common.to_owned(), app.to_owned())], &[code]);
        if !problems.is_empty() {
            return Err(problems.join("\n"));
        }
        let locale = i18n.from_code(code).ok_or_else(|| format!("unsupported craft-i18n locale {code}"))?;
        let (common, app) = (marked_messages(common), marked_messages(app));
        let marked = (!common.is_empty() || !app.is_empty()).then(|| I18n::from_owned([(code.to_owned(), common, app)], &[code]).0);
        Ok(Self { i18n, locale, marked })
    }

    pub fn exact(&self, message: &str) -> Option<String> {
        self.i18n.get(self.locale, "", message).map(str::to_owned).or_else(|| self.i18n.message_exact(self.locale, message))
    }

    /// None means no match; Some(message) is a match even if it preserves the English.
    pub fn template(&self, message: &str, values: &dyn Fn(&MessageMatch<'_>, &str, &str) -> Option<String>) -> Option<String> {
        let matched = std::cell::Cell::new(false);
        let translated = self.i18n.message_with(self.locale, message, &|row, key, value| {
            matched.set(true);
            values(row, key, value)
        });
        if translated != message || matched.get() {
            return Some(translated);
        }
        // shortcut: the pinned callback skips quoted captures; drop the marker catalog when it exposes matches.
        let marked = self.marked.as_ref()?.message_with(self.locale, message, &|_, _, value| Some(value.to_owned()));
        (marked != message && marked.starts_with(MARKER)).then_some(translated)
    }
}

fn marked_messages(rows: &str) -> String {
    use std::fmt::Write as _;

    let mut marked = String::new();
    for row in rows.strip_prefix('\u{feff}').unwrap_or(rows).lines() {
        let Some((context, rest)) = row.split_once('\t') else { continue };
        let Some((source, translation)) = rest.split_once('\t') else { continue };
        let forms: Vec<_> = match context {
            "@msg" => vec![translation],
            "@msgplural" => translation.split('|').collect(),
            _ => continue,
        };
        if forms.iter().any(|form| form.is_empty()) {
            continue;
        }
        // Keep the original escaped TSV fields and row order so the matcher sees the same sources.
        let _ = write!(marked, "{context}\t{source}\t");
        let mut forms = forms.into_iter();
        if let Some(first) = forms.next() {
            let _ = write!(marked, "{MARKER}{first}");
        }
        for form in forms {
            let _ = write!(marked, "|{MARKER}{form}");
        }
        marked.push('\n');
    }
    marked
}
