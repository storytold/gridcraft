use std::{collections::HashMap, sync::OnceLock};

use craft_i18n::{I18n, Lang, MessageMatch};

use super::{Language, messages::MessageCatalog};

include!(concat!(env!("OUT_DIR"), "/craft_i18n.rs"));

static REGISTRY: OnceLock<I18n> = OnceLock::new();
static MESSAGE_REGISTRIES: OnceLock<HashMap<String, MessageCatalog>> = OnceLock::new();

fn registry() -> &'static I18n {
    REGISTRY.get_or_init(|| {
        let offered = offered_locales(CRAFT_I18N);
        let (i18n, problems) = I18n::new(CRAFT_I18N, &offered);
        for problem in problems {
            log::warn!("craft-i18n: {problem}");
        }
        i18n
    })
}

fn offered_locales(catalogs: &'static craft_i18n::Embedded) -> Vec<&'static str> {
    let mut offered: Vec<_> = Language::ALL.iter().copied().map(catalog_code).collect();
    for language in Language::ALL {
        if let Some(parent) = regional_parent(catalog_code(language))
            && catalogs.iter().any(|(code, _, _)| code.eq_ignore_ascii_case(parent))
            && !offered.contains(&parent)
        {
            offered.push(parent);
        }
    }
    offered
}

fn catalog_code(language: Language) -> &'static str {
    match language {
        Language::PtBr => "pt-br",
        Language::Zh => "zh-hans",
        Language::Sr => "sr-latn",
        _ => language.code(),
    }
}

fn locale(i18n: &I18n, language: Language) -> Option<Lang> {
    let code = catalog_code(language);
    i18n.from_code(code).or_else(|| regional_parent(code).and_then(|parent| i18n.from_code(parent)))
}

fn regional_parent(code: &str) -> Option<&str> {
    let (parent, region) = code.rsplit_once('-')?;
    ((region.len() == 2 && region.bytes().all(|byte| byte.is_ascii_alphabetic()))
        || (region.len() == 3 && region.bytes().all(|byte| byte.is_ascii_digit())))
    .then_some(parent)
}

pub(super) fn translation(language: Language, key: &str) -> Option<String> {
    let i18n = registry();
    translation_in(i18n, language, key)
}

pub(super) fn translation_in(i18n: &I18n, language: Language, key: &str) -> Option<String> {
    lookup(i18n, locale(i18n, language)?, key)
}

pub(super) fn owned(language: Language, key: &str, fallback: impl FnOnce() -> String) -> String {
    owned_in(registry(), language, key, fallback)
}

fn owned_in(i18n: &I18n, language: Language, key: &str, fallback: impl FnOnce() -> String) -> String {
    translation_in(i18n, language, key).unwrap_or_else(fallback)
}

#[cfg(test)]
fn literal_translation(i18n: &I18n, language: Lang, key: &str) -> Option<String> {
    i18n.get(language, "", key).map(str::to_owned)
}

pub(super) fn exact_translation(language: Language, key: &str) -> Option<String> {
    let registries = message_registries();
    let locales: Vec<_> = message_catalog_chain(language).into_iter().filter_map(|code| registries.get(&code)).collect();
    exact_translation_chain(&locales, key)
}

#[cfg(test)]
pub(super) fn exact_translation_in(i18n: &I18n, language: Language, key: &str) -> Option<String> {
    let locale = locale(i18n, language)?;
    literal_translation(i18n, locale, key).or_else(|| i18n.message_exact(locale, key))
}

fn lookup(i18n: &I18n, language: Lang, key: &str) -> Option<String> {
    let (context, source) = key.rsplit_once('|').unwrap_or(("", key));
    let translation = i18n.tc(language, context, source);
    if translation != source || i18n.get(language, context, source).is_some() || i18n.get(language, "", source).is_some() {
        Some(translation.to_owned())
    } else {
        None
    }
}

pub(super) fn message_translation(language: Language, message: &str) -> Option<String> {
    let registries = message_registries();
    let locales: Vec<_> = message_catalog_chain(language).into_iter().filter_map(|code| registries.get(&code)).collect();
    message_translation_chain(locales, language, message)
}

fn message_registries() -> &'static HashMap<String, MessageCatalog> {
    MESSAGE_REGISTRIES.get_or_init(|| load_message_catalogs(CRAFT_I18N))
}

