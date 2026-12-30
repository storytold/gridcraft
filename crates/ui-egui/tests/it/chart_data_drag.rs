//! #4389 and #4390: a selected chart outlines its data in the sheet (series names red, category
//! labels purple, values blue), and dragging a corner of the values outline changes what the
//! chart plots, through real pointer input.

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Shape, vec2};
use gridcraft_engine::core::RangeRef;
use gridcraft_ui_egui::theme::Tokens;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, gridcraft_ui_egui::SheetApp>;

/// 10..50 down A1:A5 and 5s below them, charted from A1:A5, which stays the cell selection as
/// after Insert › Chart, so the fill handle sits on the outline's bottom-right corner.
fn fixture() -> (Harness, u32) {
    fixture_at("D3")
}

fn fixture_at(anchor: &str) -> (Harness, u32) {
    let mut session = crate::support::blank_session();
    let values: Vec<_> = [10, 20, 30, 40, 50, 5, 5, 5].iter().map(|v| json!([v])).collect();
    session.execute("range.setValues", json!({"range": "A1", "values": values})).unwrap();
    session.execute("selection.set", json!({"range": "A1:A5"})).unwrap();
    let chart = session.execute("insert.chart", json!({"type": "column", "at": anchor, "width": 300, "height": 200})).unwrap();
    let id = chart["chart"].as_u64().unwrap() as u32;
    let mut h = crate::support::stepped_harness(session);
    h.state_mut().select_object_id(Some(id));
    h.run_steps(2);
    (h, id)
}

fn values(h: &Harness) -> String {
    h.state().session.doc().unwrap().wb.active().unwrap().charts[0].series[0].values.clone()
}

/// On-screen rect of `range`.
fn rect(h: &Harness, range: &str) -> egui::Rect {
    let app = h.state();
    let sh = app.session.doc().unwrap().wb.active().unwrap();
    app.grid.geo.as_ref().unwrap().range_rect(sh, RangeRef::parse(range).unwrap())
}

fn hover(h: &mut Harness, at: Pos2) {
    h.input_mut().events.push(Event::PointerMoved(at));
    h.run_steps(2);
}

