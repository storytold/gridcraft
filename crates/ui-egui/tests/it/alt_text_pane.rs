//! The Alt Text pane: it edits the selected chart's title, description and decorative flag, one
//! undo step per commit, and clears the description when the chart is marked decorative.

use egui::{Event, Key, Modifiers, accesskit::Role, accesskit::Toggled};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use gridcraft_engine::model::ChartFormat;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

/// A two-series chart with the Alt Text pane open on it.
fn open_alt_text() -> (Harness, u32) {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "Sales"], ["Q1", 10], ["Q2", 30]]})).unwrap();
    session.execute("selection.set", json!({"range": "A1:B3"})).unwrap();
    let chart = session.execute("insert.chart", json!({"type": "column", "at": "D3"})).unwrap();
    let id = chart["chart"].as_u64().unwrap() as u32;
    let mut h = crate::support::harness(session, 4);
    h.state_mut().select_object_id(Some(id));
    h.state_mut().grid.pane = Some("altText".into());
    h.run_steps(2);
    (h, id)
}

fn format(h: &Harness, id: u32) -> ChartFormat {
    h.state().session.active().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap().format.clone()
}

fn undo_len(h: &Harness) -> usize {
    h.state().session.active().unwrap().undo.len()
}

fn undo_labels(h: &Harness) -> Vec<String> {
    h.state().session.active().unwrap().undo.iter().map(|e| e.label.clone()).collect()
}

fn field(h: &Harness, label: &str) -> egui::Rect {
    h.get_by_role_and_label(Role::TextInput, label).rect()
}

