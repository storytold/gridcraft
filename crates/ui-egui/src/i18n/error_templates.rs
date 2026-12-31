//! Shared dynamic UI error messages, translated by any language catalog. Captured workbook data is not translated or reinterpreted as a template.

#[cfg(test)]
use super::fallback::TEMPLATES;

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
    format_message_with_lookup(message, language, |source| language.translation(source).map(str::to_owned), translate_token)
}

fn format_message_with_lookup(
    message: &str,
    language: super::Language,
    translate: impl Fn(&str) -> Option<String>,
    translate_token: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    super::fallback::format_error(message, translate, |name, value, captures| present_capture(language, &translate_token, name, value, captures))
}

fn present_capture(
    language: super::Language,
    translate_token: &impl Fn(&str) -> Option<String>,
    name: &str,
    value: &str,
    captures: &[(&str, &str)],
) -> Option<String> {
    let locale = language.formula_locale();
    Some(match name {
        "token" | "expected" | "actual" => {
            translate_token(value).or_else(|| language.literal_translation(value).map(str::to_owned)).unwrap_or_else(|| value.to_owned())
        }
        "function" => locale.function_name(value).to_string(),
        "signature" => {
            let function = captures.iter().find(|(key, _)| *key == "function")?.1;
            crate::formula_locale::signature(function, locale, language).unwrap_or_else(|| value.to_owned())
        }
        _ => value.to_owned(),
    })
}

