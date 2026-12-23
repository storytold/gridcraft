//! Each cell of a table's Total Row has a menu of functions, by its arrow or with Alt+Down (#5440).

use crate::common::Harness;
use egui::{Event, Key, Modifiers, PointerButton, Rect};
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::core::CellRef;
use gridcraft_ui_egui::grid::{Geo, validation_arrow};
use serde_json::json;

/// The table T in A1:B4 with a Total Row below it, whose cell for Amount is active.
fn harness() -> Harness {
    let mut s = crate::support::blank_session();
    for (command, params) in [
        ("range.setValues", json!({"range": "A1", "values": [["Item", "Amount"], ["a", 1], ["b", 2], ["c", 6]]})),
        ("insert.table", json!({"range": "A1:B4", "name": "T"})),
        ("table.totalRow", json!({"table": "T", "on": true})),
        ("selection.set", json!({"cell": "B5"})),
    ] {
        s.execute(command, params).unwrap();
    }
    crate::support::stepped_harness(s)
}

/// The arrow of a cell, if it has one.
fn arrow(h: &Harness, cell: &str) -> Option<Rect> {
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    validation_arrow(sheet, &Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll), CellRef::parse(cell).unwrap())
}

fn click_arrow(h: &mut Harness) {
    let pos = arrow(h, "B5").unwrap().center();
    let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    h.input_mut().events.extend([Event::PointerMoved(pos), button(true), button(false)]);
    h.run_steps(3);
}

fn key(h: &mut Harness, key: Key, modifiers: Modifiers) {
    h.input_mut().events.push(Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers });
    h.input_mut().events.push(Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers });
    h.run_steps(3);
}

fn choose(h: &mut Harness, name: &str) {
    h.get_by_label(name).click();
    h.run_steps(3);
}

/// What the total holds.
fn total(h: &Harness) -> String {
    h.state().session.active().unwrap().wb.active().unwrap().input_text(CellRef::parse("B5").unwrap())
}

#[test]
fn the_menu_sets_the_function_of_a_total() {
    let mut h = harness();
    assert!(arrow(&h, "A5").is_some() && arrow(&h, "B4").is_none() && arrow(&h, "C5").is_none(), "only the Total Row has the menu");
    for (name, formula) in [
        ("Average", "=SUBTOTAL(101,T[Amount])"),
        ("Count", "=SUBTOTAL(103,T[Amount])"),
        ("Count Numbers", "=SUBTOTAL(102,T[Amount])"),
        ("Max", "=SUBTOTAL(104,T[Amount])"),
        ("Min", "=SUBTOTAL(105,T[Amount])"),
        ("StdDev", "=SUBTOTAL(107,T[Amount])"),
        ("Var", "=SUBTOTAL(110,T[Amount])"),
        ("None", ""),
        ("Sum", "=SUBTOTAL(109,T[Amount])"),
    ] {
        click_arrow(&mut h);
        choose(&mut h, name);
        assert_eq!(total(&h), formula, "{name}");
        assert!(h.query_by_label("StdDev").is_none(), "choosing closes the menu");
        click_arrow(&mut h);
        assert!(h.get_by_label(name).is_focused(), "{name} is marked the next time");
        key(&mut h, Key::Escape, Modifiers::NONE);
    }
    click_arrow(&mut h);
    choose(&mut h, "More Functions…");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("insertFunction"));
}

#[test]
fn the_menu_works_from_the_keyboard() {
    let mut h = harness();
    key(&mut h, Key::ArrowDown, Modifiers::ALT);
    assert!(h.get_by_label("Sum").is_focused(), "it opens at the function of the total");
    key(&mut h, Key::ArrowUp, Modifiers::NONE);
    key(&mut h, Key::ArrowUp, Modifiers::NONE);
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(total(&h), "=SUBTOTAL(104,T[Amount])");
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "B5", "the keys stay in the menu");

    // The menu doesn't tell the function of a formula that a protected sheet hides.
    let run = |h: &mut Harness, command: &str, params| h.state_mut().session.execute(command, params).unwrap();
    run(&mut h, "home.formatCells", json!({"range": "B5", "style": {"protection": {"locked": false, "hidden": true}}}));
    run(&mut h, "review.protectSheet", json!({}));
    key(&mut h, Key::ArrowDown, Modifiers::ALT);
    assert!(h.get_by_label("None").is_focused());
    key(&mut h, Key::Escape, Modifiers::NONE);
    run(&mut h, "review.unprotectSheet", json!({}));

    // Nothing is marked for a formula that isn't in the menu.
    h.state_mut().session.execute("cell.set", json!({"cell": "B5", "input": "=SUBTOTAL(109,T[Amount])*2"})).unwrap();
    key(&mut h, Key::ArrowDown, Modifiers::ALT);
    assert!(h.get_by_label("None").is_focused());
    key(&mut h, Key::Escape, Modifiers::NONE);
    assert!(h.query_by_label("StdDev").is_none());
    assert_eq!(total(&h), "=SUBTOTAL(109,T[Amount])*2");
    key(&mut h, Key::ArrowUp, Modifiers::NONE);
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "B4", "the sheet has the keyboard again");
}

#[test]
fn a_list_in_a_total_row_cell_comes_first() {
    let mut h = harness();
    h.state_mut().session.execute("data.validation", json!({"range": "B5", "type": "list", "formula1": "\"Red,Green\""})).unwrap();
    click_arrow(&mut h);
    assert!(h.query_by_label("StdDev").is_none());
    choose(&mut h, "Green");
    assert_eq!(total(&h), "Green");
}
