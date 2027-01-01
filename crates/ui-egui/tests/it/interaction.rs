//! UI interaction tests: real egui input through the whole app (no GPU needed).

use egui::{Event, Key, Modifiers, PointerButton};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::i18n::Language;
use gridcraft_ui_egui::{SheetApp, grid::Geo};
use serde_json::json;

/// Builds the standard interaction harness around the caller's session with four warm-up passes.
fn harness(session: Session) -> egui_kittest::Harness<'static, SheetApp> {
    crate::support::harness(session, 4)
}

fn blank() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s
}

#[test]
fn the_formulas_ribbon_keeps_watch_window_inside_the_ribbon() {
    // Regression test for #360 (#342): Watch Window was a fourth small button in a column of
    // three, so it hung below the ribbon and was cut off.
    fn texts(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, out)),
            egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
            _ => {}
        }
    }
    let mut h = harness(blank());
    h.state_mut().ui.ribbon_tab = "Formulas".into();
    h.run_steps(3);
    // Ribbon button labels are painted text: find them among the frame's shapes.
    let mut painted = Vec::new();
    h.output().shapes.iter().for_each(|c| texts(&c.shape, &mut painted));
    let bottom_of = |word: &str| painted.iter().filter(|(s, _)| s.contains(word)).map(|(_, r)| r.bottom()).fold(f32::NEG_INFINITY, f32::max);
    // "Calculation Options" is a big button whose second line sits at the foot of the ribbon.
    let (watch, foot) = (bottom_of("Window"), bottom_of("Options"));
    assert!(watch.is_finite() && foot.is_finite(), "the Formulas ribbon paints Watch Window and Calculation Options");
    assert!(watch <= foot + 0.5, "Watch Window's label ends at y={watch}, below the ribbon's last label row (y={foot})");
}

#[test]
fn vertical_scrollbar_pages_and_drags_without_changing_selection() {
    let mut h = harness(blank());
    let grid = h.state().grid.rect.unwrap();
    let cells = h.state().grid.cells_rect.unwrap();
    let p = egui::pos2(grid.right() + 7.0, cells.bottom() - 20.0);
    h.input_mut().events.push(Event::PointerMoved(p));
    h.input_mut().events.push(Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(2);
    h.input_mut().events.push(Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert!(h.state().view().scroll.y > 0.0, "clicking the scrollbar track scrolls down");
    assert_eq!(h.state().session.active().unwrap().selection.active, CellRef::new(0, 0));

    h.state_mut().view_mut().unwrap().scroll.y = 0.0;
    h.run_steps(2);
    let start = egui::pos2(grid.right() + 7.0, cells.top() + 8.0);
    h.input_mut().events.push(Event::PointerMoved(start));
    h.input_mut().events.push(Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(2);
    let end = start + egui::vec2(0.0, 80.0);
    h.input_mut().events.push(Event::PointerMoved(end));
    h.run_steps(2);
    let dragged = h.state().view().scroll.y;
    assert!(dragged > 0.0, "dragging the thumb scrolls down");
    h.run_steps(3);
    assert_eq!(h.state().view().scroll.y, dragged, "holding the thumb still must not keep scrolling");
    h.input_mut().events.push(Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().selection.active, CellRef::new(0, 0));
}

/// The first column painted right of the frozen ones.
fn first_scrolled_col(h: &egui_kittest::Harness<'static, SheetApp>) -> u32 {
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = app.grid.geo.as_ref().unwrap();
    geo.col_at(sheet, geo.cells.left() + geo.frozen_w + 0.5)
}

fn click(h: &mut egui_kittest::Harness<'static, SheetApp>, p: egui::Pos2) {
    h.input_mut().events.push(Event::PointerMoved(p));
    h.input_mut().events.push(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(2);
    h.input_mut().events.push(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

#[test]
fn horizontal_scrollbar_pages_and_drags_across_a_wide_sheet() {
    let mut wb = gridcraft_engine::model::Workbook::new();
    let sh = wb.sheet_mut(0).unwrap();
    for c in 0..26 {
        sh.set_value(CellRef::new(0, c), Value::text(format!("col {}", c + 1)));
    }
    // Column A frozen: a page is the scrolling part only.
    sh.freeze = Some((0, 1));
    let mut s = Session::new();
    s.add_document(gridcraft_engine::DocState::new(wb, None, "Book1".into(), gridcraft_engine::Trust::Local));
    let mut h = harness(s);
    let track = h.state().grid.hscroll.expect("the tab bar has a horizontal scrollbar");
    assert!(track.width() >= 200.0, "the scrollbar gets a usable share of the tab bar: {track:?}");
    assert_eq!(first_scrolled_col(&h), 1);

    let page = {
        let geo = h.state().grid.geo.as_ref().unwrap();
        (geo.cells.width() - geo.frozen_w) / geo.z
    };
    click(&mut h, egui::pos2(track.right() - 6.0, track.center().y));
    let scrolled = h.state().view().scroll.x;
    assert!((scrolled - page).abs() < 0.5, "clicking the track right of the thumb scrolls one page: {scrolled} vs {page}");
    assert!(first_scrolled_col(&h) > 1);
    let geo = h.state().grid.geo.clone().unwrap();
    let sheet = h.state().session.active().unwrap().wb.active().unwrap().clone();
    assert_eq!(geo.x(&sheet, 0), geo.cells.left(), "the frozen column stays put");
    click(&mut h, egui::pos2(track.right() - 6.0, track.center().y));
    let further = h.state().view().scroll.x;
    click(&mut h, egui::pos2(track.left() + 2.0, track.center().y));
    assert!(h.state().view().scroll.x < further, "clicking left of the thumb scrolls back");

    h.state_mut().view_mut().unwrap().scroll.x = 0.0;
    h.run_steps(2);
    let start = egui::pos2(track.left() + 6.0, track.center().y);
    h.input_mut().events.push(Event::PointerMoved(start));
    h.input_mut().events.push(Event::PointerButton { pos: start, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(2);
    let end = start + egui::vec2(120.0, 0.0);
    h.input_mut().events.push(Event::PointerMoved(end));
    h.run_steps(2);
    let dragged = h.state().view().scroll.x;
    assert!(first_scrolled_col(&h) > 1, "dragging the thumb right changes the first visible column");
    h.run_steps(3);
    assert_eq!(h.state().view().scroll.x, dragged, "holding the thumb still must not keep scrolling");
    h.input_mut().events.push(Event::PointerButton { pos: end, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().selection.active, CellRef::new(0, 0));
}

fn key(h: &mut egui_kittest::Harness<'static, SheetApp>, k: Key, m: Modifiers) {
    h.input_mut().events.push(Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: m });
    h.input_mut().events.push(Event::Key { key: k, physical_key: None, pressed: false, repeat: false, modifiers: m });
    h.run_steps(2);
}

fn text(h: &mut egui_kittest::Harness<'static, SheetApp>, t: &str) {
    h.input_mut().events.push(Event::Text(t.into()));
    h.run_steps(2);
}

fn value(h: &egui_kittest::Harness<'static, SheetApp>, a: &str) -> Value {
    h.state().session.active().and_then(|d| d.wb.active().map(|s| s.value(CellRef::parse(a).unwrap_or_default()))).unwrap_or_default()
}

fn click_cell(h: &mut egui_kittest::Harness<'static, SheetApp>, cell: &str) {
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    let pos = geo.cell_rect(sheet, CellRef::parse(cell).unwrap()).center();
    h.input_mut().events.extend([
        Event::PointerMoved(pos),
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ]);
    h.run_steps(2);
}

fn click_chart(h: &mut egui_kittest::Harness<'static, SheetApp>, id: u32) {
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    let anchor = sheet.charts.iter().find(|chart| chart.id == id).unwrap().anchor;
    let pos = egui::pos2(geo.x(sheet, anchor.cell.col) + anchor.dx * geo.z, geo.y(sheet, anchor.cell.row) + anchor.dy * geo.z)
        + egui::vec2(anchor.width, anchor.height) * geo.z / 2.0;
    h.input_mut().events.extend([
        Event::PointerMoved(pos),
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
    ]);
    h.run_steps(2);
}

#[test]
fn keyboard_navigation_does_not_replay_the_last_pointer_click() {
    let mut h = harness(blank());
    click_cell(&mut h, "B2");
    for (key_code, modifiers, expected) in [
        (Key::Enter, Modifiers::NONE, "B3"),
        (Key::Enter, Modifiers::NONE, "B4"),
        (Key::Enter, Modifiers::NONE, "B5"),
        (Key::Enter, Modifiers::SHIFT, "B4"),
        (Key::Tab, Modifiers::NONE, "C4"),
        // #911: Enter after a Tab goes back to the column the Tab started from.
        (Key::Enter, Modifiers::NONE, "B5"),
    ] {
        key(&mut h, key_code, modifiers);
        let selection = &h.state().session.active().unwrap().selection;
        assert_eq!(selection.active.a1(), expected);
        assert_eq!(selection.anchor, selection.active);
        assert!(h.state().editor.is_none(), "navigation must not start editing at the old pointer location");
    }
    // A subsequent real pointer click must still select the clicked cell.
    click_cell(&mut h, "D6");
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "D6");
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "D7");
}

#[test]
fn space_toggles_the_active_checkbox_without_clicking_the_hovered_cell() {
    let mut session = blank();
    session.execute("insert.checkbox", json!({"range": "A1:B1"})).unwrap();
    let mut h = harness(session);
    click_cell(&mut h, "A1");
    assert_eq!(value(&h, "A1"), Value::Bool(true));
    key(&mut h, Key::ArrowRight, Modifiers::NONE);
    key(&mut h, Key::Space, Modifiers::NONE);
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "B1");
    assert_eq!(value(&h, "A1"), Value::Bool(true), "the old pointer location must remain unchanged");
    assert_eq!(value(&h, "B1"), Value::Bool(true));
    assert!(h.state().editor.is_none());
}

#[test]
/// Name Box Enter selects A1; the next grid Enter moves down to A2.
fn name_box_enter_goes_to_the_typed_cell_not_the_one_below() {
    // #247: typing A1 in the Name Box and pressing Enter selected A2; the grid replayed the Enter.
    let mut h = harness(blank());
    h.state_mut().session.run("selection.set", json!({"cell": "C5"})).unwrap();
    h.run_steps(2);
    h.ctx.memory_mut(|m| m.request_focus(egui::Id::unique("gridcraft.name_box")));
    h.run_steps(2);
    h.input_mut().events.push(Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND });
    h.input_mut().events.push(Event::Text("A1".into()));
    h.run_steps(2);
    key(&mut h, Key::Enter, Modifiers::NONE);
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().selection.active, CellRef::new(0, 0));
    assert!(h.state().name_box.is_none());
    // The grid has the focus back: a plain Enter there still moves down.
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(h.state().session.active().unwrap().selection.active, CellRef::new(1, 0));
}

#[test]
fn name_box_shows_a_name_defined_on_a_sheet_with_an_apostrophe() {
    // #1458: the quotes of `'Bob''s'!$A$1:$B$2` were taken off without reading `''` as `'`.
    let mut h = harness(blank());
    let session = &mut h.state_mut().session;
    session.run("home.insertSheet", json!({"name": "Bob's"})).unwrap();
    session.run("sheet.activate", json!({"sheet": "Bob's"})).unwrap();
    session.run("formulas.defineName", json!({"name": "Box", "refersTo": "='Bob''s'!$A$1:$B$2"})).unwrap();
    session.run("selection.set", json!({"range": "A1:B2"})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().name_box_text(), "Box");
}

#[test]
/// Typing and Enter commit 42 in A1; `=A1*2` and Tab commit 84 in A2 and move to B2, with accessibility checks.
fn typing_enters_values_and_moves_down() {
    let mut h = harness(blank());
    text(&mut h, "42");
    assert!(h.state().editor.is_some(), "typing starts editing");
    h.check_accessibility();
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(value(&h, "A1"), Value::Number(42.0));
    text(&mut h, "=A1*2");
    h.check_accessibility();
    key(&mut h, Key::Tab, Modifiers::NONE);
    assert_eq!(value(&h, "A2"), Value::Number(84.0));
    let active = h.state().session.active().map(|d| d.selection.active.a1());
    assert_eq!(active.as_deref(), Some("B2"));
}

#[test]
fn enter_after_tabs_returns_to_the_column_where_the_tabs_started() {
    // #911: Excel moves to the next row in the column the run of Tabs started from.
    let mut h = harness(blank());
    for t in ["a", "b"] {
        text(&mut h, t);
        key(&mut h, Key::Tab, Modifiers::NONE);
    }
    text(&mut h, "c");
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(value(&h, "C1"), Value::from("c"));
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "A2");
    // The next Enter is an ordinary one again.
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "A3");
}

#[test]
fn moving_with_an_arrow_ends_the_run_of_tabs() {
    let mut h = harness(blank());
    key(&mut h, Key::Tab, Modifiers::NONE);
    key(&mut h, Key::ArrowRight, Modifiers::NONE);
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "C2");
}

#[test]
fn an_arrow_that_commits_typing_ends_the_run_of_tabs() {
    // Excel 365 from B2: the arrow is an ordinary move, neither one more Tab (Right) nor an Enter
    // back to the starting column (Down).
    for (arrow, after_enter) in [(Key::ArrowRight, "D3"), (Key::ArrowDown, "C4")] {
        let mut s = blank();
        s.execute("selection.set", json!({"cell": "B2"})).unwrap();
        let mut h = harness(s);
        text(&mut h, "a");
        key(&mut h, Key::Tab, Modifiers::NONE);
        text(&mut h, "b");
        key(&mut h, arrow, Modifiers::NONE);
        assert_eq!(value(&h, "C2"), Value::from("b"), "{arrow:?}");
        key(&mut h, Key::Enter, Modifiers::NONE);
        assert_eq!(h.state().session.active().unwrap().selection.active.a1(), after_enter, "{arrow:?}");
    }
}

#[test]
fn arrows_escape_and_undo() {
    let mut h = harness(blank());
    key(&mut h, Key::ArrowDown, Modifiers::NONE);
    key(&mut h, Key::ArrowRight, Modifiers::NONE);
    assert_eq!(h.state().session.active().map(|d| d.selection.active.a1()).as_deref(), Some("B2"));
    text(&mut h, "hello");
    key(&mut h, Key::Escape, Modifiers::NONE);
    assert_eq!(value(&h, "B2"), Value::Empty);
    text(&mut h, "x");
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(value(&h, "B2"), Value::from("x"));
    key(&mut h, Key::Z, Modifiers::COMMAND);
    assert_eq!(value(&h, "B2"), Value::Empty);
}

