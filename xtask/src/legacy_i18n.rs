//! Reads the existing production legacy catalog functions without depending on the UI crate.

#[path = "../../crates/ui-egui/src/i18n/cs.rs"]
mod cs;
#[path = "../../crates/ui-egui/src/i18n/de.rs"]
mod de;
#[path = "../../crates/ui-egui/src/i18n/el.rs"]
mod el;
#[path = "../../crates/ui-egui/src/i18n/es.rs"]
mod es;
#[path = "../../crates/ui-egui/src/i18n/fr.rs"]
mod fr;
#[path = "../../crates/ui-egui/src/i18n/it.rs"]
mod it;
#[path = "../../crates/ui-egui/src/i18n/ja.rs"]
mod ja;
#[path = "../../crates/ui-egui/src/i18n/ko.rs"]
mod ko;
#[path = "../../crates/ui-egui/src/i18n/nl.rs"]
mod nl;
#[path = "../../crates/ui-egui/src/i18n/pl.rs"]
mod pl;
#[path = "../../crates/ui-egui/src/i18n/pt.rs"]
mod pt;
#[path = "../../crates/ui-egui/src/i18n/ro.rs"]
mod ro;
#[path = "../../crates/ui-egui/src/i18n/ru.rs"]
mod ru;
#[path = "../../crates/ui-egui/src/i18n/sr.rs"]
mod sr;
#[path = "../../crates/ui-egui/src/i18n/tr.rs"]
mod tr;
#[path = "../../crates/ui-egui/src/i18n/uk.rs"]
mod uk;
#[path = "../../crates/ui-egui/src/i18n/vi.rs"]
mod vi;
#[path = "../../crates/ui-egui/src/i18n/zh.rs"]
mod zh;

pub fn translation(code: &str, key: &str) -> Option<&'static str> {
    match code {
        "cs" => cs::translate(key),
        "de" => de::translate(key),
        "el" => el::translate(key),
        "es" => es::translate(key),
        "fr" => fr::translate(key),
        "it" => it::translate(key),
        "ja" => ja::translate(key),
        "ko" => ko::translate(key),
        "nl" => nl::translate(key),
        "pl" => pl::translate(key),
        "pt" | "pt-br" => pt::translate(key),
        "ro" => ro::translate(key),
        "ru" => ru::translate(key),
        "sr" | "sr-latn" => sr::translate(key),
        "tr" => tr::translate(key),
        "uk" => uk::translate(key),
        "vi" => vi::translate(key),
        "zh" | "zh-hans" => zh::translate(key),
        _ => None,
    }
}
