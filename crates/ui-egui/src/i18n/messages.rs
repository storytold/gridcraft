//! A single locale's diagnostic lookup, shared by the UI and the coverage report.

use craft_i18n::{I18n, Lang, MessageMatch};
use std::cell::Cell;

#[cfg(test)]
pub const TEXT_ONLY_CATALOG: &craft_i18n::Embedded =
    &[("hi", "", "@msgplural\tUndefined control sequence: {n}|Undefined control sequence: {n}\tUnknown {n}|Unknown {n}\n")];

const MARKER: char = '\u{e000}';

pub(super) struct MessageCatalog {
    pub code: String,
    pub i18n: I18n,
    pub locale: Lang,
    probe: Option<I18n>,
    marked: Option<I18n>,
    probe_name: String,
    sources: Vec<String>,
    marked_sources: Vec<(usize, usize)>,
}

impl MessageCatalog {
    pub fn new(code: &str, common: &str, app: &str) -> Result<Self, String> {
        let (i18n, problems) = I18n::from_owned([(code.to_owned(), common.to_owned(), app.to_owned())], &[code]);
        if !problems.is_empty() {
            return Err(problems.join("\n"));
        }
        let locale = i18n.from_code(code).ok_or_else(|| format!("unsupported craft-i18n locale {code}"))?;
        let mut probe_name = "__gridcraft_probe".to_owned();
        while common.contains(&format!("{{{probe_name}}}")) || app.contains(&format!("{{{probe_name}}}")) {
            probe_name.push('_');
        }
        let mut sources = Vec::new();
        let mut marked_sources = Vec::new();
        let (probe_common, marked_common) = probe_messages(common, &probe_name, &mut sources, &mut marked_sources);
        let (probe_app, marked_app) = probe_messages(app, &probe_name, &mut sources, &mut marked_sources);
        let probe =
            (!probe_common.is_empty() || !probe_app.is_empty()).then(|| I18n::from_owned([(code.to_owned(), probe_common, probe_app)], &[code]).0);
        let marked = (!marked_common.is_empty() || !marked_app.is_empty())
            .then(|| I18n::from_owned([(code.to_owned(), marked_common, marked_app)], &[code]).0);
        Ok(Self { code: code.to_owned(), i18n, locale, probe, marked, probe_name, sources, marked_sources })
    }

    pub fn exact(&self, message: &str) -> Option<String> {
        self.i18n.get(self.locale, "", message).map(str::to_owned).or_else(|| self.i18n.message_exact(self.locale, message))
    }

    pub fn message_sources(&self) -> &[String] {
        &self.sources
    }

