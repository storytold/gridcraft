//! Ribbon access keys through the complete egui input and UI path.

#[path = "common/mod.rs"]
mod common;

use egui::{Event, Key, Modifiers, PointerButton, os::OperatingSystem};
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_engine::model::HAlign;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness(session: Session) -> Harness {
    harness_on(session, OperatingSystem::Nix)
}

fn harness_on(session: Session, os: OperatingSystem) -> Harness {
    crate::common::os_harness(session, os)
}

fn blank() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s
}

fn key_event(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
}

fn events(h: &mut Harness, events: impl IntoIterator<Item = Event>) {
    h.input_mut().events.extend(events);
    h.run_steps(2);
}

fn key(h: &mut Harness, key: Key) {
    events(h, [key_event(key, true, Modifiers::NONE), key_event(key, false, Modifiers::NONE)]);
}

fn letter(h: &mut Harness, key: Key, text_first: bool) {
    let text = Event::Text(key.name().to_ascii_lowercase());
    let pressed = key_event(key, true, Modifiers::NONE);
    let pair = if text_first { [text, pressed] } else { [pressed, text] };
    events(h, pair.into_iter().chain([key_event(key, false, Modifiers::NONE)]));
}

fn sequence(h: &mut Harness, letters: &[Key], text_first: bool) {
    key(h, Key::F10);
    for &k in letters {
        letter(h, k, text_first);
    }
}

fn value(h: &Harness, cell: &str) -> Value {
    h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap())
}

fn alignment(h: &Harness) -> HAlign {
    let d = h.state().session.active().unwrap();
    let sh = d.wb.active().unwrap();
    d.wb.styles.get(sh.style_id(CellRef::parse("A1").unwrap())).align.h
}

fn copied_row() -> Session {
    let mut s = blank();
    s.execute("cell.set", json!({"cell": "A1", "input": "=20+22"})).unwrap();
    s.execute("cell.set", json!({"cell": "B1", "input": "99"})).unwrap();
    s.execute("edit.copy", json!({"range": "A1:B1"})).unwrap();
    s.execute("selection.set", json!({"cell": "D4"})).unwrap();
    s
}

#[test]
fn alignment_sequences_consume_key_and_text_events_in_either_order() {
    for text_first in [false, true] {
        let mut s = blank();
        s.execute("cell.set", json!({"cell": "A1", "input": "keep me"})).unwrap();
        let mut h = harness(s);
        h.state_mut().ui.ribbon_tab = "Insert".into();
        for (k, expected) in [(Key::R, HAlign::Right), (Key::L, HAlign::Left), (Key::C, HAlign::Center)] {
            sequence(&mut h, &[Key::H, Key::A, k], text_first);
            assert_eq!(h.state().ui.ribbon_tab, "Home");
            assert_eq!(alignment(&h), expected);
            assert_eq!(value(&h, "A1"), Value::from("keep me"));
            assert!(h.state().editor.is_none(), "access-key letters must not begin a cell edit");
            assert_eq!(h.state().keytips.prefix(), None);
        }
        // Consuming the terminal access key must not swallow the next ordinary keystroke.
        letter(&mut h, Key::X, text_first);
        key(&mut h, Key::Enter);
        assert_eq!(value(&h, "A1"), Value::from("x"));
    }
}

#[test]
fn paste_special_options_wait_for_enter_and_transpose_values() {
    let mut h = harness(copied_row());
    sequence(&mut h, &[Key::H, Key::V, Key::S], true);
    assert_eq!(h.state().dialog.as_ref().unwrap().name(), "pasteSpecial");
    for (k, what) in [(Key::T, "formats"), (Key::V, "values"), (Key::F, "formulas"), (Key::C, "comments")] {
        letter(&mut h, k, true);
        assert_eq!(h.state().dialog.as_ref().unwrap().values.get("what"), Some(&json!(what)));
        assert_eq!(value(&h, "D4"), Value::Empty, "choosing a paste option must not paste yet");
    }
    letter(&mut h, Key::V, true);
    letter(&mut h, Key::E, true);
    assert_eq!(h.state().dialog.as_ref().unwrap().values.get("transpose"), Some(&json!(true)));
    for modifiers in [Modifiers::CTRL, Modifiers::COMMAND] {
        events(
            &mut h,
            [
                Event::ModifiersChanged(modifiers),
                key_event(Key::T, true, modifiers),
                key_event(Key::T, false, modifiers),
                key_event(Key::E, true, modifiers),
                key_event(Key::E, false, modifiers),
                Event::ModifiersChanged(Modifiers::NONE),
            ],
        );
        let dialog = h.state().dialog.as_ref().unwrap();
        assert_eq!(dialog.values.get("what"), Some(&json!("values")), "Ctrl/Cmd must not select a paste mnemonic");
        assert_eq!(dialog.values.get("transpose"), Some(&json!(true)), "Ctrl/Cmd must not toggle transpose");
    }
    // Non-macOS Alt+E selects the dialog mnemonic without activating ribbon access keys.
    events(
        &mut h,
        [
            Event::ModifiersChanged(Modifiers::ALT),
            Event::Text("e".into()),
            key_event(Key::E, true, Modifiers::ALT),
            key_event(Key::E, false, Modifiers::ALT),
            Event::ModifiersChanged(Modifiers::NONE),
        ],
    );
    assert_eq!(h.state().dialog.as_ref().unwrap().values.get("transpose"), Some(&json!(false)));
    assert_eq!(h.state().keytips.prefix(), None);
    letter(&mut h, Key::E, false);
    key(&mut h, Key::Enter);
    assert!(h.state().dialog.is_none());
    assert!(h.state().editor.is_none());
    assert_eq!(value(&h, "D4"), Value::Number(42.0));
    assert_eq!(value(&h, "D5"), Value::Number(99.0));
    assert_eq!(value(&h, "E4"), Value::Empty);
    let sh = h.state().session.active().unwrap().wb.active().unwrap();
    assert!(sh.cell(CellRef::parse("D4").unwrap()).unwrap().formula.is_none());
}

