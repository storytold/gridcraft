//! Ctrl+Shift+= (or Ctrl with the numpad's +) and Ctrl+- on whole rows or columns insert or delete them at once, as in Excel;
//! any other selection opens the Insert or Delete dialog.

use egui::{Key, Modifiers};
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness(selection: &str) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [["a1", "b1"], ["a2", "b2"], ["a3", "b3"]]})).unwrap();
    session.execute("selection.set", json!({"range": selection})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    h
}

fn value(h: &Harness, a1: &str) -> Value {
    h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse(a1).unwrap())
}

fn press(h: &mut Harness, key: Key, shift: bool) {
    let modifiers = Modifiers { shift, ..Modifiers::COMMAND };
    h.key_press_modifiers(modifiers, key);
    h.run_steps(3);
}

#[test]
fn whole_rows_are_inserted_and_deleted_at_once() {
    let mut h = harness("2:2");
    press(&mut h, Key::Equals, true);
    assert!(h.state().dialog.is_none(), "no dialog for whole rows");
    assert!(value(&h, "A2").is_empty(), "a row was inserted above row 2");
    assert_eq!(value(&h, "A3"), Value::from("a2"));
    press(&mut h, Key::Minus, false);
    assert_eq!(value(&h, "A2"), Value::from("a2"), "and deleted again");
}

#[test]
fn whole_columns_are_inserted_and_deleted_at_once() {
    let mut h = harness("A:A");
    press(&mut h, Key::Equals, true);
    assert!(h.state().dialog.is_none(), "no dialog for whole columns");
    assert_eq!(value(&h, "B1"), Value::from("a1"));
    press(&mut h, Key::Minus, false);
    assert_eq!(value(&h, "A1"), Value::from("a1"));
}

#[test]
fn numpad_plus_inserts_without_shift() {
    let mut h = harness("2:2");
    press(&mut h, Key::Plus, false);
    assert!(h.state().dialog.is_none(), "no dialog for whole rows");
    assert!(value(&h, "A2").is_empty(), "a row was inserted above row 2");
    assert_eq!(value(&h, "A3"), Value::from("a2"));
}

#[test]
fn unshifted_equals_inserts_nothing() {
    let mut h = harness("2:2");
    press(&mut h, Key::Equals, false);
    assert_eq!(value(&h, "A2"), Value::from("a2"));
}

#[test]
fn other_selections_still_ask_which_way_to_shift() {
    let mut h = harness("A2:B2");
    press(&mut h, Key::Minus, false);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name().to_string()).as_deref(), Some("deleteCells"));
}

#[test]
fn delete_dialog_starts_on_the_selection_shape() {
    for (selection, shift) in [
        ("2:3", "row"),
        ("A:B", "column"),
        ("A2:B3", "up"),
        // Every selected area must agree; a mixed whole-line/cell-range selection keeps Shift up.
        ("2:2,5:5", "row"),
        ("A:A,C:C", "column"),
        ("A2:B2,5:5", "up"),
    ] {
        let mut h = harness(selection);
        h.state_mut().open_dialog("deleteCells", json!({}));
        h.run_steps(2);
        let d = h.state().dialog.as_ref().expect("the Delete dialog opens");
        assert_eq!(d.values.get("shift").and_then(|v| v.as_str()), Some(shift), "{selection}");
    }
}
