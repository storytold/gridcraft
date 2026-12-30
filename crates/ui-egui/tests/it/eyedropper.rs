//! The Eyedropper of the Fill Color and Font Color menus: the next click on a cell picks its color.

use egui::{Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, TouchPhase, vec2};
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::core::CellRef;
use gridcraft_engine::file_access::{AutomationRoots, confine};
use gridcraft_engine::model::{Color, Style};
use gridcraft_ui_egui::grid::Geo;
use serde_json::{Value as Json, json};

use crate::common::Harness;
use crate::support::{blank_session, harness};

const FILL_MENU: &[Key] = &[Key::H, Key::H];
const FONT_MENU: &[Key] = &[Key::H, Key::F, Key::C];

/// A sheet with `setup` run on it and D4:E5 selected.
fn sheet(setup: &[(&str, Json)]) -> Harness {
    let mut session = blank_session();
    for (command, params) in setup {
        session.execute(command, params.clone()).unwrap();
    }
    session.execute("selection.set", json!({"range": "D4:E5"})).unwrap();
    harness(session, 4)
}

/// A1 bold with a green fill and red text, D4 italic with a yellow fill.
fn two_formats() -> Harness {
    sheet(&[
        ("range.setValues", json!({"range": "A1", "values": [["source"]]})),
        ("home.bold", json!({"range": "A1", "on": true})),
        ("home.fillColor", json!({"range": "A1", "color": "#12AB34"})),
        ("home.fontColor", json!({"range": "A1", "color": "#C00001"})),
        ("home.italic", json!({"range": "D4", "on": true})),
        ("home.fillColor", json!({"range": "D4", "color": "#FFFF00"})),
    ])
}

fn press(h: &mut Harness, key: Key) {
    let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    h.input_mut().events.extend([event(true), event(false)]);
    h.run_steps(2);
}

fn arm(h: &mut Harness, menu: &[Key]) {
    press(h, Key::F10);
    for &key in menu {
        press(h, key);
    }
    h.run_steps(3);
    h.get_by_label("Eyedropper").click();
    h.run_steps(3);
    assert!(h.query_by_label("Theme Colors").is_none(), "the menu closes");
}

fn center(h: &Harness, a1: &str) -> Pos2 {
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    geo.mirror_pos(geo.cell_rect(sheet, CellRef::parse(a1).unwrap()).center())
}

