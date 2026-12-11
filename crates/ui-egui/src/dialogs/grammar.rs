//! Read-only English grammar review, opened from Spelling.

use gridcraft_engine::Session;
use gridcraft_engine::core::{RangeRef, Value};
use gridcraft_engine::model::Sheet;

use super::{Dialog, Json, json};
use crate::i18n::Language;

const MAX_FINDINGS: usize = 500;

fn scan(sheet: &Sheet, scope: RangeRef) -> impl Iterator<Item = Json> + '_ {
    sheet
        .cells
        .iter_range(scope)
        .filter_map(|(at, cell)| {
            let Value::Text(text) = &cell.value else { return None };
            cell.formula.is_none().then_some((at, text))
        })
        .flat_map(|(at, text)| {
            craft_proof::check_grammar(text)
                .into_iter()
                .map(move |issue| json!({"cell": at.a1(), "message": issue.message, "suggestions": issue.suggestions}))
        })
}

pub(super) fn open(session: &Session) -> Option<Dialog> {
    let doc = session.active()?;
    let sheet = doc.wb.active()?;
    let scope = sheet.used_range().unwrap_or_else(|| RangeRef::cell(doc.selection.active));
    let mut findings: Vec<_> = scan(sheet, scope).take(MAX_FINDINGS + 1).collect();
    let truncated = findings.len() > MAX_FINDINGS;
    findings.truncate(MAX_FINDINGS);
    let mut dialog = Dialog::custom("spellingGrammar", "English grammar", json!({}));
    dialog.result = Some(json!({"sheet": sheet.name, "findings": findings, "truncated": truncated}));
    Some(dialog)
}

fn explanation(lang: Language, message: &str) -> &str {
    // Until the provider exposes a rule key, translate only its fixed explanations.
    // Other messages may contain literal worksheet text.
    match message {
        "Use \"an\" before a vowel sound" => lang.tr("Use \"an\" before a vowel sound"),
        "Use \"a\" before a consonant sound" => lang.tr("Use \"a\" before a consonant sound"),
        "Remove the space before the punctuation" => lang.tr("Remove the space before the punctuation"),
        "Extra space" => lang.tr("Extra space"),
        "Capitalize the first word of a sentence" => lang.tr("Capitalize the first word of a sentence"),
        _ => message,
    }
}

pub(super) fn show(lang: Language, ui: &mut egui::Ui, dialog: &mut Dialog, open: &mut bool) {
    if let Some(result) = &dialog.result {
        if let Some(sheet) = result["sheet"].as_str() {
            ui.label(sheet);
        }
        let findings = result["findings"].as_array().map(Vec::as_slice).unwrap_or_default();
        let issue = findings.get(dialog.list_index);
        let status = if let Some(issue) = issue {
            let status = lang.tr_fill(
                "{cell} ({current}/{total}): {message}",
                &[
                    ("cell", issue["cell"].as_str().unwrap_or_default()),
                    ("current", &(dialog.list_index + 1).to_string()),
                    ("total", &findings.len().to_string()),
                    ("message", explanation(lang, issue["message"].as_str().unwrap_or_default())),
                ],
            );
            if let Some(suggestion) = issue["suggestions"].get(0).and_then(Json::as_str) {
                format!("{status}\n{} {suggestion:?}", lang.tr("Suggestion:"))
            } else {
                status
            }
        } else if result["truncated"] == true {
            lang.tr("Reached the grammar review limit.").into()
        } else {
            lang.tr("No more grammar findings.").into()
        };
        let label = ui.push_id("grammar-review-status", |ui| ui.label(status)).inner;
        ui.ctx().accesskit_node_builder(label.id, |node| node.set_live(egui::accesskit::Live::Polite));

        if issue.is_some() && ui.button(lang.tr("Next")).clicked() {
            dialog.list_index += 1;
            ui.ctx().request_repaint();
        }
    }
    if ui.button(lang.tr("Back to Spelling")).clicked() {
        *open = false;
    }
}

#[cfg(test)]
mod tests {
    use gridcraft_engine::core::CellRef;

    use super::*;

    #[test]
    fn grammar_translates_fixed_explanations_and_keeps_opaque_text_literal() {
        let fixed = "Remove the space before the punctuation";
        let translated = "Entfernen Sie das Leerzeichen vor dem Satzzeichen";
        crate::i18n::set_test_catalog(&[(fixed, translated)]);
        let displayed = explanation(Language::De, fixed);
        crate::i18n::set_test_catalog(&[]);
        assert_eq!(displayed, translated);
        let raw = r#"Repeated word: "A|B""#;
        assert_eq!(explanation(Language::De, raw), raw);
    }

    #[test]
    fn grammar_checks_only_stored_text_in_the_scan_range() {
        let mut session = Session::new();
        session.new_workbook();
        let prose = "Caf\u{e9}  caf\u{e9} .";
        session.execute("range.setValues", json!({"range": "A1:B1", "values": [[prose, prose]]})).unwrap();
        session.execute("cell.set", json!({"cell": "A2", "input": format!("=\"{prose}\"")})).unwrap();
        session.execute("cell.set", json!({"cell": "A3", "input": "42"})).unwrap();
        session.execute("cell.set", json!({"cell": "A4", "input": "A clean sentence."})).unwrap();

        let sheet = session.active().unwrap().wb.active().unwrap();
        let formula = sheet.cell(CellRef::parse("A2").unwrap()).unwrap();
        assert!(formula.formula.is_some());
        assert_eq!(formula.value, Value::text(prose));
        let findings: Vec<_> = scan(sheet, RangeRef::parse("A1:A4").unwrap()).collect();
        assert_eq!(findings.len(), 3);
        assert!(findings.iter().all(|finding| finding["cell"] == "A1"));
        assert!(findings.iter().any(|finding| finding["message"].as_str().is_some_and(|msg| msg.contains("caf"))));
        assert!(findings.iter().any(|finding| finding["suggestions"].get(0).and_then(Json::as_str) == Some(".")));
    }
}