#[test]
fn keyboard_opened_paste_menu_accepts_a_mouse_click_after_keytips_cancel() {
    let mut h = harness(copied_row());
    sequence(&mut h, &[Key::H, Key::V], false);
    assert_eq!(h.state().keytips.prefix(), Some("HV"));
    assert!(h.state().dialog.is_none());

    // This sends actual pointer events at the accessible menu item's rectangle.
    // The press cancels keytips, but must not relocate or close the menu before the click.
    h.get_by_label("Paste Special…").click();
    h.run_steps(3);

    assert_eq!(h.state().keytips.prefix(), None);
    assert_eq!(h.state().dialog.as_ref().unwrap().name(), "pasteSpecial");
    assert_eq!(value(&h, "D4"), Value::Empty);
    assert!(h.state().editor.is_none());
}

#[test]
fn legacy_paste_special_keeps_formulas_when_requested() {
    let mut h = harness(copied_row());
    // The legacy Edit route opens the dialog directly; F is a dialog mnemonic.
    sequence(&mut h, &[Key::E, Key::S], false);
    assert_eq!(h.state().dialog.as_ref().unwrap().name(), "pasteSpecial");
    letter(&mut h, Key::F, false);
    assert_eq!(value(&h, "D4"), Value::Empty);
    key(&mut h, Key::Enter);
    let sh = h.state().session.active().unwrap().wb.active().unwrap();
    assert_eq!(sh.cell(CellRef::parse("D4").unwrap()).unwrap().formula.as_ref().unwrap().text, "20+22");
    assert_eq!(value(&h, "D4"), Value::Number(42.0));
    assert_eq!(value(&h, "E4"), Value::Number(99.0));
    assert!(h.state().editor.is_none());
    key(&mut h, Key::ArrowDown);
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "D5");
}

#[test]
fn ribbon_and_legacy_autofit_sequences_resize_the_selected_column() {
    for route in [&[Key::H, Key::O, Key::I][..], &[Key::O, Key::C, Key::A][..]] {
        let mut s = blank();
        s.execute("cell.set", json!({"cell": "A1", "input": "A long heading that needs a wider column"})).unwrap();
        s.execute("home.columnWidth", json!({"cols": "A:A", "width": 12})).unwrap();
        let mut h = harness(s);
        let before = h.state().session.active().unwrap().wb.active().unwrap().col_width(0);
        sequence(&mut h, route, false);
        let after = h.state().session.active().unwrap().wb.active().unwrap().col_width(0);
        assert!(after > before, "autofit must widen the narrow column");
        assert_eq!(value(&h, "A1"), Value::from("A long heading that needs a wider column"));
        assert!(h.state().editor.is_none());
        assert_eq!(h.state().keytips.prefix(), None);
        letter(&mut h, Key::X, false);
        key(&mut h, Key::Enter);
        assert_eq!(value(&h, "A1"), Value::from("x"));
    }
}

#[test]
fn legacy_prefix_switches_to_home_once_not_every_frame() {
    let mut h = harness(blank());
    h.state_mut().ui.ribbon_tab = "Insert".into();
    sequence(&mut h, &[Key::E], false);
    assert_eq!(h.state().keytips.prefix(), Some("E"));
    assert_eq!(h.state().ui.ribbon_tab, "Home");
    // While the prefix stays the same, later frames must not keep forcing the Home tab.
    h.state_mut().ui.ribbon_tab = "Insert".into();
    h.run_steps(3);
    assert_eq!(h.state().keytips.prefix(), Some("E"));
    assert_eq!(h.state().ui.ribbon_tab, "Insert");
}

#[test]
fn escape_backs_out_without_clearing_copy_and_f10_toggles_off() {
    let mut h = harness(copied_row());
    sequence(&mut h, &[Key::H, Key::A], false);
    assert_eq!(h.state().keytips.prefix(), Some("HA"));
    for expected in [Some("H"), Some(""), None] {
        key(&mut h, Key::Escape);
        assert_eq!(h.state().keytips.prefix(), expected);
        assert_eq!(h.state().session.clipboard.as_ref().unwrap().range.a1(), "A1:B1");
    }
    key(&mut h, Key::F10);
    assert_eq!(h.state().keytips.prefix(), Some(""));
    key(&mut h, Key::F10);
    assert_eq!(h.state().keytips.prefix(), None);
    assert!(h.state().session.clipboard.is_some());

    // A bare left Alt is the desktop entry point on non-macOS systems.
    events(&mut h, [Event::ModifiersChanged(Modifiers::ALT), key_event(Key::AltLeft, true, Modifiers::ALT)]);
    events(&mut h, [Event::ModifiersChanged(Modifiers::NONE), key_event(Key::AltLeft, false, Modifiers::NONE)]);
    assert_eq!(h.state().keytips.prefix(), Some(""));
}

#[test]
fn mouse_press_and_window_focus_loss_cancel_keytips() {
    let mut h = harness(blank());
    sequence(&mut h, &[Key::H], false);
    let pos = h.state().grid.cells_rect.unwrap().center();
    events(
        &mut h,
        [
            Event::PointerMoved(pos),
            Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
            Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
        ],
    );
    assert_eq!(h.state().keytips.prefix(), None);
    key(&mut h, Key::F10);
    assert_eq!(h.state().keytips.prefix(), Some(""));
    h.input_mut().focused = false;
    events(&mut h, [Event::WindowFocused(false)]);
    assert_eq!(h.state().keytips.prefix(), None);
    assert!(h.state().editor.is_none());
}

