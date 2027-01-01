//! Form dialogs open ready to type, as in Excel: Alt+H, O, W then a number and Enter sets the
//! column width without clicking into the field first.

use crate::common::Harness;
use egui::{Event, Key, vec2};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

fn harness() -> egui_kittest::Harness<'static, SheetApp> {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("selection.set", json!({"cell": "C3"})).unwrap();
    let mut h = crate::common::builder().with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(6);
    h
}

fn type_and_enter(h: &mut egui_kittest::Harness<'static, SheetApp>, text: &str) {
    for c in text.chars() {
        h.input_mut().events.push(Event::Text(c.to_string()));
        h.run_steps(1);
    }
    h.key_press(Key::Enter);
    h.run_steps(6);
}

#[test]
fn column_width_opens_with_the_width_ready_to_type() {
    let mut h = harness();
    h.state_mut().open_dialog("columnWidth", json!({}));
    h.run_steps(6);
    type_and_enter(&mut h, "12");
    assert!(h.state().dialog.is_none(), "Enter confirmed the dialog");
    let chars = {
        let d = h.state().session.active().unwrap();
        let sheet = d.wb.active().unwrap();
        gridcraft_engine::cmd::format::points_to_chars(sheet.col_width(CellRef::parse("C3").unwrap().col) as f64)
    };
    assert!((chars - 12.0).abs() < 0.2, "column C is 12 characters wide, got {chars}");
}

#[test]
fn row_height_opens_with_the_height_ready_to_type() {
    let mut h = harness();
    h.state_mut().open_dialog("rowHeight", json!({}));
    h.run_steps(6);
    let shown = h.state().dialog.as_ref().and_then(|d| d.values.get("points")).and_then(|v| v.as_f64());
    assert!(shown.is_some_and(|v| (v - 15.0).abs() < 0.01), "a default row opens at 15 points, got {shown:?}");
    type_and_enter(&mut h, "30");
    assert!(h.state().dialog.is_none(), "Enter confirmed the dialog");
    let height = {
        let d = h.state().session.active().unwrap();
        d.wb.active().unwrap().row_height(CellRef::parse("C3").unwrap().row)
    };
    assert!((height as f64 - 40.0).abs() < 0.6, "row 3 is 30 points (40 pixels) high, got {height}");
}

#[test]
fn command_search_arrow_and_page_keys_move_the_selection_and_keep_the_search_focused() {
    let mut h = harness();
    h.state_mut().open_dialog("commandSearch", json!({}));
    h.run_steps(6);
    h.input_mut().events.push(Event::Text("a".into()));
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.list_index), Some(0));
    for _ in 0..2 {
        h.key_press(Key::ArrowDown);
        h.run_steps(2);
    }
    assert_eq!(h.state().dialog.as_ref().map(|d| d.list_index), Some(2), "two ArrowDown presses");
    h.key_press(Key::PageDown);
    h.run_steps(2);
    let after_page = h.state().dialog.as_ref().map(|d| d.list_index).unwrap_or(0);
    assert!(after_page > 2, "PageDown moved past the third row, got {after_page}");
    assert!(h.ctx.memory(|m| m.focused()).is_some(), "the search field kept focus");
}

/// The palette displays the engine metadata unchanged on either runtime OS.
#[test]
fn command_search_shows_engine_shortcuts() {
    use egui::os::OperatingSystem;

    for os in [OperatingSystem::Windows, OperatingSystem::Mac] {
        let mut h = harness();
        h.ctx.set_os(os);
        h.run_steps(2);

        h.state_mut().open_dialog("commandSearch", json!({}));
        h.run_steps(6);

        for (query, expected) in [
            ("home.bold", if os == OperatingSystem::Mac { "Bold  (Cmd+B)" } else { "Bold  (Ctrl+B)" }),
            ("data.filter", "Filter  (Ctrl+Shift+L)"),
            ("edit.copy", if os == OperatingSystem::Mac { "Copy  (Cmd+C)" } else { "Copy  (Ctrl+C)" }),
            ("edit.paste", if os == OperatingSystem::Mac { "Paste  (Cmd+V)" } else { "Paste  (Ctrl+V)" }),
            ("home.italic", if os == OperatingSystem::Mac { "Italic  (Cmd+I)" } else { "Italic  (Ctrl+I)" }),
            ("home.underline", if os == OperatingSystem::Mac { "Underline  (Cmd+U)" } else { "Underline  (Ctrl+U)" }),
            ("edit.fillDown", if os == OperatingSystem::Mac { "Fill Down  (Cmd+D)" } else { "Fill Down  (Ctrl+D)" }),
            ("edit.flashFill", "Flash Fill  (Ctrl+E)"),
            ("home.alignLeft", if os == OperatingSystem::Mac { "Align Left  (Cmd+L)" } else { "Align Left    Home" }),
            ("home.alignCenter", if os == OperatingSystem::Mac { "Center  (Cmd+E)" } else { "Center    Home" }),
            ("selection.row", "Select Entire Row  (Shift+Space)"),
            ("selection.column", "Select Entire Column  (Ctrl+Space)"),
            ("data.group", if os == OperatingSystem::Mac { "Group  (Cmd+Shift+K)" } else { "Group  (Alt+Shift+Right)" }),
            ("data.ungroup", if os == OperatingSystem::Mac { "Ungroup  (Cmd+Shift+J)" } else { "Ungroup  (Alt+Shift+Left)" }),
        ] {
            h.state_mut().dialog.as_mut().unwrap().search = query.into();
            h.run_steps(3);
            h.get_by_label_contains(expected);
        }
    }
}

/// Paste Special uses the engine's shortcut metadata when enabled.
#[test]
fn command_search_shows_paste_special_metadata() {
    use egui::os::OperatingSystem;

    for os in [OperatingSystem::Windows, OperatingSystem::Mac] {
        let mut h = harness();
        h.ctx.set_os(os);
        h.run_steps(2);

        h.state_mut().session.execute("cell.set", json!({"cell": "C3", "input": "copied"})).unwrap();

        h.state_mut().session.execute("edit.copy", json!({"range": "C3"})).unwrap();

        h.state_mut().open_dialog("commandSearch", json!({}));
        h.run_steps(6);

        h.state_mut().dialog.as_mut().unwrap().search = "edit.pasteSpecial".into();
        h.run_steps(3);

        h.get_by_label_contains(if os == OperatingSystem::Mac { "Paste Special…  (Ctrl+Cmd+V)" } else { "Paste Special…  (Ctrl+Alt+V)" });
    }
}

/// The engine registry is the authoritative shortcut source.
#[test]
fn command_palette_shortcuts_come_from_engine_metadata() {
    let session = gridcraft_engine::Session::new();
    let commands = session.commands();

    for (id, mac, other) in [
        ("home.bold", Some("Cmd+B"), Some("Ctrl+B")),
        ("edit.find", Some("Cmd+F"), Some("Ctrl+F")),
        ("edit.selectAll", Some("Cmd+A"), Some("Ctrl+A")),
        ("edit.undo", Some("Cmd+Z"), Some("Ctrl+Z")),
        ("edit.redo", Some("Cmd+Y"), Some("Ctrl+Y")),
        ("edit.copy", Some("Cmd+C"), Some("Ctrl+C")),
        ("edit.cut", Some("Cmd+X"), Some("Ctrl+X")),
        ("edit.paste", Some("Cmd+V"), Some("Ctrl+V")),
        ("edit.fillDown", Some("Cmd+D"), Some("Ctrl+D")),
        ("edit.fillRight", Some("Cmd+R"), Some("Ctrl+R")),
        ("home.italic", Some("Cmd+I"), Some("Ctrl+I")),
        ("home.underline", Some("Cmd+U"), Some("Ctrl+U")),
        ("edit.pasteSpecial", Some("Ctrl+Cmd+V"), Some("Ctrl+Alt+V")),
        ("home.alignLeft", Some("Cmd+L"), None),
        ("home.alignCenter", Some("Cmd+E"), None),
        ("data.group", Some("Cmd+Shift+K"), Some("Alt+Shift+Right")),
        ("data.ungroup", Some("Cmd+Shift+J"), Some("Alt+Shift+Left")),
        ("edit.flashFill", Some("Ctrl+E"), Some("Ctrl+E")),
        ("data.filter", Some("Ctrl+Shift+L"), Some("Ctrl+Shift+L")),
        ("selection.row", Some("Shift+Space"), Some("Shift+Space")),
        ("selection.column", Some("Ctrl+Space"), Some("Ctrl+Space")),
    ] {
        let command = commands.iter().find(|c| c.id == id).unwrap();
        assert_eq!(command.shortcut_for_platform(true), mac.map(str::to_string), "{id}: macOS");
        assert_eq!(command.shortcut_for_platform(false), other.map(str::to_string), "{id}: Windows/Linux");
    }

    for (id, legacy) in
        [("data.group", "Alt+Shift+Right"), ("data.ungroup", "Alt+Shift+Left"), ("home.alignLeft", "Cmd+L"), ("home.alignCenter", "Cmd+E")]
    {
        let command = commands.iter().find(|c| c.id == id).unwrap();
        assert_eq!(command.shortcut, Some(legacy), "{id}: legacy CLI shortcut");
    }

    let command = commands.iter().find(|c| c.id == "home.alignRight").unwrap();
    assert_eq!(command.shortcut_for_platform(true), None);
    assert_eq!(command.shortcut_for_platform(false), None);
}
/// Current Region displays the shortcut declared in engine metadata.
#[test]
fn command_search_shows_current_region_shortcut() {
    use egui::os::OperatingSystem;

    for (os, expected) in
        [(OperatingSystem::Windows, "Select Current Region  (Ctrl+Shift+8)"), (OperatingSystem::Mac, "Select Current Region  (Ctrl+Shift+8)")]
    {
        let mut h = harness();
        h.ctx.set_os(os);
        h.run_steps(2);

        h.state_mut().open_dialog("commandSearch", json!({}));
        h.run_steps(6);

        h.state_mut().dialog.as_mut().unwrap().search = "selection.currentRegion".into();

        h.run_steps(3);
        h.get_by_label_contains(expected);
    }
}

/// Disabled commands are absent; commands without shortcuts show no invented keys.
#[test]
fn command_search_hides_disabled_and_handles_missing_shortcuts() {
    use egui::os::OperatingSystem;

    for os in [OperatingSystem::Windows, OperatingSystem::Mac] {
        let mut h = harness();
        h.ctx.set_os(os);
        h.run_steps(2);

        // Undo is disabled in a fresh workbook with no undo history.
        let undo = h.state().session.commands().into_iter().find(|c| c.id == "edit.undo").unwrap();

        assert!(!undo.enabled, "Undo should initially be disabled");

        h.state_mut().open_dialog("commandSearch", json!({}));
        h.run_steps(6);

        h.state_mut().dialog.as_mut().unwrap().search = "edit.undo".into();
        h.run_steps(3);

        assert!(
            h.query_by_label("Undo  (Cmd+Z)    Edit").is_none() && h.query_by_label("Undo  (Ctrl+Z)    Edit").is_none(),
            "Disabled Undo must not appear in the palette"
        );

        // Align Right has no shortcut on either platform.
        h.state_mut().dialog.as_mut().unwrap().search = "home.alignRight".into();
        h.run_steps(3);

        let align = h.state().session.commands().into_iter().find(|c| c.id == "home.alignRight").unwrap();

        assert_eq!(align.shortcut_for_platform(os == OperatingSystem::Mac), None);

        h.get_by_label_contains("Align Right    Home");
    }
}

/// #2189: A failed rename must not dismiss its own error on Enter.
#[test]
fn failed_rename_enter_keeps_error_visible() {
    let mut h = harness();
    h.state_mut().open_dialog("renameSheet", json!({}));
    h.run_steps(4);

    h.state_mut().dialog.as_mut().unwrap().values.insert("name".into(), json!("a/b"));

    h.key_press(Key::Enter);
    h.run_steps(3);

    assert!(h.state().dialog.is_some(), "failed dialog stays open");
    assert!(
        h.state().message.as_ref().is_some_and(|(_, text)| text.contains("A sheet name can't contain any of these characters: : \\ / ? * [ ]")),
        "Enter must leave the invalid-sheet-name error visible: {:?}",
        h.state().message
    );

    assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().name, "Sheet1", "invalid rename must not change the sheet");

    // The next Enter dismisses the error, not the dialog.
    h.key_press(Key::Enter);
    h.run_steps(3);

    assert!(h.state().message.is_none(), "second Enter dismisses error");
    assert!(h.state().dialog.is_some(), "rename dialog stays editable");

    // After dismissing the error, the dialog remains usable for a valid rename.
    h.state_mut().dialog.as_mut().unwrap().values.insert("name".into(), json!("Renamed"));
    h.key_press(Key::Enter);
    h.run_steps(3);

    assert!(h.state().dialog.is_none(), "valid rename confirms and closes dialog");
    assert!(h.state().message.is_none(), "valid rename leaves no error");
    assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().name, "Renamed");
}

/// Mouse OK still shows the error; Escape dismisses only the message.
#[test]
fn failed_rename_click_keeps_error_until_escape() {
    let mut h = harness();
    h.state_mut().open_dialog("renameSheet", json!({}));
    h.run_steps(4);

    h.state_mut().dialog.as_mut().unwrap().values.insert("name".into(), json!("a/b"));

    h.get_by_label_contains("OK").click();
    h.run_steps(3);

    assert!(h.state().message.is_some(), "mouse OK shows error");
    assert!(h.state().dialog.is_some());

    h.key_press(Key::Escape);
    h.run_steps(3);

    assert!(h.state().message.is_none(), "Escape dismisses error");
    assert!(h.state().dialog.is_some(), "Escape keeps dialog open");
}

