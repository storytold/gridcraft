//! The File tab opens the Backstage view, which exposes the file operations without a native menu.

use std::sync::{Arc, Mutex};

use egui_kittest::kittest::{NodeT as _, Queryable as _};
use gridcraft_engine::{Session, core::CellRef, core::Value};
use gridcraft_ui_egui::i18n::Language;
use gridcraft_ui_egui::{Services, SheetApp};

fn harness(services: Services) -> egui_kittest::Harness<'static, SheetApp> {
    crate::support::services_harness(services, 4)
}

/// Opens File (the Backstage view) and clicks a navigation entry or page button.
fn choose(h: &mut egui_kittest::Harness<'static, SheetApp>, label: &str) {
    if h.state().backstage.is_none() {
        h.get_by_label("File").click();
        h.run_steps(3);
    }
    click(h, label);
}

fn click(h: &mut egui_kittest::Harness<'static, SheetApp>, label: &str) {
    h.get_by_role_and_label(egui::accesskit::Role::Button, label).click();
    h.run_steps(3);
}

fn page(h: &egui_kittest::Harness<'static, SheetApp>) -> Option<&'static str> {
    h.state().backstage.as_ref().map(|b| b.page.id())
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn file_exit_asks_before_quitting_and_cancel_keeps_the_workbook_open() {
    for (language, file, exit) in [(Language::En, "File", "Exit"), (Language::De, "Datei", "Beenden")] {
        let mut h = harness(Services::default());
        h.state_mut().run("app.language.set", serde_json::json!({"language": language.code()})).unwrap();
        h.run_steps(3);
        h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "42"})).unwrap();
        h.get_by_role_and_label(egui::accesskit::Role::Button, file).click();
        h.run_steps(2);

        let painted = h.output().shapes.iter().any(|shape| match &shape.shape {
            egui::Shape::Text(text) => text.galley.text() == exit && text.visual_bounding_rect().intersect(shape.clip_rect).is_positive(),
            _ => false,
        });
        assert!(painted, "File must paint the visible Exit label {exit}");
        let sent = click_commands(&mut h, exit);
        assert!(!sent.contains(&egui::ViewportCommand::Close), "the unsaved workbook holds the app open");
        assert!(h.state().backstage.is_none());
        let prompt = h.state().dialog.as_ref().unwrap();
        assert_eq!(prompt.name(), "saveChanges");
        assert_eq!(prompt.values.get("quit").and_then(serde_json::Value::as_bool), Some(true));

        let sent = click_commands(&mut h, language.tr("Cancel"));
        assert!(!sent.contains(&egui::ViewportCommand::Close), "Cancel keeps the app open");
        assert!(h.state().dialog.is_none());
        assert_eq!(h.state().session.documents().len(), 1);
        let workbook = h.state().session.active().unwrap();
        assert!(workbook.is_dirty());
        assert_eq!(workbook.wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(42.0));
    }
}

