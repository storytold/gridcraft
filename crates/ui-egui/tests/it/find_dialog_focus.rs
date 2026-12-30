//! Opening Find and Replace puts the cursor in "Find what", so the user can type at once.

use egui::{Event, Key, Modifiers};
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

/// Ctrl on Windows and Linux sets both `ctrl` and `command`.
const CTRL: Modifiers = Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };

fn harness() -> Harness {
    crate::support::blank_harness(6)
}

fn type_after_shortcut(k: Key) -> Option<serde_json::Value> {
    let mut h = harness();
    h.input_mut().events.push(Event::Key { key: k, physical_key: Some(k), pressed: true, repeat: false, modifiers: CTRL });
    h.input_mut().events.push(Event::Key { key: k, physical_key: Some(k), pressed: false, repeat: false, modifiers: CTRL });
    h.run_steps(6);
    h.input_mut().events.push(Event::Text("abc".into()));
    h.run_steps(6);
    let d = h.state().dialog.as_ref().expect("find dialog is open");
    assert_eq!(d.name, "find");
    d.values.get("what").cloned()
}

#[test]
fn typing_right_after_ctrl_f_fills_find_what() {
    assert_eq!(type_after_shortcut(Key::F), Some(json!("abc")));
}

#[test]
fn typing_right_after_ctrl_h_fills_find_what() {
    assert_eq!(type_after_shortcut(Key::H), Some(json!("abc")));
}

/// With a range selected, Find All in the dialog lists only the matches inside it, as in Excel
/// (#3224); with one cell selected it searches the whole sheet.
#[test]
fn find_all_with_a_range_selected_searches_only_the_range() {
    use egui_kittest::kittest::Queryable;
    for (range, expected) in [("B1:B3", 2), ("C5", 4)] {
        let mut h = harness();
        let app = h.state_mut();
        app.session.execute("range.setValues", json!({"range": "A1:B3", "values": [["pear", "pear"], ["fig", "fig"], ["pear", "pear"]]})).unwrap();
        app.session.execute("selection.set", json!({"range": range})).unwrap();
        h.run_steps(2);
        h.input_mut().events.push(Event::Key { key: Key::F, physical_key: Some(Key::F), pressed: true, repeat: false, modifiers: CTRL });
        h.input_mut().events.push(Event::Key { key: Key::F, physical_key: Some(Key::F), pressed: false, repeat: false, modifiers: CTRL });
        h.run_steps(6);
        h.input_mut().events.push(Event::Text("pear".into()));
        h.run_steps(4);
        h.get_by_label("Find All").click();
        h.run_steps(4);
        let d = h.state().dialog.as_ref().expect("find dialog is open");
        let count = d.result.as_ref().map(|r| r["count"].clone());
        assert_eq!(count, Some(json!(expected)), "{range} selected");
    }
}

fn press(h: &mut Harness, k: Key, modifiers: Modifiers) {
    press_for(h, k, modifiers, 6);
}

/// Presses and releases `k`, then runs `frames` frames.
fn press_for(h: &mut Harness, k: Key, modifiers: Modifiers, frames: usize) {
    h.input_mut().events.push(Event::Key { key: k, physical_key: Some(k), pressed: true, repeat: false, modifiers });
    h.input_mut().events.push(Event::Key { key: k, physical_key: Some(k), pressed: false, repeat: false, modifiers });
    h.run_steps(frames);
}

fn type_text(h: &mut Harness, text: &str) {
    h.input_mut().events.push(Event::Text(text.into()));
    h.run_steps(6);
}

/// Enter in a box runs Find Next. A search that finds nothing says so, and the same Enter press
/// doesn't dismiss the message. Once the message is closed, the cursor is back in the box Enter
/// was pressed in, so a mistyped search can be corrected without clicking (#5412).
fn enter_then_fix(open: Key, field: Option<&str>, typed: &str, fix: &str) -> serde_json::Value {
    use egui_kittest::kittest::Queryable;
    let mut h = harness();
    // Driven by a script, the window is in the background: the cursor must still come back.
    h.input_mut().focused = false;
    press(&mut h, open, CTRL);
    if let Some(label) = field {
        h.get_by_label(label).click();
        h.run_steps(4);
    }
    type_text(&mut h, typed);
    press(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.state().message.is_some(), "the no-match message stays up after the Enter that opened it");
    press(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.state().message.is_none(), "Enter closes the message");
    press(&mut h, Key::Backspace, Modifiers::NONE);
    type_text(&mut h, fix);
    // Once back, the box lets go again: Tab moves on and typing no longer lands in it.
    let before = json!(h.state().dialog.as_ref().expect("find dialog is open").values);
    press(&mut h, Key::Tab, Modifiers::NONE);
    type_text(&mut h, "zz");
    let after = json!(h.state().dialog.as_ref().expect("find dialog is open").values);
    assert_eq!((&after["what"], &after["with"]), (&before["what"], &before["with"]), "Tab took the cursor out of the box");
    before
}

#[test]
fn enter_in_find_what_keeps_the_cursor_there() {
    let v = enter_then_fix(Key::F, None, "dragn", "on");
    assert_eq!(v["what"], json!("dragon"));
}

#[test]
fn enter_in_replace_with_keeps_the_cursor_there() {
    let v = enter_then_fix(Key::H, Some("Replace with:"), "wyrn", "m");
    assert_eq!(v["with"], json!("wyrm"));
    assert_eq!(v["what"], json!(""), "the typing stayed in Replace with");
}

/// A Tab pressed in the frame right after a Find Next that found its match moves on for good:
/// the box Enter was pressed in doesn't take the cursor back.
#[test]
fn tab_right_after_a_found_match_leaves_the_box() {
    let mut h = harness();
    h.state_mut().session.execute("range.setValues", json!({"range": "B2", "values": [["dragon"]]})).unwrap();
    h.run_steps(2);
    press(&mut h, Key::F, CTRL);
    type_text(&mut h, "dragon");
    press_for(&mut h, Key::Enter, Modifiers::NONE, 1);
    assert!(h.state().message.is_none(), "the search found its match");
    press(&mut h, Key::Tab, Modifiers::NONE);
    type_text(&mut h, "zz");
    let d = h.state().dialog.as_ref().expect("find dialog is open");
    assert_eq!(d.values.get("what"), Some(&json!("dragon")), "typing after Tab stayed out of Find what");
}
