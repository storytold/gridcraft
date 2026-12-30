//! IME composition at the grid level.
//!
//! With a CJK input method, the first keystroke of a composition must reach the input method,
//! not be written straight into the cell as raw text. The grid publishes `PlatformOutput::ime`
//! on every frame it owns keyboard input, so the OS delivers `ImeEvent`s; a `Commit` opens the
//! in-cell editor with the finished text. Plain ASCII keeps using `Event::Text` (no regression).

use egui::{Event, ImeEvent};
use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

/// A warmed harness over `session`, with the grid holding keyboard input on the active cell.
///
/// The suite pins a font set with no Han face, so the harness draws tofu for the CJK commit
/// text: these tests check input routing, not glyph coverage.
fn fixture_with(session: Session) -> Harness {
    let builder = crate::common::builder().allow_missing_glyphs().with_size(egui::vec2(1200.0, 800.0));
    crate::common::harness_with(builder, crate::common::app(session), 4)
}

/// A warmed harness over a blank workbook, with the grid holding keyboard input on `A1`.
fn fixture() -> Harness {
    fixture_with(crate::support::blank_session())
}

/// A protected sheet with `active` selected, optionally unlocking one cell first.
fn protected_session(active: &str, unlock: Option<&str>) -> Session {
    let mut s = Session::new();
    s.new_workbook();
    if let Some(cell) = unlock {
        s.execute("home.formatCells", json!({"range": cell, "style": {"protection": {"locked": false}}})).unwrap();
    }
    s.execute("review.protectSheet", json!({})).unwrap();
    s.execute("selection.set", json!({"cell": active})).unwrap();
    s
}

/// The text the in-cell editor currently holds, or `None` when no editor is open.
fn editor_text(h: &Harness) -> Option<String> {
    h.state().editor.as_ref().map(|ed| ed.text.clone())
}

/// The grid must request IME on every frame it owns keyboard input: winit applies
/// `set_ime_allowed` at the end of the frame, so requesting it in response to the first key is
/// already too late. The commit tests below only exercise the event handler and would still
/// pass with `request_grid_ime` removed, so this asserts the actual fix.
#[test]
fn grid_publishes_ime_request_before_the_first_keystroke() {
    let mut h = fixture();
    h.run_steps(1);
    let ime = h.output().platform_output.ime.as_ref().expect("the focused grid must request IME");
    assert!(matches!(ime.purpose, egui::IMEPurpose::Normal), "cell text is ordinary input");
    assert!(ime.rect.width() > 0.0 && ime.rect.height() > 0.0, "the IME rect must cover the active cell");
    assert_eq!(ime.cursor_rect.min, ime.rect.min, "the caret sits at the cell's start");
    assert!(ime.context_generation > 0, "egui 0.37 needs a non-zero IME context generation");
}

/// When a dialog takes the keyboard, `PlatformOutput` must stop advertising a grid IME owner.
/// The output is rebuilt each frame, so an early return is what turns IME off.
#[test]
fn grid_withholds_ime_request_when_it_does_not_own_keyboard_input() {
    let mut h = fixture();
    h.state_mut().message = Some(("GridCraft".into(), "busy".into()));
    h.run_steps(1);
    assert!(h.output().platform_output.ime.is_none(), "a message dialog must take IME ownership away from the grid");
}

/// A locked cell on a protected sheet cannot be edited, so inviting a composition there would
/// only produce text that `SheetApp::begin_edit` discards.
#[test]
fn locked_cell_on_a_protected_sheet_does_not_request_ime() {
    let mut h = fixture_with(protected_session("A1", None));
    h.run_steps(1);
    assert!(h.output().platform_output.ime.is_none(), "a composition on a locked cell is always refused");
}

/// The protection guard must not disable IME for cells that are still editable.
#[test]
fn unlocked_cell_on_a_protected_sheet_still_requests_ime() {
    let mut h = fixture_with(protected_session("C2", Some("C2")));
    h.run_steps(1);
    assert!(h.output().platform_output.ime.is_some(), "unlocked cells stay editable on a protected sheet");
}

