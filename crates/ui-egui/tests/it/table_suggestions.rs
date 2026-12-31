//! Formula AutoComplete offers table names, and a table's columns and items after `Table1[` (#5602).

use egui::{Event, Key, Modifiers};
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

/// Table1 in A1:B3 with the columns Amount and Unit Price, and H5 selected.
fn harness() -> Harness {
    let mut s = Session::new();
    s.new_workbook();
    s.run("range.setValues", json!({"range": "A1", "values": [["Amount", "Unit Price"], [10, 2], [20, 3]]})).unwrap();
    s.run("insert.table", json!({"range": "A1:B3", "name": "Table1", "header": true})).unwrap();
    s.run("selection.set", json!({"range": "H5"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);
    h
}

fn key(h: &mut Harness, k: Key) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers: Modifiers::NONE });
    }
    h.run_steps(2);
}

fn type_text(h: &mut Harness, text: &str) {
    h.input_mut().events.push(Event::Text(text.into()));
    h.run_steps(2);
}

fn offered(h: &Harness) -> Vec<&str> {
    h.state().editor.as_ref().map(|e| e.autocomplete.iter().map(|s| s.name.as_str()).collect()).unwrap_or_default()
}

fn entry(h: &Harness) -> &str {
    h.state().editor.as_ref().map_or("", |e| e.text.as_str())
}

#[test]
fn a_reference_is_written_from_the_suggestions() {
    let mut h = harness();
    type_text(&mut h, "=SUM(");
    type_text(&mut h, "tab");
    assert_eq!(offered(&h), ["Table1"]);
    key(&mut h, Key::Tab);
    assert_eq!(entry(&h), "=SUM(Table1", "a table name gets no parenthesis");
    type_text(&mut h, "[");
    assert_eq!(offered(&h), ["Amount", "Unit Price", "#All", "#Data", "#Headers"]);
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::Tab);
    assert_eq!(entry(&h), "=SUM(Table1[Unit Price");
    type_text(&mut h, "])");
    key(&mut h, Key::Enter);
    assert!(h.state().editor.is_none() && h.state().message.is_none());
    assert_eq!(h.state().session.active().unwrap().wb.sheet(0).unwrap().value(CellRef::new(4, 7)), Value::Number(5.0));
}

/// The highlight starts at the first name again for each new list.
#[test]
fn the_columns_start_at_the_first_one() {
    let mut h = harness();
    type_text(&mut h, "=");
    type_text(&mut h, "t");
    let above = offered(&h).iter().position(|n| *n == "Table1").expect("Table1 is offered");
    for _ in 0..above {
        key(&mut h, Key::ArrowDown);
    }
    key(&mut h, Key::Tab);
    type_text(&mut h, "[");
    key(&mut h, Key::Tab);
    assert_eq!(entry(&h), "=Table1[Amount");
}

/// `[` replaces the list of tables with the list of columns, with no empty list in between.
#[test]
fn the_columns_start_at_the_first_one_after_another_table_was_highlighted() {
    let mut h = harness();
    let session = &mut h.state_mut().session;
    session.run("range.setValues", json!({"range": "D1", "values": [["Amount"], [10]]})).unwrap();
    session.run("insert.table", json!({"range": "D1:D2", "name": "Table10", "header": true})).unwrap();
    session.run("selection.set", json!({"range": "H5"})).unwrap();
    type_text(&mut h, "=");
    type_text(&mut h, "Table1");
    assert_eq!(offered(&h), ["Table1", "Table10"]);
    key(&mut h, Key::ArrowDown);
    type_text(&mut h, "[");
    key(&mut h, Key::Tab);
    assert_eq!(entry(&h), "=Table1[Amount");
}

/// Typing on in the same list leaves the highlight where the arrow keys put it.
#[test]
fn a_shorter_list_keeps_the_highlight() {
    let mut h = harness();
    type_text(&mut h, "=");
    type_text(&mut h, "Table1[#");
    assert_eq!(offered(&h), ["#All", "#Data", "#Headers"]);
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::Backspace);
    type_text(&mut h, "#");
    assert_eq!(h.state().editor.as_ref().unwrap().ac_index, 1);
}

#[test]
fn moving_the_caret_closes_the_list() {
    let mut h = harness();
    type_text(&mut h, "=");
    type_text(&mut h, "Table1[Am");
    h.state_mut().editor.as_mut().unwrap().enter_mode = false;
    key(&mut h, Key::ArrowLeft);
    assert_eq!((entry(&h), offered(&h).len()), ("=Table1[Am", 0));
}

#[test]
fn escape_closes_the_list_and_keeps_the_entry() {
    let mut h = harness();
    type_text(&mut h, "=");
    type_text(&mut h, "Table1[");
    assert!(!offered(&h).is_empty());
    key(&mut h, Key::Escape);
    assert_eq!((entry(&h), offered(&h).len()), ("=Table1[", 0));
}

/// The list shows 12 rows, and scrolls with the highlighted one.
#[test]
fn every_match_can_be_reached_with_the_arrow_keys() {
    let mut h = harness();
    type_text(&mut h, "=");
    type_text(&mut h, "t");
    let names: Vec<String> = offered(&h).into_iter().map(String::from).collect();
    let table = names.iter().position(|n| n == "Table1").expect("Table1 is offered");
    let last = names.last().cloned().unwrap();
    assert!(names.len() > 12, "{names:?}");
    let shown = |h: &Harness, name: &str| {
        use egui_kittest::kittest::Queryable;
        h.query_all_by_label_contains(name).count() > 0
    };
    assert!(!shown(&h, &last));
    key(&mut h, Key::ArrowUp);
    assert!(shown(&h, &last), "{last} is highlighted, so it is shown");
    key(&mut h, Key::ArrowDown);
    for _ in 0..table {
        key(&mut h, Key::ArrowDown);
    }
    key(&mut h, Key::Tab);
    assert_eq!(entry(&h), "=Table1");
}

/// Two long headings can look the same in the list, so the highlighted one is written out below it.
#[test]
fn a_shortened_name_is_shown_in_full_when_highlighted() {
    use egui_kittest::kittest::Queryable;
    let mut h = harness();
    let long = |end: &str| format!("{}{end}", "A".repeat(45));
    h.state_mut().run("cell.set", json!({"cell": "A1", "input": long("X")})).unwrap();
    h.state_mut().run("cell.set", json!({"cell": "B1", "input": long("Y")})).unwrap();
    h.state_mut().run("selection.set", json!({"range": "H5"})).unwrap();
    type_text(&mut h, "=");
    type_text(&mut h, "Table1[A");
    let shown = |h: &Harness, name: &str| h.query_all_by_label(name).count() > 0;
    assert_eq!((shown(&h, &long("X")), shown(&h, &long("Y"))), (true, false));
    key(&mut h, Key::ArrowDown);
    assert_eq!((shown(&h, &long("X")), shown(&h, &long("Y"))), (false, true));
}

#[test]
fn a_parenthesis_after_the_caret_is_not_doubled() {
    let mut h = harness();
    type_text(&mut h, "=(A2)");
    let editor = h.state_mut().editor.as_mut().unwrap();
    (editor.caret, editor.sync_caret, editor.enter_mode) = (1, true, false);
    h.run_steps(2);
    type_text(&mut h, "TANH");
    assert_eq!(offered(&h), [""; 0], "already written in full");
    h.input_mut().events.push(Event::Key { key: Key::Backspace, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert_eq!((entry(&h), offered(&h)), ("=TAN(A2)", vec!["TAN", "TANH"]));
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::Tab);
    assert_eq!(entry(&h), "=TANH(A2)");
}