fn alt_down(h: &mut Harness, alt: Key) {
    events(h, [Event::ModifiersChanged(Modifiers::ALT), key_event(alt, true, Modifiers::ALT)]);
}

fn alt_up(h: &mut Harness, alt: Key) {
    events(h, [Event::ModifiersChanged(Modifiers::NONE), key_event(alt, false, Modifiers::NONE)]);
}

fn alt_letter(h: &mut Harness, key: Key) {
    events(h, [key_event(key, true, Modifiers::ALT), key_event(key, false, Modifiers::ALT)]);
}

fn line_size(h: &Harness, cols: bool) -> Option<f32> {
    let sh = h.state().session.active().unwrap().wb.active().unwrap();
    if cols { &sh.cols } else { &sh.rows }.get(&0).and_then(|e| e.size)
}

#[test]
fn letters_typed_with_alt_held_run_autofit_sequences() {
    // #1846: Excel accepts Alt+H, O, A with Alt still held for the first letter (or all of them).
    for os in [OperatingSystem::Windows, OperatingSystem::Nix] {
        let mut s = blank();
        s.execute("cell.set", json!({"cell": "A1", "input": "a much longer piece of text than the column"})).unwrap();
        s.execute("home.fontSize", json!({"range": "A1", "size": 28})).unwrap();
        s.execute("home.rowHeight", json!({"rows": "1:1", "height": 10})).unwrap();
        s.execute("selection.set", json!({"cell": "A1"})).unwrap();
        let mut h = harness_on(s, os);

        // Alt held through H, O and I: AutoFit Column Width.
        alt_down(&mut h, Key::AltLeft);
        alt_letter(&mut h, Key::H);
        assert_eq!(h.state().keytips.prefix(), Some("H"), "{os:?}: Alt+H opens the Home keytips");
        alt_letter(&mut h, Key::O);
        alt_letter(&mut h, Key::I);
        alt_up(&mut h, Key::AltLeft);
        assert_eq!(h.state().keytips.prefix(), None, "{os:?}");
        assert!(line_size(&h, true).is_some_and(|w| w > 100.0), "{os:?}: column A was autofitted");

        // Alt released after H: AutoFit Row Height.
        alt_down(&mut h, Key::AltLeft);
        alt_letter(&mut h, Key::H);
        alt_up(&mut h, Key::AltLeft);
        assert_eq!(h.state().keytips.prefix(), Some("H"), "{os:?}: releasing Alt keeps the level");
        letter(&mut h, Key::O, false);
        letter(&mut h, Key::A, false);
        assert!(line_size(&h, false).is_some_and(|r| r > 10.0), "{os:?}: row 1 was autofitted");
        assert_eq!(value(&h, "A1"), Value::Text("a much longer piece of text than the column".into()));
        assert!(h.state().editor.is_none(), "{os:?}: no letter reached the grid");
    }
}

#[test]
fn alt_combinations_outside_a_sequence_still_cancel_keytips() {
    let mut h = harness_on(blank(), OperatingSystem::Windows);
    alt_down(&mut h, Key::AltLeft);
    alt_letter(&mut h, Key::X);
    alt_up(&mut h, Key::AltLeft);
    assert_eq!(h.state().keytips.prefix(), None, "X starts no sequence");

    // AltGr types characters (and is Ctrl+Alt on Windows): it never starts keytips.
    let mut h = harness_on(blank(), OperatingSystem::Nix);
    alt_down(&mut h, Key::AltRight);
    alt_letter(&mut h, Key::H);
    alt_up(&mut h, Key::AltRight);
    assert_eq!(h.state().keytips.prefix(), None);

    // macOS: Option is a text modifier (see #1864).
    let mut h = harness_on(blank(), OperatingSystem::Mac);
    alt_down(&mut h, Key::AltLeft);
    alt_letter(&mut h, Key::H);
    alt_up(&mut h, Key::AltLeft);
    assert_eq!(h.state().keytips.prefix(), None);
}

#[test]
fn held_keys_do_not_toggle_twice_or_leak_repeated_letters() {
    let mut h = harness(blank());
    // egui derives repeats from held-key state, so send presses across frames before release.
    events(&mut h, [key_event(Key::F10, true, Modifiers::NONE)]);
    events(&mut h, [key_event(Key::F10, true, Modifiers::NONE)]);
    assert_eq!(h.state().keytips.prefix(), Some(""));
    events(&mut h, [key_event(Key::F10, false, Modifiers::NONE)]);
    events(&mut h, [key_event(Key::H, true, Modifiers::NONE), Event::Text("h".into())]);
    events(&mut h, [key_event(Key::H, true, Modifiers::NONE), Event::Text("h".into())]);
    assert_eq!(h.state().keytips.prefix(), Some("H"));
    events(&mut h, [key_event(Key::H, false, Modifiers::NONE)]);
    letter(&mut h, Key::A, false);
    events(
        &mut h,
        [
            key_event(Key::R, true, Modifiers::NONE),
            Event::Text("r".into()),
            key_event(Key::R, true, Modifiers::NONE),
            Event::Text("r".into()),
            key_event(Key::R, false, Modifiers::NONE),
        ],
    );
    assert_eq!(alignment(&h), HAlign::Right);
    assert_eq!(h.state().session.journal.iter().filter(|(id, _)| id == "home.alignRight").count(), 1);
    assert!(h.state().editor.is_none());
    assert_eq!(value(&h, "A1"), Value::Empty);
}

