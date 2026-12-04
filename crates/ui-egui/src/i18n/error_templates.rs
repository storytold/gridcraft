//! Shared dynamic UI error messages, translated by any language catalog. Captured workbook data is not translated or reinterpreted as a template.

const TEMPLATES: &[&str] = &[
    "We couldn't find what you were looking for: {what}",
    "{function} has too few arguments. Use {signature}",
    "{function} has too many arguments. Use {signature}",
    "no sheet named `{sheet}`",
    "not a range: `{range}`",
    "missing `{parameter}`",
    "`{cell}` for `{key}` names a sheet other than the one this command works on",
    "unknown command `{command}`",
    "formula is longer than {limit} characters",
    "bad number `{number}`",
    "number too large `{number}`",
    "unexpected character `{character}`",
    "invalid cell reference `{cell}` for `{key}`",
    "expected `,` or `)`, found {token}",
    "expected a reference after the sheet name, found {token}",
    "expected a number in array, found {token}",
    "array constants may only contain constants, found {token}",
    "expected {expected}, found {actual}",
    "unexpected {token}",
    "There is no macro called '{name}'.",
    "There is no name or table called '{name}'.",
];

/// Matches an entire known message. Unknown messages remain untouched by the caller.
pub(super) fn format_message(message: &str, language: super::Language) -> Option<String> {
    if let Some(detail) = message.strip_prefix("There's a problem with this formula: ") {
        let detail = language.translation(detail).map(str::to_owned).or_else(|| translate_template(detail, language))?;
        return Some(format!("{} {detail}", language.translation("There's a problem with this formula:")?));
    }
    translate_template(message, language)
}

pub(super) fn format_macro_message(message: &str, language: super::Language) -> Option<String> {
    let rest = message.strip_prefix("Macro '")?;
    let (name, rest) = rest.split_once("' stopped")?;
    let rest = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(": "))?;
    let (detail, rollback) = split_rollback(rest)?;
    let detail = if let Some(step) = detail.strip_prefix("Step ") {
        let (step, text) = step.split_once(": ")?;
        language.tr_fill("Step {step}: {text}", &[("step", step), ("text", &language.tr_error(text))])
    } else {
        language.tr_error(detail)
    };
    let rollback = format_rollback(rollback, language)?;
    Some(language.tr_fill("Macro “{name}” stopped: {message}", &[("name", name), ("message", &format!("{detail} {rollback}"))]))
}

pub(super) fn split_rollback(message: &str) -> Option<(&str, &str)> {
    for marker in [" Nothing was changed.", " The workbook was put back; the file ", " The workbook was put back; the files "] {
        if let Some(at) = message.rfind(marker) {
            let rollback = message.get(at + 1..)?;
            if !message[..at].trim_end().is_empty() && format_rollback(rollback, super::Language::En).is_some() {
                return Some((message[..at].trim_end(), rollback));
            }
        }
    }
    None
}

pub(super) fn format_rollback(rollback: &str, language: super::Language) -> Option<String> {
    if rollback == "Nothing was changed." {
        return Some(language.tr(rollback).to_owned());
    }
    if let Some(file) = rollback.strip_prefix("The workbook was put back; the file ").and_then(|s| s.strip_suffix(" wrote stays.")) {
        return Some(language.tr_fill("The workbook was put back; the file {file} wrote stays.", &[("file", file)]));
    }
    if let Some(files) = rollback.strip_prefix("The workbook was put back; the files ").and_then(|s| s.strip_suffix(" wrote stay.")) {
        return Some(language.tr_fill("The workbook was put back; the files {files} wrote stay.", &[("files", files)]));
    }
    None
}

/// Tries translated templates in order and returns the first whole-message match.
fn translate_template(message: &str, language: super::Language) -> Option<String> {
    TEMPLATES.iter().find_map(|source| fill(message, source, language.translation(source)?, language))
}

