//! What counts as unsaved for whoever closes the app: also an entry that is still being typed.

use egui::{Event, Key, Modifiers};
use gridcraft_engine::Session;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

use crate::common::Harness;

/// A saved workbook with "abc" in A1, a Python cell in A2, a text box and nothing in B1.
fn saved_workbook() -> (Harness, u32) {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell": "A1", "input": "abc"})).unwrap();
    session.execute("python.set", json!({"cell": "A2", "code": "1 + 1"})).unwrap();
    let shape = session.execute("insert.textBox", json!({"at": "D5", "width": 240, "height": 120, "text": "box"})).unwrap()["shape"].as_u64();
    let doc = session.active_mut().unwrap();
    doc.saved = doc.wb.clone();
    (crate::support::harness(session, 4), u32::try_from(shape.unwrap()).unwrap())
}

fn select(h: &mut Harness, cell: &str) {
    h.state_mut().session.execute("selection.set", json!({"cell": cell})).unwrap();
    h.run_steps(2);
}

fn type_text(h: &mut Harness, text: &str) {
    h.input_mut().events.push(Event::Text(text.into()));
    h.run_steps(2);
}

fn press(h: &mut Harness, key: Key) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE });
    }
    h.run_steps(2);
}

fn unsaved(h: &Harness) -> bool {
    h.state().has_unsaved_work()
}

fn workbook_is_dirty(app: &SheetApp) -> bool {
    app.session.active().unwrap().is_dirty()
}

#[test]
fn an_entry_typed_into_a_cell_is_unsaved_until_it_is_cancelled() {
    for cell in ["A1", "A2", "B1"] {
        let (mut h, _) = saved_workbook();
        select(&mut h, cell);
        assert!(!unsaved(&h), "{cell}");
        type_text(&mut h, "5");
        assert!(unsaved(&h), "{cell}: typed, not entered");
        assert!(!workbook_is_dirty(h.state()), "{cell}: the workbook itself has no change yet");
        press(&mut h, Key::Escape);
        assert!(h.state().editor.is_none());
        assert!(!unsaved(&h), "{cell}: cancelled");
    }
}

#[test]
fn an_opened_editor_is_unsaved_only_while_its_text_differs() {
    // Ordinary text, Python code and an empty cell, in the cell and in the formula bar.
    for cell in ["A1", "A2", "B1"] {
        for from_formula_bar in [false, true] {
            let (mut h, _) = saved_workbook();
            select(&mut h, cell);
            h.state_mut().begin_edit(None, from_formula_bar);
            h.run_steps(2);
            assert!(!unsaved(&h), "{cell} {from_formula_bar}: opened");
            type_text(&mut h, "x");
            assert!(unsaved(&h), "{cell} {from_formula_bar}: changed");
            press(&mut h, Key::Backspace);
            assert!(h.state().editor.is_some());
            assert!(!unsaved(&h), "{cell} {from_formula_bar}: the same text again");
            assert!(h.state_mut().commit_edit(0, 0, false, false));
            assert!(!workbook_is_dirty(h.state()), "{cell} {from_formula_bar}: entering it changes nothing either");
        }
    }
}

#[test]
fn text_typed_and_deleted_in_an_empty_cell_is_not_unsaved() {
    let (mut h, _) = saved_workbook();
    select(&mut h, "B1");
    type_text(&mut h, "5");
    press(&mut h, Key::Backspace);
    assert_eq!(h.state().editor.as_ref().map(|e| e.text.as_str()), Some(""));
    assert!(!unsaved(&h));
}

#[test]
fn ordinary_text_turned_into_python_code_is_unsaved() {
    let (mut h, _) = saved_workbook();
    select(&mut h, "A1");
    h.state_mut().begin_edit(None, false);
    h.state_mut().toggle_python_mode();
    assert!(unsaved(&h), "entering it makes A1 a Python cell");
    h.state_mut().toggle_python_mode();
    assert!(!unsaved(&h));
}

#[test]
fn an_entered_cell_stays_unsaved_until_the_workbook_is_saved() {
    let (mut h, _) = saved_workbook();
    select(&mut h, "B1");
    type_text(&mut h, "5");
    press(&mut h, Key::Enter);
    assert!(h.state().editor.is_none());
    assert!(unsaved(&h));
    let doc = h.state_mut().session.active_mut().unwrap();
    doc.saved = doc.wb.clone();
    assert!(!unsaved(&h));
}