fn load_message_catalogs(rows: &craft_i18n::Embedded) -> HashMap<String, MessageCatalog> {
    rows.iter()
        .filter_map(|(code, common, app)| match MessageCatalog::new(code, common, app) {
            Ok(catalog) => Some((code.to_ascii_lowercase(), catalog)),
            Err(error) => {
                log::warn!("craft-i18n: {error}");
                None
            }
        })
        .collect()
}

#[cfg(test)]
pub(super) fn message_in(rows: &craft_i18n::Embedded, language: Language, message: &str) -> String {
    message_translation_in(rows, language, message).unwrap_or_else(|| message.to_owned())
}

#[cfg(test)]
pub(super) fn message_translation_in(rows: &craft_i18n::Embedded, language: Language, message: &str) -> Option<String> {
    let registries = load_message_catalogs(rows);
    let locales: Vec<_> =
        std::iter::once(catalog_code(language)).chain(regional_parent(catalog_code(language))).filter_map(|code| registries.get(code)).collect();
    message_translation_chain(locales, language, message)
}

fn message_translation_in_locale(catalog: &MessageCatalog, language: Language, message: &str, capture_locales: &[&MessageCatalog]) -> Option<String> {
    if let Some(translation) = catalog.exact(message) {
        return Some(translation);
    }
    catalog.template(message, &|matched, key, value| captured(capture_locales, language, matched, key, value))
}

fn message_catalog_chain(language: Language) -> Vec<String> {
    let code = catalog_code(language);
    let mut chain = vec![code.to_owned()];
    if let Some((parent, region)) = code.rsplit_once('-')
        && ((region.len() == 2 && region.bytes().all(|byte| byte.is_ascii_alphabetic()))
            || (region.len() == 3 && region.bytes().all(|byte| byte.is_ascii_digit())))
        && CRAFT_I18N.iter().any(|catalog| catalog.0.eq_ignore_ascii_case(parent))
    {
        chain.push(parent.to_owned());
    }
    chain
}

fn message_translation_chain<'a>(locales: impl IntoIterator<Item = &'a MessageCatalog>, language: Language, message: &str) -> Option<String> {
    let locales: Vec<_> = locales.into_iter().collect();
    locales.iter().find_map(|catalog| message_translation_in_locale(catalog, language, message, &locales))
}

fn exact_translation_chain(locales: &[&MessageCatalog], key: &str) -> Option<String> {
    locales.iter().find_map(|catalog| catalog.exact(key))
}