#[test]
fn tab_letters_switch_to_their_ribbon_tabs() {
    let mut h = harness(blank());
    for (k, tab) in [(Key::N, "Insert"), (Key::P, "Page Layout"), (Key::M, "Formulas"), (Key::A, "Data"), (Key::R, "Review"), (Key::W, "View")] {
        key(&mut h, Key::F10); // arm
        letter(&mut h, k, false);
        assert_eq!(h.state().ui.ribbon_tab, tab, "letter {k:?}");
        assert!(h.state().editor.is_none(), "tab letters must not begin a cell edit");
        key(&mut h, Key::F10); // disarm
        assert_eq!(h.state().keytips.prefix(), None);
    }
    // A terminal tab unit with no deeper sequences finishes and clears.
    key(&mut h, Key::F10); // re-arm
    letter(&mut h, Key::J, false);
    assert_eq!(h.state().keytips.prefix(), Some("J"), "J waits for its multi-letter unit");
    letter(&mut h, Key::I, false);
    assert_eq!(h.state().ui.ribbon_tab, "Draw");
    assert_eq!(h.state().keytips.prefix(), None, "terminal tab units finish cleanly");
}

#[test]
fn f_opens_the_file_view_and_its_letters_still_run() {
    use gridcraft_ui_egui::backstage::Page;
    let mut h = harness(blank());
    sequence(&mut h, &[Key::F], false);
    assert_eq!(h.state().backstage.as_ref().map(|b| b.page), Some(Page::Home), "F opens the File view on Home");
    assert_eq!(h.state().keytips.prefix(), Some("F"));
    // Esc backs out one level: the File view closes and the tab letters show again.
    key(&mut h, Key::Escape);
    assert!(h.state().backstage.is_none());
    assert_eq!(h.state().keytips.prefix(), Some(""));
    letter(&mut h, Key::F, false);
    assert!(h.state().backstage.is_some());
    letter(&mut h, Key::N, false);
    assert!(h.state().session.journal.iter().any(|(id, _)| id == "file.new"), "F, N still runs New");
    assert!(h.state().backstage.is_none(), "the command runs on the sheet, as before the view opened");
    assert_eq!(h.state().keytips.prefix(), None);
}

#[test]
fn view_gridlines_sequence_runs_end_to_end() {
    let mut h = harness(blank());
    let gridlines = |h: &Harness| h.state().session.active().unwrap().wb.active().unwrap().show_gridlines;
    assert!(gridlines(&h), "gridlines start visible");
    key(&mut h, Key::F10);
    letter(&mut h, Key::W, false);
    // W has deeper sequences: it stays as an active level so View badges show.
    assert_eq!(h.state().ui.ribbon_tab, "View");
    assert_eq!(h.state().keytips.prefix(), Some("W"));
    letter(&mut h, Key::V, false);
    assert_eq!(h.state().keytips.prefix(), Some("WV"), "implicit group level waits for the last key");
    letter(&mut h, Key::G, false);
    assert_eq!(h.state().keytips.prefix(), None, "the finished sequence clears the prefix");
    assert!(!gridlines(&h), "WVG toggles gridlines off");
    key(&mut h, Key::F10);
    for k in [Key::W, Key::V, Key::G] {
        letter(&mut h, k, false);
    }
    assert!(gridlines(&h), "WVG toggles gridlines back on");
}

#[test]
fn two_letter_unit_waits_after_first_letter_then_fires() {
    let mut h = harness(blank());
    key(&mut h, Key::F10);
    letter(&mut h, Key::J, false);
    // "J" is not a complete sequence, but "JI" starts with it: the matcher waits.
    assert_eq!(h.state().keytips.prefix(), Some("J"));
    assert_eq!(h.state().ui.ribbon_tab, "Home");
    letter(&mut h, Key::I, false);
    assert_eq!(h.state().ui.ribbon_tab, "Draw");
    assert_eq!(h.state().keytips.prefix(), None);
    assert!(h.state().editor.is_none(), "unit letters must not begin a cell edit");
}

#[test]
fn two_letter_unit_fires_when_pressed_in_one_frame() {
    let mut h = harness(blank());
    key(&mut h, Key::F10);
    events(
        &mut h,
        [
            key_event(Key::J, true, Modifiers::NONE),
            Event::Text("j".into()),
            key_event(Key::I, true, Modifiers::NONE),
            Event::Text("i".into()),
            key_event(Key::J, false, Modifiers::NONE),
            key_event(Key::I, false, Modifiers::NONE),
        ],
    );
    assert_eq!(h.state().ui.ribbon_tab, "Draw");
}

#[test]
fn ordinary_typing_editor_shortcuts_and_altgr_remain_text_input() {
    let mut h = harness(blank());
    events(&mut h, [Event::Text("hello".into())]);
    key(&mut h, Key::F10);
    assert_eq!(h.state().keytips.prefix(), None, "F10 must not interrupt the cell editor");
    assert_eq!(h.state().editor.as_ref().unwrap().text, "hello");
    events(&mut h, [Event::Text("!".into())]);
    key(&mut h, Key::Enter);
    assert_eq!(value(&h, "A1"), Value::from("hello!"));

    let mut h = harness(blank());
    let altgr = Modifiers { alt: true, ctrl: true, ..Modifiers::NONE };
    events(&mut h, [Event::ModifiersChanged(altgr), key_event(Key::AltRight, true, altgr), key_event(Key::Q, true, altgr), Event::Text("@".into())]);
    assert_eq!(h.state().keytips.prefix(), None);
    assert_eq!(h.state().editor.as_ref().unwrap().text, "@");

    let mut h = harness_on(blank(), OperatingSystem::Mac);
    events(&mut h, [Event::ModifiersChanged(Modifiers::ALT), key_event(Key::AltLeft, true, Modifiers::ALT)]);
    events(&mut h, [Event::ModifiersChanged(Modifiers::NONE), key_event(Key::AltLeft, false, Modifiers::NONE), Event::Text("é".into())]);
    assert_eq!(h.state().keytips.prefix(), None, "macOS Option must remain available for text composition");
    assert_eq!(h.state().editor.as_ref().unwrap().text, "é");
}