/// `IMEOutput::rect` is in screen coordinates, while `Geo::cell_rect` is in logical ones; on a
/// right-to-left sheet the two differ, and the candidate window must follow the drawn cell.
#[test]
fn right_to_left_sheet_publishes_mirrored_ime_rects() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("view.rightToLeft", json!({"on": true})).unwrap();
    s.execute("selection.set", json!({"cell": "B2"})).unwrap();
    let mut h = fixture_with(s);
    h.run_steps(1);

    let geo = h.state().grid.geo.clone().expect("the grid has been drawn");
    let sheet = h.state().session.active().unwrap().wb.active().unwrap();
    let logical = geo.cell_rect(sheet, CellRef::parse("B2").unwrap());
    let expected = geo.mirror_rect(logical);
    assert!(geo.rtl, "the fixture must be right-to-left");
    assert!((expected.min.x - logical.min.x).abs() > 1.0, "the fixture must distinguish mirrored from logical x");

    let ime = h.output().platform_output.ime.as_ref().expect("the focused grid must request IME");
    assert!((ime.rect.min.x - expected.min.x).abs() < 0.01, "IME rect must use screen coordinates: got {:?}, expected {:?}", ime.rect, expected);
    assert!((ime.rect.max.x - expected.max.x).abs() < 0.01, "IME rect must use screen coordinates: got {:?}, expected {:?}", ime.rect, expected);
    assert!((ime.cursor_rect.min.x - ime.rect.min.x).abs() < 0.01, "the caret must sit at the mirrored cell's start");
}

/// A committed composition opens the editor with its text and leaves the caret after it.
#[test]
fn ime_commit_opens_editor_with_committed_text() {
    let mut h = fixture();
    h.input_mut().events.push(Event::Ime(ImeEvent::Commit("张".into())));
    h.run_steps(2);
    let ed = h.state().editor.as_ref().expect("an IME commit must open the in-cell editor");
    assert_eq!(ed.text, "张", "the committed text should seed the editor");
    assert_eq!(ed.caret, ed.text.chars().count(), "the caret should sit after the committed text");
}

/// A preedit is not text yet: it must not open the editor on its own, only the commit does.
#[test]
fn ime_preedit_does_not_seed_editor() {
    let mut h = fixture();
    h.input_mut().events.push(Event::Ime(ImeEvent::Preedit { text: "zh".into(), active_range_chars: Some(0..2) }));
    h.run_steps(2);
    assert!(h.state().editor.is_none(), "a preedit must not seed the editor on its own");
    h.input_mut().events.push(Event::Ime(ImeEvent::Commit("张".into())));
    h.run_steps(2);
    assert_eq!(editor_text(&h).as_deref(), Some("张"), "the commit after a preedit opens the editor");
}

/// Plain ASCII never composes, so `Event::Text` still seeds the editor exactly as before.
#[test]
fn ascii_text_still_seeds_editor_no_regression() {
    let mut h = fixture();
    h.input_mut().events.push(Event::Text("abc".into()));
    h.run_steps(2);
    assert_eq!(editor_text(&h).as_deref(), Some("abc"), "ASCII typing must still seed the editor");
}

/// What `a1` holds, as typed.
fn input(h: &Harness, a1: &str) -> String {
    h.state().session.active().unwrap().wb.active().unwrap().input_text(CellRef::parse(a1).unwrap())
}

/// A key's press and release.
fn key(key: egui::Key) -> [Event; 2] {
    let k = |pressed| Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    [k(true), k(false)]
}

