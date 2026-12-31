//! The auto-growing formula bar, the 5-line in-cell editor and the code editor widget.

use std::io::Cursor;
use std::sync::Arc;

use egui::{Event, Key, Modifiers, Rect, vec2};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::formula_bar::{BarLayout, MAX_LINES, one_line};
use gridcraft_ui_egui::widgets::{Lang, code_editor};
use gridcraft_ui_egui::{SheetApp, theme};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

/// Builds a stepped 1200x800 harness around the caller's session and settles its frames.
fn harness(session: Session) -> Harness {
    let mut h = crate::common::builder().with_size(vec2(1200.0, 800.0)).with_step_dt(1.0 / 60.0).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    settle(&mut h);
    h
}

fn blank() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s
}

/// Long enough for the 120 ms height ease to finish.
fn settle(h: &mut Harness) {
    h.run_steps(16);
}

fn key(key: Key, modifiers: Modifiers) -> [Event; 2] {
    [
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers },
        Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers },
    ]
}

fn type_text(h: &mut Harness, text: &str) {
    h.input_mut().events.push(Event::Text(text.into()));
    h.run_steps(2);
}

fn alt_enter(h: &mut Harness) {
    h.input_mut().events.extend(key(Key::Enter, Modifiers::ALT));
    h.run_steps(2);
}

fn layout(h: &Harness) -> BarLayout {
    BarLayout::get(&h.ctx)
}

fn row_height(h: &Harness) -> f32 {
    h.ctx.fonts_mut(|f| f.row_height(&theme::ui_font(13.0)))
}

fn same(a: Rect, b: Rect) -> bool {
    (a.min - b.min).length() < 0.5 && (a.max - b.max).length() < 0.5
}

#[test]
fn bar_grows_to_five_lines_then_scrolls_with_name_box_pinned() {
    let mut h = harness(blank());
    // The one-line height is 30 px unless the font's rows need more (Windows' do).
    let rh = row_height(&h);
    let base = one_line(rh);
    let one = layout(&h);
    assert!((one.height - base).abs() < 0.5, "one line is {base} px, got {}", one.height);
    assert_eq!(one.lines, 1);
    h.state_mut().begin_edit(None, true);
    h.run_steps(2);
    type_text(&mut h, "line 1");
    for n in 2..=8 {
        alt_enter(&mut h);
        type_text(&mut h, &format!("line {n}"));
        settle(&mut h);
        let l = layout(&h);
        assert_eq!(l.lines, n, "the editor holds {n} lines");
        let expect = base + (n.min(MAX_LINES) - 1) as f32 * rh;
        assert!((l.height - expect).abs() < 0.5, "{n} lines: height {} expected {expect}", l.height);
        assert!(same(l.name_box, one.name_box), "the Name Box stays on the first line ({n} lines)");
        assert!(same(l.buttons, one.buttons), "the buttons stay on the first line ({n} lines)");
        let caret = l.caret.expect("a caret while editing");
        assert!(l.field.contains_rect(caret.shrink(0.5)), "the caret stays visible at {n} lines: {caret:?} in {:?}", l.field);
    }
    assert_eq!(layout(&h).visible_lines, MAX_LINES);
    // Enter commits the multi-line text; viewing the cell keeps the bar at five lines.
    h.input_mut().events.extend(key(Key::Enter, Modifiers::NONE));
    settle(&mut h);
    let text = (1..=8).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
    let d = h.state().session.active().unwrap();
    assert_eq!(d.wb.active().unwrap().value(CellRef::parse("A1").unwrap()), Value::from(text.as_str()));
    h.state_mut().session.execute("selection.set", json!({"cell": "A1"})).unwrap();
    settle(&mut h);
    let viewing = layout(&h);
    assert_eq!(viewing.lines, 8);
    assert!((viewing.height - (base + 4.0 * rh)).abs() < 0.5);
    // An empty cell shrinks it back to one line.
    h.state_mut().session.execute("selection.set", json!({"cell": "B1"})).unwrap();
    settle(&mut h);
    assert!((layout(&h).height - base).abs() < 0.5);
}