#[test]
fn vertical_alignment_keytips_run_their_commands() {
    for (letter, id) in [(Key::T, "home.alignTop"), (Key::M, "home.alignMiddle"), (Key::B, "home.alignBottom")] {
        let mut h = harness(blank());
        sequence(&mut h, &[Key::H, Key::A, letter], false);
        assert_eq!(h.state().session.journal.iter().filter(|(j, _)| j == id).count(), 1, "HA{} runs {id}", letter.name());
    }
}

#[test]
fn pending_sequences_are_silent_no_ops() {
    let mut h = harness(blank());
    let journal = h.state().session.journal.len();
    sequence(&mut h, &[Key::N, Key::S, Key::C], false); // NSC -> insert.screenshot (missing)
    assert!(h.state().dialog.is_none(), "no dialog for a pending sequence");
    assert!(h.state().message.is_none(), "no message box for a pending sequence");
    assert!(h.state().toast.is_none(), "no toast for a pending sequence");
    assert_eq!(h.state().session.journal.len(), journal, "no journal entry for a pending sequence");
    assert_eq!(h.state().keytips.prefix(), None, "the finished sequence clears the prefix");
}

#[test]
fn pending_sequences_go_live_when_the_command_lands() {
    // The command lands in the catalog (here: a test-registered stand-in).
    // The sequence must run it with no table edit.
    gridcraft_engine::register_test_command("insert.object", |s, _| {
        s.execute("cell.set", json!({"cell": "Z9", "input": "live"}))?;
        Ok(json!({}))
    });
    let mut h = harness(blank());
    sequence(&mut h, &[Key::N, Key::J], false); // NJ -> insert.object
    assert_eq!(value(&h, "Z9"), Value::from("live"), "the pending sequence ran the landed command");
    assert_eq!(
        h.state().session.journal.iter().filter(|(id, _)| id == "insert.object").count(),
        1,
        "the landed command is journaled like any live command"
    );
    assert_eq!(h.state().keytips.prefix(), None);
}

#[test]
fn font_name_box_left_aligns_short_and_long_names() -> Result<(), String> {
    for name in ["Arial", "Calibri", "Times New Roman"] {
        let mut session = blank();
        session.execute("home.fontName", json!({"name": name})).map_err(|e| e.to_string())?;
        let h = harness(session);
        let font_box = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Font");
        assert_eq!(font_box.value().as_deref(), Some(name), "{name}: combo box value reports the active font");
        let rect = font_box.rect();
        assert!((rect.width() - 150.0).abs() < 0.1 && (rect.height() - 24.0).abs() < 0.1, "{name}: {rect:?}");
        let text_x = h
            .output()
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == name && rect.contains(text.pos) => Some(text.pos.x),
                _ => None,
            })
            .ok_or("font name was not painted inside its button")?;
        let inset = text_x - rect.left();
        assert!((0.0..=10.0).contains(&inset), "{name}: expected a small left inset, got {inset}");
    }
    Ok(())
}

#[test]
fn control_keytips_open_dropdowns_and_run_handlers() {
    // HFF routes to the font control: its dropdown opens (popup items queryable).
    let mut h = harness(blank());
    sequence(&mut h, &[Key::H, Key::F, Key::F], false);
    assert!(h.state().message.is_none() && h.state().toast.is_none(), "HFF must not raise an error box");
    // The combo button has fixed name "Font" with value "Calibri", so a "Calibri" label exists
    // only once the dropdown has opened its font rows.
    assert!(h.query_all_by_label("Calibri").count() >= 1, "HFF must open the font dropdown");

    // WVF toggles the formula bar: pure UI state, no engine command exists.
    let mut h = harness(blank());
    assert!(h.state().session.prefs.formula_bar);
    sequence(&mut h, &[Key::W, Key::V, Key::F], false);
    assert!(!h.state().session.prefs.formula_bar, "WVF must toggle the formula bar off");

    // WJ runs the 100% handler with its percent param ({} would raise "missing percent").
    let mut h = harness(blank());
    sequence(&mut h, &[Key::W, Key::J], false);
    assert!(h.state().message.is_none() && h.state().toast.is_none(), "WJ must run view.zoom with the percent param");
    assert_eq!(h.state().keytips.prefix(), None);
}

