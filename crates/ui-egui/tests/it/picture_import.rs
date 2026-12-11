//! Data ▸ From Picture's UI: bounded file reads, reported failures and editable preview rows.

use egui_kittest::kittest::Queryable as _;
use gridcraft_ui_egui::Services;
use gridcraft_ui_egui::control::{Outcome, handle};
use serde_json::{Value as Json, json};

use crate::common::Harness;
use crate::support::{blank_harness, services_harness};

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
    let mut h = services_harness(services, 4);
    h.state_mut().run("data.fromPicture", json!({"source": "file"})).expect("a picker in flight is not a failure");
    h.run_steps(4);
    let message = h.state().message.as_ref().map(|(_, text)| text.as_str()).unwrap_or_default();
    assert!(message.contains("vision model"), "the async picker reached recognition: {message}");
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
    let mut h = services_harness(services, 4);
    h.state_mut().run("data.fromPicture", json!({"source": "file"})).expect("picker started");
    h.state_mut().open_dialog("macroEditor", json!({"macro": "Unsaved"}));
    h.state_mut().macros.editor.as_mut().expect("editor").draft.name = "Unsaved".into();
    h.run_steps(4);
    let dialog = h.state().dialog.as_ref().expect("the editor is kept");
    assert_eq!(dialog.name.as_str(), "macroEditor");
    assert_eq!(h.state().macros.editor.as_ref().map(|editor| editor.draft.name.as_str()), Some("Unsaved"), "the unsaved draft is kept");
}