/// Keys typed faster than the frames come all arrive in one: each goes where it would have gone
/// a frame at a time. The first one opens the editor and the next ones type into it; Enter ends
/// the cell and what was typed after it starts the next one.
#[test]
fn keys_typed_within_one_frame_land_in_order() {
    let mut h = fixture();
    h.input_mut().events.extend(["1", "5", "0"].map(|t| Event::Text(t.into())));
    h.run_steps(4);
    assert_eq!(editor_text(&h).as_deref(), Some("150"), "every key typed into the new edit");
    let mut typed: Vec<Event> = key(egui::Key::Enter).into();
    typed.extend([Event::Text("a".into()), Event::Text("b".into())]);
    typed.extend(key(egui::Key::Enter));
    typed.push(Event::Text("c".into()));
    h.input_mut().events.extend(typed);
    h.run_steps(8);
    assert_eq!((input(&h, "A1"), input(&h, "A2")), ("150".into(), "ab".into()), "the keys after Enter went to the next cell");
    assert_eq!(editor_text(&h).as_deref(), Some("c"), "and the keys after the second Enter to the third");
    assert_eq!(h.state().editor.as_ref().map(|ed| ed.cell.to_string()).as_deref(), Some("A3"));
}

/// A composition that goes on after Enter in the same frame belongs to the next cell: it neither
/// joins the cell Enter ended nor loses its first syllable.
#[test]
fn a_composition_typed_on_after_enter_starts_the_next_cell() {
    let mut h = fixture();
    let preedit = |t: &str| Event::Ime(ImeEvent::Preedit { text: t.into(), active_range_chars: None });
    let mut typed = vec![Event::Ime(ImeEvent::Commit("가".into())), preedit("나"), Event::Ime(ImeEvent::Commit("나".into()))];
    typed.extend(key(egui::Key::Enter));
    typed.extend([preedit("ㄷ"), preedit("다"), Event::Ime(ImeEvent::Commit("다".into())), preedit("라")]);
    h.input_mut().events.extend(typed);
    h.run_steps(8);
    assert_eq!(input(&h, "A1"), "가나", "Enter ended the first cell with what was typed before it");
    assert_eq!(editor_text(&h).as_deref(), Some("다라"), "the next cell has the syllables typed after it");
}

/// A browser gives a key's text before the key when its own text field doesn't have the focus:
/// Shift+Space then still selects the row and types no space, the text and its key read together.
#[test]
fn shift_space_whose_text_comes_first_types_nothing() {
    let mut h = fixture();
    let k = |pressed| Event::Key {
        key: egui::Key::Space,
        physical_key: Some(egui::Key::Space),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::SHIFT,
    };
    h.input_mut().events.extend([Event::Text(" ".into()), k(true), k(false)]);
    h.run_steps(4);
    assert!(h.state().editor.is_none(), "Shift+Space opened no edit");
}

/// A picture pasted after the key that ends an edit waits with the keys after that key: Esc, ↓ and
/// a pasted picture in one frame put the picture one row down, as one frame each would.
#[test]
fn a_picture_pasted_after_the_key_that_ends_an_edit_waits_its_turn() {
    let mut h = fixture();
    h.input_mut().events.push(Event::Text("x".into()));
    h.run_steps(2);
    assert_eq!(editor_text(&h).as_deref(), Some("x"));
    let mut typed: Vec<Event> = key(egui::Key::Escape).into();
    typed.extend(key(egui::Key::ArrowDown));
    typed.push(Event::PasteImage(std::sync::Arc::new(egui::ColorImage::new([4, 3], vec![egui::Color32::RED; 12]))));
    h.input_mut().events.extend(typed);
    h.run_steps(6);
    let sh = h.state().session.active().unwrap().wb.active().unwrap();
    let at: Vec<String> = sh.images.iter().map(|i| i.anchor.cell.a1()).collect();
    assert_eq!(at, ["A2"], "the picture went where ↓ led");
}

