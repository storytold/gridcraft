use egui::{accesskit::Role, vec2};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

#[test]
fn grammar_review_is_opt_in_and_preserves_the_spelling_session() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell": "B2", "input": "Hello , world."})).unwrap();
    session.execute("selection.set", json!({"cell": "C3"})).unwrap();
    let mut app = crate::common::app(session);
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
    assert!(h.query_by_label("Remove the space before the punctuation").is_none());

    h.get_by_role_and_label(Role::Button, "Check English grammar").click();
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().name(), "spellingGrammar");
    assert!(h.query_by_label("Remove the space before the punctuation").is_some());
    assert!(h.query_by_label("Add to Dictionary").is_none());
    assert!(h.query_by_label("Change All").is_none());
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.selection.a1(), "C3");
    assert_eq!(doc.wb.active().unwrap().value(CellRef::parse("B2").unwrap()), Value::text("Hello , world."));

    h.get_by_role_and_label(Role::Button, "Back to Spelling").click();
    h.run_steps(3);
    let spelling = h.state().dialog.as_ref().unwrap();
    assert_eq!(spelling.name(), "spelling");
    assert_eq!(spelling.result.as_ref(), Some(&unavailable));
}
