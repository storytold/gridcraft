//! An entry the workbook refuses stays open in Edit mode: the arrow keys move the caret to the
//! mistake instead of entering the text again and bringing the message back.

use egui::{Event, Key, Modifiers};
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness(setup: impl FnOnce(&mut Session)) -> Harness {
    let mut s = Session::new();
    s.new_workbook();
    setup(&mut s);
    s.execute("selection.set", json!({"range": "C3"})).unwrap();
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

/// Types `text` over C3, enters it with `commit`, and closes the message with Enter.
fn refuse(h: &mut Harness, text: &str, commit: Key) {
    h.state_mut().begin_edit(Some(text.into()), false);
    h.run_steps(2);
    key(h, commit);
    assert!(h.state().message.is_some(), "{text} is refused");
    key(h, Key::Enter);
    assert!(h.state().message.is_none(), "Enter closes the message");
    h.run_steps(4);
}

fn entry(h: &Harness) -> Option<String> {
    h.state().editor.as_ref().map(|e| e.text.clone())
}

fn c3(h: &Harness) -> Value {
    h.state().session.active().unwrap().wb.sheet(0).unwrap().value(CellRef::new(2, 2))
}

/// The arrow keys leave the message closed and the text as typed, and move the caret in it.
fn arrows_stay_in(h: &mut Harness, text: &str) {
    let end = text.chars().count();
    for (arrow, caret) in [(Key::ArrowLeft, end - 1), (Key::ArrowRight, end), (Key::ArrowUp, 0), (Key::ArrowDown, end)] {
        key(h, arrow);
        assert!(h.state().message.is_none(), "{arrow:?} doesn't enter {text} again");
        let ed = h.state().editor.as_ref().expect("the entry stays open");
        assert_eq!((ed.text.as_str(), ed.caret), (text, caret), "{arrow:?}");
    }
}

#[test]
fn arrows_move_the_caret_after_a_refused_formula() {
    for commit in [Key::Enter, Key::Tab, Key::ArrowDown] {
        let mut h = harness(|_| {});
        refuse(&mut h, "=85,25", commit);
        arrows_stay_in(&mut h, "=85,25");
    }
}

/// The caret sits after an operator here, where an arrow in a fresh entry points at a cell.
#[test]
fn arrows_dont_point_after_a_refused_unfinished_formula() {
    let mut h = harness(|_| {});
    refuse(&mut h, "=1+", Key::Enter);
    arrows_stay_in(&mut h, "=1+");
}

#[test]
fn a_refused_formula_is_fixed_from_the_keyboard() {
    let mut h = harness(|_| {});
    refuse(&mut h, "=85,25", Key::Enter);
    for _ in 0..2 {
        key(&mut h, Key::ArrowLeft);
    }
    key(&mut h, Key::Backspace);
    type_text(&mut h, "+");
    assert_eq!(entry(&h).as_deref(), Some("=85+25"));
    key(&mut h, Key::Enter);
    assert_eq!(entry(&h), None);
    assert_eq!(c3(&h), Value::Number(110.0));
}

#[test]
fn arrows_move_the_caret_after_a_validation_alert() {
    let mut h = harness(|s| {
        s.execute("data.validation", json!({"range": "C3", "type": "whole", "operator": "between", "formula1": "1", "formula2": "10"})).unwrap();
    });
    refuse(&mut h, "50", Key::Enter);
    arrows_stay_in(&mut h, "50");
}

/// The next entry starts afresh: an arrow enters it and moves on.
#[test]
fn arrows_enter_the_next_entry_again() {
    let mut h = harness(|_| {});
    refuse(&mut h, "=85,25", Key::Enter);
    key(&mut h, Key::Escape);
    h.state_mut().begin_edit(Some("7".into()), false);
    h.run_steps(2);
    key(&mut h, Key::ArrowDown);
    assert_eq!(entry(&h), None);
    assert_eq!(c3(&h), Value::Number(7.0));
    assert_eq!(h.state().session.active().unwrap().selection.active, CellRef::new(3, 2), "on to C4");
}
