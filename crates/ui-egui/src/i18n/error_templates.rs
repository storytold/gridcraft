//! Shared dynamic UI error messages, translated by any language catalog. Captured workbook data is not translated or reinterpreted as a template.

pub(super) const TEMPLATES: &[&str] = &[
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
];

/// Matches an entire known message. Unknown messages remain untouched by the caller.
#[cfg(test)]
pub(super) fn format_message(message: &str, language: super::Language) -> Option<String> {
    format_message_with(message, language, |value| language.translation(value).map(str::to_owned))
}

/// Matches a legacy template while allowing its captures to use the external catalog too.
pub(super) fn format_message_with(
    message: &str,
    language: super::Language,
    translate_token: impl Fn(&str) -> Option<String> + Copy,
) -> Option<String> {
    if let Some(detail) = message.strip_prefix("There's a problem with this formula: ") {
        let detail = language.translation(detail).map(str::to_owned).or_else(|| translate_template(detail, language, translate_token))?;
        let prefix = language.translation("There's a problem with this formula:").unwrap_or("There's a problem with this formula:");
        return Some(format!("{prefix} {detail}"));
    }
    translate_template(message, language, translate_token)
}

/// Tries translated templates in order and returns the first whole-message match.
fn translate_template(message: &str, language: super::Language, translate_token: impl Fn(&str) -> Option<String> + Copy) -> Option<String> {
    TEMPLATES.iter().find_map(|source| fill(message, source, language.translation(source)?, language, translate_token))
}