#[cfg(test)]
fn fill(
    message: &str,
    source: &str,
    translated: &str,
    language: super::Language,
    translate_token: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    super::fallback::fill(message, source, translated, &|name, value, captures| present_capture(language, &translate_token, name, value, captures))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_plain_formatter_intersections_follow_runtime_order() {
        let cases = super::super::fallback_cases::CASES;
        for (candidate, _, translated) in cases {
            for (key, message, _) in cases
                .iter()
                .copied()
                .chain([("unexpected end of formula", "unexpected end of formula", ""), ("unsupported diagnostic", "unsupported diagnostic", "")])
            {
                let expected = super::super::fallback_cases::covers(candidate, key).then(|| format!("HI {message}"));
                let shown = format_message_with_lookup(
                    message,
                    super::super::Language::Hi,
                    |key| (key == *candidate).then(|| (*translated).to_owned()),
                    |value| Some(value.to_owned()),
                );
                assert_eq!(shown, expected, "row={candidate}, input={message}");
            }
        }
        let lookup = |key: &str| match key {
            "unexpected character `{character}`" => Some(key.to_owned()),
            "unexpected {token}" => Some("HI {token}".to_owned()),
            _ => None,
        };
        assert_eq!(
            format_message_with_lookup("unexpected character `~`", super::super::Language::Hi, lookup, |value| Some(value.to_owned())).as_deref(),
            Some("unexpected character `~`")
        );
    }

    #[test]
    fn real_parser_errors_use_generic_plain_formatter() {
        for (input, message, expected) in
            [("=1+", "unexpected end of formula", "HI end of formula"), ("=~", "unexpected character `~`", "HI character `~`")]
        {
            let actual = gridcraft_engine::formula::parse(input).unwrap_err().to_string();
            assert_eq!(actual, message);
            let shown = format_message_with_lookup(
                &actual,
                super::super::Language::Hi,
                |key| (key == "unexpected {token}").then(|| "HI {token}".to_owned()),
                |raw| Some(raw.to_owned()),
            );
            assert_eq!(shown.as_deref(), Some(expected));
        }
    }

    /// Checks captured parameters remain literal and partial or unknown messages are not translated.
    #[test]
    fn parameters_are_literal_and_messages_are_anchored() {
        assert_eq!(format_message("bad number `abc`", super::super::Language::En), None);
        assert_eq!(
            fill("bad number `abc`", "bad number `{number}`", "Invalid number: {number}", super::super::Language::En, |_| None),
            Some("Invalid number: abc".into())
        );
        assert_eq!(fill("prefix: bad number `abc`", "bad number `{number}`", "Invalid number: {number}", super::super::Language::En, |_| None), None);
        assert_eq!(fill("bad number `abc` suffix", "bad number `{number}`", "Invalid number: {number}", super::super::Language::En, |_| None), None);
        assert_eq!(fill("bad number `a`b`", "bad number `{number}`", "Invalid number: {number}", super::super::Language::En, |_| None), None);
        assert_eq!(format_message("Printer Office: permission denied", super::super::Language::En), None);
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
    fn shared_formula_detail_can_translate_without_a_wrapper_row() {
        let catalogs: &craft_i18n::Embedded = &[("ru", "", "@msg\tunexpected {token}\tНеожиданный элемент: {token}\n")];
        let (i18n, problems) = craft_i18n::I18n::new(catalogs, &["ru"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        let message = "There's a problem with this formula: unexpected end of formula";
        let result = crate::i18n::Language::Ru.tr_error_with(
            message,
            |detail| crate::i18n::shared::message_in(catalogs, crate::i18n::Language::Ru, detail),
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
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        let message = "There's a problem with this formula: unexpected end of formula";
        let translated = crate::i18n::Language::Ru.tr_error_with(
            message,
            |message| crate::i18n::shared::message_in(CATALOGS, crate::i18n::Language::Ru, message),
            |key| crate::i18n::shared::exact_translation_in(&i18n, crate::i18n::Language::Ru, key),
        );
        assert_eq!(translated, "There's a problem with this formula: Неожиданный элемент: конец формулы");
        let message = "There's a problem with this formula: expected number, found end of formula";
        let translated = crate::i18n::Language::Ru.tr_error_with(
            message,
            |message| crate::i18n::shared::message_in(CATALOGS, crate::i18n::Language::Ru, message),
            |key| crate::i18n::shared::exact_translation_in(&i18n, crate::i18n::Language::Ru, key),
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
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        for (detail, expected) in
            [("unexpected end of formula", "Неожиданный элемент: end of formula"), ("Double superscript", "Два верхних индекса")]
        {
            let message = format!("There's a problem with this formula: {detail}");
            assert_eq!(
                crate::i18n::Language::Ru.tr_error_with(
                    &message,
                    |detail| crate::i18n::shared::message_in(CATALOGS, crate::i18n::Language::Ru, detail),
                    |key| crate::i18n::shared::exact_translation_in(&i18n, crate::i18n::Language::Ru, key)
                ),
                format!("Ошибка внешнего каталога {expected}")
            );
        }
        crate::i18n::set_test_catalog(&[]);
    }

    #[test]
    fn external_catalog_translates_expected_and_actual_captures() {
        crate::i18n::set_test_catalog(&[("expected {expected}, found {actual}", "Ожидалось {expected}, найдено {actual}")]);
        static CATALOGS: &craft_i18n::Embedded = &[("ru", "", "\tnumber\tчисло\n\tend of formula\tконец формулы\n")];
        let (i18n, problems) = craft_i18n::I18n::new(CATALOGS, &["ru"]);
        assert!(problems.is_empty(), "{problems:?}");
        let message = "There's a problem with this formula: expected number, found end of formula";
        let translated = crate::i18n::Language::Ru.tr_error_with(
            message,
            |detail| crate::i18n::shared::message_in(CATALOGS, crate::i18n::Language::Ru, detail),
            |key| crate::i18n::shared::exact_translation_in(&i18n, crate::i18n::Language::Ru, key),
        );
        assert_eq!(translated, "There's a problem with this formula: Ожидалось число, найдено конец формулы");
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
                    |detail| crate::i18n::shared::message_in(CATALOGS, crate::i18n::Language::Ru, detail),
                    |key| crate::i18n::shared::exact_translation_in(&i18n, crate::i18n::Language::Ru, key)
                ),
                format!("Ошибка внешнего каталога {expected}")
            );
        }
        crate::i18n::set_test_catalog(&[]);
    }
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
}