    /// None means no match; Some(message) is a match even if it preserves the English.
    pub fn template(&self, message: &str, values: &dyn Fn(&MessageMatch<'_>, &str, &str) -> Option<String>) -> Option<String> {
        // The pinned matcher ignores templates above 2000 bytes. The extra probe suffix needs
        // room within that limit; at the boundary, accept only unchanged quote counts.
        if message.len() > 2_000 {
            return None;
        }
        if message.len() + MARKER.len_utf8() + 1 > 2_000 {
            let selected = Cell::new(None);
            self.i18n.message_with(self.locale, message, &|matched, _, value| {
                selected.set(Some(external_ambiguous(message, matched.captures) || ambiguous(matched.english, matched.captures)));
                Some(value.to_owned())
            });
            if let Some(is_ambiguous) = selected.get() {
                return (!is_ambiguous).then(|| self.i18n.message_with(self.locale, message, values));
            }
            let sources = self.selected_sources(message)?;
            let same_quote_counts = |form: &str| {
                !quote_in_braces(form)
                    && ['`', '\'', '"', '“', '”'].into_iter().all(|quote| form.matches(quote).count() == message.matches(quote).count())
            };
            if !sources.iter().all(|form| same_quote_counts(form)) {
                return None;
            }
            return Some(self.i18n.message_with(self.locale, message, values));
        }
        // The extra unquoted capture makes the pinned hook reveal the selected English form and
        // every capture, including quoted values for which it normally skips the hook.
        let selected = Cell::new(None);
        let probe_message = format!("{message}{MARKER}x");
        self.probe.as_ref()?.message_with(self.locale, &probe_message, &|matched, key, value| {
            if key == self.probe_name {
                selected.set(Some(external_ambiguous(&probe_message, matched.captures) || ambiguous(matched.english, matched.captures)));
            }
            Some(value.to_owned())
        });
        if selected.get()? {
            return None;
        }
        Some(self.i18n.message_with(self.locale, message, values))
    }

    fn selected_sources(&self, message: &str) -> Option<&[String]> {
        let marked = self.marked.as_ref()?.message_with(self.locale, message, &|_, _, value| Some(value.to_owned()));
        let tagged = marked.strip_prefix(MARKER)?;
        let (index, _) = tagged.split_once(MARKER)?;
        let &(start, end) = self.marked_sources.get(index.parse::<usize>().ok()?)?;
        self.message_sources().get(start..end)
    }
}

fn probe_messages(rows: &str, probe_name: &str, sources: &mut Vec<String>, marked_sources: &mut Vec<(usize, usize)>) -> (String, String) {
    use std::fmt::Write as _;

    let mut probe = String::new();
    let mut marked = String::new();
    for row in rows.strip_prefix('\u{feff}').unwrap_or(rows).lines() {
        let Some((context, rest)) = row.split_once('\t') else { continue };
        let Some((source, translation)) = rest.split_once('\t') else { continue };
        if context.is_empty() && !source.contains('{') {
            sources.push(unescape_tsv(source).unwrap_or_else(|| source.to_owned()));
        }
        let source_start = sources.len();
        let forms: Vec<_> = match context {
            "@msg" => {
                sources.push(unescape_tsv(source).unwrap_or_else(|| source.to_owned()));
                vec![translation]
            }
            "@msgplural" => {
                sources.extend(source.split('|').map(|form| unescape_tsv(form).unwrap_or_else(|| form.to_owned())));
                translation.split('|').collect()
            }
            _ => continue,
        };
        if forms.iter().any(|form| form.is_empty()) {
            continue;
        }
        let index = marked_sources.len();
        marked_sources.push((source_start, sources.len()));
        let _ = write!(marked, "{context}\t{source}\t");
        for (i, form) in forms.iter().enumerate() {
            if i != 0 {
                marked.push('|');
            }
            let _ = write!(marked, "{MARKER}{index}{MARKER}{form}");
        }
        marked.push('\n');
        let suffix = format!("{MARKER}{{{probe_name}}}");
        // The pinned matcher still chooses the row and its English plural form.
        let _ = write!(probe, "{context}\t");
        if context == "@msgplural" {
            let _ = write!(probe, "{}\t", source.split('|').map(|form| format!("{form}{suffix}")).collect::<Vec<_>>().join("|"));
        } else {
            let _ = write!(probe, "{source}{suffix}\t");
        }
        let mut forms = forms.into_iter();
        if let Some(first) = forms.next() {
            let _ = write!(probe, "{first}{suffix}");
        }
        for form in forms {
            let _ = write!(probe, "|{form}{suffix}");
        }
        probe.push('\n');
    }
    (probe, marked)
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

fn external_ambiguous(message: &str, captures: &[(&str, &str)]) -> bool {
    captures.iter().any(|(_, value)| {
        if value.is_empty() {
            return false;
        }
        // A captured value comes from this message. Invalid spans cannot establish a safe match.
        let Some(at) = (value.as_ptr() as usize).checked_sub(message.as_ptr() as usize) else { return true };
        let Some(end) = at.checked_add(value.len()) else { return true };
        let (Some(before), Some(after)) = (message.get(..at), message.get(end..)) else { return true };
        [('`', '`'), ('\'', '\''), ('"', '"'), ('“', '”')]
            .into_iter()
            .any(|(open, close)| before.ends_with(open) && after.starts_with(close) && (value.contains(open) || value.contains(close)))
    })
}

fn quote_in_braces(source: &str) -> bool {
    // At the length limit the hook can be unavailable. A quoted placeholder name could offset
    // a quote inside a captured value, so quote counts alone cannot establish safety.
    let mut rest = source;
    while let Some((_, after)) = rest.split_once('{') {
        let Some((inside, tail)) = after.split_once('}') else { break };
        if inside.contains(['`', '\'', '"', '“', '”']) {
            return true;
        }
        rest = tail;
    }
    false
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projected_catalogs_keep_valid_external_rows_registered() {
        let rows = "@msg\tinvalid `{cell_1}` for `{key_2}`\tClé `{key_2}`, cellule `{cell_1}`\n@msgplural\tseen `{x}`|saw `{x}`\tVu `{x}`|Repéré `{x}`\n@msg\tliteral {__gridcraft_probe} done\tLittéral {__gridcraft_probe} fini\n";
        let catalog = MessageCatalog::new("fr", "", rows).unwrap();
        assert!(catalog.i18n.check_all().is_empty(), "{:?}", catalog.i18n.check_all());
        let probe = catalog.probe.as_ref().unwrap();
        assert!(probe.check_all().is_empty(), "{:?}", probe.check_all());
        let marked = catalog.marked.as_ref().unwrap();
        assert!(marked.check_all().is_empty(), "{:?}", marked.check_all());
        assert!(catalog.i18n.get(catalog.locale, "@msg", "invalid `{cell_1}` for `{key_2}`").is_some());
        assert_ne!(catalog.probe_name, "__gridcraft_probe");
        assert_eq!(catalog.template("literal test done", &|_, _, value| Some(value.to_owned())).as_deref(), Some("Littéral test fini"));
    }
}

#[cfg(test)]
mod contract_tests {
    use super::*;

    fn catalog(rows: &str) -> MessageCatalog {
        let catalog = MessageCatalog::new("fr", "", rows).unwrap();
        assert!(catalog.i18n.check_all().is_empty(), "{:?}", catalog.i18n.check_all());
        catalog
    }

    #[test]
    fn captures_preserve_unicode_markers_braces_backslashes_and_repetition() {
        let catalog = catalog(
            "@msg\tvalue {data}\tTranslated {data}\n@msg\tpair {data} and {data}\tRepeated {data} and {data}\n@msg\tsize '{data}'\tSize translated '{data}'\n",
        );
        for value in ["abc", "Привет 日本語", "a|b||c", "{other}\\path", "`user`", "a and b", "\u{e000}0\u{e000}", "\u{e000}{__gridcraft_probe}"]
        {
            let message = format!("value {value}");
            assert_eq!(catalog.template(&message, &|_, _, v| Some(v.to_owned())), Some(format!("Translated {value}")));
        }
        assert_eq!(catalog.template("pair a and a", &|_, _, v| Some(v.to_owned())).as_deref(), Some("Repeated a and a"));
        assert_eq!(catalog.template("pair a and b", &|_, _, v| Some(v.to_owned())), None);
        assert_eq!(catalog.template("size ''", &|_, _, v| Some(v.to_owned())).as_deref(), Some("Size translated ''"));
        assert_eq!(catalog.template("size 'a'b'", &|_, _, v| Some(v.to_owned())), None);
    }

    #[test]
    fn pinned_message_byte_boundary_keeps_exact_channel_available() {
        let template = catalog("@msg\tvalue {data}\tTranslated {data}\n");
        for size in [1996, 1997, 1999, 2000, 2001] {
            let value = "x".repeat(size - "value ".len());
            let message = format!("value {value}");
            let shown = template.template(&message, &|_, _, v| Some(v.to_owned()));
            if size <= 2000 {
                assert_eq!(shown, Some(format!("Translated {value}")));
            } else {
                assert_eq!(shown, None);
            }
        }
        let exact = "x".repeat(2001);
        let catalog = catalog(&format!("@msg\t{exact}\tExact translation\n"));
        assert_eq!(catalog.exact(&exact).as_deref(), Some("Exact translation"));
    }
    #[test]
    fn quoted_boundary_and_placeholder_names_do_not_hide_capture_ambiguity() {
        let safe = catalog("@msg\tsize '{data}'\tSize translated '{data}'\n");
        for size in [1996, 1997, 1999, 2000, 2001] {
            let data = "x".repeat(size - "size ''".len());
            let message = format!("size '{data}'");
            assert_eq!(safe.template(&message, &|_, _, value| Some(value.to_owned())), (size <= 2000).then(|| format!("Size translated '{data}'")));
            let ambiguous = format!("size '{}\'x'", "x".repeat(size - "size ''x'".len()));
            assert_eq!(ambiguous.len(), size);
            assert_eq!(safe.template(&ambiguous, &|_, _, value| Some(value.to_owned())), None);
        }
        let tricky = catalog("@msg\tsize '{a'b}'\tSize translated '{a'b}'\n");
        assert_eq!(tricky.template("size 'value'", &|_, _, value| Some(value.to_owned())).as_deref(), Some("Size translated 'value'"));
        let boundary = format!("size '{}'", "x".repeat(2000 - "size ''".len()));
        assert_eq!(tricky.template(&boundary, &|_, _, value| Some(value.to_owned())), None);
        let collision =
            catalog("@msg\tvalue {__gridcraft_probe} and {__gridcraft_probe_}\tTranslated {__gridcraft_probe} and {__gridcraft_probe_}\n");
        assert_eq!(
            collision.template("value \u{e000}0\u{e000} and {__gridcraft_probe}", &|_, _, value| Some(value.to_owned())).as_deref(),
            Some("Translated \u{e000}0\u{e000} and {__gridcraft_probe}")
        );
    }

    fn lookup(rows: &[(&str, &str, &str)], message: &str) -> Option<String> {
        let [(code, common, app)] = rows else { panic!("one locale expected") };
        let catalog = MessageCatalog::new(code, common, app).unwrap();
        assert!(catalog.i18n.check_all().is_empty());
        catalog.exact(message).or_else(|| catalog.template(message, &|_, _, value| Some(value.to_owned())))
    }

    #[test]
    fn external_capture_guard_follows_quoted_and_literal_brace_grammar() {
        for (row, source, safe, safe_translation, ambiguous) in [
            (
                "@msg\tinvalid '{cell_1}' for '{key_2}'\tClé '{key_2}', cellule '{cell_1}'\n",
                "invalid '{cell_1}' for '{key_2}'",
                "invalid 'x' for 'destination'",
                "Clé 'destination', cellule 'x'",
                "invalid 'x' for 'y' for 'destination'",
            ),
            (
                "@msg\tinvalid \"{cell_1}\" for \"{key_2}\"\tClé \"{key_2}\", cellule \"{cell_1}\"\n",
                "invalid \"{cell_1}\" for \"{key_2}\"",
                "invalid \"x\" for \"destination\"",
                "Clé \"destination\", cellule \"x\"",
                "invalid \"x\" for \"y\" for \"destination\"",
            ),
            (
                "@msg\t{{log}} invalid `{cell_1}` for `{key_2}`\t{{log}} clé `{key_2}`, cellule `{cell_1}`\n",
                "{{log}} invalid `{cell_1}` for `{key_2}`",
                "{log} invalid `x` for `destination`",
                "{log} clé `destination`, cellule `x`",
                "{log} invalid `x` for `y` for `destination`",
            ),
            (
                "@msg\tinvalid “{cell_1}” for “{key_2}”\tClé “{key_2}”, cellule “{cell_1}”\n",
                "invalid “{cell_1}” for “{key_2}”",
                "invalid “x” for “destination”",
                "Clé “destination”, cellule “x”",
                "invalid “x” for “y” for “destination”",
            ),
        ] {
            let rows = [("fr", "", row)];
            let (i18n, problems) = I18n::from_owned([("fr".to_owned(), String::new(), row.to_owned())], &["fr"]);
            assert!(problems.is_empty(), "{problems:?}");
            assert!(i18n.check_all().is_empty(), "{:?}", i18n.check_all());
            assert!(i18n.get(i18n.from_code("fr").unwrap(), "@msg", source).is_some());
            assert_eq!(lookup(&rows, safe).as_deref(), Some(safe_translation));
            assert_eq!(lookup(&rows, ambiguous), None);
        }
    }

    #[test]
    fn external_capture_probe_handles_repeated_names_and_empty_quotes() {
        let rows: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tseen `{x_1}` then `{x_1}`\tVu `{x_1}` puis `{x_1}`\n@msg\tempty `{name_2}` allowed\tVide `{name_2}` admis\n")];
        let (i18n, problems) = I18n::new(rows, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "{:?}", i18n.check_all());
        assert!(i18n.get(i18n.from_code("fr").unwrap(), "@msg", "seen `{x_1}` then `{x_1}`").is_some());
        assert_eq!(lookup(rows, "seen `x` then `x`").as_deref(), Some("Vu `x` puis `x`"));
        assert_eq!(lookup(rows, "seen `x` then `y`"), None);
        assert_eq!(i18n.message(i18n.from_code("fr").unwrap(), "empty `` allowed"), "Vide `` admis");
        assert_eq!(lookup(rows, "empty `` allowed").as_deref(), Some("Vide `` admis"));
    }

    #[test]
    fn plural_source_forms_reject_ambiguous_split() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msgplural\tinvalid cell reference `{cell}` for `{key}`|invalid cell references `{cell}` for `{key}`\tSingulier `{key}` puis `{cell}`|Pluriel `{key}` puis `{cell}`\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "{:?}", i18n.check_all());
        assert_eq!(lookup(CATALOGS, "invalid cell references `x` for `destination`").as_deref(), Some("Pluriel `destination` puis `x`"));
        assert_eq!(lookup(CATALOGS, "invalid cell reference `x` for `y` for `destination`"), None);
        assert_eq!(lookup(CATALOGS, "invalid cell references `x` for `y` for `destination`"), None);
    }