/// Resolves named slots once so braces inside a filename or sheet name stay literal.
fn fill(
    message: &str,
    source: &str,
    translated: &str,
    language: super::Language,
    translate_token: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let values = super::unfill(source, message)?;
    if ambiguous(source, &values) {
        return None;
    }
    let locale = language.formula_locale();
    let mut rendered = Vec::with_capacity(values.len());
    for (name, value) in &values {
        let value = match *name {
            "token" | "expected" | "actual" => translate_token(value).unwrap_or_else(|| language.translation(value).unwrap_or(value).to_owned()),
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
    Some(super::fill(translated, &args))
}

pub(super) fn has_ambiguous_capture(message: &str, catalog: &super::messages::MessageCatalog) -> bool {
    TEMPLATES.iter().any(|source| {
        catalog.i18n.get(catalog.locale, "@msg", source).is_some() && super::unfill(source, message).is_some_and(|values| ambiguous(source, &values))
    })
}

fn ambiguous(source: &str, values: &[(&str, &str)]) -> bool {
    values.iter().any(|(name, value)| {
        let slot = format!("{{{name}}}");
        value.contains('`') && (source.contains(&format!("`{slot}")) || source.contains(&format!("{slot}`")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks captured parameters remain literal and partial or unknown messages are not translated.
    #[test]
    fn parameters_are_literal_and_messages_are_anchored() {
        crate::i18n::set_test_catalog(&[]);
        assert_eq!(format_message("bad number `abc`", super::super::Language::En), None);
        assert_eq!(
            fill("bad number `abc`", "bad number `{number}`", "Nombre incorrect : {number}", super::super::Language::Fr, |_| None),
            Some("Nombre incorrect : abc".into())
        );
        crate::i18n::set_test_catalog(&[("invalid cell reference `{cell}` for `{key}`", "Неверная ссылка на ячейку `{cell}` в параметре `{key}`")]);
        assert_eq!(
            format_message("invalid cell reference `Лист{key}` for `cell`", super::super::Language::Ru),
            Some("Неверная ссылка на ячейку `Лист{key}` в параметре `cell`".into())
        );
        assert_eq!(format_message("prefix: bad number `abc`", super::super::Language::Ru), None);
        assert_eq!(format_message("bad number `abc` suffix", super::super::Language::Ru), None);
        assert_eq!(format_message("Printer Office: permission denied", super::super::Language::Ru), None);
    }

    /// A captured value that repeats the template's own backticks cannot be told from the
    /// delimiter: the message stays English instead of showing the captures in the wrong places.
    #[test]
    fn a_value_that_repeats_the_template_backticks_leaves_the_message_english() {
        crate::i18n::set_test_catalog(&[(
            "`{cell}` for `{key}` names a sheet other than the one this command works on",
            "Ссылка `{cell}` в параметре `{key}` указывает на другой лист",
        )]);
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
        crate::i18n::set_test_catalog(&[
            ("invalid cell reference `{cell}` for `{key}`", "Неверная ссылка на ячейку `{cell}` в параметре `{key}`"),
            ("unexpected {token}", "Неожиданный элемент: {token}"),
        ]);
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
        crate::i18n::set_test_catalog(&[
            ("There's a problem with this formula:", "Ошибка в формуле:"),
            ("expected `,` or `)`, found {token}", "ожидались `,` или `)`, найдено {token}"),
        ]);
        let token = r#"Text("a|b")"#;
        let message = format!("There's a problem with this formula: expected `,` or `)`, found {token}");
        let localized = format_message(&message, super::super::Language::Ru).unwrap();
        assert!(localized.ends_with(token), "{localized}");
        assert_ne!(localized, message);
    }

    #[test]
    fn translated_formula_detail_keeps_english_prefix_when_untranslated() {
        crate::i18n::set_test_catalog(&[("expected `,` or `)`, found {token}", "ожидались `,` или `)`, найдено {token}")]);
        let message = "There's a problem with this formula: expected `,` or `)`, found CUSTOM_TOKEN_123";
        assert_eq!(
            format_message(message, super::super::Language::Ru),
            Some("There's a problem with this formula: ожидались `,` или `)`, найдено CUSTOM_TOKEN_123".into())
        );
        let unknown = "There's a problem with this formula: unknown detail";
        assert_eq!(format_message(unknown, super::super::Language::Ru), None);
        assert_eq!(super::super::Language::Ru.tr_error_with(unknown, |_| None, |_| None), unknown);
    }

    #[test]
    fn external_formula_detail_template_is_used_without_a_wrapper_row() {
        let catalogs: &craft_i18n::Embedded = &[("ru", "", "@msg\tunexpected {token}\tНеожиданный элемент: {token}\n")];
        let (_i18n, problems) = craft_i18n::I18n::new(catalogs, &["ru"]);
        assert!(problems.is_empty(), "{problems:?}");
        let message = "There's a problem with this formula: unexpected end of formula";
        let result = crate::i18n::Language::Ru.tr_error_with(
            message,
            |detail| crate::i18n::external::message_translation_in(catalogs, crate::i18n::Language::Ru, detail),
            |_| None,
        );
        assert_eq!(result, "There's a problem with this formula: Неожиданный элемент: end of formula");
    }

    #[test]
    fn legacy_formula_template_uses_external_translation_for_captured_token() {
        crate::i18n::set_test_catalog(&[
            ("unexpected {token}", "Неожиданный элемент: {token}"),
            ("expected {expected}, found {actual}", "Ожидалось {expected}, найдено {actual}"),
        ]);
        static CATALOGS: &craft_i18n::Embedded = &[("ru", "", "\tend of formula\tконец формулы\n\tnumber\tчисло\n")];
        let (i18n, problems) = craft_i18n::I18n::new(CATALOGS, &["ru"]);
        assert!(problems.is_empty(), "{problems:?}");
        let message = "There's a problem with this formula: unexpected end of formula";
        let translated = crate::i18n::Language::Ru.tr_error_with(
            message,
            |message| crate::i18n::external::message_translation_in(CATALOGS, crate::i18n::Language::Ru, message),
            |key| crate::i18n::external::exact_translation_in(&i18n, crate::i18n::Language::Ru, key),
        );
        assert_eq!(translated, "There's a problem with this formula: Неожиданный элемент: конец формулы");
        let message = "There's a problem with this formula: expected number, found end of formula";
        let translated = crate::i18n::Language::Ru.tr_error_with(
            message,
            |message| crate::i18n::external::message_translation_in(CATALOGS, crate::i18n::Language::Ru, message),
            |key| crate::i18n::external::exact_translation_in(&i18n, crate::i18n::Language::Ru, key),
        );
        assert_eq!(translated, "There's a problem with this formula: Ожидалось число, найдено конец формулы");
        crate::i18n::set_test_catalog(&[]);
    }

    #[test]
    fn external_formula_prefix_is_kept_with_a_legacy_detail() {
        crate::i18n::set_test_catalog(&[("unexpected {token}", "Неожиданный элемент: {token}"), ("Double superscript", "Два верхних индекса")]);
        static CATALOGS: &craft_i18n::Embedded = &[("ru", "", "\tThere's a problem with this formula:\tОшибка внешнего каталога\n")];
        let (i18n, problems) = craft_i18n::I18n::new(CATALOGS, &["ru"]);
        assert!(problems.is_empty(), "{problems:?}");
        for (detail, expected) in
            [("unexpected end of formula", "Неожиданный элемент: end of formula"), ("Double superscript", "Два верхних индекса")]
        {
            let message = format!("There's a problem with this formula: {detail}");
            assert_eq!(
                crate::i18n::Language::Ru.tr_error_with(
                    &message,
                    |detail| crate::i18n::external::message_translation_in(CATALOGS, crate::i18n::Language::Ru, detail),
                    |key| crate::i18n::external::exact_translation_in(&i18n, crate::i18n::Language::Ru, key)
                ),
                format!("Ошибка внешнего каталога {expected}")
            );
        }
        crate::i18n::set_test_catalog(&[]);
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

    /// Checks a real parser diagnostic is translated only at the UI boundary.
    #[test]
    fn a_real_parser_diagnostic_is_translated_at_the_ui_boundary() {
        crate::i18n::set_test_catalog(&[("unexpected end of formula", "Неожиданный конец формулы")]);
        let error = gridcraft_engine::formula::parse("=1+").unwrap_err().to_string();
        assert_eq!(error, "unexpected end of formula");
        assert_eq!(crate::i18n::Language::Ru.tr_error_with(&error, |_| None, |_| None), "Неожиданный конец формулы");
    }
}
