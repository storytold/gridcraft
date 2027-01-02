//! The shared craft-i18n catalogs (storytold/craft-i18n), embedded when the build sets
//! `CRAFT_I18N_DIR`. They answer for labels GridCraft's own catalogs in this directory lack; a build
//! without them has GridCraft's own catalogs only.

use std::sync::LazyLock;

use craft_i18n::I18n;

use super::Language;

include!(concat!(env!("OUT_DIR"), "/craft_i18n.rs"));

static CATALOGS: LazyLock<I18n> = LazyLock::new(|| {
    let (catalogs, problems) = I18n::new(CRAFT_I18N, CRAFT_I18N_OFFERED);
    for problem in problems {
        log::warn!("craft-i18n: {problem}");
    }
    catalogs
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

/// A worksheet argument like `type` may also be a menu label. Only accept the
/// function-specific row. A missing argument keeps the entire hint in English.
pub(super) fn function_text<'a>(language: Language, context: &str, english: &'a str) -> Option<&'a str> {
    function_text_in(&CATALOGS, language, context, english)
}

fn function_text_in<'a>(catalogs: &'a I18n, language: Language, context: &str, english: &'a str) -> Option<&'a str> {
    if language == Language::En {
        return None;
    }
    let lang = catalogs.from_code(locale(language))?;
    catalogs.get(lang, context, english)
}

fn find<'a>(catalogs: &'a I18n, locale: &str, context: &str, label: &'a str) -> Option<&'a str> {
    let lang = catalogs.from_code(locale)?;
    // `tc` gives `label` itself back when no catalog has a row for it.
    let shown = catalogs.tc(lang, context, label);
    (!std::ptr::eq(shown, label)).then_some(shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_takes_its_context_row_then_the_plain_one_then_none() {
        static TABLE: &craft_i18n::Embedded = &[("fr", "\tOpen\tOuvrir\n", "menu\tOpen\tOuvrir un menu\n\tCell\tCellule\n")];
        let (catalogs, problems) = I18n::new(TABLE, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(find(&catalogs, "fr", "menu", "Open"), Some("Ouvrir un menu"));
        assert_eq!(find(&catalogs, "fr", "Tab", "Open"), Some("Ouvrir"));
        assert_eq!(find(&catalogs, "fr", "", "Cell"), Some("Cellule"));
        assert_eq!(find(&catalogs, "fr", "", "Row"), None);
        assert_eq!(find(&catalogs, "de", "", "Open"), None);
    }

    #[test]
    fn korean_function_help_does_not_take_a_menu_label_or_the_other_context() {
        static TABLE: &craft_i18n::Embedded = &[(
            "ko",
            "\ttype\t유형\n\tvalue\t값\n",
            "functionArgument\tvalue\t입력값\nfunctionDescription\tAdds all the numbers in the arguments.\t인수의 숫자를 모두 더합니다.\n",
        )];
        let (catalogs, problems) = I18n::new(TABLE, &["ko"]);
        assert!(problems.is_empty(), "{problems:?}");
        let ko = Language::Ko;
        assert_eq!(function_text_in(&catalogs, ko, "functionArgument", "value"), Some("입력값"));
        assert_eq!(function_text_in(&catalogs, ko, "functionArgument", "type"), None);
        assert_eq!(function_text_in(&catalogs, ko, "functionDescription", "value"), None);
        assert_eq!(
            function_text_in(&catalogs, ko, "functionDescription", "Adds all the numbers in the arguments."),
            Some("인수의 숫자를 모두 더합니다.")
        );
        assert_eq!(function_text_in(&catalogs, Language::En, "functionArgument", "value"), None);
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
