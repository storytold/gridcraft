use egui::{
    accesskit::{Live, Role},
    vec2,
};
use egui_kittest::kittest::{NodeT as _, Queryable};
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::SheetApp;
use gridcraft_ui_egui::i18n::Language;
use serde_json::json;

#[test]
fn grammar_review_is_opt_in_and_preserves_the_spelling_session() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell": "B2", "input": "Hello , world ."})).unwrap();
    session.execute("cell.set", json!({"cell": "B3", "input": "Fresh fresh start."})).unwrap();
    session.execute("cell.set", json!({"cell": "B4", "input": "A  clean sentence."})).unwrap();
    session.execute("selection.set", json!({"cell": "C3"})).unwrap();
    let mut app = crate::common::app(session);
    app.ui.language = Language::De;
    app.open_dialog("spelling", json!({}));
    let unavailable = json!({"error": "No dictionary is available on this system (GridCraft uses the system word list)."});
    app.dialog.as_mut().unwrap().result = Some(unavailable.clone());
    let mut h = crate::common::builder().with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    assert_eq!(h.state().dialog.as_ref().unwrap().name(), "spelling");
    let first = "B2 (1/4): Remove the space before the punctuation\nSuggestion: \",\"";
    assert!(h.query_by_label_contains("Remove the space before the punctuation").is_none());

    h.get_by_role_and_label(Role::Button, "Check English grammar").click();
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().name(), "spellingGrammar");
    let first = h.get_by_label(first).accesskit_node();
    assert_eq!(first.live(), Live::Polite);
    let status_id = first.id();
    assert!(h.query_by_label(r#"Suggestion: ",""#).is_none(), "there is no separate suggestion node");
    assert!(h.query_by_label("Add to Dictionary").is_none());
    assert!(h.query_by_label("Change All").is_none());
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.selection.a1(), "C3");
    assert_eq!(doc.wb.active().unwrap().value(CellRef::parse("B2").unwrap()), Value::text("Hello , world ."));

    // The English provider always returns a suggestion today. Clear only the last one to
    // exercise the dialog's optional-suggestion state after the real provider findings.
    let result = h.state_mut().dialog.as_mut().unwrap().result.as_mut().unwrap();
    assert_eq!(result["findings"][3]["cell"], "B4");
    assert_eq!(result["findings"][3]["suggestions"], json!([" "]));
    result["findings"][3]["suggestions"] = json!([]);

    for expected in [
        "B2 (2/4): Remove the space before the punctuation\nSuggestion: \".\"",
        "B3 (3/4): Repeated word: \"fresh\"\nSuggestion: \"Fresh\"",
        "B4 (4/4): Extra space",
        "No more grammar findings.",
    ] {
        h.get_by_role_and_label(Role::Button, "Weiter").click();
        h.run_steps(3);
        let status = h.get_by_label(expected).accesskit_node();
        assert_eq!(status.id(), status_id);
        assert_eq!(status.live(), Live::Polite);
    }
    assert!(h.query_by_label("Weiter").is_none());

    h.get_by_role_and_label(Role::Button, "Back to Spelling").click();
    h.run_steps(3);
    let spelling = h.state().dialog.as_ref().unwrap();
    assert_eq!(spelling.name(), "spelling");
    assert_eq!(spelling.result.as_ref(), Some(&unavailable));
}
