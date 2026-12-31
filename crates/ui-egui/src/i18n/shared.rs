//! The shared craft-i18n catalogs (storytold/craft-i18n), embedded when the build sets
//! `CRAFT_I18N_DIR`. They answer for labels GridCraft's own catalogs in this directory lack; a build
//! without them has GridCraft's own catalogs only.

use std::{collections::HashMap, sync::LazyLock};

use craft_i18n::{I18n, MessageMatch};

use super::{Language, messages::MessageCatalog};

include!(concat!(env!("OUT_DIR"), "/craft_i18n.rs"));

static CATALOGS: LazyLock<I18n> = LazyLock::new(|| {
    let (catalogs, problems) = I18n::new(CRAFT_I18N, CRAFT_I18N_OFFERED);
    for problem in problems {
        log::warn!("craft-i18n: {problem}");
    }
    catalogs
});
static MESSAGE_CATALOGS: LazyLock<HashMap<String, MessageCatalog>> = LazyLock::new(|| {
    CRAFT_I18N
        .iter()
        .filter_map(|(code, common, app)| match MessageCatalog::new(code, common, app) {
            Ok(catalog) => Some((code.to_ascii_lowercase(), catalog)),
            Err(problem) => {
                log::warn!("craft-i18n: {problem}");
                None
            }
        })
        .collect()
});

/// The craft-i18n locale of a language, where it is not GridCraft's own code.
fn locale(language: Language) -> &'static str {
    match language {
        Language::PtBr => "pt-br",
        Language::Zh => "zh-hans",
        // GridCraft's Serbian is written in Latin script.
        Language::Sr => "sr-latn",
        _ => language.code(),
    }
}

/// Whether this build embeds a GridCraft catalog for `language`.
pub(super) fn has(language: Language) -> bool {
    CATALOGS.from_code(locale(language)).is_some()
}

/// The shared translation of `label`: in each locale of the language's chain, its row under
/// `context`, else its plain row, so `pt-br`'s plain row beats `pt`'s context row.
pub(super) fn translate<'a>(language: Language, context: &str, label: &'a str) -> Option<&'a str> {
    if language == Language::En {
        return None;
    }
    find(&CATALOGS, locale(language), context, label)
}

/// Looks up only an explicit contextual row, without falling back to the common label.
/// Warning strings may contain `|` in dynamic data, so callers must establish that the
/// complete context/label pair is a registered key before using the general translator.
pub(super) fn translate_contextual<'a>(language: Language, context: &str, label: &'a str) -> Option<&'a str> {
    if language == Language::En {
        return None;
    }
    let locale = CATALOGS.from_code(locale(language)).or_else(|| if language == Language::PtBr { CATALOGS.from_code("pt") } else { None })?;
    CATALOGS.get(locale, context, label)
}

#[cfg(test)]
pub(super) fn translation_in(catalogs: &I18n, language: Language, key: &str) -> Option<String> {
    let locale = catalogs.from_code(locale(language))?;
    let (context, source) = key.rsplit_once('|').unwrap_or(("", key));
    catalogs.get(locale, context, source).map(str::to_owned)
}

/// Translates a diagnostic through the shared catalog's message rows, keeping captured values literal.
pub(super) fn message(language: Language, source: &str) -> Option<String> {
    if language == Language::En {
        return None;
    }
    let locales: Vec<_> = message_catalog_chain(language).into_iter().filter_map(|code| MESSAGE_CATALOGS.get(&code)).collect();
    catalog_message_translation_chain(&locales, language, source)
}

pub(super) fn exact_translation(language: Language, source: &str) -> Option<String> {
    let locales: Vec<_> = message_catalog_chain(language).into_iter().filter_map(|code| MESSAGE_CATALOGS.get(&code)).collect();
    locales.iter().find_map(|catalog| catalog.exact(source))
}