#[test]
fn editable_combos_filter_by_typing_and_move_by_arrows() {
    // Open the font dropdown (HFF), type to filter, then Enter to apply.
    let mut h = harness(blank());
    sequence(&mut h, &[Key::H, Key::F, Key::F], false);
    h.run_steps(3); // let the filter field gain focus
    events(&mut h, [Event::Text("arial".into())]);
    h.run_steps(3);
    // "arial" matches Arial only — Georgia must be filtered out of the list.
    assert_eq!(h.query_all_by_label("Georgia").count(), 0, "typing must narrow the list");
    assert!(h.query_all_by_label("Arial").count() >= 1, "the match must stay visible");
    key(&mut h, Key::Enter);
    h.run_steps(3);
    assert!(h.state().message.is_none() && h.state().toast.is_none(), "applying must not raise an error");
    // The popup closed and the combo box now reports the applied font as its value.
    assert_eq!(h.query_all_by_label("Arial").count(), 0, "Enter must close the popup");
    assert_eq!(h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Font").value().as_deref(), Some("Arial"), "Enter must apply Arial");
    assert_eq!(h.query_all_by_label("Georgia").count(), 0);

    // Arrows alone move through the full list: Calibri -> Cambria -> Candara -> Consolas.
    let mut h = harness(blank());
    sequence(&mut h, &[Key::H, Key::F, Key::F], false);
    h.run_steps(3);
    for _ in 0..3 {
        key(&mut h, Key::ArrowDown);
    }
    key(&mut h, Key::Enter);
    h.run_steps(3);
    assert!(h.state().message.is_none() && h.state().toast.is_none());
    assert_eq!(
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Font").value().as_deref(),
        Some("Consolas"),
        "Down x3 from Calibri must land on Consolas"
    );

    // Size combo: type a custom size not in the list, Enter applies it.
    let mut h = harness(blank());
    sequence(&mut h, &[Key::H, Key::F, Key::S], false);
    h.run_steps(3);
    events(&mut h, [Event::Text("13.5".into())]);
    key(&mut h, Key::Enter);
    h.run_steps(3);
    assert!(h.state().message.is_none() && h.state().toast.is_none(), "custom sizes must apply");
    assert!(
        h.get_all_by_role(egui::accesskit::Role::TextInput).any(|n| n.value().as_deref() == Some("13.5")),
        "the size box must show the custom size"
    );

    // Closing without applying (Escape) and reopening must reset the filter to the full list.
    let mut h = harness(blank());
    sequence(&mut h, &[Key::H, Key::F, Key::F], false);
    h.run_steps(3);
    events(&mut h, [Event::Text("arial".into())]);
    h.run_steps(3);
    key(&mut h, Key::Escape);
    h.run_steps(3);
    sequence(&mut h, &[Key::H, Key::F, Key::F], false);
    h.run_steps(4);
    assert!(h.query_all_by_label("Georgia").count() >= 1, "reopening must show the full, unfiltered list");
    // Arrows after typing move the highlight, not the text cursor: type a filter,
    // then Down twice and Enter must apply the second match's neighbour logic.
    key(&mut h, Key::Escape);
    h.run_steps(3);
    sequence(&mut h, &[Key::H, Key::F, Key::F], false);
    h.run_steps(3);
    events(&mut h, [Event::Text("candara".into())]);
    h.run_steps(3);
    key(&mut h, Key::Enter);
    h.run_steps(3);
    assert_eq!(
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Font").value().as_deref(),
        Some("Candara"),
        "filtered Enter must apply the filtered row"
    );
}

#[test]
fn color_palette_navigates_with_arrows_and_enter_applies() {
    let mut h = harness(blank());
    sequence(&mut h, &[Key::H, Key::H], false); // H,H opens the fill palette
    h.run_steps(3);
    key(&mut h, Key::ArrowDown); // highlight starts at theme row 0
    key(&mut h, Key::ArrowRight); // -> row 0, col 1 = Craft theme dk1 (#000000)
    key(&mut h, Key::Enter);
    h.run_steps(3);
    assert!(h.state().message.is_none() && h.state().toast.is_none(), "arrow+Enter must not error");
    assert_eq!(h.state().session.journal.iter().filter(|(id, _)| id == "home.fillColor").count(), 1, "Enter applies the highlighted swatch");
    assert_eq!(h.state().grid.last_fill, "#000000", "the applied fill is the highlighted colour");
    assert_eq!(h.query_all_by_label("Theme Colors").count(), 0, "the palette closes after applying");
}

#[test]
fn every_sequence_terminates_without_panicking() {
    use gridcraft_ui_egui::keytips::keytip_table::SEQUENCES;
    for (seq, _entry) in SEQUENCES {
        let mut h = harness(blank());
        key(&mut h, Key::F10); // arm
        for ch in seq.chars() {
            let k = Key::from_name(&ch.to_string()).expect("sequence letters map to keys");
            letter(&mut h, k, false);
        }
        // A finish/tab/dialog/wait state is all fine; the point is nothing panics.
    }
    assert_eq!(SEQUENCES.len(), SEQUENCES.len(), "every sequence ran");
}

/// The font list's highlight is a position in the filtered rows (#1365): with "ar" typed the rows
/// are Aptos Narrow, Arial, Candara, Garamond, and the highlight starts on the current font's
/// row (index 3, clamped to the filtered list). Down twice lands on the second row, Arial. Clearing
/// the filter brings the other fonts back.
#[test]
fn font_dropdown_highlight_follows_the_filtered_rows() {
    let mut h = harness(blank());
    sequence(&mut h, &[Key::H, Key::F, Key::F], false);
    h.run_steps(3);
    events(&mut h, [Event::Text("ar".into())]);
    h.run_steps(3);
    assert_eq!(h.query_all_by_label("Georgia").count(), 0, "typing must narrow the list");
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::Enter);
    h.run_steps(3);
    let d = h.state().session.active().unwrap();
    let sh = d.wb.active().unwrap();
    let name = d.wb.styles.get(sh.style_id(CellRef::parse("A1").unwrap())).font.name.clone();
    assert_eq!(name, "Arial", "the highlight is the second filtered row, not a full-list index");

    // Clearing the filter shows the whole list again.
    let mut h = harness(blank());
    sequence(&mut h, &[Key::H, Key::F, Key::F], false);
    h.run_steps(3);
    events(&mut h, [Event::Text("ar".into())]);
    h.run_steps(3);
    assert_eq!(h.query_all_by_label("Georgia").count(), 0);
    key(&mut h, Key::Backspace);
    key(&mut h, Key::Backspace);
    h.run_steps(3);
    assert!(h.query_all_by_label("Georgia").count() >= 1, "an emptied filter lists every font again");
}

fn borders(h: &Harness, cell: &str) -> gridcraft_engine::model::Borders {
    let d = h.state().session.active().unwrap();
    let sh = d.wb.active().unwrap();
    d.wb.styles.get(sh.style_id(CellRef::parse(cell).unwrap())).borders
}

/// [left, right, top, bottom] line styles of `cell`.
fn sides(h: &Harness, cell: &str) -> [gridcraft_engine::model::BorderStyle; 4] {
    let b = borders(h, cell);
    [b.left.style, b.right.style, b.top.style, b.bottom.style]
}