#[test]
fn undo_and_redo_reach_the_sheet_while_find_and_replace_is_open() {
    let mut h = harness(blank());
    for t in ["x1", "x2"] {
        text(&mut h, t);
        key(&mut h, Key::Enter, Modifiers::NONE);
    }
    h.state_mut().open_dialog("find", json!({"replace": true}));
    h.run_steps(3);
    if let Some(d) = h.state_mut().dialog.as_mut() {
        d.values.insert("what".into(), json!("x"));
        d.values.insert("with".into(), json!("y"));
    }
    h.run_steps(2);
    h.get_by_label("Replace All").click();
    h.run_steps(3);
    assert_eq!((value(&h, "A1"), value(&h, "A2")), (Value::from("y1"), Value::from("y2")));
    // Keyboard focus on a button must not reserve Undo/Redo for text editing.
    h.get_by_label("Replace All").focus();
    h.run_steps(2);
    assert!(h.ctx.egui_wants_keyboard_input());
    assert!(!h.ctx.text_edit_focused());
    key(&mut h, Key::Z, Modifiers::COMMAND);
    assert!(h.state().dialog.is_some(), "the dialog stays open");
    assert_eq!((value(&h, "A1"), value(&h, "A2")), (Value::from("x1"), Value::from("x2")), "one Undo takes back the whole Replace All");
    key(&mut h, Key::Y, Modifiers::COMMAND);
    assert_eq!((value(&h, "A1"), value(&h, "A2")), (Value::from("y1"), Value::from("y2")));
    // The Mac Redo shortcut works too, as it does on the sheet.
    key(&mut h, Key::Z, Modifiers::COMMAND);
    assert_eq!(value(&h, "A1"), Value::from("x1"));
    key(&mut h, Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!((value(&h, "A1"), value(&h, "A2")), (Value::from("y1"), Value::from("y2")));
    assert!(h.state().dialog.is_some(), "the dialog is still open");
    h.get_by_label("Find what:").focus();
    h.run_steps(2);
    assert!(h.ctx.text_edit_focused());
    let before = h.state().dialog.as_ref().unwrap().values.get("what").cloned();
    h.input_mut().events.push(Event::Text("extra".into()));
    h.run_steps(2);
    assert_ne!(h.state().dialog.as_ref().unwrap().values.get("what"), before.as_ref());
    key(&mut h, Key::Z, Modifiers::COMMAND);
    assert_eq!(h.state().dialog.as_ref().unwrap().values.get("what"), before.as_ref(), "Undo restores the Find field");
    assert_eq!((value(&h, "A1"), value(&h, "A2")), (Value::from("y1"), Value::from("y2")), "text-field Undo leaves the sheet alone");
}

#[test]
fn find_message_blocks_workbook_undo_and_redo() {
    let mut session = blank();
    session.execute("cell.set", json!({"cell": "A1", "input": "first"})).unwrap();
    session.execute("cell.set", json!({"cell": "A1", "input": "second"})).unwrap();
    session.execute("edit.undo", json!({})).unwrap();
    let mut h = harness(session);
    h.state_mut().open_dialog("find", json!({"replace": true}));
    h.run_steps(3);
    // An empty search raises the real modal error over Find and Replace.
    h.get_by_label("Replace All").click();
    h.run_steps(3);
    assert!(h.state().message.is_some());
    assert!(!h.ctx.text_edit_focused());
    for (key_code, modifiers) in [(Key::Z, Modifiers::COMMAND), (Key::Y, Modifiers::COMMAND), (Key::Z, Modifiers::COMMAND | Modifiers::SHIFT)] {
        key(&mut h, key_code, modifiers);
        assert_eq!(value(&h, "A1"), Value::from("first"), "the message blocks workbook shortcuts");
        assert!(h.state().message.is_some());
    }
    h.state_mut().message = None;
    h.run_steps(2);
    h.get_by_label("Replace All").focus();
    h.run_steps(2);
    key(&mut h, Key::Y, Modifiers::COMMAND);
    assert_eq!(value(&h, "A1"), Value::from("second"), "Redo works again after dismissing the message");
}
#[test]
fn shift_arrows_in_point_mode_extend_from_the_pointed_cell() {
    let mut s = blank();
    s.execute("selection.set", json!({"cell": "A11"})).unwrap();
    let mut h = harness(s);
    text(&mut h, "=SUM(");
    key(&mut h, Key::ArrowUp, Modifiers::NONE);
    let edited = |h: &egui_kittest::Harness<'static, SheetApp>| h.state().editor.as_ref().map(|e| e.text.clone());
    assert_eq!(edited(&h).as_deref(), Some("=SUM(A10"));
    // Shift is held down, as on a real keyboard: the backend reports it before the arrow keys.
    h.input_mut().events.push(Event::ModifiersChanged(Modifiers::SHIFT));
    for expected in ["=SUM(A9:A10", "=SUM(A8:A10", "=SUM(A7:A10"] {
        key(&mut h, Key::ArrowUp, Modifiers::SHIFT);
        assert_eq!(edited(&h).as_deref(), Some(expected));
    }
    key(&mut h, Key::ArrowDown, Modifiers::SHIFT);
    assert_eq!(edited(&h).as_deref(), Some("=SUM(A8:A10"), "Shift+Down shrinks back towards the anchor");
}

#[test]
fn ctrl_arrows_in_point_mode_jump_to_the_edge_of_the_data() {
    // Typing `=COUNTIF(`, clicking the top of a column and pressing Ctrl+Shift+Down (⌘⇧↓) points
    // at the whole column of data, as the same keys select it outside an edit.
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1:B5", "values": [[1, 2], [3, 4], [5, 6], [7, 8], [9, 10]]})).unwrap();
    s.execute("selection.set", json!({"cell": "D1"})).unwrap();
    let mut h = harness(s);
    text(&mut h, "=COUNTIF(");
    click_cell(&mut h, "A1");
    let edited = |h: &egui_kittest::Harness<'static, SheetApp>| h.state().editor.as_ref().map(|e| e.text.clone());
    assert_eq!(edited(&h).as_deref(), Some("=COUNTIF(A1"));
    h.input_mut().events.push(Event::ModifiersChanged(Modifiers::COMMAND | Modifiers::SHIFT));
    key(&mut h, Key::ArrowDown, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(edited(&h).as_deref(), Some("=COUNTIF(A1:A5"), "Ctrl+Shift+Down extends to the last filled cell");
    key(&mut h, Key::ArrowRight, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(edited(&h).as_deref(), Some("=COUNTIF(A1:B5"), "Ctrl+Shift+Right extends the moving end across the data");
    key(&mut h, Key::ArrowDown, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(edited(&h).as_deref(), Some("=COUNTIF(A:B"), "past the data, Ctrl+Shift+Down reaches the sheet edge (written as whole columns)");
    h.input_mut().events.push(Event::ModifiersChanged(Modifiers::COMMAND));
    key(&mut h, Key::ArrowUp, Modifiers::COMMAND);
    assert_eq!(edited(&h).as_deref(), Some("=COUNTIF(B5"), "Ctrl+Up without Shift points at the next filled cell");
    h.input_mut().events.push(Event::ModifiersChanged(Modifiers::NONE));
    key(&mut h, Key::ArrowUp, Modifiers::NONE);
    assert_eq!(edited(&h).as_deref(), Some("=COUNTIF(B4"), "a plain arrow still moves one cell");
    // An automation tool (osascript `key code`) presses and releases within one frame, so by the
    // time the frame runs `i.modifiers` is already empty: the modifiers that count are the ones on
    // the press event.
    h.input_mut().events.extend([
        Event::Key { key: Key::ArrowUp, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND },
        Event::ModifiersChanged(Modifiers::NONE),
        Event::Key { key: Key::ArrowUp, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE },
    ]);
    h.run_steps(2);
    assert_eq!(edited(&h).as_deref(), Some("=COUNTIF(B1"), "Command released in the same frame as the press still jumps");
}

#[test]
fn shortcuts_format_and_extend() {
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2], [3, 4]]})).unwrap();
    let mut h = harness(s);
    key(&mut h, Key::ArrowRight, Modifiers::SHIFT);
    key(&mut h, Key::ArrowDown, Modifiers::SHIFT);
    assert_eq!(h.state().session.active().map(|d| d.selection.a1()).as_deref(), Some("A1:B2"));
    key(&mut h, Key::B, Modifiers::COMMAND);
    let bold = h.state_mut().session.run("cell.get", json!({"cell": "B2"})).unwrap()["style"]["font"]["bold"].clone();
    assert_eq!(bold, json!(true));
    key(&mut h, Key::Delete, Modifiers::NONE);
    assert_eq!(value(&h, "A1"), Value::Empty);
}

#[test]
fn delete_key_removes_the_selected_chart() {
    let mut session = blank();
    session.execute("range.setValues", json!({"range": "A1:B2", "values": [[1, 2], [3, 4]]})).unwrap();
    let id = session.execute("insert.chart", json!({"range": "A1:B2", "at": "D2"})).unwrap()["chart"].as_u64().unwrap() as u32;
    let mut h = harness(session);

    click_cell(&mut h, "C10");
    click_chart(&mut h, id);
    assert_eq!(h.state().selected_chart(), Some(id));

    key(&mut h, Key::Delete, Modifiers::NONE);

    assert!(h.state().session.active().unwrap().wb.active().unwrap().charts.is_empty());
    assert_eq!(h.state().selected_chart(), None);
    assert_eq!(value(&h, "A1"), Value::Number(1.0));
}

#[test]
fn inserted_chart_is_selected_so_delete_removes_it() {
    // #668, #256: after Insert › Chart the selection stayed on the source cells, so Delete
    // cleared the data and left the chart behind.
    let mut session = blank();
    session.execute("range.setValues", json!({"range": "A1:B2", "values": [[1, 2], [3, 4]]})).unwrap();
    session.execute("selection.set", json!({"range": "A1:B2"})).unwrap();
    let mut h = harness(session);

    let id = h.state_mut().run("insert.chart", json!({"type": "column"})).unwrap()["chart"].as_u64().unwrap() as u32;
    h.run_steps(2);
    assert_eq!(h.state().selected_chart(), Some(id), "the new chart is selected");

    key(&mut h, Key::Delete, Modifiers::NONE);

    assert!(h.state().session.active().unwrap().wb.active().unwrap().charts.is_empty());
    assert_eq!(value(&h, "A1"), Value::Number(1.0));
}

#[test]
fn insert_column_or_bar_menu_inserts_a_hundred_percent_stacked_bar() {
    // Insert › Column or Bar (keytip N, C1) lists the column and bar types of the All Charts list.
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "North", "South"], ["Q1", 10, 30], ["Q2", 30, 10]]})).unwrap();
    s.execute("selection.set", json!({"range": "A1:C3"})).unwrap();
    let mut h = harness(s);
    key(&mut h, Key::F10, Modifiers::NONE);
    for (k, t) in [(Key::N, "n"), (Key::C, "c"), (Key::Num1, "1")] {
        h.input_mut().events.push(Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.input_mut().events.push(Event::Text(t.into()));
        h.input_mut().events.push(Event::Key { key: k, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    h.run_steps(2);
    for label in ["Clustered Column", "Stacked Column", "100% Stacked Column", "Clustered Bar", "Stacked Bar", "100% Stacked Bar"] {
        assert!(h.query_by_role_and_label(egui::accesskit::Role::Button, label).is_some(), "the menu lists {label}");
    }
    h.get_by_role_and_label(egui::accesskit::Role::Button, "100% Stacked Bar").click();
    h.run_steps(2);
    let kinds: Vec<_> = h.state().session.active().unwrap().wb.active().unwrap().charts.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [gridcraft_engine::model::ChartKind::BarStacked100]);
}

#[test]
fn insert_line_or_area_menu_inserts_hundred_percent_stacked_lines() {
    // Insert › Line or Area (keytip N, N1) lists both 100% stacked line types.
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "North", "South"], ["Q1", 10, 30], ["Q2", 30, 10]]})).unwrap();
    s.execute("selection.set", json!({"range": "A1:C3"})).unwrap();
    let mut h = harness(s);
    for label in ["100% Stacked Line", "100% Stacked Line with Markers"] {
        key(&mut h, Key::F10, Modifiers::NONE);
        for (k, t) in [(Key::N, "n"), (Key::N, "n"), (Key::Num1, "1")] {
            h.input_mut().events.push(Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
            h.input_mut().events.push(Event::Text(t.into()));
            h.input_mut().events.push(Event::Key { key: k, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE });
            h.run_steps(2);
        }
        h.run_steps(2);
        h.get_by_role_and_label(egui::accesskit::Role::Button, label).click();
        h.run_steps(2);
    }
    let kinds: Vec<_> = h.state().session.active().unwrap().wb.active().unwrap().charts.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [gridcraft_engine::model::ChartKind::LineStacked100, gridcraft_engine::model::ChartKind::LineStacked100Markers]);
}

#[test]
/// Every main ribbon tab and dark mode render with accessibility checks.
fn renders_every_ribbon_tab_without_panicking() {
    let mut s = Session::new();
    s.execute("file.new", json!({"sample": "sales"})).unwrap();
    let mut h = harness(s);
    for tab in ["Home", "Insert", "Draw", "Page Layout", "Formulas", "Data", "Review", "View", "Automate"] {
        h.state_mut().ui.ribbon_tab = tab.into();
        h.run_steps(2);
        h.check_accessibility();
    }
    h.state_mut().ui.dark = true;
    h.run_steps(3);
    h.check_accessibility();
}

#[test]
/// Language commands are listed and every available locale renders and persists; CJK locales are omitted when craft fonts are absent.
fn language_switch_renders_the_ribbon_and_persists() {
    let mut h = harness(blank());
    // English by default whatever the host's locale: only the desktop app reads the system language.
    assert_eq!(h.state().ui.language, Language::En);
    // The language commands are listed with the other UI commands.
    let ctx = h.ctx.clone();
    let gridcraft_ui_egui::control::Outcome::Done(listed) = gridcraft_ui_egui::control::handle(h.state_mut(), &ctx, "engine.commands", &json!({}))
    else {
        panic!("engine.commands returns a response");
    };
    let ids: Vec<&str> = listed["result"].as_array().into_iter().flatten().filter_map(|c| c["id"].as_str()).collect();
    for id in ["app.language.set", "app.language.english", "app.language.japanese"] {
        assert!(ids.contains(&id), "engine.commands lists {id}");
    }
    // A minimal CI image has egui's bundled faces but no Japanese/Korean/Chinese face. Those
    // catalogs are exercised when the pinned craft-fonts input is present; skipping them here is
    // the documented no-font gap, not a missing-glyph or accessibility opt-out.
    let languages: Vec<Language> = Language::ALL
        .into_iter()
        .filter(|l| gridcraft_ui_egui::theme::craft_fonts_loaded() || !matches!(l, Language::Ja | Language::Ko | Language::Zh))
        .collect();
    for language in languages {
        h.state_mut().run("app.language.set", json!({"language": language.code()})).unwrap();
        h.run_steps(2); // every available locale renders the ribbon without panicking
        h.check_accessibility();
        assert_eq!(h.state().ui.language, language);
        let restored: gridcraft_ui_egui::UiState = serde_json::from_str(&serde_json::to_string(&h.state().ui).unwrap()).unwrap();
        assert_eq!(restored.language, language);
    }
    h.state_mut().run("app.language.set", json!({"language": "en"})).unwrap();
    assert_eq!(h.state().ui.language, Language::En);
}