fn captured(locales: &[&MessageCatalog], language: Language, matched: &MessageMatch<'_>, key: &str, value: &str) -> Option<String> {
    Some(match key {
        "function" => language.formula_locale().function_name(value).to_owned(),
        "signature" => {
            let function = matched.captures.iter().find(|(name, _)| *name == "function")?.1;
            crate::formula_locale::signature(function, language.formula_locale(), language).unwrap_or_else(|| value.to_owned())
        }
        "token" | "expected" | "actual" => {
            exact_translation_chain(locales, value).or_else(|| language.translation(value).map(str::to_owned)).unwrap_or_else(|| value.to_owned())
        }
        _ => value.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "\tOpen\tOuvrir\nmenu\tOpen\tOuvrir menu\n@msg\tBad {name}\tMauvais {name}\n")];

    #[test]
    fn contextual_lookup_uses_the_craft_catalog_then_plain_fallback() {
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        let language = i18n.from_code("fr");
        assert_eq!(language.and_then(|lang| lookup(&i18n, lang, "menu|Open")), Some("Ouvrir menu".into()));
        assert_eq!(language.and_then(|lang| lookup(&i18n, lang, "other|Open")), Some("Ouvrir".into()));
        assert_eq!(language.and_then(|lang| lookup(&i18n, lang, "Missing")), None);
    }

    #[test]
    fn exact_lookup_includes_plain_diagnostic_rows() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "\tSelect a chart first.\tSélectionnez un graphique.\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        assert_eq!(exact_translation_in(&i18n, Language::Fr, "Select a chart first."), Some("Sélectionnez un graphique.".into()));
    }

    #[test]
    fn multi_pipe_context_uses_the_final_separator() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "format|number\tdecimal\tDécimal\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        assert_eq!(translation_in(&i18n, Language::Fr, "format|number|decimal"), Some("Décimal".into()));
    }

    #[test]
    fn literal_lookup_preserves_pipes_in_captured_text() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "\tText(\"a|b\")\tTexte\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        let language = i18n.from_code("fr").unwrap();
        assert_eq!(literal_translation(&i18n, language, "Text(\"a|b\")"), Some("Texte".into()));
        assert_eq!(literal_translation(&i18n, language, "Text(\"missing|value\")"), None);
    }

    #[test]
    fn legacy_language_codes_resolve_to_their_catalog_locales() {
        static CATALOGS: &craft_i18n::Embedded = &[
            ("pt-br", "", "\tQuick Analysis (Ctrl+Q)\tAnálise rápida (Ctrl+Q)\n"),
            ("zh-hans", "", "\tQuick Analysis (Ctrl+Q)\t快速分析 (Ctrl+Q)\n"),
            ("sr-latn", "", "\tQuick Analysis (Ctrl+Q)\tBrza analiza (Ctrl+Q)\n"),
        ];
        let offered: Vec<_> = Language::ALL.iter().copied().map(catalog_code).collect();
        let (i18n, problems) = I18n::new(CATALOGS, &offered);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        for (language, expected) in
            [(Language::PtBr, "Análise rápida (Ctrl+Q)"), (Language::Zh, "快速分析 (Ctrl+Q)"), (Language::Sr, "Brza analiza (Ctrl+Q)")]
        {
            assert_eq!(locale(&i18n, language), i18n.from_code(catalog_code(language)));
            let translated = locale(&i18n, language).and_then(|locale| lookup(&i18n, locale, "Quick Analysis (Ctrl+Q)"));
            assert_eq!(translated.as_deref(), Some(expected));
        }
    }

    #[test]
    fn registered_gridcraft_catalog_is_visible_through_the_language_api() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "\tQuick Analysis (Ctrl+Q)\tOuverture rapide\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        let translated = owned_in(&i18n, Language::Fr, "Quick Analysis (Ctrl+Q)", || "Quick Analysis (Ctrl+Q)".into());
        assert_eq!(translated, "Ouverture rapide");
    }

    #[test]
    fn external_message_runtime_preserves_captured_pipe_values() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "Text(\"a\tb\")\tbad contextual split\n\tSelect a chart first.\tSélectionnez un graphique d'abord.\n@msg\texpected {expected}, found {actual}\tattendu {expected}, obtenu {actual}\n@msg\tunexpected {token}\tInattendu : {token}\n",
        )];
        let (_i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(_i18n.check_all().is_empty(), "invalid fixture: {:?}", _i18n.check_all());
        let message = r#"unexpected Text("a|b")"#;
        assert_eq!(message_in(CATALOGS, Language::Fr, message), r#"Inattendu : Text("a|b")"#);
        let message = "expected {token}`a|b`, found Text(\"c|d\")";
        assert_eq!(message_in(CATALOGS, Language::Fr, message), "attendu {token}`a|b`, obtenu Text(\"c|d\")");
    }

    #[test]
    fn external_identity_row_for_quoted_known_template_is_preserved() {
        static CATALOGS: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tno sheet named `{sheet}`\tno sheet named `{sheet}`\n")];
        let (_i18n, problems) = I18n::new(CATALOGS, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(_i18n.check_all().is_empty(), "invalid fixture: {:?}", _i18n.check_all());
        let message = "no sheet named `Report`";
        assert_eq!(message_translation_in(CATALOGS, Language::PtBr, message).as_deref(), Some(message));
    }

    #[test]
    fn external_identity_row_for_quoted_equation_template_is_preserved() {
        static CATALOGS: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tInvalid color: '{color}'\tInvalid color: '{color}'\n")];
        let (_i18n, problems) = I18n::new(CATALOGS, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(_i18n.check_all().is_empty(), "invalid fixture: {:?}", _i18n.check_all());
        let message = "Invalid color: 'zz!'";
        assert_eq!(message_translation_in(CATALOGS, Language::PtBr, message).as_deref(), Some(message));
    }

    #[test]
    fn regional_counted_identity_keeps_numeric_size_errors_but_falls_back_for_text() {
        static REGIONAL: &craft_i18n::Embedded =
            &[("pt-br", "", "@msgplural\tInvalid size: '{n}'|Invalid sizes: '{n}'\tInvalid size: '{n}'|Invalid size: '{n}'\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "@msg\tInvalid size: '{size}'\tTamanho inválido: '{size}'\n")];
        let regional = MessageCatalog::new("pt-br", "", REGIONAL[0].2).unwrap();
        let parent = MessageCatalog::new("pt", "", PARENT[0].2).unwrap();
        let chain = [&regional, &parent];

        assert_eq!(message_translation_chain(chain, Language::PtBr, "Invalid size: '3'").as_deref(), Some("Invalid size: '3'"));
        assert_eq!(message_translation_chain(chain, Language::PtBr, "Invalid size: 'abc'").as_deref(), Some("Tamanho inválido: 'abc'"));
    }

    #[test]
    fn escaped_braces_do_not_count_as_external_captures() {
        static CATALOGS: &craft_i18n::Embedded =
            &[("it", "", "@msg\tMismatch: \\\\begin{{begin}} matched by \\\\end{{end}}\tMismatch: \\\\begin{{begin}} matched by \\\\end{{end}}\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["it"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty());
        let literal = "Mismatch: \\begin{begin} matched by \\end{end}";
        let catalog = MessageCatalog::new("it", "", CATALOGS[0].2).unwrap();
        assert_eq!(catalog.template(literal, &|_, _, value| Some(value.to_owned())).as_deref(), Some(literal));
        let message = "Mismatch: \\begin{matrix} matched by \\end{pmatrix}";
        assert_eq!(i18n.message(i18n.from_code("it").unwrap(), message), message);
        assert_eq!(message_translation_in(CATALOGS, Language::It, message), None);
        assert_eq!(
            Language::It.tr_error_with(message, |text| message_translation_in(CATALOGS, Language::It, text), |_| None),
            Language::It.tr_error_legacy(message)
        );
    }

    #[test]
    fn external_templates_reject_ambiguous_backtick_captures() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tinvalid cell reference `{cell}` for `{key}`\tRéférence `{cell}` invalide pour `{key}`\n@msg\tinvalid cell reference `a` for `b` for `destination`\tTraduction exacte\n",
        )];
        let (_i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(_i18n.check_all().is_empty(), "invalid fixture: {:?}", _i18n.check_all());
        let ambiguous = "invalid cell reference `x` for `y` for `destination`";
        assert_eq!(message_in(CATALOGS, Language::Fr, ambiguous), ambiguous);
        assert_eq!(message_in(CATALOGS, Language::Fr, "invalid cell reference `a` for `b` for `destination`"), "Traduction exacte");
        let unambiguous = "invalid cell reference `'a for b'!C1` for `destination`";
        assert_eq!(message_in(CATALOGS, Language::Fr, unambiguous), "Référence `'a for b'!C1` invalide pour `destination`");
    }

    #[test]
    fn a_broad_external_template_can_keep_an_ambiguous_legacy_message_whole() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "@msg\tinvalid {detail}\tInvalide {detail}\n")];
        let message = "invalid cell reference `x` for `y` for `destination`";
        assert_eq!(message_translation_in(CATALOGS, Language::Fr, message).as_deref(), Some("Invalide cell reference `x` for `y` for `destination`"));
    }

    #[test]
    fn selected_safe_template_wins_over_ambiguous_legacy_shape() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tinvalid cell reference `{cell}` for `{key}`\tRéférence `{cell}` invalide pour `{key}`\n@msg\tinvalid cell reference `x` for `y` for `{key}`\tRéférence spéciale pour `{key}`\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty());
        let message = "invalid cell reference `x` for `y` for `destination`";
        assert_eq!(message_translation_in(CATALOGS, Language::Fr, message).as_deref(), Some("Référence spéciale pour `destination`"));
        assert_eq!(message_translation_in(CATALOGS, Language::Fr, "invalid cell reference `a` for `b` for `destination`"), None);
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
        assert_eq!(
            message_translation_in(CATALOGS, Language::Fr, "invalid cell reference `x` for `destination`").as_deref(),
            Some("Clé `destination`, cellule `x`")
        );
        assert_eq!(message_translation_in(CATALOGS, Language::Fr, "invalid cell reference `x` for `y` for `destination`"), None);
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
        assert_eq!(
            message_translation_in(CATALOGS, Language::Fr, "invalid cell references `x` for `destination`").as_deref(),
            Some("Pluriel `destination` puis `x`")
        );
        assert_eq!(message_translation_in(CATALOGS, Language::Fr, "invalid cell reference `x` for `y` for `destination`"), None);
        assert_eq!(message_translation_in(CATALOGS, Language::Fr, "invalid cell references `x` for `y` for `destination`"), None);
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
            assert_eq!(message_translation_in(&rows, Language::Fr, safe).as_deref(), Some(safe_translation));
            assert_eq!(message_translation_in(&rows, Language::Fr, ambiguous), None);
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
        assert_eq!(message_translation_in(rows, Language::Fr, "seen `x` then `x`").as_deref(), Some("Vu `x` puis `x`"));
        assert_eq!(message_translation_in(rows, Language::Fr, "seen `x` then `y`"), None);
        assert_eq!(i18n.message(i18n.from_code("fr").unwrap(), "empty `` allowed"), "Vide `` admis");
        assert_eq!(message_translation_in(rows, Language::Fr, "empty `` allowed").as_deref(), Some("Vide `` admis"));
    }

    #[test]
    fn external_template_matches_at_the_pinned_message_length_limit() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "@msg\tinvalid `{detail}`\tInvalide `{detail}`\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "{:?}", i18n.check_all());
        let detail = "x".repeat(2_000 - "invalid ``".len());
        let message = format!("invalid `{detail}`");
        assert_eq!(message.len(), 2_000);
        assert_eq!(i18n.message(i18n.from_code("fr").unwrap(), &message), format!("Invalide `{detail}`"));
        assert_eq!(message_translation_in(CATALOGS, Language::Fr, &message), Some(format!("Invalide `{detail}`")));
        let embedded_quote = format!("{}{}", "x".repeat(detail.len() - "x` for `y".len()), "x` for `y");
        let ambiguous = format!("invalid `{embedded_quote}`");
        assert_eq!(ambiguous.len(), 2_000);
        assert_eq!(message_translation_in(CATALOGS, Language::Fr, &ambiguous), None);

        static QUOTED_NAME: &craft_i18n::Embedded = &[("fr", "", "@msg\tinvalid `{x``x}` for `{key}`\tClé `{key}`, cellule `{x``x}`\n")];
        let (quoted_i18n, problems) = I18n::new(QUOTED_NAME, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(quoted_i18n.check_all().is_empty(), "{:?}", quoted_i18n.check_all());
        let prefix = "invalid `x` for `y` for `";
        let adversarial = format!("{prefix}{}`", "z".repeat(2_000 - prefix.len() - 1));
        assert_eq!(adversarial.len(), 2_000);
        assert_eq!(message_translation_in(QUOTED_NAME, Language::Fr, &adversarial), None);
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

    #[test]
    fn selected_row_marker_preserves_captured_user_data() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "@msg\tinvalid {detail}\tInvalide {detail}\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty());
        let alphabet = ['é', '界', '`', '\\', '{', '}', '|', '\u{e000}', '\t', '\n', 'x'];
        let mut seed = 0x9e37_79b9_u32;
        for detail in ["\\", "``", "{{}}", "|||", "\u{e000}", "a\tb\nc", "été界"].into_iter().map(str::to_owned).chain((0..256).map(|_| {
            (0..12)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    alphabet[(seed as usize) % alphabet.len()]
                })
                .collect::<String>()
        })) {
            let message = format!("invalid {detail}");
            assert_eq!(message_translation_in(CATALOGS, Language::Fr, &message), Some(format!("Invalide {detail}")), "{detail:?}");
        }
    }

    #[test]
    fn regional_plain_rows_precede_parent_context_rows() {
        static CATALOGS: &craft_i18n::Embedded = &[("pt", "", "menu\tOpen\tAbrir contextual\n"), ("pt-br", "", "\tOpen\tAbrir regional\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        let language = i18n.from_code("pt-br");
        assert_eq!(language.and_then(|lang| lookup(&i18n, lang, "menu|Open")), Some("Abrir regional".into()));
    }

    #[test]
    fn regional_language_uses_parent_catalog_when_its_catalog_is_absent() {
        static CATALOGS: &craft_i18n::Embedded = &[("pt", "", "\tOpen\tAbrir\n@msg\tmissing {parameter}\tFalta {parameter}\n")];
        let offered = offered_locales(CATALOGS);
        assert!(offered.contains(&"pt"));
        let (i18n, problems) = I18n::new(CATALOGS, &offered);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());

        assert_eq!(translation_in(&i18n, Language::PtBr, "Open"), Some("Abrir".into()));
        assert_eq!(exact_translation_in(&i18n, Language::PtBr, "Open"), Some("Abrir".into()));
        assert_eq!(message_translation_in(CATALOGS, Language::PtBr, "missing area").as_deref(), Some("Falta area"));
    }

    #[test]
    fn exact_lookup_prefers_each_locale_before_advancing_to_its_parent() {
        static REGIONAL_MESSAGE: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tno styles part\tRegional exact\n")];
        static REGIONAL_PLAIN: &craft_i18n::Embedded = &[("pt-br", "", "\tno styles part\tRegional plain\n")];
        static PARENT_PLAIN: &craft_i18n::Embedded = &[("pt", "", "\tno styles part\tParent plain\n")];
        static PARENT_MESSAGE: &craft_i18n::Embedded = &[("pt", "", "@msg\tno styles part\tParent exact\n")];
        let (_regional_message, problems) = I18n::new(REGIONAL_MESSAGE, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(_regional_message.check_all().is_empty(), "invalid fixture: {:?}", _regional_message.check_all());
        let (_regional_plain, problems) = I18n::new(REGIONAL_PLAIN, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(_regional_plain.check_all().is_empty(), "invalid fixture: {:?}", _regional_plain.check_all());
        let (_parent_plain, problems) = I18n::new(PARENT_PLAIN, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(_parent_plain.check_all().is_empty(), "invalid fixture: {:?}", _parent_plain.check_all());
        let (_parent_message, problems) = I18n::new(PARENT_MESSAGE, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(_parent_message.check_all().is_empty(), "invalid fixture: {:?}", _parent_message.check_all());

        let chain = [MessageCatalog::new("pt-br", "", REGIONAL_MESSAGE[0].2).unwrap(), MessageCatalog::new("pt", "", PARENT_PLAIN[0].2).unwrap()];
        let chain = [&chain[0], &chain[1]];
        assert_eq!(exact_translation_chain(&chain, "no styles part").as_deref(), Some("Regional exact"));
        let chain = [MessageCatalog::new("pt-br", "", REGIONAL_PLAIN[0].2).unwrap(), MessageCatalog::new("pt", "", PARENT_MESSAGE[0].2).unwrap()];
        let chain = [&chain[0], &chain[1]];
        assert_eq!(exact_translation_chain(&chain, "no styles part").as_deref(), Some("Regional plain"));
    }

    #[test]
    fn captured_tokens_use_exact_message_rows_before_legacy_fallback() {
        static CATALOGS: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tunexpected {token}\tInattendu : {token}\n@msg\tend of formula\tfin de la formule\n")];
        let (_i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(_i18n.check_all().is_empty(), "invalid fixture: {:?}", _i18n.check_all());
        assert_eq!(message_translation_in(CATALOGS, Language::Fr, "unexpected end of formula").as_deref(), Some("Inattendu : fin de la formule"));
    }

    #[test]
    fn regional_message_templates_precede_parent_exact_rows() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tunexpected {token}\tRegional: {token}\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "", "	A	Pai\n@msg\tunexpected A\tExacto do idioma pai\n")];
        let regional = MessageCatalog::new("pt-br", "", REGIONAL[0].2).unwrap();
        let parent = MessageCatalog::new("pt", "", PARENT[0].2).unwrap();
        assert_eq!(message_translation_chain([&regional, &parent], Language::PtBr, "unexpected A").as_deref(), Some("Regional: Pai"));

        static EXACT: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tunexpected A\tExacto regional\n@msg\tunexpected {token}\tRegional: {token}\n")];
        let exact = MessageCatalog::new("pt-br", "", EXACT[0].2).unwrap();
        assert_eq!(message_translation_chain([&exact], Language::PtBr, "unexpected A").as_deref(), Some("Exacto regional"));
    }

    #[test]
    fn runtime_validates_placeholders_and_matches_dynamic_messages() {
        let catalogs: &craft_i18n::Embedded = &[("fr", "", "@msg\tBad {name}\tMauvais {name}\n@msg\tBroken {id}\tCassé {other}\n")];
        let (i18n, problems) = I18n::new(catalogs, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().iter().any(|problem| problem.contains("placeholders differ")));
        let language = i18n.from_code("fr");
        assert_eq!(language.map(|locale| i18n.message(locale, "Bad A1")), Some("Mauvais A1".into()));
    }
}
