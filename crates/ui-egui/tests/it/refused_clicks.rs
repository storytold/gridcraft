//! A click or a drag that can't be carried out says why, as the same command from the ribbon or the
//! keyboard does.

use crate::common::Harness;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Vec2, vec2};
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::core::CellRef;
use gridcraft_ui_egui::grid::Geo;
use serde_json::json;

const CELL: &str = "The cell or chart you're trying to change is on a protected sheet.";
const SORT: &str = "Sorting isn't allowed on this protected sheet (Review › Unprotect Sheet).";
const FILTER: &str = "Filtering isn't allowed on this protected sheet (Review › Unprotect Sheet).";
const COLUMNS: &str = "Formatting columns isn't allowed on this protected sheet (Review › Unprotect Sheet).";
const ROWS: &str = "Formatting rows isn't allowed on this protected sheet (Review › Unprotect Sheet).";

/// A protected sheet with a filtered list in A1:A4, a number beside it in B2 and again in E5, and a
/// checkbox in D2.
fn protected_sheet() -> Harness {
    let mut s = crate::support::blank_session();
    for (command, params) in [
        ("range.setValues", json!({"range": "A1", "values": [["Fruit"], ["pear"], ["fig"], ["kiwi"]]})),
        ("data.filter", json!({"range": "A1:A4"})),
        ("cell.set", json!({"cell": "B2", "input": "7"})),
        ("cell.set", json!({"cell": "E5", "input": "7"})),
        ("insert.checkbox", json!({"range": "D2"})),
        ("review.protectSheet", json!({})),
        ("selection.set", json!({"range": "B2"})),
    ] {
        s.execute(command, params).unwrap();
    }
    crate::support::stepped_harness(s)
}

fn cell(h: &Harness, a1: &str) -> Rect {
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll).cell_rect(sheet, CellRef::parse(a1).unwrap())
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

fn click(h: &mut Harness, pos: Pos2) {
    h.input_mut().events.extend([Event::PointerMoved(pos), button(pos, true), button(pos, false)]);
    h.run_steps(3);
}

/// Drags the edge between two headers, which lies at `at`, a little further.
fn drag_edge(h: &mut Harness, at: Pos2, by: Vec2) {
    let to = at + by;
    for events in [vec![Event::PointerMoved(at), button(at, true)], vec![Event::PointerMoved(at + by / 2.0)], vec![Event::PointerMoved(to)]] {
        h.input_mut().events.extend(events);
        h.step();
    }
    assert!(h.state().message.is_none(), "not while the pointer is still down");
    h.input_mut().events.push(button(to, false));
    h.run_steps(3);
}

fn key(h: &mut Harness, key: Key, modifiers: Modifiers) {
    h.input_mut().events.push(Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers });
    h.input_mut().events.push(Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers });
    h.run_steps(6);
}

/// Opens the menu of the list's filter.
fn open_filter_menu(h: &mut Harness) {
    h.state_mut().session.execute("selection.set", json!({"range": "A1"})).unwrap();
    h.run_steps(2);
    key(h, Key::ArrowDown, Modifiers::ALT);
}

/// Presses `button` in the menu of the list's filter.
fn in_filter_menu(h: &mut Harness, button: &str) {
    open_filter_menu(h);
    h.get_by_label(button).click();
    h.run_steps(3);
}

#[test]
fn a_refused_click_or_drag_says_why() {
    type Act = fn(&mut Harness);
    let clicks: [(&str, Act, &str); 11] = [
        ("Sort Ascending", |h| in_filter_menu(h, "↑  Sort Ascending"), SORT),
        (
            "Sort Ascending with Enter",
            |h| {
                open_filter_menu(h);
                h.get_by_label("↑  Sort Ascending").focus();
                h.run_steps(2);
                key(h, Key::Enter, Modifiers::NONE);
            },
            SORT,
        ),
        ("Sort Descending", |h| in_filter_menu(h, "↓  Sort Descending"), SORT),
        (
            "Enter that pastes",
            |h| {
                h.state_mut().session.execute("edit.copy", json!({})).unwrap();
                h.state_mut().session.execute("selection.set", json!({"range": "C7"})).unwrap();
                key(h, Key::Enter, Modifiers::NONE);
            },
            CELL,
        ),
        ("Apply", |h| in_filter_menu(h, "Apply"), FILTER),
        ("Clear Filter", |h| in_filter_menu(h, "Clear Filter"), FILTER),
        ("checkbox", |h| click(h, cell(h, "D2").center()), CELL),
        (
            "column width",
            |h| {
                let at = h.state().grid.rect.unwrap().top() + 5.0;
                drag_edge(h, Pos2::new(cell(h, "B2").right(), at), vec2(30.0, 0.0));
            },
            COLUMNS,
        ),
        (
            "row height",
            |h| {
                let at = h.state().grid.rect.unwrap().left() + 5.0;
                drag_edge(h, Pos2::new(at, cell(h, "B2").bottom()), vec2(0.0, 30.0));
            },
            ROWS,
        ),
        (
            "fill handle",
            |h| {
                let handle = cell(h, "B2").right_bottom() - vec2(1.0, 1.0);
                click(h, handle);
                click(h, handle);
            },
            CELL,
        ),
        (
            "Replace",
            |h| {
                key(h, Key::H, Modifiers { ctrl: true, command: true, ..Modifiers::NONE });
                h.input_mut().events.push(Event::Text("7".into()));
                h.run_steps(4);
                // The button, not the tab of that name above it.
                h.get_all_by_label("Replace").last().unwrap().click();
                h.run_steps(3);
                assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "B2", "it doesn't go on to the next one");
            },
            CELL,
        ),
    ];
    for (name, act, why) in clicks {
        let mut h = protected_sheet();
        act(&mut h);
        assert_eq!(h.state().message.as_ref().map(|(_, text)| text.as_str()), Some(why), "{name}");
    }
}

/// The same for a button that Enter presses in a dialog, and for a search that Enter starts.
#[test]
fn a_message_that_enter_brings_up_in_a_dialog_stays() {
    let nothing = "We couldn't find what you were looking for: plum";
    for (what, button, why) in [("7", "Replace", CELL), ("7", "Replace All", CELL), ("plum", "Find Next", nothing), ("plum", "", nothing)] {
        let mut h = protected_sheet();
        key(&mut h, Key::H, Modifiers { ctrl: true, command: true, ..Modifiers::NONE });
        h.input_mut().events.push(Event::Text(what.into()));
        h.run_steps(4);
        if !button.is_empty() {
            h.get_all_by_label(button).last().unwrap().focus();
            h.run_steps(2);
        }
        key(&mut h, Key::Enter, Modifiers::NONE);
        assert_eq!(h.state().message.as_ref().map(|(_, text)| text.as_str()), Some(why), "{button}");
        key(&mut h, Key::Enter, Modifiers::NONE);
        assert!(h.state().message.is_none() && h.state().dialog.is_some(), "{button}: the next Enter closes the message only");
    }
}