#[cfg(test)]
pub(super) fn exact_translation_in(catalogs: &I18n, language: Language, source: &str) -> Option<String> {
    let locale = catalogs.from_code(locale(language))?;
    catalogs.get(locale, "", source).map(str::to_owned).or_else(|| catalogs.message_exact(locale, source))
}

fn exact_translation_chain(locales: &[(&I18n, craft_i18n::Lang)], source: &str) -> Option<String> {
    locales
        .iter()
        .find_map(|(catalogs, locale)| catalogs.get(*locale, "", source).map(str::to_owned).or_else(|| catalogs.message_exact(*locale, source)))
}

#[cfg(test)]
pub(super) fn message_in(rows: &craft_i18n::Embedded, language: Language, source: &str) -> Option<String> {
    let catalogs: Vec<_> = rows.iter().map(|(code, common, app)| MessageCatalog::new(code, common, app).unwrap()).collect();
    let mut codes = vec![locale(language)];
    if language == Language::PtBr {
        codes.push("pt");
    }
    let chain: Vec<_> = codes.iter().filter_map(|code| catalogs.iter().find(|catalog| catalog.code == *code)).collect();
    catalog_message_translation_chain(&chain, language, source)
}

fn catalog_message_translation_chain(locales: &[&MessageCatalog], language: Language, source: &str) -> Option<String> {
    let captures: Vec<_> = locales.iter().map(|catalog| (&catalog.i18n, catalog.locale)).collect();
    locales.iter().find_map(|catalog| {
        catalog.exact(source).or_else(|| catalog.template(source, &|matched, key, value| Some(captured(&captures, language, matched, key, value))))
    })
}

#[cfg(test)]
pub(super) fn message_in_catalogs(locales: &[&MessageCatalog], language: Language, source: &str) -> Option<String> {
    catalog_message_translation_chain(locales, language, source)
}

fn message_catalog_chain(language: Language) -> Vec<String> {
    let code = locale(language);
    let mut chain = vec![code.to_owned()];
    if let Some((parent, region)) = code.rsplit_once('-')
        && ((region.len() == 2 && region.bytes().all(|byte| byte.is_ascii_alphabetic()))
            || (region.len() == 3 && region.bytes().all(|byte| byte.is_ascii_digit())))
        && MESSAGE_CATALOGS.values().any(|catalog| catalog.code.eq_ignore_ascii_case(parent))
    {
        chain.push(parent.to_owned());
    }
    chain
}

fn captured(locales: &[(&I18n, craft_i18n::Lang)], language: Language, matched: &MessageMatch<'_>, key: &str, value: &str) -> String {
    match key {
        "function" => language.formula_locale().function_name(value).to_owned(),
        "signature" => matched
            .captures
            .iter()
            .find(|(name, _)| *name == "function")
            .and_then(|(_, function)| crate::formula_locale::signature(function, language.formula_locale(), language))
            .unwrap_or_else(|| value.to_owned()),
        "token" | "expected" | "actual" => exact_translation_chain(locales, value)
            .or_else(|| language.literal_translation(value).map(str::to_owned))
            .unwrap_or_else(|| value.to_owned()),
        _ => value.to_owned(),
    }
}