/// Enter held over to the next frame goes the way it was pressed: an unshifted Enter typed after ←
/// in one frame, in an edit opened with F2, moves down even with Shift down by the next frame.
#[test]
fn enter_held_over_to_the_next_frame_goes_the_way_it_was_pressed() {
    let mut s = crate::support::blank_session();
    s.execute("selection.set", json!({"cell": "B2"})).unwrap();
    let mut h = fixture_with(s);
    h.input_mut().events.extend(key(egui::Key::F2));
    h.run_steps(2);
    h.input_mut().events.push(Event::Text("x".into()));
    h.run_steps(2);
    let mut typed: Vec<Event> = key(egui::Key::ArrowLeft).into();
    typed.extend(key(egui::Key::Enter));
    h.input_mut().events.extend(typed);
    h.step();
    h.input_mut().events.push(Event::ModifiersChanged(egui::Modifiers::SHIFT));
    h.run_steps(4);
    h.input_mut().events.push(Event::ModifiersChanged(egui::Modifiers::NONE));
    h.run_steps(1);
    assert_eq!(input(&h, "B2"), "x", "Enter ended the edit");
    assert_eq!(h.state().session.active().unwrap().selection.active, CellRef::parse("B3").unwrap(), "and went down, as it was pressed");
}

/// The key typed in the frame after an edit began, or after the grid took the keyboard back,
/// goes where it leads and the keys after it follow: Tab, Shift+Tab and the arrows typed then
/// moved egui's focus to another widget instead, and what came next was lost.
#[test]
fn keys_typed_one_frame_each_after_an_edit_began_go_their_way() {
    let mut h = fixture();
    let k = |key: egui::Key, modifiers: egui::Modifiers| {
        let e = |pressed| Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers };
        vec![e(true), e(false)]
    };
    let text = |t: &str| vec![Event::Text(t.into())];
    let (none, shift) = (egui::Modifiers::NONE, egui::Modifiers::SHIFT);
    let frames = [
        text("t"),
        k(egui::Key::Tab, none),
        text("u"),
        k(egui::Key::Tab, shift),
        k(egui::Key::ArrowDown, none),
        text("v"),
        k(egui::Key::ArrowRight, none),
        text("w"),
    ];
    for frame in frames {
        h.input_mut().events.extend(frame);
        h.step();
    }
    h.run_steps(4);
    let typed: Vec<String> = ["A1", "B1", "A2"].map(|c| input(&h, c)).into();
    assert_eq!(typed, ["t", "u", "v"], "each key went to the cell it was typed for");
    assert_eq!(
        h.state().editor.as_ref().map(|ed| (ed.cell.to_string(), ed.text.clone())),
        Some(("B2".into(), "w".into())),
        "and the last one started B2"
    );
}

/// What is typed into the formula bar and the Tab or Enter that ends it, typed within one frame,
/// go in once: the cell takes the text and the key after the end starts the next cell. The grid,
/// drawn after the bar, acted on the frame's keys again (`=1+1`, Tab, `z` left B1 open with
/// `=1+1z`), and keys typed as the bar's edit began went to the grid instead.
#[test]
fn keys_that_end_a_formula_bar_edit_go_in_once() {
    for (end, next) in [(egui::Key::Tab, "B1"), (egui::Key::Enter, "A2")] {
        for wait in [2, 0] {
            let mut h = fixture();
            h.state_mut().begin_edit(None, true);
            h.run_steps(wait);
            let mut typed: Vec<Event> = ["=", "1", "+", "1"].map(|t| Event::Text(t.into())).into();
            typed.extend(key(end));
            typed.push(Event::Text("z".into()));
            h.input_mut().events.extend(typed);
            h.run_steps(6);
            let after = format!("{end:?} after {wait} frames");
            assert_eq!(input(&h, "A1"), "=1+1", "{after}: the bar's text went into A1");
            assert_eq!(
                h.state().editor.as_ref().map(|ed| (ed.cell.to_string(), ed.text.clone())),
                Some((next.into(), "z".into())),
                "{after}: the key after it started {next}"
            );
        }
    }
}