/// #2189: Clicking the message box's OK button dismisses only the error and leaves the dialog usable.
#[test]
fn failed_rename_message_box_ok_dismisses_error_and_recovers() {
    let mut h = harness();
    h.state_mut().open_dialog("renameSheet", json!({}));
    h.run_steps(4);

    h.state_mut().dialog.as_mut().unwrap().values.insert("name".into(), json!("a/b"));
    h.key_press(Key::Enter);
    h.run_steps(3);

    assert!(h.state().message.is_some(), "invalid rename shows message box");
    assert!(h.state().dialog.is_some(), "rename dialog remains open behind message box");

    // `message_box` renders `"  OK  "` while `dialogs::show::ok_cancel` renders `"   OK   "`.
    assert_eq!(h.query_all_by_label("  OK  ").count(), 1, "message box OK button is uniquely selectable");
    h.get_by_label("  OK  ").click();
    h.run_steps(3);

    assert!(h.state().message.is_none(), "clicking message box OK dismisses the error");
    assert!(h.state().dialog.is_some(), "rename dialog stays open after dismissing message box");
    assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().name, "Sheet1");

    // Verify recovery after dismissing via mouse OK.
    h.state_mut().dialog.as_mut().unwrap().values.insert("name".into(), json!("Recovered"));
    h.key_press(Key::Enter);
    h.run_steps(3);

    assert!(h.state().dialog.is_none(), "recovered rename closes dialog");
    assert!(h.state().message.is_none());
    assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().name, "Recovered");
}

/// #2189: A pre-existing `state.message` consumes Enter and Escape before the underlying dialog.
#[test]
fn existing_message_takes_enter_and_escape_before_open_dialog() {
    let mut h = harness();
    h.state_mut().open_dialog("renameSheet", json!({}));
    h.run_steps(4);

    h.state_mut().dialog.as_mut().unwrap().values.insert("name".into(), json!("LaterName"));
    h.state_mut().message = Some(("Alert".into(), "Existing alert".into()));
    h.run_steps(2);

    h.key_press(Key::Enter);
    h.run_steps(3);

    assert!(h.state().message.is_none(), "Enter dismisses pre-existing message");
    assert!(h.state().dialog.is_some(), "dialog stays open because message owned Enter");
    assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().name, "Sheet1", "draft name was not submitted");

    h.state_mut().message = Some(("Alert".into(), "Second alert".into()));
    h.run_steps(2);

    h.key_press(Key::Escape);
    h.run_steps(3);

    assert!(h.state().message.is_none(), "Escape dismisses pre-existing message");
    assert!(h.state().dialog.is_some(), "dialog stays open because message owned Escape");
    assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().name, "Sheet1");

    // Once the message is gone, Enter confirms the still-open dialog.
    h.key_press(Key::Enter);
    h.run_steps(3);

    assert!(h.state().dialog.is_none(), "Enter confirms dialog after message dismissal");
    assert!(h.state().message.is_none());
    assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().name, "LaterName");
}

/// #2189: Ctrl+Escape while an error message is open must not close the dialog behind it or lose the draft.
#[test]
fn ctrl_escape_does_not_close_dialog_behind_error_message() {
    let mut h = harness();
    h.state_mut().open_dialog("renameSheet", json!({}));
    h.run_steps(4);

    h.state_mut().dialog.as_mut().unwrap().values.insert("name".into(), json!("a/b"));
    h.key_press(Key::Enter);
    h.run_steps(3);

    assert!(h.state().message.is_some());
    assert!(h.state().dialog.is_some());

    h.key_press_modifiers(egui::Modifiers::CTRL, Key::Escape);
    h.run_steps(3);

    assert!(h.state().message.is_some(), "Ctrl+Escape does not dismiss the error alert");
    assert!(h.state().dialog.is_some(), "Ctrl+Escape must not close the dialog behind the alert");
    assert_eq!(h.state().dialog.as_ref().unwrap().values.get("name"), Some(&json!("a/b")), "rename draft remains intact");

    // Plain Escape still dismisses only the message.
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.state().message.is_none());
    assert!(h.state().dialog.is_some());
}

/// #2189: Holding Enter (OS key-repeat) after a failed rename keeps the error visible until a fresh press.
#[test]
fn held_enter_key_repeat_does_not_dismiss_error_message() {
    let mut h = harness();
    h.state_mut().open_dialog("renameSheet", json!({}));
    h.run_steps(4);

    h.state_mut().dialog.as_mut().unwrap().values.insert("name".into(), json!("a/b"));

    // Press and hold Enter (no release event yet) so egui tracks Key::Enter in `keys_down`.
    h.input_mut().events.push(egui::Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(3);

    assert!(h.state().message.is_some(), "initial held Enter shows error");
    assert!(h.state().dialog.is_some());

    // Subsequent OS key-repeat events while Enter remains held must not dismiss the alert.
    for _ in 0..2 {
        h.input_mut().events.push(egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        assert!(h.state().message.is_some(), "key-repeat Enter must not dismiss the error alert");
        assert!(h.state().dialog.is_some(), "key-repeat Enter must not close the dialog");
    }

    // Release the held Enter key, then press Enter fresh: dismisses the alert while keeping the dialog open.
    h.input_mut().events.push(egui::Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(1);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(h.state().message.is_none());
    assert!(h.state().dialog.is_some());
}

#[test]
fn command_search_allows_tab_to_leave_and_announces_highlighted_row() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::NodeT;
    let mut h = harness();
    h.state_mut().open_dialog("commandSearch", json!({}));
    h.run_steps(6);
    h.input_mut().events.push(Event::Text("a".into()));
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.list_index), Some(0));

    // Pressing Tab leaves the search field instead of trapping keyboard navigation.
    assert!(h.ctx.text_edit_focused(), "command search starts focused");
    h.key_press(Key::Tab);
    h.run_steps(2);
    assert!(!h.ctx.text_edit_focused(), "Tab can leave the command search input");

    // ArrowDown moves the highlight and announces the newly highlighted command through the live status node.
    let _ = craft_ui::runtime::frame::take_output(&h.ctx);
    h.input_mut().events.push(Event::Key { key: Key::ArrowDown, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
    h.step();
    assert_eq!(h.state().dialog.as_ref().map(|d| d.list_index), Some(1), "ArrowDown moves the highlight");
    let announced = h.state().dialog.as_ref().and_then(|d| d.values.get("_announced")).and_then(|v| v.as_str()).unwrap_or("").to_owned();
    assert!(!announced.is_empty(), "highlighted command is recorded for announcement");
    let announcements = craft_ui::runtime::frame::take_output(&h.ctx).announcements;
    assert_eq!(announcements, [announced.as_str()], "runtime announces the newly highlighted command");
    let status_text: String =
        h.query_all_by_role(Role::Status).filter_map(|n| n.accesskit_node().label().or_else(|| n.value())).collect::<Vec<_>>().join(" ");
    assert!(status_text.contains(&announced), "live status region announces highlighted command {announced:?}, got {status_text:?}");

    h.key_press(Key::ArrowUp);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.list_index), Some(0), "ArrowUp moves the highlight back");
}

#[test]
fn format_cells_font_size_slider_snaps_to_half_point_step_and_number_tab_controls_work() {
    use egui::{PointerButton, accesskit::Role};
    let mut h = harness();
    h.state_mut().open_dialog("formatCells", json!({}));
    h.run_steps(4);

    // Number tab uses the shared adapter controls: clicking a category and a preset updates the format.
    h.get_by_label("Currency").click();
    h.run_steps(3);
    h.get_by_label("0.00%").click();
    h.run_steps(3);
    let fmt = h.state().dialog.as_ref().unwrap().values["style"]["num_fmt"].as_str().unwrap_or("").to_string();
    assert_eq!(fmt, "0.00%", "Number tab preset compact action sets the format code");

    // Font tab: dragging the Size slider to an arbitrary track fraction snaps to a 0.5pt step.
    h.get_by_role_and_label(Role::Button, "Font").click();
    h.run_steps(4);
    let slider = h.get_by_role_and_label(Role::Slider, "Size").rect();
    let target = egui::pos2(slider.left() + slider.width() * 0.37, slider.center().y);
    h.input_mut().events.extend([
        Event::PointerMoved(target),
        Event::PointerButton { pos: target, button: PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
        Event::PointerButton { pos: target, button: PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE },
    ]);
    h.run_steps(4);
    let size = h.state().dialog.as_ref().unwrap().values["style"]["font"]["size"].as_f64().expect("font size stored");
    assert!(size > 11.0 && size < 72.0, "drag moved font size away from default: {size}");
    assert!(((size * 2.0) - (size * 2.0).round()).abs() < 1e-4, "font size snaps to 0.5pt steps, got {size}");
}

#[test]
fn about_dialog_fits_inside_minimum_window_width() {
    let mut session = Session::new();
    session.new_workbook();
    let mut h = crate::common::builder().with_size(vec2(640.0, 480.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.state_mut().open_dialog("about", json!({}));
    h.run_steps(6);
    let about_tab = h.get_by_label("About").rect();
    let models_tab = h.get_by_label("Models").rect();
    assert!(about_tab.left() >= 0.0 && models_tab.right() <= 640.0, "About dialog stays inside 640pt window: {about_tab:?} {models_tab:?}");
    let window_rect = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("about"))).expect("About window rect");
    assert!(window_rect.width() <= 640.0, "About dialog width {} fits within 640pt", window_rect.width());
    h.get_by_label("Contributors").click();
    h.run_steps(4);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::ComboBox, "Sort").is_some(), "Contributors Sort picker exposes accessible name 'Sort'");
}

#[test]
fn journal_dialog_truncates_large_entries_and_copies_full_command() {
    use egui::accesskit::Role;
    let mut h = harness();
    let payload = "A".repeat(4000);
    h.state_mut().session.journal.push(("file.open".into(), json!({"base64": payload})));
    h.state_mut().open_dialog("journal", json!({}));
    h.run_steps(6);

    let preview =
        h.get_all_by_role(Role::Label).filter_map(|n| n.value()).find(|v| v.starts_with("file.open ")).expect("journal preview label shown");
    assert!(preview.ends_with('…'), "long journal entry is truncated to a single preview line: {preview:?}");
    assert!(preview.chars().count() < 300, "preview stays bounded, got {} chars", preview.chars().count());

    h.get_all_by_role_and_label(Role::Button, "Copy").next().expect("row Copy button").click();
    h.run_steps(1);
    let copied = h.output().platform_output.commands.iter().find_map(|c| match c {
        egui::OutputCommand::CopyText(text) => Some(text.clone()),
        _ => None,
    });
    let copied = copied.expect("clicking Copy places the full journal entry on the clipboard");
    assert!(copied.starts_with("file.open ") && copied.contains(&payload), "copied entry contains the full untruncated payload");
}

#[test]
fn escape_closes_message_box_and_journal_after_clicking_selectable_text() {
    use egui::accesskit::Role;
    let mut h = harness();

    // Message box: clicking selectable message text then pressing Escape closes the message box.
    h.state_mut().message = Some(("Notice".into(), "Selectable alert details".into()));
    h.run_steps(4);
    let msg_pos = h.query_all_by_value("Selectable alert details").next().expect("message text shown").rect().center();
    for pressed in [true, false] {
        h.input_mut().events.extend([
            Event::PointerMoved(msg_pos),
            Event::PointerButton { pos: msg_pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE },
        ]);
        h.step();
    }
    h.run_steps(2);
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.state().message.is_none(), "Escape closes the message box after clicking selectable text");

    // Journal dialog: clicking a selectable mono line then pressing Escape closes the dialog.
    h.state_mut().session.journal.push(("cell.set".into(), json!({"cell": "A1", "input": "42"})));
    h.state_mut().open_dialog("journal", json!({}));
    h.run_steps(4);
    let row_pos =
        h.get_all_by_role(Role::Label).find(|n| n.value().is_some_and(|v| v.starts_with("cell.set "))).expect("journal entry row").rect().center();
    for pressed in [true, false] {
        h.input_mut().events.extend([
            Event::PointerMoved(row_pos),
            Event::PointerButton { pos: row_pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE },
        ]);
        h.step();
    }
    h.run_steps(2);
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.state().dialog.is_none(), "Escape closes the journal dialog after clicking selectable text");
}

