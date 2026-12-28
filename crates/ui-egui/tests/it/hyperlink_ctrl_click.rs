//! Ctrl+click on a hyperlink cell follows the link (#1198), like a plain click does.

use egui::{Event, Modifiers, PointerButton, Pos2, Rect, Shape};
use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_ui_egui::{SheetApp, grid::Geo};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness() -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell": "B2", "input": "web"})).unwrap();
    session.execute("insert.link", json!({"cell": "B2", "target": "https://example.org/a"})).unwrap();
    session.execute("cell.set", json!({"cell": "B4", "input": "jump"})).unwrap();
    session.execute("insert.link", json!({"cell": "B4", "target": "Sheet1!F9"})).unwrap();
    session.execute("cell.set", json!({"cell": "B6", "input": "=HYPERLINK(\"#Sheet1!F11\", \"Go\")"})).unwrap();
    session.execute("home.alignRight", json!({"range": "B6"})).unwrap();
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

fn cell_rect(h: &Harness, cell: &str) -> Rect {
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    geo.cell_rect(sheet, CellRef::parse(cell).unwrap())
}

fn at_fraction(h: &Harness, cell: &str, fraction: f32) -> Pos2 {
    let r = cell_rect(h, cell);
    egui::pos2(r.left() + r.width() * fraction, r.center().y)
}

fn painted_label(h: &Harness, cell: &str, label: &str) -> Rect {
    let cell = cell_rect(h, cell);
    h.output()
        .shapes
        .iter()
        .find_map(|entry| {
            let Shape::Text(text) = &entry.shape else { return None };
            let visible = text.visual_bounding_rect().intersect(entry.clip_rect).intersect(cell);
            (text.galley.text() == label && visible.is_positive()).then_some(visible)
        })
        .expect("painted link label")
}

fn click_label(h: &mut Harness, cell: &str, label: &str, modifiers: Modifiers) {
    let pos = painted_label(h, cell, label).center();
    click(h, pos, modifiers);
}

fn click_at(h: &mut Harness, cell: &str, fraction: f32, modifiers: Modifiers) {
    let pos = at_fraction(h, cell, fraction);
    click(h, pos, modifiers);
}

fn press(h: &mut Harness, pos: Pos2, modifiers: Modifiers) {
    let before = h.state().session.active().unwrap().selection.active;
    h.input_mut().events.extend([
        Event::ModifiersChanged(modifiers),
        Event::PointerMoved(pos),
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers },
    ]);
    h.step();
    assert!(h.state().dialog.is_none(), "pressing must not open a link");
    assert_eq!(h.state().session.active().unwrap().selection.active, before, "pressing must not navigate to a link target");
}

fn release(h: &mut Harness, pos: Pos2, modifiers: Modifiers) {
    h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers });
    h.run_steps(3);
    h.input_mut().events.push(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}

fn click(h: &mut Harness, pos: Pos2, modifiers: Modifiers) {
    press(h, pos, modifiers);
    release(h, pos, modifiers);
}

#[test]
fn ctrl_click_on_a_web_link_asks_to_open_it() {
    let mut h = harness();
    click_label(&mut h, "B2", "web", Modifiers::COMMAND);
    let d = h.state().dialog.as_ref().expect("Ctrl+click on a web link opens the confirmation");
    assert_eq!(d.name, "openLink");
}

#[test]
fn ctrl_click_on_an_internal_link_goes_there() {
    let mut h = harness();
    click_label(&mut h, "B4", "jump", Modifiers::COMMAND);
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "F9");
}

#[test]
fn plain_click_still_follows() {
    let mut h = harness();
    click_label(&mut h, "B4", "jump", Modifiers::NONE);
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "F9");
}

#[test]
fn ctrl_click_beside_the_link_text_still_extends_the_selection() {
    let mut h = harness();
    click_at(&mut h, "B2", 0.9, Modifiers::NONE);
    click_at(&mut h, "B4", 0.9, Modifiers::COMMAND);
    let d = h.state().session.active().unwrap();
    let ranges: Vec<String> = d.selection.ranges.iter().map(|r| r.a1()).collect();
    assert_eq!(ranges, ["B2", "B4"], "the hyperlink cell joins the selection");
    assert!(h.state().dialog.is_none(), "no link was followed");
}

#[test]
fn ctrl_alt_click_on_the_link_text_still_extends_the_selection() {
    let mut h = harness();
    click_at(&mut h, "B2", 0.9, Modifiers::NONE);
    click_label(&mut h, "B4", "jump", Modifiers { alt: true, ..Modifiers::COMMAND });
    let d = h.state().session.active().unwrap();
    let ranges: Vec<String> = d.selection.ranges.iter().map(|r| r.a1()).collect();
    assert_eq!(ranges, ["B2", "B4"], "Ctrl+Alt+click adds the hyperlink cell to the selection");
    assert_eq!(d.selection.active.a1(), "B4", "the link was not followed");
    assert!(h.state().dialog.is_none(), "no link dialog");
}

#[test]
fn right_aligned_formula_hyperlink_follows_its_painted_label() {
    for modifiers in [Modifiers::NONE, Modifiers::COMMAND] {
        let mut h = harness();
        let pos = painted_label(&h, "B6", "Go").center();
        assert!(pos.x > at_fraction(&h, "B6", 0.8).x);
        click(&mut h, pos, modifiers);
        assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "F11");
    }
}

#[test]
fn dragging_off_a_hyperlink_label_selects_cells_without_following() {
    let mut h = harness();
    let label = painted_label(&h, "B2", "web").center();
    let end = at_fraction(&h, "C2", 0.5);
    press(&mut h, label, Modifiers::NONE);
    h.input_mut().events.push(Event::PointerMoved(end));
    h.step();
    assert!(h.state().dialog.is_none(), "dragging must not open the link");
    release(&mut h, end, Modifiers::NONE);
    let state = h.state();
    assert!(state.dialog.is_none(), "releasing a drag must not open the link");
    assert_eq!(state.session.active().unwrap().selection.current().a1(), "B2:C2");
}

#[test]
fn empty_space_beside_a_hyperlink_selects_the_cell() {
    for (cell, label) in [("B2", "web"), ("B6", "Go")] {
        for modifiers in [Modifiers::NONE, Modifiers::COMMAND] {
            let mut h = harness();
            let pointer = at_fraction(&h, cell, 0.55);
            assert!(!painted_label(&h, cell, label).contains(pointer));
            click(&mut h, pointer, modifiers);
            let state = h.state();
            assert_eq!(state.session.active().unwrap().selection.active.a1(), cell);
            assert!(state.dialog.is_none(), "empty space did not open the link");
        }
    }
}