#[test]
fn print_preview_draws_checkbox_cells_but_keeps_plain_booleans() {
    use egui::{Color32, Rect, Shape, pos2};
    use serde_json::json;

    const STOP_TEXT: &str = "Text that must stop before the empty checkbox";
    const CROSS_TEXT: &str = "Text that can cross the suppressed checkbox";

    let mut h = harness(Services::default());
    h.state_mut().run("insert.checkbox", json!({"range": "A1:A3"})).unwrap();
    h.state_mut().run("cell.toggleCheckbox", json!({"cell": "A2"})).unwrap();
    h.state_mut().run("insert.checkbox", json!({"range": "B1"})).unwrap();
    h.state_mut().run("cell.set", json!({"cell": "B1", "input": "=TRUE()"})).unwrap();
    h.state_mut().run("insert.checkbox", json!({"range": "B2"})).unwrap();
    h.state_mut().run("cell.set", json!({"cell": "B2", "input": "17"})).unwrap();
    h.state_mut().run("cell.set", json!({"cell": "C1", "input": "TRUE"})).unwrap();
    h.state_mut().run("cell.set", json!({"cell": "C2", "input": STOP_TEXT})).unwrap();
    h.state_mut().run("cell.set", json!({"cell": "D1", "input": "Preview edge"})).unwrap();
    h.state_mut().run("cell.set", json!({"cell": "C3", "input": CROSS_TEXT})).unwrap();
    h.state_mut().run("insert.checkbox", json!({"range": "D2:D3"})).unwrap();
    {
        let doc = h.state_mut().session.active_mut().unwrap();
        let wb = Arc::make_mut(&mut doc.wb);
        let sheet = wb.sheet_mut(0).unwrap();
        for cell in ["D2", "D3"] {
            sheet.set_value(CellRef::parse(cell).unwrap(), Value::Empty);
        }
    }
    h.state_mut()
        .run(
            "home.conditionalFormat",
            json!({
                "range": "A3,D3",
                "rule": {"type": "expression", "formula": "=TRUE()", "style": {"num_fmt": "0.00"}}
            }),
        )
        .unwrap();
    h.state_mut().run("formulas.showFormulas", json!({"on": true})).unwrap();
    h.state_mut().run("ui.backstage", json!({"page": "print"})).unwrap();
    h.run_steps(3);
    assert_eq!(page(&h), Some("print"));

    let shapes = &h.output().shapes;
    let text_clip = |text, what| {
        let matches: Vec<_> = shapes.iter().filter(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == text)).collect();
        assert_eq!(matches.len(), 1, "{what} should paint one {text:?} label");
        matches[0].clip_rect
    };
    let c1 = text_clip("TRUE", "the plain Boolean");
    let a3_text = text_clip("FALSE", "the Boolean whose checkbox format was overridden");
    let b1 = text_clip("=TRUE()", "the formula displayed in a checkbox-formatted cell");
    let b2 = text_clip("17", "the number in a checkbox-formatted cell");
    let d1 = text_clip("Preview edge", "the text at the right edge of the print range");
    let c2 = text_clip(STOP_TEXT, "the text before an ordinary empty checkbox");
    let c3 = text_clip(CROSS_TEXT, "the text before a suppressed empty checkbox");

    // Use the preview's text clips for the column and row edges. The navigation pane can use
    // the same green fill as a checked box, so only look for box shapes clipped to each cell.
    let cell_at = |(left, right), row: Rect| Rect::from_min_max(pos2(left, row.top()), pos2(right, row.bottom()));
    let col_a = (a3_text.left(), b1.left());
    let col_d = (d1.left(), d1.right());
    let cell_boxes = |cell: Rect| {
        shapes
            .iter()
            .filter_map(move |shape| match &shape.shape {
                Shape::Rect(rect)
                    if shape.clip_rect.min.distance(cell.min) < 0.5
                        && shape.clip_rect.max.distance(cell.max) < 0.5
                        && cell.contains_rect(rect.rect)
                        && rect.rect.is_positive()
                        && rect.rect.center().distance(cell.center()) < 0.5
                        && (rect.rect.width() - rect.rect.height()).abs() < 0.5 =>
                {
                    Some(rect)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let checkbox = |cell, address| {
        let parts = cell_boxes(cell);
        let fill =
            parts.iter().find(|rect| rect.fill != Color32::TRANSPARENT).unwrap_or_else(|| panic!("{address} has no checkbox fill in {cell:?}"));
        let outline = parts.iter().find(|rect| rect.stroke.width > 0.0).unwrap_or_else(|| panic!("{address} has no checkbox outline in {cell:?}"));
        assert_eq!(fill.rect, outline.rect, "{address} box fill and outline should coincide");
        (fill.fill, outline.stroke.color)
    };
    let unchecked = checkbox(cell_at(col_a, b1), "A1");
    let checked = checkbox(cell_at(col_a, b2), "A2");
    let d2 = cell_at(col_d, b2);
    let d3 = cell_at(col_d, c3);
    assert_ne!(unchecked.0, unchecked.1, "the unchecked box has a distinct outline");
    assert_eq!(checked.0, checked.1, "the checked box has a solid appearance");
    assert_ne!(checked.0, unchecked.0, "the checked and unchecked fills should differ");
    assert_eq!(checkbox(d2, "D2"), unchecked, "an empty checkbox matches an unchecked one");
    assert!(cell_boxes(b1).is_empty(), "B1 shows its formula without painting a box");
    assert!(cell_boxes(b2).is_empty(), "B2 shows its number without painting a box");
    assert!(cell_boxes(c1).is_empty(), "C1 shows its plain Boolean without painting a box");
    assert!(cell_boxes(cell_at(col_a, c3)).is_empty(), "A3 shows FALSE without painting a box");
    assert!(cell_boxes(d3).is_empty(), "D3 does not paint a box");
    assert!(c2.right() <= d2.left() + 0.5, "C2 text stops before the empty checkbox");
    assert!(c3.right() >= d3.right() - 0.5, "C3 text crosses the same column when its checkbox is suppressed");
}

#[test]
fn print_preview_uses_error_modes_and_preserves_visible_formulas() {
    use egui::Shape;
    use gridcraft_engine::model::ErrorPrintMode;
    use serde_json::json;

    let mut h = harness(Services::default());
    for (cell, input) in [("A1", "=1/0"), ("A2", "#REF!"), ("A3", "'#DIV/0!")] {
        h.state_mut().run("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    h.state_mut().run("formulas.showFormulas", json!({"on": true})).unwrap();
    h.state_mut().run("ui.backstage", json!({"page": "print"})).unwrap();

    for (mode, printed_error) in [
        (ErrorPrintMode::Displayed, Some("#REF!")),
        (ErrorPrintMode::Blank, None),
        (ErrorPrintMode::Dash, Some("--")),
        (ErrorPrintMode::Na, Some("#N/A")),
    ] {
        let doc = h.state_mut().session.active_mut().unwrap();
        Arc::make_mut(&mut doc.wb).sheet_mut(0).unwrap().print.error_print_mode = Some(mode);
        h.run_steps(3);
        assert_eq!(page(&h), Some("print"));
        let count = |text| h.output().shapes.iter().filter(|shape| matches!(&shape.shape, Shape::Text(t) if t.galley.text() == text)).count();
        assert_eq!(count("=1/0"), 1, "{mode:?}");
        assert_eq!(count("#DIV/0!"), 1, "{mode:?}");
        for error in ["#REF!", "--", "#N/A"] {
            assert_eq!(count(error), usize::from(printed_error == Some(error)), "{mode:?}");
        }
    }
}

#[test]
fn clear_recent_files_from_backstage_keeps_open_workbooks() {
    use egui::accesskit::Role;
    use gridcraft_engine::model::Workbook;

    const CLEAR: &str = "Clear recent files";
    const FIRST: &str = "Recent Alpha.xlsx";
    const SECOND: &str = "Recent Beta.xlsx";
    let dir = std::env::temp_dir().join(format!("gridcraft-clear-recent-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let alpha = dir.join(FIRST);
    let beta = dir.join(SECOND);
    let bytes = gridcraft_xlsx::write_xlsx(&Workbook::new()).unwrap();
    for path in [&alpha, &beta] {
        std::fs::write(path, &bytes).unwrap();
    }
    let mut h = harness(Services::default());
    h.state_mut().ui.autocomplete = false;
    h.state_mut().open_path(alpha.to_str().unwrap());
    h.state_mut().open_path(beta.to_str().unwrap());
    assert_eq!(h.state().ui.recent, [beta.to_str().unwrap(), alpha.to_str().unwrap()]);
    // Refresh the accessibility tree after direct state opens before navigating the actual File tab.
    h.run_steps(3);
    let documents = |app: &SheetApp| app.session.documents().iter().map(|doc| (doc.uid, doc.path.clone(), doc.is_dirty())).collect::<Vec<_>>();
    let before = documents(h.state());
    let active = h.state().session.active_window();
    assert!(before.iter().any(|(_, path, dirty)| path.as_deref() == alpha.to_str() && !dirty));
    assert!(before.iter().any(|(_, path, dirty)| path.as_deref() == beta.to_str() && !dirty));

    choose(&mut h, "Home");
    assert!(!h.get_by_role_and_label(Role::Button, CLEAR).accesskit_node().is_disabled());
    choose(&mut h, "Open");
    h.get_by_role_and_label(Role::Button, FIRST);
    h.get_by_role_and_label(Role::Button, SECOND);
    h.get_by_role_and_label(Role::Button, CLEAR).focus();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::Button, CLEAR).is_focused());
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(page(&h), Some("open"));
    assert!(h.state().ui.recent.is_empty());
    assert!(h.get_by_role_and_label(Role::Button, CLEAR).accesskit_node().is_disabled());
    h.get_by_label("No recent workbooks yet.");
    assert!(h.query_by_label(FIRST).is_none());
    assert!(h.query_by_label(SECOND).is_none());
    assert_eq!(documents(h.state()), before);
    assert_eq!(h.state().session.active_window(), active);

    let saved_prefs = serde_json::to_vec(&h.state().ui).unwrap();
    let mut restarted = harness(Services::default());
    restarted.state_mut().ui = serde_json::from_slice::<gridcraft_ui_egui::UiState>(&saved_prefs).unwrap().at_startup();
    choose(&mut restarted, "Open");
    assert!(restarted.get_by_role_and_label(Role::Button, CLEAR).accesskit_node().is_disabled());
    assert!(!restarted.state().ui.autocomplete);
    restarted.state_mut().open_path(alpha.to_str().unwrap());
    // Opening a workbook closes Backstage, so render the ribbon before the next File-tab click.
    restarted.run_steps(3);
    choose(&mut restarted, "Open");
    assert_eq!(restarted.state().ui.recent, [alpha.to_str().unwrap()]);
    assert!(!restarted.get_by_role_and_label(Role::Button, CLEAR).accesskit_node().is_disabled());
    restarted.get_by_role_and_label(Role::Button, FIRST);
    assert!(restarted.query_by_label(SECOND).is_none());
    for path in [&alpha, &beta] {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        std::fs::remove_file(path).unwrap();
    }
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn new_and_open_from_the_file_tab_keep_the_ribbon_as_it_was() {
    let opened = Arc::new(Mutex::new(0));
    let capture = opened.clone();
    let mut h = harness(Services {
        pick_open: Some(Box::new(move || {
            *capture.lock().unwrap() += 1;
            None
        })),
        ..Default::default()
    });
    h.state_mut().ui.ribbon_tab = "Data".into();
    h.state_mut().ui.ribbon_collapsed = true;
    h.run_steps(2);
    h.get_by_label("File").click();
    h.run_steps(3);
    assert_eq!(page(&h), Some("home"), "the File tab opens the Backstage view on Home");
    choose(&mut h, "New");
    assert_eq!(page(&h), Some("new"));
    click(&mut h, "Blank workbook");
    assert_eq!(h.state().session.documents().len(), 2);
    assert!(h.state().backstage.is_none(), "creating a workbook returns to the sheet");
    choose(&mut h, "Open");
    click(&mut h, "Browse…");
    assert_eq!(*opened.lock().unwrap(), 1, "Browse invokes the platform file picker");
    assert_eq!(page(&h), Some("open"), "a cancelled pick stays on File › Open");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.state().backstage.is_none(), "Esc returns to the sheet");
    assert_eq!(h.state().ui.ribbon_tab, "Data");
    assert!(h.state().ui.ribbon_collapsed);
}

/// Esc first cancels the focused File-page field, then closes File on the next press.
#[test]
fn escape_leaves_file_fields_before_closing_the_view() {
    use egui::accesskit::Role;

    for (page_id, label) in [
        ("info", "Title"),
        ("info", "Subject"),
        ("info", "Author"),
        ("info", "Company"),
        ("info", "Keywords"),
        ("info", "Description"),
        ("options", "Maximum Iterations:"),
        ("options", "Maximum Change:"),
        ("print", "Copies"),
    ] {
        let services = Services {
            printers: Some(Box::new(|| {
                let (tx, rx) = std::sync::mpsc::channel();
                tx.send(Vec::new()).unwrap();
                rx
            })),
            ..Default::default()
        };
        let mut session = Session::new();
        session.new_workbook();
        let mut h = crate::common::harness_with(
            crate::common::builder().with_size(egui::vec2(1200.0, 1400.0)),
            crate::common::prepare(SheetApp::new(session, services)),
            4,
        );
        h.state_mut().run("formulas.calculationOptions", serde_json::json!({"iterative": true})).unwrap();
        h.state_mut().run("ui.backstage", serde_json::json!({"page": page_id})).unwrap();
        h.run_steps(3);
        let role = if page_id == "print" { Role::SpinButton } else { Role::TextInput };
        h.get_by_role_and_label(role, label).click();
        h.run_steps(2);
        assert!(h.ctx.text_edit_focused(), "{label} has the caret");
        let original = h.get_by_role_and_label(role, label).value();
        let revision = h.state().session.active().unwrap().revision;
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(1);
        h.input_mut().events.push(egui::Event::Text("7".into()));
        h.run_steps(2);
        if page_id == "print" {
            assert_eq!(h.state().printing.settings.copies, 7, "Copies applies the entered value while editing");
        } else {
            assert_eq!(h.get_by_role_and_label(Role::TextInput, label).value().as_deref(), Some("7"));
        }
        let copies = h.state().printing.settings.copies;

        h.key_press(egui::Key::Escape);
        // With GridCraft's frame input, as the shells give it: Escape leaves the framework's fields too.
        crate::support::frames(&mut h, 3);
        assert_eq!(page(&h), Some(page_id), "Esc in {label} keeps File open");
        assert!(!h.ctx.text_edit_focused(), "Esc leaves {label}");
        assert_eq!(h.state().session.active().unwrap().revision, revision, "Esc does not commit {label}");
        if page_id == "print" {
            assert_eq!(h.state().printing.settings.copies, copies, "leaving Copies preserves its existing live value");
        } else {
            assert_eq!(h.get_by_role_and_label(Role::TextInput, label).value(), original, "Esc discards the {label} draft");
        }

        h.key_press(egui::Key::Escape);
        // With GridCraft's frame input, as the shells give it: Escape leaves the framework's fields too.
        crate::support::frames(&mut h, 3);
        assert_eq!(page(&h), None, "the next Esc returns to the sheet");
    }
}

#[test]
fn save_actions_include_the_cell_draft_and_close_keeps_the_unsaved_prompt() {
    let downloads = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
    let capture = downloads.clone();
    let mut h = harness(Services {
        download: Some(Box::new(move |name, bytes| capture.lock().unwrap().push((name.to_string(), bytes.to_vec())))),
        ..Default::default()
    });
    h.input_mut().events.push(egui::Event::Text("123".into()));
    h.run_steps(2);
    assert!(h.state().editor.is_some());
    choose(&mut h, "Save");
    assert!(h.state().editor.is_none(), "opening File commits the cell draft");
    assert_eq!(page(&h), Some("saveAs"), "a workbook without a file saves through Save As");
    click(&mut h, "Download (.xlsx)");
    assert!(h.state().backstage.is_none());
    choose(&mut h, "Save As");
    click(&mut h, "Download (.xlsx)");
    choose(&mut h, "Export");
    click(&mut h, "CSV (Comma delimited)");
    let saved = downloads.lock().unwrap();
    assert_eq!(saved.len(), 3);
    for (_, bytes) in saved.iter().take(2) {
        let (wb, _) = gridcraft_engine::io::open_bytes("saved.xlsx", bytes).unwrap();
        assert_eq!(wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(123.0));
    }
    assert!(saved[2].0.ends_with(".csv"));
    assert!(String::from_utf8_lossy(&saved[2].1).contains("123"));
    drop(saved);
    choose(&mut h, "Close");
    assert!(h.state().backstage.is_none());
    assert_eq!(h.state().session.documents().len(), 1);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));
    assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(123.0));
}

#[test]
fn hosted_save_and_save_as_keep_the_same_name_and_send_distinct_edits() {
    use serde_json::json;

    let files = Arc::new(Mutex::new(Vec::new()));
    let saves = files.clone();
    let copies = files.clone();
    let mut h = harness(Services {
        download: Some(Box::new(move |name, bytes| saves.lock().unwrap().push((false, name.to_owned(), bytes.to_vec())))),
        host_save_as: Some(Box::new(move |name, bytes| copies.lock().unwrap().push((true, name.to_owned(), bytes.to_vec())))),
        ..Default::default()
    });
    h.state_mut().run("cell.set", json!({"cell": "A1", "input": "11"})).unwrap();
    choose(&mut h, "Save");
    assert_eq!(page(&h), Some("saveAs"));
    click(&mut h, "Download (.xlsx)");
    let first_save = files.lock().unwrap().pop().unwrap();
    assert!(!first_save.0, "first Save keeps its intent when it uses the Save As page");
    h.state_mut().run("file.open", json!({"name": "same-name.xlsx", "base64": gridcraft_engine::io::base64_encode(&first_save.2)})).unwrap();
    h.run_steps(3);

    h.state_mut().run("cell.set", json!({"cell": "A1", "input": "22"})).unwrap();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    crate::support::frames(&mut h, 3);

    h.state_mut().run("cell.set", json!({"cell": "A1", "input": "33"})).unwrap();
    h.key_press(egui::Key::F12);
    crate::support::frames(&mut h, 3);

    h.state_mut().run("cell.set", json!({"cell": "A1", "input": "44"})).unwrap();
    choose(&mut h, "Save");
    assert_eq!(page(&h), Some("saveAs"));
    // Choosing Save As explicitly on the same page overrides the ordinary-Save fallback.
    choose(&mut h, "Save As");
    click(&mut h, "Download (.xlsx)");
    h.state_mut().run("file.exportPdf", json!({})).unwrap();

    let captured = files.lock().unwrap();
    assert_eq!(captured.len(), 4);
    for ((save_as, name, bytes), (expected_intent, value)) in captured.iter().zip([(false, 22.0), (true, 33.0), (true, 44.0)]) {
        assert_eq!(*save_as, expected_intent);
        assert_eq!(name, "same-name.xlsx");
        let (wb, _) = gridcraft_engine::io::open_bytes(name, bytes).unwrap();
        assert_eq!(wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(value));
    }
    let (save_as, name, bytes) = &captured[3];
    assert!(!save_as && name == "same-name.pdf" && bytes.starts_with(b"%PDF-"));
}

#[test]
fn hosted_save_as_keeps_its_intent_after_loss_confirmation() {
    use serde_json::json;

    let files = Arc::new(Mutex::new(Vec::new()));
    let saves = files.clone();
    let copies = files.clone();
    let mut h = harness(Services {
        download: Some(Box::new(move |_, _| saves.lock().unwrap().push(false))),
        host_save_as: Some(Box::new(move |_, _| copies.lock().unwrap().push(true))),
        ..Default::default()
    });
    h.state_mut().run("pageLayout.pageSetup", json!({"excluded": true})).unwrap();
    h.state_mut().run_or_alert("file.saveAs", json!({}));
    h.run_steps(3);
    assert_eq!(dialog(&h).as_deref(), Some("saveLoss"));
    assert!(files.lock().unwrap().is_empty());
    click(&mut h, "Cancel");
    assert!(files.lock().unwrap().is_empty());
    assert!(h.state().session.active().unwrap().is_dirty());

    h.state_mut().run_or_alert("file.saveAs", json!({}));
    h.run_steps(3);
    assert_eq!(dialog(&h).as_deref(), Some("saveLoss"));
    click(&mut h, "Save Anyway");
    assert_eq!(files.lock().unwrap().as_slice(), &[true]);
}

/// Where the title bar's icon button for `name` is. Its icon has no text, so it is found by
/// hovering along the title bar until its tooltip ("Save (⌘S)") shows.
fn title_bar_button(h: &mut egui_kittest::Harness<'static, SheetApp>, name: &str) -> egui::Pos2 {
    let autosave = h.get_by_label("AutoSave").rect();
    let tip = format!("{name} (");
    let mut x = autosave.right();
    while x < autosave.right() + 300.0 {
        let at = egui::pos2(x, autosave.center().y);
        h.hover_at(at);
        h.run_steps(3);
        // The button's accessible label carries its tooltip, so the node found may be the button
        // itself rather than a tooltip at the pointer: aim at the node.
        if let Some(node) = h.query_by_label_contains(&tip) {
            return node.rect().center();
        }
        x += 6.0;
    }
    panic!("no title bar button shows a {tip:?} tooltip");
}

#[test]
fn the_title_bar_save_button_saves_the_cell_being_typed() {
    // Regression test for #223: the title bar's Save button saved the file without the cell the
    // user was still typing in.
    let dir = std::env::temp_dir().join(format!("gridcraft-title-bar-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Book.xlsx").to_string_lossy().into_owned();
    let mut h = harness(Services::default());
    h.state_mut().run("file.save", serde_json::json!({"path": &path})).unwrap();
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::Text("123".into()));
    h.run_steps(2);
    assert!(h.state().editor.is_some());
    let save = title_bar_button(&mut h, "Save");
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: save,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(1);
    }
    h.run_steps(2);
    assert!(h.state().editor.is_none(), "Save commits the cell draft");
    let (wb, _) = gridcraft_engine::io::open_bytes("Book.xlsx", &std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(123.0), "the saved file has the typed value");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
/// Options opens, named Backstage pages are reachable and accessible, an invalid page errors, and both close and Back leave Backstage.
fn file_options_opens_the_options_page_and_pages_are_reachable_by_command() {
    let mut h = harness(Services::default());
    let r = h.state_mut().run("file.options", serde_json::json!({})).unwrap();
    assert_eq!(r["calculation"]["mode"], "automatic");
    h.run_steps(3);
    h.check_accessibility();
    assert_eq!(page(&h), Some("options"));
    click(&mut h, "Info");
    h.check_accessibility();
    assert_eq!(page(&h), Some("info"));
    for id in ["print", "export", "saveAs", "new", "open", "home"] {
        h.state_mut().run("ui.backstage", serde_json::json!({"page": id})).unwrap();
        h.run_steps(2);
        h.check_accessibility();
        assert_eq!(page(&h), Some(id));
    }
    assert!(h.state_mut().run("ui.backstage", serde_json::json!({"page": "feedback"})).is_err());
    h.state_mut().run("ui.backstage", serde_json::json!({"page": "close"})).unwrap();
    assert!(h.state().backstage.is_none());
    // The back arrow returns to the sheet too.
    h.state_mut().run("ui.backstage", serde_json::json!({})).unwrap();
    h.run_steps(2);
    click(&mut h, "Back");
    h.check_accessibility();
    assert!(h.state().backstage.is_none());
}

/// Options › Show page breaks reflects and switches the active sheet's page breaks (Excel's
/// "Display options for this worksheet").
#[test]
fn options_show_page_breaks_switches_the_active_sheet() {
    let mut h = harness(Services::default());
    let on = |h: &egui_kittest::Harness<'static, SheetApp>| h.state().session.active().unwrap().wb.active().unwrap().show_page_breaks;
    h.state_mut().run("view.pageBreakPreview", serde_json::json!({})).unwrap();
    h.state_mut().run("view.normal", serde_json::json!({})).unwrap();
    h.state_mut().run("file.options", serde_json::json!({})).unwrap();
    h.run_steps(3);
    assert!(on(&h));
    h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Show page breaks").click();
    h.run_steps(3);
    assert!(!on(&h), "unchecking hides them");
    h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Show page breaks").click();
    h.run_steps(3);
    assert!(on(&h));
}

#[test]
fn translated_options_headings_show_no_context_prefix() {
    for language in [Language::Fr, Language::Sr, Language::Nl, Language::Ro] {
        let mut h = harness(Services::default());
        h.state_mut().run("app.language.set", serde_json::json!({"language": language.code()})).unwrap();
        h.state_mut().run("file.options", serde_json::json!({})).unwrap();
        h.run_steps(3);
        assert_eq!(page(&h), Some("options"));
        for key in ["Options|General", "Options|Save"] {
            let heading = language.tr(key);
            assert!(!heading.contains('|'), "{language:?}: {key} shows its context: {heading}");
            assert!(h.query_all_by_label(heading).next().is_some(), "{language:?}: no {heading} heading");
        }
        // Page Layout › Sheet Options: the Gridlines and Headings "View" checkboxes had the same
        // prefix. The View tab may share the word, so count at least the two checkboxes.
        h.state_mut().run("ui.backstage", serde_json::json!({"page": "close"})).unwrap();
        h.state_mut().ui.ribbon_tab = "Page Layout".into();
        h.run_steps(3);
        let view = language.tr("Sheet Options|View");
        assert!(!view.contains('|'), "{language:?}: Sheet Options|View shows its context: {view}");
        assert!(h.query_all_by_label(view).count() >= 2, "{language:?}: the Sheet Options checkboxes don't read {view}");
    }
}

#[test]
fn file_account_shows_the_version_and_opens_about() {
    let mut h = harness(Services::default());
    choose(&mut h, "Account");
    assert_eq!(page(&h), Some("account"));
    assert!(h.state().dialog.is_none());
    // The About dialog also shows the version; it must not be open yet.
    h.get_by_label(env!("CARGO_PKG_VERSION"));
    h.get_by_label(env!("CARGO_PKG_LICENSE"));
    click(&mut h, "About GridCraft");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("about"));
    assert_eq!(page(&h), Some("account"), "About opens over the File view, like Protect Workbook on Info");
}

#[test]
fn export_as_pdf_is_delivered_as_a_download() {
    let files = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
    let capture = files.clone();
    let mut h = harness(Services {
        download: Some(Box::new(move |name, bytes| capture.lock().unwrap().push((name.to_string(), bytes.to_vec())))),
        ..Default::default()
    });
    h.state_mut().run("file.exportPdf", serde_json::json!({})).unwrap();
    let got = files.lock().unwrap();
    assert_eq!(got.len(), 1, "Export as PDF hands a file to the browser");
    assert!(got[0].0.ends_with(".pdf"));
    assert!(got[0].1.starts_with(b"%PDF-"));
}

#[test]
fn save_as_offers_pdf_and_leaves_the_workbook_file_alone() {
    let dir = std::env::temp_dir().join(format!("gridcraft-save-as-type-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let (capture, target) = (asked.clone(), dir.clone());
    let mut h = harness(Services {
        pick_save: Some(Box::new(move |suggested| {
            capture.lock().unwrap().push(suggested.to_string());
            Some(target.join("Report").to_string_lossy().into_owned())
        })),
        ..Default::default()
    });
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "42"})).unwrap();
    choose(&mut h, "Save As");
    h.state_mut().backstage.as_mut().unwrap().save_format = "pdf";
    h.run_steps(2);
    click(&mut h, "Browse…");
    assert!(asked.lock().unwrap().first().is_some_and(|s| s.ends_with(".pdf")), "the picker is offered a .pdf name");
    assert!(std::fs::read(dir.join("Report.pdf")).unwrap().starts_with(b"%PDF-"));
    let d = h.state().session.active().unwrap();
    assert!(d.path.is_none() && d.is_dirty(), "a PDF is a copy, not the workbook's file");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The window's close button (or Alt+F4, or the OS quitting the app): steps until the request
/// has been handled and returns the viewport commands the app answered with.
fn request_window_close(h: &mut egui_kittest::Harness<'static, SheetApp>) -> Vec<egui::ViewportCommand> {
    h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
    step_commands(h)
}

/// Runs a few frames and gathers the commands sent to the window.
fn step_commands(h: &mut egui_kittest::Harness<'static, SheetApp>) -> Vec<egui::ViewportCommand> {
    let mut out = Vec::new();
    for _ in 0..3 {
        h.step();
        out.extend(h.output().viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.commands.clone()).unwrap_or_default());
    }
    out
}