#[test]
/// The PivotTable Fields pane and its field menus switch to Spanish.
fn pivot_fields_pane_follows_the_interface_language() {
    // #858: the PivotTable Fields pane and its field menus stayed in English after switching to Spanish.
    let mut h = harness(blank());
    h.state_mut().run("range.setValues", json!({"range": "A1:B3", "values": [["Region", "Sales"], ["North", 10], ["South", 20]]})).unwrap();
    h.state_mut().run("insert.pivotTable", json!({"source": "Sheet1!$A$1:$B$3", "rows": ["Region"]})).unwrap();
    h.state_mut().run("app.language.set", json!({"language": "es"})).unwrap();
    h.run_steps(4);
    h.check_accessibility();
    let es = |english| Language::Es.tr(english);
    for english in ["PivotTable Fields", "Rows", "Values", "Refresh", "Calculated Field…"] {
        assert!(h.query_by_label(es(english)).is_some(), "the pane shows `{}`", es(english));
    }
    if es("PivotTable Fields") != "PivotTable Fields" {
        assert!(h.query_by_label("PivotTable Fields").is_none());
    }
    h.get_by_label("Region ▾").click();
    h.run_steps(2);
    h.check_accessibility();
    for english in ["Move to Column Labels", "Group by Years", "Remove Field"] {
        assert!(h.query_by_label(es(english)).is_some(), "the field menu shows `{}`", es(english));
    }
    if es("Remove Field") != "Remove Field" {
        assert!(h.query_by_label("Remove Field").is_none());
    }
}

#[test]
fn pivot_fields_pane_reuses_its_field_list_until_the_workbook_changes() {
    // #2113: the pane ran `pivot.fields`, a scan of the whole source list, on every frame.
    let mut h = harness(blank());
    h.state_mut().run("range.setValues", json!({"range": "A1:B3", "values": [["Region", "Sales"], ["North", 10], ["South", 20]]})).unwrap();
    h.state_mut().run("insert.pivotTable", json!({"source": "Sheet1!$A$1:$B$3", "rows": ["Region"], "destination": "Sheet1!D1"})).unwrap();
    h.run_steps(2);
    assert!(h.query_by_label("Sales").is_some(), "the pane lists the source fields");
    let (key, mut info) = h.state().grid.pivot_fields.clone().expect("the pane keeps its field list");
    info["fields"][1]["name"] = json!("Cached");
    h.state_mut().grid.pivot_fields = Some((key, info));
    h.run_steps(2);
    assert!(h.query_by_label("Cached").is_some(), "repaints reuse the kept list instead of scanning the source again");
    h.state_mut().run("cell.set", json!({"cell": "B1", "input": "Revenue"})).unwrap();
    h.run_steps(2);
    assert!(h.query_by_label("Cached").is_none(), "an edit drops the kept list");
    assert!(h.query_by_label("Revenue").is_some(), "the pane shows the edited source");
    h.state_mut().run("edit.undo", json!({})).unwrap();
    h.run_steps(2);
    assert!(h.query_by_label("Sales").is_some(), "undo brings the previous field list back");
}

#[test]
fn format_cells_draws_its_labels_in_the_interface_language() {
    let mut h = harness(blank());
    h.state_mut().run("app.language.set", json!({"language": "de"})).unwrap();
    h.state_mut().open_dialog("formatCells", json!({"tab": "Number"}));
    h.run_steps(2);
    let scientific = Language::De.tr("Scientific");
    assert!(h.query_by_label(scientific).is_some(), "the Number tab's categories are translated");
    if scientific != "Scientific" {
        assert!(h.query_by_label("Scientific").is_none(), "no English category is left");
    }
    h.get_by_label(scientific).click();
    h.run_steps(2);
    let style = &h.state().dialog.as_ref().unwrap().values["style"];
    assert_eq!(style["num_fmt"], json!("0.00E+00"), "a translated category still applies its code");
    h.state_mut().dialog = None;
    h.state_mut().run("app.language.set", json!({"language": "en"})).unwrap();
    h.state_mut().open_dialog("formatCells", json!({"tab": "Number"}));
    h.run_steps(2);
    assert!(h.query_by_label("Scientific").is_some(), "English is unchanged");
}

#[test]
fn name_manager_new_and_edit_open_the_name_dialog_and_come_back() {
    // #238: New… in the Name Manager did nothing (the manager put itself back over the dialog it
    // had just opened).
    let mut h = harness(blank());
    h.state_mut().open_dialog("nameManager", json!({}));
    h.run_steps(4);
    h.get_by_label("New…").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.title.as_str()), Some("New Name"));
    if let Some(d) = h.state_mut().dialog.as_mut() {
        d.values.insert("name".into(), json!("Total"));
        d.values.insert("refersTo".into(), json!("=Sheet1!$A$1"));
    }
    h.run_steps(1);
    key(&mut h, Key::Enter, Modifiers::NONE);
    h.run_steps(2);
    let names = |h: &egui_kittest::Harness<'static, SheetApp>| {
        h.state().session.active().unwrap().wb.names.iter().map(|n| n.name.clone()).collect::<Vec<_>>()
    };
    assert_eq!(names(&h), ["Total"]);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("nameManager"), "OK returns to the Name Manager");

    h.get_by_label("Edit…").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.title.as_str()), Some("Edit Name"));
    if let Some(d) = h.state_mut().dialog.as_mut() {
        d.values.insert("name".into(), json!("GrandTotal"));
    }
    h.run_steps(1);
    key(&mut h, Key::Enter, Modifiers::NONE);
    h.run_steps(2);
    assert_eq!(names(&h), ["GrandTotal"], "Edit renames instead of adding a second name");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("nameManager"));
}

#[test]
fn recommended_charts_dialog_inserts_the_chosen_chart() {
    // #215: Recommended Charts opens a dialog of chart types for the data instead of inserting a
    // column chart straight away; OK inserts the one picked.
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Fruit", "Sales"], ["Apples", 5], ["Pears", 3], ["Plums", 2]]})).unwrap();
    s.execute("selection.set", json!({"range": "A1:B4"})).unwrap();
    let mut h = harness(s);
    h.state_mut().open_dialog("recommendedCharts", json!({}));
    h.run_steps(4);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("recommendedCharts"));
    h.get_by_label("Pie").click();
    h.run_steps(2);
    key(&mut h, Key::Enter, Modifiers::NONE);
    h.run_steps(2);
    assert!(h.state().dialog.is_none());
    let kinds: Vec<_> = h.state().session.active().unwrap().wb.active().unwrap().charts.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [gridcraft_engine::model::ChartKind::Pie]);
    assert!(h.state().selected_chart().is_some(), "the new chart is selected");

    // Without numbers there is nothing to recommend: a message, no dialog.
    h.state_mut().session.run("selection.set", json!({"range": "A1:A4"})).unwrap();
    h.state_mut().open_dialog("recommendedCharts", json!({}));
    assert!(h.state().dialog.is_none());
    assert!(h.state().message.is_some());
}

#[test]
/// Selecting 100% Stacked Area in the All Charts list inserts that chart type.
fn all_charts_inserts_a_hundred_percent_stacked_area() {
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "North", "South"], ["Q1", 10, 30], ["Q2", 30, 10]]})).unwrap();
    s.execute("selection.set", json!({"range": "A1:C3"})).unwrap();
    let mut h = harness(s);
    h.state_mut().open_dialog("recommendedCharts", json!({"tab": "All Charts"}));
    h.run_steps(4);
    // The entry sits below the list's visible height: scroll the list with the wheel first.
    let first = h.get_by_label("Pie").rect().center();
    h.input_mut().events.push(Event::PointerMoved(first));
    h.input_mut().events.push(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        source: egui::MouseWheelSource::Unknown,
        delta: egui::vec2(0.0, -10.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(20);
    h.get_by_label("100% Stacked Area").click();
    h.run_steps(2);
    key(&mut h, Key::Enter, Modifiers::NONE);
    h.run_steps(2);
    assert!(h.state().dialog.is_none());
    let kinds: Vec<_> = h.state().session.active().unwrap().wb.active().unwrap().charts.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [gridcraft_engine::model::ChartKind::AreaStacked100]);
}

#[test]
fn all_charts_inserts_a_hundred_percent_stacked_line_with_markers() {
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "North", "South"], ["Q1", 10, 30], ["Q2", 30, 10]]})).unwrap();
    s.execute("selection.set", json!({"range": "A1:C3"})).unwrap();
    let mut h = harness(s);
    h.state_mut().open_dialog("recommendedCharts", json!({"tab": "All Charts"}));
    h.run_steps(4);
    assert!(h.query_by_label("100% Stacked Line").is_some(), "the list has 100% Stacked Line");
    h.get_by_label("100% Stacked Line with Markers").click();
    h.run_steps(2);
    key(&mut h, Key::Enter, Modifiers::NONE);
    h.run_steps(2);
    assert!(h.state().dialog.is_none());
    let kinds: Vec<_> = h.state().session.active().unwrap().wb.active().unwrap().charts.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [gridcraft_engine::model::ChartKind::LineStacked100Markers]);
}

#[test]
fn recommended_charts_command_without_a_type_opens_the_dialog() {
    // #1399: the ribbon button and the NR keytip ran the command directly and inserted the first
    // recommendation (a scatter plot) instead of showing the chart picker.
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Fruit", "Sales"], ["Apples", 5], ["Pears", 3], ["Plums", 2]]})).unwrap();
    s.execute("selection.set", json!({"range": "A1:B4"})).unwrap();
    let mut h = harness(s);
    h.state_mut().run_or_alert("insert.recommendedCharts", json!({}));
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("recommendedCharts"));
    assert!(h.state().session.active().unwrap().wb.active().unwrap().charts.is_empty(), "no chart is inserted before one is picked");
}

#[test]
fn select_data_dialog_sets_the_category_axis_labels() {
    // #287: Chart Design › Select Data edits the Horizontal (Category) Axis Labels and removes the
    // series the X values were plotted as.
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Year", "Sales"], [2020, 5], [2021, 7], [2022, 9]]})).unwrap();
    let id = s.execute("insert.chart", json!({"range": "A1:B4", "type": "line"})).unwrap()["chart"].as_u64().unwrap();
    let mut h = harness(s);
    h.state_mut().select_object_id(Some(id as u32));
    h.state_mut().open_dialog("selectData", json!({"chart": id}));
    h.run_steps(2);
    let d = h.state_mut().dialog.as_mut().unwrap();
    assert_eq!(d.title, "Select Data Source");
    assert_eq!(d.values["names"], json!(["Year", "Sales"]));
    d.values.insert("categories".into(), json!("=A2:A4"));
    d.values.insert("remove".into(), json!([0]));
    h.run_steps(1);
    key(&mut h, Key::Enter, Modifiers::NONE);
    h.run_steps(2);
    assert!(h.state().dialog.is_none());
    let chart = h.state().session.active().unwrap().wb.active().unwrap().charts[0].clone();
    assert_eq!(chart.series.len(), 1);
    assert_eq!(chart.series[0].categories.as_deref(), Some("Sheet1!$A$2:$A$4"));
    assert_eq!(chart.series[0].values, "Sheet1!$B$2:$B$4");
}

#[test]
/// Each listed dialog opens, passes accessibility and closes.
fn dialogs_open_and_close() {
    let mut h = harness(blank());
    for name in [
        "formatCells",
        "insertFunction",
        "find",
        "sort",
        "nameManager",
        "dataValidation",
        "pasteSpecial",
        "commandSearch",
        "spelling",
        "goTo",
        "pivotCalculatedField",
        "about",
        "macros",
        "recordMacro",
        "macroEditor",
        "analysisToolPak",
        "solver",
    ] {
        h.state_mut().open_dialog(name, json!({}));
        h.run_steps(2);
        h.check_accessibility();
        key(&mut h, Key::Escape, Modifiers::NONE);
        h.state_mut().dialog = None;
        h.state_mut().message = None;
    }
}

#[test]
fn data_analysis_dialog_runs_a_tool_and_asks_before_overwriting() {
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1], [2], [3], [4], [5]]})).unwrap();
    let mut h = harness(s);
    h.state_mut().open_dialog("analysisToolPak", json!({}));
    h.state_mut().dialog.as_mut().unwrap().values.insert("pick".into(), json!("descriptive"));
    h.run_steps(2);
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.title.clone()).as_deref(), Some("Descriptive Statistics"));
    let fill = |h: &mut egui_kittest::Harness<'static, SheetApp>| {
        let d = h.state_mut().dialog.as_mut().unwrap();
        d.values.insert("range".into(), json!("A1:A5"));
        d.values.insert("outputTo".into(), json!("range"));
        d.values.insert("output".into(), json!("C1"));
    };
    fill(&mut h);
    h.run_steps(2);
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.state().dialog.is_none(), "OK runs the tool and closes the dialog");
    assert_eq!(value(&h, "C3"), Value::from("Mean"));
    assert_eq!(value(&h, "D3"), Value::Number(3.0));
    // A second report into the same cells asks before replacing them (opened with a tool, the
    // dialog starts at that tool's form).
    h.state_mut().open_dialog("analysisToolPak", json!({"tool": "descriptive"}));
    fill(&mut h);
    h.run_steps(2);
    key(&mut h, Key::Enter, Modifiers::NONE);
    let d = h.state().dialog.as_ref().expect("the dialog stays open to ask");
    assert_eq!(d.values.get("askOverwrite"), Some(&json!(true)));
    assert!(h.state().message.is_none());
}

#[test]
fn data_analysis_dialog_opens_every_tool_form() {
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1, 2], [2, 4], [3, 6]]})).unwrap();
    let mut h = harness(s);
    for (id, label) in gridcraft_engine::cmd::analysis::TOOLS {
        h.state_mut().open_dialog("analysisToolPak", json!({"tool": id}));
        h.run_steps(2);
        assert_eq!(h.state().dialog.as_ref().map(|d| d.title.clone()).as_deref(), Some(*label), "{id}");
        h.state_mut().dialog = None;
    }
    // The z-Test form runs with the known variances typed in.
    h.state_mut().open_dialog("analysisToolPak", json!({"tool": "zTest"}));
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        for (k, v) in [("range1", "A1:A3"), ("range2", "B1:B3"), ("variance1", "1"), ("variance2", "4"), ("outputTo", "range"), ("output", "D1")] {
            d.values.insert(k.into(), json!(v));
        }
    }
    h.run_steps(2);
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.state().dialog.is_none(), "OK runs the tool and closes the dialog");
    assert_eq!(value(&h, "D1"), Value::from("z-Test: Two Sample for Means"));
    // Random Number Generation draws from the chosen distribution with the typed seed.
    h.state_mut().open_dialog("analysisToolPak", json!({"tool": "randomNumberGeneration"}));
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        for (k, v) in [("count", "3"), ("distribution", "bernoulli"), ("seed", "1"), ("outputTo", "range"), ("output", "H1")] {
            d.values.insert(k.into(), json!(v));
        }
    }
    h.run_steps(2);
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.state().dialog.is_none());
    assert!(matches!(value(&h, "H3"), Value::Number(x) if x == 0.0 || x == 1.0));
}

