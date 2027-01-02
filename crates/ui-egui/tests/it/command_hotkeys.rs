//! Custom command shortcuts: they dispatch ahead of the built-in keymap, show in command search
//! and on menu hover, and are edited from File › Options › Hotkeys.

use egui::{Event, Key, Modifiers};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_engine::model::HAlign;
use gridcraft_ui_egui::SheetApp;
use gridcraft_ui_egui::backstage::Page;
use gridcraft_ui_egui::hotkeys;

type Harness = egui_kittest::Harness<'static, SheetApp>;

const CTRL: Modifiers = Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };

fn harness() -> Harness {
    let mut session = gridcraft_engine::Session::new();
    session.new_workbook();
    session.execute("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
    session.execute("cell.set", serde_json::json!({"cell": "B1", "input": "2"})).unwrap();
    session.execute("selection.set", serde_json::json!({"cell": "A1"})).unwrap();
    crate::support::harness(session, 4)
}

fn key(h: &mut Harness, k: Key, modifiers: Modifiers) {
    h.input_mut().events.push(Event::Key { key: k, physical_key: Some(k), pressed: true, repeat: false, modifiers });
    h.input_mut().events.push(Event::Key { key: k, physical_key: Some(k), pressed: false, repeat: false, modifiers });
    h.run_steps(2);
}

fn style(h: &Harness, a1: &str) -> gridcraft_engine::model::Style {
    let doc = h.state().session.active().unwrap();
    let sheet = doc.wb.active().unwrap();
    doc.wb.styles.get(sheet.style_id(CellRef::parse(a1).unwrap())).clone()
}

#[test]
fn an_override_runs_before_the_builtin_and_clear_restores_it() {
    let mut h = harness();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "home.bold", "F6", false).unwrap();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "home.alignRight", "Cmd+B", false).unwrap();

    key(&mut h, Key::B, CTRL);
    assert_eq!(style(&h, "A1").align.h, HAlign::Right);
    assert!(!style(&h, "A1").font.bold, "Ctrl+B no longer bolds once Bold has been moved");

    key(&mut h, Key::F6, Modifiers::NONE);
    assert!(style(&h, "A1").font.bold, "F6 runs Bold");

    let refused = hotkeys::clear(&mut h.state_mut().ui.command_hotkeys, "home.bold", false).unwrap_err();
    assert!(refused.contains("Align Right"), "{refused}");
    hotkeys::clear(&mut h.state_mut().ui.command_hotkeys, "home.alignRight", false).unwrap();
    hotkeys::clear(&mut h.state_mut().ui.command_hotkeys, "home.bold", false).unwrap();

    h.state_mut().session.execute("selection.set", serde_json::json!({"cell": "B1"})).unwrap();
    key(&mut h, Key::B, CTRL);
    assert!(style(&h, "B1").font.bold, "clearing the override restores Ctrl+B");
    assert_eq!(style(&h, "B1").align.h, HAlign::General);
}

#[test]
fn command_search_and_the_cell_menu_show_the_current_shortcut() {
    let mut h = harness();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "edit.copy", "F15", false).unwrap();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "home.insertCells", "F13", false).unwrap();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "home.deleteCells", "F14", false).unwrap();
    h.state_mut().open_dialog("commandSearch", serde_json::json!({}));
    h.run_steps(4);
    h.state_mut().dialog.as_mut().unwrap().search = "edit.copy".into();
    h.run_steps(3);
    h.get_by_label_contains("Copy  (F15)");

    h.state_mut().dialog = None;
    h.run_steps(2);
    let pos = {
        let app = h.state();
        let sheet = app.session.active().unwrap().wb.active().unwrap();
        let geo = gridcraft_ui_egui::grid::Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
        geo.cell_rect(sheet, CellRef::parse("A1").unwrap()).center()
    };
    h.input_mut().events.push(Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
    h.ctx.all_styles_mut(|style| style.interaction.tooltip_delay = 0.0);
    for (label, keys) in [("Insert\u{2026}", "F13"), ("Delete\u{2026}", "F14")] {
        let item = h.get_by_role_and_label(egui::accesskit::Role::Button, label);
        assert_eq!(item.accesskit_node().data().keyboard_shortcut(), Some(keys), "{label}");
    }
    let copy = h.get_by_role_and_label(egui::accesskit::Role::Button, "Copy");
    assert_eq!(copy.accesskit_node().data().keyboard_shortcut(), Some("F15"));
    copy.hover();
    h.run_steps(6);
    assert!(h.query_by_value("Copy (F15)").is_some(), "the cell menu tooltip shows the override");
}

