//! Interface translations. Command ids and document text stay stable; only interface chrome is
//! translated. Untranslated labels fall back to English, so coverage can grow incrementally.
//!
//! The interface language is a preference ([`crate::UiState::language`]): on first run it defaults
//! to the system's language ([`Language::system`]), and the View tab switches it by hand.
//!
//! CJK fonts stay system-provided: [`crate::theme`] appends available CJK faces to every family so
//! Japanese, Chinese and Korean labels and workbook text can render without bundling font files.

use serde::{Deserialize, Serialize};

mod cs;
mod de;
mod el;
mod error_templates;
mod es;
mod es_functions;
mod external;
mod fr;
mod it;
mod ja;
#[cfg(test)]
mod keys;
mod ko;
mod messages;
mod nl;
mod pl;
mod pt;
mod pt_functions;
mod ro;
mod ru;
mod sr;
mod tr;
mod uk;
mod vi;
mod zh;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    En,
    Es,
    El,
    Zh,
    Ja,
    Ko,
    Ru,
    #[serde(rename = "pt")]
    PtBr,
    De,
    Cs,
    Fr,
    Sr,
    Tr,
    Pl,
    It,
    Uk,
    Vi,
    Nl,
    Ro,
}

fn normalized_error(message: &str) -> String {
    if message.starts_with("command `") || message.starts_with("invalid parameters for `") { crate::clean_error(message) } else { message.to_owned() }
}

impl Language {
    pub const ALL: [Self; 19] = [
        Self::En,
        Self::Es,
        Self::El,
        Self::Zh,
        Self::Ja,
        Self::Ko,
        Self::Ru,
        Self::PtBr,
        Self::De,
        Self::Cs,
        Self::Fr,
        Self::Sr,
        Self::Pl,
        Self::It,
        Self::Uk,
        Self::Vi,
        Self::Nl,
        Self::Ro,
        Self::Tr,
    ];

    /// Every language in the order the switcher lists them: English first (the source language),
    /// then the rest by their own name with accents folded, so Čeština sits under C. Names in
    /// other scripts follow the Latin ones in code point order: Cyrillic, then the CJK languages.
    pub fn for_picker() -> Vec<Self> {
        let mut rest: Vec<Self> = Self::ALL.into_iter().filter(|l| *l != Self::En).collect();
        rest.sort_by_cached_key(|l| name_sort_key(l.name()));
        std::iter::once(Self::En).chain(rest).collect()
    }