#[test]
fn two_factor_anova_without_replication_labels_caption_names_the_first_column() {
    // Ticked, Labels makes the tool take the first cell of every data row as the row's name, so
    // the caption must not say the labels are only in the first row.
    let mut h = harness(blank());
    h.state_mut().open_dialog("analysisToolPak", json!({"tool": "anovaTwoFactorWithout"}));
    h.run_steps(2);
    assert!(h.query_by_label("Labels in first row and first column").is_some());
    assert!(h.query_by_label("Labels in first row").is_none());
}

#[test]
fn random_number_generation_form_hides_the_count_for_a_patterned_sequence() {
    // A patterned sequence ignores the count (its from, to, step and repeats set the length), so
    // the form offers the count only for the random distributions.
    let mut h = harness(blank());
    h.state_mut().open_dialog("analysisToolPak", json!({"tool": "randomNumberGeneration"}));
    h.run_steps(2);
    assert!(h.query_by_label("Number of Random Numbers:").is_some());
    h.state_mut().dialog.as_mut().unwrap().values.insert("distribution".into(), json!("patterned"));
    h.run_steps(2);
    assert!(h.query_by_label("Number of Random Numbers:").is_none());
    assert!(h.query_by_label("Repeating each sequence (times):").is_some());
}

#[test]
fn random_seed_caption_says_blank_draws_a_new_sequence() {
    // A blank seed doesn't mean "no seed": the engine picks a new one, so the numbers differ on
    // each run. The caption says so for both tools that draw random numbers.
    let mut h = harness(blank());
    for tool in ["randomNumberGeneration", "sampling"] {
        h.state_mut().open_dialog("analysisToolPak", json!({"tool": tool}));
        h.state_mut().dialog.as_mut().unwrap().values.insert("method".into(), json!("random"));
        h.run_steps(2);
        assert!(h.query_by_label("Random Seed (blank for a new sequence):").is_some(), "{tool}");
        assert!(h.query_by_label("Random Seed (blank for none):").is_none(), "{tool}");
        h.state_mut().dialog = None;
    }
}

#[test]
fn data_analysis_form_keeps_ok_on_screen_in_a_short_window() {
    // The patterned Random Number Generation form is the tallest; in a 600-point-high window the
    // tool's options scroll and the output options and OK stay reachable.
    let mut h = crate::common::harness_with(crate::common::builder().with_size(egui::vec2(1280.0, 600.0)), crate::common::app(blank()), 4);
    h.state_mut().open_dialog("analysisToolPak", json!({"tool": "randomNumberGeneration"}));
    h.state_mut().dialog.as_mut().unwrap().values.insert("distribution".into(), json!("patterned"));
    h.run_steps(4);
    // OK's label is padded; a button clipped off the window has no node at all.
    let ok = h.query_by_label("   OK   ").map(|n| n.rect());
    assert!(ok.is_some_and(|r| r.bottom() <= 600.0), "OK at {ok:?} in a 600-point window");
    let output = h.query_by_label("New Worksheet Ply:").map(|n| n.rect());
    assert!(output.is_some_and(|r| r.bottom() <= 600.0), "the output options at {output:?}");
}

#[test]
fn random_seed_shows_only_where_numbers_are_drawn() {
    // Patterned generation and periodic sampling draw nothing, so their forms have no seed.
    let seed = "Random Seed (blank for a new sequence):";
    let mut h = harness(blank());
    for (tool, key, value, shown) in [
        ("randomNumberGeneration", "distribution", "uniform", true),
        ("randomNumberGeneration", "distribution", "patterned", false),
        ("sampling", "method", "random", true),
        ("sampling", "method", "periodic", false),
    ] {
        h.state_mut().open_dialog("analysisToolPak", json!({"tool": tool}));
        h.state_mut().dialog.as_mut().unwrap().values.insert(key.into(), json!(value));
        h.run_steps(2);
        assert_eq!(h.query_by_label(seed).is_some(), shown, "{tool} {value}");
        h.state_mut().dialog = None;
    }
}

#[test]
fn solver_dialog_loads_the_saved_model_and_results_can_restore() {
    let mut s = blank();
    for (c, v) in [("A1", "0"), ("A2", "0"), ("B1", "=3*A1+5*A2"), ("B2", "=2*A2"), ("B3", "=3*A1+2*A2")] {
        s.execute("cell.set", json!({"cell": c, "input": v})).unwrap();
    }
    let r = s
        .execute(
            "data.solver",
            json!({"objective": "B1", "variables": "A1:A2", "constraints": ["A1 <= 4", "B2 <= 12", "B3 <= 18"], "method": "simplex"}),
        )
        .unwrap();
    assert_eq!(s.active().unwrap().wb.active().unwrap().value(CellRef::parse("B1").unwrap()), Value::Number(36.0));
    let mut h = harness(s);
    h.state_mut().open_dialog("solver", json!({}));
    h.run_steps(2);
    let d = h.state().dialog.as_ref().unwrap();
    assert_eq!(d.values.get("objective"), Some(&json!("B1")));
    assert_eq!(d.values.get("method"), Some(&json!("simplex")));
    assert_eq!(d.values.get("constraints").and_then(|c| c.as_array()).map(Vec::len), Some(3));
    h.state_mut().dialog = None;
    // Solver Results › Restore Original Values undoes the solution.
    h.state_mut().open_dialog("solverResults", r);
    h.state_mut().dialog.as_mut().unwrap().values.insert("restore".into(), json!(true));
    h.run_steps(2);
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.state().dialog.is_none());
    assert_eq!(value(&h, "A1"), Value::Number(0.0));
    assert_eq!(value(&h, "B1"), Value::Number(0.0));
}

#[test]
fn solver_results_skip_the_sensitivity_report_for_integer_models() {
    let mut s = blank();
    for (c, v) in [("A1", "0"), ("B1", "=3*A1")] {
        s.execute("cell.set", json!({"cell": c, "input": v})).unwrap();
    }
    let r =
        s.execute("data.solver", json!({"objective": "B1", "variables": "A1", "constraints": ["A1 <= 4.5", "A1 int"], "method": "simplex"})).unwrap();
    let mut h = harness(s);
    // Sensitivity stays off for an integer model, so the Answer report is still written.
    h.state_mut().open_dialog("solverResults", r);
    for key in ["answerReport", "sensitivityReport"] {
        h.state_mut().dialog.as_mut().unwrap().values.insert(key.into(), json!(true));
    }
    h.run_steps(2);
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.state().dialog.is_none());
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let names: Vec<String> = h.state().session.active().unwrap().wb.sheets.iter().map(|s| s.name.clone()).collect();
    assert_eq!(names, ["Answer Report 1", "Sheet1"]);
}

#[test]
fn solver_results_offer_sensitivity_only_after_an_optimum() {
    // Rosenbrock's function with 60 evaluations stops at the limit with a solution that is not
    // an optimum: Sensitivity is disabled, and Answer with Sensitivity ticked writes the Answer
    // report.
    let mut s = blank();
    for (c, v) in [("A1", "-1.2"), ("A2", "1"), ("B1", "=(1-A1)^2+100*(A2-A1^2)^2")] {
        s.execute("cell.set", json!({"cell": c, "input": v})).unwrap();
    }
    let r = s
        .execute("data.solver", json!({"objective": "B1", "goal": "min", "variables": "A1:A2", "nonNegative": false, "maxEvaluations": 60}))
        .unwrap();
    assert_eq!(r["status"], "iterationLimit", "{r}");
    let mut h = harness(s);
    h.state_mut().open_dialog("solverResults", r.clone());
    h.run_steps(2);
    assert!(h.get_by_label("Sensitivity").accesskit_node().is_disabled());
    assert!(!h.get_by_label("Answer").accesskit_node().is_disabled());
    for key in ["answerReport", "sensitivityReport"] {
        h.state_mut().dialog.as_mut().unwrap().values.insert(key.into(), json!(true));
    }
    h.run_steps(2);
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.state().dialog.is_none());
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let names: Vec<String> = h.state().session.active().unwrap().wb.sheets.iter().map(|s| s.name.clone()).collect();
    assert_eq!(names, ["Answer Report 1", "Sheet1"]);
    // The same model after an optimum offers it.
    let mut ok = r;
    ok["status"] = json!("converged");
    h.state_mut().open_dialog("solverResults", ok);
    h.run_steps(2);
    assert!(!h.get_by_label("Sensitivity").accesskit_node().is_disabled());
}

#[test]
fn solver_dialog_saves_loads_and_resets_the_model() {
    let mut s = blank();
    for (c, v) in [("A1", "0"), ("A2", "0"), ("B1", "=3*A1+5*A2"), ("B2", "=2*A2")] {
        s.execute("cell.set", json!({"cell": c, "input": v})).unwrap();
    }
    let mut h = harness(s);
    h.state_mut().open_dialog("solver", json!({}));
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        for (k, v) in [
            ("objective", json!("B1")),
            ("variables", json!("A1:A2")),
            ("constraints", json!(["B2 <= 12", "A1 <= 4"])),
            ("modelArea", json!(true)),
            ("modelRange", json!("H1")),
        ] {
            d.values.insert(k.into(), v);
        }
    }
    h.run_steps(2);
    h.get_by_label("Save").click();
    h.run_steps(2);
    let note = |h: &egui_kittest::Harness<'_, SheetApp>| h.state().dialog.as_ref().unwrap().values.get("modelNote").cloned();
    assert_eq!(note(&h), Some(json!("The model was saved to H1:H5.")));
    // Reset All clears the form; Load fills it again from the saved cells.
    h.get_by_label("Reset All").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog.as_ref().unwrap().values.get("objective"), Some(&json!("")));
    h.get_by_label("Load").click();
    h.run_steps(2);
    let d = h.state().dialog.as_ref().unwrap();
    assert_eq!(d.values.get("objective"), Some(&json!("B1")), "{:?}", d.values.get("modelNote"));
    assert_eq!(d.values.get("constraints"), Some(&json!(["B2 <= 12", "A1 <= 4"])));
    let saved = gridcraft_engine::cmd::solver::saved_model(&h.state().session.active().unwrap().wb, 0);
    assert_eq!(saved.map(|m| m["variables"].clone()), Some(json!("A1:A2")));
}

#[test]
fn solver_dialog_asks_before_save_model_replaces_data() {
    let mut s = blank();
    for (c, v) in [("A1", "0"), ("B1", "=3*A1"), ("H2", "kept")] {
        s.execute("cell.set", json!({"cell": c, "input": v})).unwrap();
    }
    let mut h = harness(s);
    let form = json!({"objective": "B1", "variables": "A1", "constraints": ["A1 <= 4"], "modelArea": true, "modelRange": "H1"});
    h.state_mut().open_dialog("solver", form);
    h.run_steps(2);
    let values = |h: &egui_kittest::Harness<'_, SheetApp>| h.state().dialog.as_ref().unwrap().values.clone();
    // Save over data asks first and writes nothing; Don't Replace keeps the data.
    h.get_by_label("Save").click();
    h.run_steps(2);
    assert_eq!(values(&h).get("askModelOverwrite"), Some(&json!("H1")));
    assert_eq!(value(&h, "H2"), Value::text("kept"));
    h.get_by_label("Don't Replace").click();
    h.run_steps(2);
    assert_eq!((values(&h).get("askModelOverwrite"), value(&h, "H2")), (None, Value::text("kept")));
    // Editing the range drops the question, so Replace never writes somewhere else.
    h.get_by_label("Save").click();
    h.run_steps(2);
    h.state_mut().dialog.as_mut().unwrap().values.insert("modelRange".into(), json!("J1"));
    h.run_steps(2);
    assert_eq!(values(&h).get("askModelOverwrite"), None);
    assert!(h.query_by_label("Replace").is_none());
    // Replace writes the model in one undo step.
    h.state_mut().dialog.as_mut().unwrap().values.insert("modelRange".into(), json!("H1"));
    h.run_steps(2);
    h.get_by_label("Save").click();
    h.run_steps(2);
    h.get_by_label("Replace").click();
    h.run_steps(2);
    assert_eq!(values(&h).get("modelNote"), Some(&json!("The model was saved to H1:H4.")));
    assert_eq!(values(&h).get("askModelOverwrite"), None);
    assert_eq!(value(&h, "H2"), Value::Number(1.0));
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(value(&h, "H2"), Value::text("kept"));
}

#[test]
fn solver_reset_all_and_load_model_drop_the_old_models_options() {
    let mut s = blank();
    for (c, v) in [("A1", "1"), ("B1", "=ABS(A1-4)")] {
        s.execute("cell.set", json!({"cell": c, "input": v})).unwrap();
    }
    // A GRG Nonlinear model on cells, which has no Evolutionary options.
    s.execute("data.solverSaveModel", json!({"to": "H1", "model": {"objective": "B1", "goal": "min", "variables": "A1"}})).unwrap();
    let mut h = harness(s);
    let old = json!({"objective": "B1", "goal": "min", "variables": "A1", "method": "evolutionary", "maxEvaluations": "7", "integerOptimality": "5", "requireBounds": false, "convergence": "0.5", "randomSeed": "11", "populationSize": "40", "mutationRate": "0.5", "generationsWithoutImprovement": "5", "modelArea": true, "modelRange": "H1"});
    h.state_mut().open_dialog("solver", old.clone());
    h.run_steps(2);
    let keys = [
        "maxEvaluations",
        "integerOptimality",
        "requireBounds",
        "convergence",
        "randomSeed",
        "populationSize",
        "mutationRate",
        "generationsWithoutImprovement",
    ];
    let left = |h: &egui_kittest::Harness<'_, SheetApp>| -> Vec<&str> {
        let d = h.state().dialog.as_ref().unwrap();
        keys.into_iter().filter(|k| d.values.contains_key(*k)).collect()
    };
    let kept = |h: &egui_kittest::Harness<'_, SheetApp>| -> Vec<&str> {
        let d = h.state().dialog.as_ref().unwrap();
        keys.into_iter().filter(|k| d.values.get(*k) == old.get(*k)).collect()
    };
    // Load Model keeps none of the old options: the loaded model's own, or none.
    h.get_by_label("Load").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog.as_ref().unwrap().values.get("method"), Some(&json!("grg")));
    assert_eq!(kept(&h), Vec::<&str>::new());
    // Reset All drops them.
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        for (k, v) in old.as_object().unwrap() {
            d.values.insert(k.clone(), v.clone());
        }
    }
    h.run_steps(2);
    h.get_by_label("Reset All").click();
    h.run_steps(2);
    assert_eq!(left(&h), Vec::<&str>::new());
    // A new Evolutionary model then solves with the default options.
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        for (k, v) in [
            ("objective", json!("B1")),
            ("goal", json!("min")),
            ("variables", json!("A1")),
            ("constraints", json!(["A1 <= 10"])),
            ("method", json!("evolutionary")),
        ] {
            d.values.insert(k.into(), v);
        }
    }
    h.run_steps(2);
    h.get_by_label("  Solve  ").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("solverResults"), "{:?}", h.state().message);
    let saved = gridcraft_engine::cmd::solver::saved_model(&h.state().session.active().unwrap().wb, 0).unwrap();
    assert_eq!(
        (saved["requireBounds"].as_bool(), saved["randomSeed"].as_f64(), saved["convergence"].as_f64()),
        (Some(true), Some(0.0), Some(0.0001)),
        "{saved}"
    );
    assert_eq!((saved["populationSize"].as_f64(), saved["generationsWithoutImprovement"].as_f64()), (Some(100.0), Some(50.0)), "{saved}");
    assert_eq!((saved["maxEvaluations"].as_f64(), saved["integerOptimality"].as_f64()), (Some(20000.0), Some(0.0)), "{saved}");
}

