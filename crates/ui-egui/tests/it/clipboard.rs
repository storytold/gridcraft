//! Copy/cut route rich tables to the host without a later egui text write replacing them.

use std::cell::RefCell;
use std::rc::Rc;

use egui::accesskit::Role;
use egui::{Event, Modifiers, OutputCommand, PointerButton};
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::{Services, SheetApp, grid};
use serde_json::json;

fn harness(services: Services) -> egui_kittest::Harness<'static, SheetApp> {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [["Name", "Score"], ["Ada", 42]]})).unwrap();
    session.execute("selection.set", json!({"range": "A1:B2"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        crate::common::prepare(SheetApp::new(session, services)),
    );
    h.run_steps(4);
    h
}

#[test]
fn copy_and_cut_publish_html_and_text_without_overwriting_rich_clipboard() {
    for event in [Event::Copy, Event::Cut] {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let received = calls.clone();
        let mut h = harness(Services {
            copy_html: Some(Box::new(move |html, text| {
                received.borrow_mut().push((html.to_string(), text.to_string()));
                Ok(())
            })),
            ..Default::default()
        });
        h.input_mut().events.push(event.clone());
        h.step();
        let calls = calls.borrow();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].0.contains("<table"));
        assert!(calls[0].0.contains("Ada"));
        let expected = if cfg!(windows) { "Name\tScore\r\nAda\t42\r\n" } else { "Name\tScore\nAda\t42\n" };
        assert_eq!(calls[0].1, expected);
        assert!(!h.output().platform_output.commands.iter().any(|c| matches!(c, OutputCommand::CopyText(_))));
        assert_eq!(h.state().session.clipboard.as_ref().map(|c| c.cut), Some(matches!(event, Event::Cut)));
    }
}

#[test]
fn missing_or_failed_rich_clipboard_falls_back_to_plain_text() {
    for fail in [false, true] {
        let mut services = Services::default();
        if fail {
            services.copy_html = Some(Box::new(|_, _| Err("clipboard unavailable".into())));
        }
        let mut h = harness(services);
        h.input_mut().events.push(Event::Copy);
        h.step();
        let expected = if cfg!(windows) { "Name\tScore\r\nAda\t42\r\n" } else { "Name\tScore\nAda\t42\n" };
        assert!(h.output().platform_output.commands.iter().any(|c| { matches!(c, OutputCommand::CopyText(text) if text == expected) }));
    }
}

#[test]
fn programmatic_copy_does_not_write_to_the_system_clipboard() {
    let calls = Rc::new(RefCell::new(0));
    let received = calls.clone();
    let mut h = harness(Services {
        copy_html: Some(Box::new(move |_, _| {
            *received.borrow_mut() += 1;
            Ok(())
        })),
        ..Default::default()
    });
    let copied = h.state_mut().run("edit.copy", json!({})).unwrap();
    assert!(copied.get("html").is_none(), "HTML is only built when requested");
    let copied = h.state_mut().run("edit.copy", json!({"html": true})).unwrap();
    assert!(copied["html"].is_string());
    assert_eq!(*calls.borrow(), 0);
    assert!(!h.output().platform_output.commands.iter().any(|c| matches!(c, OutputCommand::CopyText(_))));
}