    /// The language's own name, shown in the switcher.
    pub fn name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Es => "Español",
            Self::El => "Ελληνικά",
            Self::Zh => "简体中文",
            Self::Ja => "日本語",
            Self::Ko => "한국어",
            Self::Ru => "Русский",
            Self::PtBr => "Português (Brasil)",
            Self::De => "Deutsch",
            Self::Cs => "Čeština",
            Self::Fr => "Français",
            Self::Sr => "Srpski",
            Self::Tr => "Türkçe",
            Self::Pl => "Polski",
            Self::It => "Italiano",
            Self::Uk => "Українська",
            Self::Vi => "Tiếng Việt",
            Self::Nl => "Nederlands",
            Self::Ro => "Română",
        }
    }

    /// The language's code, as saved in `ui.json` and taken by `app.language.set`.
    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
            Self::El => "el",
            Self::Zh => "zh",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::Ru => "ru",
            Self::PtBr => "pt",
            Self::De => "de",
            Self::Cs => "cs",
            Self::Fr => "fr",
            Self::Sr => "sr",
            Self::Tr => "tr",
            Self::Pl => "pl",
            Self::It => "it",
            Self::Uk => "uk",
            Self::Vi => "vi",
            Self::Nl => "nl",
            Self::Ro => "ro",
        }
    }

    pub fn parse(code: &str) -> Option<Self> {
        Self::from_tag(code)
    }

    /// Every code `app.language.set` takes, quoted and joined (`"en"|"es"|…`), for command docs
    /// and errors.
    pub fn code_list(separator: &str) -> String {
        Self::ALL.iter().map(|l| format!("\"{}\"", l.code())).collect::<Vec<_>>().join(separator)
    }

    fn from_tag(tag: &str) -> Option<Self> {
        match tag.trim().split(['-', '_']).next()?.to_ascii_lowercase().as_str() {
            "en" => Some(Self::En),
            "es" => Some(Self::Es),
            "el" => Some(Self::El),
            "zh" => Some(Self::Zh),
            "ja" => Some(Self::Ja),
            "ko" => Some(Self::Ko),
            "ru" => Some(Self::Ru),
            "pt" => Some(Self::PtBr),
            "de" => Some(Self::De),
            "cs" => Some(Self::Cs),
            "fr" => Some(Self::Fr),
            "sr" => Some(Self::Sr),
            "tr" => Some(Self::Tr),
            "pl" => Some(Self::Pl),
            "it" => Some(Self::It),
            "uk" => Some(Self::Uk),
            "vi" => Some(Self::Vi),
            "nl" => Some(Self::Nl),
            "ro" => Some(Self::Ro),
            _ => None,
        }
    }

    /// The system's preferred interface language, best effort; English when it is unknown or
    /// unsupported. Used as the first-run default while nothing is saved.
    pub fn system() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            sys_locale::get_locale().and_then(|tag| Self::from_tag(&tag)).unwrap_or(Self::En)
        }
        #[cfg(target_arch = "wasm32")]
        {
            web_sys::window().and_then(|window| window.navigator().language()).and_then(|tag| Self::from_tag(&tag)).unwrap_or(Self::En)
        }
    }

    pub fn formula_locale(self) -> gridcraft_engine::formula::FormulaLocale {
        match self {
            Self::Es => gridcraft_engine::formula::FormulaLocale::Es,
            Self::Pl => gridcraft_engine::formula::FormulaLocale::Pl,
            _ => gridcraft_engine::formula::FormulaLocale::En,
        }
    }

    /// Borrowed lookup in the existing Rust catalogs; use [`Language::tr_owned`] for craft-i18n rows.
    ///
    /// A label that needs two translations (Home's text "Orientation" vs Page Layout's print
    /// "Orientation") is keyed `context|label`: English shows only the part after the `|`.
    pub fn tr(self, text: &str) -> &str {
        self.translation(text).unwrap_or_else(|| text.rsplit_once('|').map_or(text, |(_, label)| label))
    }

    /// Looks up a registered craft-i18n catalog, then the existing Rust catalog.
    pub fn tr_owned(self, text: &str) -> String {
        external::owned(self, text, || self.tr(text).to_owned())
    }

    /// A borrowed ribbon tab name from the existing Rust catalogs. Where a language names the tab differently from a command with the
    /// same English label (Russian: the Insert tab is «Вставка», the Insert button «Вставить»), its
    /// catalog keys the tab `Tab|name`; every other language falls back to the plain label.
    pub fn tr_tab(self, tab: &str) -> &str {
        self.translation(&format!("Tab|{tab}")).unwrap_or_else(|| self.tr(tab))
    }

    /// Looks up a contextual ribbon tab in craft-i18n, then the existing Rust catalogs.
    pub fn tr_tab_owned(self, tab: &str) -> String {
        self.tr_tab_owned_with(tab, || external::translation(self, &format!("Tab|{tab}")))
    }

    fn tr_tab_owned_with(self, tab: &str, external: impl FnOnce() -> Option<String>) -> String {
        external().unwrap_or_else(|| self.tr_tab(tab).to_owned())
    }

    /// The entry in this language's existing Rust catalog, if present.
    pub fn translation(self, text: &str) -> Option<&'static str> {
        #[cfg(test)]
        if let Some(t) = TEST_CATALOG.with(|c| c.borrow().iter().find(|(k, _)| *k == text).map(|(_, v)| *v)) {
            return Some(t);
        }
        match self {
            Self::En => None,
            Self::Es => es::translate(text),
            Self::El => el::translate(text),
            Self::Ja => ja::translate(text),
            Self::Zh => zh::translate(text),
            Self::Ko => ko::translate(text),
            Self::Ru => ru::translate(text),
            Self::PtBr => pt::translate(text),
            Self::De => de::translate(text),
            Self::Cs => cs::translate(text),
            Self::Fr => fr::translate(text),
            Self::Sr => sr::translate(text),
            Self::Tr => tr::translate(text),
            Self::Pl => pl::translate(text),
            Self::It => it::translate(text),
            Self::Uk => uk::translate(text),
            Self::Vi => vi::translate(text),
            Self::Nl => nl::translate(text),
            Self::Ro => ro::translate(text),
        }
    }

    /// Translates an import warning for display in the interface. File-format and engine layers
    /// retain canonical English for the CLI, control channel and MCP.
    pub(crate) fn open_warning(self, warning: &str) -> String {
        self.open_warning_with(warning, |key| external::translation(self, key), |key| external::exact_translation(self, key))
    }

    fn open_warning_with(
        self,
        warning: &str,
        mut external: impl FnMut(&str) -> Option<String>,
        mut exact_external: impl FnMut(&str) -> Option<String>,
    ) -> String {
        if let Some(translation) = exact_external(warning) {
            return translation;
        }
        if let Some(target) = warning.strip_prefix("missing picture ") {
            return external("missing picture {target}")
                .unwrap_or_else(|| self.tr("missing picture {target}").to_owned())
                .replace("{target}", target);
        }
        if let Some(target) = warning.strip_prefix("chart ").and_then(|s| s.strip_suffix(" has no supported plot and was skipped")) {
            return external("chart {target} has no supported plot and was skipped")
                .unwrap_or_else(|| self.tr("chart {target} has no supported plot and was skipped").to_owned())
                .replace("{target}", target);
        }
        const DRAWING_WARNINGS: [(&str, &str); 2] = [
            (
                "a histogram, waterfall, treemap… chart without its chart part was skipped",
                "a histogram, waterfall, treemap… chart without its chart part was skipped",
            ),
            ("grouped shapes are not supported and were skipped", "grouped shapes are not supported and were skipped"),
        ];
        for (base, key) in DRAWING_WARNINGS {
            if let Some(suffix) = warning.strip_prefix(base)
                && suffix.starts_with(" (")
                && suffix.ends_with(')')
            {
                let translated = exact_external(key).or_else(|| self.translation(key).map(str::to_owned));
                return format!("{}{suffix}", translated.as_deref().unwrap_or(base));
            }
        }
        if let Some(suffix) =
            warning.strip_prefix("an embedded object (").and_then(|warning| warning.split_once(") was skipped").map(|(_, suffix)| suffix))
            && suffix.starts_with(" (")
            && suffix.ends_with(')')
        {
            let key = "an embedded object (diagram, OLE…) was skipped";
            let original = warning.strip_suffix(suffix).unwrap_or(key);
            let translated = exact_external(key).or_else(|| self.translation(key).map(str::to_owned));
            return format!("{}{suffix}", translated.as_deref().unwrap_or(original));
        }
        exact_external(warning).or_else(|| self.translation(warning).map(str::to_owned)).unwrap_or_else(|| warning.to_owned())
    }

    /// Translates `template`, then fills in its `{name}` placeholders (see [`fill`]).
    pub fn tr_fill(self, template: &str, values: &[(&str, &str)]) -> String {
        fill(&self.tr_owned(template), values)
    }

    #[cfg(test)]
    pub(crate) fn tr_fill_legacy(self, template: &str, values: &[(&str, &str)]) -> String {
        fill(self.tr(template), values)
    }

    pub(crate) fn tr_error(self, message: &str) -> String {
        self.tr_error_with(message, |message| external::message_translation(self, message), |key| external::exact_translation(self, key))
    }

    pub(crate) fn tr_error_external(self, message: &str) -> Option<String> {
        self.tr_error_external_with(message, |message| external::message_translation(self, message), |key| external::exact_translation(self, key))
    }

    fn tr_error_with(
        self,
        message: &str,
        external_message: impl Fn(&str) -> Option<String>,
        exact_external_translation: impl Fn(&str) -> Option<String>,
    ) -> String {
        if let Some(external) = self.tr_error_external_with(message, &external_message, &exact_external_translation) {
            return external;
        }
        let normalized = normalized_error(message);
        if let Some(detail) = normalized.strip_prefix("There's a problem with this formula: ")
            && let Some(translated) = self.translation(detail).map(str::to_owned).or_else(|| {
                error_templates::format_message_with(detail, self, |value| {
                    exact_external_translation(value).or_else(|| self.translation(value).map(str::to_owned))
                })
            })
        {
            let prefix = exact_external_translation("There's a problem with this formula:")
                .or_else(|| self.translation("There's a problem with this formula:").map(str::to_owned))
                .unwrap_or_else(|| "There's a problem with this formula:".to_owned());
            return format!("{prefix} {translated}");
        }
        self.tr_error_legacy_with(message, exact_external_translation)
    }

    fn tr_error_external_with(
        self,
        message: &str,
        external_message: impl Fn(&str) -> Option<String>,
        exact_external_translation: impl Fn(&str) -> Option<String>,
    ) -> Option<String> {
        let message = normalized_error(message);
        external_message(&message).or_else(|| exact_external_translation(&message)).or_else(|| {
            let detail = message.strip_prefix("There's a problem with this formula: ")?;
            let translated = external_message(detail)?;
            let prefix = exact_external_translation("There's a problem with this formula:")
                .or_else(|| self.translation("There's a problem with this formula:").map(str::to_owned))
                .unwrap_or_else(|| "There's a problem with this formula:".to_owned());
            Some(format!("{prefix} {translated}"))
        })
    }

    pub(crate) fn tr_error_legacy(self, message: &str) -> String {
        self.tr_error_legacy_with(message, |value| external::exact_translation(self, value))
    }

    fn tr_error_legacy_with(self, message: &str, exact_external_translation: impl Fn(&str) -> Option<String>) -> String {
        let original_parameters = message.starts_with("invalid parameters for `").then_some(message);
        let message = normalized_error(message);
        if let Some(translated) = self.translation(&message) {
            return translated.to_owned();
        }
        error_templates::format_message_with(&message, self, |value| {
            exact_external_translation(value).or_else(|| self.translation(value).map(str::to_owned))
        })
        .unwrap_or_else(|| original_parameters.map_or(message, str::to_owned))
    }

    /// A worksheet function's description in this language, looked up by the English text of the
    /// function catalog; `None` when untranslated, and the help shows the English.
    pub fn function_description(self, english: &str) -> Option<&'static str> {
        lookup(self.function_help()?.0, english)
    }

    /// A function argument name in this language, given as the catalog spells it without
    /// brackets or index (`number`, `logical_test`).
    pub fn function_argument(self, english: &str) -> Option<&'static str> {
        lookup(self.function_help()?.1, english)
    }

    /// The function help tables (descriptions, argument names) of the languages that have them.
    fn function_help(self) -> Option<(HelpTable, HelpTable)> {
        match self {
            Self::Es => Some((es_functions::DESCRIPTIONS, es_functions::ARGUMENTS)),
            Self::PtBr => Some((pt_functions::DESCRIPTIONS, pt_functions::ARGUMENTS)),
            _ => None,
        }
    }
}