#[test]
fn dragging_the_formula_display_selects_text_for_delete_and_cut() {
    use egui::{OutputCommand, PointerButton, text::CCursor};

    #[derive(Clone, Copy)]
    enum Action {
        Delete,
        Cut,
    }

    let original = "AAAA Entertainment ZZZZ";
    let target = "Entertainment";
    let edited = "AAAA  ZZZZ";
    let cell = CellRef::parse("A1").unwrap();
    for (reverse, action) in [(false, Action::Delete), (true, Action::Cut)] {
        let mut session = blank();
        session.execute("cell.set", json!({"cell": "A1", "input": original})).unwrap();
        let mut h = harness(session);
        assert!(h.state().editor.is_none(), "start at the displayed text, before editing");
        let field = layout(&h).field;
        let font = theme::ui_font(13.0);
        let galley = h.ctx.fonts_mut(|fonts| fonts.layout_no_wrap(original.into(), font, egui::Color32::BLACK));
        let point = |index: usize| egui::pos2(field.left() + 6.0 + galley.pos_from_cursor(CCursor::new(index)).center().x, field.center().y);
        let (anchor, caret) = if reverse { (18, 5) } else { (5, 18) };
        let (start, end) = (point(anchor), point(caret));
        h.input_mut().events.extend([
            Event::PointerMoved(start),
            Event::PointerButton { pos: start, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        ]);
        h.step();
        h.input_mut().events.push(Event::PointerMoved(end));
        h.run_steps(2);
        h.input_mut().events.push(Event::PointerButton { pos: end, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
        h.run_steps(3);

        let id = egui::Id::unique("gridcraft.formula_bar");
        assert_eq!(h.ctx.memory(|mem| mem.focused()), Some(id));
        let editor = h.state().editor.as_ref().expect("the formula bar owns the draft");
        assert!(editor.from_formula_bar);
        assert_eq!((editor.anchor, editor.caret), (anchor, caret));
        assert_eq!(editor.text, original);
        h.check_accessibility();

        match action {
            Action::Delete => h.input_mut().events.extend(key(Key::Delete, Modifiers::NONE)),
            Action::Cut => h.input_mut().events.push(Event::Cut),
        }
        h.step();
        if matches!(action, Action::Cut) {
            assert!(h.output().platform_output.commands.iter().any(|command| matches!(command, OutputCommand::CopyText(text) if text == target)));
        }
        assert_eq!(h.state().editor.as_ref().unwrap().text, edited);
        assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().value(cell), Value::from(original));
        h.input_mut().events.extend(key(Key::Enter, Modifiers::NONE));
        h.run_steps(3);
        assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().value(cell), Value::from(edited));
        h.state_mut().session.execute("edit.undo", json!({"steps": 1})).unwrap();
        assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().value(cell), Value::from(original));
    }
}

fn formula_display_position(h: &Harness, shown: &str, index: usize) -> egui::Pos2 {
    let field = layout(h).field;
    let paint = h
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if field.contains(text.pos) && text.galley.text() == shown => Some(text),
            _ => None,
        })
        .expect("the formula bar displays the expected text before editing");
    paint.pos + paint.galley.pos_from_cursor(egui::text::CCursor::new(index)).center().to_vec2()
}

fn drag_formula_display(h: &mut Harness, start: egui::Pos2, end: egui::Pos2, touch: bool) {
    use egui::{PointerButton, TouchDeviceId, TouchId, TouchPhase};
    let button = PointerButton::Primary;
    for (phase, pos) in [(TouchPhase::Start, start), (TouchPhase::Move, end), (TouchPhase::End, end)] {
        let events = &mut h.input_mut().events;
        if touch {
            events.push(Event::Touch { device_id: TouchDeviceId(1), id: TouchId(0), phase, pos, force: None });
        }
        match phase {
            TouchPhase::Start => {
                events.push(Event::PointerMoved(pos));
                events.push(Event::PointerButton { pos, button, pressed: true, modifiers: Modifiers::NONE });
            }
            TouchPhase::Move => events.push(Event::PointerMoved(pos)),
            TouchPhase::End => {
                events.push(Event::PointerButton { pos, button, pressed: false, modifiers: Modifiers::NONE });
                if touch {
                    events.push(Event::PointerGone);
                }
            }
            TouchPhase::Cancel => {}
        }
        h.run_steps(2);
    }
    h.run_steps(2);
}