#[test]
fn single_escape_closes_dialog_from_text_and_number_fields() {
    use egui::accesskit::Role;
    let mut h = harness();

    // Dialog Number field (Zoom Custom): one Escape closes the dialog immediately.
    h.state_mut().open_dialog("zoom", json!({}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::SpinButton, "Custom").focus();
    h.run_steps(2);
    h.input_mut().events.push(Event::Text("150".into()));
    h.run_steps(2);
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert!(h.state().dialog.is_none(), "one Escape closes Zoom from its Custom Number field");
    assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().zoom, 100, "Escape cancelled without changing zoom");

    // Dialog TextField (Format Cells Number tab Type field): one Escape closes the dialog immediately.
    h.state_mut().open_dialog("formatCells", json!({}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::TextInput, "Type (custom format code):").focus();
    h.run_steps(2);
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert!(h.state().dialog.is_none(), "one Escape closes Format Cells from its Type text field");
}

#[test]
fn enter_toggles_checkboxes_outside_dialogs() {
    use egui::accesskit::Role;
    let mut h = harness();

    // View ribbon Gridlines checkbox toggles on Enter.
    h.state_mut().ui.ribbon_tab = "View".into();
    h.run_steps(4);
    let was = h.state().session.active().unwrap().wb.active().unwrap().show_gridlines;
    h.get_by_role_and_label(Role::CheckBox, "Gridlines").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_ne!(h.state().session.active().unwrap().wb.active().unwrap().show_gridlines, was, "Enter toggles View › Gridlines checkbox");

    // File › Options checkbox toggles on Enter.
    h.get_by_role_and_label(Role::Button, "File").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Options").click();
    h.run_steps(3);
    let was_bar = h.state().session.prefs.formula_bar;
    h.get_by_role_and_label(Role::CheckBox, "Show formula bar").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_ne!(h.state().session.prefs.formula_bar, was_bar, "Enter toggles File › Options › Formula bar checkbox");
}

#[test]
fn long_picker_scrolls_selected_and_wrapped_rows_into_view() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::NodeT as _;
    let mut h = harness();
    let families = gridcraft_ui_egui::fonts::families();
    let first_font = families.first().expect("font catalog non-empty").clone();
    let last_font = families.last().expect("font catalog non-empty").clone();
    assert_ne!(first_font, last_font);

    h.state_mut().open_dialog("formatCells", json!({}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Font").click();
    h.run_steps(4);
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        d.values["style"]["font"]["name"] = json!(last_font);
    }
    h.run_steps(4);

    // Open the Font picker with keyboard Enter: focus lands on the last font and scrolls it into the popup.
    let picker = h.get_all_by_role(Role::ComboBox).find(|n| n.value().as_deref() == Some(last_font.as_str())).expect("Font picker");
    picker.focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(5);
    let listbox_rect = h.get_by_role(Role::ListBox).rect();
    let last_row = h.get_by_role_and_label(Role::ListBoxOption, &last_font);
    assert!(last_row.is_focused(), "opening Font picker focuses selected last font {last_font:?}");
    assert_eq!(last_row.accesskit_node().is_selected(), Some(true), "selected option exposes selected state");
    assert!(
        listbox_rect.contains(last_row.rect().center()),
        "selected last font is scrolled inside the popup clip: row={:?} list={listbox_rect:?}",
        last_row.rect()
    );

    // ArrowDown wraps from the last font to the first font and scrolls it back into view.
    h.key_press(Key::ArrowDown);
    h.run_steps(5);
    let listbox_rect = h.get_by_role(Role::ListBox).rect();
    let first_row = h.get_by_role_and_label(Role::ListBoxOption, &first_font);
    assert!(first_row.is_focused(), "ArrowDown wraps to first font {first_font:?}");
    assert_eq!(first_row.accesskit_node().is_selected(), Some(false), "unselected option exposes selected=false");
    assert!(
        listbox_rect.contains(first_row.rect().center()),
        "wrapped first font is scrolled inside the popup clip: row={:?} list={listbox_rect:?}",
        first_row.rect()
    );

    // Plain ArrowDown presses past the last visible row keep scrolling the focused row into view.
    let target_idx = 12.min(families.len().saturating_sub(1));
    let target_font = &families[target_idx];
    for _ in 0..target_idx {
        h.key_press(Key::ArrowDown);
        h.run_steps(3);
    }
    let listbox_rect = h.get_by_role(Role::ListBox).rect();
    let scrolled_row = h.get_by_role_and_label(Role::ListBoxOption, target_font);
    assert!(scrolled_row.is_focused(), "plain ArrowDown moves focus to {target_font:?}");
    assert!(
        listbox_rect.contains(scrolled_row.rect().center()),
        "plain ArrowDown past visible rows scrolls focused row {target_font:?} inside popup clip: row={:?} list={listbox_rect:?}",
        scrolled_row.rect()
    );
}

#[test]
fn shift_tab_focuses_last_dialog_control_and_wraps_create_from_selection_and_macro_editor() {
    use egui::{Modifiers, accesskit::Role};
    let mut h = harness();

    // Shift+Tab into Zoom lands on the last control (Cancel), not the first (200%).
    h.state_mut().open_dialog("zoom", json!({}));
    h.run_steps(4);
    h.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::Button, " Cancel ").is_focused(), "Shift+Tab focuses Cancel (last stop) in Zoom");
    h.state_mut().dialog = None;
    h.run_steps(2);

    // Create from Selection modal: Tab goes to first stop, Shift+Tab goes to last stop (Cancel).
    h.state_mut().session.execute("range.setValues", json!({"range": "A1:B2", "values": [["", "North"], ["Sales", 10]]})).unwrap();
    h.state_mut().session.execute("selection.set", json!({"range": "A1:B2"})).unwrap();
    h.state_mut().open_dialog("createFromSelection", json!({}));
    h.run_steps(4);
    h.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::Button, " Cancel ").is_focused(), "Shift+Tab lands on Cancel inside Create from Selection");
    h.state_mut().dialog = None;
    h.run_steps(2);

    // Macro editor: Tab and Shift+Tab keep focus inside the macro editor window.
    h.state_mut().open_dialog("macroEditor", json!({}));
    h.run_steps(4);
    let win_rect = h.ctx.memory(|m| m.area_rect(egui::Id::unique("gridcraft.macro_editor"))).expect("macro editor rect");
    h.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    h.run_steps(2);
    h.key_press(Key::Tab);
    h.run_steps(3);
    let first_focus = h.query_all_by(|n| n.is_focused()).next().expect("Tab focuses a control in macro editor").rect();
    assert!(win_rect.contains(first_focus.center()), "Tab lands inside macro editor: {first_focus:?} vs {win_rect:?}");

    h.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(3);
    let last_focus = h.query_all_by(|n| n.is_focused()).next().expect("Shift+Tab focuses a control in macro editor").rect();
    assert!(win_rect.contains(last_focus.center()), "Shift+Tab lands inside macro editor: {last_focus:?} vs {win_rect:?}");
    assert_ne!(first_focus, last_focus, "Shift+Tab focuses the last stop rather than the first in macro editor");
}

#[test]
fn goal_seek_grid_labels_stay_on_one_line() {
    use egui::accesskit::Role;
    let mut h = harness();
    h.state_mut().open_dialog("goalSeek", json!({}));
    h.run_steps(6);

    let set_cell = h.get_by_role_and_label(Role::Label, "Set cell:").rect();
    let changing = h.get_by_role_and_label(Role::Label, "By changing cell:").rect();
    assert!(
        changing.height() < set_cell.height() * 1.5 && changing.height() <= 24.0,
        "By changing cell: stays on a single line instead of wrapping: changing={changing:?} set_cell={set_cell:?}"
    );
}

#[test]
fn long_font_name_does_not_widen_format_cells_dialog() {
    use egui::accesskit::Role;
    let mut h = harness();
    h.state_mut().open_dialog("formatCells", json!({}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Font").click();
    h.run_steps(4);
    let baseline = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("formatCells"))).expect("Format Cells rect").width();

    let long_font = "Extraordinarily Long Custom Typeface Family Name With Extended Styles That Must Elide Instead Of Widening Format Cells";
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        d.values["style"]["font"]["name"] = json!(long_font);
    }
    h.run_steps(4);
    let after = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("formatCells"))).expect("Format Cells rect");
    assert!(after.width() <= baseline + 2.0, "long font name must not widen Format Cells: baseline={baseline} after={}", after.width());
    let font_label = h.get_by_role_and_label(Role::Label, "Font").rect();
    assert!(after.contains_rect(font_label), "Font label stays inside Format Cells: label={font_label:?} dialog={after:?}");
}

#[test]
fn format_cells_number_tab_keeps_ok_and_cancel_reachable_in_420pt_window() {
    use egui::accesskit::Role;
    let mut session = Session::new();
    session.new_workbook();
    let mut h = crate::common::builder().with_size(vec2(640.0, 420.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    h.state_mut().open_dialog("formatCells", json!({}));
    h.run_steps(6);

    let ok_rect = h.get_by_role_and_label(Role::Button, "   OK   ").rect();
    let cancel_rect = h.get_by_role_and_label(Role::Button, " Cancel ").rect();
    assert!(ok_rect.top() >= 0.0 && ok_rect.bottom() <= 420.0, "OK stays reachable in 420pt window: {ok_rect:?}");
    assert!(cancel_rect.top() >= 0.0 && cancel_rect.bottom() <= 420.0, "Cancel stays reachable in 420pt window: {cancel_rect:?}");

    h.get_by_role_and_label(Role::Button, "   OK   ").click();
    h.run_steps(3);
    assert!(h.state().dialog.is_none(), "OK works in the 420pt-tall window");
}

#[test]
fn enter_confirms_solver_solver_options_and_record_macro_from_checkboxes_and_radios() {
    use egui::accesskit::Role;
    let mut h = harness();

    // Solver Options: Enter on Require Bounds on Variables confirms OK and returns to Solver Parameters.
    h.state_mut().open_dialog("solver", json!({"optionsView": true}));
    h.run_steps(4);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.title.as_str()), Some("Solver Options"));
    h.get_by_role_and_label(Role::CheckBox, "Require Bounds on Variables").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.title.as_str()), Some("Solver Parameters"), "Enter on Solver Options checkbox confirms OK");

    // Solver Parameters: Enter on Max/Min radio or Make Unconstrained Variables Non-Negative triggers Solve.
    h.state_mut().session.execute("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
    h.state_mut().session.execute("cell.set", json!({"cell": "B1", "input": "=A1"})).unwrap();
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        d.values.insert("objective".into(), json!("B1"));
        d.values.insert("variables".into(), json!("A1"));
        d.values.insert("constraints".into(), json!(["A1 <= 5"]));
    }
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Make Unconstrained Variables Non-Negative").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert_ne!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("solver"), "Enter on Solver checkbox triggers Solve");
    h.state_mut().dialog = None;
    h.state_mut().message = None;
    h.run_steps(2);

    // Record Macro: Enter on Use Relative References starts recording.
    h.state_mut().open_dialog("recordMacro", json!({}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::CheckBox, "Use Relative References").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Enter on Record Macro checkbox confirms OK");
    assert!(h.state().session.is_recording(), "Record Macro started recording");
}

#[test]
fn enter_selects_radio_buttons_outside_dialogs_in_file_options() {
    use egui::accesskit::Role;
    let mut h = harness();
    h.get_by_role_and_label(Role::Button, "File").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Options").click();
    h.run_steps(4);

    assert_eq!(h.state().session.active().unwrap().wb.calc.mode, gridcraft_engine::model::CalcMode::Automatic);
    h.get_by_role_and_label(Role::RadioButton, "Manual").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(
        h.state().session.active().unwrap().wb.calc.mode,
        gridcraft_engine::model::CalcMode::Manual,
        "Enter on Manual radio in File › Options selects Manual"
    );
}

#[test]
fn format_cells_font_size_shows_shortest_f32_and_number_presets_scroll_on_tab() {
    use egui::accesskit::Role;
    let mut h = harness();
    h.state_mut().open_dialog("formatCells", json!({}));
    h.run_steps(4);

    // Number tab: Tabbing through presets scrolls the last preset ("@") into view.
    let win = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("formatCells"))).expect("Format Cells rect");
    let first_preset = h.get_by_role_and_label(Role::Button, "0");
    let first_top = first_preset.rect().top();
    first_preset.focus();
    h.run_steps(2);
    let mut reached_at = false;
    for _ in 0..24 {
        h.key_press(Key::Tab);
        h.run_steps(2);
        if h.query_by_role_and_label(Role::Button, "@").is_some_and(|n| n.is_focused()) {
            reached_at = true;
            break;
        }
    }
    assert!(reached_at, "Tab reaches '@' preset in Format Cells Number tab");
    let at_rect = h.get_by_role_and_label(Role::Button, "@").rect();
    assert!(
        at_rect.top() >= first_top - 4.0 && at_rect.bottom() <= win.bottom(),
        "'@' preset is scrolled into view inside Format Cells: at={at_rect:?} first_top={first_top} win={win:?}"
    );

    // Font tab: 11.1f32 displays cleanly as "11.1" without stray binary-float digits.
    h.get_by_role_and_label(Role::Button, "Font").click();
    h.run_steps(4);
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        d.values["style"]["font"]["size"] = json!(11.1_f32);
    }
    h.run_steps(4);
    let size_field = h.get_by_role_and_label(Role::SpinButton, "Size");
    let val = size_field.value().unwrap_or_default();
    assert_eq!(val, "11.1", "Font size 11.1f32 displays cleanly without stray digits, got {val:?}");
}