#[test]
fn a_changed_text_box_is_unsaved_until_it_is_cancelled() {
    let (mut h, id) = saved_workbook();
    assert!(h.state_mut().begin_text_box_edit(id));
    h.run_steps(2);
    assert!(!unsaved(&h), "opened");
    type_text(&mut h, "more ");
    assert!(unsaved(&h), "changed");
    press(&mut h, Key::Escape);
    assert!(h.state().text_box_editor.is_none());
    assert!(!unsaved(&h), "cancelled");
}

#[test]
fn a_changed_page_header_is_unsaved_until_it_is_cancelled() {
    let (mut h, _) = saved_workbook();
    gridcraft_ui_egui::paper_view::start_editing(h.state_mut());
    h.run_steps(3);
    // Page Layout view is stored with the workbook; only the header's text matters here.
    let doc = h.state_mut().session.active_mut().unwrap();
    doc.saved = doc.wb.clone();
    assert!(h.state().grid.hf_edit.is_some());
    assert!(!unsaved(&h), "opened");
    type_text(&mut h, "Report");
    assert!(unsaved(&h), "changed");
    press(&mut h, Key::Escape);
    assert!(h.state().grid.hf_edit.is_none());
    assert!(!unsaved(&h), "cancelled");
}

#[test]
fn an_entry_typed_in_another_window_is_unsaved() {
    let (mut h, _) = saved_workbook();
    select(&mut h, "B1");
    type_text(&mut h, "5");
    let app = h.state_mut();
    let typed_in = app.session.active_window().unwrap();
    app.session.new_workbook();
    app.follow_active_window();
    assert!(app.editor.is_none(), "the entry waits in its own window");
    assert!(app.has_unsaved_work());
    app.enter_window(typed_in);
    app.cancel_edit();
    assert!(!app.has_unsaved_work());
}

#[test]
fn unsaved_steps_of_the_macro_editor_are_unsaved() {
    let (mut h, _) = saved_workbook();
    h.state_mut().open_dialog("macroEditor", json!({"new": "Totals"}));
    h.run_steps(2);
    let app = h.state_mut();
    assert!(!app.has_unsaved_work(), "an untouched new macro");
    let editor = app.macros.editor.as_mut().unwrap();
    editor.draft.description = "Adds the month".into();
    editor.dirty = true;
    assert!(app.has_unsaved_work());
}

#[test]
fn an_entry_is_unsaved_exactly_when_entering_it_changes_the_workbook() {
    // `None` opens the editor on the cell's content (F2); "ab" in column A completes to "abc".
    let opened = [None, Some(""), Some("ab"), Some("=1+1")];
    for cell in ["A1", "A2", "A3"] {
        for text in opened {
            for then_type in ["", "x", "\u{8}"] {
                for (python, sheet_added) in [(false, false), (false, true), (true, false), (true, true)] {
                    let (mut h, _) = saved_workbook();
                    select(&mut h, cell);
                    let app = h.state_mut();
                    app.begin_edit(text.map(str::to_string), true);
                    if python {
                        app.toggle_python_mode();
                    }
                    if sheet_added {
                        app.run("home.insertSheet", json!({"before": 0})).unwrap();
                        assert_eq!(app.editor.as_ref().map(|ed| ed.sheet), Some(1), "the entry's sheet has moved");
                        let doc = app.session.active_mut().unwrap();
                        doc.saved = doc.wb.clone();
                    }
                    h.run_steps(2);
                    match then_type {
                        "" => {}
                        "\u{8}" => press(&mut h, Key::Backspace),
                        typed => type_text(&mut h, typed),
                    }
                    let app = h.state_mut();
                    assert!(app.editor.is_some());
                    let before = app.has_unsaved_work();
                    let entered = app.commit_edit(0, 0, false, false);
                    let case = format!("{cell} {text:?} {then_type:?} python {python} sheet added {sheet_added}");
                    assert_eq!(before, workbook_is_dirty(app) || !entered, "{case}");
                }
            }
        }
    }
}