/// The keys typed in the frame the formula bar is clicked in go into it: the click began the edit
/// in the bar and nothing took them (`=1+1` typed with the click left `1+1` in the cell).
#[test]
fn keys_typed_with_the_click_on_the_formula_bar_go_into_it() {
    let mut h = fixture();
    let at = gridcraft_ui_egui::formula_bar::BarLayout::get(&h.ctx).field.center();
    let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.input_mut().events.extend([Event::PointerMoved(at), button(true)]);
    h.step();
    let mut typed = vec![button(false)];
    typed.extend(["=", "1", "+", "1"].map(|t| Event::Text(t.into())));
    typed.extend(key(egui::Key::Tab));
    typed.push(Event::Text("z".into()));
    h.input_mut().events.extend(typed);
    h.run_steps(8);
    assert_eq!(input(&h, "A1"), "=1+1", "the keys typed with the click went into the bar");
    assert_eq!(
        h.state().editor.as_ref().map(|ed| (ed.cell.to_string(), ed.text.clone())),
        Some(("B1".into(), "z".into())),
        "and the key after Tab started B1"
    );
}

/// The letters typed right after F2, in one frame, go into the cell F2 opened: the grid took the
/// first as one that starts an edit, and it replaced what the cell held (`abc`, F2, `Z` left `Z`).
#[test]
fn keys_typed_with_the_key_that_opens_an_edit_go_into_it() {
    let mut s = crate::support::blank_session();
    s.execute("cell.set", json!({"cell": "A1", "input": "abc"})).unwrap();
    let mut h = fixture_with(s);
    let mut typed: Vec<Event> = key(egui::Key::F2).into();
    typed.extend([Event::Text("Z".into()), Event::Text("W".into())]);
    typed.extend(key(egui::Key::Enter));
    h.input_mut().events.extend(typed);
    h.run_steps(6);
    assert_eq!(input(&h, "A1"), "abcZW", "the letters went after what A1 held");
}

/// A key typed twice in a frame is acted on once: the second Backspace opened B1, and the letter
/// after it goes in there. Held from the first Backspace, which cleared A1:B1, ArrowRight and
/// Backspace ran again in B1's editor, which left B1 empty and put the letter over what C1 held.
#[test]
fn a_key_typed_twice_in_a_frame_is_acted_on_once() {
    let mut s = crate::support::blank_session();
    s.execute("cell.set", json!({"cell": "C1", "input": "keep"})).unwrap();
    s.execute("selection.set", json!({"range": "A1:B1"})).unwrap();
    let mut h = fixture_with(s);
    let mut typed: Vec<Event> = key(egui::Key::Backspace).into();
    typed.extend(key(egui::Key::ArrowRight));
    typed.extend(key(egui::Key::Backspace));
    typed.push(Event::Text("X".into()));
    typed.extend(key(egui::Key::Enter));
    h.input_mut().events.extend(typed);
    h.run_steps(8);
    assert_eq!((input(&h, "B1"), input(&h, "C1")), ("X".into(), "keep".into()));
}

/// Ctrl+; puts today's date in an edit, and the `;` a system may type with it stays out of it
/// (Windows and Linux, where Ctrl+; is one of the ribbon's shortcuts).
#[test]
fn the_text_typed_with_ctrl_semicolon_stays_out_of_its_edit() {
    let mut h = fixture();
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    let k = |pressed| Event::Key { key: egui::Key::Semicolon, physical_key: Some(egui::Key::Semicolon), pressed, repeat: false, modifiers: ctrl };
    h.input_mut().events.extend([k(true), Event::Text(";".into()), k(false)]);
    h.run_steps(4);
    let text = editor_text(&h).expect("Ctrl+; opened an edit");
    assert!(!text.is_empty() && !text.contains(';'), "{text}");
}