#[test]
fn command_journal_and_go_to_scroll_virtualized_rows_on_tab() {
    use egui::accesskit::Role;
    let mut h = harness();
    for i in 1..=35 {
        h.state_mut().session.execute("cell.set", json!({"cell": format!("A{i}"), "input": i.to_string()})).unwrap();
    }
    h.state_mut().open_dialog("journal", json!({}));
    h.run_steps(4);

    let initial_copies = h.query_all_by_role_and_label(Role::Button, "Copy").count();
    assert!(initial_copies < 35, "Command Journal virtualizes rows (initially {initial_copies})");
    h.query_all_by_role_and_label(Role::Button, "Copy").next().expect("first Copy button").focus();
    h.run_steps(2);
    let mut saw_older = false;
    for _ in 0..80 {
        h.key_press(Key::Tab);
        h.run_steps(2);
        if h.query_all_by_label_contains("\"A1\"").next().is_some() {
            saw_older = true;
            break;
        }
    }
    assert!(saw_older, "Tab in Command Journal scrolls down to older entries (A1)");
    h.state_mut().dialog = None;
    h.run_steps(2);

    // Go To with many named ranges: the ListBox is one Tab stop and ArrowDown scrolls virtualized
    // rows past initially visible entries to Name30.
    for i in 1..=30 {
        h.state_mut().session.execute("formulas.defineName", json!({"name": format!("Name{i:02}"), "refersTo": format!("=Sheet1!$A${i}")})).unwrap();
    }
    h.state_mut().open_dialog("goTo", json!({}));
    h.run_steps(4);
    assert!(h.query_by_label("Name30").is_none(), "Name30 starts scrolled out of view in Go To");
    h.get_by_role_and_label(Role::ListBoxOption, "Name01").focus();
    h.run_steps(2);
    let mut saw_last = false;
    for _ in 0..35 {
        h.key_press(Key::ArrowDown);
        h.run_steps(2);
        if h.query_by_role_and_label(Role::ListBoxOption, "Name30").is_some_and(|n| n.is_focused()) {
            saw_last = true;
            break;
        }
    }
    assert!(saw_last, "ArrowDown in Go To scrolls virtualized named ranges to Name30");
    let list_rect = h.get_by_role_and_label(Role::ListBox, "Named ranges and recent references").rect();
    let last_rect = h.get_by_role_and_label(Role::ListBoxOption, "Name30").rect();
    assert!(list_rect.contains(last_rect.center()), "Name30 scrolled inside Go To list bounds");
    h.key_press(Key::Tab);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::TextInput, "Reference:").is_focused(), "Tab leaves the Go To list to Reference:");
}

#[test]
fn data_analysis_output_radio_enter_confirms_without_changing_choice() {
    use egui::accesskit::Role;
    let mut h = harness();
    h.state_mut().session.execute("range.setValues", json!({"range": "A1:A4", "values": [[1], [2], [3], [4]]})).unwrap();
    h.state_mut().open_dialog("analysisToolPak", json!({}));
    h.run_steps(4);
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        d.values.insert("pick".into(), json!("descriptive"));
    }
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "   OK   ").click();
    h.run_steps(4);
    {
        let d = h.state_mut().dialog.as_mut().unwrap();
        d.values.insert("input".into(), json!("A1:A4"));
        d.values.insert("outputTo".into(), json!("newSheet"));
    }
    h.run_steps(3);

    // Focus the selected New Worksheet Ply radio, arrow to unselected Output Range:, and press Enter:
    // Enter confirms with New Worksheet Ply still chosen rather than switching to Output Range:.
    h.get_by_role_and_label(Role::RadioButton, "New Worksheet Ply:").focus();
    h.run_steps(2);
    h.key_press(Key::ArrowUp);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::RadioButton, "Output Range:").is_focused());
    assert_eq!(h.state().dialog.as_ref().unwrap().values["outputTo"], json!("newSheet"));
    let sheets_before = h.state().session.active().unwrap().wb.sheets.len();
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Enter confirms Data Analysis dialog");
    assert_eq!(
        h.state().session.active().unwrap().wb.sheets.len(),
        sheets_before + 1,
        "Enter kept New Worksheet Ply instead of switching to Output Range before confirming"
    );
}

/// Opens Data Analysis on Descriptive Statistics with an input range and Output Range chosen.
fn descriptive_statistics_to_a_range(h: &mut egui_kittest::Harness<'static, SheetApp>) {
    h.state_mut().session.execute("range.setValues", json!({"range": "A1:A4", "values": [[1], [2], [3], [4]]})).unwrap();
    h.state_mut().open_dialog("analysisToolPak", json!({}));
    h.run_steps(4);
    h.state_mut().dialog.as_mut().unwrap().values.insert("pick".into(), json!("descriptive"));
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "   OK   ").click();
    h.run_steps(4);
    let d = h.state_mut().dialog.as_mut().unwrap();
    d.values.insert("input".into(), json!("A1:A4"));
    d.values.insert("outputTo".into(), json!("range"));
    h.run_steps(3);
}

#[test]
fn data_analysis_new_worksheet_name_is_typed_chosen_and_confirmed_by_enter() {
    use egui::accesskit::Role;
    let mut h = harness();
    descriptive_statistics_to_a_range(&mut h);

    h.get_by_role_and_label(Role::TextInput, "New Worksheet Ply").click();
    h.run_steps(3);
    h.input_mut().events.push(Event::Text("Stas".into()));
    h.run_steps(2);
    // The arrow moves the caret in the box. It does not move the choice to Output Range.
    h.key_press(Key::ArrowLeft);
    h.run_steps(2);
    h.input_mut().events.push(Event::Text("t".into()));
    h.run_steps(2);
    let d = h.state().dialog.as_ref().unwrap();
    assert_eq!(d.values["newSheet"], json!("Stats"));
    assert_eq!(d.values["outputTo"], json!("newSheet"), "typing a name chooses New Worksheet Ply");

    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Enter in the name box confirms the dialog");
    assert!(h.state().session.active().unwrap().wb.sheet_index("Stats").is_some(), "the results go to a sheet with the typed name");
}

#[test]
fn data_analysis_escape_in_the_new_worksheet_name_cancels_the_dialog() {
    use egui::accesskit::Role;
    let mut h = harness();
    descriptive_statistics_to_a_range(&mut h);
    let sheets_before = h.state().session.active().unwrap().wb.sheets.len();

    h.get_by_role_and_label(Role::TextInput, "New Worksheet Ply").click();
    h.run_steps(3);
    h.input_mut().events.push(Event::Text("Stats".into()));
    h.run_steps(2);
    h.key_press(Key::Escape);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Escape in the name box closes the dialog");
    assert_eq!(h.state().session.active().unwrap().wb.sheets.len(), sheets_before, "and nothing is written");
}

#[test]
fn data_analysis_list_tab_space_enter_and_accessibility_focus() {
    use egui::accesskit::{Action, ActionRequest, Role};
    use egui_kittest::kittest::NodeT as _;

    let mut h = harness();
    h.state_mut().open_dialog("analysisToolPak", json!({}));
    h.run_steps(4);

    // Tab enters the Analysis Tools list on the first tool without selecting or opening it.
    h.key_press(Key::Tab);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Anova: Single Factor").is_focused());
    assert_eq!(h.state().dialog.as_ref().unwrap().title, "Data Analysis");

    // Space selects only without opening the tool form.
    h.key_press(Key::Space);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().title, "Data Analysis");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["pick"], json!("anovaSingle"));

    // ArrowDown to Histogram; Space still keeps the tool list open; Enter opens Histogram's form.
    for _ in 0..9 {
        h.key_press(Key::ArrowDown);
        h.run_steps(2);
    }
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Histogram").is_focused());
    h.key_press(Key::Space);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().title, "Data Analysis", "Space on Histogram selects without confirming");
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert_eq!(h.state().dialog.as_ref().unwrap().title, "Histogram", "Enter on focused Histogram opens its form");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["tool"], json!("histogram"));

    // Screen-reader Action::Focus on another tool moves the lead and Enter opens that tool.
    h.state_mut().open_dialog("analysisToolPak", json!({}));
    h.run_steps(4);
    let (target_node, target_tree) = h.get_by_role_and_label(Role::ListBoxOption, "Descriptive Statistics").accesskit_node().locate();
    h.input_mut().events.push(Event::AccessKitActionRequest(ActionRequest { action: Action::Focus, target_node, target_tree, data: None }));
    h.run_steps(4);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Descriptive Statistics").is_focused());
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert_eq!(h.state().dialog.as_ref().unwrap().title, "Descriptive Statistics");
}

#[test]
fn recommended_charts_list_tab_space_enter_and_accessibility_focus() {
    use egui::accesskit::{Action, ActionRequest, Role};
    use egui_kittest::kittest::NodeT as _;

    let mut h = harness();
    h.state_mut()
        .session
        .execute("range.setValues", json!({"range": "A1", "values": [["Fruit", "Sales"], ["Apples", 5], ["Pears", 3], ["Plums", 2]]}))
        .unwrap();
    h.state_mut().session.execute("selection.set", json!({"range": "A1:B4"})).unwrap();
    h.state_mut().open_dialog("recommendedCharts", json!({}));
    h.run_steps(4);

    // Tab enters the dialog through its tab buttons into the Chart types list.
    let mut reached_list = false;
    for _ in 0..6 {
        h.key_press(Key::Tab);
        h.run_steps(2);
        if h.query_all_by_role(Role::ListBoxOption).any(|n| n.is_focused()) {
            reached_list = true;
            break;
        }
    }
    assert!(reached_list, "Tab reaches the Chart types list");
    assert!(h.state().session.active().unwrap().wb.active().unwrap().charts.is_empty());

    // ArrowDown to Pie, Space selects without inserting, Enter inserts Pie and closes the dialog.
    let mut focused_pie = h.query_by_role_and_label(Role::ListBoxOption, "Pie").is_some_and(|n| n.is_focused());
    for _ in 0..8 {
        if focused_pie {
            break;
        }
        h.key_press(Key::ArrowDown);
        h.run_steps(2);
        focused_pie = h.query_by_role_and_label(Role::ListBoxOption, "Pie").is_some_and(|n| n.is_focused());
    }
    assert!(focused_pie, "ArrowDown reaches Pie in Recommended Charts");
    h.key_press(Key::Space);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("recommendedCharts"), "Space selects without inserting");
    assert!(h.state().session.active().unwrap().wb.active().unwrap().charts.is_empty());
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Enter inserts the focused chart and closes Recommended Charts");
    let kinds: Vec<_> = h.state().session.active().unwrap().wb.active().unwrap().charts.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [gridcraft_engine::model::ChartKind::Pie]);

    // Screen-reader Action::Focus on another chart moves focus and Enter inserts that chart.
    h.state_mut().open_dialog("recommendedCharts", json!({}));
    h.run_steps(4);
    let (target_node, target_tree) = h.get_by_role_and_label(Role::ListBoxOption, "Pie").accesskit_node().locate();
    h.input_mut().events.push(Event::AccessKitActionRequest(ActionRequest { action: Action::Focus, target_node, target_tree, data: None }));
    h.run_steps(4);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Pie").is_focused());
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none());
    let kinds: Vec<_> = h.state().session.active().unwrap().wb.active().unwrap().charts.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [gridcraft_engine::model::ChartKind::Pie, gridcraft_engine::model::ChartKind::Pie]);
}

#[test]
fn format_cells_category_presets_and_borders_space_selects_and_enter_confirms() {
    use egui::accesskit::{Action, ActionRequest, Role};
    use egui_kittest::kittest::NodeT as _;
    use gridcraft_engine::core::CellRef;
    use gridcraft_engine::model::BorderStyle;

    let mut h = harness();
    h.state_mut().session.execute("cell.set", json!({"cell": "A1", "input": "1234.5"})).unwrap();
    h.state_mut().session.execute("selection.set", json!({"cell": "A1"})).unwrap();
    h.run_steps(2);

    // 1. Format Cells Category list: Tab into list, Space selects without confirming, Enter confirms.
    h.state_mut().open_dialog("formatCells", json!({"tab": "Number"}));
    h.run_steps(4);
    let mut reached_list = false;
    for _ in 0..10 {
        h.key_press(Key::Tab);
        h.run_steps(2);
        if h.query_all_by_role(Role::ListBoxOption).any(|n| n.is_focused()) {
            reached_list = true;
            break;
        }
    }
    assert!(reached_list, "Tab reaches Format Cells Category list");
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "General").is_focused());

    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Number").is_focused());
    h.key_press(Key::Space);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("formatCells"), "Space on Category keeps Format Cells open");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["style"]["num_fmt"], json!("0.00"));
    let sheet_fmt = |h: &Harness| {
        let d = h.state().session.active().unwrap();
        let sh = d.wb.active().unwrap();
        d.wb.styles.get(sh.style_id(CellRef::new(0, 0))).num_fmt.as_str().to_string()
    };
    assert_eq!(sheet_fmt(&h), "General", "Space does not commit to sheet yet");

    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Currency").is_focused());
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Enter on focused Category confirms Format Cells");
    assert_eq!(sheet_fmt(&h), gridcraft_engine::cmd::format::format_code_for("Currency"));

    // Screen-reader Action::Focus on Percentage then Enter applies Percentage.
    h.state_mut().open_dialog("formatCells", json!({"tab": "Number"}));
    h.run_steps(4);
    let (target_node, target_tree) = h.get_by_role_and_label(Role::ListBoxOption, "Percentage").accesskit_node().locate();
    h.input_mut().events.push(Event::AccessKitActionRequest(ActionRequest { action: Action::Focus, target_node, target_tree, data: None }));
    h.run_steps(4);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Percentage").is_focused());
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none());
    assert_eq!(sheet_fmt(&h), gridcraft_engine::cmd::format::format_code_for("Percentage"));

    // 2. Number format presets: Space selects without confirming, Enter confirms Format Cells.
    h.state_mut().open_dialog("formatCells", json!({"tab": "Number"}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "#,##0").focus();
    h.run_steps(2);
    h.key_press(Key::Space);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("formatCells"), "Space on preset keeps Format Cells open");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["style"]["num_fmt"], json!("#,##0"));
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Enter on focused preset confirms Format Cells");
    assert_eq!(sheet_fmt(&h), "#,##0");

    // 3. Border styles: Space selects without confirming, Enter confirms Format Cells.
    h.state_mut().open_dialog("formatCells", json!({"tab": "Border"}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Top double").focus();
    h.run_steps(2);
    h.key_press(Key::Space);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("formatCells"), "Space on border style keeps Format Cells open");
    let top_border = |h: &Harness| {
        let d = h.state().session.active().unwrap();
        let sh = d.wb.active().unwrap();
        d.wb.styles.get(sh.style_id(CellRef::new(0, 0))).borders.top.style
    };
    assert_eq!(top_border(&h), BorderStyle::None, "Space does not commit border yet");
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Enter on focused border style confirms Format Cells");
    assert_eq!(top_border(&h), BorderStyle::Double);
}