fn pointer(h: &mut Harness, events: Vec<Event>) {
    for event in events {
        h.input_mut().events.push(event);
        h.run_steps(1);
    }
    h.run_steps(2);
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

fn click(h: &mut Harness, a1: &str) {
    let at = center(h, a1);
    pointer(h, vec![Event::PointerMoved(at), button(at, true), button(at, false)]);
}

fn style(h: &Harness, a1: &str) -> Style {
    let wb = &h.state().session.active().unwrap().wb;
    wb.styles.get(wb.active().unwrap().style_id(CellRef::parse(a1).unwrap())).clone()
}

fn selection(h: &Harness) -> String {
    h.state().session.active().unwrap().selection.current().a1()
}

fn runs(h: &Harness, command: &str) -> usize {
    h.state().session.journal.iter().filter(|(id, _)| id == command).count()
}

#[test]
fn a_click_picks_the_fill_color_and_nothing_else() {
    let mut h = two_formats();
    arm(&mut h, FILL_MENU);
    click(&mut h, "A1");

    assert_eq!(selection(&h), "D4:E5", "the click does not select");
    for a1 in ["D4", "E5"] {
        assert_eq!(style(&h, a1).fill.fg, Color::Rgb(0x12AB34), "{a1}");
        assert!(!style(&h, a1).font.bold && style(&h, a1).font.color == Color::Auto, "{a1} keeps its own font");
    }
    assert!(style(&h, "D4").font.italic);
    assert_eq!(h.state().grid.last_fill, "#12AB34", "the button applies the picked color next");

    click(&mut h, "A1");
    assert_eq!(selection(&h), "A1", "it picks once");
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    assert_eq!(style(&h, "D4").fill.fg, Color::Rgb(0xFFFF00), "one undo step");
}

#[test]
fn a_click_picks_the_font_color_and_nothing_else() {
    let mut h = two_formats();
    arm(&mut h, FONT_MENU);
    click(&mut h, "A1");

    assert_eq!(selection(&h), "D4:E5");
    assert_eq!(style(&h, "D4").font.color, Color::Rgb(0xC00001));
    assert_eq!(style(&h, "E5").font.color, Color::Rgb(0xC00001));
    assert_eq!(style(&h, "D4").fill.fg, Color::Rgb(0xFFFF00), "the fill stays");
    assert!(!style(&h, "D4").font.bold);
    assert_eq!(h.state().grid.last_font_color, "#C00001");
}

#[test]
fn a_plain_cell_gives_no_fill_and_the_automatic_text_color() {
    let mut h = two_formats();
    h.state_mut().session.execute("home.fontColor", json!({"color": "#0000FF"})).unwrap();
    let (fill, font) = (h.state().grid.last_fill.clone(), h.state().grid.last_font_color.clone());
    arm(&mut h, FILL_MENU);
    click(&mut h, "B7");
    arm(&mut h, FONT_MENU);
    click(&mut h, "B7");

    assert_eq!(style(&h, "D4").fill, Style::default().fill);
    assert_eq!(style(&h, "D4").font.color, Color::Auto);
    assert_eq!((&h.state().grid.last_fill, &h.state().grid.last_font_color), (&fill, &font), "the buttons keep a real color");
}

#[test]
fn escape_cancels_and_keeps_a_pending_copy() {
    let mut h = two_formats();
    h.state_mut().session.execute("edit.copy", json!({})).unwrap();
    arm(&mut h, FILL_MENU);
    press(&mut h, Key::Escape);
    assert!(h.state().session.clipboard.is_some(), "Escape cancels the eyedropper only");

    click(&mut h, "A1");
    assert_eq!(selection(&h), "A1");
    assert_eq!(style(&h, "D4").fill.fg, Color::Rgb(0xFFFF00));
}

#[test]
fn it_picks_the_color_the_cell_shows() {
    let rule = json!({"type": "noBlanks", "style": {"fill": "#ABCDEF", "font": {"color": "#112233"}}});
    let mut h = sheet(&[
        ("range.setValues", json!({"range": "A1", "values": [["rule", -5], ["merged", null]]})),
        ("home.conditionalFormat", json!({"range": "A1", "rule": rule})),
        ("home.numberFormat", json!({"range": "B1", "code": "0;[Red]0"})),
        ("home.fillColor", json!({"range": "A2", "color": "#00FFAA"})),
        ("home.mergeCells", json!({"range": "A2:B3"})),
    ]);
    let mut picked = |menu, from: &str| {
        arm(&mut h, menu);
        click(&mut h, from);
        let style = style(&h, "D4");
        if menu == FILL_MENU { style.fill.fg } else { style.font.color }
    };
    assert_eq!(picked(FILL_MENU, "A1"), Color::Rgb(0xABCDEF), "conditional format");
    assert_eq!(picked(FONT_MENU, "A1"), Color::Rgb(0x112233), "conditional format");
    assert_eq!(picked(FONT_MENU, "B1"), Color::Rgb(0xFF0000), "number format");
    assert_eq!(picked(FILL_MENU, "B3"), Color::Rgb(0x00FFAA), "merged cells");
}

#[test]
fn a_drag_picks_where_it_ends_and_never_selects() {
    let mut h = two_formats();
    arm(&mut h, FILL_MENU);
    let (from, to) = (center(&h, "B7"), center(&h, "A1"));
    let halfway = from + (to - from) * 0.5;
    pointer(&mut h, vec![Event::PointerMoved(from), button(from, true), Event::PointerMoved(halfway)]);
    assert_eq!(selection(&h), "D4:E5");
    assert_eq!(runs(&h, "home.fillColor"), 2, "nothing is picked before the release");
    pointer(&mut h, vec![Event::PointerMoved(to), button(to, false)]);

    assert_eq!(selection(&h), "D4:E5");
    assert_eq!(style(&h, "E5").fill.fg, Color::Rgb(0x12AB34));
}

#[test]
fn letting_go_outside_the_cells_keeps_it_on() {
    let mut h = two_formats();
    arm(&mut h, FILL_MENU);
    let (from, outside) = (center(&h, "A1"), h.state().grid.rect.unwrap().left_top() + egui::vec2(3.0, -20.0));
    pointer(&mut h, vec![Event::PointerMoved(from), button(from, true), Event::PointerMoved(outside), button(outside, false)]);
    assert_eq!((selection(&h), runs(&h, "home.fillColor")), ("D4:E5".into(), 2));

    click(&mut h, "A1");
    assert_eq!(style(&h, "E5").fill.fg, Color::Rgb(0x12AB34));
}

#[test]
fn it_still_picks_with_a_dialog_that_leaves_the_grid_usable() {
    let mut h = two_formats();
    arm(&mut h, FILL_MENU);
    h.state_mut().open_dialog("find", json!({}));
    h.run_steps(3);
    click(&mut h, "A1");
    assert_eq!(style(&h, "E5").fill.fg, Color::Rgb(0x12AB34));
}

#[test]
fn a_cell_hidden_by_a_shape_is_not_picked() {
    let mut h = two_formats();
    h.state_mut().session.execute("insert.shape", json!({"kind": "rectangle", "at": "G4", "width": 150, "height": 80})).unwrap();
    h.state_mut().selected_object = None;
    h.run_steps(2);
    arm(&mut h, FILL_MENU);
    click(&mut h, "G5");
    assert_eq!(style(&h, "D4").fill.fg, Color::Rgb(0xFFFF00), "the shape hides G5");
    assert_eq!(selection(&h), "D4:E5");

    click(&mut h, "A1");
    assert_eq!(style(&h, "D4").fill.fg, Color::Rgb(0x12AB34), "it is still on");
}

#[test]
fn the_button_at_the_selection_corner_makes_room_for_picking() {
    let mut h = two_formats();
    h.state_mut().session.execute("range.setValues", json!({"range": "D4", "values": [[1, 2], [3, 4]]})).unwrap();
    h.run_steps(2);
    h.get_by_label("Quick Analysis (Ctrl+Q)");
    arm(&mut h, FILL_MENU);
    assert!(h.query_by_label("Quick Analysis (Ctrl+Q)").is_none());
}

#[test]
fn a_right_click_cancels() {
    for a1 in ["D4", "B7"] {
        let mut h = two_formats();
        arm(&mut h, FILL_MENU);
        let at = center(&h, a1);
        let secondary = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        pointer(&mut h, vec![Event::PointerMoved(at), secondary(true), secondary(false)]);
        assert!(h.state().grid.eyedropper.is_none(), "right-click on {a1}");
        press(&mut h, Key::Escape);
        click(&mut h, "A1");
        assert_eq!((selection(&h), runs(&h, "home.fillColor")), ("A1".into(), 2), "right-click on {a1}");
    }
}

#[test]
fn doing_something_else_turns_it_off() {
    for (what, command, params) in [
        ("another sheet", "home.insertSheet", json!({})),
        ("another selection", "selection.set", json!({"range": "B7:B8"})),
        ("Format Painter", "edit.formatPainter", json!({})),
        ("a pen", "draw.pen", json!({})),
    ] {
        let mut h = two_formats();
        arm(&mut h, FILL_MENU);
        h.get_by_label("Click a cell to pick its color, or press Esc to cancel");
        h.state_mut().run(command, params).unwrap();
        h.run_steps(2);
        assert!(h.state().grid.eyedropper.is_none(), "{what}");
        assert!(h.query_by_label("Click a cell to pick its color, or press Esc to cancel").is_none(), "{what}");
        click(&mut h, "A1");
        assert_eq!(runs(&h, "home.fillColor"), 2, "{what}: nothing is picked");
    }
}

#[test]
fn typing_turns_it_off() {
    let mut h = two_formats();
    arm(&mut h, FILL_MENU);
    h.input_mut().events.push(Event::Text("x".into()));
    h.run_steps(2);
    assert!(h.state().grid.eyedropper.is_none());
    press(&mut h, Key::Escape);
    click(&mut h, "A1");
    assert_eq!((selection(&h), runs(&h, "home.fillColor")), ("A1".into(), 2));
}

/// A protected cell refuses the typing, but the user is done with the eyedropper all the same.
#[test]
fn typing_on_a_locked_cell_turns_it_off() {
    let mut h = two_formats();
    h.state_mut().run("review.protectSheet", json!({"formatCells": true})).unwrap();
    arm(&mut h, FILL_MENU);
    h.input_mut().events.push(Event::Text("x".into()));
    h.run_steps(2);
    assert!(h.state().editor.is_none(), "the cell is locked");
    assert!(h.state().grid.eyedropper.is_none());
}

/// Typing in the Find dialog is not meant for the cells.
#[test]
fn typing_in_a_dialog_keeps_it_on() {
    let mut h = two_formats();
    arm(&mut h, FILL_MENU);
    h.state_mut().open_dialog("find", json!({}));
    h.run_steps(3);
    h.input_mut().events.push(Event::Text("x".into()));
    h.run_steps(2);
    assert!(h.state().grid.eyedropper.is_some());
}

/// Typing or Escape with the button still down: its release neither picks nor selects.
#[test]
fn a_held_click_can_be_cancelled() {
    let escape = |pressed| Event::Key { key: Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    for cancel in [vec![Event::Text("x".into())], vec![escape(true), escape(false)]] {
        let mut h = two_formats();
        arm(&mut h, FILL_MENU);
        let at = center(&h, "A1");
        pointer(&mut h, vec![Event::PointerMoved(at), button(at, true)]);
        pointer(&mut h, cancel.clone());
        pointer(&mut h, vec![button(at, false)]);
        assert!(h.state().grid.eyedropper.is_none() && h.state().editor.is_none(), "{cancel:?}");
        assert_eq!((selection(&h), runs(&h, "home.fillColor")), ("D4:E5".into(), 2), "{cancel:?}");
    }
}

#[test]
fn a_formula_shown_as_text_gives_its_own_color() {
    for (shows_formulas, picked) in [(false, 0xFF0000), (true, 0x0000FF)] {
        let mut h = sheet(&[
            ("cell.set", json!({"cell": "A1", "input": "=-1"})),
            ("home.numberFormat", json!({"range": "A1", "code": "0;[Red]0"})),
            ("home.fontColor", json!({"range": "A1", "color": "#0000FF"})),
            ("formulas.showFormulas", json!({"on": shows_formulas})),
        ]);
        arm(&mut h, FONT_MENU);
        click(&mut h, "A1");
        assert_eq!(style(&h, "D4").font.color, Color::Rgb(picked), "Show Formulas {shows_formulas}");
    }
}

#[test]
fn editing_the_page_header_turns_it_off() {
    let mut h = two_formats();
    h.state_mut().run("ui.eyedropper", json!({"color": "font"})).unwrap();
    assert!(h.state().grid.eyedropper.is_some());
    gridcraft_ui_egui::paper_view::start_editing(h.state_mut());
    h.run_steps(4);
    assert!(h.state().grid.hf_edit.is_some());
    assert!(h.state().grid.eyedropper.is_none());
}

/// The sheet it was started on is gone, and another one with the same selection took its place.
#[test]
fn deleting_the_sheet_turns_it_off() {
    let mut h = two_formats();
    h.state_mut().run("home.insertSheet", json!({})).unwrap();
    h.state_mut().run("sheet.activate", json!({"sheet": 0})).unwrap();
    h.run_steps(2);
    arm(&mut h, FILL_MENU);
    h.state_mut().run("home.deleteSheet", json!({"sheet": 0})).unwrap();
    h.state_mut().run("selection.set", json!({"range": "D4:E5"})).unwrap();
    h.run_steps(2);
    assert!(h.state().grid.eyedropper.is_none());
}

#[test]
fn the_command_takes_a_known_color_only() {
    let mut h = two_formats();
    assert_eq!(h.state_mut().run("ui.eyedropper", json!({"color": "fill"})), Ok(json!({"on": true})));
    for wrong in [json!({}), json!({"color": "border"}), json!({"color": 1})] {
        assert!(h.state_mut().run("ui.eyedropper", wrong).is_err());
    }
}

/// AutoSave keeps a pick an agent started inside the agent's folders, also when the person clicks.
#[test]
fn autosave_follows_who_turned_it_on() {
    let dir = std::env::temp_dir().join(format!("gridcraft-eyedropper-agent-{}", std::process::id()));
    let folder = dir.join("agents");
    std::fs::create_dir_all(&folder).unwrap();
    let roots = AutomationRoots::new(Some(&folder), Some(&folder)).unwrap();
    // Who turns it on, where the workbook is, whether AutoSave writes the color.
    for (name, agent, saves) in [("person.xlsx", None, true), ("agent.xlsx", roots.as_ref(), false), ("agents/inside.xlsx", roots.as_ref(), true)] {
        let mut h = two_formats();
        let path = dir.join(name);
        h.state_mut().run("file.saveAs", json!({"path": path})).unwrap();
        let saved = std::fs::read(&path).unwrap();
        h.state_mut().ui.autosave = true;
        confine(agent, || h.state_mut().run("ui.eyedropper", json!({"color": "fill"}))).unwrap();
        click(&mut h, "A1");
        assert_eq!(style(&h, "D4").fill, style(&h, "A1").fill, "{name}");
        h.state_mut().grid.last_autosave = f64::MIN;
        h.run_steps(2);
        assert_eq!(std::fs::read(&path).unwrap() != saved, saves, "{name}");
        assert_eq!(h.state().session.active().unwrap().is_dirty(), !saves, "{name}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A pick the sheet's protection refuses leaves the person's own changes theirs, also when the
/// zoom glides on in the same frame.
#[test]
fn a_refused_pick_is_nobodys_change() {
    let roots = AutomationRoots::none();
    let mut h = two_formats();
    h.state_mut().run("review.protectSheet", json!({})).unwrap();
    h.ctx.all_styles_mut(|s| s.animation_time = 0.1);
    confine(Some(&roots), || h.state_mut().run("ui.eyedropper", json!({"color": "fill"}))).unwrap();
    let at = center(&h, "A1");
    pointer(&mut h, vec![Event::PointerMoved(at), button(at, true)]);
    h.input_mut().events.push(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, 1.0),
        phase: TouchPhase::Move,
        modifiers: Modifiers::COMMAND,
        source: MouseWheelSource::Unknown,
    });
    h.step();
    let zoom = |h: &Harness| h.state().session.active().unwrap().wb.active().unwrap().zoom;
    let before = zoom(&h);
    h.input_mut().events.push(button(at, false));
    h.step();
    assert_ne!(zoom(&h), before, "the zoom changed in the frame of the pick");
    assert_eq!(runs(&h, "home.fillColor"), 2, "the pick was refused");
    assert!(h.state().grid.eyedropper.is_none() && h.state().session.active().unwrap().is_dirty());
    assert!(h.state().agent_changed.is_empty());
}