/// Letters typed in the frame of a shortcut that types its own character go with that character:
/// after Alt+= they don't change AutoSum's formula, and after Shift+Space, which selects the row,
/// they don't start an edit in the next frame.
#[test]
fn letters_typed_with_a_shortcuts_own_text_go_with_it() {
    let mut s = crate::support::blank_session();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1], [2]]})).unwrap();
    s.execute("selection.set", json!({"cell": "A3"})).unwrap();
    let mut h = fixture_with(s);
    let alt_equals =
        Event::Key { key: egui::Key::Equals, physical_key: Some(egui::Key::Equals), pressed: true, repeat: false, modifiers: egui::Modifiers::ALT };
    h.input_mut().events.extend([alt_equals, Event::Text("=".into()), Event::Text("x".into())]);
    h.run_steps(4);
    assert_eq!(editor_text(&h).as_deref(), Some("=SUM(A1:A2)"), "Alt+=");
    let mut h = fixture();
    let space = |pressed| Event::Key {
        key: egui::Key::Space,
        physical_key: Some(egui::Key::Space),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::SHIFT,
    };
    h.input_mut().events.extend([space(true), Event::Text(" ".into()), space(false), Event::Text("x".into())]);
    h.run_steps(4);
    assert!(h.state().editor.is_none(), "Shift+Space started an edit with {:?}", editor_text(&h));
}