#[test]
fn mouse_drag_selects_unicode_formula_display_text_after_touch() {
    let original = "\u{e9}\u{e9}caf\u{e9}\u{dc}berZZZZ";
    let mut session = blank();
    session.execute("cell.set", json!({"cell": "A1", "input": original})).unwrap();
    let mut h = harness(session);
    let (anchor, caret) = (2, 10);
    let start = formula_display_position(&h, original, anchor);
    let end = formula_display_position(&h, original, caret);

    drag_formula_display(&mut h, start, end, true);
    assert!(h.ctx.input(|i| i.has_touch_screen() && !i.any_touches()));
    assert!(h.state().editor.is_none(), "a finger drag leaves the displayed text in place");

    let start = formula_display_position(&h, original, anchor);
    let end = formula_display_position(&h, original, caret);
    drag_formula_display(&mut h, start, end, false);
    let editor = h.state().editor.as_ref().expect("a mouse drag must open the formula bar after a touch");
    assert!(editor.from_formula_bar && !editor.python);
    assert_eq!((editor.anchor, editor.caret), (anchor, caret), "the selection uses character indices");
    assert_eq!(h.ctx.memory(|mem| mem.focused()), Some(egui::Id::unique("gridcraft.formula_bar")));
    h.check_accessibility();

    h.input_mut().events.extend(key(Key::Delete, Modifiers::NONE));
    h.step();
    assert_eq!(h.state().editor.as_ref().unwrap().text, "\u{e9}\u{e9}ZZZZ");
}

#[test]
fn dragging_a_legacy_array_formula_can_cut_text_without_its_display_brace() {
    let draft = "=LEN(\"\u{e9}\u{e9}\")+7";
    let shown = format!("{{{draft}}}");
    let mut session = blank();
    session.execute("cell.set", json!({"cell": "A1", "input": draft, "array": true})).unwrap();
    let mut h = harness(session);
    let anchor = draft.chars().position(|ch| ch == '+').unwrap();
    let start = formula_display_position(&h, &shown, anchor + 1);
    let end = formula_display_position(&h, &shown, shown.chars().count());
    drag_formula_display(&mut h, start, end, false);
    let editor = h.state().editor.as_ref().expect("dragging displayed array text opens the formula bar");
    assert!(editor.from_formula_bar && !editor.python);
    assert_eq!(editor.text, draft);
    assert_eq!((editor.anchor, editor.caret), (anchor, draft.chars().count()));
    h.check_accessibility();

    h.input_mut().events.push(Event::Cut);
    h.step();
    assert!(h.output().platform_output.commands.iter().any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text == "+7")));
    assert_eq!(h.state().editor.as_ref().unwrap().text, "=LEN(\"\u{e9}\u{e9}\")");
    let cell = h.state().session.active().unwrap().wb.active().unwrap().cell(CellRef::new(0, 0)).unwrap();
    assert!(cell.formula.as_ref().unwrap().array.is_some());
    assert_eq!(cell.input_text(), draft);
}

#[test]
fn dragging_visible_python_code_selects_it_in_the_real_editor() {
    let code = "12 + 345";
    let mut session = blank();
    session.execute("python.set", json!({"cell": "A1", "code": code})).unwrap();
    session.execute("selection.set", json!({"cell": "A1"})).unwrap();
    let mut h = harness(session);
    let grid = h.ctx.memory(|m| m.focused()).expect("the grid starts with keyboard focus");

    let start = formula_display_position(&h, code, 2);
    let end = formula_display_position(&h, code, code.len());
    drag_formula_display(&mut h, start, end, false);
    let editor = h.state().editor.as_ref().expect("the drag opens the Python editor");
    assert!(editor.python && editor.from_formula_bar);
    assert_eq!(editor.text, code);
    assert_eq!((editor.anchor, editor.caret), (2, code.len()));
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(egui::Id::unique("gridcraft.formula_bar")));
    assert_eq!(h.get_by_label("Formula Bar").accesskit_node().text_selection().unwrap().text(), " + 345");
    h.check_accessibility();

    h.input_mut().events.extend(key(Key::Delete, Modifiers::NONE));
    h.step();
    assert_eq!(h.state().editor.as_ref().unwrap().text, "12");
    h.input_mut().events.extend(key(Key::Escape, Modifiers::NONE));
    h.run_steps(2);
    assert!(h.state().editor.is_none());
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(grid));
    h.input_mut().events.extend(key(Key::ArrowRight, Modifiers::NONE));
    h.run_steps(2);
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.selection.active, CellRef::new(0, 1));
    assert_eq!(doc.wb.active().unwrap().cell(CellRef::new(0, 0)).unwrap().py.as_ref().unwrap().code, code);
}