#[test]
fn recording_accepts_native_clipboard_events_without_key_presses() {
    let mut h = harness();
    h.state_mut().open_backstage(Page::Options);
    h.run_steps(4);
    h.get_by_label("Hotkeys").click();
    h.run_steps(3);
    let image = Event::PasteImage(std::sync::Arc::new(egui::ColorImage::new([1, 1], vec![egui::Color32::RED])));
    for (event, label) in [(Event::Copy, "Ctrl+C"), (Event::Cut, "Ctrl+X"), (Event::Paste(String::new()), "Ctrl+V"), (image, "Ctrl+V")] {
        h.get_by_label("Record").click();
        // Wait for the click release to arm the recorder before sending the one-shot event.
        h.run_steps(4);
        h.get_by_label("Stop");
        h.input_mut().events.push(event);
        h.run_steps(2);
        h.get_by_label_contains(&format!("Recorded: {label}"));
    }
}

#[test]
fn calculated_field_targets_the_pivot_selected_at_open_from_search_or_shortcut() {
    use serde_json::json;
    for search in [false, true] {
        let mut h = harness();
        let session = &mut h.state_mut().session;
        session.execute("range.setValues", json!({"range":"A1","values":[["Region","Sales"],["East",100],["West",80]]})).unwrap();
        for (name, destination) in [("First", "Sheet1!D3"), ("Second", "Sheet1!J3")] {
            session
                .execute(
                    "insert.pivotTable",
                    json!({
                        "source":"Sheet1!A1:B3", "destination":destination, "name":name, "rows":["Region"], "values":["Sales"]
                    }),
                )
                .unwrap();
        }
        session.execute("selection.set", json!({"cell":"D3"})).unwrap();
        h.run_steps(3);
        if search {
            h.state_mut().open_dialog("commandSearch", json!({}));
            h.run_steps(4);
            h.input_mut().events.push(Event::Text("pivot.calculatedField".into()));
            h.run_steps(2);
            h.key_press(Key::Enter);
            h.run_steps(3);
        } else {
            hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "pivot.calculatedField", "F13", false).unwrap();
            key(&mut h, Key::F13, Modifiers::NONE);
        }
        let dialog = h.state().dialog.as_ref().unwrap();
        assert_eq!(dialog.name, "pivotCalculatedField");
        assert_eq!(dialog.values["pivot"], "First");
        assert_eq!(dialog.values["name"], "Field1");
        assert_eq!(dialog.values["formula"], "= 0");
        h.state_mut().session.execute("selection.set", json!({"cell":"J3"})).unwrap();
        h.get_by_label("   OK   ").click();
        h.run_steps(3);
        let pivots = &h.state().session.active().unwrap().wb.active().unwrap().pivots;
        assert_eq!(pivots[0].calculated_fields.len(), 1);
        assert!(pivots[1].calculated_fields.is_empty());
    }
}

#[test]
fn calculated_field_without_a_pivot_reports_the_error_before_opening() {
    let mut h = harness();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "pivot.calculatedField", "F13", false).unwrap();
    key(&mut h, Key::F13, Modifiers::NONE);
    assert!(h.state().dialog.is_none());
    assert!(h.state().message.is_some() || h.state().toast.is_some());
}

