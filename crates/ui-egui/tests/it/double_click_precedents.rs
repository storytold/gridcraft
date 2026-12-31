use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use gridcraft_engine::{Session, core::CellRef};
use gridcraft_ui_egui::{SheetApp, UiState, formula_bar::BarLayout, grid::Geo};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness(protect_source: bool) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("home.insertSheet", json!({"name": "Source"})).unwrap();
    session.execute("cell.set", json!({"cell": "B14", "input": "10"})).unwrap();
    if protect_source {
        session.execute("review.protectSheet", json!({"selectLockedCells": false})).unwrap();
    }
    session.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    for (cell, input) in [("A1", "=C5"), ("B1", "=Source!B14"), ("C1", "=1+2"), ("D1", "5"), ("C5", "7")] {
        session.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    session.execute("selection.set", json!({"cell": "E2"})).unwrap();
    crate::support::stepped_harness(session)
}

fn selected(h: &Harness) -> (usize, String) {
    let document = h.state().session.active().unwrap();
    (document.wb.active_sheet(), document.selection.active.a1())
}

fn click(h: &mut Harness, pos: Pos2) {
    h.input_mut().events.extend([
        Event::PointerMoved(pos),
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ]);
    h.run_steps(3);
}

fn click_cell(h: &mut Harness, cell: &str) {
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    let point = geo.cell_rect(sheet, CellRef::parse(cell).unwrap()).center();
    click(h, point);
}

#[test]
fn disabling_direct_cell_editing_selects_precedents_on_the_second_click() {
    for (cell, sheet, address) in [("A1", 0, "C5"), ("B1", 1, "B14"), ("C1", 0, "C1"), ("D1", 0, "D1")] {
        let mut h = harness(false);
        h.state_mut().run("options.editDirectlyInCells", json!({"on": false})).unwrap();
        assert_eq!(selected(&h), (0, "E2".into()));
        click_cell(&mut h, cell);
        assert_eq!(selected(&h), (0, cell.into()));
        assert!(h.state().editor.is_none());
        click_cell(&mut h, cell);
        assert_eq!(selected(&h), (sheet, address.into()));
        assert!(h.state().editor.is_none());
        assert!(h.state().message.is_none());
    }
}

#[test]
fn double_click_reports_a_protected_precedent_without_leaving_its_formula() {
    let mut h = harness(true);
    h.state_mut().run("options.editDirectlyInCells", json!({"on": false})).unwrap();
    click_cell(&mut h, "B1");
    assert_eq!(selected(&h), (0, "B1".into()));
    assert!(h.state().message.is_none(), "the first click only selects the formula");

    click_cell(&mut h, "B1");
    assert_eq!(selected(&h), (0, "B1".into()));
    assert!(h.state().editor.is_none());
    assert!(h.state().message.as_ref().is_some_and(|(_, m)| m.contains("does not allow selecting")));
}

#[test]
fn direct_editing_defaults_on_and_the_setting_keeps_other_entry_points() {
    let mut h = harness(false);
    assert!(serde_json::from_value::<UiState>(json!({})).unwrap().edit_directly_in_cells);
    click_cell(&mut h, "A1");
    click_cell(&mut h, "A1");
    assert_eq!(h.state().editor.as_ref().unwrap().text, "=C5");
    h.state_mut().cancel_edit();
    h.state_mut().run("options.editDirectlyInCells", json!({"on": false})).unwrap();
    assert!(!serde_json::from_value::<UiState>(serde_json::to_value(&h.state().ui).unwrap()).unwrap().edit_directly_in_cells);

    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key: Key::F2, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE });
    }
    h.run_steps(3);
    assert_eq!(h.state().editor.as_ref().unwrap().text, "=C5");
    h.state_mut().cancel_edit();
    h.run_steps(2);
    let layout = h.ctx.data(|data| data.get_temp::<BarLayout>(BarLayout::id())).unwrap();
    click(&mut h, layout.field.left_center() + egui::vec2(16.0, 0.0));
    let editor = h.state().editor.as_ref().unwrap();
    assert!(editor.from_formula_bar);
    assert_eq!(editor.text, "=C5");
}
