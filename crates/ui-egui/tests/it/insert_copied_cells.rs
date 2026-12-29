//! Worksheet header menus act on the selected rows or columns.

use egui::{Event, Modifiers, PointerButton, pos2};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::{SheetApp, grid};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness() -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [[1], [2], [3], [4]]})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    h
}

fn value(h: &Harness, cell: &str) -> Value {
    h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap())
}

fn right_click_row_header(h: &mut Harness, cell: &str) {
    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    let geo = grid::Geo::new(sh, app.grid.rect.unwrap(), app.view().scroll);
    let y = geo.cell_rect(sh, CellRef::parse(cell).unwrap()).center().y;
    let pos = pos2((geo.rect.left() + geo.cells.left()) / 2.0, y);
    h.input_mut().events.push(Event::PointerMoved(pos));
    h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Secondary, pressed: true, modifiers: Modifiers::NONE });
    h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Secondary, pressed: false, modifiers: Modifiers::NONE });
    // The runtime takes one press per frame: the release arrives in the next frame, and the frame
    // after it shows what the click did.
    h.run_steps(3);
}

#[test]
fn row_header_menu_inserts_copied_rows() {
    let mut h = harness();
    // Nothing copied: no entry.
    right_click_row_header(&mut h, "A3");
    assert!(h.state().grid.header_menu.is_some());
    assert!(h.query_by_label("Insert Copied Cells").is_none());
    h.state_mut().grid.header_menu = None;
    h.run_steps(2);

    h.state_mut().run("edit.copy", json!({"range": "1:1"})).unwrap();
    right_click_row_header(&mut h, "A3");
    h.get_by_label("Insert Copied Cells").click();
    h.run_steps(2);
    assert_eq!(value(&h, "A3"), Value::Number(1.0));
    assert_eq!(value(&h, "A4"), Value::Number(3.0));
    assert_eq!(value(&h, "A5"), Value::Number(4.0));
}

fn right_click_col_header(h: &mut Harness, cell: &str) {
    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    let geo = grid::Geo::new(sh, app.grid.rect.unwrap(), app.view().scroll);
    let x = geo.cell_rect(sh, CellRef::parse(cell).unwrap()).center().x;
    let pos = pos2(x, (geo.rect.top() + geo.cells.top()) / 2.0);
    h.input_mut().events.push(Event::PointerMoved(pos));
    h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Secondary, pressed: true, modifiers: Modifiers::NONE });
    h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Secondary, pressed: false, modifiers: Modifiers::NONE });
    // The runtime takes one press per frame: the release arrives in the next frame, and the frame
    // after it shows what the click did.
    h.run_steps(3);
}

/// As in Excel, the row and column header menus offer Format Cells… for the selected lines.
#[test]
fn header_menus_open_format_cells() {
    for rows in [true, false] {
        let mut h = harness();
        if rows {
            right_click_row_header(&mut h, "A3");
        } else {
            right_click_col_header(&mut h, "B1");
        }
        h.get_by_label("Format Cells…").click();
        h.run_steps(2);
        let app = h.state();
        assert_eq!(app.dialog.as_ref().map(|d| d.name()), Some("formatCells"), "rows: {rows}");
        let sel = app.session.active().unwrap().selection.a1();
        assert_eq!(sel, if rows { "3:3" } else { "B:B" });
    }
}

#[test]
fn header_menus_paste_values_across_the_selected_row_or_column() {
    for (selection, second_formula, blank) in [("1:1", "E1", "D1"), ("A:A", "A6", "A5")] {
        let mut h = harness();
        let app = h.state_mut();
        app.run("cell.set", json!({"cell": "A1", "input": "=1+1"})).unwrap();
        app.run("cell.set", json!({"cell": second_formula, "input": "=2+3"})).unwrap();
        app.run("cell.set", json!({"cell": "B2", "input": "outside selection"})).unwrap();
        app.run("home.numberFormat", json!({"range": "A1", "code": "0.00"})).unwrap();
        let formatted = app.run("cell.get", json!({"cell": "A1"})).unwrap();
        app.run("edit.copy", json!({"range": selection})).unwrap();

        if selection == "1:1" {
            right_click_row_header(&mut h, "A1");
        } else {
            right_click_col_header(&mut h, "A1");
        }
        h.get_by_label("Paste Special…").click();
        h.run_steps(3);
        assert!(h.state().grid.header_menu.is_none());
        assert_eq!(h.state().session.active().unwrap().selection.a1(), selection);
        h.get_by_label("Values (V)").click();
        h.run_steps(3);
        h.get_by_label_contains("OK").click();
        h.run_steps(3);

        let app = h.state_mut();
        assert!(app.dialog.is_none());
        for (address, expected) in [("A1", 2.0), (second_formula, 5.0)] {
            let cell = app.run("cell.get", json!({"cell": address})).unwrap();
            assert_eq!(cell["value"], json!(expected), "{selection} {address}");
            assert!(cell["formula"].is_null(), "{selection} {address} still contains a formula");
        }
        assert_eq!(app.run("cell.get", json!({"cell": "A1"})).unwrap()["style"], formatted["style"]);
        assert_eq!(app.run("cell.get", json!({"cell": blank})).unwrap()["type"], "empty");
        assert_eq!(app.run("cell.get", json!({"cell": "B2"})).unwrap()["value"], "outside selection");

        app.run("edit.undo", json!({})).unwrap();
        for (address, formula) in [("A1", "=1+1"), (second_formula, "=2+3")] {
            assert_eq!(app.run("cell.get", json!({"cell": address})).unwrap()["formula"], formula);
        }
    }
}