#[test]
fn data_shortcuts_wait_for_confirmation_before_changing_the_sheet() {
    for (id, name) in [
        ("data.removeDuplicates", "removeDuplicates"),
        ("data.subtotal", "subtotal"),
        ("review.protectSheet", "protectSheet"),
        ("data.textToColumns", "textToColumns"),
    ] {
        let mut h = harness();
        for cell in ["A1", "A2"] {
            h.state_mut().session.execute("cell.set", serde_json::json!({"cell":cell,"input":"alpha\tbeta"})).unwrap();
        }
        h.state_mut().session.execute("selection.set", serde_json::json!({"range":"A1:A2"})).unwrap();
        h.run_steps(2);
        let before = h.state().session.active().unwrap().wb.active().unwrap().clone();
        hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, id, "F13", false).unwrap();
        key(&mut h, Key::F13, Modifiers::NONE);
        assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some(name), "{id}");
        assert_eq!(h.state().session.active().unwrap().wb.active().unwrap(), &before, "{id}");
        key(&mut h, Key::Escape, Modifiers::NONE);
        assert!(h.state().dialog.is_none(), "{id}");
        assert_eq!(h.state().session.active().unwrap().wb.active().unwrap(), &before, "{id}");
    }
}

#[test]
fn options_hotkeys_page_assigns_a_recorded_chord() {
    let mut h = harness();
    h.state_mut().open_backstage(Page::Options);
    h.run_steps(4);
    h.get_by_label("Hotkeys").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search commands").click();
    h.run_steps(2);
    h.input_mut().events.push(Event::Text("alignRight".into()));
    h.run_steps(3);
    h.get_by_label_contains("Align Right").click();
    h.run_steps(2);
    h.get_by_label("Record").click();
    h.run_steps(2);
    press(&mut h, Key::F6, Modifiers::NONE);
    h.get_by_label_contains("Recorded: F6");
    h.get_by_label("Assign").click();
    h.run_steps(2);
    assert_eq!(h.state().ui.command_hotkeys.get("home.alignRight").map(String::as_str), Some("F6"));

    assert_eq!(h.get_by_label_contains("Shortcut assigned.").accesskit_node().live(), egui::accesskit::Live::Polite);

    // A taken chord, a macro chord, a key tip and F10 stay visible refusals.
    h.get_by_label("Record").click();
    h.run_steps(2);
    press(&mut h, Key::B, CTRL);
    h.get_by_label_contains("Recorded: Ctrl+B");
    h.get_by_label("Assign").click();
    h.run_steps(2);
    h.get_by_label_contains("already used by Bold");
    assert_eq!(h.state().ui.command_hotkeys.get("home.alignRight").map(String::as_str), Some("F6"));

    h.get_by_label("Record").click();
    h.run_steps(2);
    press(&mut h, Key::B, Modifiers { shift: true, ..CTRL });
    h.get_by_label_contains("reserved for macros");

    h.get_by_label("Record").click();
    h.run_steps(2);
    press(&mut h, Key::B, Modifiers { alt: true, ctrl: false, shift: false, mac_cmd: false, command: false });
    h.get_by_label_contains("reserved for key tips");

    h.get_by_label("Record").click();
    h.run_steps(2);
    press(&mut h, Key::F10, Modifiers::NONE);
    h.get_by_label_contains("F10 is reserved for key tips");
    h.get_by_label("Clear").click();
    h.run_steps(2);
    h.get_by_label_contains("Shortcut cleared.");
    assert!(!h.state().ui.command_hotkeys.contains_key("home.alignRight"));
}

fn press(h: &mut Harness, key: Key, modifiers: Modifiers) {
    h.input_mut().events.push(Event::ModifiersChanged(modifiers));
    h.input_mut().events.push(Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers });
    h.run_steps(3);
    // Release before the next chord. A key left down is still held when Record is clicked again,
    // so the next press of the same letter would be a repeat and would not record.
    h.input_mut().events.push(Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers });
    h.input_mut().events.push(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(2);
}

fn a1(h: &Harness) -> Value {
    h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0))
}

#[test]
fn moving_clear_contents_disables_delete_until_restored() {
    let mut h = harness();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "edit.clearContents", "F6", false).unwrap();
    key(&mut h, Key::Delete, Modifiers::NONE);
    assert_eq!(a1(&h), Value::Number(1.0));
    key(&mut h, Key::F6, Modifiers::NONE);
    assert_eq!(a1(&h), Value::Empty);
    hotkeys::clear(&mut h.state_mut().ui.command_hotkeys, "edit.clearContents", false).unwrap();
    h.state_mut().session.execute("cell.set", serde_json::json!({"cell":"A1","input":"3"})).unwrap();
    key(&mut h, Key::Delete, Modifiers::NONE);
    assert_eq!(a1(&h), Value::Empty);
}