#[test]
fn pasting_reads_the_clipboard_html_for_the_numbers_behind_the_text() {
    // #257: currency text from another spreadsheet stays a number when the host offers the HTML.
    let mut h = harness(Services {
        paste_html: Some(Box::new(|| Some(r#"<table><tr><td x:num="10000">Rp10,000.00</td></tr></table>"#.to_string()))),
        ..Default::default()
    });
    h.state_mut().run("selection.set", json!({"cell": "D5"})).unwrap();
    h.input_mut().events.push(Event::Paste("Rp10,000.00".into()));
    h.run_steps(2);
    let value = h.state().session.active().and_then(|d| d.wb.active().map(|s| s.value(gridcraft_engine::core::CellRef::new(4, 3))));
    assert_eq!(value, Some(gridcraft_engine::core::Value::number(10000.0)));
}

#[test]
fn copying_multiple_areas_copies_lined_up_areas_and_explains_the_rest() {
    // Issue #348: lined-up areas copy as one block; others get Excel's message instead of nothing.
    let mut h = harness(Services::default());
    h.state_mut().session.execute("selection.set", json!({"range": "B1:B2,A1:A2"})).unwrap();
    h.input_mut().events.push(Event::Copy);
    h.step();
    let expected = if cfg!(windows) { "Name\tScore\r\nAda\t42\r\n" } else { "Name\tScore\nAda\t42\n" };
    assert!(h.output().platform_output.commands.iter().any(|c| matches!(c, OutputCommand::CopyText(text) if text == expected)));
    assert!(h.state().message.is_none());
    assert_eq!(h.state().session.clipboard.as_ref().map(|c| c.areas.len()), Some(2));

    h.state_mut().session.execute("selection.set", json!({"range": "A1,B2"})).unwrap();
    h.input_mut().events.push(Event::Copy);
    h.step();
    assert!(!h.output().platform_output.commands.iter().any(|c| matches!(c, OutputCommand::CopyText(_))));
    assert_eq!(h.state().message.as_ref().map(|(_, text)| text.as_str()), Some("This action won't work on multiple selections."));
    assert_eq!(h.state().session.clipboard.as_ref().map(|c| c.areas.len()), Some(2), "the earlier copy stays");
}

#[test]
fn enter_pastes_the_copied_cells_and_ends_copy_mode() {
    // #845: with the marching ants showing, Enter pastes into the selection and cancels the copy.
    let mut h = harness(Services::default());
    h.input_mut().events.push(Event::Copy);
    h.step();
    h.state_mut().run("selection.set", json!({"cell": "D5"})).unwrap();
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    let value = |r, c| h.state().session.active().and_then(|d| d.wb.active().map(|s| s.value(gridcraft_engine::core::CellRef::new(r, c))));
    assert_eq!(value(4, 3), Some(gridcraft_engine::core::Value::text("Name")));
    assert_eq!(value(5, 4), Some(gridcraft_engine::core::Value::number(42.0)));
    assert!(h.state().session.clipboard.is_none(), "the marching ants are gone");
    assert_eq!(h.state().session.active().map(|d| d.selection.active.a1()), Some("D5".to_string()), "Enter does not also move down");

    // Copy mode is over: the next Enter just moves.
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert_eq!(h.state().session.active().map(|d| d.selection.active.a1()), Some("D6".to_string()));
}

#[test]
fn clicking_the_ribbon_paste_button_or_its_menu_does_not_freeze() {
    // #273: a click on Paste deadlocked the UI thread (a click-state query inside the egui context
    // lock), so the frame never returned. Run the clicks on a worker and fail on a timeout instead of
    // hanging the test run if that comes back.
    let (done, finished) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let cell = value_at;
        let mut h = harness(Services::default());
        h.state_mut().run("edit.copy", json!({"range": "A1:B2"})).unwrap();
        h.state_mut().run("selection.set", json!({"cell": "D4"})).unwrap();
        // No host clipboard here (as on the web): GridCraft's own copy is pasted.
        h.get_by_role_and_label(Role::Button, "Paste").click();
        h.run_steps(3);
        assert_eq!(cell(&h, "D4"), Some(Value::from("Name")));
        assert_eq!(cell(&h, "E5"), Some(Value::number(42.0)));

        // The secondary click opens the paste options menu; its items paste too.
        h.state_mut().run("selection.set", json!({"cell": "G1"})).unwrap();
        h.get_by_role_and_label(Role::Button, "Paste").click_secondary();
        h.run_steps(3);
        h.get_by_label("Paste Values").click();
        h.run_steps(3);
        assert_eq!(cell(&h, "G1"), Some(Value::from("Name")));
        assert_eq!(cell(&h, "H2"), Some(Value::number(42.0)));
        let _ = done.send(());
    });
    match finished.recv_timeout(std::time::Duration::from_secs(60)) {
        Ok(()) => assert!(worker.join().is_ok()),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            if let Err(panic) = worker.join() {
                std::panic::resume_unwind(panic);
            }
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("clicking Paste froze the UI thread"),
    }
}

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn value_at(h: &Harness, a1: &str) -> Option<Value> {
    let at = gridcraft_engine::core::CellRef::parse(a1).unwrap();
    h.state().session.active().and_then(|d| d.wb.active().map(|s| s.value(at)))
}

/// A host clipboard holding `text`, and how many times the app read it.
fn system_clipboard(text: &str) -> (Rc<RefCell<(String, usize)>>, Services) {
    let clipboard = Rc::new(RefCell::new((text.to_string(), 0)));
    let read = clipboard.clone();
    let services = Services {
        paste_text: Some(Box::new(move || {
            let mut clipboard = read.borrow_mut();
            clipboard.1 += 1;
            Some(clipboard.0.clone())
        })),
        ..Default::default()
    };
    (clipboard, services)
}

#[test]
fn ribbon_paste_pastes_the_system_clipboard_like_cmd_v() {
    // Text copied in another app: the Paste button pastes it, as Cmd/Ctrl+V does.
    let (clipboard, services) = system_clipboard("x\t1\r\ny\t2\r\n");
    let mut h = harness(services);
    h.state_mut().run("selection.set", json!({"cell": "D4"})).unwrap();
    h.get_by_role_and_label(Role::Button, "Paste").click();
    h.run_steps(2);
    assert_eq!(clipboard.borrow().1, 1, "one clipboard read per click");
    assert_eq!(value_at(&h, "D4"), Some(Value::from("x")));
    assert_eq!(value_at(&h, "E4"), Some(Value::number(1.0)));
    assert_eq!(value_at(&h, "D5"), Some(Value::from("y")));
    assert_eq!(value_at(&h, "E5"), Some(Value::number(2.0)));
    assert!(h.state().message.is_none(), "{:?}", h.state().message);

    // The clipboard text is GridCraft's own copy: the copy is pasted with its formulas.
    h.state_mut().run("cell.set", json!({"cell": "A3", "input": "=B2*2"})).unwrap();
    let copied = h.state_mut().run("edit.copy", json!({"range": "A3"})).unwrap();
    clipboard.borrow_mut().0 = copied["text"].as_str().unwrap().to_string();
    h.state_mut().run("selection.set", json!({"cell": "B9"})).unwrap();
    h.get_by_role_and_label(Role::Button, "Paste").click();
    h.run_steps(2);
    let sh = h.state().session.active().unwrap().wb.active().unwrap();
    assert_eq!(sh.cell(CellRef::parse("B9").unwrap()).unwrap().formula.as_ref().unwrap().text, "C8*2");

    // Nothing on the system clipboard (an image, say): GridCraft's own copy is pasted.
    clipboard.borrow_mut().0.clear();
    h.state_mut().run("selection.set", json!({"cell": "B12"})).unwrap();
    h.get_by_role_and_label(Role::Button, "Paste").click();
    h.run_steps(2);
    let sh = h.state().session.active().unwrap().wb.active().unwrap();
    assert_eq!(sh.cell(CellRef::parse("B12").unwrap()).unwrap().formula.as_ref().unwrap().text, "C11*2");
}

#[test]
fn paste_menu_items_paste_the_system_clipboard() {
    let (clipboard, services) = system_clipboard("from menu");
    let mut h = harness(services);
    let ribbon = h.get_by_role_and_label(Role::Button, "Paste").rect();
    let click_menu_paste = |h: &Harness| h.get_all_by_role_and_label(Role::Button, "Paste").find(|n| n.rect() != ribbon).unwrap().click();

    // Home › Paste options menu › Paste.
    h.state_mut().run("selection.set", json!({"cell": "D4"})).unwrap();
    h.get_by_role_and_label(Role::Button, "Paste").click_secondary();
    h.run_steps(2);
    click_menu_paste(&h);
    h.run_steps(2);
    assert_eq!(value_at(&h, "D4"), Some(Value::from("from menu")));

    // The cell's context menu › Paste.
    clipboard.borrow_mut().0 = "from cell menu".into();
    h.state_mut().run("selection.set", json!({"cell": "F6"})).unwrap();
    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    let geo = grid::Geo::new(sh, app.grid.rect.unwrap(), app.view().scroll);
    let pos = geo.cell_rect(sh, CellRef::parse("F6").unwrap()).center();
    h.input_mut().events.push(Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    assert!(h.state().grid.context_menu.is_some());
    click_menu_paste(&h);
    h.run_steps(2);
    assert_eq!(value_at(&h, "F6"), Some(Value::from("from cell menu")));
    assert_eq!(clipboard.borrow().1, 2);
}

fn press(h: &mut Harness, key: egui::Key) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE });
        if pressed && key != egui::Key::F10 {
            h.input_mut().events.push(Event::Text(key.name().to_ascii_lowercase()));
        }
    }
    h.run_steps(2);
}

