use crate::common::Harness;
use crate::support::blank_harness;
use egui::{Event, Key, Modifiers};
use serde_json::json;

fn press(key: Key) -> Event {
    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
}

fn text(s: &str) -> Event {
    Event::Text(s.into())
}

fn frame(h: &mut Harness, events: impl IntoIterator<Item = Event>) {
    let mut raw = std::mem::take(h.input_mut());
    raw.events.extend(events);
    let ctx = h.ctx.clone();
    h.state_mut().raw_input_hook(&ctx, &mut raw);
    *h.input_mut() = raw;
    h.step();
}

fn editing(h: &Harness) -> Option<&str> {
    h.state().editor.as_ref().map(|ed| ed.text.as_str())
}

fn assert_cell(h: &mut Harness, cell: &str, expected: &str) {
    let value = h.state_mut().session.run("cell.get", json!({"cell": cell})).unwrap();
    assert_eq!(value["input"], expected, "{cell}");
}

#[test]
fn the_first_frame_shows_the_whole_word() {
    let mut h = blank_harness(4);
    frame(&mut h, "Walnut".chars().map(|c| Event::Text(c.to_string())));
    assert_eq!(editing(&h), Some("Walnut"));
    frame(&mut h, [press(Key::Enter)]);
    assert_cell(&mut h, "A1", "Walnut");
}

fn check_commit(key: Key, target: &str) {
    let mut h = blank_harness(4);
    frame(&mut h, [text("42")]);
    frame(&mut h, [press(key), text("="), text("7")]);
    assert_cell(&mut h, "A1", "42");
    frame(&mut h, [text("8")]);
    assert_eq!(editing(&h), Some("=78"));
    frame(&mut h, [press(Key::Enter)]);
    assert_cell(&mut h, target, "=78");
}

#[test]
fn typing_after_tab_precedes_new_input_in_the_next_column() {
    check_commit(Key::Tab, "B1");
}

#[test]
fn typing_after_enter_precedes_new_input_in_the_next_row() {
    check_commit(Key::Enter, "A2");
}

#[test]
fn the_grid_does_not_repeat_text_committed_in_the_formula_bar() {
    let mut h = blank_harness(4);
    h.state_mut().begin_edit(None, true);
    h.run_steps(2);
    frame(&mut h, [text("42"), press(Key::Tab), text("3")]);
    assert_cell(&mut h, "A1", "42");
    frame(&mut h, [text("4")]);
    assert_eq!(editing(&h), Some("34"));
    frame(&mut h, [press(Key::Enter)]);
    assert_cell(&mut h, "B1", "34");
}

#[test]
fn arrows_before_typing_move_the_selection_once_and_leave_the_edit_open() {
    let mut h = blank_harness(4);
    frame(&mut h, [press(Key::ArrowDown), press(Key::ArrowDown), text("O"), press(Key::A), text("a"), press(Key::K), text("k")]);
    assert_eq!(editing(&h), Some("Oak"));
    frame(&mut h, [press(Key::Enter)]);
    assert_cell(&mut h, "A3", "Oak");
    assert_cell(&mut h, "A1", "");
}

#[test]
fn backspace_edits_only_the_text_before_it() {
    let mut h = blank_harness(4);
    frame(&mut h, [text("1"), text("2"), press(Key::Backspace), text("3")]);
    assert_eq!(editing(&h), Some("12"));
    frame(&mut h, []);
    assert_eq!(editing(&h), Some("13"));
    frame(&mut h, [press(Key::Enter)]);
    assert_cell(&mut h, "A1", "13");
}

#[test]
fn paste_and_backspace_keep_their_order() {
    let mut h = blank_harness(4);
    frame(&mut h, [text("1"), Event::Paste("ab".into()), press(Key::Backspace), text("c")]);
    frame(&mut h, []);
    frame(&mut h, [press(Key::Enter)]);
    assert_cell(&mut h, "A1", "1ac");
}