#[test]
fn no_search_results_cannot_clear_a_hidden_command() {
    let mut h = harness();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "home.bold", "F6", false).unwrap();
    h.state_mut().open_backstage(Page::Options);
    h.run_steps(4);
    h.get_by_label("Hotkeys").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Search commands").click();
    h.run_steps(2);
    h.input_mut().events.push(Event::Text("home.bold".into()));
    h.run_steps(3);
    h.get_by_label_contains("Current shortcut: F6");
    h.input_mut().events.push(Event::Text("zzz".into()));
    h.run_steps(3);
    h.get_by_label_contains("No commands match.");
    h.get_by_label_contains("Current shortcut: None");
    for label in ["Clear", "Record", "Assign"] {
        assert!(h.get_by_label(label).accesskit_node().is_disabled(), "{label}");
    }
    assert!(h.state().ui.command_hotkeys.contains_key("home.bold"));
}

#[test]
fn system_clipboard_events_respect_moved_bindings() {
    let mut h = harness();
    for (id, chord) in [("edit.cut", "F13"), ("edit.copy", "F14"), ("edit.paste", "F15")] {
        hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, id, chord, false).unwrap();
    }
    h.input_mut().events.extend([Event::Copy, Event::Cut, Event::Paste("42".into())]);
    h.run_steps(2);
    assert!(h.state().session.clipboard.is_none());
    assert_eq!(a1(&h), Value::Number(1.0));
    key(&mut h, Key::F14, Modifiers::NONE);
    assert!(h.state().session.clipboard.is_some());
    hotkeys::clear(&mut h.state_mut().ui.command_hotkeys, "edit.paste", false).unwrap();
    h.input_mut().events.push(Event::Paste("42".into()));
    h.run_steps(2);
    assert_eq!(a1(&h), Value::Number(42.0));
}

#[test]
fn custom_replace_opens_the_replace_tab() {
    let mut h = harness();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "edit.replace", "F13", false).unwrap();
    key(&mut h, Key::H, CTRL);
    assert!(h.state().dialog.is_none());
    key(&mut h, Key::F13, Modifiers::NONE);
    assert_eq!(h.state().dialog.as_ref().unwrap().tab, "Replace");
}

#[test]
fn altgr_text_does_not_run_a_custom_shortcut() {
    let mut h = harness();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "home.bold", "Ctrl+Alt+Q", false).unwrap();
    let modifiers = Modifiers { alt: true, ..CTRL };
    h.input_mut().events.push(Event::Key { key: Key::Q, physical_key: Some(Key::Q), pressed: true, repeat: false, modifiers });
    h.input_mut().events.push(Event::Text("@".into()));
    h.run_steps(2);
    assert!(!style(&h, "A1").font.bold);
    assert_eq!(h.state().editor.as_ref().unwrap().text, "@");
}

#[test]
fn markdown_shortcut_copies_the_selection_to_the_host() {
    let mut h = harness();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "edit.copyMarkdown", "F13", false).unwrap();
    h.key_down(Key::F13);
    h.step();
    let copies: Vec<_> = h
        .output()
        .platform_output
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            egui::OutputCommand::CopyText(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(copies, ["| 1 |\n| --- |\n"]);
}

#[test]
fn ribbon_shortcuts_distinguish_actions_with_parameters() {
    use egui::accesskit::Role;
    let mut h = harness();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "edit.pasteSpecial", "F13", false).unwrap();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "home.doubleUnderline", "F14", false).unwrap();
    h.get_by_label("Paste options").click();
    h.run_steps(3);
    for label in ["Paste Values", "Paste Formulas", "Paste Formatting", "Transpose", "Paste Link"] {
        assert_eq!(h.get_by_role_and_label(Role::Button, label).accesskit_node().data().keyboard_shortcut(), None, "{label}");
    }
    let special = h.get_by_role_and_label(Role::Button, "Paste Special\u{2026}");
    assert_eq!(special.accesskit_node().data().keyboard_shortcut(), Some("F13"));
    h.key_press(Key::Escape);
    h.run_steps(3);
    h.get_by_label("Underline options").click();
    h.run_steps(3);
    let double = h.get_by_role_and_label(Role::Button, "Double Underline");
    assert_eq!(double.accesskit_node().data().keyboard_shortcut(), Some("F14"));
}