#[test]
fn dragging_picture_alt_text_leaves_the_display_unselected_and_keeps_grid_focus() {
    let at = CellRef::new(0, 0);
    let alt = "example picture";
    let shown = "Picture: example picture";
    let mut bytes = Cursor::new(Vec::new());
    image::RgbaImage::new(1, 1).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let picture = Arc::new(gridcraft_engine::model::CellPicture { data: bytes.into_inner(), mime: "image/png".into(), alt: alt.into() });
    let mut session = blank();
    Arc::make_mut(&mut session.active_mut().unwrap().wb).sheet_mut(0).unwrap().set_picture(at, picture.clone());
    session.execute("cell.set", json!({"cell": "B1", "input": "neighbor"})).unwrap();
    session.execute("selection.set", json!({"cell": "A1"})).unwrap();
    let mut h = harness(session);
    let grid = h.ctx.memory(|m| m.focused()).expect("the grid starts with keyboard focus");

    let start = formula_display_position(&h, shown, "Picture: ".len());
    let end = formula_display_position(&h, shown, shown.len());
    drag_formula_display(&mut h, start, end, false);
    assert!(h.state().editor.is_none() && h.state().message.is_none());
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(grid));
    assert!(!h.ctx.plugin::<egui::text_selection::LabelSelectionState>().lock().has_selection());
    assert!(!h.get_by_role_and_label(egui::Role::Label, shown).accesskit_node().has_text_selection());
    h.check_accessibility();

    h.input_mut().events.extend(key(Key::ArrowRight, Modifiers::NONE));
    h.run_steps(2);
    let neighbor = CellRef::new(0, 1);
    assert_eq!(h.state().session.active().unwrap().selection.active, neighbor);
    h.input_mut().events.extend(key(Key::Delete, Modifiers::NONE));
    h.run_steps(2);
    let sheet = h.state().session.active().unwrap().wb.active().unwrap();
    assert_eq!(sheet.cell_pictures.get(&at), Some(&picture));
    assert_eq!(sheet.value(neighbor), Value::Empty);
}

#[test]
fn dragging_a_locked_formula_copies_its_selection_and_keeps_grid_focus() {
    let locked = r#"=LEN("locked text")"#;
    let unlocked = r#"=LEN("editable text")"#;
    let hidden = r#"=LEN("hidden formula")"#;
    let mut session = blank();
    for (cell, formula) in [("A1", locked), ("B1", unlocked), ("C1", hidden)] {
        session.execute("cell.set", json!({"cell":cell, "input":formula})).unwrap();
    }
    session.execute("home.formatCells", json!({"range": "B1", "style": {"protection": {"locked": false}}})).unwrap();
    session.execute("home.formatCells", json!({"range": "C1", "style": {"protection": {"hidden": true}}})).unwrap();
    session.execute("review.protectSheet", json!({})).unwrap();
    session.execute("selection.set", json!({"cell": "A1"})).unwrap();
    let mut h = harness(session);
    let grid = h.ctx.memory(|m| m.focused()).expect("the grid starts with keyboard focus");

    let anchor = locked.find("locked").unwrap();
    let start = formula_display_position(&h, locked, anchor);
    let end = formula_display_position(&h, locked, anchor + "locked".len());
    drag_formula_display(&mut h, start, end, false);
    assert!(h.state().editor.is_none() && h.state().message.is_none(), "locked text stays selectable without an edit warning");
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(grid));
    let label = h.get_by_role_and_label(egui::Role::Label, locked).accesskit_node();
    assert_eq!(label.text_selection().unwrap().text(), "locked");
    h.check_accessibility();
    h.input_mut().events.extend(key(Key::ControlLeft, Modifiers::CTRL));
    h.step();
    let label = h.get_by_role_and_label(egui::Role::Label, locked).accesskit_node();
    assert_eq!(label.text_selection().unwrap().text(), "locked");
    h.input_mut().events.push(Event::Copy);
    h.step();
    let copied: Vec<_> = h
        .output()
        .platform_output
        .commands
        .iter()
        .filter_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(copied, ["locked"]);
    assert!(h.state().session.clipboard.is_none(), "the grid stays out of label Copy");

    h.input_mut().events.extend(key(Key::ArrowRight, Modifiers::NONE));
    h.run_steps(2);
    let doc = h.state().session.active().unwrap();
    assert_eq!(doc.selection.active, CellRef::new(0, 1));
    assert_eq!(doc.wb.active().unwrap().input_text(CellRef::new(0, 0)), locked);
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(grid));
    h.input_mut().events.push(Event::Copy);
    h.step();
    assert!(h.state().session.clipboard.is_some(), "the grid still handles Copy after navigation");

    h.state_mut().run("selection.set", json!({"cell": "C1"})).unwrap();
    h.run_steps(2);
    assert!(!h.output().shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == hidden)));

    h.state_mut().run("selection.set", json!({"cell": "B1"})).unwrap();
    h.run_steps(2);
    let anchor = unlocked.find("editable").unwrap();
    let caret = anchor + "editable".len();
    let start = formula_display_position(&h, unlocked, anchor);
    let end = formula_display_position(&h, unlocked, caret);
    drag_formula_display(&mut h, start, end, false);
    let editor = h.state().editor.as_ref().expect("the unlocked cell opens the editor on the same sheet");
    assert!(editor.from_formula_bar);
    assert_eq!((editor.anchor, editor.caret), (anchor, caret));
    h.input_mut().events.extend(key(Key::Delete, Modifiers::NONE));
    h.step();
    assert_eq!(h.state().editor.as_ref().unwrap().text, r#"=LEN(" text")"#);
}