#[test]
fn keytip_copy_and_cut_reach_the_system_clipboard_and_ribbon_paste_pastes_them() {
    // Home › Copy / Cut by keytip (Alt or F10, H, C / X) is the ribbon button: the host clipboard
    // gets the copy, and Paste pastes it rather than older text from another app.
    for (letter, cut) in [(egui::Key::C, false), (egui::Key::X, true)] {
        let (clipboard, mut services) = system_clipboard("stale text from earlier");
        let host = clipboard.clone();
        services.copy_html = Some(Box::new(move |_, text| {
            host.borrow_mut().0 = text.to_string();
            Ok(())
        }));
        let mut h = harness(services);
        for key in [egui::Key::F10, egui::Key::H, letter] {
            press(&mut h, key);
        }
        assert_eq!(h.state().session.clipboard.as_ref().map(|c| c.cut), Some(cut), "{letter:?}");
        let expected = if cfg!(windows) { "Name\tScore\r\nAda\t42\r\n" } else { "Name\tScore\nAda\t42\n" };
        assert_eq!(clipboard.borrow().0, expected, "{letter:?} publishes to the system clipboard");

        h.state_mut().run("selection.set", json!({"cell": "D4"})).unwrap();
        h.get_by_role_and_label(Role::Button, "Paste").click();
        h.run_steps(2);
        assert_eq!(value_at(&h, "D4"), Some(Value::from("Name")), "{letter:?}");
        assert_eq!(value_at(&h, "E5"), Some(Value::number(42.0)), "{letter:?}");
    }
}

#[test]
fn ribbon_paste_prefers_a_programmatic_copy_until_other_text_is_copied() {
    // A control-channel or MCP copy leaves the system clipboard alone. Its older text must not
    // win over the copy; text copied in another app afterwards must.
    let (clipboard, services) = system_clipboard("stale text from earlier");
    let mut h = harness(services);
    h.state_mut().run("edit.copy", json!({"range": "A1:B2"})).unwrap();
    assert_eq!(clipboard.borrow().0, "stale text from earlier", "the system clipboard is untouched");
    h.state_mut().run("selection.set", json!({"cell": "D4"})).unwrap();
    h.get_by_role_and_label(Role::Button, "Paste").click();
    h.run_steps(2);
    assert_eq!(value_at(&h, "D4"), Some(Value::from("Name")));
    assert_eq!(value_at(&h, "E5"), Some(Value::number(42.0)));

    clipboard.borrow_mut().0 = "copied elsewhere\t7".into();
    h.state_mut().run("selection.set", json!({"cell": "G1"})).unwrap();
    h.get_by_role_and_label(Role::Button, "Paste").click();
    h.run_steps(2);
    assert_eq!(value_at(&h, "G1"), Some(Value::from("copied elsewhere")));
    assert_eq!(value_at(&h, "H1"), Some(Value::number(7.0)));
}

fn has_formula(h: &Harness, a1: &str) -> bool {
    let at = CellRef::parse(a1).unwrap();
    h.state().session.active().and_then(|d| d.wb.active().and_then(|s| s.cell(at)).map(|c| c.formula.is_some())).unwrap_or(false)
}

/// Close the "Nothing to paste." alert so the ribbon takes clicks again.
fn dismiss(h: &mut Harness) {
    h.state_mut().message = None;
    h.state_mut().toast = None;
    h.run_steps(2);
}

fn click_paste(h: &mut Harness) {
    h.get_by_role_and_label(Role::Button, "Paste").click();
    h.run_steps(2);
}