#[cfg(test)]
pub(crate) fn external_message_in(rows: &craft_i18n::Embedded, language: Language, message: &str) -> Option<String> {
    external::message_translation_in(rows, language, message)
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
thread_local! {
    static TEST_CATALOG: std::cell::RefCell<Vec<(&'static str, &'static str)>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(crate) fn set_test_catalog(rows: &[(&'static str, &'static str)]) {
    TEST_CATALOG.with(|c| *c.borrow_mut() = rows.to_vec());
}

/// English text and its translation, sorted by the English.
type HelpTable = &'static [(&'static str, &'static str)];

/// The translation of `english` in a help table (binary search, so the table must stay sorted).
fn lookup(table: HelpTable, english: &str) -> Option<&'static str> {
    let i = table.binary_search_by(|(key, _)| (*key).cmp(english)).ok()?;
    table.get(i).map(|(_, translated)| *translated)
}

/// Deserializes a saved language leniently: an unknown or malformed value (a language removed in a
/// later version, a hand-edited `ui.json`) reads as English instead of failing the whole `UiState`,
/// which would reset every other preference with it.
pub fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Language, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Code(String),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Raw::deserialize(d)? {
        Raw::Code(code) => Language::parse(&code).unwrap_or_default(),
        Raw::Other(_) => Language::default(),
    })
}

/// The language a saved `ui.json` asks for, if it names a supported one. The desktop app uses it
/// to tell "saved English" from "nothing usable saved" (first run, an older file, an unknown
/// value), which starts from [`Language::system`] instead.
pub fn saved_language(ui_json: &serde_json::Value) -> Option<Language> {
    ui_json.get("language").and_then(serde_json::Value::as_str).and_then(Language::parse)
}

/// egui context-data key holding the language of the frame being drawn. Widgets that only get a
/// `Ui` (not the app) read it to translate their labels; [`set_current`] writes it once per frame.
fn lang_key() -> egui::Id {
    egui::Id::unique("gridcraft.language")
}

/// The language the current frame is drawing in. `En` when unset.
pub fn current(ctx: &egui::Context) -> Language {
    ctx.data(|d| d.get_temp(lang_key())).unwrap_or_default()
}

/// Sets the language for the current frame; call once per frame before anything is drawn.
pub fn set_current(ctx: &egui::Context, language: Language) {
    ctx.data_mut(|d| d.insert_temp(lang_key(), language));
}

