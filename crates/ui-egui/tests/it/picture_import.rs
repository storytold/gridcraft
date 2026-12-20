//! Data ▸ From Picture's UI: bounded file reads, reported failures and editable preview rows.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::file_access::{self, AutomationRoots};
use gridcraft_engine::vision::{VisionRecognizer, VisionTask};
use gridcraft_ui_egui::control::{Outcome, handle};
use gridcraft_ui_egui::{Services, SheetApp};
use serde_json::{Value as Json, json};

use crate::common::{Harness, prepare};
use crate::support::{app_harness, blank_harness, blank_session, services_harness};

const PICTURE_PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];

struct CountingVision {
    calls: Arc<AtomicUsize>,
}

impl VisionRecognizer for CountingVision {
    fn recognize(&self, _: VisionTask, _: &[u8], _: &str) -> Result<String, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(r#"{"headerDetected": true, "rows": [["Item", "Qty"], ["Pens", "4"]]}"#.into())
    }
}

fn native_picture_harness(picked: &std::path::Path, calls: Arc<AtomicUsize>) -> Harness {
    let mut session = blank_session();
    session.vision = Some(Arc::new(CountingVision { calls }));
    let chosen = picked.to_path_buf();
    let services = Services { pick_picture: Some(Box::new(move || Some(chosen.to_string_lossy().into_owned()))), ..Default::default() };
    app_harness(prepare(SheetApp::new(session, services)), 4)
}

fn click(h: &mut Harness, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(3);
}

fn confirm(h: &mut Harness) -> Json {
    let ctx = h.ctx.clone();
    match handle(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({})) {
        Outcome::Done(value) => value,
        Outcome::Screenshot { .. } => json!(null),
    }
}

#[test]
fn a_clipboard_command_reports_the_failure_to_automation() {
    let mut h = blank_harness(4);
    let error = h.state_mut().run("data.fromPicture", json!({"source": "clipboard"})).expect_err("no clipboard image");
    assert!(error.contains("clipboard"), "{error}");
    assert!(h.state().dialog.is_none(), "no preview opened");
}

#[test]
fn an_oversized_picture_is_refused_before_encoding() {
    let path = std::env::temp_dir().join(format!("gridcraft-picture-too-big-{}.png", std::process::id()));
    let file = std::fs::File::create(&path).expect("temp file");
    file.set_len(16 * 1024 * 1024 + 1).expect("sparse file");
    let chosen = path.clone();
    let services = Services { pick_picture: Some(Box::new(move || Some(chosen.to_string_lossy().into_owned()))), ..Default::default() };
    let mut h = services_harness(services, 4);
    let error = h.state_mut().run("data.fromPicture", json!({"source": "file"})).expect_err("too large");
    assert!(error.contains("16 MiB"), "{error}");
    assert!(h.state().dialog.is_none(), "no preview opened");
    std::fs::remove_file(&path).expect("cleanup");
}

#[test]
fn a_confined_picker_cannot_read_a_picture_outside_the_read_root() {
    let base = std::env::temp_dir().join(format!("gridcraft-picture-root-outside-{}", std::process::id()));
    let inside = base.join("in");
    std::fs::create_dir_all(&inside).expect("read root");
    let outside = base.join("outside.png");
    std::fs::write(&outside, PICTURE_PNG).expect("outside picture");
    let roots = AutomationRoots::new(Some(&inside), None).expect("roots").expect("confined");
    let calls = Arc::new(AtomicUsize::new(0));
    let mut h = native_picture_harness(&outside, calls.clone());
    let result = file_access::confine(Some(&roots), || h.state_mut().run("data.fromPicture", json!({"source": "file"})));
    let error = result.expect_err("outside the read root");
    assert!(error.contains("outside the read root"), "{error}");
    assert_eq!(calls.load(Ordering::SeqCst), 0, "the recognizer never sees the outside picture");
    assert!(h.state().dialog.is_none(), "no preview opened");
    std::fs::remove_dir_all(&base).expect("cleanup");
}

#[test]
fn a_confined_picker_reads_a_picture_inside_the_read_root() {
    let base = std::env::temp_dir().join(format!("gridcraft-picture-root-inside-{}", std::process::id()));
    let inside = base.join("in");
    std::fs::create_dir_all(&inside).expect("read root");
    let picture = inside.join("table.png");
    std::fs::write(&picture, PICTURE_PNG).expect("picture");
    let roots = AutomationRoots::new(Some(&inside), None).expect("roots").expect("confined");
    let calls = Arc::new(AtomicUsize::new(0));
    let mut h = native_picture_harness(&picture, calls.clone());
    let result = file_access::confine(Some(&roots), || h.state_mut().run("data.fromPicture", json!({"source": "file"})));
    result.expect("inside the read root");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the recognizer ran");
    let dialog = h.state().dialog.as_ref().expect("preview opened");
    assert_eq!(dialog.name.as_str(), "fromPicture");
    std::fs::remove_dir_all(&base).expect("cleanup");
}

