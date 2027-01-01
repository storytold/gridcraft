//! Opening Find and Replace puts the cursor in "Find what", so the user can type at once.

use egui::{Event, Key, Modifiers, OutputCommand, PointerButton, Pos2};
use gridcraft_engine::core::CellRef;
use gridcraft_ui_egui::{SheetApp, formula_bar};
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

#[test]
fn tab_in_find_all_scrolls_to_reach_results_past_the_viewport() {
    use egui_kittest::kittest::Queryable;
    let mut h = harness();
    let rows: Vec<Vec<serde_json::Value>> = (1..=25).map(|i| vec![json!(format!("needle {i}"))]).collect();
    h.state_mut().session.execute("range.setValues", json!({"range": "A1:A25", "values": rows})).unwrap();
    h.state_mut().session.execute("selection.set", json!({"range": "C1"})).unwrap();
    h.run_steps(2);

    h.input_mut().events.push(Event::Key { key: Key::F, physical_key: Some(Key::F), pressed: true, repeat: false, modifiers: CTRL });
    h.input_mut().events.push(Event::Key { key: Key::F, physical_key: Some(Key::F), pressed: false, repeat: false, modifiers: CTRL });
    h.run_steps(6);
    h.input_mut().events.push(Event::Text("needle".into()));
    h.run_steps(4);
    h.get_by_label("Find All").click();
    h.run_steps(4);

    assert!(h.query_by_label_contains("A25  needle 25").is_none(), "row 25 starts outside the initial scroll viewport");
    h.get_by_label_contains("A1  needle 1").focus();
    h.run_steps(2);

    let mut reached_last = false;
    for _ in 0..35 {
        h.key_press(Key::Tab);
        h.run_steps(2);
        if h.query_by_label_contains("A25  needle 25").is_some_and(|n| n.is_focused()) {
            reached_last = true;
            break;
        }
    }
    assert!(reached_last, "Tab scrolls the Find All list to reach the last match A25");

    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "A25", "Enter on A25 jumps to cell A25");
}

