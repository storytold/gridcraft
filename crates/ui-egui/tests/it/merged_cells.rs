//! Merged-cell edits must read and write the visible, top-left cell, and painting a merge must
//! hide its internal gridlines without covering the gridlines around it.

use egui::{Color32, Event, Key, Modifiers, PointerButton, Pos2, Shape};
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, RangeRef, Value};
use gridcraft_ui_egui::{SheetApp, grid::Geo};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness(input: &str) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("home.mergeCells", json!({"range": "A1:B2"})).unwrap();
    session.execute("cell.set", json!({"cell": "A1", "input": input})).unwrap();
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

fn cell_center(h: &Harness, cell: &str) -> Pos2 {
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    geo.cell_rect(sheet, CellRef::parse(cell).unwrap()).center()
}

fn click_cell(h: &mut Harness, cell: &str) {
    let pos = cell_center(h, cell);
    h.input_mut().events.extend([
        Event::PointerMoved(pos),
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ]);
    // The runtime takes one press per frame: the release arrives in the next frame, and the frame
    // after it shows what the click did.
    h.run_steps(3);
}

fn text(h: &mut Harness, text: &str) {
    h.input_mut().events.push(Event::Text(text.into()));
    h.run_steps(2);
}

fn key(h: &mut Harness, key: Key) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE });
    }
    h.run_steps(2);
}

fn value(h: &Harness, cell: &str) -> Value {
    h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap())
}

#[test]
fn typing_into_a_covered_cell_remains_visible_after_clicking_away() {
    let mut h = harness("");
    click_cell(&mut h, "B2");
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "B2");
    text(&mut h, "hello");
    click_cell(&mut h, "D4");

    assert!(h.state().editor.is_none());
    assert_eq!(value(&h, "A1"), Value::from("hello"), "the cell painted for the merge must contain the committed text");
    assert_eq!(value(&h, "B2"), Value::Empty, "editing a merge must not hide text in a covered cell");
    click_cell(&mut h, "B2");
    assert!(h.query_by_label("hello").is_some(), "the formula bar must show the merged content when a covered cell is selected");
}

#[test]
fn f2_and_double_click_edit_the_existing_merged_content() {
    let mut h = harness("before");
    click_cell(&mut h, "B2");
    key(&mut h, Key::F2);
    let editor = h.state().editor.as_ref().unwrap();
    assert_eq!(editor.cell.a1(), "A1");
    assert_eq!(editor.text, "before");
    text(&mut h, "!");
    key(&mut h, Key::Enter);
    assert_eq!(value(&h, "A1"), Value::from("before!"));

    click_cell(&mut h, "D4");
    click_cell(&mut h, "B2");
    click_cell(&mut h, "B2");
    let editor = h.state().editor.as_ref().unwrap();
    assert_eq!(editor.cell.a1(), "A1");
    assert_eq!(editor.text, "before!");
    text(&mut h, " again");
    click_cell(&mut h, "D4");
    assert_eq!(value(&h, "A1"), Value::from("before! again"));
    assert_eq!(value(&h, "B2"), Value::Empty);
}

fn paint_merge_without_fill() -> Harness {
    paint_merge_without_fill_at(100)
}

fn paint_merge_without_fill_at(zoom: u32) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("home.mergeCells", json!({"range": "B2:C2"})).unwrap();
    session.run("selection.set", json!({"range": "A1"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    if zoom != 100 {
        h.state_mut().run("view.zoom", json!({"percent": zoom})).unwrap();
    }
    h.run_steps(4);
    h
}

/// Checks the unfilled merge's white blanking rectangle against the gridlines around it and
/// returns the merge's rectangle: it must start where the top and left lines end, stop where the
/// bottom and right lines begin, and still cover the internal line between the columns (#3876).
fn assert_merge_blanking(h: &Harness) -> egui::Rect {
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    let merge = RangeRef::new(CellRef::parse("B2").unwrap(), CellRef::parse("C2").unwrap());
    let merge_rect = geo.range_rect(sheet, merge);
    // The gridline between rows 2 and 3 is painted on row 3's top edge, rounded like
    // `paint_gridlines` does.
    let line_y = geo.y(sheet, 2).round() - 0.5;
    let right_line_x = geo.x_end(sheet, 2).round() - 0.5;

    h.output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::LineSegment { points, .. }
                if (points[0].y - points[1].y).abs() < f32::EPSILON
                    && (points[0].y - line_y).abs() < 0.01
                    && points[0].x <= merge_rect.left()
                    && points[1].x >= merge_rect.right() =>
            {
                Some(())
            }
            _ => None,
        })
        .expect("the gridline under the merge must be painted");

    let white = h
        .output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Rect(r) if r.fill == Color32::WHITE && merge_rect.contains(r.rect.center()) => Some(r.rect),
            _ => None,
        })
        .expect("the unfilled merge must paint its white blanking rectangle");

    assert!(
        white.max.y <= line_y - 0.5 + 0.01,
        "the merge's white fill must end where the bottom gridline begins, not cover it: fill ends at {}, gridline centre at {line_y}",
        white.max.y
    );
    assert!(
        white.max.x <= right_line_x - 0.5 + 0.01,
        "the merge's white fill must end where the right gridline begins, not cover it: fill ends at {}, gridline centre at {right_line_x}",
        white.max.x
    );
    let edge = egui::pos2(merge_rect.min.x.round(), merge_rect.min.y.round());
    assert_eq!(white.min, edge, "the fill must start where the top and left gridlines end, so it covers neither them nor the internal lines");

    // The line between the merge's columns stays hidden.
    let internal_x = geo.x(sheet, 2).round() - 0.5;
    assert!(white.contains(egui::pos2(internal_x, merge_rect.center().y)), "the merge must still cover the gridline between its columns");

    merge_rect
}

/// A merge with no fill blanks its internal gridlines with white, but that rectangle must end
/// where the gridlines around the merge begin: it must not cover the line below it (#3876).
#[test]
fn unfilled_merge_keeps_the_gridline_at_its_bottom_edge() {
    assert_merge_blanking(&paint_merge_without_fill());
}

/// At a fractional zoom the merge's corner falls between pixels: the blanking must still start at
/// the rounded end of the top and left gridlines, as it does at 100%, or it covers half of them.
#[test]
fn unfilled_merge_keeps_the_gridlines_at_a_fractional_zoom() {
    let merge_rect = assert_merge_blanking(&paint_merge_without_fill_at(133));
    assert_ne!(
        merge_rect.min,
        egui::pos2(merge_rect.min.x.round(), merge_rect.min.y.round()),
        "the 133% zoom must put the merge's corner off the pixel grid for this test to mean anything"
    );
}

#[test]
fn formula_bar_reads_and_edits_the_merge_anchor_from_a_covered_cell() {
    let mut h = harness("formula bar text");
    click_cell(&mut h, "B2");
    h.get_by_label("formula bar text").click();
    h.run_steps(2);

    let editor = h.state().editor.as_ref().unwrap();
    assert!(editor.from_formula_bar);
    assert_eq!(editor.cell.a1(), "A1");
    assert_eq!(editor.text, "formula bar text");
    text(&mut h, " edited");
    key(&mut h, Key::Enter);
    assert_eq!(value(&h, "A1"), Value::from("formula bar text edited"));
    assert_eq!(value(&h, "B2"), Value::Empty);
    click_cell(&mut h, "D4");
    click_cell(&mut h, "B2");
    assert!(h.query_by_label("formula bar text edited").is_some());
}