#[test]
fn a_cancelled_menu_pick_keeps_the_open_preview() {
    let mut h = blank_harness(4);
    h.state_mut().open_dialog("fromPicture", json!({"rows": [["Item", "Qty"]], "at": "A1"}));
    h.run_steps(4);
    h.state_mut().dialog.as_mut().expect("preview").values.insert("rows".into(), json!([["Edited", "Qty"]]));
    h.state_mut().open_dialog("fromPicture", json!({}));
    let dialog = h.state().dialog.as_ref().expect("the open preview is kept");
    assert_eq!(dialog.values["rows"], json!([["Edited", "Qty"]]), "its edits are kept");
    assert!(h.state().message.as_ref().is_some_and(|(_, m)| m.contains("picture")), "the failure is reported");
}

#[test]
fn a_pending_picture_stays_with_the_window_that_started_it() {
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::new(1, 1))
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("png");
    let sends: Arc<std::sync::Mutex<Vec<gridcraft_ui_egui::Inbox>>> = Arc::default();
    let queue = sends.clone();
    let mut session = blank_session();
    session.vision = Some(Arc::new(CountingVision { calls: Arc::new(AtomicUsize::new(0)) }));
    let services = Services {
        pick_picture_async: Some(Box::new(move |inbox| queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(inbox))),
        ..Default::default()
    };
    let mut h = app_harness(prepare(SheetApp::new(session, services)), 4);
    let first = h.state().session.active_window().expect("window");
    h.state_mut().run("data.fromPicture", json!({"source": "file"})).expect("picker started");
    h.state_mut().run("view.newWindow", json!({})).expect("second window");
    assert_ne!(h.state().session.active_window(), Some(first), "another window is active");
    let inbox = sends.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pop().expect("inbox");
    inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(("table.png".into(), bytes));
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "the other window does not open the preview");
    h.state_mut().run("window.activate", json!({"window": first})).expect("back");
    h.run_steps(4);
    let dialog = h.state().dialog.as_ref().expect("the preview opens in the window that picked it");
    assert_eq!(dialog.name.as_str(), "fromPicture");
}

#[test]
fn inspecting_a_picture_preview_does_not_return_the_ocr_rows() {
    let mut h = blank_harness(4);
    h.state_mut().open_dialog("fromPicture", json!({"rows": [["secret", "7"]], "at": "A1"}));
    h.run_steps(4);
    let inspected = gridcraft_ui_egui::control::inspect(h.state(), &h.ctx);
    assert_eq!(inspected["dialog"]["values"], Json::Null, "the cells are not exposed");
    assert_eq!(inspected["dialog"]["rows"], 1, "only the row count is reported");
}

#[test]
fn added_rows_and_columns_survive_until_ok_and_have_accessible_names() {
    let mut h = blank_harness(4);
    h.state_mut().open_dialog("fromPicture", json!({"rows": [["Item", "Qty"], ["Pens", "4"]], "header": true, "at": "A1"}));
    h.run_steps(4);
    assert!(h.query_by_label("Insert at:").is_some(), "the destination field has an accessible name");
    assert!(h.query_by_label("Row 1, column A").is_some(), "each preview cell has an accessible name");
    click(&mut h, "Add row");
    click(&mut h, "Add column");
    let dialog = h.state().dialog.as_ref().expect("dialog still open");
    let rows = dialog.values["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 3, "the added row stays until OK");
    assert!(rows.iter().all(|row| row.as_array().is_some_and(|cells| cells.len() == 3)), "the added column stays until OK");

    let result = confirm(&mut h);
    assert_eq!(result["ok"], json!(true), "{result}");
    let read = h.state_mut().run("sheet.read", json!({"range": "A1:C3"})).expect("read");
    let values = read["values"].as_array().expect("values");
    assert_eq!(values[0][0].as_str(), Some("Item"));
    assert_eq!(values[0][1].as_str(), Some("Qty"), "the original columns remain");
    assert!(values[0][2].is_null(), "the unused added column is trimmed from the insert");
    assert!(values[2][0].is_null(), "the unused added row is trimmed from the insert");
}

#[test]
fn a_failed_import_keeps_the_open_preview_edits() {
    let mut h = blank_harness(4);
    h.state_mut().open_dialog("fromPicture", json!({"rows": [["Item", "Qty"]], "at": "A1"}));
    h.run_steps(4);
    h.state_mut().dialog.as_mut().expect("preview").values.insert("rows".into(), json!([["Edited", "Qty"]]));
    let error = h.state_mut().run("data.fromPicture", json!({"source": "clipboard"})).expect_err("no clipboard image");
    assert!(error.contains("clipboard"), "{error}");
    let dialog = h.state().dialog.as_ref().expect("the open preview is kept");
    assert_eq!(dialog.values["rows"], json!([["Edited", "Qty"]]));
}

#[test]
fn a_preview_refuses_to_switch_sheets_under_its_destination() {
    let mut h = blank_harness(4);
    h.state_mut().run("home.insertSheet", json!({"name": "Other"})).expect("sheet");
    h.state_mut().open_dialog("fromPicture", json!({"rows": [["Item"]], "at": "A1"}));
    h.run_steps(4);
    let error = h.state_mut().run("sheet.activate", json!({"sheet": "Other"})).expect_err("sheet change");
    assert!(error.contains("From Picture preview"), "{error}");
    assert!(h.state().dialog.is_some(), "the preview stays open");
}

#[test]
fn the_web_picker_finishes_the_import_on_a_later_frame() {
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::new(1, 1))
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("png");
    let services = Services {
        pick_picture_async: Some(Box::new(move |inbox| {
            inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(("table.png".into(), bytes.clone()));
        })),
        ..Default::default()
    };
    let mut session = blank_session();
    session.vision = Some(Arc::new(CountingVision { calls: Arc::new(AtomicUsize::new(0)) }));
    let mut h = app_harness(prepare(SheetApp::new(session, services)), 4);
    h.state_mut().run("data.fromPicture", json!({"source": "file"})).expect("a picker in flight is not a failure");
    h.run_steps(4);
    let dialog = h.state().dialog.as_ref().expect("the async picker opened the preview");
    assert_eq!(dialog.name.as_str(), "fromPicture");
}