#[test]
fn locked_formula_copy_follows_programmatic_cell_and_sheet_changes() {
    let formula = r#"=LEN("locked text")"#;
    for (replace_sheet_at_index, target) in [(false, "B1"), (true, "A1")] {
        let mut session = blank();
        for cell in ["A1", "B1"] {
            session.execute("cell.set", json!({"cell": cell, "input": formula})).unwrap();
        }
        session.execute("review.protectSheet", json!({})).unwrap();
        if replace_sheet_at_index {
            session.execute("home.insertSheet", json!({"name": "Other", "before": 1})).unwrap();
            session.execute("cell.set", json!({"cell": "A1", "input": formula})).unwrap();
            session.execute("review.protectSheet", json!({})).unwrap();
        }
        session.execute("selection.set", json!({"sheet": 0, "cell": "A1"})).unwrap();

        let mut h = harness(session);
        let wb = &h.state().session.active().unwrap().wb;
        let original_sheet = wb.active().unwrap().uid.get();
        let expected_sheet = if replace_sheet_at_index {
            let other = wb.sheet(1).unwrap();
            assert_eq!(other.name, "Other");
            let uid = other.uid.get();
            assert_ne!(uid, original_sheet);
            uid
        } else {
            original_sheet
        };
        let anchor = formula.find("locked").unwrap();
        let start = formula_display_position(&h, formula, anchor);
        let end = formula_display_position(&h, formula, anchor + "locked".len());
        drag_formula_display(&mut h, start, end, false);
        let label = h.get_by_role_and_label(egui::Role::Label, formula).accesskit_node();
        assert_eq!(label.text_selection().unwrap().text(), "locked");

        if replace_sheet_at_index {
            // Put another protected sheet at the same index before the next frame.
            h.state_mut().run("sheet.move", json!({"sheet": "Other", "to": 0})).unwrap();
        }
        h.state_mut().run("selection.set", json!({"cell": target})).unwrap();
        let doc = h.state().session.active().unwrap();
        assert_eq!(doc.wb.active_sheet(), 0);
        assert_eq!(doc.wb.active().unwrap().uid.get(), expected_sheet);
        assert_eq!(doc.selection.active, CellRef::parse(target).unwrap());

        // Copy is the first input event after the commands. Neither an outside click nor a
        // navigation key gets a chance to clear the formula label's old character range.
        h.input_mut().events.push(Event::Copy);
        h.step();
        let label = h.get_by_role_and_label(egui::Role::Label, formula).accesskit_node();
        assert!(!label.has_text_selection());
        let clipboard = h.state().session.clipboard.as_ref().expect("Copy goes to the grid");
        assert_eq!(clipboard.selected.a1(), target);
        assert_eq!(clipboard.wb.sheet(clipboard.sheet).unwrap().uid.get(), expected_sheet);
        assert_eq!(clipboard.text, "11\n");
        assert!(h.output().platform_output.commands.contains(&egui::OutputCommand::CopyText(clipboard.text.clone())));
    }
}