fn click_commands(h: &mut egui_kittest::Harness<'static, SheetApp>, label: &str) -> Vec<egui::ViewportCommand> {
    h.get_by_role_and_label(egui::accesskit::Role::Button, label).click();
    step_commands(h)
}

#[test]
fn closing_the_window_asks_about_every_unsaved_workbook() {
    let mut h = harness(Services::default());
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "42"})).unwrap();
    h.state_mut().run("file.new", serde_json::json!({})).unwrap();
    h.state_mut().run("cell.set", serde_json::json!({"cell": "B2", "input": "7"})).unwrap();
    h.run_steps(2);

    let sent = request_window_close(&mut h);
    assert!(sent.contains(&egui::ViewportCommand::CancelClose), "unsaved changes hold the window open: {sent:?}");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));
    let sent = click_commands(&mut h, "Cancel");
    assert!(!sent.contains(&egui::ViewportCommand::Close), "Cancel keeps the app open");
    assert!(h.state().dialog.is_none());
    assert_eq!(h.state().session.documents().len(), 2, "Cancel keeps both workbooks");

    request_window_close(&mut h);
    let sent = click_commands(&mut h, "Don't Save");
    assert!(!sent.contains(&egui::ViewportCommand::Close), "the other workbook is still unsaved");
    assert_eq!(h.state().session.documents().len(), 1);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"), "then it asks about the next one");
    let sent = click_commands(&mut h, "Don't Save");
    assert!(sent.contains(&egui::ViewportCommand::Close), "once every workbook is answered the window closes: {sent:?}");
    let sent = request_window_close(&mut h);
    assert!(!sent.contains(&egui::ViewportCommand::CancelClose), "the close that follows is let through");
}