/// A paste typed in the frame of a Space that toggles a checkbox goes in at once, on the sheet it
/// was typed on: no edit began, yet it waited for the next frame and went to the sheet brought
/// forward meanwhile.
#[test]
fn a_paste_typed_with_a_checkbox_space_goes_in_at_once() {
    let mut s = crate::support::blank_session();
    s.execute("home.insertSheet", json!({})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    s.execute("cell.set", json!({"cell": "B2", "input": "FALSE"})).unwrap();
    s.execute("insert.checkbox", json!({"range": "B2"})).unwrap();
    s.execute("selection.set", json!({"cell": "B2"})).unwrap();
    let mut h = fixture_with(s);
    let space = |pressed| Event::Key {
        key: egui::Key::Space,
        physical_key: Some(egui::Key::Space),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    h.input_mut().events.extend([space(true), Event::Text(" ".into()), space(false), Event::Paste("pasted".into())]);
    h.step();
    h.state_mut().session.execute("sheet.activate", json!({"sheet": 1})).unwrap();
    h.run_steps(4);
    let wb = &h.state().session.active().unwrap().wb;
    let at = |sheet: usize, a1: &str| wb.sheet(sheet).unwrap().input_text(CellRef::parse(a1).unwrap());
    assert_eq!((at(0, "B2"), at(1, "A1"), at(1, "B2")), ("pasted".into(), String::new(), String::new()));
}

/// A paste held for a later frame takes the HTML the clipboard had along with its text, not what a
/// copy made meanwhile put there: the same text with another number behind it doesn't give the
/// cell that number. `a`, Enter and a paste typed in one frame paste into A2 two frames later.
#[test]
fn a_held_paste_takes_the_html_it_came_with() {
    let html = |n: u32| format!(r#"<table><tr><td x:num="{n}">Rp10,000.00</td></tr></table>"#);
    let clipboard = std::sync::Arc::new(std::sync::Mutex::new(html(10000)));
    let read = clipboard.clone();
    let services = gridcraft_ui_egui::Services { paste_html: Some(Box::new(move || Some(read.lock().unwrap().clone()))), ..Default::default() };
    let builder = crate::common::builder().allow_missing_glyphs().with_size(egui::vec2(1200.0, 800.0));
    let mut h = crate::common::harness_with(builder, crate::common::prepare(SheetApp::new(crate::support::blank_session(), services)), 4);
    let mut typed = vec![Event::Text("a".into())];
    typed.extend(key(egui::Key::Enter));
    typed.push(Event::Paste("Rp10,000.00".into()));
    h.input_mut().events.extend(typed);
    h.step();
    *clipboard.lock().unwrap() = html(20000);
    h.run_steps(6);
    let value = h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse("A2").unwrap());
    assert_eq!((input(&h, "A1"), value), ("a".into(), gridcraft_engine::core::Value::number(10000.0)));
}

/// A paste of the same text typed after a held one takes the HTML the clipboard has by then, not the
/// held one's: `a` and a paste in one frame, Enter and a paste in the next, after another copy.
#[test]
fn a_paste_after_a_held_one_takes_its_own_html() {
    let html = |n: u32| format!(r#"<table><tr><td x:num="{n}">Rp10,000.00</td></tr></table>"#);
    let clipboard = std::sync::Arc::new(std::sync::Mutex::new(html(10000)));
    let read = clipboard.clone();
    let services = gridcraft_ui_egui::Services { paste_html: Some(Box::new(move || Some(read.lock().unwrap().clone()))), ..Default::default() };
    let builder = crate::common::builder().allow_missing_glyphs().with_size(egui::vec2(1200.0, 800.0));
    let mut h = crate::common::harness_with(builder, crate::common::prepare(SheetApp::new(crate::support::blank_session(), services)), 4);
    h.input_mut().events.extend([Event::Text("a".into()), Event::Paste("Rp10,000.00".into())]);
    h.step();
    *clipboard.lock().unwrap() = html(20000);
    let mut typed: Vec<Event> = key(egui::Key::Enter).into();
    typed.push(Event::Paste("Rp10,000.00".into()));
    h.input_mut().events.extend(typed);
    h.run_steps(6);
    let value = h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse("A2").unwrap());
    assert_eq!((input(&h, "A1"), value), ("aRp10,000.00".into(), gridcraft_engine::core::Value::number(20000.0)));
}

/// Keys typed within one frame after a shortcut that opens an edit are the edit's: Ctrl+; puts the
/// date in it, and the Enter, Esc or paste after it act there. They were dropped with the text the
/// shortcut types itself.
#[test]
fn keys_typed_with_a_shortcut_that_opens_an_edit_go_into_it() {
    let shortcut = || {
        let k = |pressed| Event::Key {
            key: egui::Key::Semicolon,
            physical_key: Some(egui::Key::Semicolon),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        // Some browsers send the text of the key too: it types nothing.
        vec![k(true), Event::Text(";".into()), k(false)]
    };
    let with = |after: Vec<Event>| {
        let mut h = fixture();
        h.input_mut().events.extend(shortcut().into_iter().chain(after));
        h.run_steps(6);
        h
    };
    let date = editor_text(&with(vec![])).expect("the date in an open edit");
    assert!(!date.contains(';') && date.chars().any(|c| c.is_ascii_digit()), "{date}");
    let h = with(key(egui::Key::Enter).into());
    assert!(editor_text(&h).is_none() && !input(&h, "A1").is_empty(), "Enter put the date in");
    assert_eq!(h.state().session.active().unwrap().selection.active, CellRef::parse("A2").unwrap(), "and went down");
    let h = with(key(egui::Key::Escape).into());
    assert!(editor_text(&h).is_none() && input(&h, "A1").is_empty(), "Esc left the cell as it was");
    let h = with(vec![Event::Paste("x".into())]);
    assert_eq!(editor_text(&h), Some(format!("{date}x")), "a paste goes in after the date");
}

/// `=PY` and Tab start Python code; Esc after them ends it, and what is typed next, in the same
/// frame too, begins the cell.
#[test]
fn a_letter_typed_after_the_esc_that_ends_python_code_begins_the_cell() {
    let mut h = fixture();
    let mut typed: Vec<Event> = ["=", "P", "Y"].map(|t| Event::Text(t.into())).into();
    typed.extend(key(egui::Key::Tab));
    typed.extend(key(egui::Key::Escape));
    typed.push(Event::Text("x".into()));
    h.input_mut().events.extend(typed);
    h.run_steps(8);
    assert_eq!(editor_text(&h).as_deref(), Some("x"));
    assert!(!h.state().editor.as_ref().unwrap().python);
}