#[test]
fn solver_options_go_with_the_solve() {
    let mut s = blank();
    for (c, v) in [("A1", "1"), ("B1", "=ABS(A1-4)")] {
        s.execute("cell.set", json!({"cell": c, "input": v})).unwrap();
    }
    let mut h = harness(s);
    h.state_mut().open_dialog("solver", json!({"objective": "B1", "goal": "min", "variables": "A1", "method": "evolutionary"}));
    h.run_steps(2);
    // Switching between the parameters and the options changes the window's height, and it
    // re-centres over the next frames, so each switch is followed by a few frames.
    h.get_by_label("Options").click();
    h.run_steps(4);
    assert_eq!(h.state().dialog.as_ref().unwrap().title, "Solver Options");
    // Cancel keeps the options as they were; OK keeps the edits.
    let put = |h: &mut egui_kittest::Harness<'_, SheetApp>, k: &str, v: serde_json::Value| {
        h.state_mut().dialog.as_mut().unwrap().values.insert(k.into(), v);
    };
    put(&mut h, "maxEvaluations", json!("7"));
    h.get_by_label(" Cancel ").click();
    h.run_steps(4);
    let d = h.state().dialog.as_ref().unwrap();
    assert_eq!((d.title.as_str(), d.values.get("maxEvaluations")), ("Solver Parameters", Some(&json!("20000"))));
    h.get_by_label("Options").click();
    h.run_steps(4);
    put(&mut h, "requireBounds", json!(false));
    put(&mut h, "randomSeed", json!("11"));
    h.get_by_label("  OK  ").click();
    h.run_steps(4);
    h.get_by_label("  Solve  ").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("solverResults"), "{:?}", h.state().message);
    assert!(matches!(value(&h, "A1"), Value::Number(v) if (v - 4.0).abs() < 1e-6));
    let saved = gridcraft_engine::cmd::solver::saved_model(&h.state().session.active().unwrap().wb, 0).unwrap();
    assert_eq!((saved["randomSeed"].as_f64(), saved["requireBounds"].as_bool()), (Some(11.0), Some(false)));
}

#[test]
fn solver_reset_all_resets_the_options() {
    let mut s = blank();
    for (c, v) in [("A1", "1"), ("B1", "=ABS(A1-4)")] {
        s.execute("cell.set", json!({"cell": c, "input": v})).unwrap();
    }
    let mut h = harness(s);
    let options = json!({"objective": "B1", "goal": "min", "variables": "A1", "method": "evolutionary", "maxEvaluations": "7", "integerOptimality": "5", "randomSeed": "11", "requireBounds": false});
    h.state_mut().open_dialog("solver", options);
    h.run_steps(2);
    h.get_by_label("Reset All").click();
    h.run_steps(2);
    let d = h.state().dialog.as_ref().unwrap();
    for key in ["maxEvaluations", "integerOptimality", "randomSeed", "requireBounds"] {
        assert_eq!(d.values.get(key), None, "{key}");
    }
    // Options shows the defaults again.
    h.get_by_label("Options").click();
    h.run_steps(2);
    let d = h.state().dialog.as_ref().unwrap();
    assert_eq!((d.values.get("maxEvaluations"), d.values.get("randomSeed")), (Some(&json!("20000")), Some(&json!("0"))));
}

#[test]
fn escape_in_solver_options_cancels_the_options_only() {
    let mut s = blank();
    for (c, v) in [("A1", "1"), ("B1", "=ABS(A1-4)")] {
        s.execute("cell.set", json!({"cell": c, "input": v})).unwrap();
    }
    let mut h = harness(s);
    h.state_mut().open_dialog("solver", json!({"objective": "B1", "goal": "min", "variables": "A1", "method": "evolutionary"}));
    h.run_steps(2);
    // A parameter edited before opening Options stays; the option edited there is undone.
    h.state_mut().dialog.as_mut().unwrap().values.insert("constraints".into(), json!(["A1 <= 9"]));
    h.get_by_label("Options").click();
    h.run_steps(2);
    h.state_mut().dialog.as_mut().unwrap().values.insert("maxEvaluations".into(), json!("7"));
    key(&mut h, Key::Escape, Modifiers::NONE);
    let d = h.state().dialog.as_ref().expect("Escape leaves the Solver dialog open");
    assert_eq!((d.title.as_str(), d.values.get("maxEvaluations")), ("Solver Parameters", Some(&json!("20000"))));
    assert_eq!(d.values.get("constraints"), Some(&json!(["A1 <= 9"])));
    // In the parameters, Escape closes the dialog as before.
    key(&mut h, Key::Escape, Modifiers::NONE);
    assert!(h.state().dialog.is_none());
}

#[test]
fn solver_dialog_opened_in_its_options_shows_the_defaults_and_cancel_restores_them() {
    let mut s = blank();
    for (c, v) in [("A1", "1"), ("B1", "=ABS(A1-4)")] {
        s.execute("cell.set", json!({"cell": c, "input": v})).unwrap();
    }
    let mut h = harness(s);
    let params =
        json!({"objective": "B1", "goal": "min", "variables": "A1", "constraints": ["A1 <= 10"], "method": "evolutionary", "optionsView": true});
    let put = |h: &mut egui_kittest::Harness<'_, SheetApp>, k: &str, v: serde_json::Value| {
        h.state_mut().dialog.as_mut().unwrap().values.insert(k.into(), v);
    };
    let get = |h: &egui_kittest::Harness<'_, SheetApp>, k: &str| h.state().dialog.as_ref().unwrap().values.get(k).cloned();
    // With no saved model, the fields show the defaults, as after the Options button.
    h.state_mut().open_dialog("solver", params.clone());
    h.run_steps(4);
    assert_eq!(h.state().dialog.as_ref().unwrap().title, "Solver Options");
    assert!(h.query_all_by_label("Max Evaluations:").next().is_some());
    assert_eq!(
        (get(&h, "maxEvaluations"), get(&h, "randomSeed"), get(&h, "integerOptimality")),
        (Some(json!("20000")), Some(json!("0")), Some(json!("0")))
    );
    // Cancel restores them.
    put(&mut h, "randomSeed", json!("11"));
    put(&mut h, "requireBounds", json!(false));
    h.get_by_label(" Cancel ").click();
    h.run_steps(4);
    assert_eq!(h.state().dialog.as_ref().unwrap().title, "Solver Parameters");
    assert_eq!((get(&h, "randomSeed"), get(&h, "requireBounds")), (Some(json!("0")), Some(json!(true))));
    // So does Escape.
    h.state_mut().dialog = None;
    h.state_mut().open_dialog("solver", params);
    h.run_steps(4);
    put(&mut h, "maxEvaluations", json!("7"));
    key(&mut h, Key::Escape, Modifiers::NONE);
    h.run_steps(2);
    assert_eq!((h.state().dialog.as_ref().unwrap().title.as_str(), get(&h, "maxEvaluations")), ("Solver Parameters", Some(json!("20000"))));
    // The next Solve uses the defaults.
    h.get_by_label("  Solve  ").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("solverResults"), "{:?}", h.state().message);
    let saved = gridcraft_engine::cmd::solver::saved_model(&h.state().session.active().unwrap().wb, 0).unwrap();
    assert_eq!(
        (saved["maxEvaluations"].as_f64(), saved["randomSeed"].as_f64(), saved["requireBounds"].as_bool()),
        (Some(20000.0), Some(0.0), Some(true)),
        "{saved}"
    );
}

#[test]
fn solver_results_write_the_chosen_reports() {
    let mut s = blank();
    for (c, v) in [("A1", "0"), ("A2", "0"), ("B1", "=3*A1+5*A2"), ("B2", "=2*A2"), ("B3", "=3*A1+2*A2")] {
        s.execute("cell.set", json!({"cell": c, "input": v})).unwrap();
    }
    let r = s
        .execute(
            "data.solver",
            json!({"objective": "B1", "variables": "A1:A2", "constraints": ["A1 <= 4", "B2 <= 12", "B3 <= 18"], "method": "simplex"}),
        )
        .unwrap();
    let mut h = harness(s);
    // Restore Original Values with the three reports: the cells go back, the reports stay.
    h.state_mut().open_dialog("solverResults", r);
    for key in ["restore", "answerReport", "sensitivityReport", "limitsReport"] {
        h.state_mut().dialog.as_mut().unwrap().values.insert(key.into(), json!(true));
    }
    h.run_steps(2);
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.state().dialog.is_none());
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let names: Vec<String> = h.state().session.active().unwrap().wb.sheets.iter().map(|s| s.name.clone()).collect();
    assert_eq!(names, ["Answer Report 1", "Sensitivity Report 1", "Limits Report 1", "Sheet1"]);
    assert_eq!(value(&h, "B1"), Value::Number(0.0));
}

#[test]
fn about_renders_every_tab() {
    let mut h = harness(blank());
    for tab in ["About", "Contributors", "Models"] {
        h.state_mut().open_dialog("about", json!({"tab": tab}));
        h.run_steps(2);
        assert_eq!(h.state().dialog.as_ref().map(|d| d.tab.clone()).as_deref(), Some(tab));
        h.state_mut().dialog = None;
    }
}

#[test]
fn column_autocomplete_completes_on_enter() {
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [["North"], ["East"], ["Eastern"]]})).unwrap();
    s.execute("selection.set", json!({"cell": "A4"})).unwrap();
    let mut h = harness(s);
    text(&mut h, "No");
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(value(&h, "A4"), Value::from("North"));
    text(&mut h, "Ea"); // ambiguous: East / Eastern
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(value(&h, "A5"), Value::from("Ea"));
}

fn completion(h: &egui_kittest::Harness<'static, SheetApp>) -> (String, Option<String>) {
    let ed = h.state().editor.as_ref().expect("still editing");
    (ed.text.clone(), ed.completion.clone())
}

#[test]
fn column_autocomplete_backspace_and_escape_drop_only_the_proposal() {
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Apple"], ["Banana"]]})).unwrap();
    s.execute("selection.set", json!({"cell": "A3"})).unwrap();
    let mut h = harness(s);
    text(&mut h, "ap");
    assert_eq!(completion(&h), ("ap".into(), Some("Apple".into())), "\"ple\" is proposed after the caret");
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(value(&h, "A3"), Value::from("Apple"), "Enter accepts it, with the entry's own case");
    text(&mut h, "ba");
    key(&mut h, Key::Tab, Modifiers::NONE);
    assert_eq!(value(&h, "A4"), Value::from("Banana"), "Tab accepts it too");

    // Backspace removes the proposal, not the typed "a".
    h.state_mut().run("selection.set", json!({"cell": "A5"})).unwrap();
    h.run_steps(2);
    text(&mut h, "ba");
    key(&mut h, Key::Backspace, Modifiers::NONE);
    assert_eq!(completion(&h), ("ba".into(), None));
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(value(&h, "A5"), Value::from("ba"));

    // Escape dismisses the proposal and keeps the edit; a second Escape cancels it.
    text(&mut h, "ap");
    key(&mut h, Key::Escape, Modifiers::NONE);
    assert_eq!(completion(&h), ("ap".into(), None));
    key(&mut h, Key::Escape, Modifiers::NONE);
    assert!(h.state().editor.is_none());
    assert_eq!(value(&h, "A6"), Value::Empty);
}

#[test]
fn column_autocomplete_skips_ambiguous_prefixes_and_numbers() {
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Apricot"], ["Apple"], ["12 Main St"]]})).unwrap();
    s.execute("selection.set", json!({"cell": "A4"})).unwrap();
    let mut h = harness(s);
    text(&mut h, "ap");
    assert_eq!(completion(&h), ("ap".into(), None), "Apricot and Apple both match");
    text(&mut h, "p");
    assert_eq!(completion(&h), ("app".into(), Some("Apple".into())), "one more letter settles it");
    h.state_mut().cancel_edit();
    text(&mut h, "12");
    assert_eq!(completion(&h), ("12".into(), None), "a number is not completed");
}

#[test]
fn column_autocomplete_folds_case_beyond_ascii() {
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Ébène"], ["Ébano"], ["ébano"], ["STRAẞENBAHN"]]})).unwrap();
    s.execute("selection.set", json!({"cell": "A5"})).unwrap();
    let mut h = harness(s);
    text(&mut h, "éba");
    assert_eq!(completion(&h), ("éba".into(), Some("ébano".into())), "Ébano and ébano are one entry, Ébène doesn't match");
    h.state_mut().cancel_edit();
    text(&mut h, "éb");
    assert_eq!(completion(&h).1, None, "Ébène and Ébano differ past the prefix");
    h.state_mut().cancel_edit();
    // "ß" is two bytes, "ẞ" three: the proposed rest starts after the fifth character, not the sixth byte.
    text(&mut h, "straß");
    assert_eq!(completion(&h), ("straß".into(), Some("STRAẞENBAHN".into())));
    let painted = h.output().shapes.iter().any(|c| matches!(&c.shape, egui::Shape::Text(t) if t.galley.job.text == "ENBAHN"));
    assert!(painted, "the rest \"ENBAHN\" is drawn after the caret");
}