#[test]
fn a_pasted_ribbon_cut_is_not_pasted_again_from_the_system_clipboard() {
    // Excel pastes a cut once. After the move, the cut's text is still on the system clipboard:
    // a second Paste must not write it over the moved block (formulas would become values).
    let (clipboard, mut services) = system_clipboard("stale text from earlier");
    let host = clipboard.clone();
    services.copy_html = Some(Box::new(move |_, text| {
        host.borrow_mut().0 = text.to_string();
        Ok(())
    }));
    let mut h = harness(services);
    h.state_mut().run("cell.set", json!({"cell": "B3", "input": "=B2*2"})).unwrap();
    h.state_mut().run("selection.set", json!({"range": "A1:B3"})).unwrap();
    h.run_steps(2);
    for key in [egui::Key::F10, egui::Key::H, egui::Key::X] {
        press(&mut h, key);
    }
    let expected_cut = if cfg!(windows) { "Name\tScore\r\nAda\t42\r\n\t84\r\n" } else { "Name\tScore\nAda\t42\n\t84\n" };
    assert_eq!(clipboard.borrow().0, expected_cut, "the cut is published");
    h.state_mut().run("selection.set", json!({"cell": "D4"})).unwrap();
    click_paste(&mut h);
    assert_eq!(value_at(&h, "E6"), Some(Value::number(84.0)));
    assert!(has_formula(&h, "E6"), "the cut moves the formula");

    click_paste(&mut h);
    assert!(has_formula(&h, "E6"), "a second Paste leaves the moved formula alone");
    assert_eq!(value_at(&h, "D4"), Some(Value::from("Name")));
    assert!(h.state().toast.is_some() || h.state().message.is_some(), "Paste reports there is nothing to paste");

    // Text copied in another app afterwards still pastes.
    dismiss(&mut h);
    clipboard.borrow_mut().0 = "copied elsewhere\t7".into();
    h.state_mut().run("selection.set", json!({"cell": "H1"})).unwrap();
    click_paste(&mut h);
    assert_eq!(value_at(&h, "H1"), Some(Value::from("copied elsewhere")));
    assert_eq!(value_at(&h, "I1"), Some(Value::number(7.0)));
}

#[test]
fn a_pasted_programmatic_cut_does_not_paste_the_older_system_clipboard_text() {
    // A control-channel or MCP cut leaves the system clipboard alone; once the cut has been
    // pasted, the text that was there before it must not land on the moved data.
    let (clipboard, services) = system_clipboard("stale");
    let mut h = harness(services);
    h.state_mut().run("edit.cut", json!({"range": "A1:B2"})).unwrap();
    h.state_mut().run("selection.set", json!({"cell": "D4"})).unwrap();
    click_paste(&mut h);
    assert_eq!(value_at(&h, "D4"), Some(Value::from("Name")));

    click_paste(&mut h);
    assert_eq!(value_at(&h, "D4"), Some(Value::from("Name")), "the moved data stays");
    assert_eq!(value_at(&h, "E5"), Some(Value::number(42.0)));

    dismiss(&mut h);
    clipboard.borrow_mut().0 = "copied elsewhere".into();
    click_paste(&mut h);
    assert_eq!(value_at(&h, "D4"), Some(Value::from("copied elsewhere")), "newer external text pastes");
}

#[test]
fn the_paste_keytip_pastes_the_system_clipboard_like_the_paste_button() {
    // Alt/F10, H, V, P is Home › Paste: it pastes text copied in another app.
    let (_clipboard, services) = system_clipboard("external\t7");
    let mut h = harness(services);
    h.state_mut().run("selection.set", json!({"cell": "D4"})).unwrap();
    for key in [egui::Key::F10, egui::Key::H, egui::Key::V, egui::Key::P] {
        press(&mut h, key);
    }
    assert_eq!(value_at(&h, "D4"), Some(Value::from("external")));
    assert_eq!(value_at(&h, "E4"), Some(Value::number(7.0)));
    assert!(h.state().toast.is_none() && h.state().message.is_none());
}