#[test]
fn closing_the_window_can_save_first_and_a_saved_workbook_closes_at_once() {
    let dir = std::env::temp_dir().join(format!("gridcraft-close-window-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Book.xlsx").to_string_lossy().into_owned();
    let mut h = harness(Services::default());
    h.state_mut().run("file.save", serde_json::json!({"path": &path})).unwrap();
    h.run_steps(2);
    let sent = request_window_close(&mut h);
    assert!(!sent.contains(&egui::ViewportCommand::CancelClose), "nothing unsaved: the window just closes");
    assert!(h.state().dialog.is_none());

    // A cell still being typed is an unsaved change too.
    h.input_mut().events.push(egui::Event::Text("123".into()));
    h.run_steps(2);
    assert!(h.state().editor.is_some());
    let sent = request_window_close(&mut h);
    assert!(sent.contains(&egui::ViewportCommand::CancelClose), "{sent:?}");
    let sent = click_commands(&mut h, "Save");
    assert!(sent.contains(&egui::ViewportCommand::Close), "{sent:?}");
    let (wb, _) = gridcraft_engine::io::open_bytes("Book.xlsx", &std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(wb.active().unwrap().value(CellRef::new(0, 0)), Value::Number(123.0), "Save wrote the change before closing");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn quitting_with_one_of_two_workbooks_unsaved_asks_once() {
    let mut h = harness(Services::default());
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "42"})).unwrap();
    h.state_mut().run("file.new", serde_json::json!({})).unwrap();
    h.run_steps(2);

    let sent = request_window_close(&mut h);
    assert!(sent.contains(&egui::ViewportCommand::CancelClose), "{sent:?}");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));
    assert_eq!(h.state().session.active_index(), 0, "the unsaved workbook comes forward");
    let sent = click_commands(&mut h, "Cancel");
    assert!(!sent.contains(&egui::ViewportCommand::Close), "Cancel stops the quit");
    assert_eq!(h.state().session.documents().len(), 2, "Cancel keeps both workbooks");

    request_window_close(&mut h);
    let sent = click_commands(&mut h, "Don't Save");
    assert!(sent.contains(&egui::ViewportCommand::Close), "the saved workbook isn't asked about: {sent:?}");
    assert!(h.state().dialog.is_none());
}

fn press_dialog_key(h: &mut egui_kittest::Harness<'static, SheetApp>, key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::ViewportCommand> {
    h.input_mut().events.push(egui::Event::ModifiersChanged(modifiers));
    h.input_mut().events.push(egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers });
    h.input_mut().events.push(egui::Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers });
    h.input_mut().events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    step_commands(h)
}

#[test]
fn save_changes_dialog_answers_with_single_key_shortcuts() {
    // 1. Single-key 'N' discards changes and closes the window (#2572)
    let mut h = harness(Services::default());
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "42"})).unwrap();
    h.run_steps(2);
    request_window_close(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));

    // Modified shortcuts (Ctrl+N, Alt+Y, Cmd+S) must be ignored and leave dialog open
    let sent = press_dialog_key(&mut h, egui::Key::N, egui::Modifiers::CTRL);
    assert!(!sent.contains(&egui::ViewportCommand::Close));
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"), "Ctrl+N must not answer the dialog");

    let sent = press_dialog_key(&mut h, egui::Key::Y, egui::Modifiers::ALT);
    assert!(!sent.contains(&egui::ViewportCommand::Close));
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"), "Alt+Y must not answer the dialog");

    // Unmodified 'N' answers "Don't Save"
    let sent = press_dialog_key(&mut h, egui::Key::N, egui::Modifiers::NONE);
    assert!(sent.contains(&egui::ViewportCommand::Close), "single-key 'N' closes the window");
    assert!(h.state().dialog.is_none());

    // 2. Single-key 'Y' writes changes to an existing file and closes
    let dir = std::env::temp_dir().join(format!("gridcraft-save-changes-key-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Book.xlsx").to_string_lossy().into_owned();
    let mut h = harness(Services::default());
    h.state_mut().run("file.save", serde_json::json!({"path": &path})).unwrap();
    h.run_steps(2);
    h.state_mut().run("cell.set", serde_json::json!({"cell": "B2", "input": "saved_with_y"})).unwrap();
    h.run_steps(2);

    request_window_close(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));

    let sent = press_dialog_key(&mut h, egui::Key::Y, egui::Modifiers::NONE);
    assert!(sent.contains(&egui::ViewportCommand::Close), "single-key 'Y' saves and closes");
    assert!(h.state().dialog.is_none());

    let (wb, _) = gridcraft_engine::io::open_bytes("Book.xlsx", &std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(wb.active().unwrap().value(CellRef::new(1, 1)), Value::text("saved_with_y"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_changes_dialog_held_key_repeat_ignored() {
    // Quitting multiple workbooks: single-key 'N' answers one workbook per key press
    let mut h = harness(Services::default());
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "first"})).unwrap();
    h.state_mut().run("file.new", serde_json::json!({})).unwrap();
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "second"})).unwrap();
    h.run_steps(2);

    request_window_close(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));
    assert_eq!(h.state().session.documents().len(), 2);

    // User presses 'N' to discard the first workbook without releasing the key yet
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::N,
        physical_key: Some(egui::Key::N),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    let sent = step_commands(&mut h);
    assert!(!sent.contains(&egui::ViewportCommand::Close));
    assert_eq!(h.state().session.documents().len(), 1);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));

    // While 'N' remains held down, OS auto-repeat events must NOT dismiss the second dialog
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::N,
        physical_key: Some(egui::Key::N),
        pressed: true,
        repeat: true,
        modifiers: egui::Modifiers::NONE,
    });
    let sent = step_commands(&mut h);
    assert!(!sent.contains(&egui::ViewportCommand::Close));
    assert_eq!(h.state().session.documents().len(), 1, "held-key repeat must not close the workbook");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"), "dialog must stay open");

    // The user releases 'N'
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::N,
        physical_key: Some(egui::Key::N),
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    step_commands(&mut h);

    // Fresh 'D' closes the final workbook and closes window
    let sent = press_dialog_key(&mut h, egui::Key::D, egui::Modifiers::NONE);
    assert!(sent.contains(&egui::ViewportCommand::Close));
    assert!(h.state().dialog.is_none());
}