fn click(h: &mut Harness, p: Pos2) {
    h.input_mut().events.push(Event::PointerMoved(p));
    h.input_mut().events.push(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.run_steps(2);
    h.input_mut().events.push(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

fn cell_center(h: &Harness, a1: &str) -> Pos2 {
    let app = h.state();
    let geo = app.grid.geo.as_ref().expect("grid geometry");
    let sh = app.session.active().and_then(|d| d.wb.active()).expect("active sheet");
    geo.screen_cell_rect(sh, CellRef::parse(a1).unwrap()).center()
}

fn copied_texts(h: &Harness) -> Vec<String> {
    h.output()
        .platform_output
        .commands
        .iter()
        .filter_map(|c| match c {
            OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// Issue #5341: clicking a cell or navigating to a match while Find is open lets Cmd/Ctrl+C copy
/// the selected cell without closing the dialog, while a modal message over Find still blocks copy.
#[test]
fn copy_reaches_the_sheet_while_find_dialog_is_open() {
    use egui_kittest::kittest::Queryable;
    let mut h = harness();
    h.state_mut().session.execute("range.setValues", json!({"range": "A1", "values": [["alpha", ""], ["", "beta"]]})).unwrap();
    h.run_steps(2);

    // Open Find via Cmd/Ctrl+F.
    h.input_mut().events.push(Event::Key { key: Key::F, physical_key: Some(Key::F), pressed: true, repeat: false, modifiers: CTRL });
    h.input_mut().events.push(Event::Key { key: Key::F, physical_key: Some(Key::F), pressed: false, repeat: false, modifiers: CTRL });
    h.run_steps(6);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("find"));

    // Click cell B2 on the sheet while Find is open, then press Cmd/Ctrl+C.
    let b2 = cell_center(&h, "B2");
    click(&mut h, b2);
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "B2");
    assert!(!h.ctx.text_edit_focused(), "clicking a cell moves focus out of Find what");

    h.input_mut().events.push(Event::Copy);
    h.step();
    assert_eq!(copied_texts(&h), ["beta\n"], "Cmd/Ctrl+C copies the clicked cell while Find is open");
    assert!(h.state().session.clipboard.is_some(), "cell copy sets the workbook clipboard");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("find"), "Find dialog stays open");

    // Search for "alpha" and click Find Next, then copy the matched cell while focus is on the button.
    h.state_mut().dialog.as_mut().unwrap().values.insert("what".into(), json!("alpha"));
    h.run_steps(2);
    h.get_by_label("Find Next").click();
    h.run_steps(3);
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "A1");
    assert!(!h.ctx.text_edit_focused());

    h.input_mut().events.push(Event::Copy);
    h.step();
    assert_eq!(copied_texts(&h), ["alpha\n"], "Cmd/Ctrl+C copies the cell selected by Find Next");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("find"));

    // A modal error message over Find must block workbook copy.
    h.state_mut().dialog.as_mut().unwrap().values.insert("what".into(), json!(""));
    h.run_steps(2);
    h.get_by_label("Find Next").click();
    h.run_steps(3);
    assert!(h.state().message.is_some(), "empty Find Next opens a modal message");
    h.input_mut().events.push(Event::Copy);
    h.step();
    assert!(copied_texts(&h).is_empty(), "modal message blocks workbook copy");

    // Modal dialogs other than Find still block workbook copy.
    h.state_mut().message = None;
    h.state_mut().open_dialog("formatCells", json!({}));
    h.run_steps(3);
    click(&mut h, b2);
    h.input_mut().events.push(Event::Copy);
    h.step();
    assert!(copied_texts(&h).is_empty(), "modal Format Cells dialog still blocks sheet copy");
}

/// Issue #5341: while focus is inside the Find input, Cmd/Ctrl+C copies from the text box and does
/// not hijack the event to copy a grid cell.
#[test]
fn copy_inside_find_text_input_does_not_copy_grid_cell() {
    let mut h = harness();
    h.state_mut().session.execute("cell.set", json!({"cell": "A1", "input": "sheet_value"})).unwrap();
    h.run_steps(2);

    h.input_mut().events.push(Event::Key { key: Key::F, physical_key: Some(Key::F), pressed: true, repeat: false, modifiers: CTRL });
    h.input_mut().events.push(Event::Key { key: Key::F, physical_key: Some(Key::F), pressed: false, repeat: false, modifiers: CTRL });
    h.run_steps(6);
    h.input_mut().events.push(Event::Text("needle".into()));
    h.run_steps(3);
    assert!(h.ctx.text_edit_focused(), "Find what input has focus");

    // Collapsed caret inside Find what: Copy must not fall through to the grid cell.
    h.input_mut().events.push(Event::Copy);
    h.step();
    assert!(copied_texts(&h).is_empty(), "copy with empty text selection does not copy the grid cell");
    assert!(h.state().session.clipboard.is_none());

    // Select all inside Find what, then Copy: copies the input text, not the sheet cell.
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(2);
    h.input_mut().events.push(Event::Copy);
    h.step();
    assert_eq!(copied_texts(&h), ["needle"], "Copy inside Find what copies the search text");
    assert!(h.state().session.clipboard.is_none(), "sheet clipboard stays empty");
}

/// Issue #5341 (Note 2): clicking the formula bar while Find is open lets the user Cmd/Ctrl+A and
/// Cmd/Ctrl+C the cell's formula/text, and Escape cancels the formula edit before closing Find.
#[test]
fn formula_bar_select_all_and_copy_work_while_find_dialog_is_open() {
    let mut h = harness();
    h.state_mut().session.execute("cell.set", json!({"cell": "A1", "input": "=SUM(1,2)"})).unwrap();
    h.run_steps(2);

    h.state_mut().open_dialog("find", json!({}));
    h.run_steps(6);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("find"));

    // Click into the formula bar while Find is open.
    let bar = formula_bar::BarLayout::get(&h.ctx).field.center();
    click(&mut h, bar);
    h.run_steps(2);
    assert!(h.state().editor.as_ref().is_some_and(|e| e.from_formula_bar), "clicking the formula bar starts editing");
    assert!(h.ctx.text_edit_focused(), "formula bar receives focus while Find is open");

    // Select All + Copy copies the formula bar text without hijacking into a cell copy.
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(2);
    h.input_mut().events.push(Event::Copy);
    h.step();
    assert_eq!(copied_texts(&h), ["=SUM(1,2)"], "Cmd/Ctrl+A and Cmd/Ctrl+C copy from the formula bar");
    assert!(h.state().session.clipboard.is_none(), "formula bar copy does not overwrite sheet clipboard");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("find"), "Find dialog stays open");

    // First Escape cancels the formula bar edit; second Escape closes Find.
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.state().editor.is_none(), "first Escape cancels the formula bar edit");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("find"), "Find stays open after cancelling edit");

    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.state().dialog.is_none(), "second Escape closes Find");
}