#[test]
fn format_cells_enter_on_unselected_preset_border_outline_and_none_applies_and_confirms() {
    use egui::accesskit::Role;
    use gridcraft_engine::core::CellRef;
    use gridcraft_engine::model::BorderStyle;

    let mut h = harness();
    h.state_mut().session.execute("cell.set", json!({"cell": "A1", "input": "1234.5"})).unwrap();
    h.state_mut().session.execute("selection.set", json!({"cell": "A1"})).unwrap();
    h.run_steps(2);

    let sheet_fmt = |h: &Harness| {
        let d = h.state().session.active().unwrap();
        let sh = d.wb.active().unwrap();
        d.wb.styles.get(sh.style_id(CellRef::new(0, 0))).num_fmt.as_str().to_string()
    };
    let borders = |h: &Harness| {
        let d = h.state().session.active().unwrap();
        let sh = d.wb.active().unwrap();
        d.wb.styles.get(sh.style_id(CellRef::new(0, 0))).borders
    };

    // 1. Tab to unselected number preset "0.00%" on a General cell and press ONLY Enter (no Space).
    assert_eq!(sheet_fmt(&h), "General");
    h.state_mut().open_dialog("formatCells", json!({"tab": "Number"}));
    h.run_steps(4);
    let mut reached_preset = false;
    for _ in 0..30 {
        h.key_press(Key::Tab);
        h.run_steps(2);
        if h.query_by_role_and_label(Role::Button, "0.00%").is_some_and(|n| n.is_focused()) {
            reached_preset = true;
            break;
        }
    }
    assert!(reached_preset, "Tab reaches unselected preset 0.00%");
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Enter on unselected preset confirms and closes Format Cells");
    assert_eq!(sheet_fmt(&h), "0.00%", "Enter on unselected preset applies 0.00% before confirming");

    // 2. Focus unselected "Top thick" border style and press ONLY Enter (no Space).
    h.state_mut().open_dialog("formatCells", json!({"tab": "Border"}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Top thick").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Enter on unselected border style confirms and closes Format Cells");
    assert_eq!(borders(&h).top.style, BorderStyle::Thick, "Enter on unselected Top thick applies Thick before confirming");

    // 3. Border tab None: Space applies without closing; Enter applies AND confirms.
    h.state_mut().open_dialog("formatCells", json!({"tab": "Border"}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "None").focus();
    h.run_steps(2);
    h.key_press(Key::Space);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("formatCells"), "Space on None keeps Format Cells open");
    assert_eq!(borders(&h).top.style, BorderStyle::Thick, "Space on None does not commit to sheet yet");
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Enter on None confirms Format Cells");
    assert_eq!(borders(&h).top.style, BorderStyle::None, "Enter on None clears borders");

    // 4. Border tab Outline: Space applies without closing; Tab + Enter applies outline AND closes.
    h.state_mut().open_dialog("formatCells", json!({"tab": "Border"}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Outline").focus();
    h.run_steps(2);
    h.key_press(Key::Space);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("formatCells"), "Space on Outline keeps Format Cells open");
    assert_eq!(borders(&h).left.style, BorderStyle::None, "Space on Outline does not commit to sheet yet");
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.state().dialog.is_none());

    h.state_mut().open_dialog("formatCells", json!({"tab": "Border"}));
    h.run_steps(4);
    let mut reached_outline = false;
    for _ in 0..12 {
        h.key_press(Key::Tab);
        h.run_steps(2);
        if h.query_by_role_and_label(Role::Button, "Outline").is_some_and(|n| n.is_focused()) {
            reached_outline = true;
            break;
        }
    }
    assert!(reached_outline, "Tab reaches Outline on the Border tab");
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Enter on Outline confirms and closes Format Cells");
    let outlined = borders(&h);
    assert_eq!(
        (outlined.top.style, outlined.bottom.style, outlined.left.style, outlined.right.style),
        (BorderStyle::Thin, BorderStyle::Thin, BorderStyle::Thin, BorderStyle::Thin),
        "Enter on Outline applies Thin to all four sides"
    );

    // 5. Reopen with outline present, focus None and press ONLY Enter (clears all four sides & closes).
    h.state_mut().open_dialog("formatCells", json!({"tab": "Border"}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "None").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Enter on None confirms and closes Format Cells");
    let cleared = borders(&h);
    assert_eq!(
        (cleared.top.style, cleared.bottom.style, cleared.left.style, cleared.right.style),
        (BorderStyle::None, BorderStyle::None, BorderStyle::None, BorderStyle::None),
        "Enter on None clears all four sides"
    );
}

#[test]
fn double_clicking_format_cells_category_or_new_formatting_rule_selects_without_closing() {
    use egui::{Modifiers, PointerButton, accesskit::Role};
    use gridcraft_engine::core::CellRef;

    let mut session = Session::new();
    session.new_workbook();
    session.execute("cell.set", json!({"cell": "A1", "input": "42"})).unwrap();
    session.execute("selection.set", json!({"cell": "A1"})).unwrap();
    let mut h = crate::common::builder().with_step_dt(1.0 / 60.0).with_size(vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);

    let double_click_option = |h: &mut Harness, label: &str| {
        let pos = h.get_by_role_and_label(Role::ListBoxOption, label).rect().center();
        for _ in 0..2 {
            for pressed in [true, false] {
                h.input_mut().events.extend([
                    Event::PointerMoved(pos),
                    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
                ]);
                h.step();
            }
        }
        h.run_steps(3);
    };

    // 1. Format Cells Category: double-clicking Currency selects it and keeps Format Cells open.
    h.state_mut().open_dialog("formatCells", json!({"tab": "Number"}));
    h.run_steps(4);
    double_click_option(&mut h, "Currency");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("formatCells"), "double-click on Category keeps Format Cells open");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["style"]["num_fmt"], json!(gridcraft_engine::cmd::format::format_code_for("Currency")));
    let sheet_fmt = {
        let d = h.state().session.active().unwrap();
        let sh = d.wb.active().unwrap();
        d.wb.styles.get(sh.style_id(CellRef::new(0, 0))).num_fmt.as_str().to_string()
    };
    assert_eq!(sheet_fmt, "General", "double-click on Category does not commit format to sheet");
    // Double-clicking an already-selected Category also keeps Format Cells open.
    h.run_steps(40);
    double_click_option(&mut h, "Currency");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("formatCells"));
    h.key_press(Key::Escape);
    h.run_steps(40);
    assert!(h.state().dialog.is_none());

    // 2. New Formatting Rule: double-clicking a rule type selects it without closing,
    // even when OK is enabled (Color Scale or Formula with a formula filled in).
    h.state_mut().open_dialog("newFormattingRule", json!({}));
    h.run_steps(4);
    double_click_option(&mut h, "Format all cells based on their values");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("newFormattingRule"), "double-click on Color Scale keeps dialog open");
    assert!(h.state().session.active().unwrap().wb.active().unwrap().cond_formats.is_empty());

    // Double-clicking an unselected rule type selects it without closing.
    h.get_by_role_and_label(Role::ListBoxOption, "Format only cells that contain").click();
    h.run_steps(40);
    double_click_option(&mut h, "Format only top or bottom ranked values");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("newFormattingRule"), "double-click on unselected rule type keeps dialog open");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["ruleType"], json!("topBottom"));

    // Select Formula with a valid formula so OK is enabled, then double-click Formula.
    h.state_mut().dialog.as_mut().unwrap().values.insert("formula".into(), json!("=A1>1"));
    h.get_by_role_and_label(Role::ListBoxOption, "Use a formula to determine which cells to format").click();
    h.run_steps(40);
    double_click_option(&mut h, "Use a formula to determine which cells to format");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("newFormattingRule"), "double-click on Formula keeps dialog open");
    assert_eq!(h.state().dialog.as_ref().unwrap().values["ruleType"], json!("formula"));
    assert!(h.state().session.active().unwrap().wb.active().unwrap().cond_formats.is_empty());
    h.key_press(Key::Escape);
    h.run_steps(3);

    // 3. Data Analysis and Recommended Charts still confirm on double-click.
    h.run_steps(40);
    h.state_mut().open_dialog("analysisToolPak", json!({}));
    h.run_steps(4);
    double_click_option(&mut h, "Descriptive Statistics");
    assert_eq!(h.state().dialog.as_ref().unwrap().title, "Descriptive Statistics", "double-click opens Data Analysis tool form");
    h.key_press(Key::Escape);
    h.run_steps(40);

    h.state_mut()
        .session
        .execute("range.setValues", json!({"range": "A1", "values": [["Fruit", "Sales"], ["Apples", 5], ["Pears", 3], ["Plums", 2]]}))
        .unwrap();
    h.state_mut().session.execute("selection.set", json!({"range": "A1:B4"})).unwrap();
    h.state_mut().open_dialog("recommendedCharts", json!({}));
    h.run_steps(4);
    double_click_option(&mut h, "Pie");
    assert!(h.state().dialog.is_none(), "double-click confirms Recommended Charts");
    let kinds: Vec<_> = h.state().session.active().unwrap().wb.active().unwrap().charts.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [gridcraft_engine::model::ChartKind::Pie]);
}

#[test]
fn new_formatting_rule_list_tab_space_enter_and_accessibility_focus() {
    use egui::accesskit::{Action, ActionRequest, Role};
    use egui_kittest::kittest::NodeT as _;
    use gridcraft_engine::model::CfRule;

    let mut h = harness();
    h.state_mut().session.execute("range.setValues", json!({"range": "A1:A3", "values": [[1], [2], [3]]})).unwrap();
    h.state_mut().session.execute("selection.set", json!({"range": "A1:A3"})).unwrap();
    h.state_mut().open_dialog("newFormattingRule", json!({}));
    h.run_steps(4);

    // Tab enters the rule-type list on the first rule type.
    h.key_press(Key::Tab);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Format all cells based on their values").is_focused());

    // Space keeps New Formatting Rule open without creating a rule.
    h.key_press(Key::Space);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("newFormattingRule"));
    assert!(h.state().session.active().unwrap().wb.active().unwrap().cond_formats.is_empty());

    // ArrowDown to an unsupported rule type: Enter must not confirm while OK is disabled.
    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Format only cells that contain").is_focused());
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("newFormattingRule"), "Enter on unsupported rule type does not confirm");

    // ArrowUp back to Color Scale: Enter confirms and adds the rule.
    h.key_press(Key::ArrowUp);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Format all cells based on their values").is_focused());
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "Enter on supported rule type confirms New Formatting Rule");
    let rules = &h.state().session.active().unwrap().wb.active().unwrap().cond_formats;
    assert_eq!(rules.len(), 1);
    assert!(matches!(rules[0].rule, CfRule::ColorScale { .. }));

    // Screen-reader Action::Focus on Formula rule (with a formula filled in) then Enter confirms it.
    h.state_mut().open_dialog("newFormattingRule", json!({}));
    h.run_steps(4);
    h.state_mut().dialog.as_mut().unwrap().values.insert("formula".into(), json!("=A1>1"));
    h.run_steps(2);
    let (target_node, target_tree) =
        h.get_by_role_and_label(Role::ListBoxOption, "Use a formula to determine which cells to format").accesskit_node().locate();
    h.input_mut().events.push(Event::AccessKitActionRequest(ActionRequest { action: Action::Focus, target_node, target_tree, data: None }));
    h.run_steps(4);
    assert!(h.get_by_role_and_label(Role::ListBoxOption, "Use a formula to determine which cells to format").is_focused());
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none());
    let rules = &h.state().session.active().unwrap().wb.active().unwrap().cond_formats;
    assert_eq!(rules.len(), 2);
    assert!(matches!(rules[0].rule, CfRule::Expression { .. }));
}

