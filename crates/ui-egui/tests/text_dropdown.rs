//! Insert › Text split button: the body inserts a text box and the arrow opens the drop-down.

use egui::os::OperatingSystem;
use egui::{Event, Key, Modifiers, vec2};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;
use gridcraft_engine::model::SheetViewMode;
use gridcraft_ui_egui::SheetApp;

/// A blank workbook with the Insert tab showing, stepped until the ribbon settles.
fn harness() -> egui_kittest::Harness<'static, SheetApp> {
    let mut session = Session::new();
    session.new_workbook();
    let mut h = egui_kittest::Harness::builder().with_os(OperatingSystem::Nix).with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        SheetApp::new(session, Default::default()),
    );
    h.state_mut().ui.ribbon_tab = "Insert".into();
    h.run_steps(6);
    h
}

/// Whether the session journal recorded command `id`.
fn journal_has(h: &egui_kittest::Harness<'static, SheetApp>, id: &str) -> bool {
    h.state().session.journal.iter().any(|(command, _)| command == id)
}

/// The split button's body inserts a text box and never opens the drop-down.
#[test]
fn body_inserts_a_text_box_instead_of_opening_the_menu() {
    let mut h = harness();
    h.get_by_label("Text").click();
    h.run_steps(6);
    assert!(journal_has(&h, "insert.textBox"), "the body runs insert.textBox");
    assert!(h.query_by_label("Header & Footer").is_none(), "the body does not open the drop-down");
}

/// The arrow opens the drop-down and both items run: Text Box journals, Header & Footer edits.
#[test]
fn arrow_opens_the_menu_and_both_items_work() {
    let mut h = harness();

    h.get_by_label("Text options").click();
    h.run_steps(6);
    assert!(h.query_by_label("Text Box").is_some(), "the arrow opens the drop-down");
    assert!(h.query_by_label("Header & Footer").is_some());
    h.get_by_label("Text Box").click();
    h.run_steps(6);
    assert!(journal_has(&h, "insert.textBox"));

    h.get_by_label("Text options").click();
    h.run_steps(6);
    h.get_by_label("Header & Footer").click();
    h.run_steps(6);
    let view = h.state().session.active().unwrap().wb.active().unwrap().view;
    assert_eq!(view, SheetViewMode::PageLayout, "Header & Footer starts editing the page header");
    let edit = h.state().grid.hf_edit.as_ref().expect("header editing is active");
    assert!(!edit.footer, "the centre header is edited, not the footer");
    assert_eq!(edit.section, 1, "the centre section is edited");
}

/// A key press or release event without modifiers.
fn key_event(key: Key, pressed: bool) -> Event {
    Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }
}

/// Press and release one key, stepping the harness twice.
fn key(h: &mut egui_kittest::Harness<'static, SheetApp>, key: Key) {
    h.input_mut().events.extend([key_event(key, true), key_event(key, false)]);
    h.run_steps(2);
}

/// Type the key's letter, as a key-tip sequence step does.
fn letter(h: &mut egui_kittest::Harness<'static, SheetApp>, key: Key) {
    let text = Event::Text(key.name().to_ascii_lowercase());
    h.input_mut().events.extend([key_event(key, true), text, key_event(key, false)]);
    h.run_steps(2);
}

/// `NH1` routes to the control: Page Layout view, in-place header edit, no dialog.
#[test]
fn nh1_starts_editing_the_page_header() {
    let mut h = harness();
    key(&mut h, Key::F10);
    for ch in "NH1".chars() {
        letter(&mut h, Key::from_name(&ch.to_string()).expect("sequence letters map to keys"));
    }
    h.run_steps(6);
    let view = h.state().session.active().unwrap().wb.active().unwrap().view;
    assert_eq!(view, SheetViewMode::PageLayout, "NH1 starts editing the page header");
    assert!(h.state().grid.hf_edit.is_some(), "NH1 begins an in-place header edit");
    assert!(h.state().dialog.is_none(), "NH1 no longer opens the Page Setup dialog");
}

/// `NZ` opens the Text drop-down, so both items list their key-tip letters.
#[test]
fn nz_opens_the_text_menu_so_the_item_letters_show() {
    let mut h = harness();
    key(&mut h, Key::F10);
    for ch in "NZ".chars() {
        letter(&mut h, Key::from_name(&ch.to_string()).expect("sequence letters map to keys"));
    }
    h.run_steps(6);
    assert!(h.query_by_label("Text Box").is_some(), "NZ opens the drop-down, so Text Box shows its letter");
    assert!(h.query_by_label("Header & Footer").is_some(), "the Header & Footer item is listed too");
}

/// `NH` opens the Text drop-down, so both items list their key-tip letters.
#[test]
fn nh_opens_the_text_menu_so_the_item_letters_show() {
    let mut h = harness();
    key(&mut h, Key::F10);
    for ch in "NH".chars() {
        letter(&mut h, Key::from_name(&ch.to_string()).expect("sequence letters map to keys"));
    }
    h.run_steps(6);
    assert!(h.query_by_label("Header & Footer").is_some(), "NH opens the drop-down, so Header & Footer shows its letter");
    assert!(h.query_by_label("Text Box").is_some(), "the Text Box item is listed too");
}

/// `NZH` picks Header & Footer from the drop-down and starts the in-place header edit.
#[test]
fn nz_then_h_edits_the_header() {
    let mut h = harness();
    key(&mut h, Key::F10);
    for ch in "NZH".chars() {
        letter(&mut h, Key::from_name(&ch.to_string()).expect("sequence letters map to keys"));
    }
    h.run_steps(6);
    let view = h.state().session.active().unwrap().wb.active().unwrap().view;
    assert_eq!(view, SheetViewMode::PageLayout, "the Header & Footer item is reachable under NZ");
    assert!(h.state().grid.hf_edit.is_some(), "it starts the in-place header edit");
}

/// `NHT` picks Text Box from the drop-down and journals `insert.textBox`.
#[test]
fn nh_then_t_inserts_a_text_box() {
    let mut h = harness();
    key(&mut h, Key::F10);
    for ch in "NHT".chars() {
        letter(&mut h, Key::from_name(&ch.to_string()).expect("sequence letters map to keys"));
    }
    h.run_steps(6);
    assert!(journal_has(&h, "insert.textBox"), "the Text Box item is reachable under NH");
}