fn button(h: &mut Harness, at: Pos2, pressed: bool) {
    h.input_mut().events.push(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

/// Presses at `from` and moves to `to` in small steps, leaving the button down.
fn press_and_move(h: &mut Harness, from: Pos2, to: Pos2) {
    hover(h, from);
    button(h, from, true);
    press_and_move_on(h, from, to);
}

/// With the button already down, moves from `from` to `to` in small steps.
fn press_and_move_on(h: &mut Harness, from: Pos2, to: Pos2) {
    for i in 1..=8 {
        h.input_mut().events.push(Event::PointerMoved(from + (to - from) * (i as f32 / 8.0)));
        h.run_steps(1);
    }
}

#[test]
fn dragging_the_values_corner_extends_the_chart_data() {
    let (mut h, id) = fixture();
    assert_eq!(values(&h), "Sheet1!$A$1:$A$5");
    let corner = rect(&h, "A1:A5").right_bottom();
    hover(&mut h, corner);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::ResizeNwSe, "the corner shows a resize cursor, not the fill cross");
    // Three rows down from the corner, as the hand moves it.
    let target = rect(&h, "A8").right_bottom();
    press_and_move(&mut h, corner, target);
    // The outline previews the new block while the button is held; the chart is unchanged.
    let blue = Tokens::get(&h.ctx).ref_color(0, true);
    let preview = rect(&h, "A1:A8");
    let previewed = h.output().shapes.iter().any(|s| matches!(&s.shape, Shape::Rect(r) if r.rect == preview && r.stroke.color == blue));
    assert!(previewed, "the outline follows the pointer");
    assert_eq!(values(&h), "Sheet1!$A$1:$A$5");
    button(&mut h, target, false);
    assert_eq!(values(&h), "Sheet1!$A$1:$A$8", "the chart plots the dragged block");
    assert_eq!(h.state().selected_chart(), Some(id), "the chart stays selected");
    let a6 = h.state().session.doc().unwrap().wb.active().unwrap().value(gridcraft_engine::core::CellRef::parse("A6").unwrap());
    assert_eq!(a6, gridcraft_engine::core::Value::number(5.0), "the press did not drag the fill handle");
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(values(&h), "Sheet1!$A$1:$A$5", "one undo step puts the block back");
}

#[test]
fn dragging_the_top_corner_down_shrinks_the_chart_data() {
    let (mut h, _) = fixture();
    let corner = rect(&h, "A1:A5").left_top() + vec2(1.0, 1.0);
    let target = rect(&h, "A3").left_top() + vec2(1.0, 1.0);
    press_and_move(&mut h, corner, target);
    button(&mut h, target, false);
    assert_eq!(values(&h), "Sheet1!$A$3:$A$5");
}

/// #4391 review: a corner lies on the boundary of the next row and column, so reading the pointer
/// as is put a press on the bottom-right corner of A1:A5 in B6.
#[test]
fn a_drag_back_to_the_grabbed_corner_or_along_its_edge_keeps_the_other_axis() {
    // Away and back to the very point pressed: nothing changes.
    let (mut h, _) = fixture();
    let corner = rect(&h, "A1:A5").right_bottom();
    press_and_move(&mut h, corner, corner + vec2(40.0, 30.0));
    press_and_move_on(&mut h, corner + vec2(40.0, 30.0), corner);
    button(&mut h, corner, false);
    assert_eq!(values(&h), "Sheet1!$A$1:$A$5", "a release where the press was leaves the data alone");
    // Straight down the right edge of column A: rows only, no column B.
    let (mut h, _) = fixture();
    let corner = rect(&h, "A1:A5").right_bottom();
    let target = rect(&h, "A6").right_bottom();
    press_and_move(&mut h, corner, target);
    button(&mut h, target, false);
    assert_eq!(values(&h), "Sheet1!$A$1:$A$6");
}

/// #4391 review: the drag read the pointer from the middle of the grabbed row, so with a tall
/// row 5 the pointer could reach the bottom of a short row 6 and the block stayed at A1:A5.
#[test]
fn a_drag_past_rows_of_unequal_height_follows_the_rows_under_the_pointer() {
    let (mut h, _) = fixture();
    h.state_mut().run("home.rowHeight", json!({"rows": "5:5", "height": 120})).unwrap();
    h.run_steps(2);
    let corner = rect(&h, "A1:A5").right_bottom();
    let row6 = rect(&h, "A6");
    assert!(rect(&h, "A5").height() > 3.0 * row6.height(), "row 5 is much taller than row 6");
    // Short of the middle of row 6 the edge stays on row 5's bottom gridline.
    let short = corner + vec2(0.0, row6.height() * 0.4);
    press_and_move(&mut h, corner, short);
    assert!(values_outline_at(&h, "A1:A5"));
    // At the bottom of row 6 the block takes row 6, in the preview and on release.
    let target = row6.right_bottom();
    press_and_move_on(&mut h, short, target);
    assert!(values_outline_at(&h, "A1:A6"), "the preview takes row 6");
    button(&mut h, target, false);
    assert_eq!(values(&h), "Sheet1!$A$1:$A$6");
}

#[test]
fn escape_cancels_a_values_drag() {
    let (mut h, _) = fixture();
    let corner = rect(&h, "A1:A5").right_bottom();
    let target = rect(&h, "A8").right_bottom();
    press_and_move(&mut h, corner, target);
    h.key_press(Key::Escape);
    h.run_steps(2);
    button(&mut h, target, false);
    assert_eq!(values(&h), "Sheet1!$A$1:$A$5");
}

/// Whether the last frame stroked `range` in the values blue.
fn values_outline_at(h: &Harness, range: &str) -> bool {
    let blue = Tokens::get(&h.ctx).ref_color(0, true);
    let want = rect(h, range);
    h.output().shapes.iter().any(|s| matches!(&s.shape, Shape::Rect(r) if r.rect == want && r.stroke.color == blue))
}

#[test]
fn a_release_in_the_same_frame_as_the_last_move_takes_the_release_position() {
    let (mut h, _) = fixture();
    let (corner, a6, end) = (rect(&h, "A1:A5").right_bottom(), rect(&h, "A6").right_bottom(), rect(&h, "A8").right_bottom());
    press_and_move(&mut h, corner, a6);
    // The pointer reaches A8 and the button goes up within one frame.
    h.input_mut().events.push(Event::PointerMoved(end));
    h.input_mut().events.push(Event::PointerButton { pos: end, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert_eq!(values(&h), "Sheet1!$A$1:$A$8");
}

/// A command that changes the chart's data while the button is held (the control channel runs
/// between frames) makes the drag stale: releasing must not put the dragged block over it,
/// whether the pointer moves on first or is released straight away.
#[test]
fn a_chart_data_change_during_the_drag_is_not_overwritten_by_the_release() {
    for move_on in [true, false] {
        let (mut h, id) = fixture();
        let (corner, a7, a8) = (rect(&h, "A1:A5").right_bottom(), rect(&h, "A7").right_bottom(), rect(&h, "A8").right_bottom());
        press_and_move(&mut h, corner, a7);
        h.state_mut().session.execute("chart.setValuesRange", json!({"chart": id, "range": "A2:A4"})).unwrap();
        if move_on {
            press_and_move_on(&mut h, a7, a8);
        }
        button(&mut h, if move_on { a8 } else { a7 }, false);
        assert_eq!(values(&h), "Sheet1!$A$2:$A$4", "the newer data stays (pointer moved on: {move_on})");
        assert!(!values_outline_at(&h, "A1:A8") && !values_outline_at(&h, "A1:A7"), "no stale preview is left (pointer moved on: {move_on})");
    }
}

#[test]
fn escape_with_ctrl_held_still_cancels_a_values_drag() {
    let (mut h, _) = fixture();
    let (corner, target) = (rect(&h, "A1:A5").right_bottom(), rect(&h, "A8").right_bottom());
    press_and_move(&mut h, corner, target);
    h.input_mut().events.push(Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::CTRL });
    h.run_steps(2);
    button(&mut h, target, false);
    assert_eq!(values(&h), "Sheet1!$A$1:$A$5");
}

#[test]
fn the_preview_stays_while_the_drag_scrolls_the_chart_away() {
    let (mut h, _) = fixture();
    // Column A stays in a frozen pane while the chart in D:H scrolls off to the left.
    h.state_mut().run("view.freezePanes", json!({"cell": "B1"})).unwrap();
    h.run_steps(2);
    let (corner, target) = (rect(&h, "A1:A5").right_bottom(), rect(&h, "A8").right_bottom());
    press_and_move(&mut h, corner, target);
    assert!(values_outline_at(&h, "A1:A8"));
    h.state_mut().view_mut().unwrap().scroll.x = 3000.0;
    h.run_steps(2);
    assert!(values_outline_at(&h, "A1:A8"), "the dragged block is still previewed");
    // The exact split is the frozen edge, but the next pane still takes its own cells.
    let across = target + vec2(20.0, 0.0);
    press_and_move_on(&mut h, target, across);
    assert!(matches!(h.state().grid.drag, gridcraft_ui_egui::grid::Drag::ChartData { to: Some(r), .. } if r.end.col > 0));
    press_and_move_on(&mut h, across, target);
    assert!(matches!(h.state().grid.drag, gridcraft_ui_egui::grid::Drag::ChartData { to: Some(r), .. } if r == RangeRef::parse("A1:A8").unwrap()));
    // The paint pass precedes pointer interaction; the next frame shows the latest preview.
    h.step();
    assert!(values_outline_at(&h, "A1:A8"), "returning to the split snaps to the frozen edge");
    button(&mut h, target, false);
    assert_eq!(values(&h), "Sheet1!$A$1:$A$8");
}

#[test]
fn a_scrolling_chart_corner_at_the_split_stays_in_the_scrolling_pane() {
    let (mut h, id) = fixture_at("J3");
    h.state_mut().run("chart.setValuesRange", json!({"chart": id, "range": "E1:E5"})).unwrap();
    h.state_mut().run("view.freezePanes", json!({"cell": "B1"})).unwrap();
    let scroll = {
        let sh = h.state().session.doc().unwrap().wb.active().unwrap();
        (sh.col_left(4) - sh.col_left(1)) as f32
    };
    h.state_mut().view_mut().unwrap().scroll.x = scroll;
    h.run_steps(2);
    // E is the first scrolling column. Start just inside its side of the split so the
    // frozen-edge rounding allowance must not claim this drag.
    let corner = rect(&h, "E1:E5").left_bottom() + vec2(0.005, 0.0);
    let target = rect(&h, "E8").left_bottom() + vec2(0.005, 0.0);
    let app = h.state();
    let g = app.grid.geo.as_ref().unwrap();
    let sh = app.session.doc().unwrap().wb.active().unwrap();
    assert!((corner.x - g.cells.left() - g.frozen_w).abs() <= 0.01);
    assert!(gridcraft_ui_egui::chartview::hit(app, g, sh, corner).is_none());
    assert!(gridcraft_ui_egui::chartview::chart_data_handle(app, g, sh, corner).is_some());
    press_and_move(&mut h, corner, target);
    assert!(matches!(h.state().grid.drag, gridcraft_ui_egui::grid::Drag::ChartData { .. }));
    button(&mut h, target, false);
    assert_eq!(values(&h), "Sheet1!$E$1:$E$8");
}

#[test]
fn a_corner_hidden_under_frozen_rows_cannot_be_grabbed() {
    let mut session = crate::support::blank_session();
    let values: Vec<_> = (1..=12).map(|v| json!([v])).collect();
    session.execute("range.setValues", json!({"range": "A1", "values": values})).unwrap();
    session.execute("selection.set", json!({"range": "A5:A8"})).unwrap();
    let chart = session.execute("insert.chart", json!({"type": "column", "at": "D2", "width": 300, "height": 200})).unwrap();
    session.execute("view.freezePanes", json!({"cell": "A4"})).unwrap();
    let mut h = crate::support::stepped_harness(session);
    h.state_mut().select_object_id(Some(chart["chart"].as_u64().unwrap() as u32));
    // Scroll two rows, so the top of row 5 lies under the frozen rows 1-3.
    let two_rows = {
        let sh = h.state().session.doc().unwrap().wb.active().unwrap().clone();
        (sh.row_top(5) - sh.row_top(3)) as f32
    };
    h.state_mut().view_mut().unwrap().scroll.y = two_rows;
    h.run_steps(2);
    let app = h.state();
    let sh = app.session.doc().unwrap().wb.active().unwrap();
    let geo = app.grid.geo.as_ref().unwrap();
    let block = geo.range_rect(sh, RangeRef::parse("A5:A8").unwrap());
    let hidden = block.left_top();
    let frozen_bottom = geo.y(sh, 2) + sh.row_height(2) as f32 * geo.z;
    assert!(geo.cells.contains(hidden) && hidden.y + 4.0 < frozen_bottom, "the top corner lies over the frozen rows: {hidden:?} {frozen_bottom}");
    assert!(gridcraft_ui_egui::chartview::chart_data_handle(app, geo, sh, hidden).is_none(), "a hidden corner is not a handle");
    assert!(gridcraft_ui_egui::chartview::chart_data_handle(app, geo, sh, block.right_bottom()).is_some(), "a visible corner still is");
}

fn outline_count(h: &Harness, range: &str, color: egui::Color32) -> usize {
    let want = rect(h, range);
    h.output()
        .shapes
        .iter()
        .filter(|s| matches!(&s.shape, Shape::Rect(r) if r.rect == want && r.stroke.color == color && r.stroke.width == 1.5))
        .count()
}

fn separated_columns(kind: &str) -> (Harness, u32) {
    let mut session = crate::support::blank_session();
    session.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    session.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    session.execute("range.setValues", json!({"range": "A1", "values": [["", "Y1", "Y2"], [1, 10, 20], [2, 11, 21], [3, 12, 22]]})).unwrap();
    session.execute("range.setValues", json!({"range": "D2", "values": [[7], [8], [9]]})).unwrap();
    let result = session.execute("insert.chart", json!({"type": kind, "subtype": "lines", "range": "A1:C4", "at": "F2"})).unwrap();
    let id = result["chart"].as_u64().unwrap() as u32;
    // An imported chart has a gap between the two Y columns.
    let wb = std::sync::Arc::make_mut(&mut session.doc_mut().unwrap().wb);
    let chart = &mut wb.sheet_mut(0).unwrap().charts[0];
    chart.series[1].values = "Sheet1!$D$2:$D$4".into();
    chart.source = None;
    let mut h = crate::support::stepped_harness(session);
    h.state_mut().select_object_id(Some(id));
    h.run_steps(2);
    (h, id)
}

#[test]
fn separate_columns_keep_their_values_outlines_without_treating_labels_as_x() {
    let (h, _) = separated_columns("column");
    assert!(values_outline_at(&h, "B2:B4"));
    assert!(values_outline_at(&h, "D2:D4"));
    assert_eq!(outline_count(&h, "A2:A4", Tokens::get(&h.ctx).ref_color(2, true)), 0);
}

#[test]
fn separate_scatter_series_outline_shared_and_independent_x_without_handles() {
    let (mut h, id) = separated_columns("scatter");
    let purple = Tokens::get(&h.ctx).ref_color(2, true);
    let blue = Tokens::get(&h.ctx).ref_color(0, true);
    assert_eq!(outline_count(&h, "A2:A4", purple), 1);
    assert_eq!(outline_count(&h, "B2:B4", blue), 1);
    assert_eq!(outline_count(&h, "D2:D4", blue), 1);
    assert_eq!(outline_count(&h, "B2:D4", blue), 0);
    // The second X can coincide with the first series' Y.
    h.state_mut().run("chart.setScatterSeriesX", json!({"chart": id, "series": 1, "xRange": "B2:B4"})).unwrap();
    h.run_steps(2);
    assert_eq!(outline_count(&h, "A2:A4", purple), 1);
    assert_overlapping_outlines(&h, "B2:B4", "B2:B4", false);
    // A horizontal X crosses both separated columns. Its endpoint shares D4 with Y.
    h.state_mut().run("chart.setScatterSeriesX", json!({"chart": id, "series": 1, "xRange": "B4:D4"})).unwrap();
    h.run_steps(2);
    assert_overlapping_outlines(&h, "B4:D4", "D2:D4", false);
    assert_eq!(outline_count(&h, "B2:B4", blue), 1);
    assert_eq!(outline_count(&h, "A2:A4", purple), 1, "adjacent columns stay flush");
    h.state_mut().run("chart.setScatterSeriesX", json!({"chart": id, "series": 0, "xRange": "D3:D5"})).unwrap();
    h.run_steps(2);
    assert_overlapping_outlines(&h, "D3:D5", "D2:D4", false);
    h.state_mut().run("chart.setScatterSeriesX", json!({"chart": id, "series": 0, "xRange": "A2:A4"})).unwrap();
    h.state_mut().run("chart.setScatterSeriesX", json!({"chart": id, "series": 1, "xRange": "Other!E2:E4"})).unwrap();
    h.run_steps(2);
    assert_eq!(outline_count(&h, "E2:E4", purple), 0);
    assert_eq!(outline_count(&h, "A2:A4", purple), 1);
    assert_eq!(outline_count(&h, "B2:B4", blue), 1);
    assert_eq!(outline_count(&h, "D2:D4", blue), 1);
}

fn assert_overlapping_outlines(h: &Harness, x_range: &str, y_range: &str, draggable: bool) -> (egui::Rect, egui::Rect) {
    let block = rect(h, y_range);
    let purple = Tokens::get(&h.ctx).ref_color(2, true);
    let blue = Tokens::get(&h.ctx).ref_color(0, true);
    let shapes = &h.output().shapes;
    let stroke = |bounds: egui::Rect, color: egui::Color32| {
        shapes
            .iter()
            .position(|s| matches!(&s.shape, Shape::Rect(r) if r.rect == bounds && r.stroke.color == color && r.stroke.width == 1.5))
            .unwrap()
    };
    let inset = rect(h, x_range).shrink(2.0);
    let x = stroke(inset, purple);
    let y = stroke(block, blue);
    assert!(x < y);
    let corner = block.right_bottom();
    let handle = shapes.iter().position(|s| matches!(&s.shape, Shape::Rect(r) if r.rect.center() == corner && r.fill == blue));
    assert_eq!(handle.is_some(), draggable);
    assert!(handle.is_none_or(|i| i > y));
    assert!(!shapes.iter().any(|s| matches!(&s.shape, Shape::Rect(r) if r.rect.center() == corner && r.fill == purple)));
    let app = h.state();
    let sh = app.session.doc().unwrap().wb.active().unwrap();
    let geo = app.grid.geo.as_ref().unwrap();
    assert_eq!(gridcraft_ui_egui::chartview::chart_data_handle(app, geo, sh, corner).is_some(), draggable);
    (inset, shapes[x].clip_rect)
}

#[test]
fn coincident_scatter_x_stays_visible_while_the_y_handle_moves_away() {
    let mut session = crate::support::blank_session();
    session.execute("range.setValues", json!({"range": "A1", "values": [[1, 10], [2, 11], [3, 12], [4, 13]]})).unwrap();
    let result = session.execute("insert.chart", json!({"type": "scatter", "range": "A1:B3", "at": "F2"})).unwrap();
    let id = result["chart"].as_u64().unwrap() as u32;
    session.execute("chart.setScatterSeriesX", json!({"chart": id, "series": 0, "xRange": "B1:B3"})).unwrap();
    let mut h = crate::support::stepped_harness(session);
    h.state_mut().select_object_id(Some(id));
    h.run_steps(2);
    // In this unsplit sheet the clip must cover the entire inside stroke, even during a drag.
    let check = |h: &Harness, y_range: &str| {
        let (inset, clip) = assert_overlapping_outlines(h, "B1:B3", y_range, true);
        assert!(clip.contains_rect(inset), "the X outline is clipped while Y spans {y_range}");
    };
    check(&h, "B1:B3");
    let start = rect(&h, "B3").right_bottom();
    let end = rect(&h, "B4").right_bottom();
    press_and_move(&mut h, start, end);
    check(&h, "B1:B4");
    button(&mut h, end, false);
    assert_eq!(values(&h), "Sheet1!$B$1:$B$4");
    check(&h, "B1:B4");
    let chart = &h.state().session.doc().unwrap().wb.active().unwrap().charts[0];
    assert_eq!(chart.series[0].categories.as_deref(), Some("Sheet1!$B$1:$B$3"));
}

#[test]
fn a_shorter_scatter_x_keeps_both_sides_of_the_frozen_split_during_resize() {
    let mut session = crate::support::blank_session();
    session.execute("range.setValues", json!({"range": "A4", "values": [[1, 10], [2, 11], [3, 12], [4, 13], [5, 14]]})).unwrap();
    let result = session.execute("insert.chart", json!({"type": "scatter", "range": "A4:B6", "at": "F2"})).unwrap();
    let id = result["chart"].as_u64().unwrap() as u32;
    session.execute("chart.setValuesRange", json!({"chart": id, "range": "A4:A6"})).unwrap();
    session.execute("view.freezePanes", json!({"cell": "A5"})).unwrap();
    let mut h = crate::support::stepped_harness(session);
    h.state_mut().select_object_id(Some(id));
    h.run_steps(2);
    let start = rect(&h, "A6").right_bottom();
    let end = rect(&h, "A8").right_bottom();
    press_and_move(&mut h, start, end);
    assert_overlapping_outlines(&h, "A4:A6", "A4:A8", true);
    button(&mut h, end, false);
    assert_eq!(values(&h), "Sheet1!$A$4:$A$8");
    assert_overlapping_outlines(&h, "A4:A6", "A4:A8", true);
    let app = h.state();
    let sheet = app.session.doc().unwrap().wb.active().unwrap();
    let geo = app.grid.geo.as_ref().unwrap();
    assert!(gridcraft_ui_egui::chartview::chart_data_handle(app, geo, sheet, start).is_none());
    let purple = Tokens::get(&h.ctx).ref_color(2, true);
    let inside = rect(&h, "A4:A6").shrink(2.0);
    let split = rect(&h, "A5").top();
    let mut clips = Vec::new();
    for s in &h.output().shapes {
        if matches!(&s.shape, Shape::Rect(r) if r.rect == inside && r.stroke.color == purple && r.stroke.width == 1.5) {
            clips.push(s.clip_rect);
        }
    }
    assert_eq!(clips.len(), 2);
    assert!(clips.iter().any(|r| r.bottom() == split && r.top() < split));
    assert!(clips.iter().any(|r| r.top() == split && r.bottom() > split));
}

#[test]
fn scatter_outlines_each_x_once_and_only_drags_y_through_alignment() {
    let mut session = crate::support::blank_session();
    session.execute("range.setValues", json!({"range": "A1", "values": [["X", "Y1", "Y2"], [1, 10, 20], [2, 11, 21], [3, 12, 22]]})).unwrap();
    session.execute("range.setValues", json!({"range": "D3", "values": [[4], [5], [6]]})).unwrap();
    let chart = session.execute("insert.chart", json!({"type": "scatter", "range": "A1:C4", "at": "F2"})).unwrap();
    let id = chart["chart"].as_u64().unwrap() as u32;
    let mut h = crate::support::stepped_harness(session);
    h.state_mut().select_object_id(Some(id));
    h.run_steps(2);
    let purple = Tokens::get(&h.ctx).ref_color(2, true);
    let blue = Tokens::get(&h.ctx).ref_color(0, true);
    assert_eq!(outline_count(&h, "A2:A4", purple), 1);
    h.state_mut().run("chart.setScatterSeriesX", json!({"chart": id, "series": 1, "xRange": "D3:D5"})).unwrap();
    h.run_steps(2);
    assert_eq!(outline_count(&h, "D3:D5", purple), 1);
    assert_eq!(outline_count(&h, "A2:A4", purple), 1);
    let app = h.state();
    let sh = app.session.doc().unwrap().wb.active().unwrap();
    let geo = app.grid.geo.as_ref().unwrap();
    assert!(gridcraft_ui_egui::chartview::chart_data_handle(app, geo, sh, rect(&h, "D3:D5").right_bottom()).is_none());
    // Extend the bottom, move the top down into alignment, then shrink away again.
    for (from, to, preview) in [("C4", "C5", "B2:C5"), ("B2", "B3", "B3:C5"), ("C5", "C4", "B3:C4"), ("B3", "B2", "B2:C4")] {
        let corner = |cell: &str| if cell.starts_with('B') { rect(&h, cell).left_top() + vec2(1.0, 1.0) } else { rect(&h, cell).right_bottom() };
        let start = corner(from);
        let end = corner(to);
        press_and_move(&mut h, start, end);
        assert_eq!(outline_count(&h, preview, blue), 1);
        assert_eq!(outline_count(&h, "A2:A4", purple), 1);
        assert_eq!(outline_count(&h, "D3:D5", purple), 1);
        button(&mut h, end, false);
        assert_eq!(outline_count(&h, preview, blue), 1);
        assert_eq!(outline_count(&h, "A2:A4", purple), 1);
        assert_eq!(outline_count(&h, "D3:D5", purple), 1);
        let wb = &h.state().session.doc().unwrap().wb;
        let chart = &wb.active().unwrap().charts[0];
        assert_eq!(chart.series[0].categories.as_deref(), Some("Sheet1!$A$2:$A$4"));
        assert_eq!(chart.series[1].categories.as_deref(), Some("Sheet1!$D$3:$D$5"));
        assert_eq!(chart.source, None);
    }
    h.state_mut().run("chart.setScatterSeriesX", json!({"chart": id, "series": 0, "xRange": "D3:D5"})).unwrap();
    h.run_steps(2);
    assert_eq!(outline_count(&h, "D3:D5", purple), 1);
    assert_eq!(outline_count(&h, "A2:A4", purple), 0);
    let start = rect(&h, "C4").right_bottom();
    let end = rect(&h, "C6").right_bottom();
    press_and_move(&mut h, start, end);
    assert_eq!(outline_count(&h, "D3:D5", purple), 1);
    button(&mut h, end, false);
    assert_eq!(outline_count(&h, "B2:C6", blue), 1);
    assert_eq!(outline_count(&h, "D3:D5", purple), 1);
}

#[test]
fn a_selected_chart_outlines_names_categories_and_values_in_their_colours() {
    let mut session = crate::support::blank_session();
    session
        .execute("range.setValues", json!({"range": "A1", "values": [["", "North", "South"], ["Q1", 10, 15], ["Q2", 20, 25], ["Q3", 30, 35]]}))
        .unwrap();
    session.execute("selection.set", json!({"range": "A1:C4"})).unwrap();
    let chart = session.execute("insert.chart", json!({"type": "column", "at": "F2", "width": 300, "height": 200})).unwrap();
    let mut h = crate::support::stepped_harness(session);
    h.state_mut().select_object_id(Some(chart["chart"].as_u64().unwrap() as u32));
    h.run_steps(2);
    let t = Tokens::get(&h.ctx);
    let stroked = |h: &Harness, range: &str, color: egui::Color32| outline_count(h, range, color) > 0;
    assert!(stroked(&h, "B1:C1", t.ref_color(1, true)), "series names in red");
    assert!(stroked(&h, "A2:A4", t.ref_color(2, true)), "category labels in purple");
    assert!(stroked(&h, "B2:C4", t.ref_color(0, true)), "the values as one blue block");
    assert!(!stroked(&h, "B2:B4", t.ref_color(0, true)), "not one outline per series");
}