#[test]
fn dialog_lists_ignore_drag_away_and_right_click() {
    use egui::{Modifiers, PointerButton, accesskit::Role};
    use egui_kittest::kittest::NodeT as _;

    #[derive(Clone, Copy, Debug)]
    enum Gesture {
        DragOff(Modifiers),
        DragToOtherRow(Modifiers),
        RightClick,
    }
    let gestures = [
        Gesture::DragOff(Modifiers::NONE),
        Gesture::DragOff(Modifiers::SHIFT),
        Gesture::DragOff(Modifiers::COMMAND),
        Gesture::DragToOtherRow(Modifiers::SHIFT),
        Gesture::RightClick,
    ];
    let run_gesture = |h: &mut Harness, list_name: &str, target_label: &str, other_label: &str, gesture: Gesture, check_held: &dyn Fn(&Harness)| {
        let list_rect = h.get_by_role_and_label(Role::ListBox, list_name).rect();
        let target = h.get_by_role_and_label(Role::ListBoxOption, target_label).rect().center();
        match gesture {
            Gesture::DragOff(mods) | Gesture::DragToOtherRow(mods) => {
                let release_pos = match gesture {
                    Gesture::DragOff(_) => egui::pos2(list_rect.right() + 40.0, target.y),
                    Gesture::DragToOtherRow(_) => h.get_by_role_and_label(Role::ListBoxOption, other_label).rect().center(),
                    Gesture::RightClick => unreachable!(),
                };
                crate::support::primary_gesture_with_modifiers(h, target, mods, |h| {
                    check_held(h);
                    h.input_mut().events.push(Event::PointerMoved(release_pos));
                    h.step();
                    check_held(h);
                    vec![Event::PointerButton { pos: release_pos, button: PointerButton::Primary, pressed: false, modifiers: mods }]
                });
            }
            Gesture::RightClick => {
                for pressed in [true, false] {
                    h.input_mut().events.extend([
                        Event::PointerMoved(target),
                        Event::PointerButton { pos: target, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE },
                    ]);
                    h.step();
                }
                h.run_steps(3);
            }
        }
    };

    // 1. Recommended Charts: drag-away (plain/Shift/Cmd, off-list or onto another row) and right-click on Pie leave initial chart chosen for OK.
    for gesture in gestures {
        let mut h = harness();
        h.state_mut()
            .session
            .execute("range.setValues", json!({"range": "A1", "values": [["Fruit", "Sales"], ["Apples", 5], ["Pears", 3], ["Plums", 2]]}))
            .unwrap();
        h.state_mut().session.execute("selection.set", json!({"range": "A1:B4"})).unwrap();
        h.state_mut().open_dialog("recommendedCharts", json!({}));
        h.run_steps(4);
        let initial_type = h.state().dialog.as_ref().unwrap().values["type"].clone();
        assert_ne!(initial_type, json!("pie"));
        let other =
            h.query_all_by_role(Role::ListBoxOption).find_map(|n| n.value().or_else(|| n.accesskit_node().label()).filter(|l| l != "Pie")).unwrap();
        run_gesture(&mut h, "Chart types", "Pie", &other, gesture, &|h| {
            assert_eq!(h.state().dialog.as_ref().unwrap().values["type"], initial_type, "{gesture:?}: held press must not change chart");
        });
        assert_eq!(h.state().dialog.as_ref().unwrap().values["type"], initial_type);
        h.get_by_role_and_label(Role::Button, "   OK   ").click();
        h.run_steps(4);
        assert!(h.state().dialog.is_none());
        let kinds: Vec<_> = h.state().session.active().unwrap().wb.active().unwrap().charts.iter().map(|c| c.kind).collect();
        assert_eq!(kinds.len(), 1);
        assert_ne!(kinds[0], gridcraft_engine::model::ChartKind::Pie, "{gesture:?} must not pick Pie");
    }

    // 2. Data Analysis: drag-away (plain/Shift/Cmd) and right-click on Descriptive Statistics leave Anova: Single Factor chosen for OK.
    for gesture in gestures {
        let mut h = harness();
        h.state_mut().open_dialog("analysisToolPak", json!({}));
        h.run_steps(4);
        h.get_by_role_and_label(Role::ListBoxOption, "Anova: Single Factor").click();
        h.run_steps(3);
        assert_eq!(h.state().dialog.as_ref().unwrap().values["pick"], json!("anovaSingle"));
        run_gesture(&mut h, "Analysis Tools", "Descriptive Statistics", "Correlation", gesture, &|h| {
            assert_eq!(h.state().dialog.as_ref().unwrap().values["pick"], json!("anovaSingle"), "{gesture:?}: held press must not change tool");
        });
        assert_eq!(h.state().dialog.as_ref().unwrap().values["pick"], json!("anovaSingle"));
        h.get_by_role_and_label(Role::Button, "   OK   ").click();
        h.run_steps(4);
        assert_eq!(h.state().dialog.as_ref().unwrap().title, "Anova: Single Factor", "{gesture:?} keeps Anova");
    }

    // 3. Format Cells Category: drag-away (plain/Shift/Cmd) and right-click on Currency leave General chosen for OK,
    // while a completed Shift+click on Currency commits on release.
    for gesture in gestures {
        let mut h = harness();
        h.state_mut().session.execute("selection.set", json!({"cell": "A1"})).unwrap();
        h.state_mut().open_dialog("formatCells", json!({"tab": "Number"}));
        h.run_steps(4);
        run_gesture(&mut h, "Category:", "Currency", "Percentage", gesture, &|h| {
            assert_eq!(
                h.state().dialog.as_ref().unwrap().values["style"]["num_fmt"],
                json!("General"),
                "{gesture:?}: held press must not change Category"
            );
        });
        assert_eq!(h.state().dialog.as_ref().unwrap().values["style"]["num_fmt"], json!("General"));
        h.get_by_role_and_label(Role::Button, "   OK   ").click();
        h.run_steps(4);
        assert!(h.state().dialog.is_none());
        let d = h.state().session.active().unwrap();
        let sh = d.wb.active().unwrap();
        assert_eq!(d.wb.styles.get(sh.style_id(gridcraft_engine::core::CellRef::new(0, 0))).num_fmt.as_str(), "General");
    }
    {
        let mut h = harness();
        h.state_mut().session.execute("selection.set", json!({"cell": "A1"})).unwrap();
        h.state_mut().open_dialog("formatCells", json!({"tab": "Number"}));
        h.run_steps(4);
        let currency = h.get_by_role_and_label(Role::ListBoxOption, "Currency").rect().center();
        crate::support::primary_gesture_with_modifiers(&mut h, currency, Modifiers::SHIFT, |h| {
            assert_eq!(h.state().dialog.as_ref().unwrap().values["style"]["num_fmt"], json!("General"), "Shift+press waits for release");
            Vec::new()
        });
        assert_eq!(
            h.state().dialog.as_ref().unwrap().values["style"]["num_fmt"],
            json!(gridcraft_engine::cmd::format::format_code_for("Currency")),
            "Shift+release on Currency commits Currency"
        );
    }

    // 4. New Formatting Rule: drag-away (plain/Shift/Cmd) and right-click on Formula leave Color Scale chosen for OK.
    for gesture in gestures {
        let mut h = harness();
        h.state_mut().open_dialog("newFormattingRule", json!({}));
        h.run_steps(4);
        let formula_label = "Use a formula to determine which cells to format";
        let other_label = "Format only cells that contain";
        run_gesture(&mut h, "Select a Rule Type", formula_label, other_label, gesture, &|h| {
            assert_eq!(h.state().dialog.as_ref().unwrap().values["ruleType"], json!("allCells"), "{gesture:?}: held press must not change rule");
        });
        assert_eq!(h.state().dialog.as_ref().unwrap().values["ruleType"], json!("allCells"));
        h.get_by_role_and_label(Role::Button, "   OK   ").click();
        h.run_steps(4);
        assert!(h.state().dialog.is_none());
        assert!(matches!(
            h.state().session.active().unwrap().wb.active().unwrap().cond_formats[0].rule,
            gridcraft_engine::model::CfRule::ColorScale { .. }
        ));
    }
}

#[test]
fn craft_overlay_owns_tab_escape_arrows_and_keytips() {
    use craft_ui::dialog::StartupStage;
    use craft_update::{release::Release, stack_dialogs::UpdatePromptDialog};
    use egui::{Modifiers, accesskit::Role};
    use egui_kittest::kittest::NodeT as _;

    let release = Release { tag: "v9.9.9".into(), html_url: "https://example.com/release".into(), ..Default::default() };

    // 1. UpdatePromptDialog over Format Cells: Tab stays inside the Craft modal, first Escape
    //    closes only the Craft modal, and second Escape closes Format Cells.
    {
        let mut h = harness();
        h.state_mut().open_dialog("formatCells", json!({}));
        h.run_steps(4);
        h.state_mut().framework_dialogs.enqueue(StartupStage::Update, UpdatePromptDialog::new(release.clone(), "0.19.1", false));
        h.run_steps(4);
        assert!(h.state().framework_dialogs.is_open::<UpdatePromptDialog>());
        let modal_labels = ["Close", "Download", "Release notes", "Not now", "Skip this version"];
        h.key_press(Key::Tab);
        h.run_steps(3);
        let focused_after_tab: Vec<String> = h.query_all_by(|n| n.is_focused()).filter_map(|n| n.accesskit_node().label()).collect();
        assert!(
            focused_after_tab.iter().any(|l| modal_labels.contains(&l.as_str())),
            "Tab must keep focus inside the open Craft modal, got {focused_after_tab:?}"
        );
        h.key_press(Key::Escape);
        h.run_steps(4);
        assert!(!h.state().framework_dialogs.is_open::<UpdatePromptDialog>(), "first Escape closes UpdatePromptDialog");
        assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("formatCells"), "Format Cells stays open underneath");
        h.key_press(Key::Escape);
        h.run_steps(4);
        assert!(h.state().dialog.is_none(), "second Escape closes Format Cells");
    }

    // 2. UpdatePromptDialog over Backstage: first Escape closes UpdatePromptDialog, not Backstage.
    {
        let mut h = harness();
        h.state_mut().open_backstage(gridcraft_ui_egui::backstage::Page::Options);
        h.run_steps(4);
        h.state_mut().framework_dialogs.enqueue(StartupStage::Update, UpdatePromptDialog::new(release.clone(), "0.19.1", false));
        h.run_steps(4);
        h.key_press(Key::Escape);
        h.run_steps(4);
        assert!(!h.state().framework_dialogs.is_open::<UpdatePromptDialog>(), "first Escape closes UpdatePromptDialog");
        assert!(h.state().backstage.is_some(), "Backstage stays open underneath UpdatePromptDialog");
    }

    // 3. UpdatePromptDialog over the worksheet: arrows do not move selection and Alt does not open KeyTips.
    {
        let mut h = harness();
        h.state_mut().run("selection.set", json!({"cell": "C3"})).unwrap();
        h.run_steps(2);
        h.state_mut().framework_dialogs.enqueue(StartupStage::Update, UpdatePromptDialog::new(release, "0.19.1", false));
        h.run_steps(4);
        // Clear focus so grid/keyboard and keytips cannot rely on another widget holding focus.
        h.ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        h.run_steps(1);
        h.key_press(Key::ArrowRight);
        h.run_steps(3);
        let active = h.state().session.active().unwrap().selection.active.a1();
        assert_eq!(active, "C3", "ArrowRight must not move grid selection behind a Craft modal");

        // Tap Alt without pressing another key: KeyTips must stay inactive.
        h.input_mut().events.push(egui::Event::Key {
            key: Key::AltLeft,
            physical_key: Some(Key::AltLeft),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::ALT,
        });
        h.step();
        h.input_mut().events.push(egui::Event::Key {
            key: Key::AltLeft,
            physical_key: Some(Key::AltLeft),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        h.run_steps(3);
        assert!(h.state().keytips.prefix().is_none(), "Alt tap must not activate KeyTips behind a Craft modal");
        assert!(h.query_by_role_and_label(Role::Button, "Download").is_some(), "Craft modal remains open");
    }
}

#[test]
fn find_all_results_and_contributor_headers_expose_non_toggle_buttons_with_one_tooltip() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::NodeT as _;

    // 1. Find All result row: non-toggle button and exactly one tooltip when truncated.
    {
        let mut h = harness();
        h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
        let long_val = "SuperLongFindAllValue_".repeat(6);
        h.state_mut().run("cell.set", json!({"cell": "A1", "input": long_val})).unwrap();
        h.state_mut().open_dialog("find", json!({}));
        h.run_steps(3);
        h.state_mut().dialog.as_mut().unwrap().values.insert("what".into(), json!("SuperLong"));
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Find All").click();
        h.run_steps(4);
        let row = h.get_by(|n| n.role() == Role::Button && n.label().is_some_and(|l| l.contains("SuperLongFindAllValue_")));
        assert_eq!(row.accesskit_node().toggled(), None, "Find All result rows are action buttons, not toggle buttons");
        let pos = row.rect().center();
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.run_steps(6);
        let tips: Vec<_> = h.query_all_by_role(Role::Tooltip).collect();
        assert_eq!(tips.len(), 1, "truncated Find All row must show exactly one tooltip");
    }

    // 2. About -> Contributors -> Table column headers: non-toggle buttons, single tooltip,
    //    accessible sort description on the active column, clickable sort.
    {
        let mut h = harness();
        h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
        h.state_mut().open_dialog("about", json!({}));
        h.run_steps(4);
        h.get_by_role_and_label(Role::Button, "Contributors").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Table").click();
        h.run_steps(4);
        for label in ["Name", "PRs", "Commits", "First"] {
            let hdr = h.get_by_role_and_label(Role::Button, label);
            assert_eq!(hdr.accesskit_node().toggled(), None, "sortable header {label:?} must not expose toggled state");
        }
        // Default sort is First commit, ascending.
        assert_eq!(
            h.get_by_role_and_label(Role::Button, "First").accesskit_node().description().as_deref(),
            Some("First commit, sorted ascending"),
            "default sorted header exposes its ascending sort state"
        );
        assert_eq!(
            h.get_by_role_and_label(Role::Button, "PRs").accesskit_node().description().as_deref(),
            Some("Merged PRs"),
            "inactive header keeps only its tooltip description"
        );
        assert_eq!(
            h.get_by_role_and_label(Role::Button, "Commits").accesskit_node().description(),
            None,
            "inactive header whose label matches its tooltip has no sort description"
        );

        let prs = h.get_by_role_and_label(Role::Button, "PRs");
        let pos = prs.rect().center();
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.run_steps(6);
        let tips: Vec<_> = h.query_all_by_role(Role::Tooltip).collect();
        assert_eq!(tips.len(), 1, "hovering PRs header must show exactly one tooltip");
        assert!(
            tips[0].accesskit_node().label().as_deref() == Some("Merged PRs")
                || tips[0].value().as_deref().is_some_and(|t| t.contains("Merged PRs"))
                || tips[0].query_by_role(Role::Label).and_then(|l| l.value()).as_deref() == Some("Merged PRs"),
            "PRs header tooltip must describe Merged PRs, got label={:?} value={:?}",
            tips[0].accesskit_node().label(),
            tips[0].value()
        );

        // Clicking PRs sorts by Merged PRs descending (its default direction) and clears First.
        h.get_by_role_and_label(Role::Button, "PRs").click();
        h.run_steps(3);
        let prs = h.get_by_role_and_label(Role::Button, "PRs");
        assert_eq!(prs.accesskit_node().toggled(), None);
        assert_eq!(prs.accesskit_node().description().as_deref(), Some("Merged PRs, sorted descending"), "clicking PRs announces sorted descending");
        assert_eq!(
            h.get_by_role_and_label(Role::Button, "First").accesskit_node().description().as_deref(),
            Some("First commit"),
            "previously sorted First header clears its sort description"
        );
        let pos = prs.rect().center();
        h.input_mut().events.push(egui::Event::PointerMoved(egui::Pos2::ZERO));
        h.run_steps(2);
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.run_steps(6);
        assert_eq!(h.query_all_by_role(Role::Tooltip).count(), 1, "active PRs header still shows a single tooltip");

        // Clicking PRs again reverses to ascending.
        h.get_by_role_and_label(Role::Button, "PRs").click();
        h.run_steps(3);
        assert_eq!(
            h.get_by_role_and_label(Role::Button, "PRs").accesskit_node().description().as_deref(),
            Some("Merged PRs, sorted ascending"),
            "clicking active PRs flips its description to sorted ascending"
        );

        // Clicking Commits (label == tooltip) exposes just "sorted descending" and clears PRs.
        h.get_by_role_and_label(Role::Button, "Commits").click();
        h.run_steps(3);
        assert_eq!(
            h.get_by_role_and_label(Role::Button, "Commits").accesskit_node().description().as_deref(),
            Some("sorted descending"),
            "active Commits header announces sorted descending"
        );
        assert_eq!(
            h.get_by_role_and_label(Role::Button, "PRs").accesskit_node().description().as_deref(),
            Some("Merged PRs"),
            "inactive PRs header clears its sort description"
        );
    }
}

