//! Find's opt-in expression field keeps invalid input from changing the workbook.

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use serde_json::json;

const CTRL: Modifiers = Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };

#[test]
fn find_regex_reports_invalid_input_before_searching() {
    let mut h = crate::support::blank_harness(6);
    let app = h.state_mut();
    app.session.execute("cell.set", json!({"cell": "A1", "input": "pear"})).unwrap();
    app.session.execute("selection.set", json!({"range": "B2"})).unwrap();
    h.run_steps(2);
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key: Key::F, physical_key: Some(Key::F), pressed, repeat: false, modifiers: CTRL });
    }
    h.run_steps(6);
    h.input_mut().events.push(Event::Text("[".into()));
    h.run_steps(4);
    h.get_by_label("Use regular expression").click();
    h.run_steps(4);
    // Regex diagnostics can span multiple lines in the accessibility label.
    assert!(h.query_by_label_contains("Invalid regular expression").is_some(), "the invalid expression is visible");

    h.get_by_role_and_label(Role::TextInput, "Find what:").click();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(4);
    let doc = h.state_mut().session.doc().unwrap();
    assert_eq!(doc.selection.a1(), "B2");
    assert_eq!(h.state_mut().session.execute("cell.get", json!({"cell": "A1"})).unwrap()["value"], "pear");

    h.get_by_role_and_label(Role::TextInput, "Find what:").click();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    h.input_mut().events.push(Event::Text("^pea.$".into()));
    h.run_steps(4);
    assert!(h.query_by_label_contains("Invalid regular expression").is_none());
    h.get_by_label("Find Next").click();
    h.run_steps(4);
    assert_eq!(h.state_mut().session.doc().unwrap().selection.active.a1(), "A1");
}