/// Clicks the field, replaces its text with `text` and presses Enter.
fn retype(h: &mut Harness, field: egui::Rect, text: &str) {
    let pos = field.center();
    h.input_mut().events.push(Event::PointerMoved(pos));
    h.run_steps(1);
    h.input_mut().events.push(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    h.input_mut().events.push(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    for c in text.chars() {
        h.input_mut().events.push(Event::Text(c.to_string()));
        h.run_steps(2);
    }
    h.key_press(Key::Enter);
    h.run_steps(2);
}

#[test]
fn the_alt_text_pane_opens_for_a_chart_and_closes() {
    let (mut h, _) = open_alt_text();
    let title = h.get_by_label("Alt Text").rect();
    assert!(title.left() > 800.0, "the pane title sits in the right-hand pane");
    assert!(h.get_by_label("Mark as decorative").rect().left() > 800.0, "the pane shows the decorative checkbox");
    assert!(h.get_all_by_role(Role::TextInput).any(|n| n.rect().left() > 800.0), "the pane shows its text fields");

    // The pane's close button shares the title row at the pane's right edge.
    let close = egui::pos2(1180.0, title.center().y);
    h.input_mut().events.extend([
        Event::PointerMoved(close),
        Event::PointerButton { pos: close, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
    ]);
    h.step();
    h.input_mut().events.push(Event::PointerButton { pos: close, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert_eq!(h.state().grid.pane, None, "Close dismisses the pane");
    assert!(h.query_by_label("Mark as decorative").is_none(), "the pane content is gone");
}

#[test]
fn the_alt_text_pane_only_shows_for_a_selected_chart() {
    let (mut h, _) = open_alt_text();
    h.state_mut().select_object_id(None);
    h.run_steps(2);
    assert!(h.query_by_label("Mark as decorative").is_none(), "no chart, no alt text controls");
    assert!(h.query_by_label("Select a chart to set its alt text.").is_some(), "the pane asks for a chart");
}

#[test]
fn typing_a_description_sets_it_in_one_undo_step() {
    let (mut h, id) = open_alt_text();
    let before = undo_len(&h);
    let description = field(&h, "Alt text description");
    retype(&mut h, description, "Sales rise from Q1 to Q2.");
    assert_eq!(format(&h, id).alt_description.as_deref(), Some("Sales rise from Q1 to Q2."));
    assert_eq!(undo_len(&h), before + 1, "one chart.set, one undo step; labels: {:?}", undo_labels(&h));
}

#[test]
fn typing_a_title_sets_it_in_one_undo_step() {
    let (mut h, id) = open_alt_text();
    let before = undo_len(&h);
    let title_field = field(&h, "Alt text title");
    retype(&mut h, title_field, "Quarterly sales");
    assert_eq!(format(&h, id).alt_title.as_deref(), Some("Quarterly sales"));
    assert_eq!(undo_len(&h), before + 1, "one chart.set, one undo step; labels: {:?}", undo_labels(&h));
}

#[test]
fn alt_text_drafts_do_not_leak_between_windows() {
    fn title_value(h: &Harness) -> String {
        h.get_by_role_and_label(Role::TextInput, "Alt text title").value().unwrap_or_default()
    }
    let (mut h, id) = open_alt_text();
    let first = h.state().session.active_window().unwrap();
    h.get_by_role_and_label(Role::TextInput, "Alt text title").focus();
    h.run_steps(1);
    h.input_mut().events.push(Event::Text("Window one draft".into()));
    h.run_steps(1);
    assert_eq!(title_value(&h), "Window one draft", "the draft is held by the focused field");

    h.state_mut().run_or_alert("view.newWindow", json!({}));
    h.run_steps(2);
    let second = h.state().session.active_window().unwrap();
    assert_ne!(first, second);
    h.state_mut().select_object_id(Some(id));
    h.state_mut().grid.pane = Some("altText".into());
    h.run_steps(2);
    assert_eq!(title_value(&h), "", "another window shows the committed alt title, not the first window's draft");

    h.state_mut().run_or_alert("view.switchWindows", json!({"window": first}));
    h.run_steps(2);
    assert_eq!(title_value(&h), "Window one draft", "the first window keeps its own draft");
}

#[test]
fn alt_text_drafts_do_not_leak_between_workbooks_with_the_same_chart_id() {
    fn title_value(h: &Harness) -> String {
        h.get_by_role_and_label(Role::TextInput, "Alt text title").value().unwrap_or_default()
    }
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "Sales"], ["Q1", 10], ["Q2", 30]]})).unwrap();
    session.execute("selection.set", json!({"range": "A1:B3"})).unwrap();
    let chart = session.execute("insert.chart", json!({"type": "column", "at": "D3"})).unwrap();
    let id = chart["chart"].as_u64().unwrap() as u32;
    let first_uid = session.active().unwrap().uid;
    let mut h = crate::support::harness(session, 4);
    h.state_mut().select_object_id(Some(id));
    h.state_mut().grid.pane = Some("altText".into());
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Alt text title").focus();
    h.run_steps(1);
    h.input_mut().events.push(Event::Text("Book one draft".into()));
    h.run_steps(1);
    assert_eq!(title_value(&h), "Book one draft");

    h.state_mut().run_or_alert("file.new", json!({}));
    h.run_steps(2);
    let second_uid = h.state().session.active().unwrap().uid;
    assert_ne!(first_uid, second_uid);
    h.state_mut().run("range.setValues", json!({"range": "A1", "values": [["Quarter", "Sales"], ["Q1", 10], ["Q2", 30]]})).unwrap();
    h.state_mut().run("selection.set", json!({"range": "A1:B3"})).unwrap();
    let second = h.state_mut().run("insert.chart", json!({"type": "column", "at": "D3"})).unwrap();
    let second_id = second["chart"].as_u64().unwrap() as u32;
    assert_eq!(second_id, id, "two workbooks number their first chart the same");
    h.state_mut().select_object_id(Some(second_id));
    h.state_mut().grid.pane = Some("altText".into());
    h.run_steps(2);
    assert_eq!(title_value(&h), "", "another workbook's chart with the same id does not inherit the draft");

    h.state_mut().run_or_alert("view.switchWindows", json!({"doc": first_uid}));
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().uid, first_uid);
    assert_eq!(title_value(&h), "Book one draft", "the first workbook keeps its own draft");
}

#[test]
fn marking_the_chart_decorative_clears_the_description() {
    let (mut h, id) = open_alt_text();
    let description = field(&h, "Alt text description");
    retype(&mut h, description, "Sales rise from Q1 to Q2.");
    assert_eq!(format(&h, id).alt_description.as_deref(), Some("Sales rise from Q1 to Q2."));

    let before = undo_len(&h);
    h.get_by_role_and_label(Role::CheckBox, "Mark as decorative").click();
    h.run_steps(2);

    let f = format(&h, id);
    assert!(f.alt_decorative, "the checkbox marks the chart decorative");
    assert_eq!(f.alt_description, None, "decorative clears the saved description");
    assert_eq!(undo_len(&h), before + 1, "one chart.set, one undo step");
    assert_eq!(
        h.get_by_role_and_label(Role::TextInput, "Alt text description").value().unwrap_or_default(),
        "",
        "decorative clears the description box"
    );
    assert_eq!(h.get_by_role_and_label(Role::CheckBox, "Mark as decorative").accesskit_node().toggled(), Some(Toggled::True));
}