/// Committing a cross-sheet formula draft when clicking Replace All in sheet scope must keep the
/// sheet the user was viewing active so replacements run on that sheet instead of the draft's origin sheet.
#[test]
fn replace_all_after_cross_sheet_point_mode_runs_on_viewed_sheet() {
    use egui_kittest::kittest::Queryable;
    let mut h = harness();
    {
        let s = &mut h.state_mut().session;
        s.execute("cell.set", json!({"cell": "A1", "input": "foo"})).unwrap();
        s.execute("home.insertSheet", json!({"name": "Sheet2"})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": "foo"})).unwrap();
        s.execute("cell.set", json!({"cell": "C1", "input": "42"})).unwrap();
        s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
        s.execute("selection.set", json!({"cell": "B1"})).unwrap();
    }
    h.run_steps(2);

    // Open Find & Replace on the Replace tab with sheet scope.
    h.input_mut().events.push(Event::Key { key: Key::H, physical_key: Some(Key::H), pressed: true, repeat: false, modifiers: CTRL });
    h.input_mut().events.push(Event::Key { key: Key::H, physical_key: Some(Key::H), pressed: false, repeat: false, modifiers: CTRL });
    h.run_steps(6);
    {
        let d = h.state_mut().dialog.as_mut().expect("find dialog is open");
        assert_eq!(d.tab, "Replace");
        d.values.insert("what".into(), json!("foo"));
        d.values.insert("with".into(), json!("bar"));
    }
    h.run_steps(2);

    // Start a formula edit on Sheet1!B1, switch to Sheet2 in point mode, and point at Sheet2!C1.
    h.state_mut().begin_edit(Some("=".into()), false);
    h.run_steps(2);
    h.state_mut().session.execute("sheet.activate", json!({"sheet": 1})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().wb.active_sheet(), 1, "Sheet2 is active in point mode");
    let c1 = cell_center(&h, "C1");
    click(&mut h, c1);
    h.run_steps(2);
    assert_eq!(h.state().editor.as_ref().map(|e| e.text.as_str()), Some("=Sheet2!C1"));

    // Click Replace All while viewing Sheet2.
    h.get_by_label("Replace All").click();
    h.run_steps(4);

    let app = h.state();
    assert!(app.editor.is_none(), "formula draft was committed");
    let wb = &app.session.active().unwrap().wb;
    assert_eq!(wb.active_sheet(), 1, "Sheet2 remains active after committing the Sheet1 draft");
    let sheet1 = wb.sheet(0).unwrap();
    let sheet2 = wb.sheet(1).unwrap();
    assert_eq!(sheet1.cell(CellRef::parse("B1").unwrap()).and_then(|c| c.formula.as_deref()).map(|f| f.text.as_str()), Some("Sheet2!C1"));
    assert_eq!(sheet1.value(CellRef::parse("B1").unwrap()).display(), "42");
    assert_eq!(sheet2.value(CellRef::parse("A1").unwrap()).display(), "bar", "Sheet2 cell was replaced");
    assert_eq!(sheet1.value(CellRef::parse("A1").unwrap()).display(), "foo", "Sheet1 cell was not replaced");
}

/// Pressing Enter in "Find what:" runs Find Next. If committing an open formula draft fails, the
/// same Enter event must not immediately dismiss the resulting error message.
#[test]
fn enter_in_find_what_does_not_dismiss_commit_error_in_same_frame() {
    let mut h = harness();
    h.state_mut().session.execute("cell.set", json!({"cell": "A1", "input": "alpha"})).unwrap();
    h.state_mut().session.execute("selection.set", json!({"cell": "B1"})).unwrap();
    h.run_steps(2);

    // Open Find via Cmd/Ctrl+F and type into "Find what:".
    h.input_mut().events.push(Event::Key { key: Key::F, physical_key: Some(Key::F), pressed: true, repeat: false, modifiers: CTRL });
    h.input_mut().events.push(Event::Key { key: Key::F, physical_key: Some(Key::F), pressed: false, repeat: false, modifiers: CTRL });
    h.run_steps(6);
    h.input_mut().events.push(Event::Text("alpha".into()));
    h.run_steps(3);
    assert!(h.ctx.text_edit_focused(), "Find what input has focus");

    // Open an invalid formula draft while keeping focus in "Find what:".
    h.state_mut().begin_edit(Some("=1+".into()), false);
    h.state_mut().editor.as_mut().unwrap().request_focus = false;
    h.run_steps(2);
    assert!(h.state().editor.is_some(), "formula draft is open");

    // Pressing Enter triggers Find Next, fails to commit the draft, and must keep the error open.
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert!(h.state().editor.is_some(), "invalid formula draft stays open");
    assert!(h.state().message.is_some(), "commit error stays visible until dismissed");

    // A second Enter dismisses the error message.
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert!(h.state().message.is_none(), "next Enter dismisses the commit error");
}