#[test]
fn save_changes_dialog_button_focus_and_space() {
    // Focused "Don't Save" button: Enter activates it and discards changes
    let dir = std::env::temp_dir().join(format!("gridcraft-enter-focus-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("FocusTest.xlsx").to_string_lossy().into_owned();
    let mut h = harness(Services::default());
    h.state_mut().run("file.save", serde_json::json!({"path": &path})).unwrap();
    h.run_steps(2);
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "discard_this"})).unwrap();
    h.run_steps(2);

    request_window_close(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));

    h.get_by_label("Don't Save").focus();
    h.run_steps(1);

    let sent = press_dialog_key(&mut h, egui::Key::Enter, egui::Modifiers::NONE);
    assert!(sent.contains(&egui::ViewportCommand::Close));
    assert!(h.state().dialog.is_none());

    let (wb, _) = gridcraft_engine::io::open_bytes("FocusTest.xlsx", &std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(wb.active().unwrap().value(CellRef::new(0, 0)), Value::Empty, "changes were discarded");
    let _ = std::fs::remove_dir_all(&dir);

    // Default Enter without any focused button saves and closes
    let dir = std::env::temp_dir().join(format!("gridcraft-enter-default-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("DefaultEnterTest.xlsx").to_string_lossy().into_owned();
    let mut h = harness(Services::default());
    h.state_mut().run("file.save", serde_json::json!({"path": &path})).unwrap();
    h.run_steps(2);
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "saved_with_default_enter"})).unwrap();
    h.run_steps(2);

    request_window_close(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));

    let sent = press_dialog_key(&mut h, egui::Key::Enter, egui::Modifiers::NONE);
    assert!(sent.contains(&egui::ViewportCommand::Close));
    assert!(h.state().dialog.is_none());

    let (wb, _) = gridcraft_engine::io::open_bytes("DefaultEnterTest.xlsx", &std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(wb.active().unwrap().value(CellRef::new(0, 0)), Value::text("saved_with_default_enter"));
    let _ = std::fs::remove_dir_all(&dir);

    // Space key on focused "Don't Save" button activates it
    let dir = std::env::temp_dir().join(format!("gridcraft-space-focus-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("SpaceTest.xlsx").to_string_lossy().into_owned();
    let mut h = harness(Services::default());
    h.state_mut().run("file.save", serde_json::json!({"path": &path})).unwrap();
    h.run_steps(2);
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "discard_this"})).unwrap();
    h.run_steps(2);

    request_window_close(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));

    h.get_by_label("Don't Save").focus();
    h.run_steps(1);

    let sent = press_dialog_key(&mut h, egui::Key::Space, egui::Modifiers::NONE);
    assert!(sent.contains(&egui::ViewportCommand::Close));
    assert!(h.state().dialog.is_none());

    let (wb, _) = gridcraft_engine::io::open_bytes("SpaceTest.xlsx", &std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(wb.active().unwrap().value(CellRef::new(0, 0)), Value::Empty);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_changes_dialog_cancel_and_logical_key() {
    // Escape key cancels the dialog, keeping the workbook and window open
    let mut h = harness(Services::default());
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "keep_unsaved"})).unwrap();
    h.run_steps(2);
    request_window_close(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));

    let sent = press_dialog_key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!sent.contains(&egui::ViewportCommand::Close), "Escape must not close the window");
    assert!(h.state().dialog.is_none(), "Escape closes the Save Changes dialog");
    assert_eq!(h.state().session.documents().len(), 1, "workbook stays open");

    // Single-key 'C' cancels the dialog
    request_window_close(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));

    let sent = press_dialog_key(&mut h, egui::Key::C, egui::Modifiers::NONE);
    assert!(!sent.contains(&egui::ViewportCommand::Close), "'C' must not close the window");
    assert!(h.state().dialog.is_none(), "'C' closes the Save Changes dialog");
    assert_eq!(h.state().session.documents().len(), 1, "workbook stays open");

    // Logical key layout match: logical key is checked, avoiding accidental firing from physical key mappings
    let dir = std::env::temp_dir().join(format!("gridcraft-phys-key-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("PhysLayout.xlsx").to_string_lossy().into_owned();
    let mut h = harness(Services::default());
    h.state_mut().run("file.save", serde_json::json!({"path": &path})).unwrap();
    h.run_steps(2);
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "saved_via_logical_key"})).unwrap();
    h.run_steps(2);

    request_window_close(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));

    // Key::Z with physical Key::Y (e.g. QWERTZ layout) must NOT answer Save
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Z,
        physical_key: Some(egui::Key::Y),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    let sent = step_commands(&mut h);
    assert!(!sent.contains(&egui::ViewportCommand::Close), "logical Z must not trigger Save");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"), "dialog stays open");

    // Logical Key::Y answers Save
    let sent = press_dialog_key(&mut h, egui::Key::Y, egui::Modifiers::NONE);
    assert!(sent.contains(&egui::ViewportCommand::Close), "logical Y saves and closes");
    assert!(h.state().dialog.is_none());

    let (wb, _) = gridcraft_engine::io::open_bytes("PhysLayout.xlsx", &std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(wb.active().unwrap().value(CellRef::new(0, 0)), Value::text("saved_via_logical_key"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_changes_dialog_enter_on_focused_cancel() {
    // When Cancel button has focus, Enter activates Cancel without saving (#2572)
    let mut h = harness(Services::default());
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "keep_unsaved"})).unwrap();
    h.run_steps(2);

    request_window_close(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));

    // Focus Cancel button
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").focus();
    h.run_steps(1);

    let sent = press_dialog_key(&mut h, egui::Key::Enter, egui::Modifiers::NONE);
    assert!(!sent.contains(&egui::ViewportCommand::Close), "Enter on focused Cancel must not close the window");
    assert!(h.state().dialog.is_none(), "Enter on focused Cancel closes the dialog");
    assert_eq!(h.state().session.documents().len(), 1, "workbook stays open");
}

#[test]
fn save_changes_dialog_focused_button_ignores_modifiers_and_repeats() {
    let mut h = harness(Services::default());
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "first"})).unwrap();
    h.state_mut().run("file.new", serde_json::json!({})).unwrap();
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "second"})).unwrap();
    h.run_steps(2);

    request_window_close(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));
    assert_eq!(h.state().session.documents().len(), 2);

    h.get_by_label("Don't Save").focus();
    h.run_steps(1);

    // Modified Enter and Space on a focused button must not activate it.
    let sent = press_dialog_key(&mut h, egui::Key::Enter, egui::Modifiers::CTRL);
    assert!(!sent.contains(&egui::ViewportCommand::Close));
    assert_eq!(h.state().session.documents().len(), 2, "Ctrl+Enter must not dismiss the prompt");

    let sent = press_dialog_key(&mut h, egui::Key::Space, egui::Modifiers::CTRL);
    assert!(!sent.contains(&egui::ViewportCommand::Close));
    assert_eq!(h.state().session.documents().len(), 2, "Ctrl+Space must not dismiss the prompt");

    // Unmodified Space answers the first workbook; a held Space repeat must not dismiss the second.
    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Space,
        physical_key: Some(egui::Key::Space),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    let sent = step_commands(&mut h);
    assert!(!sent.contains(&egui::ViewportCommand::Close));
    assert_eq!(h.state().session.documents().len(), 1);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));

    h.input_mut().events.push(egui::Event::Key {
        key: egui::Key::Space,
        physical_key: Some(egui::Key::Space),
        pressed: true,
        repeat: true,
        modifiers: egui::Modifiers::NONE,
    });
    let sent = step_commands(&mut h);
    assert!(!sent.contains(&egui::ViewportCommand::Close));
    assert_eq!(h.state().session.documents().len(), 1, "Space repeat must not dismiss the second workbook");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));
}

#[test]
fn save_changes_dialog_batch_modifiers_and_same_frame_space() {
    // 1. A later modifier change in the same frame must not reject an unmodified shortcut event.
    let mut h = harness(Services::default());
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "42"})).unwrap();
    h.run_steps(2);
    request_window_close(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));

    h.input_mut().events.extend([
        egui::Event::Key { key: egui::Key::N, physical_key: Some(egui::Key::N), pressed: true, repeat: false, modifiers: egui::Modifiers::NONE },
        egui::Event::Key { key: egui::Key::N, physical_key: Some(egui::Key::N), pressed: false, repeat: false, modifiers: egui::Modifiers::NONE },
        egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
    ]);
    let sent = step_commands(&mut h);
    assert!(sent.contains(&egui::ViewportCommand::Close), "unmodified N followed by Shift in one batch still answers Don't Save");
    assert!(h.state().dialog.is_none());

    // 2. Same-frame multi-pass discard after Space activation must not reuse Space on the next prompt.
    let discard_once = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let discard_flag = discard_once.clone();
    let app = crate::common::app(crate::support::blank_session());
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        move |ui, app: &mut SheetApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.close_path(&ctx);
            app.ui(ui);
            if discard_flag.swap(false, std::sync::atomic::Ordering::Relaxed) {
                ctx.request_discard("same-frame second pass");
            }
        },
        app,
    );
    h.run_steps(4);
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "first"})).unwrap();
    h.state_mut().run("file.new", serde_json::json!({})).unwrap();
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "second"})).unwrap();
    h.run_steps(2);

    request_window_close(&mut h);
    assert_eq!(h.state().session.documents().len(), 2);
    h.get_by_label("Don't Save").focus();
    h.run_steps(1);

    discard_once.store(true, std::sync::atomic::Ordering::Relaxed);
    let sent = press_dialog_key(&mut h, egui::Key::Space, egui::Modifiers::NONE);
    assert!(!sent.contains(&egui::ViewportCommand::Close), "second workbook must stay open after same-frame discard");
    assert_eq!(h.state().session.documents().len(), 1);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("saveChanges"));
}

/// Book1 has a cell being typed when File › New runs (the macOS menu runs the command directly).
fn typing_in_book1_then_new(h: &mut egui_kittest::Harness<'static, SheetApp>) -> u64 {
    h.input_mut().events.push(egui::Event::Text("hello".into()));
    h.run_steps(2);
    assert!(h.state().editor.is_some());
    let book1 = h.state().session.doc().unwrap().uid;
    h.state_mut().run_or_alert("file.new", serde_json::json!({}));
    h.run_steps(3);
    book1
}

fn a1(h: &egui_kittest::Harness<'static, SheetApp>, doc: usize) -> Value {
    h.state().session.documents()[doc].wb.active().unwrap().value(CellRef::new(0, 0))
}

#[test]
fn new_workbook_keeps_the_typed_cell_in_the_first_and_switch_windows_brings_it_back() {
    let mut h = harness(Services::default());
    let book1 = typing_in_book1_then_new(&mut h);
    assert!(h.state().editor.is_none(), "the draft doesn't follow into Book2");
    assert_eq!(h.state().session.documents().len(), 2);
    assert_eq!(h.state().session.active_index(), 1);
    assert_eq!(a1(&h, 0), Value::text("hello"), "the draft is committed into Book1, as Enter would");
    assert!(h.state().session.documents()[0].is_dirty(), "so quitting asks about Book1");
    assert_eq!(a1(&h, 1), Value::Empty);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert_eq!(a1(&h, 1), Value::Empty, "Enter in Book2 writes nothing left over");

    // The key tip or command search opens the View tab's list; Book1 shows its unsaved bullet.
    h.state_mut().run_or_alert("view.switchWindows", serde_json::json!({}));
    h.run_steps(3);
    assert_eq!(h.state().ui.ribbon_tab, "View");
    h.get_by_label_contains("Book1 •").click();
    h.run_steps(3);
    assert_eq!(h.state().session.doc().unwrap().uid, book1);
    assert_eq!(h.state().session.documents().len(), 2);
    assert!(h.state().message.is_none());
}

#[test]
fn default_zoom_from_command_search_opens_the_options_page_and_a_percent_sets_it() {
    let mut h = harness(Services::default());
    h.run_steps(2);
    h.state_mut().run_or_alert("view.defaultZoom", serde_json::json!({}));
    h.run_steps(2);
    assert_eq!(page(&h), Some("options"));
    assert_eq!(h.state().session.prefs.default_zoom, 100, "choosing it without a value changes nothing");

    h.state_mut().run_or_alert("view.defaultZoom", serde_json::json!({"percent": 150}));
    assert_eq!(h.state().session.prefs.default_zoom, 150);
}

#[test]
fn a_draft_its_workbook_refuses_stops_the_switch_and_stays_open() {
    let mut h = harness(Services::default());
    let book1 = typing_in_book1_then_new(&mut h);
    let book2 = h.state().session.doc().unwrap().uid;
    h.state_mut().session.execute("data.validation", serde_json::json!({"range": "A1", "type": "list", "formula1": "\"Red,Green\""})).unwrap();
    h.input_mut().events.push(egui::Event::Text("Purple".into()));
    h.run_steps(2);
    h.state_mut().run_or_alert("view.switchWindows", serde_json::json!({"doc": book1}));
    h.run_steps(2);
    assert_eq!(h.state().session.doc().unwrap().uid, book2, "the switch doesn't happen");
    assert_eq!(h.state().editor.as_ref().map(|ed| ed.text.as_str()), Some("Purple"), "the draft stays open to fix");
    assert_eq!(a1(&h, 1), Value::Empty, "Book2 is unchanged");
    assert!(h.state().message.is_some(), "the refusal is reported");

    // Esc drops the draft; then the switch goes through.
    h.state_mut().message = None;
    h.state_mut().cancel_edit();
    h.state_mut().run_or_alert("view.switchWindows", serde_json::json!({"doc": book1}));
    h.run_steps(2);
    assert_eq!(h.state().session.doc().unwrap().uid, book1);
    assert!(h.state().message.is_none());
}