#[test]
fn delete_still_removes_selected_objects_after_rebinding() {
    check_object_deletion(Key::Delete, Modifiers::NONE, "Delete");
}

#[test]
fn backspace_still_removes_selected_objects_after_rebinding() {
    check_object_deletion(Key::Backspace, Modifiers::ALT, "Alt+Backspace");
}

fn check_object_deletion(delete_key: Key, modifiers: Modifiers, chord: &str) {
    use gridcraft_engine::model::{ObjKind, ObjRef};
    let mut h = harness();
    let shape = h.state_mut().session.execute("insert.shape", serde_json::json!({"kind":"rectangle","at":"C3","width":100,"height":60})).unwrap();
    let id = shape["shape"].as_u64().unwrap() as u32;
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Shape, id));
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "edit.clearContents", "F6", false).unwrap();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "home.bold", chord, false).unwrap();
    key(&mut h, delete_key, modifiers);
    assert!(h.state().selected_object.is_none());
    assert!(!style(&h, "A1").font.bold);
    assert_eq!(a1(&h), Value::Number(1.0));
    key(&mut h, delete_key, modifiers);
    assert!(style(&h, "A1").font.bold);
}

#[test]
fn comment_shortcuts_open_existing_text_without_writing_on_cancel() {
    for (command, name) in [("review.newNote", "note"), ("review.newComment", "comment")] {
        let mut h = harness();
        h.state_mut().run(command, serde_json::json!({"text":"keep this"})).unwrap();
        hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, command, "F13", false).unwrap();
        key(&mut h, Key::F13, Modifiers::NONE);
        let dialog = h.state().dialog.as_ref().unwrap();
        assert_eq!(dialog.name, name);
        assert_eq!(dialog.values["text"], "keep this");
        key(&mut h, Key::Escape, Modifiers::NONE);
        assert!(h.state().dialog.is_none());
        let sheet = h.state().session.active().unwrap().wb.active().unwrap();
        assert_eq!(sheet.comments[&CellRef::new(0, 0)].text, "keep this");
    }
}

#[test]
fn user_shortcuts_open_the_same_dialogs_as_the_menu() {
    for (id, name) in [
        ("home.rowHeight", "rowHeight"),
        ("home.columnWidth", "columnWidth"),
        ("formulas.nameManager", "nameManager"),
        ("review.spelling", "spelling"),
        ("review.workbookStatistics", "statistics"),
        ("formulas.errorChecking", "errorChecking"),
        ("review.protectWorkbook", "protectWorkbook"),
        ("data.advancedFilter", "advancedFilter"),
        ("data.validation", "dataValidation"),
        ("data.goalSeek", "goalSeek"),
        ("sheet.rename", "renameSheet"),
        ("sheet.move", "moveSheet"),
        ("home.defaultWidth", "defaultWidth"),
        ("pageLayout.pageSetup", "pageSetup"),
    ] {
        let mut h = harness();
        hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, id, "F13", false).unwrap();
        key(&mut h, Key::F13, Modifiers::NONE);
        assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some(name), "{id}");
    }
}

#[test]
fn clipboard_events_run_reassigned_chords_once_with_or_without_key_events() {
    for (id, k, event) in [("edit.copy", Key::C, Event::Copy), ("edit.cut", Key::X, Event::Cut), ("edit.paste", Key::V, Event::Paste("42".into()))] {
        let mut h = harness();
        hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, id, "F13", false).unwrap();
        hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "home.bold", &format!("Cmd+{}", k.name()), false).unwrap();
        h.input_mut().events.push(event.clone());
        h.run_steps(2);
        assert!(style(&h, "A1").font.bold, "{id}");
        h.input_mut().events.push(event);
        key(&mut h, k, CTRL);
        assert!(!style(&h, "A1").font.bold, "{id} fired twice");
        assert_eq!(a1(&h), Value::Number(1.0));
    }
}

