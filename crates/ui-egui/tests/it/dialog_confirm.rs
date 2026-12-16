//! `ui.dialog.confirm` runs a dialog's command with the parameters its OK button sends (#1459).

use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::model::CfRule;
use gridcraft_ui_egui::SheetApp;
use gridcraft_ui_egui::control::{Outcome, handle};
use serde_json::{Value as Json, json};

fn harness() -> egui_kittest::Harness<'static, SheetApp> {
    crate::support::blank_harness(6)
}

fn control(h: &mut egui_kittest::Harness<'static, SheetApp>, method: &str, params: Json) -> Json {
    let ctx = h.ctx.clone();
    match handle(h.state_mut(), &ctx, method, &params) {
        Outcome::Done(v) => v,
        Outcome::Screenshot { .. } => json!(null),
    }
}

#[test]
fn confirming_a_highlight_cells_rule_adds_the_rule_like_ok() {
    let mut h = harness();
    h.state_mut().run("range.setValues", json!({"range": "A1", "values": [[1], [3]]})).unwrap();
    h.state_mut().run("selection.set", json!({"range": "A1:A2"})).unwrap();
    // Home › Conditional Formatting › Highlight Cells Rules › Greater Than…
    control(&mut h, "ui.dialog", json!({"name": "cfQuick", "type": "cellIs", "operator": "greaterThan", "title": "Greater Than"}));
    control(&mut h, "ui.dialog.set", json!({"field": "value", "value": "2"}));
    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(true), "{r}");
    assert!(h.state().dialog.is_none(), "the dialog closed");
    let sheet = h.state().session.active().unwrap().wb.active().unwrap();
    assert_eq!(sheet.cond_formats.len(), 1, "{:?}", sheet.cond_formats);
    let rule = &sheet.cond_formats[0].rule;
    assert!(matches!(rule, CfRule::CellIs { a, .. } if a == "2"), "{rule:?}");
}

#[test]
fn go_to_special_current_array_can_be_selected_from_the_keyboard() {
    let mut h = harness();
    h.state_mut().run("selection.set", json!({"range": "C1:C3"})).unwrap();
    h.state_mut().run("cell.set", json!({"cell": "C1", "input": "=20", "array": true})).unwrap();
    h.state_mut().run("selection.set", json!({"cell": "C2"})).unwrap();
    control(&mut h, "ui.dialog", json!({"name": "goToSpecial"}));
    h.run_steps(3);
    h.get_by_label("Current array").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Space);
    h.run_steps(2);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["kind"], "currentArray");
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(h.state().dialog.is_none());
    let state = h.state_mut().run("document.inspect", json!({})).unwrap();
    assert_eq!(state["selection"], "C1:C3");
    assert_eq!(state["activeCell"], "C2");
}

#[test]
fn confirming_text_to_columns_splits_on_the_ticked_delimiter() {
    let mut h = harness();
    h.state_mut().run("range.setValues", json!({"range": "A1", "values": [["a;b"], ["c;d"]]})).unwrap();
    h.state_mut().run("selection.set", json!({"range": "A1:A2"})).unwrap();
    control(&mut h, "ui.dialog", json!({"name": "textToColumns"}));
    control(&mut h, "ui.dialog.set", json!({"field": "semicolon", "value": true}));
    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(true), "{r}");
    let read = h.state_mut().run("sheet.read", json!({"range": "A1:B2"})).unwrap();
    assert_eq!(read["values"], json!([["a", "b"], ["c", "d"]]), "{read}");
}

#[test]
fn create_from_selection_rejects_a_non_boolean_edge_until_corrected() {
    let mut h = harness();
    h.state_mut().run("range.setValues", json!({"range": "A1:B1", "values": [["Revenue", 42]]})).unwrap();
    h.state_mut().run("selection.set", json!({"range": "A1:B1"})).unwrap();
    control(&mut h, "ui.dialog", json!({"name": "createFromSelection"}));
    control(&mut h, "ui.dialog.set", json!({"field": "top", "value": null}));
    control(&mut h, "ui.dialog.set", json!({"field": "left", "value": true}));

    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(false), "{r}");
    assert!(h.state().dialog.is_some());
    assert!(h.state().session.active().unwrap().wb.names.is_empty());

    control(&mut h, "ui.dialog.set", json!({"field": "top", "value": false}));
    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(true), "{r}");
    assert!(h.state().dialog.is_none());
    let names = &h.state().session.active().unwrap().wb.names;
    assert_eq!(names.len(), 1);
    assert_eq!(names[0].name, "Revenue");
    assert_eq!(names[0].formula, "Sheet1!$B$1:$B$1");
}