#[test]
fn an_untouched_f2_draft_leaves_the_workbook_clean_on_a_file_command() {
    let dir = std::env::temp_dir().join(format!("gridcraft-f2-draft-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Book.xlsx").to_string_lossy().into_owned();
    let mut h = harness(Services::default());
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "=1+2"})).unwrap();
    h.state_mut().run("file.save", serde_json::json!({"path": &path})).unwrap();
    h.run_steps(2);
    let undo = h.state().session.doc().unwrap().undo.len();
    h.key_press(egui::Key::F2);
    h.run_steps(2);
    assert_eq!(h.state().editor.as_ref().map(|ed| ed.text.as_str()), Some("=1+2"));
    h.state_mut().run_or_alert("file.new", serde_json::json!({}));
    h.run_steps(2);
    assert!(h.state().editor.is_none());
    let book1 = &h.state().session.documents()[0];
    assert!(!book1.is_dirty(), "nothing was typed, so nothing changed");
    assert_eq!(book1.undo.len(), undo, "and no undo step was added");
    let _ = std::fs::remove_dir_all(&dir);
}

fn pdf_picker_harness(dir: &std::path::Path) -> (Arc<Mutex<Vec<String>>>, egui_kittest::Harness<'static, SheetApp>) {
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let (capture, target) = (asked.clone(), dir.to_path_buf());
    let h = harness(Services {
        pick_save: Some(Box::new(move |suggested| {
            capture.lock().unwrap().push(suggested.to_string());
            Some(target.join("Report.xlsx").to_string_lossy().into_owned())
        })),
        ..Default::default()
    });
    (asked, h)
}

#[test]
fn the_palette_export_as_pdf_asks_where_to_save() {
    let dir = std::env::temp_dir().join(format!("gridcraft-export-pdf-palette-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (asked, mut h) = pdf_picker_harness(&dir);
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "42"})).unwrap();
    // The palette and menus go through run_or_alert.
    h.state_mut().run_or_alert("file.exportPdf", serde_json::json!({}));
    assert!(asked.lock().unwrap().first().is_some_and(|s| s.ends_with(".pdf")), "the picker is offered a .pdf name");
    assert!(std::fs::read(dir.join("Report.pdf")).unwrap().starts_with(b"%PDF-"), "the PDF is written, whatever extension the picker returned");
    assert!(h.state().message.is_none());
    let d = h.state().session.active().unwrap();
    assert!(d.path.is_none(), "a PDF is a copy, not the workbook's file");
    // Other params survive the round trip through the picker.
    h.state_mut().run_or_alert("file.exportPdf", serde_json::json!({"range": "nope"}));
    assert!(h.state().message.is_some(), "a bad range is reported, not swallowed");
    // A path in the params skips the picker.
    let before = asked.lock().unwrap().len();
    let named = dir.join("Named.pdf");
    h.state_mut().run_or_alert("file.exportPdf", serde_json::json!({"path": named.to_string_lossy()}));
    assert_eq!(asked.lock().unwrap().len(), before);
    assert!(named.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_cancelled_export_pdf_picker_writes_nothing() {
    let mut h = harness(Services { pick_save: Some(Box::new(|_| None)), ..Default::default() });
    h.state_mut().run_or_alert("file.exportPdf", serde_json::json!({}));
    assert!(h.state().message.is_none());
    assert!(h.state_mut().session.take_ui_requests().is_empty());
}

/// Options › Formulas: Maximum Iterations and Maximum Change, with the checkbox that enables them.
#[test]
fn options_sets_maximum_iterations_and_change_only_while_iteration_is_on() {
    use egui::accesskit::Role;
    let mut session = Session::new();
    session.new_workbook();
    // Tall enough that the Formulas section is on screen without scrolling.
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 1400.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        crate::common::prepare(SheetApp::new(session, Services::default())),
    );
    h.run_steps(4);
    h.state_mut().run("file.options", serde_json::json!({})).unwrap();
    h.run_steps(3);
    let calc = |h: &egui_kittest::Harness<'static, SheetApp>| h.state().session.active().unwrap().wb.calc.clone();
    // Resolve the field by its accessible name in both the disabled and enabled states.
    let field = |h: &egui_kittest::Harness<'static, SheetApp>, label: &str| h.get_by_role_and_label(Role::TextInput, label).rect();
    let disabled = |h: &egui_kittest::Harness<'static, SheetApp>, rect: egui::Rect| {
        h.get_all_by_role(Role::TextInput).find(|n| n.rect() == rect).unwrap().accesskit_node().is_disabled()
    };
    let retype = |h: &mut egui_kittest::Harness<'static, SheetApp>, rect: egui::Rect, text: &str| {
        h.input_mut().events.push(egui::Event::PointerMoved(rect.center()));
        h.run_steps(1);
        h.get_all_by_role(Role::TextInput).find(|n| n.rect() == rect).unwrap().click();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(1);
        for c in text.chars() {
            h.input_mut().events.push(egui::Event::Text(c.to_string()));
            h.run_steps(2);
        }
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
    };

    // Iteration is off: the two fields show the defaults, greyed out.
    let (iterations, change) = (field(&h, "Maximum Iterations:"), field(&h, "Maximum Change:"));
    assert!(disabled(&h, iterations) && disabled(&h, change), "the fields are disabled while iteration is off");
    assert_eq!(h.get_all_by_role(Role::TextInput).find(|n| n.rect() == iterations).unwrap().value().as_deref(), Some("100"));
    assert_eq!(h.get_all_by_role(Role::TextInput).find(|n| n.rect() == change).unwrap().value().as_deref(), Some("0.001"));

    h.get_by_role_and_label(Role::CheckBox, "Enable iterative calculation").click();
    h.run_steps(3);
    assert!(calc(&h).iterative);
    let (iterations, change) = (field(&h, "Maximum Iterations:"), field(&h, "Maximum Change:"));
    assert!(!disabled(&h, iterations) && !disabled(&h, change));

    retype(&mut h, iterations, "500");
    assert_eq!(calc(&h).max_iterations, 500);
    retype(&mut h, change, "0.01");
    assert_eq!(calc(&h).max_change, 0.01);
    assert!(h.state().message.is_none());

    // Out-of-range entries are refused with a message and change nothing (the command alone would clamp them).
    for bad in ["0", "32768", "12.5", "lots"] {
        retype(&mut h, iterations, bad);
        assert_eq!(calc(&h).max_iterations, 500, "{bad}");
        assert!(h.state_mut().message.take().is_some(), "{bad} is reported");
        h.run_steps(2);
    }
    retype(&mut h, iterations, "32767");
    assert_eq!(calc(&h).max_iterations, 32767);
    for bad in ["-1", "x"] {
        retype(&mut h, change, bad);
        assert_eq!(calc(&h).max_change, 0.01, "{bad}");
        assert!(h.state_mut().message.take().is_some(), "{bad} is reported");
        h.run_steps(2);
    }
    retype(&mut h, change, "0");
    assert_eq!(calc(&h).max_change, 0.0);

    // Undo puts the old value back in the field.
    h.state_mut().run("edit.undo", serde_json::json!({})).unwrap();
    h.run_steps(3);
    assert_eq!(calc(&h).max_change, 0.01);
    let change = field(&h, "Maximum Change:");
    assert_eq!(h.get_all_by_role(Role::TextInput).find(|n| n.rect() == change).unwrap().value().as_deref(), Some("0.01"));

    // A value typed but not confirmed with Enter is dropped when the checkbox switches iteration off.
    let iterations = field(&h, "Maximum Iterations:");
    h.input_mut().events.push(egui::Event::PointerMoved(iterations.center()));
    h.run_steps(1);
    h.get_all_by_role(Role::TextInput).find(|n| n.rect() == iterations).unwrap().click();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.input_mut().events.push(egui::Event::Text("777".into()));
    h.run_steps(2);
    h.get_by_role_and_label(Role::CheckBox, "Enable iterative calculation").click();
    h.run_steps(3);
    assert!(!calc(&h).iterative);
    assert_eq!(calc(&h).max_iterations, 32767, "an unconfirmed entry is not committed once iteration is off");
    assert!(h.state().message.is_none());

    // Spanish accepts a decimal comma in Maximum Change, and still a dot.
    h.get_by_role_and_label(Role::CheckBox, "Enable iterative calculation").click();
    h.run_steps(3);
    h.state_mut().run("app.language.set", serde_json::json!({"language": Language::Es.code()})).unwrap();
    h.state_mut().run("file.options", serde_json::json!({})).unwrap();
    h.run_steps(3);
    let change = field(&h, "Cambio máximo:");
    retype(&mut h, change, "0,02");
    assert_eq!(calc(&h).max_change, 0.02);
    retype(&mut h, change, "0.5");
    assert_eq!(calc(&h).max_change, 0.5);
    assert!(h.state().message.is_none());
}

