//! `ui.dialog.confirm` runs a dialog's command with the parameters its OK button sends (#1459).

use egui::accesskit::Role;
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::core::{CellRef, Value};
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
fn go_to_special_dialog_distinguishes_all_checked_from_none_checked() {
    let mut h = harness();
    h.state_mut().run("range.setValues", json!({"range": "A1:C3", "values": [["a", "x", 1], ["b", "x", 2], ["a", "y", 3]]})).unwrap();
    h.state_mut().run("cell.set", json!({"cell": "K1", "input": "=PIVOTBY(A1:A3,B1:B3,C1:C3,LAMBDA(x,SUM(x)))"})).unwrap();
    h.state_mut().run("cell.set", json!({"cell": "K8", "input": "=17"})).unwrap();
    let sheet = h.state().session.active().unwrap().wb.active().unwrap();
    let blank = CellRef::parse("K1").unwrap();
    assert!(sheet.cell(blank).unwrap().formula.is_some());
    assert_eq!(sheet.value(blank), Value::Empty);

    let open_formulas = |h: &mut egui_kittest::Harness<'static, SheetApp>| {
        h.state_mut().run("selection.set", json!({"range": "K1:K8"})).unwrap();
        h.state_mut().open_dialog("goToSpecial", json!({}));
        h.run_steps(6);
        h.get_by_role_and_label(Role::RadioButton, "Formulas").click();
        h.run_steps(6);
    };
    open_formulas(&mut h);
    h.get_by_label("   OK   ").click();
    h.run_steps(6);
    assert!(h.state().dialog.is_none());
    assert!(h.state().message.is_none());
    assert_eq!(h.state().session.active().unwrap().selection.a1(), "K1,K8");

    open_formulas(&mut h);
    for label in ["Numbers", "Text", "Logical", "Errors"] {
        h.get_by_role_and_label(Role::CheckBox, label).focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
    }
    h.get_by_label("   OK   ").click();
    h.run_steps(6);
    assert_eq!(h.state().message.as_ref().map(|(_, text)| text.as_str()), Some("No cells were found."));
    assert_eq!(h.state().session.active().unwrap().selection.a1(), "K1:K8");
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

#[test]
fn subtotal_dialog_replaces_the_earlier_totals_unless_unchecked() {
    let labels_after = |uncheck: bool| {
        let mut h = harness();
        h.state_mut().run("range.setValues", json!({"range": "A1", "values": [["Item", "Cost"], ["Food", 10], ["Food", 5]]})).unwrap();
        h.state_mut().run("data.subtotal", json!({"range": "A1:B3", "groupBy": "A", "columns": ["B"]})).unwrap();
        h.state_mut().run("selection.set", json!({"range": "A1:B5"})).unwrap();
        h.state_mut().open_dialog("subtotal", json!({}));
        let values = &mut h.state_mut().dialog.as_mut().unwrap().values;
        values.insert("function".into(), json!("count"));
        values.insert("columnsText".into(), json!("B"));
        h.run_steps(6);
        if uncheck {
            h.get_by_role_and_label(Role::CheckBox, "Replace current subtotals").click();
            h.run_steps(2);
        }
        h.get_by_label("   OK   ").click();
        h.run_steps(6);
        let sheet = h.state().session.active().unwrap().wb.active().unwrap();
        (3..8).map(|row| sheet.value(CellRef::new(row, 0)).display()).filter(|label| !label.is_empty()).collect::<Vec<_>>()
    };
    assert_eq!(labels_after(false), ["Food Count", "Grand Count"]);
    assert_eq!(labels_after(true), ["Food Count", "Food Total", "Grand Count", "Grand Total"]);
}