/// `name` lowercased with the Latin accents that occur in language names folded away, so a
/// byte-wise sort reads alphabetically. Other scripts are left as they are.
fn name_sort_key(name: &str) -> String {
    name.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'è'..='ë' | 'ē' | 'ě' | 'ę' | 'ế' | 'ệ' => 'e',
            'ì'..='ï' | 'ī' => 'i',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò'..='ö' | 'ø' | 'ő' => 'o',
            'ś' | 'š' => 's',
            'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_inventory_includes_quick_analysis_and_dialog_labels() {
        for key in [
            "% Total",
            "Blue-White-Red Scale",
            "By Column",
            "By Row",
            "Color Scale",
            "Context",
            "Formula result =",
            "Green Data Bars",
            "Icon Set",
            "Quick Analysis (Ctrl+Q)",
            "Left to right",
            "Reading direction",
            "Right to left",
            "Running Total",
            "This function takes no arguments.",
            "White-Green Scale",
        ] {
            assert!(keys::INTERFACE.contains(&key), "missing interface key: {key}");
        }
    }

    #[test]
    fn file_exit_is_translated_in_every_catalog() {
        assert_eq!(Language::En.tr("Exit"), "Exit");
        for language in Language::ALL.into_iter().filter(|l| *l != Language::En) {
            let label = language.tr("Exit");
            assert_ne!(label, "Exit", "{} falls back to English for Exit", language.code());
            assert_ne!(label, language.tr("Close"), "{} uses the workbook Close label for Exit", language.code());
        }
    }

    /// Every shipped catalog names GridCraft's own Diagram and Decorative Text features, and
    /// Diagram never repeats that catalog's chart word (both sit on the Insert tab).
    #[test]
    fn every_catalog_has_distinct_diagram_and_decorative_text() {
        for language in Language::ALL.into_iter().filter(|l| *l != Language::En) {
            let code = language.code();
            let diagram = language.translation("Diagram");
            assert!(diagram.is_some(), "{code}: Diagram");
            assert!(language.translation("Decorative Text").is_some(), "{code}: Decorative Text");
            for chart in ["Chart", "Charts"] {
                if let Some(chart_text) = language.translation(chart) {
                    assert_ne!(diagram, Some(chart_text), "{code}: Diagram equals {chart}");
                }
            }
        }
    }

    /// Ukrainian Chart uses the shared craft-i18n term, which is not the Diagram word.
    #[test]
    fn ukrainian_chart_uses_the_shared_term() {
        assert_eq!(Language::Uk.translation("Chart"), Some("Діаграма"));
        assert_eq!(Language::Uk.translation("Insert Chart"), Some("Вставити діаграму"));
        assert_eq!(Language::Uk.translation("Diagram"), Some("Схема"));
    }

    #[test]
    fn invalid_parameter_fallback_keeps_the_command_name() {
        let error = "invalid parameters for `cell.set`: unsupported input";
        assert_eq!(Language::Fr.tr_error_with(error, |_| None, |_| None), error);
    }

    /// Help tables are sorted and unique: lookups binary-search them.
    #[test]
    fn function_help_tables_are_sorted_and_unique() {
        for language in Language::ALL {
            let Some((description_table, argument_table)) = language.function_help() else { continue };
            for table in [description_table, argument_table] {
                assert!(table.windows(2).all(|pair| pair[0].0 < pair[1].0), "{language:?} function help is not sorted and unique");
                for (english, translated) in table {
                    assert!(!translated.is_empty(), "{language:?}: empty translation of {english:?}");
                }
            }
        }
    }

    #[test]
    fn legacy_formula_diagnostic_tokens_use_external_translation_first() {
        set_test_catalog(&[("unexpected {token}", "Imprévu : {token}"), ("end of formula", "Fin legacy")]);
        assert_eq!(
            Language::Fr.tr_error_with(
                "unexpected end of formula",
                |_| None,
                |value| { (value == "end of formula").then(|| "Fin externe".to_owned()) }
            ),
            "Imprévu : Fin externe"
        );
        assert_eq!(Language::Fr.tr_error_with("unexpected end of formula", |_| None, |_| None), "Imprévu : Fin legacy");
        set_test_catalog(&[]);
    }

    #[test]
    fn untranslated_text_falls_back_to_english() {
        let label = |key: &'static str| key.rsplit_once('|').map_or(key, |(_, label)| label);
        for (english, _) in ja::CORE {
            assert_eq!(Language::En.tr(english), label(english));
        }
        for language in Language::ALL {
            assert_eq!(language.tr("Sheet1!A1"), "Sheet1!A1");
            assert_eq!(language.tr("Not in any catalog|Untranslated"), "Untranslated");
        }
        // The Insert tab and the Insert command have different Russian names; elsewhere the tab
        // name is the plain label.
        assert_eq!(Language::Ru.tr_tab("Insert"), "Вставка");
        assert_eq!(Language::Ru.tr_tab_owned_with("Data", || None), Language::Ru.tr_tab("Data"));
        static CATALOGS: &craft_i18n::Embedded = &[("ru", "", "Tab\tInsert\tВставка из каталога\n")];
        let (i18n, problems) = craft_i18n::I18n::new(CATALOGS, &["ru"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(Language::Ru.tr_tab_owned_with("Insert", || external::translation_in(&i18n, Language::Ru, "Tab|Insert")), "Вставка из каталога");
        assert_eq!(Language::Ru.tr("Insert"), "Вставить");
        assert_eq!(Language::Ru.tr_tab("Data"), "Данные");
        assert_eq!(Language::Es.tr_tab("Insert"), Language::Es.tr("Insert"));
        assert_eq!(Language::En.tr_tab("Insert"), "Insert");
        // A `context|label` key shows only its label in English.
        assert_eq!(Language::En.tr("Page Layout|Orientation"), "Orientation");
        // Errors drop the `command `id`:` prefix before translating; an untranslated one stays whole.
        assert_eq!(
            Language::PtBr.tr_error_with("command `chart`: Select a chart first.", |_| None, |_| None),
            Language::PtBr.tr("Select a chart first.")
        );
        static ERROR_CATALOG: &craft_i18n::Embedded = &[("pt-br", "", "\tSelect a chart first.\tSelect a chart first.\n")];
        let (i18n, problems) = craft_i18n::I18n::new(ERROR_CATALOG, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(
            Language::PtBr.tr_error_with(
                "Select a chart first.",
                |message| external::message_translation_in(ERROR_CATALOG, Language::PtBr, message),
                |key| external::exact_translation_in(&i18n, Language::PtBr, key)
            ),
            "Select a chart first."
        );
        static IDENTITY_MESSAGE_CATALOG: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tSelect a chart first.\tSelect a chart first.\n")];
        let (i18n, problems) = craft_i18n::I18n::new(IDENTITY_MESSAGE_CATALOG, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        set_test_catalog(&[("Select a chart first.", "Selecione um gráfico.")]);
        assert_eq!(
            Language::PtBr.tr_error_with(
                "Select a chart first.",
                |message| external::message_translation_in(IDENTITY_MESSAGE_CATALOG, Language::PtBr, message),
                |key| external::exact_translation_in(&i18n, Language::PtBr, key)
            ),
            "Select a chart first."
        );
        static IDENTITY_TEMPLATE: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tunexpected {token}\tunexpected {token}\n")];
        let (i18n, problems) = craft_i18n::I18n::new(IDENTITY_TEMPLATE, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        set_test_catalog(&[("unexpected {token}", "LEGACY {token}")]);
        assert_eq!(
            Language::PtBr.tr_error_with(
                "unexpected A",
                |message| external::message_translation_in(IDENTITY_TEMPLATE, Language::PtBr, message),
                |key| external::exact_translation_in(&i18n, Language::PtBr, key)
            ),
            "unexpected A"
        );
        static UNREGISTERED_IDENTITY_TEMPLATE: &craft_i18n::Embedded = &[("pt-br", "", "@msg\tSelect {kind} first.\tSelect {kind} first.\n")];
        let (i18n, problems) = craft_i18n::I18n::new(UNREGISTERED_IDENTITY_TEMPLATE, &["pt-br"]);
        assert!(problems.is_empty(), "{problems:?}");
        set_test_catalog(&[("Select a chart first.", "Selecione um gráfico.")]);
        assert_eq!(
            Language::PtBr.tr_error_with(
                "Select a chart first.",
                |message| external::message_translation_in(UNREGISTERED_IDENTITY_TEMPLATE, Language::PtBr, message),
                |key| external::exact_translation_in(&i18n, Language::PtBr, key)
            ),
            "Select a chart first."
        );
        set_test_catalog(&[]);
        assert_eq!(Language::PtBr.tr_error_with("Sheet|Unknown failure", |_| None, |_| None), "Sheet|Unknown failure");
        assert_eq!(Language::PtBr.tr_error_with("Printer Office: permission denied", |_| None, |_| None), "Printer Office: permission denied");
        assert_eq!(Language::parse("xx"), None);
    }

    #[test]
    fn import_warning_templates_preserve_workbook_names_and_unknown_messages() {
        set_test_catalog(&[
            ("Open", "Ouvrir"),
            ("missing picture {target}", "Image manquante : {target}"),
            ("grouped shapes are not supported and were skipped", "Les formes groupées ne sont pas prises en charge."),
        ]);
        assert_eq!(Language::Fr.open_warning_with("missing picture logo{target}.png", |_| None, |_| None), "Image manquante : logo{target}.png");
        let suffix = " (xl/drawings/drawing1.xml, object 7)";
        assert_eq!(
            Language::Fr.open_warning_with(&format!("grouped shapes are not supported and were skipped{suffix}"), |_| None, |_| None),
            format!("Les formes groupées ne sont pas prises en charge.{suffix}")
        );
        assert_eq!(Language::Fr.open_warning_with("Archive|Open", |_| None, |_| None), "Archive|Open");
        assert_eq!(Language::Fr.open_warning_with("missing part xl/foo|Open", |_| None, |_| None), "missing part xl/foo|Open");
        assert_eq!(Language::Fr.open_warning_with("Archive|Impossible failure xyz", |_| None, |_| None), "Archive|Impossible failure xyz");
        assert_eq!(
            Language::En.open_warning_with(
                "an embedded object (SmartArt, OLE…) was skipped (xl/drawings/drawing1.xml, object 7)",
                |_| None,
                |_| None
            ),
            "an embedded object (SmartArt, OLE…) was skipped (xl/drawings/drawing1.xml, object 7)"
        );
        assert_eq!(Language::Fr.open_warning_with("Open", |_| None, |_| None), "Ouvrir");
        static CATALOGS: &craft_i18n::Embedded = &[("fr", "", "\tmissing picture {target}\tExterne : {target}\n")];
        let (i18n, problems) = craft_i18n::I18n::new(CATALOGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(
            Language::Fr.open_warning_with(
                "missing picture logo.png",
                |key| external::translation_in(&i18n, Language::Fr, key),
                |key| external::exact_translation_in(&i18n, Language::Fr, key)
            ),
            "Externe : logo.png"
        );
        static EXACT_WARNINGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\tmissing picture logo.png\tImage de logo précise\n@msg\tchart Quarterly has no supported plot and was skipped\tGraphique trimestriel ignoré\n",
        )];
        let (exact_warnings, problems) = craft_i18n::I18n::new(EXACT_WARNINGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        for (warning, expected) in [
            ("missing picture logo.png", "Image de logo précise"),
            ("chart Quarterly has no supported plot and was skipped", "Graphique trimestriel ignoré"),
        ] {
            assert_eq!(
                Language::Fr.open_warning_with(
                    warning,
                    |key| external::translation_in(&exact_warnings, Language::Fr, key),
                    |key| external::exact_translation_in(&exact_warnings, Language::Fr, key)
                ),
                expected
            );
        }
        static DRAWING_WARNINGS: &craft_i18n::Embedded = &[(
            "fr",
            "",
            "@msg\ta histogram, waterfall, treemap… chart without its chart part was skipped\tGraphique ignoré\n@msg\tgrouped shapes are not supported and were skipped\tFormes groupées ignorées\n",
        )];
        let (drawing_warnings, problems) = craft_i18n::I18n::new(DRAWING_WARNINGS, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        for (warning, expected) in [
            (
                "a histogram, waterfall, treemap… chart without its chart part was skipped (xl/drawings/drawing1.xml, object 7)",
                "Graphique ignoré (xl/drawings/drawing1.xml, object 7)",
            ),
            (
                "grouped shapes are not supported and were skipped (xl/drawings/drawing1.xml, object 7)",
                "Formes groupées ignorées (xl/drawings/drawing1.xml, object 7)",
            ),
        ] {
            assert_eq!(
                Language::Fr.open_warning_with(
                    warning,
                    |key| external::translation_in(&drawing_warnings, Language::Fr, key),
                    |key| external::exact_translation_in(&drawing_warnings, Language::Fr, key)
                ),
                expected
            );
        }
        static CONTEXTUAL: &craft_i18n::Embedded = &[("fr", "", "\tOpen\tOuvrir\n@msg\tOpen\tOuvrir\n")];
        let (contextual, problems) = craft_i18n::I18n::new(CONTEXTUAL, &["fr"]);
        assert!(problems.is_empty(), "{problems:?}");
        let warning = "missing part xl/foo|Open";
        assert_eq!(
            Language::Fr.open_warning_with(
                warning,
                |key| external::translation_in(&contextual, Language::Fr, key),
                |key| external::exact_translation_in(&contextual, Language::Fr, key)
            ),
            warning
        );
        set_test_catalog(&[]);
    }

    /// A catalog whose translations slip onto their neighbours' keys still covers every key, so
    /// check the shape of each translation against its English: placeholders survive, and a
    /// one-line label (a menu item, a tooltip) doesn't turn into a two-line ribbon label.
    #[test]
    fn translations_keep_the_shape_of_their_english() {
        let placeholders =
            |s: &str| s.split('{').skip(1).filter_map(|rest| rest.split_once('}').map(|(name, _)| name.to_string())).collect::<Vec<_>>();
        for language in Language::ALL {
            for (english, _) in ja::CORE {
                let label = english.rsplit_once('|').map_or(*english, |(_, label)| label);
                let text = language.tr(english);
                assert_eq!(placeholders(text), placeholders(label), "{language:?}: {english:?} => {text:?}");
                // Big ribbon buttons whose English fits on one line may still need two.
                if !label.contains('\n') && !["AutoSum", "PivotTable"].contains(english) {
                    assert!(!text.contains('\n'), "{language:?}: one-line {english:?} => {text:?}");
                }
            }
        }
    }

    /// The screen-reader names for the formula-bar controls must be translated in every catalog
    /// (no silent English fallback) and stay single-line labels.
    #[test]
    fn accessible_control_names_are_translated_in_every_catalog() {
        for key in ["Name Box", "Cell Editor", "Font Size", "Sheet Name", "Text Box"] {
            for language in Language::ALL {
                let shown = language.tr(key);
                assert!(!shown.contains('\n'), "{}: {key:?} is not a single-line label: {shown:?}", language.code());
                if language != Language::En {
                    assert_ne!(shown, key, "{} falls back to English for {key:?}", language.code());
                }
            }
        }
    }

    /// The right-drag fill menu's Linear Trend and Growth Trend have a row in every catalog, with
    /// no English fallback.
    #[test]
    fn trend_fill_labels_are_translated_in_every_catalog() {
        for key in ["Linear Trend", "Growth Trend"] {
            assert_eq!(Language::En.tr(key), key);
            for language in Language::ALL.into_iter().filter(|l| *l != Language::En) {
                let code = language.code();
                let shown = language.translation(key).unwrap_or_else(|| panic!("{code}: no row for {key:?}"));
                assert!(!shown.trim().is_empty() && !shown.contains('\n'), "{code}: bad translation of {key:?}: {shown:?}");
                assert_ne!(shown, key, "{code}: the row for {key:?} is still English");
            }
        }
    }

    /// The note under a validation list that was cut short is a sentence, not a feature name: a
    /// catalog without it shows the English sentence in the middle of a translated interface.
    #[test]
    fn the_cut_short_list_note_is_translated_in_every_catalog() {
        let key = crate::grid::editor::LIST_MORE_NOTE;
        for language in Language::ALL {
            let shown = language.tr(key);
            assert!(!shown.contains('\n'), "{}: {key:?} is not a single line: {shown:?}", language.code());
            if language != Language::En {
                assert_ne!(shown, key, "{} falls back to English for {key:?}", language.code());
            }
        }
    }

    /// The Custom Sort dialog's own strings have a row in every catalog (no silent English
    /// fallback), keep the `{letters}` placeholder, and read as plain English in English.
    #[test]
    fn custom_sort_strings_are_translated_in_every_catalog() {
        let keys = [
            "Sort by",
            "Then by",
            "My list has headers",
            "Cell Values",
            "Cell Color",
            "Font Color",
            "A to Z",
            "Z to A",
            "Add Level",
            "Delete Level",
            "Copy Level",
            "Move Up",
            "Move Down",
            "Order",
            "Sort On",
            "Sort|Column",
            "Column {letters}",
            "Smallest to Largest",
            "Largest to Smallest",
            "Close the Sort dialog before switching or changing worksheets.",
            "Return to the original worksheet to sort, or cancel.",
        ];
        for key in keys {
            let english = key.rsplit_once('|').map_or(key, |(_, label)| label);
            assert_eq!(Language::En.tr(key), english);
            for language in Language::ALL.into_iter().filter(|l| *l != Language::En) {
                let code = language.code();
                let shown = language.translation(key).unwrap_or_else(|| panic!("{code}: no row for {key:?}"));
                assert!(!shown.trim().is_empty() && !shown.contains('|'), "{code}: bad translation of {key:?}: {shown:?}");
                assert_eq!(shown.contains("{letters}"), key.contains("{letters}"), "{code}: placeholder of {key:?}: {shown:?}");
            }
        }
    }

    /// The fill-handle menus (the right-drag menu and the Auto Fill Options button) and the
    /// Home › Fill menu have a row in every catalog, with no silent English fallback (#4458).
    #[test]
    fn fill_menu_labels_are_translated_in_every_catalog() {
        let keys = [
            "Copy Cells",
            "Fill Series",
            "Fill Formatting Only",
            "Fill Without Formatting",
            "Fill Days",
            "Fill Weekdays",
            "Fill Months",
            "Fill Years",
            "Auto Fill Options",
            "Series…",
            "Down",
            "Up",
        ];
        for key in keys {
            assert_eq!(Language::En.tr(key), key);
            for language in Language::ALL.into_iter().filter(|l| *l != Language::En) {
                let code = language.code();
                let shown = language.translation(key).unwrap_or_else(|| panic!("{code}: no row for {key:?}"));
                assert!(!shown.trim().is_empty() && !shown.contains('\n'), "{code}: bad translation of {key:?}: {shown:?}");
                assert_ne!(shown, key, "{code}: the row for {key:?} is still English");
            }
        }
    }

    #[test]
    fn fill_puts_each_value_in_once() {
        // A value holding a placeholder (a macro named `{steps}`) is shown as it is.
        assert_eq!(fill("Ran macro “{name}” ({steps} steps)", &[("name", "{steps}"), ("steps", "3")]), "Ran macro “{steps}” (3 steps)");
        assert_eq!(fill("{a} and {b}, {a}", &[("a", "1")]), "1 and {b}, 1", "a placeholder without a value stays");
        assert_eq!(fill("{ unclosed", &[("unclosed", "x")]), "{ unclosed");
        assert_eq!(fill("50% {}", &[]), "50% {}");
        assert_eq!(Language::En.tr_fill("Sheets: {sheets}", &[("sheets", "Sheet1, Sheet2")]), "Sheets: Sheet1, Sheet2");
    }

    #[test]
    fn unfill_reads_back_what_fill_put_in() {
        assert_eq!(unfill("Expected '{expected}', got '{got}'", "Expected '}', got 'EOF'"), Some(vec![("expected", "}"), ("got", "EOF")]));
        assert_eq!(
            unfill("Mismatch: \\begin{{begin}} matched by \\end{{end}}", "Mismatch: \\begin{a} matched by \\end{b}"),
            Some(vec![("begin", "a"), ("end", "b")])
        );
        assert_eq!(unfill("{command} valid only here", "\\hline valid only here"), Some(vec![("command", "\\hline")]));
        assert_eq!(unfill("Undefined control sequence: {name}", "Undefined control sequence: \\foo"), Some(vec![("name", "\\foo")]));
        assert_eq!(unfill("Double superscript", "Double superscript"), Some(vec![]));
        // The last placeholder runs to the closing literal, so a longer message is read whole.
        assert_eq!(unfill("Invalid type '{type}'", "Invalid type 'a' after 'b'"), Some(vec![("type", "a' after 'b")]));
        assert_eq!(unfill("Expected '{expected}', got '{got}'", "Expected } here"), None);
        assert_eq!(unfill("Expected '{expected}'", "Expected 'x' later"), None);
        assert_eq!(unfill("Mismatched {command}", "Mismatch: x"), None);
    }

    /// The templates the UI translates first and fills in after (status bar, toasts, dialog
    /// notes and titles) keep their placeholders in every catalog, so no value goes missing.
    #[test]
    fn filled_in_templates_keep_their_placeholders() {
        let placeholders = |s: &str| {
            let mut names = s.split('{').skip(1).filter_map(|rest| rest.split_once('}').map(|(name, _)| name.to_string())).collect::<Vec<_>>();
            names.sort();
            names
        };
        for template in [
            "Circular References: {cell}",
            "Goal Seeking found a solution: {value}",
            "Width: {chars} ({pixels} pixels)",
            "Height: {points} ({pixels} pixels)",
            "Picture: {alt}",
            "Sheets: {sheets}",
            "Hidden: {sheets}",
            "Format Control: {name}",
            "Error at character {position}: {message}",
            "Saved macro “{name}” ({steps} step)",
            "Saved macro “{name}” ({steps} steps)",
            "without {key}: another macro took it while recording",
            "Macro “{name}” stopped: {message}",
            "Ran macro “{name}” ({steps} step)",
            "Ran macro “{name}” ({steps} steps)",
        ] {
            for language in Language::ALL {
                let text = language.tr(template);
                assert_eq!(placeholders(text), placeholders(template), "{}: {template:?} => {text:?}", language.code());
                assert!(!text.contains('\n'), "{}: {template:?} => {text:?}", language.code());
            }
        }
    }

    #[test]
    fn paste_special_add_and_text_to_columns_comma_have_their_own_keys() {
        // "Add" is also the Solver button and "Comma" also the cell style (Spanish Excel: Sumar
        // vs Agregar, Coma vs Millares), so the two dialog options are keyed by context. English
        // shows the plain label, and a catalog that translates the plain label translates the
        // keyed one too, so the dialog option doesn't fall back to English.
        for (keyed, plain) in [("Paste Special|Add", "Add"), ("Text to Columns|Comma", "Comma")] {
            assert_eq!(Language::En.tr(keyed), plain);
            for language in Language::ALL {
                let shown = language.tr(keyed);
                assert!(!shown.contains('|'), "{} shows a context prefix for {keyed}: {shown}", language.code());
                if language.tr(plain) != plain {
                    assert_ne!(shown, plain, "{} translates {plain:?} but not {keyed:?}", language.code());
                }
            }
        }
    }

    #[test]
    fn translations_never_show_the_context_prefix() {
        // `tr` returns a found translation as it is, so a catalog that keeps `context|` in its
        // value shows it on screen (File › Options read "Options|Général" in French).
        let keys = ja::CORE.iter().map(|(english, _)| *english).chain(["Options|General", "Options|Save", "Sheet Options|View"]);
        for english in keys {
            for language in Language::ALL {
                let shown = language.tr(english);
                assert!(!shown.contains('|'), "{} shows a context prefix for {english}: {shown}", language.code());
            }
        }
    }

    #[test]
    fn unknown_saved_language_keeps_the_other_preferences() {
        let ui: crate::UiState = serde_json::from_str(r#"{"dark": true, "language": "xx"}"#).unwrap();
        assert!(ui.dark);
        assert_eq!(ui.language, Language::En);
        let ui: crate::UiState = serde_json::from_str(r#"{"dark": true, "language": 7}"#).unwrap();
        assert!(ui.dark);
        let ui: crate::UiState = serde_json::from_str(r#"{"language": "ja"}"#).unwrap();
        assert_eq!(ui.language, Language::Ja);
        assert_eq!(crate::UiState::default().language, Language::En, "the default never reads the host locale");
        assert_eq!(saved_language(&serde_json::json!({"language": "ja"})), Some(Language::Ja));
        assert_eq!(saved_language(&serde_json::json!({"language": "xx"})), None);
        assert_eq!(saved_language(&serde_json::json!({})), None);
    }

    #[test]
    fn tags_reduce_to_supported_languages() {
        assert_eq!(Language::from_tag("ja-JP"), Some(Language::Ja));
        assert_eq!(Language::from_tag("en_US"), Some(Language::En));
        assert_eq!(Language::from_tag("es_MX"), Some(Language::Es));
        assert_eq!(Language::from_tag("el-GR"), Some(Language::El));
        assert_eq!(Language::from_tag("el_GR.UTF-8"), Some(Language::El));
        assert_eq!(Language::parse("el"), Some(Language::El));
        assert_eq!(Language::from_tag("zh-Hans-CN"), Some(Language::Zh));
        assert_eq!(Language::from_tag("ko-KR"), Some(Language::Ko));
        assert_eq!(Language::from_tag("RU_ru"), Some(Language::Ru));
        assert_eq!(Language::from_tag("de-DE"), Some(Language::De));
        assert_eq!(Language::from_tag("de_AT"), Some(Language::De));
    }

    #[test]
    fn tags_reduce_to_supported_languages_with_locale_suffixes() {
        assert_eq!(Language::from_tag("de-CH"), Some(Language::De));
        assert_eq!(Language::from_tag("pt-BR"), Some(Language::PtBr));
        assert_eq!(Language::parse("pt"), Some(Language::PtBr));
        assert_eq!(Language::parse("pt-br"), Some(Language::PtBr));
        assert_eq!(Language::from_tag("cs-CZ"), Some(Language::Cs));
        assert_eq!(Language::from_tag("cs_CZ.UTF-8"), Some(Language::Cs));
        assert_eq!(Language::parse("cs"), Some(Language::Cs));
        assert_eq!(Language::from_tag("fr-FR"), Some(Language::Fr));
        assert_eq!(Language::from_tag("fr_CA"), Some(Language::Fr));
        assert_eq!(Language::parse("fr"), Some(Language::Fr));
        assert_eq!(Language::from_tag("sr-Latn-RS"), Some(Language::Sr));
    }

    #[test]
    fn tags_reduce_to_other_supported_languages() {
        assert_eq!(Language::from_tag("sr-RS"), Some(Language::Sr));
        assert_eq!(Language::parse("sr"), Some(Language::Sr));
        assert_eq!(Language::from_tag("tr-TR"), Some(Language::Tr));
        assert_eq!(Language::from_tag("tr_TR.UTF-8"), Some(Language::Tr));
        assert_eq!(Language::parse("tr"), Some(Language::Tr));
        assert_eq!(Language::from_tag("pl-PL"), Some(Language::Pl));
        assert_eq!(Language::from_tag("pl_PL.UTF-8"), Some(Language::Pl));
        assert_eq!(Language::parse("pl"), Some(Language::Pl));
        assert_eq!(Language::from_tag("it-IT"), Some(Language::It));
        assert_eq!(Language::from_tag("it_CH.UTF-8"), Some(Language::It));
        assert_eq!(Language::parse("it"), Some(Language::It));
    }

    #[test]
    fn tags_reduce_to_remaining_supported_languages() {
        assert_eq!(Language::from_tag("uk-XX"), Some(Language::Uk));
        assert_eq!(Language::parse("uk"), Some(Language::Uk));
        assert_eq!(Language::from_tag("vi-VN"), Some(Language::Vi));
        assert_eq!(Language::parse("vi"), Some(Language::Vi));
        assert_eq!(Language::from_tag("nl-NL"), Some(Language::Nl));
        assert_eq!(Language::from_tag("nl_BE"), Some(Language::Nl));
        assert_eq!(Language::parse("nl"), Some(Language::Nl));
        assert_eq!(Language::from_tag("ro-RO"), Some(Language::Ro));
        assert_eq!(Language::from_tag("ro_MD.UTF-8"), Some(Language::Ro));
        assert_eq!(Language::parse("ro"), Some(Language::Ro));
    }
    #[test]
    fn an_unset_language_preference_is_english_until_the_app_applies_the_system_one() {
        // Deserializing never reads the host locale (tests stay deterministic); the desktop app
        // applies `Language::system()` itself when `ui.json` names no usable language.
        let restored: crate::UiState = serde_json::from_str("{}").unwrap();
        assert_eq!(restored.language, Language::En);
        assert_eq!(saved_language(&serde_json::json!({"language": "zh"})), Some(Language::Zh));
    }

    #[test]
    fn language_commands_switch_and_persist() {
        let mut app = crate::SheetApp::new(gridcraft_engine::Session::default(), Default::default());
        for language in Language::ALL {
            app.run("app.language.set", serde_json::json!({"language": language.code()})).unwrap();
            assert_eq!(app.ui.language, language);
            let restored: crate::UiState = serde_json::from_str(&serde_json::to_string(&app.ui).unwrap()).unwrap();
            assert_eq!(restored.language, language);
        }
        app.run("app.language.set", serde_json::json!({"code": "ja"})).unwrap();
        assert_eq!(app.ui.language, Language::Ja, "`code` is an alias for `language`");
        assert!(app.run("app.language.set", serde_json::json!({})).is_err(), "no language is an error, not a dialog");
        let unknown = app.run("app.language.set", serde_json::json!({"language": "xx"})).unwrap_err().to_string();
        for l in Language::ALL {
            assert!(unknown.contains(&format!("\"{}\"", l.code())), "the error lists {:?}: {unknown}", l.code());
        }
        app.run("app.language.english", serde_json::json!({})).unwrap();
        assert_eq!(app.ui.language, Language::En);
        for l in Language::ALL {
            assert_eq!(Language::parse(l.code()), Some(l));
        }
    }

    #[test]
    fn picker_lists_english_first_then_names_alphabetically() {
        let order = Language::for_picker();
        assert_eq!(order.first(), Some(&Language::En));
        assert_eq!(order.len(), Language::ALL.len());
        let keys: Vec<String> = order[1..].iter().map(|l| name_sort_key(l.name())).collect();
        assert!(keys.windows(2).all(|w| w[0] <= w[1]), "{keys:?}");
        assert_eq!(name_sort_key("Čeština"), "cestina");
    }
}
