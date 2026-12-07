//! `ui.dialog.confirm` runs a dialog's command with the parameters its OK button sends (#1459).

use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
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
fn go_to_special_dialog_applies_the_checked_formula_value_types() {
    let mut h = harness();
    for (cell, input) in [("A1", "constant"), ("B1", "=17"), ("B2", "=\"\""), ("B3", "=TRUE()"), ("B4", "=NA()")] {
        h.state_mut().run("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    h.state_mut().run("selection.set", json!({"range": "A1:C4"})).unwrap();
    h.state_mut().open_dialog("goToSpecial", json!({}));
    h.run_steps(6);
    assert!(h.query_by_role_and_label(Role::CheckBox, "Logical").is_none());
    h.get_by_role_and_label(Role::RadioButton, "Formulas").click();
    h.run_steps(6);
    for label in ["Numbers", "Logical", "Errors"] {
        h.get_by_role_and_label(Role::CheckBox, label).focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
    }
    h.get_by_label("   OK   ").click();
    h.run_steps(6);

    assert!(h.state().dialog.is_none());
    assert!(h.state().message.is_none());
    assert_eq!(h.state().session.active().unwrap().selection.a1(), "B2");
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