#[test]
fn format_cells_slider_confirms_on_enter_and_more_colors_keeps_enter_inside_picker() {
    use egui::{Modifiers, accesskit::Role};

    // 1. Pressing Enter on a focused Slider in Format Cells confirms the dialog.
    {
        let mut h = harness();
        h.state_mut().open_dialog("formatCells", json!({"tab": "Alignment"}));
        h.run_steps(4);
        h.get_by_role_and_label(Role::Slider, "Indent").click();
        h.run_steps(2);
        assert!(h.get_by_role_and_label(Role::Slider, "Indent").is_focused());
        h.key_press(Key::Enter);
        h.run_steps(4);
        assert!(h.state().dialog.is_none(), "Enter on focused Format Cells Slider must confirm the dialog");
    }

    // 2. Pressing Enter in More Colors' own controls (Hex, color value box, OK, Cancel) inside
    //    Format Cells keeps Format Cells open without prematurely confirming.
    {
        let mut h = harness();
        h.state_mut().open_dialog("formatCells", json!({"tab": "Font"}));
        h.run_steps(4);
        h.get_by_role_and_label(Role::Button, "More Colors…").click();
        h.run_steps(3);

        // Color value box (first DragValue inside More Colors, distinct from Font Size).
        let size_rect = h.get_by_role_and_label(Role::SpinButton, "Size").rect();
        let color_box = h.query_all_by_role(Role::SpinButton).find(|n| n.rect() != size_rect).expect("More Colors color value SpinButton");
        let color_box_rect = color_box.rect();
        color_box.click();
        h.run_steps(3);
        assert!(
            h.query_all_by_role(Role::SpinButton).any(|n| n.rect() == color_box_rect && n.is_focused())
                || h.query_all_by_role(Role::TextInput).any(|n| n.rect().intersects(color_box_rect) && n.is_focused()),
            "More Colors color value box holds focus before Enter"
        );
        h.key_press(Key::Enter);
        h.run_steps(4);
        assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("formatCells"), "Enter in More Colors value box keeps Format Cells open");
        assert!(h.query_by_role_and_label(Role::TextInput, "Hex").is_some(), "More Colors stays open after Enter in color value box");

        // Hex field.
        h.get_by_role_and_label(Role::TextInput, "Hex").click();
        h.run_steps(2);
        h.input_mut().events.extend([
            egui::Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND },
            egui::Event::Key { key: Key::A, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::COMMAND },
            egui::Event::Text("#FF0000".into()),
        ]);
        h.run_steps(3);
        h.key_press(Key::Enter);
        h.run_steps(4);
        assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("formatCells"), "Enter in More Colors Hex must keep Format Cells open");
        assert!(h.query_by_role_and_label(Role::TextInput, "Hex").is_some(), "More Colors stays open after Enter in Hex");

        // More Colors Cancel via Enter closes only More Colors.
        h.get_by_role_and_label(Role::Button, "Cancel").focus();
        h.run_steps(2);
        h.key_press(Key::Enter);
        h.run_steps(4);
        assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("formatCells"), "Enter on More Colors Cancel keeps Format Cells open");
        assert!(h.query_by_role_and_label(Role::TextInput, "Hex").is_none(), "More Colors closes on Cancel Enter");

        // Reopen, enter #FF0000, and press Enter on More Colors OK: closes only More Colors and
        // updates the draft color so Format Cells OK applies it to C3.
        h.get_by_role_and_label(Role::Button, "More Colors…").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::TextInput, "Hex").click();
        h.run_steps(2);
        h.input_mut().events.extend([
            egui::Event::Key { key: Key::A, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND },
            egui::Event::Key { key: Key::A, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::COMMAND },
            egui::Event::Text("#FF0000".into()),
        ]);
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "  OK  ").focus();
        h.run_steps(2);
        h.key_press(Key::Enter);
        h.run_steps(4);
        assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("formatCells"), "Enter on More Colors OK returns to Format Cells");
        assert!(h.query_by_role_and_label(Role::TextInput, "Hex").is_none(), "More Colors closes after OK");
        h.get_by_role_and_label(Role::Button, "   OK   ").click();
        h.run_steps(4);
        assert!(h.state().dialog.is_none(), "Format Cells OK closes the dialog");
        let wb = &h.state().session.active().unwrap().wb;
        let style_id = wb.active().unwrap().style_id(CellRef::new(2, 2));
        let c3_color = wb.styles.get(style_id).font.color;
        assert_eq!(c3_color, gridcraft_engine::model::Color::from_hex("#FF0000").unwrap(), "Format Cells OK applies the More Colors hex color to C3");
    }

    // 3. While More Colors is open, focusing Bold on the Font tab and pressing Enter confirms and
    //    closes Format Cells and applies the changes.
    {
        let mut h = harness();
        h.state_mut().open_dialog("formatCells", json!({"tab": "Font"}));
        h.run_steps(4);
        h.get_by_role_and_label(Role::Button, "More Colors…").click();
        h.run_steps(3);
        assert!(h.query_by_role_and_label(Role::TextInput, "Hex").is_some(), "More Colors picker is open");

        h.get_by_role_and_label(Role::CheckBox, "Bold").focus();
        h.run_steps(2);
        h.key_press(Key::Space);
        h.run_steps(3);
        assert!(h.get_by_role_and_label(Role::CheckBox, "Bold").is_focused(), "Bold holds focus");
        assert!(h.query_by_role_and_label(Role::TextInput, "Hex").is_some(), "More Colors remains open");

        h.key_press(Key::Enter);
        h.run_steps(4);
        assert!(h.state().dialog.is_none(), "Enter on Bold while More Colors is open confirms and closes Format Cells");
        let wb = &h.state().session.active().unwrap().wb;
        let style_id = wb.active().unwrap().style_id(CellRef::new(2, 2));
        assert!(wb.styles.get(style_id).font.bold, "Format Cells applied Bold to C3");
    }
}

#[test]
fn dialog_lists_accept_clicks_across_row_edge_and_release_with_move_in_one_pass() {
    use egui::{Modifiers, PointerButton, accesskit::Role};

    // 1. Press near lower edge of Currency and release 3 points lower (across the row edge onto
    //    Accounting): within click slop, so Currency is chosen and OK applies Currency.
    for mods in [Modifiers::NONE, Modifiers::SHIFT] {
        let mut h = harness();
        h.state_mut().session.execute("selection.set", json!({"cell": "A1"})).unwrap();
        h.state_mut().open_dialog("formatCells", json!({"tab": "Number"}));
        h.run_steps(4);

        let currency_rect = h.get_by_role_and_label(Role::ListBoxOption, "Currency").rect();
        let accounting_rect = h.get_by_role_and_label(Role::ListBoxOption, "Accounting").rect();
        let press_pos = egui::pos2(currency_rect.center().x, currency_rect.bottom() - 1.0);
        let release_pos = egui::pos2(press_pos.x, press_pos.y + 3.0);
        assert!(currency_rect.contains(press_pos), "press starts inside Currency");
        assert!(accounting_rect.contains(release_pos), "release 3pt lower lands on Accounting");

        crate::support::primary_gesture_with_modifiers(&mut h, press_pos, mods, |_| {
            vec![
                Event::PointerMoved(release_pos),
                Event::PointerButton { pos: release_pos, button: PointerButton::Primary, pressed: false, modifiers: mods },
            ]
        });

        assert_eq!(
            h.state().dialog.as_ref().unwrap().values["style"]["num_fmt"],
            json!(gridcraft_engine::cmd::format::format_code_for("Currency")),
            "3pt release across row edge ({mods:?}) chooses Currency"
        );
        h.get_by_role_and_label(Role::Button, "   OK   ").click();
        h.run_steps(4);
        assert!(h.state().dialog.is_none());
        let d = h.state().session.active().unwrap();
        let sh = d.wb.active().unwrap();
        assert_eq!(
            d.wb.styles.get(sh.style_id(CellRef::new(0, 0))).num_fmt.as_str(),
            gridcraft_engine::cmd::format::format_code_for("Currency"),
            "OK applies Currency after 3pt release across row edge ({mods:?})"
        );
    }

    // 2. Press Currency, then send release and a pointer move off the row in the same pass:
    //    Currency is still chosen and OK applies Currency.
    for mods in [Modifiers::NONE, Modifiers::SHIFT] {
        let mut h = harness();
        h.state_mut().session.execute("selection.set", json!({"cell": "A1"})).unwrap();
        h.state_mut().open_dialog("formatCells", json!({"tab": "Number"}));
        h.run_steps(4);

        let list_rect = h.get_by_role_and_label(Role::ListBox, "Category:").rect();
        let currency_pos = h.get_by_role_and_label(Role::ListBoxOption, "Currency").rect().center();
        let far_away = egui::pos2(list_rect.right() + 60.0, currency_pos.y + 40.0);

        crate::support::primary_gesture_with_modifiers(&mut h, currency_pos, mods, |_| {
            vec![
                Event::PointerButton { pos: currency_pos, button: PointerButton::Primary, pressed: false, modifiers: mods },
                Event::PointerMoved(far_away),
            ]
        });

        assert_eq!(
            h.state().dialog.as_ref().unwrap().values["style"]["num_fmt"],
            json!(gridcraft_engine::cmd::format::format_code_for("Currency")),
            "release + move off row in one pass ({mods:?}) chooses Currency"
        );
        h.get_by_role_and_label(Role::Button, "   OK   ").click();
        h.run_steps(4);
        assert!(h.state().dialog.is_none());
        let d = h.state().session.active().unwrap();
        let sh = d.wb.active().unwrap();
        assert_eq!(
            d.wb.styles.get(sh.style_id(CellRef::new(0, 0))).num_fmt.as_str(),
            gridcraft_engine::cmd::format::format_code_for("Currency"),
            "OK applies Currency after release + move off row in one pass ({mods:?})"
        );
    }
}

fn comments_pane(h: &Harness) -> egui_kittest::Node<'_> {
    use egui::accesskit::Role;
    use egui_kittest::kittest::NodeT;
    let heading = h.get_by_role_and_label(Role::Label, "Comments");
    std::iter::successors(heading.parent(), NodeT::parent)
        .find(|node| node.accesskit_node().role() == Role::Pane)
        .expect("the Comments heading is inside the task pane")
}

fn open_comments_pane_with_two_comments(h: &mut Harness) {
    h.state_mut().run("review.newComment", json!({"cell": "B2", "text": "First thread", "author": "Ada"})).unwrap();
    h.state_mut().run("review.newComment", json!({"cell": "B3", "text": "Second thread", "author": "Bob"})).unwrap();
    h.state_mut().run("review.showComments", json!({"on": true})).unwrap();
    h.run_steps(4);
}