    #[test]
    fn quoted_digit_named_captures_reject_ambiguous_split() {
        static CATALOGS: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tinvalid cell reference `{cell_1}` for `{key_2}`\tClé `{key_2}`, cellule `{cell_1}`\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "{:?}", i18n.check_all());
        assert_eq!(
            i18n.get(i18n.from_code("fr").unwrap(), "@msg", "invalid cell reference `{cell_1}` for `{key_2}`"),
            Some("Clé `{key_2}`, cellule `{cell_1}`")
        );
        assert_eq!(lookup(CATALOGS, "invalid cell reference `x` for `destination`").as_deref(), Some("Clé `destination`, cellule `x`"));
        assert_eq!(lookup(CATALOGS, "invalid cell reference `x` for `y` for `destination`"), None);
    }

    #[test]
    fn generated_external_placeholder_names_follow_the_pinned_matcher() {
        let mut seed = 0x9e37_79b9_u32;
        let alphabet = ['a', 'z', '1', '9', '_', '-', 'é'];
        for _ in 0..48 {
            let name: String = (0..5)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    alphabet[(seed as usize) % alphabet.len()]
                })
                .collect();
            let source = format!("invalid `{{{name}}}` for `{{key_2}}`");
            let row = format!("@msg\t{source}\tClé `{{key_2}}`, cellule `{{{name}}}`\n");
            let (i18n, problems) = I18n::from_owned([("fr".to_owned(), String::new(), row.clone())], &["fr"]);
            assert!(problems.is_empty(), "{problems:?}");
            assert!(i18n.check_all().is_empty(), "{name:?}: {:?}", i18n.check_all());
            let locale = i18n.from_code("fr").unwrap();
            assert!(i18n.get(locale, "@msg", &source).is_some());
            let catalog = MessageCatalog::new("fr", "", &row).unwrap();
            assert_eq!(
                catalog.template("invalid `x` for `destination`", &|_, _, value| Some(value.to_owned())).as_deref(),
                Some("Clé `destination`, cellule `x`"),
                "{name:?}"
            );
            assert_eq!(catalog.template("invalid `x` for `y` for `destination`", &|_, _, value| Some(value.to_owned())), None, "{name:?}");
        }
    }
}
