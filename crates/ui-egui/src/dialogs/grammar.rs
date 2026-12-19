//! Read-only English grammar review, opened from Spelling.

use gridcraft_engine::Session;
use gridcraft_engine::core::Value;
use gridcraft_engine::model::Sheet;

use super::{Dialog, Json, json};
use crate::i18n::Language;

const MAX_FINDINGS: usize = 500;
const MAX_SCANNED_CELLS: usize = 10_000;
const MAX_TEXT_BYTES: usize = 512 * 1024;
const MAX_CELL_TEXT_BYTES: usize = 32 * 1024;

struct ScanResult {
    findings: Vec<Json>,
    findings_truncated: bool,
    incomplete: bool,
}

fn scan(sheet: &Sheet) -> ScanResult {
    scan_with_limits(sheet, MAX_SCANNED_CELLS, MAX_TEXT_BYTES, MAX_CELL_TEXT_BYTES)
}

fn scan_with_limits(sheet: &Sheet, max_scanned_cells: usize, max_text_bytes: usize, max_cell_text_bytes: usize) -> ScanResult {
    let mut findings = Vec::new();
    let mut scanned_text_bytes = 0;
    let mut incomplete = false;

    for (scanned_cells, (at, cell)) in sheet.cells.iter().enumerate() {
        if scanned_cells >= max_scanned_cells {
            incomplete = true;
            break;
        }

        let Value::Text(text) = &cell.value else { continue };
        if cell.formula.is_some() {
            continue;
        }
        if text.len() > max_cell_text_bytes || text.len() > max_text_bytes.saturating_sub(scanned_text_bytes) {
            incomplete = true;
            break;
        }
        scanned_text_bytes += text.len();

        for issue in craft_proof::check_grammar(text) {
            if findings.len() == MAX_FINDINGS {
                return ScanResult { findings, findings_truncated: true, incomplete };
            }
            findings.push(json!({"cell": at.a1(), "message": issue.message, "suggestions": issue.suggestions}));
        }
    }

    ScanResult { findings, findings_truncated: false, incomplete }
}

pub(super) fn open(session: &Session) -> Option<Dialog> {
    let doc = session.active()?;
    let sheet = doc.wb.active()?;
    let result = scan(sheet);
    let mut dialog = Dialog::custom("spellingGrammar", "English grammar", json!({}));
    dialog.result = Some(json!({
        "sheet": sheet.name,
        "findings": result.findings,
        "truncated": result.findings_truncated,
        "incomplete": result.incomplete,
    }));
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
        let mut status = if let Some(issue) = issue {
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
        } else if result["incomplete"] == true {
            lang.tr("Grammar review is incomplete because a scan limit was reached.").into()
        } else if result["truncated"] == true {
            lang.tr("Reached the grammar review limit.").into()
        } else {
            lang.tr("No more grammar findings.").into()
        };
        if result["incomplete"] == true && issue.is_some() {
            status.push('\n');
            status.push_str(lang.tr("Grammar review is incomplete because a scan limit was reached."));
        }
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
    fn grammar_checks_stored_text_on_the_active_sheet() {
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
        let findings = scan(sheet);
        assert_eq!(findings.findings.len(), 6);
        assert_eq!(findings.findings.iter().filter(|finding| finding["cell"] == "A1").count(), 3);
        assert_eq!(findings.findings.iter().filter(|finding| finding["cell"] == "B1").count(), 3);
        assert!(findings.findings.iter().any(|finding| finding["message"].as_str().is_some_and(|msg| msg.contains("caf"))));
        assert!(findings.findings.iter().any(|finding| finding["suggestions"].get(0).and_then(Json::as_str) == Some(".")));
        assert!(!findings.incomplete);
    }

    #[test]
    fn grammar_review_reports_work_limited_clean_sheet_as_incomplete() {
        let mut session = Session::new();
        session.new_workbook();
        session
            .execute(
                "range.setValues",
                json!({"range": "A1:A3", "values": [["A clean sentence."], ["Another clean sentence."], ["A final clean sentence."]]}),
            )
            .unwrap();
        let sheet = session.active().unwrap().wb.active().unwrap();
        let result = scan_with_limits(sheet, 2, MAX_TEXT_BYTES, MAX_CELL_TEXT_BYTES);
        assert!(result.findings.is_empty());
        assert!(result.incomplete);
        assert!(!result.findings_truncated);
    }

    #[test]
    fn grammar_review_skips_an_oversized_cell_without_checking_a_prefix() {
        let mut session = Session::new();
        session.new_workbook();
        let flagged_prefix = "Hello ,";
        let text = "Hello , world.";
        assert!(!craft_proof::check_grammar(flagged_prefix).is_empty());
        session.execute("cell.set", json!({"cell": "A1", "input": text})).unwrap();
        let sheet = session.active().unwrap().wb.active().unwrap();
        let result = scan_with_limits(sheet, 10, MAX_TEXT_BYTES, flagged_prefix.len());
        assert!(result.findings.is_empty());
        assert!(result.incomplete);
    }

    #[test]
    fn grammar_review_enforces_the_aggregate_text_byte_limit() {
        let mut session = Session::new();
        session.new_workbook();
        let first = "A clean sentence.";
        let second = "Hello , world.";
        session.execute("range.setValues", json!({"range": "A1:A2", "values": [[first], [second]]})).unwrap();
        let sheet = session.active().unwrap().wb.active().unwrap();
        let result = scan_with_limits(sheet, 10, first.len(), second.len());
        assert!(result.findings.is_empty());
        assert!(result.incomplete);
    }

    #[test]
    fn grammar_review_keeps_the_finding_limit_separate_from_scan_limits() {
        let mut session = Session::new();
        session.new_workbook();
        let text = "A apple. ".repeat(MAX_FINDINGS + 1);
        session.execute("cell.set", json!({"cell": "A1", "input": text})).unwrap();
        let sheet = session.active().unwrap().wb.active().unwrap();
        let result = scan_with_limits(sheet, 10, MAX_TEXT_BYTES, MAX_CELL_TEXT_BYTES);
        assert_eq!(result.findings.len(), MAX_FINDINGS);
        assert!(result.findings_truncated);
        assert!(!result.incomplete);
    }
}