#[test]
fn tab_in_comments_pane_stays_out_of_open_find_dialog() {
    use egui::{Modifiers, PointerButton, accesskit::Role};
    use egui_kittest::kittest::NodeT;

    let mut h = harness();
    open_comments_pane_with_two_comments(&mut h);
    h.state_mut().open_dialog("find", json!({}));
    h.run_steps(4);

    let find_rect = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("find"))).expect("Find dialog rect");

    let first_card = comments_pane(&h)
        .get_by(move |node| node.role() == Role::Label && node.value().as_deref() == Some("First thread"))
        .parent()
        .expect("first comment card");
    let reply_pos = first_card.get_by_role(Role::TextInput).rect().center();
    assert!(!find_rect.contains(reply_pos), "Reply field is clickable outside Find");

    // Clicking Reply in Comments pane and pressing Tab / Shift+Tab stays in the Comments pane, out of Find.
    for pressed in [true, false] {
        h.input_mut().events.extend([
            Event::PointerMoved(reply_pos),
            Event::PointerButton { pos: reply_pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
        ]);
        h.step();
    }
    h.run_steps(2);
    let reply_focus = comments_pane(&h).query_all_by(|n| n.is_focused()).next().expect("Reply is focused inside Comments pane").rect();

    h.key_press(Key::Tab);
    h.run_steps(2);
    let after_tab = comments_pane(&h).query_all_by(|n| n.is_focused()).next().expect("Tab keeps focus in Comments pane, out of Find").rect();
    assert!(!find_rect.contains(after_tab.center()), "Tab from Comments Reply must not jump into Find: {after_tab:?} vs {find_rect:?}");
    assert_ne!(after_tab, reply_focus, "Tab moved off Reply to a neighboring control in the pane");

    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(2);
    let back_to_reply = comments_pane(&h).query_all_by(|n| n.is_focused()).next().expect("Shift+Tab returns to Reply in Comments pane").rect();
    assert_eq!(back_to_reply, reply_focus, "Shift+Tab returns to Reply inside Comments pane");

    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(2);
    let before_reply =
        comments_pane(&h).query_all_by(|n| n.is_focused()).next().expect("Shift+Tab from Reply stays in Comments pane, out of Find").rect();
    assert!(!find_rect.contains(before_reply.center()), "Shift+Tab from Comments Reply must not jump into Find: {before_reply:?} vs {find_rect:?}");

    // Tab and Shift+Tab from the sheet grid or from nothing still enter Find, and Close window still cycles back in.
    let cell_a1 = {
        let state = h.state();
        let geo = state.grid.geo.as_ref().expect("grid geometry");
        let sh = state.session.active().unwrap().wb.active().unwrap();
        geo.cell_rect(sh, CellRef::parse("A1").unwrap()).center()
    };
    assert!(!find_rect.contains(cell_a1), "A1 is uncovered");
    for pressed in [true, false] {
        h.input_mut().events.extend([
            Event::PointerMoved(cell_a1),
            Event::PointerButton { pos: cell_a1, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
        ]);
        h.step();
    }
    h.run_steps(2);
    h.key_press(Key::Tab);
    h.run_steps(2);
    let from_grid_tab = h.query_all_by(|n| n.is_focused()).next().expect("Tab from grid enters Find").rect();
    assert!(find_rect.contains(from_grid_tab.center()), "Tab from sheet grid enters Find: {from_grid_tab:?} vs {find_rect:?}");

    // Shift+Tab from Find's first body control reaches Close window; Tab from Close window returns to the first control.
    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::Button, "Close window").is_focused(), "Shift+Tab from Find's first control reaches Close window");
    h.key_press(Key::Tab);
    h.run_steps(2);
    let from_close_tab = h.query_all_by(|n| n.is_focused()).next().expect("Tab from Close window re-enters Find").rect();
    assert_eq!(from_close_tab, from_grid_tab, "Tab from Close window returns to Find's first body control");
    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::Button, "Close window").is_focused());
    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(2);
    let from_close_shift_tab = h.query_all_by(|n| n.is_focused()).next().expect("Shift+Tab from Close window enters Find's last control").rect();
    assert!(find_rect.contains(from_close_shift_tab.center()), "Shift+Tab from Close window lands inside Find");
    assert_ne!(from_close_shift_tab, from_grid_tab, "Shift+Tab from Close window lands on last control, not first");

    // Surrendering focus (nothing focused) also lets Tab enter Find.
    h.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    h.run_steps(2);
    h.key_press(Key::Tab);
    h.run_steps(2);
    let from_none = h.query_all_by(|n| n.is_focused()).next().expect("Tab with nothing focused enters Find").rect();
    assert_eq!(from_none, from_grid_tab, "Tab from nothing enters Find's first body control");
}

#[test]
fn tab_in_comments_pane_stays_out_of_open_macro_editor() {
    use egui::{Modifiers, PointerButton, accesskit::Role};
    use egui_kittest::kittest::NodeT;

    let mut h = harness();
    open_comments_pane_with_two_comments(&mut h);
    h.state_mut().open_dialog("macroEditor", json!({}));
    h.run_steps(4);

    let editor_rect = h.ctx.memory(|m| m.area_rect(egui::Id::unique("gridcraft.macro_editor"))).expect("macro editor rect");

    let first_card = comments_pane(&h)
        .get_by(move |node| node.role() == Role::Label && node.value().as_deref() == Some("First thread"))
        .parent()
        .expect("first comment card");
    let reply = first_card.get_by_role(Role::TextInput);
    let reply_rect = reply.rect();
    reply.focus();
    h.run_steps(2);
    assert_eq!(
        comments_pane(&h).query_all_by(|n| n.is_focused()).next().map(|n| n.rect()),
        Some(reply_rect),
        "Comments Reply holds focus while macro editor is open"
    );

    h.key_press(Key::Tab);
    h.run_steps(2);
    let after_tab = comments_pane(&h).query_all_by(|n| n.is_focused()).next().expect("Tab keeps focus in Comments pane, out of macro editor").rect();
    assert_ne!(after_tab, reply_rect, "Tab advanced to the next Comments control");

    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(2);
    let back_to_reply = comments_pane(&h).query_all_by(|n| n.is_focused()).next().expect("Shift+Tab returns to Reply in Comments pane").rect();
    assert_eq!(back_to_reply, reply_rect, "Shift+Tab returns to Reply inside Comments pane");

    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(2);
    let before_reply =
        comments_pane(&h).query_all_by(|n| n.is_focused()).next().expect("Shift+Tab moves to Send in Comments pane, out of macro editor").rect();
    let send_rect = comments_pane(&h)
        .get_by(move |node| node.role() == Role::Label && node.value().as_deref() == Some("First thread"))
        .parent()
        .unwrap()
        .get_by_role_and_label(Role::Button, "Send")
        .rect();
    assert_eq!(before_reply, send_rect, "Shift+Tab from Reply lands on Comments Send button, not inside macro editor");

    // Tab from the sheet grid enters the macro editor, and Close window still cycles with the editor body.
    let cell_a1 = {
        let state = h.state();
        let geo = state.grid.geo.as_ref().expect("grid geometry");
        let sh = state.session.active().unwrap().wb.active().unwrap();
        geo.cell_rect(sh, CellRef::parse("A1").unwrap()).center()
    };
    assert!(!editor_rect.contains(cell_a1), "A1 is uncovered");
    for pressed in [true, false] {
        h.input_mut().events.extend([
            Event::PointerMoved(cell_a1),
            Event::PointerButton { pos: cell_a1, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
        ]);
        h.step();
    }
    h.run_steps(2);
    h.key_press(Key::Tab);
    h.run_steps(2);
    assert!(comments_pane(&h).query_all_by(|n| n.is_focused()).next().is_none(), "Tab from grid leaves Comments pane");
    let first_in_editor = h.query_all_by(|n| n.is_focused()).next().expect("Tab from grid enters macro editor").rect();
    assert!(editor_rect.contains(first_in_editor.center()), "Tab from sheet grid enters macro editor: {first_in_editor:?} vs {editor_rect:?}");

    h.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::Button, "Close window").is_focused(), "Shift+Tab from first editor control reaches Close window");
    h.key_press(Key::Tab);
    h.run_steps(2);
    let back_in_editor = h.query_all_by(|n| n.is_focused()).next().expect("Tab from Close window re-enters macro editor").rect();
    assert_eq!(back_in_editor, first_in_editor, "Tab from Close window returns to macro editor's first control");
}

#[test]
fn tab_enters_dialog_opened_from_status_bar_or_parent_button_but_stays_out_after_moving_to_pane() {
    use egui::{Modifiers, PointerButton, accesskit::Role};
    use egui_kittest::kittest::NodeT;

    let mut h = harness();
    open_comments_pane_with_two_comments(&mut h);

    // 1. One-frame click on Status Bar "100%, Zoom" opens Zoom; pressing Tab immediately enters Zoom's
    //    selected radio rather than walking the status bar.
    h.get_by_role_and_label(Role::Button, "100%, Zoom").click();
    h.run_steps(4);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("zoom"));
    let zoom_rect = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("zoom"))).expect("zoom dialog rect");
    h.key_press(Key::Tab);
    h.run_steps(2);
    let focused = h.query_all_by(|n| n.is_focused()).next().expect("Tab enters Zoom after one-frame click on status bar Zoom");
    assert!(zoom_rect.contains(focused.rect().center()), "Tab entered Zoom dialog: {:?} vs {zoom_rect:?}", focused.rect());

    // Close Zoom with Escape, then repeat with a two-frame pointer click (press pass, then release pass).
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.state().dialog.is_none());
    let zoom_btn_pos = h.get_by_role_and_label(Role::Button, "100%, Zoom").rect().center();
    for pressed in [true, false] {
        h.input_mut().events.extend([
            Event::PointerMoved(zoom_btn_pos),
            Event::PointerButton { pos: zoom_btn_pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
        ]);
        h.step();
    }
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("zoom"));
    h.key_press(Key::Tab);
    h.run_steps(2);
    let focused = h.query_all_by(|n| n.is_focused()).next().expect("Tab enters Zoom after two-frame click on status bar Zoom");
    assert!(zoom_rect.contains(focused.rect().center()), "Tab entered Zoom after two-frame click: {:?} vs {zoom_rect:?}", focused.rect());

    // 2. Opening Zoom via keyboard Enter while the status-bar button has focus also lets Tab enter Zoom.
    h.key_press(Key::Escape);
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "100%, Zoom").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("zoom"));
    h.key_press(Key::Tab);
    h.run_steps(2);
    let focused = h.query_all_by(|n| n.is_focused()).next().expect("Tab enters Zoom after Enter on focused status bar Zoom");
    assert!(zoom_rect.contains(focused.rect().center()), "Tab entered Zoom after keyboard open: {:?} vs {zoom_rect:?}", focused.rect());

    // 3. Clicking away into Comments pane after opening Zoom from the status bar clears opener focus,
    //    so Tab stays in Comments pane rather than jumping into Zoom.
    h.key_press(Key::Escape);
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "100%, Zoom").click();
    h.run_steps(4);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("zoom"));
    let first_card = comments_pane(&h)
        .get_by(move |node| node.role() == Role::Label && node.value().as_deref() == Some("First thread"))
        .parent()
        .expect("first comment card");
    let reply_pos = first_card.get_by_role(Role::TextInput).rect().center();
    for pressed in [true, false] {
        h.input_mut().events.extend([
            Event::PointerMoved(reply_pos),
            Event::PointerButton { pos: reply_pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
        ]);
        h.step();
    }
    h.run_steps(2);
    h.key_press(Key::Tab);
    h.run_steps(2);
    let in_comments = comments_pane(&h).query_all_by(|n| n.is_focused()).next().expect("Tab stays in Comments pane after moving focus away");
    assert!(!zoom_rect.contains(in_comments.rect().center()), "Tab stayed out of Zoom: {:?} vs {zoom_rect:?}", in_comments.rect());

    // 4. Opening a child dialog from a parent dialog's Craft button (Go To -> Special…)
    //    lets Tab enter the child dialog immediately.
    h.key_press(Key::Escape);
    h.run_steps(3);
    h.state_mut().open_dialog("goTo", json!({}));
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Special…").click();
    h.run_steps(4);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("goToSpecial"));
    let special_rect = h.ctx.memory(|m| m.area_rect(egui::Id::unique("dialog").with("goToSpecial"))).expect("goToSpecial rect");
    h.key_press(Key::Tab);
    h.run_steps(2);
    let focused = h.query_all_by(|n| n.is_focused()).next().expect("Tab enters Go To Special opened from Go To");
    assert!(special_rect.contains(focused.rect().center()), "Tab entered Go To Special: {:?} vs {special_rect:?}", focused.rect());
}

#[test]
fn dialog_list_single_pass_shift_drag_away_does_not_commit() {
    use egui::{Modifiers, PointerButton, accesskit::Role};

    let mut h = harness();
    h.state_mut().open_dialog("formatCells", json!({"tab": "Number"}));
    h.run_steps(4);
    let list_rect = h.get_by_role_and_label(Role::ListBox, "Category:").rect();
    let currency = h.get_by_role_and_label(Role::ListBoxOption, "Currency").rect().center();
    let outside = egui::pos2(list_rect.right() + 60.0, currency.y + 40.0);

    for mods in [Modifiers::SHIFT, Modifiers::COMMAND] {
        h.input_mut().events.extend([
            Event::ModifiersChanged(mods),
            Event::PointerMoved(currency),
            Event::PointerButton { pos: currency, button: PointerButton::Primary, pressed: true, modifiers: mods },
            Event::PointerMoved(outside),
            Event::PointerButton { pos: outside, button: PointerButton::Primary, pressed: false, modifiers: mods },
            Event::ModifiersChanged(Modifiers::NONE),
        ]);
        h.step();
        h.run_steps(3);
        assert_eq!(
            h.state().dialog.as_ref().unwrap().values["style"]["num_fmt"],
            json!("General"),
            "single-pass {mods:?} press+drag+release must not commit Currency"
        );
    }
}