#[test]
fn column_autocomplete_can_be_turned_off() {
    assert!(gridcraft_ui_egui::UiState::default().autocomplete);
    let old: gridcraft_ui_egui::UiState = serde_json::from_str(r#"{"dark": true}"#).unwrap();
    assert!(old.autocomplete, "a ui.json written before the setting existed keeps it on");

    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [["North"]]})).unwrap();
    s.execute("selection.set", json!({"cell": "A2"})).unwrap();
    let mut h = harness(s);
    assert_eq!(h.state_mut().run("options.autoComplete", json!({"on": false})), Ok(json!({"on": false})));
    assert!(h.state().dialog.is_none());
    text(&mut h, "No");
    assert_eq!(completion(&h), ("No".into(), None));
    text(&mut h, "r");
    assert_eq!(completion(&h), ("Nor".into(), None), "typing on doesn't bring it back");
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(value(&h, "A2"), Value::from("Nor"));
    assert_eq!(h.state_mut().run("options.autoComplete", json!({})), Ok(json!({"on": true})), "no parameters: it toggles");
}

/// An .xlsm carrying a VBA project, saved to bytes.
fn macro_workbook_bytes() -> Vec<u8> {
    let mut wb = gridcraft_engine::model::Workbook::new();
    wb.vba_project = Some(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1 fake OLE2 vbaProject".to_vec().into());
    gridcraft_engine::io::save_bytes(&wb, "macros.xlsm").unwrap()
}

#[test]
fn circle_invalid_data_warns_when_its_scan_was_cut_short() {
    let mut h = harness(blank());
    h.state_mut().run("range.setValues", json!({"range": "A1", "values": [[-1]]})).unwrap();
    h.state_mut().run("range.setValues", json!({"range": "A200000", "values": [[-1]]})).unwrap();
    h.state_mut().run("data.validation", json!({"range": "A1:A200000", "type": "whole", "operator": "greater", "formula1": "0"})).unwrap();
    h.state_mut().run("data.circleInvalid", json!({})).unwrap();
    let n = h.state().notice.clone().expect("a notice was shown");
    assert!(n.text.contains("100,000 cell visits"), "{}", n.text);
    // An open-time warning keeps its action when the scan note joins it.
    h.state_mut().notice = Some(gridcraft_ui_egui::Notice {
        text: "Macros.".into(),
        kind: gridcraft_ui_egui::NoticeKind::Info,
        action: Some(("More".into(), "macros".into())),
    });
    h.state_mut().run("data.circleInvalid", json!({})).unwrap();
    let n = h.state().notice.clone().unwrap();
    assert!(n.text.starts_with("Macros. ") && n.text.contains("cell visits"), "{}", n.text);
    assert_eq!(n.action.as_ref().map(|a| a.1.as_str()), Some("macros"));
    assert_eq!(n.kind, gridcraft_ui_egui::NoticeKind::Warning);
}

#[test]
fn opening_a_macro_workbook_shows_a_notice() {
    // A macro add-in loaded by another test would add its own bar (Developer › macros disabled).
    let _one_at_a_time = PLUGINS.lock().unwrap_or_else(|e| e.into_inner());
    // The reader's "macros kept but not executed" warning must reach a dismissible info bar,
    // not be silently dropped (issue #6 follow-up: Excel-style message bar).
    let mut h = harness(blank());
    let b64 = gridcraft_engine::io::base64_encode(&macro_workbook_bytes());
    let res = h.state_mut().session.run("file.open", json!({"name": "macros.xlsm", "base64": b64})).unwrap();
    assert!(
        res.get("warnings").and_then(|w| w.as_array()).is_some_and(|a| a.iter().any(|m| m.as_str().is_some_and(|s| s.contains("macros")))),
        "engine reports the macro warning: {res}"
    );
    // The UI-side handler turns that open result into the notice (open_path does this in the app).
    h.state_mut().show_open_warnings(&res);
    let n = h.state().notice.clone().expect("a notice was shown");
    assert!(n.text.contains("VBA"), "{}", n.text);
    assert_eq!(n.kind, gridcraft_ui_egui::NoticeKind::Warning);
    assert_eq!(n.action.as_ref().map(|a| a.1.as_str()), Some("macros"), "action opens the Macros dialog");

    // The notice bar renders without panic; `ui.notice` surfaces it; dismissing clears it.
    h.run_steps(2);
    let got = h.state_mut().run("ui.notice", json!({})).unwrap();
    assert_eq!(got.get("kind").and_then(|k| k.as_str()), Some("warning"));
    h.state_mut().run("ui.notice.dismiss", json!({})).unwrap();
    h.run_steps(2);
    assert!(h.state().notice.is_none());
}

#[test]
fn dropped_macro_warning_never_promises_to_keep_macros() {
    let mut h = harness(blank());
    for w in ["macros (VBA project) reference a missing part and were dropped", "macros (VBA project) could not be read and were dropped: bad zip"] {
        h.state_mut().show_open_warnings(&json!({"warnings": [w]}));
        let n = h.state().notice.clone().unwrap();
        assert_eq!(n.kind, gridcraft_ui_egui::NoticeKind::Warning);
        assert!(n.text.contains("dropped") && !n.text.contains("keeps them"), "{}", n.text);
    }
    h.state_mut().show_open_warnings(&json!({"warnings": ["macros (VBA project) were kept but not executed"]}));
    assert!(h.state().notice.clone().unwrap().text.contains("keeps them when you save as .xlsm"));
}

#[test]
fn plain_open_warning_becomes_an_info_notice() {
    let mut h = harness(blank());
    h.state_mut().show_open_warnings(&json!({"warnings": ["links to external workbooks are not supported"]}));
    let n = h.state().notice.clone().unwrap();
    assert_eq!(n.kind, gridcraft_ui_egui::NoticeKind::Info);
    assert!(n.action.is_none());
    assert!(n.text.contains("external"));
    // No warnings → no notice, no panic.
    h.state_mut().show_open_warnings(&json!({"warnings": []}));
    assert!(h.state().notice.is_none());
}

#[test]
fn macros_dialog_lists_vba_and_scripts() {
    let mut s = blank();
    let mut wb = gridcraft_engine::model::Workbook::new();
    wb.vba_project = Some(vec![0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1].into());
    s.active_mut().unwrap().wb = std::sync::Arc::new(wb);
    let mut h = harness(s);
    h.state_mut().open_dialog("macros", json!({}));
    h.run_steps(3);
    let d = h.state().dialog.as_ref().expect("macros dialog open");
    assert_eq!(d.name(), "macros");
    let items = d.result.as_ref().and_then(|r| r.as_array()).cloned().unwrap_or_default();
    assert!(items.iter().any(|i| i.get("kind").and_then(|k| k.as_str()) == Some("vba")), "{items:?}");
    h.state_mut().dialog = None;
}

#[test]
fn status_bar_shows_macro_badge() {
    let mut s = blank();
    let mut wb = gridcraft_engine::model::Workbook::new();
    wb.vba_project = Some(vec![0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1].into());
    s.active_mut().unwrap().wb = std::sync::Arc::new(wb);
    // Rendering the status bar must not panic with a VBA project present.
    let mut h = harness(s);
    h.run_steps(3);
    h.state_mut().ui.dark = true;
    h.run_steps(2);
}

#[test]
fn status_bar_names_a_circular_reference_by_its_address() {
    let mut s = blank();
    s.execute("home.insertSheet", json!({"name": "Bob's Q1"})).unwrap();
    s.execute("cell.set", json!({"cell": "B2", "input": "=B2+1"})).unwrap();
    let h = harness(s);
    assert!(h.query_by_label("Circular References: B2").is_some(), "the status bar names the cell on the active sheet without its sheet");
}

#[test]
fn status_bar_names_no_cell_when_every_circular_reference_is_on_another_sheet() {
    let mut s = blank();
    s.execute("home.insertSheet", json!({"name": "Data"})).unwrap();
    s.execute("cell.set", json!({"cell": "B2", "input": "=B2+1"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    let mut h = harness(s);
    assert!(h.query_by_label("Circular References").is_some(), "the status bar still reports circular references");
    assert!(h.query_by_label("Circular References: B2").is_none(), "no cell address from another sheet");
    h.state_mut().session.execute("sheet.activate", json!({"sheet": "Data"})).unwrap();
    h.run_steps(2);
    assert!(h.query_by_label("Circular References: B2").is_some(), "the active sheet's loop is named");
}

#[test]
fn status_bar_names_a_circular_reference_on_the_active_sheet() {
    let mut s = blank();
    s.execute("cell.set", json!({"cell": "A1", "input": "=A1+1"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Data"})).unwrap();
    s.execute("cell.set", json!({"cell": "B2", "input": "=B2+1"})).unwrap();
    s.execute("formulas.calculateNow", json!({})).unwrap();
    let circular = s.active().unwrap().calc.circular.clone();
    assert_eq!(circular, vec![(0, CellRef::new(0, 0)), (1, CellRef::new(1, 1))], "Sheet1's loop is listed first");
    let h = harness(s);
    assert!(h.query_by_label("Circular References: B2").is_some(), "the status bar names the loop on the active sheet");
    assert!(h.query_by_label("Circular References: A1").is_none(), "not the first loop listed");
}

#[test]
fn alt_f8_opens_the_macros_dialog() {
    let mut h = harness(blank());
    key(&mut h, Key::F8, Modifiers::ALT);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name().to_string()).as_deref(), Some("macros"));
    h.state_mut().dialog = None;
}

#[test]
fn general_numbers_fit_by_the_cells_own_font() {
    // 9pt marks in narrow columns (a stored width of 4, i.e. 28px; common in mark sheets): "100" fits.
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [[100, 123456789]]})).unwrap();
    s.execute("home.fontSize", json!({"range": "A1:B1", "size": 9})).unwrap();
    s.execute("home.columnWidth", json!({"cols": "A:B", "width": 28})).unwrap();
    s.execute("selection.set", json!({"cell": "C3"})).unwrap();
    let h = harness(s);
    let texts: Vec<String> = h
        .output()
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|t| t == "100"), "100 drawn in full: {texts:?}");
    // A number that really doesn't fit still shows #### (once: only B1).
    assert_eq!(texts.iter().filter(|t| t.starts_with('#')).count(), 1, "{texts:?}");
}

/// #1077: after Increase Decimal and the other ribbon number formats the column widens enough for
/// the real font, so the number is drawn instead of ####, at the default size and a large bold one.
#[test]
fn ribbon_number_formats_widen_the_column_enough_to_draw_the_number() {
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1.23456789, 1234567.891, 98765.4321], [0.5, 1, 2]]})).unwrap();
    s.execute("home.fontSize", json!({"range": "C1", "size": 20})).unwrap();
    s.execute("home.bold", json!({"range": "C1", "on": true})).unwrap();
    for _ in 0..4 {
        s.execute("home.increaseDecimal", json!({"range": "A1"})).unwrap();
    }
    s.execute("home.comma", json!({"range": "B1"})).unwrap();
    s.execute("home.numberFormat", json!({"range": "C1", "format": "Currency"})).unwrap();
    s.execute("selection.set", json!({"cell": "E5"})).unwrap();
    let want: Vec<String> =
        ["A1", "B1", "C1"].iter().map(|a| s.execute("cell.get", json!({"cell": a})).unwrap()["text"].as_str().unwrap().trim().to_string()).collect();
    assert_eq!(want, ["1.234567890000", "1,234,567.89", "$98,765.43"]);
    let h = harness(s);
    let texts: Vec<String> = h
        .output()
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    for t in &want {
        assert!(texts.iter().any(|x| x.trim() == t), "{t} drawn in full: {texts:?}");
    }
    assert!(!texts.iter().any(|t| t.starts_with('#')), "no ####: {texts:?}");
}

fn text_shapes(shape: &egui::Shape, clip: egui::Rect, out: &mut Vec<(egui::epaint::TextShape, egui::Rect)>) {
    match shape {
        egui::Shape::Text(t) => out.push((t.clone(), clip)),
        egui::Shape::Vec(v) => v.iter().for_each(|s| text_shapes(s, clip, out)),
        _ => {}
    }
}

#[test]
fn rotated_wrapped_text_is_drawn_rotated_inside_its_cell() {
    // Narrow columns with tall, upright headers (mark sheets): rotation and Wrap Text together.
    let header = "Term 1 : Drama : Continuous Assessment";
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [[header, header]]})).unwrap();
    s.execute("home.wrapText", json!({"range": "A1:B1", "on": true})).unwrap();
    s.execute("home.orientation", json!({"range": "A1", "angle": "up"})).unwrap();
    s.execute("home.orientation", json!({"range": "B1", "angle": "down"})).unwrap();
    s.execute("home.columnWidth", json!({"cols": "A:B", "chars": 6})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "1:1", "height": 267})).unwrap();
    s.execute("selection.set", json!({"cell": "C3"})).unwrap();
    let h = harness(s);
    let mut found = Vec::new();
    for c in &h.output().shapes {
        text_shapes(&c.shape, c.clip_rect, &mut found);
    }
    let rotated: Vec<_> = found.iter().filter(|(t, _)| t.galley.job.text == header).collect();
    assert_eq!(rotated.len(), 2, "both headers drawn as one text block each");
    for (t, clip) in rotated {
        assert!((t.angle.abs() - std::f32::consts::FRAC_PI_2).abs() < 1e-3, "drawn at ±90°, got {}", t.angle);
        // Wrapped along the row height into a couple of long lines, not across the narrow column.
        assert!(t.galley.rows.len() <= 3, "{} lines", t.galley.rows.len());
        let bb = t.visual_bounding_rect();
        assert!(bb.height() > bb.width(), "upright, not flat: {bb:?}");
        assert!(clip.expand(1.0).contains_rect(bb), "inside its cell: {bb:?} not in {clip:?}");
        // Upright text never spills into the neighbouring columns: the clip is the cell itself.
        assert!(clip.width() < 70.0, "clip spans one 6-character column, got {clip:?}");
    }
}

#[test]
fn undo_after_backspace_restores_the_cleared_cell() {
    // #1855: Backspace clears the cell and opens an empty editor; committing it must not add a
    // second, empty undo step, so one Ctrl+Z brings the value back and leaves other edits alone.
    let mut h = harness(blank());
    text(&mut h, "3200");
    key(&mut h, Key::Enter, Modifiers::NONE);
    click_cell(&mut h, "C5");
    text(&mut h, "11750");
    key(&mut h, Key::Enter, Modifiers::NONE);
    click_cell(&mut h, "A1");
    key(&mut h, Key::Backspace, Modifiers::NONE);
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(value(&h, "A1"), Value::Empty);
    key(&mut h, Key::Z, Modifiers::COMMAND);
    assert_eq!(value(&h, "A1"), Value::Number(3200.0));
    assert_eq!(value(&h, "C5"), Value::Number(11750.0));
}

#[test]
fn header_footer_dialog_opens_on_the_saved_header_and_footer() {
    // #523: the dialog started from a fixed empty header and `&CPage &P of &N`, so OK replaced the sheet's text.
    let mut s = blank();
    s.execute("pageLayout.headerFooter", json!({"header": "&LLeft", "footer": "&CConfidential"})).unwrap();
    let mut h = harness(s);
    h.state_mut().open_dialog("headerFooter", json!({}));
    h.run_steps(2);
    let d = h.state_mut().dialog.as_mut().unwrap();
    assert_eq!(d.values["header"], json!("&LLeft"));
    assert_eq!(d.values["footer"], json!("&CConfidential"));
    d.values.insert("header".into(), json!("&CNew"));
    let vals = json!(d.values.clone());
    h.state_mut().run("pageLayout.headerFooter", vals).unwrap();
    let pr = &h.state().session.active().unwrap().wb.active().unwrap().print;
    assert_eq!((pr.header.as_str(), pr.footer.as_str()), ("&CNew", "&CConfidential"));
}