#[test]
fn releasing_a_formula_drag_after_navigation_keeps_the_new_cell_out_of_edit_mode() {
    let mut session = blank();
    let formula = r#"=LEN("some text")"#;
    for cell in ["A1", "B1"] {
        session.execute("cell.set", json!({"cell": cell, "input": formula})).unwrap();
    }
    let mut h = harness(session);
    let start = formula_display_position(&h, formula, 6);
    let end = formula_display_position(&h, formula, 14);
    let button = egui::PointerButton::Primary;
    h.input_mut().events.extend([Event::PointerMoved(start), Event::PointerButton { pos: start, button, pressed: true, modifiers: Modifiers::NONE }]);
    h.run_steps(2);
    h.input_mut().events.push(Event::PointerMoved(end));
    h.run_steps(2);
    h.input_mut().events.extend(key(Key::ArrowRight, Modifiers::NONE));
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().selection.active, CellRef::new(0, 1));
    h.input_mut().events.push(Event::PointerButton { pos: end, button, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
    assert!(h.state().editor.is_none());
}

#[test]
fn enter_that_closes_a_message_box_adds_no_line_to_the_entry() {
    // A message box over the editor (a data validation alert) takes Enter to close. The bar's
    // field is multi-line, and a field of its own would add a line on that Enter; the editor
    // handles Enter itself, so the field does nothing with it.
    let mut h = harness(blank());
    h.state_mut().begin_edit(None, true);
    h.run_steps(2);
    type_text(&mut h, "abc");
    h.state_mut().message = Some(("Stop".into(), "Whole numbers only.".into()));
    h.run_steps(2);
    h.input_mut().events.extend(key(Key::Enter, Modifiers::NONE));
    h.run_steps(2);
    assert!(h.state().message.is_none(), "Enter closed the message box");
    assert_eq!(h.state().editor.as_ref().map(|e| e.text.as_str()), Some("abc"), "and added nothing to the entry");
    assert_eq!(layout(&h).lines, 1);
}

#[test]
fn chevron_pins_the_bar_at_five_lines() {
    let mut h = harness(blank());
    h.state_mut().ui.formula_bar_expanded = true;
    settle(&mut h);
    let rh = row_height(&h);
    let base = one_line(rh);
    assert!((layout(&h).height - (base + 4.0 * rh)).abs() < 0.5);
    h.state_mut().ui.formula_bar_expanded = false;
    settle(&mut h);
    assert!((layout(&h).height - base).abs() < 0.5);
}

#[test]
fn height_eases_instead_of_jumping() {
    let mut h = harness(blank());
    h.state_mut().ui.formula_bar_expanded = true;
    h.run_steps(2);
    let mid = layout(&h).height;
    let rh = row_height(&h);
    let base = one_line(rh);
    assert!(mid > base + 0.5 && mid < base + 4.0 * rh - 0.5, "mid-ease height {mid}");
    settle(&mut h);
    assert!((layout(&h).height - (base + 4.0 * rh)).abs() < 0.5);
}

/// Opens a multi-line edit in B3, checks the text is kept whole, and returns the painted editor height.
fn in_cell_height(lines: usize) -> f32 {
    let mut s = blank();
    s.execute("selection.set", json!({"cell": "B3"})).unwrap();
    let mut h = harness(s);
    let text = (1..=lines).map(|n| format!("row {n}")).collect::<Vec<_>>().join("\n");
    h.state_mut().begin_edit(Some(text.clone()), false);
    settle(&mut h);
    assert_eq!(h.state().editor.as_ref().unwrap().text, text, "the text is kept whole");
    let rect: Rect = h.ctx.data(|d| d.get_temp(egui::Id::unique("gridcraft.cell_editor.rect"))).expect("the in-cell editor painted");
    rect.height()
}

#[test]
fn in_cell_editor_grows_with_every_line() {
    // The formula bar stops at five lines and scrolls; the in-cell editor shows every line, as
    // the grid's own tests ask (`an_unwrapped_multiline_edit_shows_every_line`).
    let (four, five, nine) = (in_cell_height(4), in_cell_height(5), in_cell_height(9));
    assert!(five > four + 1.0, "grows with the lines ({four} then {five})");
    assert!(nine > five + 1.0, "and past five ({five} then {nine})");
}

#[test]
/// The code editor indents after Enter and preserves indentation across typed lines, with an accessibility check.
fn code_editor_indents_and_keeps_indentation() {
    struct State {
        text: String,
        focused: bool,
    }
    let mut h = crate::common::builder().with_size(vec2(400.0, 300.0)).build_ui_state(
        |ui, s: &mut State| {
            let id = egui::Id::unique("code");
            if !s.focused {
                ui.memory_mut(|m| m.request_focus(id));
                s.focused = true;
            }
            code_editor(ui, id, &mut s.text, Lang::Python, 5);
        },
        State { text: String::new(), focused: false },
    );
    h.run_steps(2);
    // The code editor's text field has no visible label; the strict policy checks its name.
    h.check_accessibility();
    h.input_mut().events.push(Event::Text("if x:".into()));
    h.run_steps(1);
    h.input_mut().events.extend(key(Key::Enter, Modifiers::NONE));
    h.run_steps(1);
    h.input_mut().events.push(Event::Text("y = 1".into()));
    h.run_steps(1);
    h.input_mut().events.extend(key(Key::Enter, Modifiers::NONE));
    h.run_steps(1);
    h.input_mut().events.extend(key(Key::Tab, Modifiers::NONE));
    h.run_steps(1);
    h.input_mut().events.push(Event::Text("z".into()));
    h.run_steps(1);
    assert_eq!(h.state().text, "if x:\n    y = 1\n        z");
}

#[test]
fn leading_plus_points_with_arrows_commits_canonical_formula_and_bare_plus_stays_text() {
    let mut session = blank();
    session.execute("cell.set", json!({"cell": "A1", "input": "10"})).unwrap();
    session.execute("cell.set", json!({"cell": "B1", "input": "20"})).unwrap();
    session.execute("cell.set", json!({"cell": "C1", "input": "'+Total"})).unwrap();
    session.execute("selection.set", json!({"cell": "C2"})).unwrap();
    let mut h = harness(session);

    // Typing bare `+` on C2 (below text "+Total") enters point mode without column AutoComplete,
    // and pressing Enter commits literal `+` as text.
    type_text(&mut h, "+");
    assert!(h.state().editor.as_ref().is_some_and(|ed| ed.can_point() && ed.completion.is_none()));
    h.input_mut().events.extend(key(Key::Enter, Modifiers::NONE));
    h.run_steps(2);
    let c2 = CellRef::parse("C2").unwrap();
    let d = h.state().session.active().unwrap();
    assert_eq!(d.wb.active().unwrap().value(c2), Value::text("+"));

    // On C1, keypad-style `+`, ArrowLeft, ArrowLeft (A1), `+`, ArrowLeft (B1), Enter builds `+A1+B1`,
    // commits canonical `=+A1+B1` evaluating to 30, and F2 prefills `=+A1+B1`.
    h.state_mut().session.execute("selection.set", json!({"cell": "C1"})).unwrap();
    h.run_steps(2);
    type_text(&mut h, "+");
    h.input_mut().events.extend(key(Key::ArrowLeft, Modifiers::NONE));
    h.run_steps(2);
    h.input_mut().events.extend(key(Key::ArrowLeft, Modifiers::NONE));
    h.run_steps(2);
    assert_eq!(h.state().editor.as_ref().map(|ed| ed.text.as_str()), Some("+A1"));
    type_text(&mut h, "+");
    h.input_mut().events.extend(key(Key::ArrowLeft, Modifiers::NONE));
    h.run_steps(2);
    assert_eq!(h.state().editor.as_ref().map(|ed| ed.text.as_str()), Some("+A1+B1"));
    h.input_mut().events.extend(key(Key::Enter, Modifiers::NONE));
    h.run_steps(2);

    let c1 = CellRef::parse("C1").unwrap();
    let d = h.state().session.active().unwrap();
    let sh = d.wb.active().unwrap();
    assert_eq!(sh.value(c1), Value::Number(30.0));
    assert_eq!(sh.cell(c1).map(|c| c.input_text()).as_deref(), Some("=+A1+B1"));

    // Selecting C1 and pressing F2 prefills the canonical `=`-prefixed formula.
    h.state_mut().session.execute("selection.set", json!({"cell": "C1"})).unwrap();
    h.run_steps(2);
    h.input_mut().events.extend(key(Key::F2, Modifiers::NONE));
    h.run_steps(2);
    assert_eq!(h.state().editor.as_ref().map(|ed| ed.text.as_str()), Some("=+A1+B1"));
}
