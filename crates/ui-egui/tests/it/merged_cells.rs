//! Merged-cell editing and painting.
//!
//! Edits started from any cell of a merge must read and write the merge's
//! stored top-left anchor. The rendering regression checks that, after an
//! AutoFilter hides some of a merge's rows, the anchor's label is painted
//! once over the rows that are still visible.

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Shape};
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
    crate::support::stepped_harness(session)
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
    assert!(h.state().editor.is_none(), "the first click only selects the merged cell");
    click_cell(&mut h, "B2");
    let editor = h.state().editor.as_ref().unwrap();
    assert_eq!(editor.cell.a1(), "A1");
    assert_eq!(editor.text, "before!");
    text(&mut h, " again");
    click_cell(&mut h, "D4");
    assert_eq!(value(&h, "A1"), Value::from("before! again"));
    assert_eq!(value(&h, "B2"), Value::Empty);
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

fn painted_label(h: &Harness, label: &str) -> Vec<Rect> {
    h.output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Text(text) if text.galley.text() == label => Some(text.visual_bounding_rect().intersect(clipped.clip_rect)),
            _ => None,
        })
        .filter(|rect| rect.is_positive())
        .collect()
}

fn assert_label_in(h: &Harness, label: &str, range: &str) {
    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    let geo = app.grid.geo.as_ref().unwrap();
    let region = geo.range_rect(sh, RangeRef::parse(range).unwrap());
    let ink = painted_label(h, label);
    assert_eq!(ink.len(), 1, "{label} must be painted once in {range}");
    assert!(region.contains_rect(ink[0]), "{label} is outside {range}: {:?} vs {region:?}", ink[0]);
}

#[test]
fn filtered_merges_paint_the_anchor_label_over_visible_rows() {
    let mut session = Session::new();
    session.new_workbook();
    session
        .execute(
            "range.setValues",
            json!({"range": "A1", "values": [
                ["Group", "Filter", "Witness"],
                ["Alpha", "Origin", "First alpha"],
                ["", "Middle", "Middle alpha"],
                ["", "End", "End alpha"],
                ["Beta", "Origin", "First beta"],
                ["", "Other", "Middle beta"],
                ["", "Middle", "End beta"]
            ]}),
        )
        .unwrap();
    for range in ["A2:A4", "A5:A7"] {
        session.execute("home.mergeCells", json!({"range": range})).unwrap();
    }
    // Keep the ordinary witness labels within their own cells.
    session.execute("home.columnWidth", json!({"cols": "C:C", "width": 96})).unwrap();
    session.execute("data.filter", json!({"range": "A1:C7"})).unwrap();
    let mut h = crate::common::os_harness(session, egui::os::OperatingSystem::Windows);

    assert_label_in(&h, "Alpha", "A2:A4");
    assert_label_in(&h, "Beta", "A5:A7");
    for (choice, alpha, beta, witness, witness_cell) in [
        ("Origin", "A2", Some("A5"), "First alpha", "C2"),
        ("Middle", "A3", Some("A7"), "Middle alpha", "C3"),
        ("End", "A4", None, "End alpha", "C4"),
    ] {
        h.state_mut().session.execute("data.filterBy", json!({"column": "B", "values": [choice]})).unwrap();
        h.run_steps(3);
        assert_label_in(&h, "Alpha", alpha);
        if let Some(beta) = beta {
            assert_label_in(&h, "Beta", beta);
        } else {
            assert!(painted_label(&h, "Beta").is_empty(), "a fully hidden merge paints no label");
        }
        assert_label_in(&h, witness, witness_cell);
        let sh = h.state().session.active().unwrap().wb.active().unwrap();
        assert_eq!(sh.row_height(1) > 0.0, choice == "Origin");
        assert_eq!(sh.row_height(4) > 0.0, choice == "Origin");
    }

    h.state_mut().session.execute("data.filterBy", json!({"column": "B", "clear": true})).unwrap();
    h.run_steps(3);
    assert_label_in(&h, "Alpha", "A2:A4");
    assert_label_in(&h, "Beta", "A5:A7");
    assert_label_in(&h, "Middle beta", "C6");
    let sh = h.state().session.active().unwrap().wb.active().unwrap();
    assert_eq!(sh.merges.iter().map(|range| range.a1()).collect::<Vec<_>>(), ["A2:A4", "A5:A7"]);
    assert_eq!(sh.value(CellRef::parse("A2").unwrap()), Value::from("Alpha"));
    assert_eq!(sh.value(CellRef::parse("A5").unwrap()), Value::from("Beta"));
}

/// When a merge's leading column is hidden its zero width puts the first visible column's left
/// edge on the merge's outer edge; the separator between A1 and the visible merge must stay.
#[test]
fn hidden_leading_merged_column_keeps_the_outer_gridline() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("home.mergeCells", json!({"range": "B1:C1"})).unwrap();
    session.execute("home.hideColumns", json!({"cols": "B:B"})).unwrap();
    let h = crate::support::stepped_harness(session);
    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    let geo = app.grid.geo.as_ref().unwrap();
    let c1 = geo.cell_rect(sh, CellRef::parse("C1").unwrap());
    let expected = geo.x(sh, 2).round() - 0.5;
    let found = h.output().shapes.iter().any(|s| match &s.shape {
        Shape::LineSegment { points, .. } => {
            (points[0].x - points[1].x).abs() <= 0.5
                && (points[0].x - expected).abs() <= 0.5
                && points[0].y.min(points[1].y) <= c1.top() + 0.5
                && points[0].y.max(points[1].y) >= c1.bottom() - 0.5
        }
        _ => false,
    });
    assert!(found, "the gridline at C1's left edge (the merge's outer edge) must span row 1: {c1:?} x={expected}");
}

/// When a merge's leading row is hidden its zero height puts the first visible row's top edge on
/// the merge's outer edge; the separator between row 1 and the visible merge must stay.
#[test]
fn hidden_leading_merged_row_keeps_the_outer_gridline() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("home.mergeCells", json!({"range": "A2:A3"})).unwrap();
    session.execute("home.hideRows", json!({"rows": "2:2"})).unwrap();
    let h = crate::support::stepped_harness(session);
    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    let geo = app.grid.geo.as_ref().unwrap();
    let a3 = geo.cell_rect(sh, CellRef::parse("A3").unwrap());
    let expected = geo.y(sh, 2).round() - 0.5;
    let found = h.output().shapes.iter().any(|s| match &s.shape {
        Shape::LineSegment { points, .. } => {
            (points[0].y - points[1].y).abs() <= 0.5
                && (points[0].y - expected).abs() <= 0.5
                && points[0].x.min(points[1].x) <= a3.left() + 0.5
                && points[0].x.max(points[1].x) >= a3.right() - 0.5
        }
        _ => false,
    });
    assert!(found, "the gridline at A3's top edge (the merge's outer edge) must span column A: {a3:?} y={expected}");
}