fn find<'a>(catalogs: &'a I18n, locale: &str, context: &str, label: &'a str) -> Option<&'a str> {
    let lang = catalogs.from_code(locale).or_else(|| if locale == "pt-br" { catalogs.from_code("pt") } else { None })?;
    // `tc` gives `label` itself back when no catalog has a row for it.
    let shown = catalogs.tc(lang, context, label);
    (!std::ptr::eq(shown, label)).then_some(shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_message_rows_translate_diagnostics_and_leave_unknown_messages_alone() {
        static TABLE: &craft_i18n::Embedded = &[("fr", "", "@msg\tbad number {number}\tNombre incorrect : {number}\n")];
        let (catalogs, problems) = I18n::new(TABLE, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(catalogs.check_all().is_empty(), "invalid fixture: {:?}", catalogs.check_all());
        assert_eq!(message_in(TABLE, Language::Fr, "bad number 17"), Some("Nombre incorrect : 17".into()));
        assert_eq!(message_in(TABLE, Language::Fr, "unknown failure"), None);
    }

    #[test]
    fn exact_message_precedes_ambiguous_captures() {
        static TABLE: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tinvalid cell reference `{cell}` for `{key}`\tRéférence `{cell}` invalide pour `{key}`\n@msg\tinvalid cell reference `a` for `b` for `destination`\tTraduction exacte\n",
        )];
        let catalog = MessageCatalog::new("fr", "", TABLE[0].2).unwrap();
        let ambiguous = "invalid cell reference `x` for `y` for `destination`";
        assert_eq!(catalog_message_translation_chain(&[&catalog], Language::Fr, ambiguous), None);
        assert_eq!(
            catalog_message_translation_chain(&[&catalog], Language::Fr, "invalid cell reference `a` for `b` for `destination`"),
            Some("Traduction exacte".into())
        );
        let unambiguous = "invalid cell reference `'a for b'!C1` for `destination`";
        assert_eq!(
            catalog_message_translation_chain(&[&catalog], Language::Fr, unambiguous),
            Some("Référence `'a for b'!C1` invalide pour `destination`".into())
        );
    }

    #[test]
    fn identity_row_for_quoted_equation_template_is_preserved() {
        static CATALOGS: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tInvalid color: '{color}'\tInvalid color: '{color}'\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        assert_eq!(message_in(CATALOGS, Language::PtBr, "Invalid color: 'zz!'"), Some("Invalid color: 'zz!'".to_owned()));
    }

    #[test]
    fn selected_safe_template_is_used_when_an_ambiguous_template_also_matches() {
        let rows = "@msg\tinvalid cell reference `{cell}` for `{key}`\tSafe `{cell}` for `{key}`\n@msg\tinvalid cell reference `x` for `y` for `{key}`\tSpecial `{key}`\n";
        let safe = MessageCatalog::new("fr", "", rows).unwrap();
        let message = "invalid cell reference `x` for `y` for `destination`";
        assert_eq!(safe.template(message, &|_, _, value| Some(value.to_owned())).as_deref(), Some("Special `destination`"));
        assert_eq!(catalog_message_translation_chain(&[&safe], Language::Fr, message).as_deref(), Some("Special `destination`"));
    }

    #[test]
    fn escaped_literal_braces_do_not_count_as_template_captures() {
        static CATALOGS: &craft_i18n::Embedded =
            &[("it", "", "@msg\tMismatch: \\\\begin{{begin}} matched by \\\\end{{end}}\tMismatch: \\\\begin{{begin}} matched by \\\\end{{end}}\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["it"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        let message = "Mismatch: \\begin{matrix} matched by \\end{pmatrix}";
        assert_eq!(i18n.message(i18n.from_code("it").unwrap(), message), message);
        assert_eq!(message_in(CATALOGS, Language::It, message), None);
    }

    #[test]
    fn regional_template_precedes_parent_exact_message() {
        static REGIONAL: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tunexpected {token}\tRegional: {token}\n")];
        static PARENT: &craft_i18n::Embedded = &[("pt", "\tA\tPai\n", "@msg\tunexpected A\tExacto do idioma pai\n")];
        let (regional, problems) = I18n::new(REGIONAL, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(regional.check_all().is_empty(), "invalid fixture: {:?}", regional.check_all());
        let (parent, problems) = I18n::new(PARENT, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(parent.check_all().is_empty(), "invalid fixture: {:?}", parent.check_all());
        assert_eq!(
            catalog_message_translation_chain(
                &[
                    &MessageCatalog::new("pt-br", REGIONAL[0].1, REGIONAL[0].2).unwrap(),
                    &MessageCatalog::new("pt", PARENT[0].1, PARENT[0].2).unwrap()
                ],
                Language::PtBr,
                "unexpected A",
            )
            .as_deref(),
            Some("Regional: Pai")
        );
    }

    #[test]
    fn exact_lookup_checks_regional_rows_before_parent_rows() {
        static REGIONAL_MESSAGE: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tno styles part\tRegional exact\n")];
        static REGIONAL_PLAIN: &craft_i18n::Embedded = &[("pt-br", "", "\tno styles part\tRegional plain\n")];
        static PARENT_PLAIN: &craft_i18n::Embedded = &[("pt", "", "\tno styles part\tParent plain\n")];
        static PARENT_MESSAGE: &craft_i18n::Embedded = &[("pt", "", "@msg\tno styles part\tParent exact\n")];
        let (regional_message, problems) = I18n::new(REGIONAL_MESSAGE, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(regional_message.check_all().is_empty(), "invalid fixture: {:?}", regional_message.check_all());
        let (regional_plain, problems) = I18n::new(REGIONAL_PLAIN, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(regional_plain.check_all().is_empty(), "invalid fixture: {:?}", regional_plain.check_all());
        let (parent_plain, problems) = I18n::new(PARENT_PLAIN, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(parent_plain.check_all().is_empty(), "invalid fixture: {:?}", parent_plain.check_all());
        let (parent_message, problems) = I18n::new(PARENT_MESSAGE, &["pt"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(parent_message.check_all().is_empty(), "invalid fixture: {:?}", parent_message.check_all());

        let chain = [(&regional_message, regional_message.from_code("pt-br").unwrap()), (&parent_plain, parent_plain.from_code("pt").unwrap())];
        assert_eq!(exact_translation_chain(&chain, "no styles part").as_deref(), Some("Regional exact"));
        let chain = [(&regional_plain, regional_plain.from_code("pt-br").unwrap()), (&parent_message, parent_message.from_code("pt").unwrap())];
        assert_eq!(exact_translation_chain(&chain, "no styles part").as_deref(), Some("Regional plain"));
    }

    #[test]
    fn captured_tokens_use_exact_message_rows_before_legacy_fallback() {
        static CATALOGS: &craft_i18n::Embedded =
            &[("fr", "", "@msg\tunexpected {token}\tInattendu : {token}\n@msg\tend of formula\tfin de la formule\n")];
        let (i18n, problems) = I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(i18n.check_all().is_empty(), "invalid fixture: {:?}", i18n.check_all());
        assert_eq!(message_in(CATALOGS, Language::Fr, "unexpected end of formula").as_deref(), Some("Inattendu : fin de la formule"));
    }

    #[test]
    fn parent_only_and_regional_label_priorities_use_production_find() {
        for (regional, parent, expected) in [
            (None, None, None),
            (None, Some("Menu\tNovel label\tParent context\n\tNovel label\tParent plain\n"), Some("Parent context")),
            (Some("\tNovel label\tRegional plain\n"), None, Some("Regional plain")),
            (Some("\tNovel label\tRegional plain\n"), Some("Menu\tNovel label\tParent context\n"), Some("Regional plain")),
            (Some("Menu\tNovel label\tNovel label\n"), Some("Menu\tNovel label\tParent context\n"), Some("Novel label")),
        ] {
            let mut rows = Vec::new();
            if let Some(app) = regional {
                rows.push(("pt-br".to_owned(), String::new(), app.to_owned()));
            }
            if let Some(app) = parent {
                rows.push(("pt".to_owned(), String::new(), app.to_owned()));
            }
            let offered: Vec<_> = rows.iter().map(|(code, _, _)| code.as_str()).collect();
            let (catalogs, errors) = I18n::from_owned(rows.clone(), &offered);
            assert!(errors.is_empty());
            assert!(catalogs.check_all().is_empty());
            assert_eq!(find(&catalogs, "pt-br", "Menu", "Novel label"), expected);
            assert_eq!(find(&catalogs, "zh-hans", "Menu", "Novel label"), None);
        }
        // The dedicated parent-only build-input run additionally exercises the real Language API.
        if CRAFT_I18N.iter().any(|(code, _, app)| *code == "pt" && app.contains("This function takes no arguments.\tSem argumentos."))
            && !CRAFT_I18N.iter().any(|(code, _, _)| *code == "pt-br")
        {
            assert_eq!(Language::PtBr.tr("This function takes no arguments."), "Sem argumentos.");
            eprintln!("parent-only embedded production Language::PtBr lookup verified");
        }
    }

    #[test]
    fn a_label_takes_its_context_row_then_the_plain_one_then_none() {
        static TABLE: &craft_i18n::Embedded = &[("fr", "\tOpen\tOuvrir\n", "menu\tOpen\tOuvrir un menu\n\tCell\tCellule\n")];
        let (catalogs, problems) = I18n::new(TABLE, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(catalogs.check_all().is_empty(), "invalid fixture: {:?}", catalogs.check_all());
        assert_eq!(find(&catalogs, "fr", "menu", "Open"), Some("Ouvrir un menu"));
        assert_eq!(find(&catalogs, "fr", "Tab", "Open"), Some("Ouvrir"));
        assert_eq!(find(&catalogs, "fr", "", "Cell"), Some("Cellule"));
        assert_eq!(find(&catalogs, "fr", "", "Row"), None);
        assert_eq!(find(&catalogs, "de", "", "Open"), None);
    }

    /// A language translated only in craft-i18n is offered when the build embeds its catalog. In a
    /// build without it, a saved choice is kept and shows English.
    #[test]
    fn a_language_without_a_catalog_is_not_offered() {
        for language in Language::INDIAN {
            let code = language.code();
            let embedded = CRAFT_I18N.iter().any(|(locale, _, app)| *locale == code && !app.is_empty());
            assert_eq!(Language::for_picker().contains(&language), embedded, "{code}");
            assert_eq!(Language::code_list("|").contains(&format!("\"{code}\"")), embedded, "{code}");
            let mut app = crate::SheetApp::new(gridcraft_engine::Session::default(), Default::default());
            assert_eq!(app.run("app.language.set", serde_json::json!({"language": code})).is_ok(), embedded, "{code}");
            let saved: crate::UiState = serde_json::from_value(serde_json::json!({"language": code})).unwrap();
            assert_eq!(saved.language, language, "{code}");
            let label = "Page Layout|Orientation";
            if !embedded || !language.may_lack(label) {
                assert_eq!(language.tr(label) == "Orientation", !embedded, "{code}");
            }
        }
    }

    /// From #3663.
    #[test]
    fn regional_plain_rows_precede_parent_context_rows() {
        static TABLE: &craft_i18n::Embedded =
            &[("pt", "", "menu\tOpen\tAbrir contextual\nmenu\tCell\tCélula\n"), ("pt-br", "", "\tOpen\tAbrir regional\n")];
        let (catalogs, problems) = I18n::new(TABLE, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(catalogs.check_all().is_empty(), "invalid fixture: {:?}", catalogs.check_all());
        assert_eq!(find(&catalogs, "pt-br", "menu", "Open"), Some("Abrir regional"));
        assert_eq!(find(&catalogs, "pt-br", "menu", "Cell"), Some("Célula"), "the parent answers what pt-br lacks");
    }

    /// A locale code that names no craft-i18n folder would silently show English.
    #[test]
    fn embedded_locales_reach_a_language_and_have_no_bad_rows() {
        let codes: Vec<&str> = Language::ALL.into_iter().map(locale).collect();
        for code in ["cs", "de", "es", "fr", "ja", "ko", "pt-br", "ru", "sr-latn", "zh-hans"] {
            assert!(codes.contains(&code), "{code}");
            assert!(CRAFT_I18N.is_empty() || CATALOGS.from_code(code).is_some(), "{code} is not embedded");
        }
        assert_eq!(CATALOGS.check_all(), Vec::<String>::new());
    }
}