/// Plugins are process-wide: the tests that load them run one at a time.
static PLUGINS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Unloads the listed plugins however the test ends, so an early assertion failure cannot leak a
/// loaded add-in into later tests.
struct UnloadIds(Vec<String>);
impl UnloadIds {
    fn one(id: &str) -> UnloadIds {
        UnloadIds(vec![id.to_string()])
    }
    fn many(ids: &[&str]) -> UnloadIds {
        UnloadIds(ids.iter().map(|s| s.to_string()).collect())
    }
}
impl Drop for UnloadIds {
    fn drop(&mut self) {
        for id in &self.0 {
            gridcraft_engine::plugin::unload(id);
        }
    }
}

#[test]
fn plugins_add_ribbon_tabs_groups_and_menu_items() {
    let _one_at_a_time = PLUGINS.lock().unwrap_or_else(|e| e.into_inner());
    let _unload = UnloadIds::one("t.ui-ribbon");
    let m = gridcraft_engine::plugin::Manifest::parse(
        r#"{"id": "t.ui-ribbon", "name": "Ribbon Test Plugin", "run": {"command": "./not-started"},
            "commands": [{"id": "go", "label": "Go Go"}, {"id": "other", "label": "Other Thing"}],
            "ui": {"ribbon": [{"tab": "Widgets", "group": "Main", "buttons": [{"command": "go", "icon": "chart"}]},
                              {"tab": "Data", "group": "Extra", "buttons": [{"command": "other", "size": "small", "label": "Data Extra"}]}],
                   "menus": [{"command": "go", "label": "Plugin Menu Item"}]}}"#,
    )
    .unwrap();
    gridcraft_engine::plugin::install(m, std::env::temp_dir()).unwrap();
    assert!(gridcraft_ui_egui::plugin_ui::extra_tabs().contains(&"Widgets".to_string()));
    let mut h = harness(blank());
    h.state_mut().ui.ribbon_tab = "Widgets".into();
    h.run_steps(2);
    assert!(h.query_by_label("Go Go").is_some(), "the plugin's own tab shows its button");
    h.state_mut().ui.ribbon_tab = "Data".into();
    h.run_steps(2);
    assert!(h.query_by_label("Data Extra").is_some(), "a group added to a built-in tab");
    assert!(h.query_by_label("Go Go").is_none());
    let items = gridcraft_ui_egui::plugin_ui::menu_items(gridcraft_engine::plugin::MenuKind::Cell);
    assert!(items.iter().any(|i| i.label == "Plugin Menu Item" && i.plugin == "t.ui-ribbon"));
    assert_eq!(gridcraft_ui_egui::plugin_ui::icon_named("Chart-Bar"), Some(gridcraft_ui_egui::icons::Icon::ChartBar));
    gridcraft_engine::plugin::unload("t.ui-ribbon");
    assert!(!gridcraft_ui_egui::plugin_ui::extra_tabs().contains(&"Widgets".to_string()), "the tab goes with the plugin");
    h.state_mut().ui.ribbon_tab = "Widgets".into();
    h.run_steps(2);
    assert!(h.query_by_label("Go Go").is_none());
}

#[test]
fn options_lists_add_ins_and_turns_them_off_and_on() {
    let _one_at_a_time = PLUGINS.lock().unwrap_or_else(|e| e.into_inner());
    let _unload = UnloadIds::one("t.ui-options");
    let m = gridcraft_engine::plugin::Manifest::parse(
        r#"{"id": "t.ui-options", "name": "Options Test Plugin", "version": "2.0", "author": "Someone",
            "homepage": "https://example.org/plugin", "run": {"command": "./not-started"},
            "commands": [{"id": "go", "label": "Go"}],
            "ui": {"ribbon": [{"tab": "Data", "group": "G", "buttons": [{"command": "go", "label": "Options Plugin Button"}]}]}}"#,
    )
    .unwrap();
    gridcraft_engine::plugin::install(m, std::env::temp_dir()).unwrap();
    let mut h = harness(blank());
    h.state_mut().ui.ribbon_tab = "Data".into();
    h.state_mut().open_backstage(gridcraft_ui_egui::backstage::Page::Options);
    h.run_steps(2);
    assert!(h.query_by_label("Options Test Plugin 2.0").is_some());
    assert!(h.query_by_label("Documentation").is_some());
    h.get_by_label("Deactivate").click();
    h.run_steps(2);
    assert!(!gridcraft_engine::plugin::get("t.ui-options").unwrap().enabled());
    assert_eq!(h.state().session.prefs.disabled_plugins, vec!["t.ui-options".to_string()]);
    assert!(gridcraft_ui_egui::plugin_ui::groups("Data").is_empty(), "an inactive plugin's ribbon group goes");
    h.get_by_label("Activate").click();
    h.run_steps(2);
    assert!(gridcraft_engine::plugin::get("t.ui-options").unwrap().enabled());
    assert!(h.state().session.prefs.disabled_plugins.is_empty());
    assert_eq!(gridcraft_ui_egui::plugin_ui::groups("Data").len(), 1);
    gridcraft_engine::plugin::unload("t.ui-options");

    // Install from GitHub: a bad address is refused at once; a good one asks first.
    h.state_mut().plugin_install.url = "https://gitlab.com/acme/fin".into();
    h.run_steps(1);
    h.get_by_label("Install").click();
    h.run_steps(2);
    assert!(matches!(&h.state().plugin_install.outcome, Some(Err(e)) if e.contains("GitHub")));
    h.state_mut().plugin_install.url = "https://github.com/acme/fin".into();
    h.run_steps(1);
    h.get_by_label("Install").click();
    h.run_steps(2);
    assert_eq!(h.state().plugin_install.confirming.as_deref(), Some("acme/fin"));
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(h.state().plugin_install.confirming.is_none() && !h.state().plugin_install.busy());
}

#[test]
fn blocked_add_ins_say_why_and_offer_to_install_what_they_need() {
    let _one_at_a_time = PLUGINS.lock().unwrap_or_else(|e| e.into_inner());
    let _unload = UnloadIds::many(&["t.ui-reports", "t.ui-vba"]);
    let m = gridcraft_engine::plugin::Manifest::parse(
        r#"{"id": "t.ui-reports", "name": "Reports", "version": "1.4.0", "run": {"command": "./not-started"},
            "commands": [{"id": "go", "label": "Go"}],
            "ui": {"ribbon": [{"tab": "Data", "group": "R", "buttons": [{"command": "go", "label": "Reports Button"}]}]},
            "requires": {"addins": [
                {"id": "t.ui-vba", "version": "^0.1.4", "github": "sirmmo/craft-vba", "why": "Runs the report macros"},
                {"id": "t.ui-mqtt", "version": "*", "github": "sirmmo/craft-collab", "optional": true}]}}"#,
    )
    .unwrap();
    gridcraft_engine::plugin::install(m, std::env::temp_dir()).unwrap();
    assert!(gridcraft_ui_egui::plugin_ui::groups("Data").is_empty(), "a blocked add-in's ribbon group is absent");
    let mut h = harness(blank());
    h.state_mut().open_backstage(gridcraft_ui_egui::backstage::Page::Options);
    h.run_steps(2);
    assert!(h.query_by_label("Blocked · t.ui-reports").is_some());
    assert!(h.query_by_label("Needs craft-vba, which isn't installed").is_some());
    h.get_by_label("Install Missing").click();
    h.run_steps(2);
    let offer = h.state().plugin_install.offer.as_ref().expect("Install Missing offers the missing add-ins");
    assert_eq!(offer.plugin, "t.ui-reports");
    let ticked: Vec<(&str, bool)> = offer.items.iter().map(|(m, on)| (m.id.as_str(), *on)).collect();
    assert_eq!(ticked, [("t.ui-vba", true), ("t.ui-mqtt", false)], "optional add-ins are offered unticked");
    assert!(h.query_by_label("Reports needs craft-vba ^0.1.4 (Runs the report macros). Install it too?").is_some());
    assert!(h.query_by_label("Reports can use craft-collab *. Install it too?").is_some());
    h.get_by_label("Not Now").click();
    h.run_steps(2);
    assert!(h.state().plugin_install.offer.is_none());

    // Once the required add-in is there, the add-in unblocks; turning that one off asks first.
    let vba = gridcraft_engine::plugin::Manifest::parse(
        r#"{"id": "t.ui-vba", "name": "craft-vba", "version": "0.1.5", "run": {"command": "./not-started"}}"#,
    )
    .unwrap();
    gridcraft_engine::plugin::install(vba, std::env::temp_dir()).unwrap();
    h.run_steps(2);
    assert!(h.query_by_label("Install Missing").is_none());
    assert_eq!(gridcraft_ui_egui::plugin_ui::groups("Data").len(), 1, "unblocked without a restart");
    let deactivate = h.query_all_by_label("Deactivate").last().expect("the second card's button");
    deactivate.click();
    h.run_steps(2);
    assert!(h.query_by_label("Reports needs craft-vba. Turn both off?").is_some());
    assert!(gridcraft_engine::plugin::get("t.ui-vba").unwrap().enabled(), "nothing is turned off before the answer");
    h.get_by_label("Turn Both Off").click();
    h.run_steps(2);
    assert!(!gridcraft_engine::plugin::get("t.ui-vba").unwrap().enabled());
    assert!(!gridcraft_engine::plugin::get("t.ui-reports").unwrap().enabled());
    gridcraft_engine::plugin::unload("t.ui-reports");
    gridcraft_engine::plugin::unload("t.ui-vba");
}

#[test]
fn add_ins_dialog_lists_and_unloads_plugins() {
    let _one_at_a_time = PLUGINS.lock().unwrap_or_else(|e| e.into_inner());
    let _unload = UnloadIds::one("t.ui-addins");
    let m = gridcraft_engine::plugin::Manifest::parse(
        r#"{"id": "t.ui-addins", "name": "Dialog Test Plugin", "version": "1.0", "run": {"command": "./not-started"},
            "functions": [{"name": "UITEST.F", "signature": "UITEST.F(x)"}],
            "commands": [{"id": "go", "label": "Do The Thing"}]}"#,
    )
    .unwrap();
    gridcraft_engine::plugin::install(m, std::env::temp_dir()).unwrap();
    let mut h = harness(blank());
    h.state_mut().open_dialog("addIns", json!({}));
    h.run_steps(2);
    assert!(h.query_by_label("Dialog Test Plugin 1.0").is_some());
    assert!(h.query_by_label("UITEST.F(x)").is_some());
    assert!(h.query_by_label("Do The Thing").is_some());
    h.get_by_label("Unload").click();
    h.run_steps(3);
    assert!(gridcraft_engine::plugin::get("t.ui-addins").is_none());
    assert!(h.query_by_label("Dialog Test Plugin 1.0").is_none(), "the list refreshes after unloading");
}

/// What the fake web view host saw and what it hands back.
#[derive(Default)]
struct FakeWeb {
    shown: Vec<(String, String)>,
    hidden: Vec<String>,
    closed: Vec<String>,
    inbox: Vec<(String, String)>,
    replies: Vec<(String, String)>,
    hidden_loads: Vec<(String, String)>,
    calls: Vec<(String, String, String)>,
}

struct FakeHost(std::rc::Rc<std::cell::RefCell<FakeWeb>>);

impl gridcraft_ui_egui::office_pane::OfficeHost for FakeHost {
    fn show(&mut self, key: &str, url: &str, _rect: egui::Rect, _ppp: f32) {
        self.0.borrow_mut().shown.push((key.into(), url.into()));
    }
    fn hide(&mut self, key: &str) {
        self.0.borrow_mut().hidden.push(key.into());
    }
    fn close(&mut self, key: &str) {
        self.0.borrow_mut().closed.push(key.into());
    }
    fn load_hidden(&mut self, key: &str, url: &str) {
        self.0.borrow_mut().hidden_loads.push((key.into(), url.into()));
    }
    fn call(&mut self, key: &str, entry: &str, json: &str) {
        self.0.borrow_mut().calls.push((key.into(), entry.into(), json.into()));
    }
    fn take_messages(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.0.borrow_mut().inbox)
    }
    fn discard_messages(&mut self, key: &str) {
        self.0.borrow_mut().inbox.retain(|(k, _)| k != key);
    }
    fn reply(&mut self, key: &str, json: &str) {
        self.0.borrow_mut().replies.push((key.into(), json.into()));
    }
}

#[test]
fn office_add_ins_open_a_task_pane_and_sync_through_the_web_view() {
    let _one_at_a_time = PLUGINS.lock().unwrap_or_else(|e| e.into_inner());
    let xml = r#"<OfficeApp xmlns="http://schemas.microsoft.com/office/appforoffice/1.1" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="TaskPaneApp">
      <Id>bbbbbbbb-0000-4000-8000-000000000001</Id><Version>1.0</Version><ProviderName>Tests</ProviderName><DefaultLocale>en-US</DefaultLocale>
      <DisplayName DefaultValue="Pane Test"/><Hosts><Host Name="Workbook"/></Hosts>
      <DefaultSettings><SourceLocation DefaultValue="https://tests.example/pane.html"/></DefaultSettings>
      <Permissions>ReadWriteDocument</Permissions></OfficeApp>"#;
    let m = gridcraft_engine::plugin::office::parse_manifest(xml, "gridcraft").unwrap();
    let id = m.id.clone();
    let _unload = UnloadIds::one(&id);
    gridcraft_engine::plugin::install(m, std::env::temp_dir()).unwrap();
    let web = std::rc::Rc::new(std::cell::RefCell::new(FakeWeb::default()));
    let services = gridcraft_ui_egui::Services { office: Some(Box::new(FakeHost(web.clone()))), ..Default::default() };
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        SheetApp::new(blank(), services),
    );
    h.run_steps(2);
    h.state_mut().run_or_alert("plugins.run", json!({"plugin": id, "command": "taskpane"}));
    h.run_steps(3);
    assert!(h.query_by_label("Pane Test").is_some(), "the pane's title");
    assert!(web.borrow().shown.iter().any(|(_, url)| url == "https://tests.example/pane.html"), "the page shows in the pane");
    // The page's context.sync(): written to the sheet and answered with the same id.
    let key = web.borrow().shown.last().map(|(k, _)| k.clone()).unwrap();
    web.borrow_mut().inbox.push((
        key.clone(),
        json!({"id": 7, "actions": [
            {"op": "set", "path": [{"p": "workbook"}, {"m": "getActiveCell"}], "prop": "values", "value": 42},
            {"op": "load", "path": [{"p": "workbook"}, {"m": "getActiveCell"}], "props": ["address"]}
        ]})
        .to_string(),
    ));
    h.run_steps(2);
    let (to, reply) = web.borrow().replies.last().cloned().unwrap();
    assert_eq!(to, key);
    let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply["id"], 7);
    assert_eq!(reply["results"][1]["address"], "Sheet1!A1");
    let a1 = h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0));
    assert_eq!(a1, Value::Number(42.0));
    // The File tab hides the page (a native web view would cover it). Turning the add-in off
    // closes it even while the File tab is open and the pane is not painted.
    h.state_mut().run_or_alert("ui.backstage", json!({"page": "info"}));
    h.run_steps(2);
    assert!(web.borrow().hidden.contains(&key));
    gridcraft_engine::plugin::set_enabled(&id, false).unwrap();
    h.run_steps(2);
    assert!(web.borrow().closed.contains(&key), "the pane closes while the File tab covers it");
    assert!(h.state().office.open.is_empty());
    h.state_mut().backstage = None;
    gridcraft_engine::plugin::unload(&id);
}

