//! The AutoFilter value list scrolls with the pointer anywhere over it, not only over the values
//! themselves (issue #432): the list takes the menu's full width, so its scroll bar and wheel area do too.

use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, TouchPhase, pos2, vec2};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_ui_egui::{SheetApp, grid};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

/// A1:A81 holds a header and 80 distinct values, with the AutoFilter's menu open on column A.
fn filter_menu_on_a_long_list() -> Harness {
    filter_menu_with_values(80)
}

fn filter_menu_with_values(count: usize) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    let mut values = vec![vec![json!("Code")]];
    values.extend((1..=count).map(|i| vec![json!(format!("ITEM-{i:03}"))]));
    let range = format!("A1:A{}", values.len());
    session.execute("range.setValues", json!({"range": range, "values": values})).unwrap();
    session.execute("data.filter", json!({"range": range})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    let button = {
        let app = h.state();
        let sh = app.session.active().unwrap().wb.active().unwrap();
        let geo = grid::Geo::new(sh, app.grid.rect.unwrap(), app.view().scroll);
        grid::filter_button_rect(&geo, sh, CellRef::parse("A1").unwrap()).center()
    };
    h.input_mut().events.push(Event::PointerMoved(button));
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos: button, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
    }
    h.run_steps(4);
    assert!(h.state().grid.filter_menu.is_some(), "the filter menu opens");
    h
}

#[test]
/// A wheel event over the menu's blank right area scrolls the value list.
fn filter_list_scrolls_with_the_pointer_right_of_the_values() {
    let mut h = filter_menu_on_a_long_list();
    let first = h.get_by_label("ITEM-001").rect();
    // The menu is 230 points wide; the value labels end well before this point.
    let pointer = pos2(first.left() + 200.0, first.center().y);
    assert_list_scrolls(&mut h, pointer);
}

fn assert_list_scrolls(h: &mut Harness, pointer: egui::Pos2) {
    let first = h.get_by_label("ITEM-001").rect();
    h.input_mut().events.push(Event::PointerMoved(pointer));
    h.run_steps(2);
    h.input_mut().events.push(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        source: egui::MouseWheelSource::Unknown,
        delta: vec2(0.0, -3.0),
        phase: TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(20);
    let now = h.query_by_label("ITEM-001").map(|n| n.rect().top());
    assert!(now.is_none_or(|y| y < first.top() - 20.0), "the wheel scrolls the list: ITEM-001 was at {}, now {now:?}", first.top());
}

#[test]
fn dragging_the_filter_corner_grows_the_list_in_both_directions() {
    let mut h = filter_menu_on_a_long_list();
    let menu = |h: &Harness| h.ctx.memory(|m| m.area_rect(egui::Id::unique("filter_menu"))).unwrap();
    let before = menu(&h);
    let first = h.get_by_label("ITEM-001").rect();
    let apply = h.get_by_label("Apply").rect();
    let by = vec2(90.0, 70.0);
    drag_corner(&mut h, by);
    let growth = menu(&h).size() - before.size();
    assert!((growth - by).length() < 2.0, "expected the list to grow by {by:?}, got {growth:?}");
    assert_eq!(h.get_by_label("ITEM-001").rect().min, first.min);
    assert!(h.get_by_label("Apply").rect().top() > apply.top() + 60.0);
    // Wheel input in the newly exposed strip must still reach the values (#432).
    assert_list_scrolls(&mut h, pos2(before.right() + 50.0, first.center().y));
}

fn drag_corner(h: &mut Harness, by: egui::Vec2) {
    let start = h.get_by_label("Enlarge filter menu").rect().center();
    let end = start + by;
    h.input_mut().events.push(Event::PointerMoved(start));
    h.run_steps(2);
    let button = |h: &mut Harness, pos, pressed| {
        h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(2);
    };
    button(h, start, true);
    h.input_mut().events.push(Event::PointerMoved(end));
    h.run_steps(2);
    button(h, end, false);
    assert!(h.state().grid.filter_menu.is_some());
}

#[test]
fn dragging_inward_does_not_enlarge_a_short_list() {
    let mut h = filter_menu_with_values(2);
    let apply = h.get_by_label("Apply").rect().top();
    assert!(apply - h.get_by_label("ITEM-001").rect().top() < 80.0);
    drag_corner(&mut h, vec2(-20.0, -15.0));
    assert_eq!(h.get_by_label("Apply").rect().top(), apply);
}

#[test]
fn short_window_keeps_the_filter_actions_visible() {
    let mut h = filter_menu_on_a_long_list();
    let menu = |h: &Harness| h.ctx.memory(|m| m.area_rect(egui::Id::unique("filter_menu"))).unwrap();
    // Leave 40 points for the list, below the scroll area's usual 64-point minimum.
    let height = menu(&h).height() - 220.0 + 40.0;
    h.set_size(vec2(1200.0, height));
    h.run_steps(4);
    assert!(menu(&h).height() <= height + 1.0);
    assert!(h.get_by_label("Apply").rect().bottom() <= height + 1.0);
    assert!(h.get_by_label("ITEM-001").rect().bottom() < h.get_by_label("Apply").rect().top());
}

#[test]
fn resizing_by_keyboard_keeps_the_pending_filter_until_apply() {
    let mut h = filter_menu_on_a_long_list();
    h.get_by_label("ITEM-001").click();
    h.run_steps(2);

    let apply = h.get_by_label("Apply").rect();
    h.get_by_label("Enlarge filter menu").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(h.state().grid.filter_menu.is_some(), "Enter on the grip must not apply the pending filter");
    assert!(h.get_by_label("Apply").rect().top() > apply.bottom());
    h.get_by_label("Reset filter menu size").click();
    h.run_steps(3);
    assert_eq!(h.get_by_label("Apply").rect().top(), apply.top());
    h.get_by_label("Apply").click();
    h.run_steps(3);
    assert!(h.state().grid.filter_menu.is_none());
    let sheet = h.state().session.active().unwrap().wb.active().unwrap();
    assert!(sheet.is_row_hidden(1), "ITEM-001 is still unchecked after both size changes");
    assert!(!sheet.is_row_hidden(2), "ITEM-002 remains selected");
}