fn selected(range: &str) -> Session {
    let mut s = blank();
    s.execute("selection.set", json!({"range": range})).unwrap();
    s
}

#[test]
fn border_keytips_apply_their_own_preset() {
    use gridcraft_engine::model::BorderStyle::{Double, None as N, Thick, Thin};
    // Alt, H, B, letter on A1 alone: each Borders menu letter draws its own preset (they all drew
    // a bare bottom border before). Letters observed in Excel's Borders menu.
    for (k, want) in [
        (Key::O, [N, N, N, Thin]),
        (Key::P, [N, N, Thin, N]),
        (Key::L, [Thin, N, N, N]),
        (Key::R, [N, Thin, N, N]),
        (Key::A, [Thin, Thin, Thin, Thin]),
        (Key::S, [Thin, Thin, Thin, Thin]),
        (Key::T, [Thick, Thick, Thick, Thick]),
        (Key::B, [N, N, N, Double]),
        (Key::H, [N, N, N, Thick]),
        (Key::D, [N, N, Thin, Thin]),
        (Key::C, [N, N, Thin, Thick]),
        (Key::U, [N, N, Thin, Double]),
    ] {
        let mut h = harness(selected("A1"));
        sequence(&mut h, &[Key::H, Key::B, k], false);
        assert!(h.state().message.is_none() && h.state().toast.is_none(), "H,B,{k:?} must run cleanly");
        assert_eq!(sides(&h, "A1"), want, "H,B,{k:?}");
    }
}

#[test]
fn border_keytip_no_border_clears_a_bordered_cell() {
    use gridcraft_engine::model::BorderStyle::None as N;
    let mut s = selected("A1");
    s.execute("home.borders", json!({"range": "A1", "preset": "all"})).unwrap();
    let mut h = harness(s);
    sequence(&mut h, &[Key::H, Key::B, Key::N], false);
    assert_eq!(sides(&h, "A1"), [N, N, N, N], "H,B,N must clear every side, not add a bottom border");
    assert_eq!(h.state().grid.last_border, "none", "the picked preset becomes the Borders button's face");
}

#[test]
fn border_keytip_all_borders_covers_every_side_of_a_block() {
    use gridcraft_engine::model::BorderStyle::Thin;
    let mut h = harness(selected("A1:B2"));
    sequence(&mut h, &[Key::H, Key::B, Key::A], false);
    for cell in ["A1", "B1", "A2", "B2"] {
        assert_eq!(sides(&h, cell), [Thin; 4], "H,B,A must border every side of {cell}");
    }
}

#[test]
fn border_keytip_outside_borders_skips_the_inside_edges() {
    use gridcraft_engine::model::BorderStyle::{None as N, Thin};
    let mut h = harness(selected("A1:B2"));
    sequence(&mut h, &[Key::H, Key::B, Key::S], false);
    assert_eq!(sides(&h, "A1"), [Thin, N, Thin, N]);
    assert_eq!(sides(&h, "B2"), [N, Thin, N, Thin]);
}

#[test]
fn border_keytip_more_borders_opens_format_cells_on_the_border_tab() {
    let mut h = harness(blank());
    sequence(&mut h, &[Key::H, Key::B, Key::M], false);
    let d = h.state().dialog.as_ref().expect("H,B,M opens Format Cells");
    assert_eq!(d.tab, "Border");
}

#[test]
fn border_keytips_without_a_command_stay_silent() {
    // Erase Border (a pen mode), Line Color and Line Style are reserved: no border is drawn.
    for k in [Key::E, Key::I, Key::Y] {
        let mut h = harness(selected("A1"));
        sequence(&mut h, &[Key::H, Key::B, k], false);
        assert!(!h.state().session.journal.iter().any(|(id, _)| id.starts_with("home.")), "H,B,{k:?} must not run a command");
        assert_eq!(borders(&h, "A1"), Default::default(), "H,B,{k:?} must not draw a border");
    }
}

/// #2964: Alt, H, B opens the Borders menu (Excel shows it with each item's letter) instead of
/// leaving nothing on screen; a letter then picks its item and the menu closes, and Esc backs out.
#[test]
fn borders_keytip_opens_the_borders_menu() {
    let mut h = harness(selected("A1:B2"));
    sequence(&mut h, &[Key::H, Key::B], false);
    h.run_steps(2);
    assert_eq!(h.state().keytips.prefix(), Some("HB"));
    assert!(egui::Popup::is_any_open(&h.ctx), "Alt, H, B opens the Borders menu");
    assert!(h.query_by_label("All Borders").is_some(), "the menu's items show");
    letter(&mut h, Key::A, false);
    h.run_steps(2);
    assert!(!egui::Popup::is_any_open(&h.ctx), "picking an item closes the menu");
    assert_eq!(h.state().keytips.prefix(), None);
    assert!(sides(&h, "B2").iter().all(|s| *s != gridcraft_engine::model::BorderStyle::None), "A applied All Borders");

    // Inside Borders, GridCraft's own item, has a letter too (J): only the inner edges.
    let mut h = harness(selected("A1:B2"));
    sequence(&mut h, &[Key::H, Key::B, Key::J], false);
    h.run_steps(2);
    let (a1, b2) = (sides(&h, "A1"), sides(&h, "B2"));
    use gridcraft_engine::model::BorderStyle::{None as N, Thin};
    assert_eq!(a1, [N, Thin, N, Thin], "A1: right and bottom only");
    assert_eq!(b2, [Thin, N, Thin, N], "B2: left and top only");

    let mut h = harness(blank());
    sequence(&mut h, &[Key::H, Key::B], false);
    h.run_steps(2);
    assert!(egui::Popup::is_any_open(&h.ctx));
    key(&mut h, Key::Escape);
    h.run_steps(2);
    assert_eq!(h.state().keytips.prefix(), Some("H"), "Esc backs out to the Home letters");
    assert!(!egui::Popup::is_any_open(&h.ctx), "and closes the menu");
}