#[test]
fn image_paste_obeys_the_same_override_as_text() {
    let mut h = harness();
    let image = Event::PasteImage(std::sync::Arc::new(egui::ColorImage::new([2, 2], vec![egui::Color32::RED; 4])));
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "edit.paste", "F13", false).unwrap();
    h.input_mut().events.push(image.clone());
    h.run_steps(2);
    assert!(h.state().session.active().unwrap().wb.active().unwrap().images.is_empty());
    hotkeys::clear(&mut h.state_mut().ui.command_hotkeys, "edit.paste", false).unwrap();
    h.input_mut().events.push(image);
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().images.len(), 1);
}

#[test]
fn selection_modes_do_not_consume_or_rewrite_custom_keys() {
    for (mode, chord, k, modifiers) in [("add", "Cmd+F6", Key::F6, CTRL), ("extend", "Alt+Home", Key::Home, Modifiers::ALT)] {
        let mut h = harness();
        hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "home.bold", chord, false).unwrap();
        h.state_mut().run("ui.selectionMode", serde_json::json!({"mode":mode})).unwrap();
        key(&mut h, k, modifiers);
        assert!(style(&h, "A1").font.bold, "{mode}");
    }
}

#[test]
fn moving_edit_and_percent_disables_the_old_keys_until_clear() {
    let mut h = harness();
    let ctrl_shift = Modifiers { shift: true, ..CTRL };
    let before = style(&h, "A1").num_fmt;
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "home.percent", "F13", false).unwrap();
    hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, "edit.beginEdit", "F14", false).unwrap();
    key(&mut h, Key::Num5, ctrl_shift);
    assert_eq!(style(&h, "A1").num_fmt, before);
    key(&mut h, Key::F2, Modifiers::NONE);
    assert!(h.state().editor.is_none());
    hotkeys::clear(&mut h.state_mut().ui.command_hotkeys, "home.percent", false).unwrap();
    hotkeys::clear(&mut h.state_mut().ui.command_hotkeys, "edit.beginEdit", false).unwrap();
    key(&mut h, Key::Num5, ctrl_shift);
    assert_ne!(style(&h, "A1").num_fmt, before);
    key(&mut h, Key::F2, Modifiers::NONE);
    assert!(h.state().editor.is_some());
}

#[test]
fn sheet_switches_respect_custom_bindings_and_clear() {
    let mut h = harness();
    h.state_mut().run("home.insertSheet", serde_json::json!({"name":"More"})).unwrap();
    let current = |h: &Harness| h.state().session.active().unwrap().wb.active().unwrap().name.clone();
    for (cmd, k) in [("sheet.previous", Key::PageUp), ("sheet.next", Key::PageDown)] {
        let before = current(&h);
        hotkeys::assign(&mut h.state_mut().ui.command_hotkeys, cmd, "F13", false).unwrap();
        key(&mut h, k, CTRL);
        assert_eq!(current(&h), before);
        hotkeys::clear(&mut h.state_mut().ui.command_hotkeys, cmd, false).unwrap();
        key(&mut h, k, CTRL);
        assert_ne!(current(&h), before);
    }
}

#[test]
fn hotkey_commands_reject_conflicts_and_clear_bindings() {
    let mut h = harness();
    h.state_mut().run("ui.assignHotkey", serde_json::json!({"command":"home.bold","chord":"F13"})).unwrap();
    assert!(h.state_mut().run("ui.assignHotkey", serde_json::json!({"command":"home.italic","chord":"F13"})).is_err());
    key(&mut h, Key::F13, Modifiers::NONE);
    assert!(style(&h, "A1").font.bold);
    h.state_mut().run("ui.clearHotkey", serde_json::json!({"command":"home.bold"})).unwrap();
    assert!(h.state().ui.command_hotkeys.is_empty());
}