#[test]
fn office_function_commands_wait_for_the_page_and_its_completed_call() {
    let _one_at_a_time = PLUGINS.lock().unwrap_or_else(|e| e.into_inner());
    let xml = r#"<OfficeApp xmlns="http://schemas.microsoft.com/office/appforoffice/1.1" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:bt="http://schemas.microsoft.com/office/officeappbasictypes/1.0" xsi:type="TaskPaneApp">
      <Id>bbbbbbbb-0000-4000-8000-000000000002</Id><Version>1.0</Version><ProviderName>Tests</ProviderName><DefaultLocale>en-US</DefaultLocale>
      <DisplayName DefaultValue="Function Test"/><Hosts><Host Name="Workbook"/></Hosts>
      <DefaultSettings><SourceLocation DefaultValue="https://tests.example/pane.html"/></DefaultSettings>
      <Permissions>ReadWriteDocument</Permissions>
      <VersionOverrides xmlns="http://schemas.microsoft.com/office/taskpaneappversionoverrides" xsi:type="VersionOverridesV1_0">
        <Hosts><Host xsi:type="Workbook"><DesktopFormFactor>
          <FunctionFile resid="Fn.Url"/>
          <ExtensionPoint xsi:type="PrimaryCommandSurface"><OfficeTab id="TabHome"><Group id="Tests.Group"><Label resid="G.Label"/>
            <Control xsi:type="Button" id="Tests.WriteButton"><Label resid="B.Label"/>
              <Action xsi:type="ExecuteFunction"><FunctionName>writeValue</FunctionName></Action></Control>
          </Group></OfficeTab></ExtensionPoint>
        </DesktopFormFactor></Host></Hosts>
        <Resources><bt:Urls><bt:Url id="Fn.Url" DefaultValue="https://tests.example/functions.html"/></bt:Urls>
          <bt:ShortStrings><bt:String id="G.Label" DefaultValue="Tests"/><bt:String id="B.Label" DefaultValue="Write"/></bt:ShortStrings></Resources>
      </VersionOverrides></OfficeApp>"#;
    let m = gridcraft_engine::plugin::office::parse_manifest(xml, "gridcraft").unwrap();
    let id = m.id.clone();
    let _unload = UnloadIds::one(&id);
    let command = m
        .office
        .as_ref()
        .unwrap()
        .commands
        .iter()
        .find(|(_, c)| matches!(c, gridcraft_engine::plugin::office::OfficeCommand::ExecuteFunction { .. }))
        .map(|(k, _)| k.clone())
        .unwrap();
    gridcraft_engine::plugin::install(m, std::env::temp_dir()).unwrap();
    let web = std::rc::Rc::new(std::cell::RefCell::new(FakeWeb::default()));
    let services = gridcraft_ui_egui::Services { office: Some(Box::new(FakeHost(web.clone()))), ..Default::default() };
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        SheetApp::new(blank(), services),
    );
    h.run_steps(2);
    h.state_mut().run_or_alert("plugins.run", json!({"plugin": id, "command": command}));
    h.run_steps(2);
    let (key, url) = web.borrow().hidden_loads.last().cloned().unwrap();
    assert_eq!(url, "https://tests.example/functions.html", "the function file loads hidden");
    assert!(web.borrow().calls.is_empty(), "nothing is called before the page's library is ready");
    // The library started in the page: the call goes in, with the manifest's control id.
    web.borrow_mut().inbox.push((key.clone(), json!({"event": "ready"}).to_string()));
    h.run_steps(2);
    let (to, entry, call) = web.borrow().calls.last().cloned().unwrap();
    assert_eq!((to.as_str(), entry.as_str()), (key.as_str(), "__craftOfficeRunFunction"));
    let call: serde_json::Value = serde_json::from_str(&call).unwrap();
    assert_eq!(call["name"], "writeValue");
    assert_eq!(call["control"], "Tests.WriteButton");
    assert!(web.borrow().replies.is_empty(), "events aren't answered");
    assert_eq!(h.state().office.calls.len(), 1);
    // The function's context.sync() is answered like a pane's, then event.completed() ends it.
    web.borrow_mut().inbox.push((
        key.clone(),
        json!({"id": 1, "actions": [{"op": "set", "path": [{"p": "workbook"}, {"m": "getActiveCell"}], "prop": "values", "value": "done"}]})
            .to_string(),
    ));
    web.borrow_mut().inbox.push((key.clone(), json!({"event": "functionDone", "call": call["call"]}).to_string()));
    h.run_steps(2);
    assert!(h.state().office.calls.is_empty(), "completed");
    let a1 = h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0));
    assert_eq!(a1, Value::Text("done".into()));
    // A ready page hears about selection changes.
    let before = web.borrow().calls.len();
    h.state_mut().run_or_alert("selection.set", json!({"range": "C3"}));
    h.run_steps(2);
    assert!(web.borrow().calls[before..].iter().any(|(k, e, j)| *k == key && e == "__craftOfficeEvent" && j.contains("documentSelectionChanged")));
    // A function that never calls completed() is given up on, and the user is told.
    h.state_mut().run_or_alert("plugins.run", json!({"plugin": id, "command": command}));
    h.run_steps(2);
    assert_eq!(h.state().office.calls.len(), 1);
    let asked = h.state().office.calls.first().map(|c| c.asked_ms).unwrap_or(0.0);
    let later = asked + gridcraft_ui_egui::office_pane::FUNCTION_TIMEOUT_MS + 1000.0;
    gridcraft_ui_egui::office_pane::expire_calls(h.state_mut(), later);
    assert!(h.state().office.calls.is_empty());
    let toast = h.state().toast.clone().map(|(t, _)| t).unwrap_or_default();
    assert!(toast.contains("writeValue") && toast.contains("completed"), "{toast}");
    gridcraft_engine::plugin::unload(&id);
}

#[test]
fn a_macro_add_in_brings_the_developer_tab_and_macros_start_disabled() {
    let _one_at_a_time = PLUGINS.lock().unwrap_or_else(|e| e.into_inner());
    let m = gridcraft_engine::plugin::Manifest::parse(
        r#"{"id": "t.ui-vba", "name": "VBA Test", "macros": {"language": "VBA"}, "run": {"command": "./not-started"}}"#,
    )
    .unwrap();
    assert!(!gridcraft_ui_egui::developer_ui::visible());
    gridcraft_engine::plugin::install(m, std::env::temp_dir()).unwrap();
    // Unloaded however the test ends, so the other tests never see it.
    struct Unload;
    impl Drop for Unload {
        fn drop(&mut self) {
            gridcraft_engine::plugin::unload("t.ui-vba");
        }
    }
    let _unload = Unload;
    assert!(gridcraft_ui_egui::developer_ui::visible(), "an add-in that runs macros brings the Developer tab");
    let mut session = blank();
    std::sync::Arc::make_mut(&mut session.active_mut().unwrap().wb).vba_project = Some(b"project".to_vec().into());
    let mut h = harness(session);
    h.run_steps(2);
    let notice = h.state().notice.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert!(notice.contains("Macros have been disabled"), "{notice}");
    assert!(!gridcraft_engine::cmd::developer::macros_allowed(&h.state().session));
    h.get_by_label("Enable Content").click();
    h.run_steps(2);
    assert!(gridcraft_engine::cmd::developer::macros_allowed(&h.state().session));
    assert!(h.state().notice.is_none());
    // Developer › Macro Security.
    h.state_mut().ui.ribbon_tab = "Developer".into();
    h.run_steps(2);
    h.get_by_label("Macro Security").click();
    h.run_steps(2);
    h.get_by_label("Disable all macros").click();
    h.run_steps(2);
    assert_eq!(h.state().session.prefs.macro_security, "disable");
    assert!(!gridcraft_engine::cmd::developer::macros_allowed(&h.state().session));
    // The Macros window reports the add-in's failure to start instead of hanging.
    gridcraft_ui_egui::developer_ui::open_macros(h.state_mut());
    h.run_steps(2);
    assert!(h.state().dev.macros.as_ref().and_then(|w| w.error.clone()).is_some_and(|e| e.contains("can't start")));
    gridcraft_engine::plugin::unload("t.ui-vba");
    assert!(!gridcraft_ui_egui::developer_ui::visible());
}

#[test]
fn a_workbooks_ribbon_buttons_show_on_their_tabs_and_run_their_macros() {
    use gridcraft_engine::model::{Ribbon, RibbonButton, RibbonGroup, RibbonTab};
    // No macro add-in loaded meanwhile: the buttons show without one.
    let _one_at_a_time = PLUGINS.lock().unwrap_or_else(|e| e.into_inner());
    let button = |id: &str, label: &str| RibbonButton {
        id: id.into(),
        label: label.into(),
        on_action: format!("Module1.{label}"),
        large: true,
        ..Default::default()
    };
    let group = |b| vec![RibbonGroup { id: "g".into(), label: "G".into(), buttons: vec![b] }];
    let mut session = blank();
    std::sync::Arc::make_mut(&mut session.active_mut().unwrap().wb).ribbon = Some(Ribbon::from_tabs(vec![
        RibbonTab { id: "tTools".into(), label: "Tools".into(), groups: group(button("b1", "Go")), ..Default::default() },
        RibbonTab { builtin: Some("TabHome".into()), groups: group(button("b2", "Hello")), ..Default::default() },
    ]));
    let mut h = harness(session);
    h.run_steps(2);
    // On Home, after Home's own groups.
    assert!(h.query_by_label("Hello").is_some(), "the workbook's button on Home");
    assert!(h.query_by_label("Go").is_none());
    h.state_mut().ui.ribbon_tab = "Tools".into();
    h.run_steps(2);
    h.get_by_label("Go").click();
    h.run_steps(2);
    // Macros start disabled: the click says so instead of running.
    let said = h.state().message.as_ref().map(|(_, m)| m.clone()).unwrap_or_default();
    assert!(said.contains("disabled"), "{said}");
    // Developer › Ribbon Buttons adds one more, saved in the workbook.
    h.state_mut().message = None;
    gridcraft_ui_egui::developer_ui::open_buttons(h.state_mut(), Some("Module1.Report"), None);
    h.run_steps(2);
    h.get_by_label("Add").click();
    h.run_steps(2);
    let ribbon = h.state().session.active().unwrap().wb.ribbon.clone().unwrap();
    let added = ribbon.tabs.iter().find(|t| t.label == "Macros").and_then(|t| t.groups.first()).and_then(|g| g.buttons.first()).cloned();
    assert_eq!(added.map(|b| (b.label, b.on_action, b.image)), Some(("Report".into(), "Module1.Report".into(), Some("MacroPlay".into()))));
    // Its tab joins the tab row: open it and the button is there.
    h.state_mut().dev.buttons = None;
    h.state_mut().ui.ribbon_tab = "Macros".into();
    h.run_steps(2);
    assert!(h.query_by_label("Report").is_some());
}

#[test]
fn add_in_functions_are_suggested_while_typing_with_their_hint() {
    let _one_at_a_time = PLUGINS.lock().unwrap_or_else(|e| e.into_inner());
    let m = gridcraft_engine::plugin::Manifest::parse(
        r#"{"id": "t.ui-fx", "name": "Prices", "run": {"command": "./not-started"},
            "functions": [{"name": "ACME.PRICE", "signature": "ACME.PRICE(ticker, [date])", "description": "Price of a share", "minArgs": 1, "maxArgs": 2},
                          {"name": "ACME.RATE", "maxArgs": 0}]}"#,
    )
    .unwrap();
    gridcraft_engine::plugin::install(m, std::env::temp_dir()).unwrap();
    struct Unload;
    impl Drop for Unload {
        fn drop(&mut self) {
            gridcraft_engine::plugin::unload("t.ui-fx");
        }
    }
    let _unload = Unload;
    // Insert Function and agents see them too, in their own category.
    let list = gridcraft_engine::cmd::formulas::function_list();
    let price = list.iter().find(|f| f["name"] == "ACME.PRICE").expect("listed");
    assert_eq!((price["category"].as_str(), price["plugin"].as_str()), (Some("AddIn"), Some("t.ui-fx")));
    assert_eq!(list.iter().find(|f| f["name"] == "ACME.RATE").unwrap()["signature"], "ACME.RATE(…)");
    let mut h = harness(blank());
    h.run_steps(2);
    h.state_mut().begin_edit(Some("=AC".into()), true);
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::Text("M".into()));
    h.run_steps(3);
    let suggested = h.state().editor.as_ref().unwrap().autocomplete.clone();
    assert!(suggested.contains(&"ACME.PRICE".to_string()) && suggested.contains(&"ACME.RATE".to_string()), "{suggested:?}");
    assert!(h.query_by_label_contains("Price of a share").is_some(), "the highlighted function's description");
    // Accepting it opens the call, and the argument hint is the add-in's signature.
    let ed = h.state_mut().editor.as_mut().unwrap();
    ed.ac_index = ed.autocomplete.iter().position(|n| n == "ACME.PRICE").unwrap();
    assert!(ed.accept_autocomplete());
    assert_eq!(ed.text, "=ACME.PRICE(");
    assert_eq!(gridcraft_ui_egui::formula_bar::function_signature("acme.price").as_deref(), Some("ACME.PRICE(ticker, [date])"));
    h.run_steps(3);
    assert!(h.query_by_label_contains("ticker").is_some(), "the argument hint");
    h.state_mut().cancel_edit();
    // Turned off, they're no longer suggested.
    gridcraft_engine::plugin::set_enabled("t.ui-fx", false).unwrap();
    h.state_mut().begin_edit(Some("=AC".into()), true);
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::Text("M".into()));
    h.run_steps(3);
    assert!(!h.state().editor.as_ref().unwrap().autocomplete.iter().any(|n| n.starts_with("ACME.")));
    h.state_mut().cancel_edit();
}