#[test]
fn a_late_picture_cannot_replace_the_macro_editor() {
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::new(1, 1))
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("png");
    let services = Services {
        pick_picture_async: Some(Box::new(move |inbox| {
            inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(("table.png".into(), bytes.clone()));
        })),
        ..Default::default()
    };
    let mut session = blank_session();
    session.vision = Some(Arc::new(CountingVision { calls: Arc::new(AtomicUsize::new(0)) }));
    let mut h = app_harness(prepare(SheetApp::new(session, services)), 4);
    h.state_mut().run("data.fromPicture", json!({"source": "file"})).expect("picker started");
    h.state_mut().open_dialog("macroEditor", json!({"macro": "Unsaved"}));
    h.state_mut().macros.editor.as_mut().expect("editor").draft.name = "Unsaved".into();
    h.run_steps(4);
    let dialog = h.state().dialog.as_ref().expect("the editor is kept");
    assert_eq!(dialog.name.as_str(), "macroEditor");
    assert_eq!(h.state().macros.editor.as_ref().map(|editor| editor.draft.name.as_str()), Some("Unsaved"), "the unsaved draft is kept");
}

#[test]
fn a_late_picture_cannot_replace_an_edited_preview() {
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::new(1, 1))
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("png");
    let services = Services {
        pick_picture_async: Some(Box::new(move |inbox| {
            inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(("table.png".into(), bytes.clone()));
        })),
        ..Default::default()
    };
    let mut session = blank_session();
    session.vision = Some(Arc::new(CountingVision { calls: Arc::new(AtomicUsize::new(0)) }));
    let mut h = app_harness(prepare(SheetApp::new(session, services)), 4);
    h.state_mut().run("data.fromPicture", json!({"source": "file"})).expect("picker started");
    h.state_mut().open_dialog("fromPicture", json!({"rows": [["Edited", "Qty"]], "at": "A1"}));
    h.run_steps(4);
    let dialog = h.state().dialog.as_ref().expect("the preview is kept");
    assert_eq!(dialog.values["rows"], json!([["Edited", "Qty"]]), "the edits are kept");
    assert!(h.state().message.as_ref().is_some_and(|(_, m)| m.contains("Close the open From Picture preview")), "the late pick is refused");
}

#[test]
fn a_controller_cannot_confirm_or_edit_the_picture_preview() {
    let mut h = blank_harness(4);
    h.state_mut().open_dialog("fromPicture", json!({"rows": [["Item"]], "at": "A1"}));
    h.run_steps(4);
    h.state_mut().control_request = true;
    let ctx = h.ctx.clone();
    let confirm = handle(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({}));
    let Outcome::Done(reply) = confirm else { panic!("no reply") };
    assert_eq!(reply["ok"], json!(false), "{reply}");
    let edit = handle(h.state_mut(), &ctx, "ui.dialog.set", &json!({"field": "at", "value": "B2"}));
    let Outcome::Done(reply) = edit else { panic!("no reply") };
    assert_eq!(reply["ok"], json!(false), "{reply}");
    let enter = handle(h.state_mut(), &ctx, "ui.key", &json!({"key": "Enter"}));
    let Outcome::Done(reply) = enter else { panic!("no reply") };
    assert_eq!(reply["ok"], json!(false), "{reply}");
    let wrapped = handle(h.state_mut(), &ctx, "engine.execute", &json!({"command": "ui.dialog", "params": {"name": "modelPanel"}}));
    let Outcome::Done(reply) = wrapped else { panic!("no reply") };
    assert_eq!(reply["ok"], json!(false), "{reply}");
    let dialog = h.state().dialog.as_ref().expect("the person's preview stays open");
    assert_eq!(dialog.name.as_str(), "fromPicture");
}
