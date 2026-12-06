use std::sync::OnceLock;

use craft_i18n::{I18n, Lang, MessageMatch};

use super::Language;

include!(concat!(env!("OUT_DIR"), "/craft_i18n.rs"));

static REGISTRY: OnceLock<I18n> = OnceLock::new();

fn registry() -> &'static I18n {
    REGISTRY.get_or_init(|| {
        let offered: Vec<_> = Language::ALL.iter().copied().map(catalog_code).collect();
        let (i18n, problems) = I18n::new(CRAFT_I18N, &offered);
        for problem in problems {
            log::warn!("craft-i18n: {problem}");
        }
        i18n
    })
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
    i18n.from_code(catalog_code(language))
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

fn literal_translation(i18n: &I18n, language: Lang, key: &str) -> Option<String> {
    i18n.get(language, "", key).map(str::to_owned)
}

pub(super) fn exact_translation(language: Language, key: &str) -> Option<String> {
    exact_translation_in(registry(), language, key)
}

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
    message_translation_in(registry(), language, message)
}

#[cfg(test)]
pub(super) fn message_in(i18n: &I18n, language: Language, message: &str) -> String {
    message_translation_in(i18n, language, message).unwrap_or_else(|| message.to_owned())
}

pub(super) fn message_translation_in(i18n: &I18n, language: Language, message: &str) -> Option<String> {
    let locale = locale(i18n, language)?;
    if let Some(translation) = literal_translation(i18n, locale, message) {
        return Some(translation);
    }
    if let Some(translation) = i18n.message_exact(locale, message) {
        return Some(translation);
    }
    if crate::i18n::error_templates::has_ambiguous_capture(message) {
        return None;
    }
    let translated = i18n.message_with(locale, message, &|matched, key, value| captured(i18n, language, matched, key, value));
    let identity_template = crate::i18n::error_templates::TEMPLATES
        .iter()
        .any(|template| i18n.get(locale, "@msg", template).is_some() && crate::i18n::unfill(template, message).is_some());
    (translated != message || identity_template).then_some(translated)
}

fn captured(i18n: &I18n, language: Language, matched: &MessageMatch<'_>, key: &str, value: &str) -> Option<String> {
    Some(match key {
        "function" => language.formula_locale().function_name(value).to_owned(),
        "signature" => {
            let function = matched.captures.iter().find(|(name, _)| *name == "function")?.1;
            crate::formula_locale::signature(function, language.formula_locale(), language).unwrap_or_else(|| value.to_owned())
        }
        "token" | "expected" | "actual" => literal_translation(i18n, locale(i18n, language)?, value)
            .or_else(|| language.translation(value).map(str::to_owned))
            .unwrap_or_else(|| value.to_owned()),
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
        assert_eq!(exact_translation_in(&i18n, Language::Fr, "Select a chart first."), Some("Sélectionnez un graphique.".into()));
    }

    #[test]
    fn multi_pipe_context_uses_the_final_separator() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "format|number\tdecimal\tDécimal\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(translation_in(&i18n, Language::Fr, "format|number|decimal"), Some("Décimal".into()));
    }

    #[test]
    fn literal_lookup_preserves_pipes_in_captured_text() {
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "\tText(\"a|b\")\tTexte\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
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
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let message = r#"unexpected Text("a|b")"#;
        assert_eq!(message_in(&i18n, Language::Fr, message), r#"Inattendu : Text("a|b")"#);
        let message = "expected {token}`a|b`, found Text(\"c|d\")";
        assert_eq!(message_in(&i18n, Language::Fr, message), "attendu {token}`a|b`, obtenu Text(\"c|d\")");
    }

    #[test]
    fn external_templates_reject_ambiguous_backtick_captures() {
        static CATALOGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tinvalid cell reference `{cell}` for `{key}`\tRéférence `{cell}` invalide pour `{key}`\n@msg\tinvalid cell reference `a` for `b` for `destination`\tTraduction exacte\n",
        )];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let ambiguous = "invalid cell reference `x` for `y` for `destination`";
        assert_eq!(message_in(&i18n, Language::Fr, ambiguous), ambiguous);
        assert_eq!(message_in(&i18n, Language::Fr, "invalid cell reference `a` for `b` for `destination`"), "Traduction exacte");
        let unambiguous = "invalid cell reference `'a for b'!C1` for `destination`";
        assert_eq!(message_in(&i18n, Language::Fr, unambiguous), "Référence `'a for b'!C1` invalide pour `destination`");
    }

    #[test]
    fn regional_plain_rows_precede_parent_context_rows() {
        static CATALOGS: &craft_i18n::Embedded = &[("pt", "", "menu\tOpen\tAbrir contextual\n"), ("pt-br", "", "\tOpen\tAbrir regional\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        let language = i18n.from_code("pt-br");
        assert_eq!(language.and_then(|lang| lookup(&i18n, lang, "menu|Open")), Some("Abrir regional".into()));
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