/// Resolves named slots once so braces inside a filename or sheet name stay literal.
fn fill(message: &str, source: &str, translated: &str, language: super::Language) -> Option<String> {
    let mut rest = message;
    let mut pattern = source;
    let mut values = Vec::new();
    while let Some((prefix, slot)) = pattern.split_once('{') {
        rest = rest.strip_prefix(prefix)?;
        let (name, tail) = slot.split_once('}')?;
        let delimiter = tail.split('{').next()?;
        let end = if delimiter.is_empty() { rest.len() } else { rest.find(delimiter)? };
        let value = rest.get(..end)?;
        // A value that repeats the template's own backticks cannot be told from the delimiter:
        // "`a` for `b` for `key`" splits as (a, "b` for `key`"), and the message would show the
        // captures in the wrong places. Leave it English instead of mangling it.
        if value.contains('`') && (prefix.ends_with('`') || delimiter.starts_with('`')) {
            return None;
        }
        values.push((name, value));
        rest = rest.get(end..)?;
        pattern = tail;
    }
    if rest != pattern {
        return None;
    }
    let locale = language.formula_locale();
    let mut rendered = Vec::with_capacity(values.len());
    for (name, value) in &values {
        let value = match *name {
            "token" | "expected" | "actual" => language.translation(value).unwrap_or(value).to_string(),
            "function" => locale.function_name(value).to_string(),
            "signature" => {
                let function = values.iter().find(|(key, _)| *key == "function")?.1;
                crate::formula_locale::signature(function, locale, language).unwrap_or_else(|| value.to_string())
            }
            _ => value.to_string(),
        };
        rendered.push((*name, value));
    }
    let args: Vec<(&str, &str)> = rendered.iter().map(|(key, value)| (*key, value.as_str())).collect();
    Some(crate::i18n::fill(translated, &args))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks captured parameters remain literal and partial or unknown messages are not translated.
    #[test]
    fn parameters_are_literal_and_messages_are_anchored() {
        assert_eq!(format_message("bad number `abc`", super::super::Language::En), None);
        assert_eq!(
            fill("bad number `abc`", "bad number `{number}`", "Nombre incorrect : {number}", super::super::Language::Fr),
            Some("Nombre incorrect : abc".into())
        );
        assert_eq!(
            format_message("invalid cell reference `Лист{key}` for `cell`", super::super::Language::Ru),
            Some("Неверная ссылка на ячейку `Лист{key}` в параметре `cell`".into())
        );
        assert_eq!(format_message("prefix: bad number `abc`", super::super::Language::Ru), None);
        assert_eq!(format_message("bad number `abc` suffix", super::super::Language::Ru), None);
        assert_eq!(format_message("Printer Office: permission denied", super::super::Language::Ru), None);
        assert_eq!(
            format_message("We couldn't find what you were looking for: пп", super::super::Language::Ru),
            Some("Ничего не найдено по запросу: пп".into())
        );
    }

    /// A captured value that repeats the template's own backticks cannot be told from the
    /// delimiter: the message stays English instead of showing the captures in the wrong places.
    #[test]
    fn a_value_that_repeats_the_template_backticks_leaves_the_message_english() {
        let ru = super::super::Language::Ru;
        let ambiguous = "`a` for `b` for `key` names a sheet other than the one this command works on";
        assert_eq!(format_message(ambiguous, ru), None, "the split would be (a, b` for `key`)");
        // The same words inside a value without a backtick are matched whole and translated.
        let unambiguous = "`'a for b'!C1` for `key` names a sheet other than the one this command works on";
        assert_eq!(format_message(unambiguous, ru), Some("Ссылка `'a for b'!C1` в параметре `key` указывает на другой лист".into()));
    }

    /// Repeated braces in a captured value stay literal: each slot is resolved once.
    #[test]
    fn repeated_braces_in_a_captured_value_stay_literal() {
        let ru = super::super::Language::Ru;
        assert_eq!(
            format_message("invalid cell reference `A{a}{b}` for `cell`", ru),
            Some("Неверная ссылка на ячейку `A{a}{b}` в параметре `cell`".into())
        );
        assert_eq!(format_message("unexpected `{token}`", ru), Some("Неожиданный элемент: `{token}`".into()));
    }

    /// A parser token containing a pipe keeps the entire captured text during localization.
    #[test]
    fn parser_tokens_do_not_use_context_fallback() {
        let token = r#"Text("a|b")"#;
        let message = format!("There's a problem with this formula: expected `,` or `)`, found {token}");
        let localized = format_message(&message, super::super::Language::Ru).unwrap();
        assert!(localized.ends_with(token), "{localized}");
        assert_ne!(localized, message);
    }
}

#[cfg(test)]
mod contract_tests {
    use super::*;
    /// Checks every available template translation preserves the source set of named placeholders.
    #[test]
    fn translated_templates_preserve_slots_for_every_catalog() {
        let names = |text: &str| {
            let mut names: Vec<&str> = text.split('{').skip(1).filter_map(|s| s.split_once('}').map(|(name, _)| name)).collect();
            names.sort();
            names.into_iter().map(str::to_owned).collect::<Vec<_>>()
        };
        for language in crate::i18n::Language::ALL {
            for source in TEMPLATES {
                if let Some(translated) = language.translation(source) {
                    assert_eq!(names(source), names(translated), "{language:?}: {source}");
                }
            }
        }
    }

    /// A template without a translation shows the English text, so the reference language covers
    /// the whole shared set; `translated_templates_preserve_slots_for_every_catalog` skips the rest.
    #[test]
    fn russian_covers_every_shared_template() {
        for source in TEMPLATES {
            assert!(crate::i18n::Language::Ru.translation(source).is_some(), "missing Russian template: {source}");
        }
    }

    /// Checks real canonical parser errors are translated only at the UI boundary.
    #[test]
    fn actual_parser_diagnostics_are_translated_without_changing_the_parser() {
        for input in ["=1+", "=#UNKNOWN!", "=1e999", "=SUM(1;2)", "=SUM({1;})"] {
            let error = gridcraft_engine::formula::parse(input).unwrap_err().to_string();
            let translated = crate::i18n::Language::Ru.tr_error(&error);
            assert_ne!(translated, error, "{input}: {error}");
            if input == "=1+" {
                assert_eq!(translated, "Неожиданный конец формулы");
            }
        }
    }
}