#[test]
fn cmd_v_after_a_pasted_cut_does_not_paste_the_cut_text_again() {
    // Cmd/Ctrl+V hands the app the system clipboard's text, which still holds the cut after the
    // move. Excel pastes a cut once: the second Cmd/Ctrl+V must leave the moved formulas alone.
    let mut h = harness(Services::default());
    h.state_mut().run("cell.set", json!({"cell": "B3", "input": "=B2*2"})).unwrap();
    h.state_mut().run("selection.set", json!({"range": "A1:B3"})).unwrap();
    h.input_mut().events.push(Event::Cut);
    h.step();
    let text = h
        .output()
        .platform_output
        .commands
        .iter()
        .find_map(|c| match c {
            OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .expect("the cut is published");
    h.run_steps(2);
    h.state_mut().run("selection.set", json!({"cell": "D4"})).unwrap();
    h.input_mut().events.push(Event::Paste(text.clone()));
    h.run_steps(2);
    assert!(has_formula(&h, "E6"), "the cut moves the formula");

    // The host may hand the text back with CRLF line endings.
    h.input_mut().events.push(Event::Paste(SheetApp::tsv_to_crlf(&text)));
    h.run_steps(2);
    assert!(has_formula(&h, "E6"), "a second Cmd/Ctrl+V leaves the moved formula alone");
    assert_eq!(value_at(&h, "E6"), Some(Value::number(84.0)));
    assert_eq!(value_at(&h, "D4"), Some(Value::from("Name")));
    assert!(h.state().toast.is_some() || h.state().message.is_some(), "Paste reports there is nothing to paste");
}

#[test]
fn the_cut_text_pastes_again_once_the_clipboard_has_held_other_text() {
    // Once other text has been pasted, the clipboard has moved on from the cut: the same text
    // copied again later (from another app, or a cell editor) is a new copy and pastes.
    let mut h = harness(Services::default());
    h.state_mut().run("selection.set", json!({"cell": "A1"})).unwrap();
    h.input_mut().events.push(Event::Cut);
    h.step();
    let text = h
        .output()
        .platform_output
        .commands
        .iter()
        .find_map(|c| match c {
            OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .expect("the cut is published");
    h.run_steps(2);
    h.state_mut().run("selection.set", json!({"cell": "D4"})).unwrap();
    h.input_mut().events.push(Event::Paste(text.clone()));
    h.run_steps(2);
    assert_eq!(value_at(&h, "D4"), Some(Value::from("Name")), "the cut moves A1");
    h.state_mut().run("selection.set", json!({"cell": "G1"})).unwrap();
    h.input_mut().events.push(Event::Paste("other".into()));
    h.run_steps(2);
    assert_eq!(value_at(&h, "G1"), Some(Value::from("other")));
    h.state_mut().run("selection.set", json!({"cell": "H1"})).unwrap();
    h.input_mut().events.push(Event::Paste(text.replace('\n', "\r\n")));
    h.run_steps(2);
    assert_eq!(value_at(&h, "H1"), Some(Value::from("Name")), "the same text copied afresh pastes");
}

/// The floating pictures on the active sheet: (anchor cell, width, height, mime).
fn pictures(h: &Harness) -> Vec<(String, f32, f32, String)> {
    let sh = h.state().session.active().unwrap().wb.active().unwrap();
    sh.images.iter().map(|i| (i.anchor.cell.a1(), i.anchor.width, i.anchor.height, i.mime.clone())).collect()
}

#[test]
fn cmd_v_with_a_picture_on_the_clipboard_inserts_it_at_the_active_cell() {
    // A screenshot or a browser image: the clipboard has pixels and no text (#699, #3018, #3182).
    let mut h = harness(Services::default());
    h.state_mut().run("selection.set", json!({"cell": "C5"})).unwrap();
    let image = egui::ColorImage::new([4, 3], vec![egui::Color32::from_rgb(200, 30, 30); 12]);
    h.input_mut().events.push(Event::PasteImage(std::sync::Arc::new(image)));
    h.run_steps(2);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    assert_eq!(pictures(&h), vec![("C5".to_string(), 4.0, 3.0, "image/png".to_string())]);
    let sh = h.state().session.active().unwrap().wb.active().unwrap();
    let png = image::load_from_memory(&sh.images[0].data).unwrap().to_rgba8();
    assert_eq!(png.get_pixel(3, 2).0, [200, 30, 30, 255], "the pixels survive the PNG round trip");

    // One undo step removes it.
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert!(pictures(&h).is_empty());
}

#[test]
fn a_malformed_clipboard_picture_is_refused_without_inserting() {
    let mut h = harness(Services::default());
    let mut image = egui::ColorImage::new([4, 3], vec![egui::Color32::WHITE; 12]);
    image.pixels.truncate(5);
    h.input_mut().events.push(Event::PasteImage(std::sync::Arc::new(image)));
    h.run_steps(2);
    assert!(pictures(&h).is_empty());
    assert!(h.state().message.is_some(), "the user is told the paste failed");

    dismiss(&mut h);
    h.input_mut().events.push(Event::PasteImage(std::sync::Arc::new(egui::ColorImage::new([0, 0], Vec::new()))));
    h.run_steps(2);
    assert!(pictures(&h).is_empty());

    // Wider than the 16384-pixel limit: refused before its pixels are copied.
    dismiss(&mut h);
    let wide = egui::ColorImage::new([20_000, 1], vec![egui::Color32::WHITE; 20_000]);
    h.input_mut().events.push(Event::PasteImage(std::sync::Arc::new(wide)));
    h.run_steps(2);
    assert!(pictures(&h).is_empty());
    let message = format!("{:?}", h.state().message);
    assert!(message.contains("too large"), "{message}");
}

#[test]
fn ribbon_paste_pastes_a_clipboard_picture_when_there_is_no_text() {
    let reads = Rc::new(RefCell::new(0));
    let count = reads.clone();
    let (_, mut services) = system_clipboard("");
    services.paste_image = Some(Box::new(move || {
        *count.borrow_mut() += 1;
        Some(image::RgbaImage::from_pixel(5, 2, image::Rgba([0, 0, 255, 255])))
    }));
    let mut h = harness(services);
    h.state_mut().run("selection.set", json!({"cell": "B7"})).unwrap();
    click_paste(&mut h);
    assert_eq!(*reads.borrow(), 1);
    assert_eq!(pictures(&h), vec![("B7".to_string(), 5.0, 2.0, "image/png".to_string())]);
}

#[test]
fn ribbon_paste_prefers_clipboard_text_over_a_picture() {
    let (_, mut services) = system_clipboard("words");
    services.paste_image = Some(Box::new(|| Some(image::RgbaImage::new(1, 1))));
    let mut h = harness(services);
    h.state_mut().run("selection.set", json!({"cell": "D2"})).unwrap();
    click_paste(&mut h);
    assert_eq!(value_at(&h, "D2"), Some(Value::from("words")));
    assert!(pictures(&h).is_empty());
}

#[test]
fn tsv_to_crlf_converts_row_delimiters_across_various_shapes() {
    // Two rows, one col
    assert_eq!(SheetApp::tsv_to_crlf("A\nB\n"), "A\r\nB\r\n");

    // Multi-row, multi-col
    assert_eq!(SheetApp::tsv_to_crlf("A1\tB1\tC1\nA2\tB2\tC2\nA3\tB3\tC3\n"), "A1\tB1\tC1\r\nA2\tB2\tC2\r\nA3\tB3\tC3\r\n");

    // Single cell with trailing LF
    assert_eq!(SheetApp::tsv_to_crlf("A1\n"), "A1\r\n");

    // Empty input
    assert_eq!(SheetApp::tsv_to_crlf(""), "");

    // Only newlines (empty rows)
    assert_eq!(SheetApp::tsv_to_crlf("\n\n"), "\r\n\r\n");

    // Empty cells
    assert_eq!(SheetApp::tsv_to_crlf("\t\n\t\n"), "\t\r\n\t\r\n");

    // Empty quoted cells
    assert_eq!(SheetApp::tsv_to_crlf("\"\"\t\"\"\n"), "\"\"\t\"\"\r\n");

    // Without trailing newline
    assert_eq!(SheetApp::tsv_to_crlf("A\tB\nC\tD"), "A\tB\r\nC\tD");
}

#[test]
fn tsv_to_crlf_preserves_internal_newlines_in_quoted_cells() {
    // Cell with internal LF
    assert_eq!(SheetApp::tsv_to_crlf("\"line1\nline2\"\n"), "\"line1\nline2\"\r\n");

    // Cell with multiple internal LFs
    assert_eq!(SheetApp::tsv_to_crlf("\"line1\nline2\nline3\"\n"), "\"line1\nline2\nline3\"\r\n");

    // Cell with internal CRLF
    assert_eq!(SheetApp::tsv_to_crlf("\"line1\r\nline2\"\n"), "\"line1\r\nline2\"\r\n");

    // Mixed quoted and unquoted across columns and rows
    assert_eq!(
        SheetApp::tsv_to_crlf("\"line1\nline2\"\tplain\n\"line3\r\nline4\"\tother\n"),
        "\"line1\nline2\"\tplain\r\n\"line3\r\nline4\"\tother\r\n"
    );
}

#[test]
fn tsv_to_crlf_handles_tabs_and_escaped_quotes_in_quoted_cells() {
    // Quoted field with internal tab and escaped quotes
    assert_eq!(SheetApp::tsv_to_crlf("\"a\tb\t\"\"c\"\"\"\t1\n"), "\"a\tb\t\"\"c\"\"\"\t1\r\n");

    // Quoted field with escaped quotes and internal newline
    assert_eq!(SheetApp::tsv_to_crlf("\"say \"\"hello\"\"\nworld\"\t42\n"), "\"say \"\"hello\"\"\nworld\"\t42\r\n");

    // Multiple escaped quotes and newlines
    assert_eq!(SheetApp::tsv_to_crlf("\"x \"\"q\"\"\ny\"\tplain\n"), "\"x \"\"q\"\"\ny\"\tplain\r\n");
}

#[test]
fn tsv_to_crlf_handles_quotes_in_unquoted_cells() {
    // Unquoted cell with quote in middle (#2225)
    assert_eq!(SheetApp::tsv_to_crlf("say \"hi\"\tplain\n"), "say \"hi\"\tplain\r\n");

    // Unquoted cell starting with quote but not a closed quote field
    assert_eq!(SheetApp::tsv_to_crlf("\"hi\" there\tx\n"), "\"hi\" there\tx\r\n");

    // Unquoted cell ending with quote
    assert_eq!(SheetApp::tsv_to_crlf("12\"\tlength\n"), "12\"\tlength\r\n");

    // Unquoted cells across multiple rows
    assert_eq!(SheetApp::tsv_to_crlf("say \"hi\"\t1\n\"hi\" there\t2\n12\"\t3\n"), "say \"hi\"\t1\r\n\"hi\" there\t2\r\n12\"\t3\r\n");
}

#[test]
fn tsv_to_crlf_does_not_introduce_duplicate_cr() {
    // Already CRLF row endings
    assert_eq!(SheetApp::tsv_to_crlf("A1\tB1\r\nA2\tB2\r\n"), "A1\tB1\r\nA2\tB2\r\n");

    // Quoted cell with internal LF and already CRLF row ending
    assert_eq!(SheetApp::tsv_to_crlf("\"line1\nline2\"\r\n"), "\"line1\nline2\"\r\n");

    // Quoted cell with internal CRLF and already CRLF row ending
    assert_eq!(SheetApp::tsv_to_crlf("\"line1\r\nline2\"\r\n"), "\"line1\r\nline2\"\r\n");
}

#[test]
fn copy_cells_with_multiline_content_and_quotes() {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let received = calls.clone();
    let mut h = harness(Services {
        copy_html: Some(Box::new(move |html, text| {
            received.borrow_mut().push((html.to_string(), text.to_string()));
            Ok(())
        })),
        ..Default::default()
    });
    h.state_mut()
        .session
        .execute(
            "range.setValues",
            json!({
                "range": "A1",
                "values": [
                    ["say \"hi\"", "line1\nline2"],
                    ["\"hi\" there", "a\tb"]
                ]
            }),
        )
        .unwrap();
    h.state_mut().session.execute("selection.set", json!({"range": "A1:B2"})).unwrap();
    h.run_steps(2);
    h.input_mut().events.push(Event::Copy);
    h.step();

    let calls = calls.borrow();
    assert_eq!(calls.len(), 1);
    let expected = if cfg!(windows) {
        "say \"hi\"\t\"line1\nline2\"\r\n\"hi\" there\t\"a\tb\"\r\n"
    } else {
        "say \"hi\"\t\"line1\nline2\"\n\"hi\" there\t\"a\tb\"\n"
    };
    assert_eq!(calls[0].1, expected);
}

#[test]
fn cut_cells_with_multiline_content_and_quotes() {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let received = calls.clone();
    let mut h = harness(Services {
        copy_html: Some(Box::new(move |html, text| {
            received.borrow_mut().push((html.to_string(), text.to_string()));
            Ok(())
        })),
        ..Default::default()
    });
    h.state_mut()
        .session
        .execute(
            "range.setValues",
            json!({
                "range": "A1",
                "values": [
                    ["say \"hi\"", "line1\nline2"],
                    ["\"hi\" there", "a\tb"]
                ]
            }),
        )
        .unwrap();
    h.state_mut().session.execute("selection.set", json!({"range": "A1:B2"})).unwrap();
    h.run_steps(2);
    h.input_mut().events.push(Event::Cut);
    h.step();

    let calls = calls.borrow();
    assert_eq!(calls.len(), 1);
    let expected = if cfg!(windows) {
        "say \"hi\"\t\"line1\nline2\"\r\n\"hi\" there\t\"a\tb\"\r\n"
    } else {
        "say \"hi\"\t\"line1\nline2\"\n\"hi\" there\t\"a\tb\"\n"
    };
    assert_eq!(calls[0].1, expected);
    assert_eq!(h.state().session.clipboard.as_ref().map(|c| c.cut), Some(true));
}

#[test]
fn plain_text_fallback_preserves_crlf_on_windows() {
    let mut h = harness(Services::default());
    h.state_mut()
        .session
        .execute(
            "range.setValues",
            json!({
                "range": "A1",
                "values": [
                    ["say \"hi\"", "line1\nline2"],
                    ["\"hi\" there", "a\tb"]
                ]
            }),
        )
        .unwrap();
    h.state_mut().session.execute("selection.set", json!({"range": "A1:B2"})).unwrap();
    h.run_steps(2);
    h.input_mut().events.push(Event::Copy);
    h.step();

    let expected = if cfg!(windows) {
        "say \"hi\"\t\"line1\nline2\"\r\n\"hi\" there\t\"a\tb\"\r\n"
    } else {
        "say \"hi\"\t\"line1\nline2\"\n\"hi\" there\t\"a\tb\"\n"
    };
    assert!(h.output().platform_output.commands.iter().any(|c| matches!(c, OutputCommand::CopyText(text) if text == expected)));
}

#[test]
fn crlf_paste_moves_a_multirow_cut_with_formulas_and_formatting() {
    let mut h = harness(Services::default());
    let multiline = "line1\nline2\r\nline3";
    h.state_mut().run("cell.set", json!({"cell": "A1", "input": multiline})).unwrap();
    h.state_mut().run("cell.set", json!({"cell": "A2", "input": "=B2*2"})).unwrap();
    h.state_mut().run("home.bold", json!({"range": "A2", "on": true})).unwrap();
    h.state_mut().run("selection.set", json!({"range": "A1:A2"})).unwrap();
    h.input_mut().events.push(Event::Cut);
    h.step();
    let text = h
        .output()
        .platform_output
        .commands
        .iter()
        .find_map(|c| match c {
            OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .expect("cut is published");
    let text = SheetApp::tsv_to_crlf(&text);
    assert_eq!(text, format!("\"{multiline}\"\r\n84\r\n"));
    h.run_steps(2);
    h.state_mut().run("selection.set", json!({"cell": "D4"})).unwrap();
    h.input_mut().events.push(Event::Paste(text.clone()));
    h.run_steps(2);
    assert_eq!(value_at(&h, "A1"), Some(Value::Empty));
    assert_eq!(value_at(&h, "A2"), Some(Value::Empty));
    assert_eq!(value_at(&h, "D4"), Some(Value::from(multiline)));
    assert_eq!(value_at(&h, "D5"), Some(Value::number(84.0)));
    assert!(has_formula(&h, "D5"));
    let doc = h.state().session.active().unwrap();
    let sheet = doc.wb.active().unwrap();
    assert!(doc.wb.styles.get(sheet.style_id(CellRef::parse("D5").unwrap())).font.bold);

    // The host still holds the cut text, but the block can only be moved once.
    h.input_mut().events.push(Event::Paste(text));
    h.run_steps(2);
    assert!(has_formula(&h, "D5"));
    assert!(h.state().toast.is_some() || h.state().message.is_some());
}

#[test]
fn get_data_from_clipboard_splits_the_clipboard_text_at_the_chosen_separator() {
    // Semicolon-separated, as Excel writes CSV where a comma is the decimal separator.
    let (clipboard, services) = system_clipboard("Name;City\r\n\"Smith; John\";Oslo\r\nAda;42\r\n");
    let mut h = harness(services);
    let sheets = |h: &Harness| h.state().session.active().unwrap().wb.sheets.len();
    let separator = |h: &Harness| h.state().dialog.as_ref().and_then(|d| d.values.get("separator")?.as_str().map(str::to_string));
    let before = sheets(&h);
    h.state_mut().ui.ribbon_tab = "Data".into();
    h.run_steps(2);
    let open_from_clipboard = |h: &mut Harness| {
        h.get_by_role_and_label(Role::Button, "Get Data (Text/CSV) options").click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "From Clipboard…").click();
        h.run_steps(3);
    };

    // The dialog starts on the separator the text uses, and OK imports that text into a new
    // sheet, even when the clipboard has moved on.
    open_from_clipboard(&mut h);
    assert_eq!(separator(&h).as_deref(), Some("semicolon"));
    clipboard.borrow_mut().0 = "copied later".into();
    h.get_by_label_contains("OK").click();
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    assert!(h.state().dialog.is_none());
    assert_eq!(sheets(&h), before + 1, "the text goes into a new sheet");
    assert_eq!(value_at(&h, "A2"), Some(Value::from("Smith; John")), "a quoted separator stays in its field");
    assert_eq!(value_at(&h, "B2"), Some(Value::from("Oslo")));
    assert_eq!(value_at(&h, "B3"), Some(Value::number(42.0)));

    // Typing a separator in Other chooses it.
    clipboard.borrow_mut().0 = "a|b,c\n".into();
    open_from_clipboard(&mut h);
    assert_eq!(separator(&h).as_deref(), Some("comma"));
    h.get_by_role_and_label(Role::TextInput, "Other separator:").click();
    h.run_steps(2);
    h.input_mut().events.push(Event::Text("|".into()));
    h.run_steps(2);
    assert_eq!(separator(&h).as_deref(), Some("other"));
    h.get_by_label_contains("OK").click();
    h.run_steps(3);
    assert_eq!(sheets(&h), before + 2);
    assert_eq!(value_at(&h, "A1"), Some(Value::from("a")));
    assert_eq!(value_at(&h, "B1"), Some(Value::from("b,c")));

    // With no text on the clipboard it says so and opens no dialog.
    clipboard.borrow_mut().0 = " \n".into();
    open_from_clipboard(&mut h);
    let message = format!("{:?}", h.state().message);
    assert!(message.contains("no text on the clipboard"), "{message}");
    assert!(h.state().dialog.is_none());
    assert_eq!(sheets(&h), before + 2);
}

#[test]
fn from_clipboard_without_a_separator_reads_text_starting_with_a_bracket_as_columns() {
    // Delimited text whose first field is in brackets is not JSON, and the separator is picked
    // by the text; a JSON array of objects is still read as records.
    let (clipboard, services) = system_clipboard("[Draft];Oslo\nDone;Bergen\n");
    let mut h = harness(services);
    let sheets = |h: &Harness| h.state().session.active().unwrap().wb.sheets.len();
    let before = sheets(&h);
    h.state_mut().run("data.fromClipboard", json!({})).unwrap();
    h.run_steps(2);
    assert_eq!(sheets(&h), before + 1);
    assert_eq!(value_at(&h, "A1"), Some(Value::from("[Draft]")));
    assert_eq!(value_at(&h, "B1"), Some(Value::from("Oslo")), "the next field is the next column");
    assert_eq!(value_at(&h, "B2"), Some(Value::from("Bergen")));

    clipboard.borrow_mut().0 = r#"[{"city": "Oslo"}]"#.into();
    h.state_mut().run("data.fromClipboard", json!({})).unwrap();
    h.run_steps(2);
    assert_eq!(sheets(&h), before + 2);
    assert_eq!(value_at(&h, "A1"), Some(Value::from("city")), "the key is the header");
    assert_eq!(value_at(&h, "A2"), Some(Value::from("Oslo")));
}

#[test]
fn paste_data_in_the_cell_menu_splits_the_clipboard_text_into_columns_at_the_cell() {
    let (_, services) = system_clipboard("x;y\r\n1;\"a; b\"\r\n");
    let mut h = harness(services);
    let sheets = h.state().session.active().unwrap().wb.sheets.len();
    h.state_mut().run("selection.set", json!({"cell": "C3"})).unwrap();
    h.run_steps(2);
    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    let geo = grid::Geo::new(sh, app.grid.rect.unwrap(), app.view().scroll);
    let pos = geo.cell_rect(sh, CellRef::parse("C3").unwrap()).center();
    h.input_mut().events.push(Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    assert!(h.state().grid.context_menu.is_some());
    h.get_by_role_and_label(Role::Button, "Paste Data…").click();
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.title.as_str()), Some("Paste Data"));
    // By OK its sheet is renamed and another sheet, now active, has its old name (the sheet tabs
    // and the control channel work while the dialog is open).
    h.state_mut().session.execute("sheet.rename", json!({"sheet": 0, "name": "Renamed"})).unwrap();
    h.state_mut().session.execute("home.insertSheet", json!({"name": "Sheet1"})).unwrap();
    h.run_steps(2);
    h.get_by_label_contains("OK").click();
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let wb = &h.state().session.active().unwrap().wb;
    assert_eq!(wb.sheets.len(), sheets + 1, "no sheet of its own");
    assert_eq!(wb.active().unwrap().name, "Renamed", "the paste goes to the sheet it was asked on");
    assert!(wb.active().unwrap().tables.is_empty(), "no table either");
    assert_eq!(value_at(&h, "C3"), Some(Value::from("x")));
    assert_eq!(value_at(&h, "D3"), Some(Value::from("y")));
    assert_eq!(value_at(&h, "C4"), Some(Value::number(1.0)));
    assert_eq!(value_at(&h, "D4"), Some(Value::from("a; b")));
}