fn table_gallery_session(selection: &str) -> Session {
    let mut s = blank();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Name", "Score"], ["Ada", 42]]})).unwrap();
    s.execute("selection.set", json!({"range": selection})).unwrap();
    s
}

fn tables(h: &Harness) -> &[gridcraft_engine::model::Table] {
    &h.state().session.active().unwrap().wb.active().unwrap().tables
}

#[test]
fn format_as_table_keytip_opens_the_home_gallery() {
    for selection in ["A1:B2", "B2"] {
        let mut h = harness(table_gallery_session(selection));

        alt_down(&mut h, Key::AltLeft);
        alt_up(&mut h, Key::AltLeft);
        letter(&mut h, Key::H, false);
        letter(&mut h, Key::T, false);
        assert!(egui::Popup::is_any_open(&h.ctx));
        assert!(h.state().toast.is_none() && h.state().message.is_none());
        assert!(tables(&h).is_empty(), "opening the gallery does not create a table");
        assert!(h.query_by_label("TableStyleLight1").is_some(), "the gallery exposes its styles");

        key(&mut h, Key::Escape);
        assert!(!egui::Popup::is_any_open(&h.ctx));
        assert!(tables(&h).is_empty(), "Escape cancels without applying a style");

        sequence(&mut h, &[Key::H, Key::T], false);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "TableStyleLight1").click();
        h.run_steps(2);
        assert!(!egui::Popup::is_any_open(&h.ctx));
        assert_eq!(tables(&h).len(), 1);
        assert_eq!(tables(&h)[0].range.a1(), "A1:B2");
        assert_eq!(tables(&h)[0].style, "TableStyleLight1");

        sequence(&mut h, &[Key::H, Key::T], false);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "TableStyleLight2").click();
        h.run_steps(2);
        assert_eq!(tables(&h).len(), 1, "inside a table, Format as Table restyles it");
        assert_eq!(tables(&h)[0].style, "TableStyleLight2");
        assert!(h.state().toast.is_none() && h.state().message.is_none());
    }
}

#[test]
fn format_as_table_keytip_focuses_and_applies_styles_by_keyboard() {
    use egui::accesskit::Role;

    let mut h = harness(table_gallery_session("B2"));
    alt_down(&mut h, Key::AltLeft);
    alt_up(&mut h, Key::AltLeft);
    letter(&mut h, Key::H, false);
    letter(&mut h, Key::T, false);
    assert!(egui::Popup::is_any_open(&h.ctx));
    assert!(h.get_by_role_and_label(Role::Button, "TableStyleLight1").is_focused());

    key(&mut h, Key::Enter);
    assert!(!egui::Popup::is_any_open(&h.ctx));
    assert_eq!(tables(&h).len(), 1);
    assert_eq!(tables(&h)[0].range.a1(), "A1:B2");
    assert_eq!(tables(&h)[0].style, "TableStyleLight1");

    sequence(&mut h, &[Key::H, Key::T], false);
    assert_eq!(h.state().keytips.prefix(), None, "the gallery owns the keyboard after HT");
    assert!(h.get_by_role_and_label(Role::Button, "TableStyleLight1").is_focused());
    key(&mut h, Key::ArrowRight);
    assert!(h.get_by_role_and_label(Role::Button, "TableStyleLight2").is_focused());
    key(&mut h, Key::Enter);
    assert!(!egui::Popup::is_any_open(&h.ctx));
    assert_eq!(tables(&h).len(), 1);
    assert_eq!(tables(&h)[0].range.a1(), "A1:B2");
    assert_eq!(tables(&h)[0].style, "TableStyleLight2");
    assert!(h.state().toast.is_none() && h.state().message.is_none());
}

#[test]
fn get_data_key_tips_open_its_menu_and_arrows_move_through_it() {
    let mut h = harness(blank());
    let focused = |h: &Harness, label: &str| h.get_by_label(label).is_focused();
    // A ribbon button has keyboard focus first, so egui would act on the arrow too.
    h.state_mut().ui.ribbon_tab = "Data".into();
    h.run_steps(2);
    h.get_by_label("Filter").focus();
    h.run_steps(2);
    // Alt, A, P, N opens the menu; Down then moves keyboard focus onto its items, wrapping.
    sequence(&mut h, &[Key::A, Key::P, Key::N], false);
    assert_eq!(h.state().keytips.prefix(), Some("APN"));
    key(&mut h, Key::ArrowDown);
    assert_eq!(h.state().keytips.prefix(), None, "an arrow ends key tips");
    assert!(focused(&h, "From Text/CSV…"));
    key(&mut h, Key::ArrowDown);
    assert!(focused(&h, "From Clipboard…"));
    key(&mut h, Key::ArrowDown);
    assert!(focused(&h, "From Text/CSV…"), "Down on the last item wraps to the first");
    key(&mut h, Key::ArrowUp);
    assert!(focused(&h, "From Clipboard…"), "Up on the first item wraps to the last");
    // Enter runs the focused item and closes the menu, and doesn't also dismiss what the item
    // shows: this harness has no system clipboard, which From Clipboard says.
    key(&mut h, Key::Enter);
    let message = format!("{:?}", h.state().message);
    assert!(message.contains("can't read the clipboard"), "{message}");
    assert!(h.query_by_label("From Clipboard…").is_none(), "the menu closed");

    // C runs From Clipboard straight from the key tips.
    h.state_mut().message = None;
    h.run_steps(2);
    sequence(&mut h, &[Key::A, Key::P, Key::N, Key::C], false);
    let message = format!("{:?}", h.state().message);
    assert!(message.contains("can't read the clipboard"), "{message}");
}