/// Share › Export as Web Page (and the native File menu's Save as Web Page) asks for a name in its
/// own dialog. A bare name has no folder: written as typed it lands in the process's working
/// directory, where nobody looks for it (#1212). The save picker chooses the folder instead.
#[test]
fn save_a_copy_with_a_bare_name_asks_where_to_save_it() {
    let dir = std::env::temp_dir().join(format!("gridcraft-save-copy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let (capture, target) = (asked.clone(), dir.clone());
    let mut h = harness(Services {
        pick_save: Some(Box::new(move |suggested| {
            capture.lock().unwrap().push(suggested.to_string());
            Some(target.join("Chosen.html").to_string_lossy().into_owned())
        })),
        ..Default::default()
    });
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "42"})).unwrap();
    let save_copy = |h: &mut egui_kittest::Harness<'static, SheetApp>, path: &str| {
        h.state_mut().open_dialog("saveCopy", serde_json::json!({"format": "html"}));
        h.run_steps(3);
        h.state_mut().dialog.as_mut().unwrap().values.insert("path".into(), serde_json::json!(path));
        h.run_steps(2);
        h.get_by_label("   OK   ").click();
        h.run_steps(3);
    };
    let name = format!("gridcraft-save-copy-{}", std::process::id());
    save_copy(&mut h, &name);
    let stray = std::path::PathBuf::from(format!("{name}.html"));
    let written_in_cwd = stray.exists();
    let _ = std::fs::remove_file(&stray);
    assert!(!written_in_cwd, "a bare name is not written to the working directory");
    assert_eq!(*asked.lock().unwrap(), vec![format!("{name}.html")], "the picker is offered the typed name");
    assert!(std::fs::read_to_string(dir.join("Chosen.html")).unwrap().contains("42"), "the page is written where the picker says");
    assert!(h.state().message.is_none());
    // A full path skips the picker; a write that fails is reported, not swallowed.
    save_copy(&mut h, &dir.join("Named.html").to_string_lossy());
    assert!(dir.join("Named.html").exists());
    save_copy(&mut h, &dir.join("missing").join("Lost.html").to_string_lossy());
    assert!(h.state().message.is_some(), "a failed write is reported");
    assert_eq!(asked.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn new_window_shows_the_same_workbook_and_a_draft_settles_in_its_own_window() {
    let mut h = harness(Services::default());
    h.state_mut().run("selection.set", serde_json::json!({"range": "B2"})).unwrap();
    let first = h.state().session.active_window().unwrap();
    h.state_mut().run_or_alert("view.newWindow", serde_json::json!({}));
    h.run_steps(2);
    let second = h.state().session.active_window().unwrap();
    let book = h.state().session.doc().unwrap().uid;
    assert_ne!(first, second);
    assert_eq!(h.state().session.documents().len(), 1, "one workbook, two windows");
    let titles: Vec<String> = h.state().open_windows().iter().map(|w| w.title.clone()).collect();
    assert_eq!(titles, ["Book1:1", "Book1:2"]);

    // A draft typed in window 2 is entered in window 2's cell before window 1 comes forward.
    h.state_mut().run("selection.set", serde_json::json!({"range": "D4"})).unwrap();
    h.input_mut().events.push(egui::Event::Text("typed".into()));
    h.run_steps(2);
    h.state_mut().run_or_alert("view.switchWindows", serde_json::json!({"window": first}));
    h.run_steps(2);
    assert!(h.state().editor.is_none(), "the draft doesn't follow into window 1");
    assert_eq!(h.state().session.active_window(), Some(first));
    let d = h.state().session.doc().unwrap();
    assert_eq!(d.wb.active().unwrap().value(CellRef::parse("D4").unwrap()), Value::text("typed"));
    assert_eq!(d.selection.active, CellRef::parse("B2").unwrap(), "window 1 keeps its own selection");

    // Quitting asks once about the workbook, whichever window shows it.
    request_window_close(&mut h);
    let sent = click_commands(&mut h, "Don't Save");
    assert!(sent.contains(&egui::ViewportCommand::Close), "{sent:?}");
    assert!(h.state().session.document_index(book).is_none(), "both windows closed with the workbook");
}

#[test]
fn control_requests_route_to_a_window_and_list_windows() {
    use gridcraft_ui_egui::control::{Outcome, handle};
    let mut h = harness(Services::default());
    let first = h.state().session.active_window().unwrap();
    h.state_mut().run_or_alert("file.new", serde_json::json!({}));
    h.run_steps(2);
    let ctx = h.ctx.clone();
    let call = |h: &mut egui_kittest::Harness<'static, SheetApp>, method: &str, p: serde_json::Value| match handle(h.state_mut(), &ctx, method, &p) {
        Outcome::Done(v) => v,
        Outcome::Screenshot { .. } => serde_json::Value::Null,
    };
    let r = call(&mut h, "engine.execute", serde_json::json!({"command": "cell.set", "params": {"cell": "A1", "input": "one"}, "window": first}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(a1(&h, 0), Value::text("one"));
    assert_eq!(a1(&h, 1), Value::Empty);
    assert_eq!(h.state().session.active_index(), 1, "Book2 stays in front");
    let r = call(&mut h, "cell.get", serde_json::json!({"cell": "A1", "window": first}));
    assert!(r["result"].to_string().contains("one"), "{r}");

    let r = call(&mut h, "window.list", serde_json::json!({}));
    let rows = r["result"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{r}");
    assert_eq!((rows[0]["window"].as_u64(), rows[0]["title"].as_str(), rows[0]["dirty"].as_bool()), (Some(first), Some("Book1"), Some(true)));
    assert_eq!(rows[1]["active"].as_bool(), Some(true));
    let r = call(&mut h, "engine.execute", serde_json::json!({"command": "cell.get", "params": {"cell": "A1"}, "window": 999}));
    assert_eq!(r["ok"], false, "{r}");
}

/// A workbook with a sheet left out of whole-workbook printing, saved as `path` before it was marked.
fn marked_after_saving(services: Services, path: &str) -> egui_kittest::Harness<'static, SheetApp> {
    let mut h = harness(services);
    h.state_mut().run("file.save", serde_json::json!({"path": path})).unwrap();
    h.state_mut().run("pageLayout.pageSetup", serde_json::json!({"excluded": true})).unwrap();
    h.run_steps(2);
    h
}

fn dialog(h: &egui_kittest::Harness<'static, SheetApp>) -> Option<String> {
    h.state().dialog.as_ref().map(|d| d.name().to_string())
}

#[test]
fn saving_asks_before_it_drops_a_print_exclusion() {
    let dir = std::env::temp_dir().join(format!("gridcraft-save-loss-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (path, kept) = (dir.join("Book.xlsx").to_string_lossy().into_owned(), dir.join("Kept.json").to_string_lossy().into_owned());
    let target = kept.clone();
    let mut h = marked_after_saving(Services { pick_save: Some(Box::new(move |_| Some(target.clone()))), ..Default::default() }, &path);
    let before = std::fs::read(&path).unwrap();

    // Cancel: nothing is written and the workbook stays unsaved.
    h.state_mut().run_or_alert("file.save", serde_json::json!({}));
    h.run_steps(3);
    assert_eq!(dialog(&h).as_deref(), Some("saveLoss"));
    click(&mut h, "Cancel");
    assert_eq!(dialog(&h), None);
    assert!(h.state().session.active().unwrap().is_dirty());
    assert_eq!(std::fs::read(&path).unwrap(), before);

    // The other format keeps the mark and becomes the workbook's file.
    h.state_mut().run_or_alert("file.save", serde_json::json!({}));
    h.run_steps(3);
    click(&mut h, "Save as GridCraft Workbook…");
    assert_eq!(dialog(&h), None);
    let d = h.state().session.active().unwrap();
    assert!(!d.is_dirty() && d.path.as_deref() == Some(kept.as_str()));
    let (wb, _) = gridcraft_engine::io::open_bytes("Kept.json", &std::fs::read(&kept).unwrap()).unwrap();
    assert!(wb.active().unwrap().print.excluded);

    // Going ahead saves the .xlsx, and the same loss isn't asked about again.
    h.state_mut().run_or_alert("file.save", serde_json::json!({"path": &path}));
    h.run_steps(3);
    click(&mut h, "Save Anyway");
    assert!(!h.state().session.active().unwrap().is_dirty());
    assert_ne!(std::fs::read(&path).unwrap().len(), 0);
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
    h.state_mut().run_or_alert("file.save", serde_json::json!({}));
    h.run_steps(3);
    assert_eq!(dialog(&h), None);
    assert!(!h.state().session.active().unwrap().is_dirty());

    // A script is never asked: the result carries the loss.
    let r = h.state_mut().run("file.save", serde_json::json!({})).unwrap();
    assert!(r["warnings"][0].is_string() && dialog(&h).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn closing_goes_on_once_the_save_loss_is_answered() {
    let dir = std::env::temp_dir().join(format!("gridcraft-close-loss-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Book.xlsx").to_string_lossy().into_owned();
    let mut h = marked_after_saving(Services::default(), &path);
    request_window_close(&mut h);
    let sent = click_commands(&mut h, "Save");
    assert!(!sent.contains(&egui::ViewportCommand::Close), "the question comes first: {sent:?}");
    assert_eq!(dialog(&h).as_deref(), Some("saveLoss"));
    click_commands(&mut h, "Cancel");
    assert_eq!(h.state().session.documents().len(), 1, "Cancel keeps the workbook open");
    request_window_close(&mut h);
    click_commands(&mut h, "Save");
    let sent = click_commands(&mut h, "Save Anyway");
    assert!(sent.contains(&egui::ViewportCommand::Close), "{sent:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn autosave_waits_instead_of_dropping_a_print_exclusion() {
    let dir = std::env::temp_dir().join(format!("gridcraft-autosave-loss-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Book.xlsx").to_string_lossy().into_owned();
    let mut h = marked_after_saving(Services::default(), &path);
    let before = std::fs::read(&path).unwrap();
    h.state_mut().ui.autosave = true;
    for _ in 0..40 {
        h.run_steps(1);
        if h.state().notice.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(h.state().notice.is_some(), "it says AutoSave is on hold");
    assert!(h.state().session.active().unwrap().is_dirty());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// AutoSave's hold ends, with its notice, when there is nothing left to hold back for, and a later
/// hold on the same sheets is said again. A notice about something else stays.
#[test]
fn an_autosave_hold_ends_with_its_notice() {
    fn until(h: &mut egui_kittest::Harness<'_, SheetApp>, done: impl Fn(&SheetApp) -> bool) -> bool {
        for _ in 0..60 {
            h.run_steps(1);
            if done(h.state()) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        false
    }
    let held = |a: &SheetApp| a.notice.as_ref().is_some_and(|n| n.text.contains("on hold"));
    let exclude = |h: &mut egui_kittest::Harness<'_, SheetApp>, on: bool| {
        h.state_mut().run("pageLayout.pageSetup", serde_json::json!({"excluded": on})).unwrap();
    };
    let dir = std::env::temp_dir().join(format!("gridcraft-autosave-resume-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Book.xlsx").to_string_lossy().into_owned();
    let mut h = marked_after_saving(Services::default(), &path);
    h.state_mut().ui.autosave = true;
    assert!(until(&mut h, held));
    // Nothing is lost any more: AutoSave saves.
    exclude(&mut h, false);
    assert!(until(&mut h, |a| a.session.active().is_some_and(|d| !d.is_dirty())), "AutoSave resumed");
    assert!(until(&mut h, |a| a.notice.is_none()), "the hold's notice goes with it");
    // The same sheets again: held, and said again.
    exclude(&mut h, true);
    assert!(until(&mut h, held), "a later hold is said again");
    // Turning AutoSave off ends the hold, but not a notice about something else.
    let other = gridcraft_ui_egui::Notice { text: "Macros were kept.".into(), kind: gridcraft_ui_egui::NoticeKind::Info, action: None };
    h.state_mut().notice = Some(other.clone());
    h.state_mut().ui.autosave = false;
    h.run_steps(2);
    assert_eq!(h.state().notice.as_ref(), Some(&other));
    // A Save the user agreed to ends it too.
    h.state_mut().notice = None;
    h.state_mut().ui.autosave = true;
    assert!(until(&mut h, held));
    h.state_mut().run_or_alert("file.save", serde_json::json!({}));
    h.run_steps(3);
    click(&mut h, "Save Anyway");
    h.run_steps(2);
    assert_eq!(h.state().notice, None);
    assert!(!h.state().session.active().unwrap().is_dirty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Save As asks about the file that was picked, and leaves the workbook's own file alone.
#[test]
fn save_as_asks_about_the_picked_file_and_keeps_the_first_one() {
    let dir = std::env::temp_dir().join(format!("gridcraft-save-as-loss-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let at = |n: &str| dir.join(n).to_string_lossy().into_owned();
    let (path, other) = (at("Book.xlsx"), at("Other.xlsx"));
    let target = other.clone();
    let mut h = marked_after_saving(Services { pick_save: Some(Box::new(move |_| Some(target.clone()))), ..Default::default() }, &path);
    let before = std::fs::read(&path).unwrap();
    h.state_mut().run_or_alert("file.saveAs", serde_json::json!({}));
    h.run_steps(3);
    assert_eq!(dialog(&h).as_deref(), Some("saveLoss"));
    click(&mut h, "Save Anyway");
    assert_eq!(dialog(&h), None);
    assert_eq!(std::fs::read(&path).unwrap(), before, "the workbook's own file isn't overwritten");
    assert_eq!(h.state().session.active().unwrap().path.as_deref(), Some(other.as_str()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The question keeps what it asked about: neither a file that opens meanwhile nor the control
/// channel changes what Save Anyway writes.
#[test]
fn save_anyway_writes_what_was_asked_about() {
    use gridcraft_ui_egui::control::handle;
    let dir = std::env::temp_dir().join(format!("gridcraft-loss-bound-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let at = |n: &str| dir.join(n).to_string_lossy().into_owned();
    let inbox: gridcraft_ui_egui::Inbox = Default::default();
    let mut h = marked_after_saving(Services { inbox: Some(inbox.clone()), ..Default::default() }, &at("Book.xlsx"));
    let window = h.state().session.active_window().unwrap();
    h.state_mut().run_or_alert("file.save", serde_json::json!({}));
    h.run_steps(2);
    let ctx = h.ctx.clone();
    let set = serde_json::json!({"field": "params", "value": {"path": at("Elsewhere.xlsx")}});
    handle(h.state_mut(), &ctx, "ui.dialog.set", &set);

    inbox.lock().unwrap().push(("Dropped.csv".into(), b"1,2".to_vec()));
    h.run_steps(3);
    assert_eq!((h.state().session.documents().len(), dialog(&h)), (2, None), "the question stays in its window");
    h.state_mut().enter_window(window);
    h.run_steps(3);
    click(&mut h, "Save Anyway");
    assert!(!std::path::Path::new(&at("Elsewhere.xlsx")).exists());
    let d = h.state().session.active().unwrap();
    assert!(!d.is_dirty() && d.path.as_deref() == Some(at("Book.xlsx").as_str()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Agreeing is to exactly the sheets that lose the mark, also those the question only counts.
#[test]
fn another_excluded_sheet_is_asked_about_also_past_the_names_shown() {
    let dir = std::env::temp_dir().join(format!("gridcraft-loss-many-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Book.xlsx").to_string_lossy().into_owned();
    let mut h = harness(Services::default());
    let exclude = |h: &mut egui_kittest::Harness<'static, SheetApp>, name: &str, on: bool| {
        h.state_mut().run("pageLayout.pageSetup", serde_json::json!({"sheet": name, "excluded": on})).unwrap();
    };
    for i in 0..13 {
        h.state_mut().run("home.insertSheet", serde_json::json!({"name": format!("S{i:02}")})).unwrap();
    }
    h.state_mut().run("file.save", serde_json::json!({"path": &path})).unwrap();
    // In tab order: the last two in the workbook are past the ten names shown.
    let names: Vec<String> = h.state().session.active().unwrap().wb.sheets.iter().map(|s| s.name.clone()).collect();
    for n in &names[..12] {
        exclude(&mut h, n, true);
    }
    h.state_mut().run_or_alert("file.save", serde_json::json!({}));
    h.run_steps(3);
    click(&mut h, "Save Anyway");
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
    h.state_mut().run_or_alert("file.save", serde_json::json!({}));
    h.run_steps(3);
    assert_eq!(dialog(&h), None, "the same sheets aren't asked about again");
    exclude(&mut h, &names[11], false);
    exclude(&mut h, &names[12], true);
    h.state_mut().run_or_alert("file.save", serde_json::json!({}));
    h.run_steps(3);
    assert_eq!(dialog(&h).as_deref(), Some("saveLoss"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A question that another one replaces hands its close and quit on.
#[test]
fn closing_goes_on_after_a_second_save_loss_question() {
    let dir = std::env::temp_dir().join(format!("gridcraft-loss-again-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let at = |n: &str| dir.join(n).to_string_lossy().into_owned();
    let target = at("Other.xlsx");
    let mut h = marked_after_saving(Services { pick_save: Some(Box::new(move |_| Some(target.clone()))), ..Default::default() }, &at("Book.xlsx"));
    request_window_close(&mut h);
    click_commands(&mut h, "Save");
    let sent = click_commands(&mut h, "Save as GridCraft Workbook…");
    assert!(!sent.contains(&egui::ViewportCommand::Close), "an .xlsx was picked: asked again");
    assert_eq!(dialog(&h).as_deref(), Some("saveLoss"));
    let sent = click_commands(&mut h, "Save Anyway");
    assert!(sent.contains(&egui::ViewportCommand::Close), "{sent:?}");
    assert!(std::path::Path::new(&at("Other.xlsx")).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A workbook with no file goes through Save As first, and the close still follows the answer.
#[test]
fn closing_a_new_workbook_goes_on_after_save_as_asks() {
    let dir = std::env::temp_dir().join(format!("gridcraft-loss-new-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("New.xlsx").to_string_lossy().into_owned();
    let target = path.clone();
    let mut h = harness(Services { pick_save: Some(Box::new(move |_| Some(target.clone()))), ..Default::default() });
    h.state_mut().run("pageLayout.pageSetup", serde_json::json!({"excluded": true})).unwrap();
    h.run_steps(2);
    request_window_close(&mut h);
    click_commands(&mut h, "Save");
    assert_eq!(dialog(&h).as_deref(), Some("saveLoss"));
    let sent = click_commands(&mut h, "Save Anyway");
    assert!(sent.contains(&egui::ViewportCommand::Close) && std::path::Path::new(&path).exists(), "{sent:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The web's Save asks before the .xlsx is handed to the browser.
#[test]
fn a_download_asks_before_it_drops_a_print_exclusion() {
    let got = Arc::new(Mutex::new(Vec::new()));
    let sink = got.clone();
    let mut h = harness(Services { download: Some(Box::new(move |name, _| sink.lock().unwrap().push(name.to_string()))), ..Default::default() });
    h.state_mut().run("pageLayout.pageSetup", serde_json::json!({"excluded": true})).unwrap();
    for (answer, kind) in [("Cancel", None), ("Save as GridCraft Workbook…", Some(".json")), ("Save Anyway", Some(".xlsx"))] {
        h.state_mut().run_or_alert("file.save", serde_json::json!({}));
        h.run_steps(3);
        assert_eq!(dialog(&h).as_deref(), Some("saveLoss"));
        assert!(got.lock().unwrap().is_empty());
        click(&mut h, answer);
        let names = std::mem::take(&mut *got.lock().unwrap());
        assert_eq!((names.len(), names.first().map(|n| n.ends_with(kind.unwrap_or_default()))), (usize::from(kind.is_some()), kind.map(|_| true)));
    }
}

#[test]
fn get_data_imports_a_csv_into_the_open_workbook_instead_of_replacing_it() {
    let dir = std::env::temp_dir().join(format!("gridcraft-get-data-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let csv = dir.join("people.csv");
    std::fs::write(&csv, "name,age\nAda,36\n").unwrap();
    let picked = csv.to_string_lossy().to_string();
    let workbook_picker_used = Arc::new(Mutex::new(false));
    let flag = workbook_picker_used.clone();
    let mut h = harness(Services {
        pick_text: Some(Box::new(move || Some(picked.clone()))),
        pick_open: Some(Box::new(move || {
            *flag.lock().unwrap() = true;
            None
        })),
        ..Default::default()
    });
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "42"})).unwrap();
    // The ribbon button and the keytip both run `data.getData` with no file named.
    h.state_mut().run_or_alert("data.getData", serde_json::json!({}));
    assert!(!*workbook_picker_used.lock().unwrap(), "Get Data offers text files, not the workbook picker");
    assert_eq!(h.state().session.documents().len(), 1, "the workbook is not replaced or duplicated");
    let d = h.state().session.active().unwrap();
    assert_eq!(d.wb.sheets.len(), 2, "the data lands on a new sheet");
    assert_eq!(d.wb.sheets[0].value(CellRef::new(0, 0)), Value::Number(42.0), "the original sheet is untouched");
    assert_eq!(d.wb.active().unwrap().value(CellRef::new(1, 1)), Value::Number(36.0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn get_data_keeps_the_import_options_when_the_picker_supplies_the_file() {
    let dir = std::env::temp_dir().join(format!("gridcraft-get-data-opts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let csv = dir.join("people.csv");
    std::fs::write(&csv, "name;age\nAda;36\n").unwrap();
    let picked = csv.to_string_lossy().to_string();
    let mut h = harness(Services { pick_text: Some(Box::new(move || Some(picked.clone()))), ..Default::default() });
    h.state_mut().run_or_alert("data.fromTextCsv", serde_json::json!({"delimiter": ";", "sheet": "Staff"}));
    let d = h.state().session.active().unwrap();
    let sheet = d.wb.active().unwrap();
    assert_eq!(sheet.name, "Staff", "the sheet option survives the picker");
    assert_eq!(sheet.value(CellRef::new(1, 1)), Value::Number(36.0), "the delimiter option survives the picker");
    let _ = std::fs::remove_dir_all(&dir);
}
