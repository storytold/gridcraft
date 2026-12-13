//! The shared Page Setup dialog edits the orientation used by print preview and the saved sheet.

use crate::common::Harness;
use egui::Key;
use egui::accesskit::{Role, Toggled};
use egui_kittest::kittest::{NodeT, Queryable as _};
use gridcraft_engine::io::base64_decode;
use gridcraft_engine::model::{Orientation, PrintSettings};
use serde_json::json;

fn print_settings(h: &Harness) -> &PrintSettings {
    &h.state().session.active().unwrap().wb.active().unwrap().print
}

#[test]
fn page_setup_orientation_updates_backstage_preview_pdf_and_xlsx() {
    let mut h = crate::support::blank_harness(4);
    let app = h.state_mut();
    app.run("cell.set", json!({"cell": "A1", "input": "Print me"})).unwrap();
    app.run("home.columnWidth", json!({"cols": "A:D", "width": 205})).unwrap();
    // This print area fits one Letter page in landscape and takes two in portrait.
    app.run("pageLayout.pageSetup", json!({"paper": "Letter", "printArea": "A1:D1", "left": 1.25, "right": 0.75, "pageOrder": "overThenDown"}))
        .unwrap();
    app.run("ui.backstage", json!({"page": "print"})).unwrap();
    h.run_steps(3);
    let before = print_settings(&h).clone();
    assert!(h.query_by_label("Page 1 of 2").is_some());
    h.get_by_label("Page Setup…").click();
    h.run_steps(3);
    let portrait = h.get_by_role_and_label(Role::RadioButton, "Portrait");
    assert_eq!(portrait.accesskit_node().toggled(), Some(Toggled::True));
    assert_eq!(h.get_by_role_and_label(Role::RadioButton, "Landscape").accesskit_node().toggled(), Some(Toggled::False));
    portrait.focus();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::RadioButton, "Portrait").is_focused());
    h.key_press(Key::Tab);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::RadioButton, "Landscape").is_focused());
    h.key_press(Key::Space);
    h.run_steps(2);
    assert_eq!(h.get_by_role_and_label(Role::RadioButton, "Landscape").accesskit_node().toggled(), Some(Toggled::True));
    assert_eq!(print_settings(&h), &before, "the radio edits the dialog until OK");
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(h.state().dialog.is_none());
    assert!(h.query_by_label("Page 1 of 1").is_some(), "the open Backstage preview must refresh");
    let landscape = PrintSettings { orientation: Orientation::Landscape, ..before.clone() };
    assert_eq!(print_settings(&h), &landscape, "margins and page order are kept");

    let app = h.state_mut();
    let preview = app.run("file.printPreview", json!({})).unwrap();
    let page = &preview["pageList"][0];
    let (width, height) = (page["width"].as_f64().unwrap(), page["height"].as_f64().unwrap());
    assert!(width > height);
    let printed = app.run("file.print", json!({})).unwrap();
    let pdf = base64_decode(printed["base64"].as_str().unwrap()).unwrap();
    let media_box = format!("/MediaBox [0 0 {width} {height}]");
    assert!(pdf.windows(media_box.len()).any(|bytes| bytes == media_box.as_bytes()), "the PDF matches the landscape preview");
    let saved = app.run("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(print_settings(&h), &before, "one Undo restores the previous orientation");

    h.state_mut().run("file.open", json!({"name": "orientation.xlsx", "base64": saved["base64"]})).unwrap();
    assert_eq!(print_settings(&h).orientation, Orientation::Landscape, "orientation survives XLSX save and reopen");
}

#[test]
fn page_setup_orientation_keeps_saved_value_on_unchanged_ok_and_cancel() {
    let mut h = crate::support::blank_harness(4);
    let app = h.state_mut();
    app.run("home.insertSheet", json!({"before": 1})).unwrap();
    app.run("pageLayout.orientation", json!({"orientation": "landscape"})).unwrap();
    app.run("ui.ribbonTab", json!({"tab": "Page Layout"})).unwrap();
    let before = print_settings(&h).clone();
    h.run_steps(3);

    h.get_by_label("Print Titles").click();
    h.run_steps(3);
    assert_eq!(h.get_by_role_and_label(Role::RadioButton, "Landscape").accesskit_node().toggled(), Some(Toggled::True));
    h.get_by_label_contains("OK").click();
    h.run_steps(3);
    assert!(h.state().dialog.is_none());
    assert_eq!(print_settings(&h), &before, "OK keeps the sheet's saved orientation");

    for cancel_by_escape in [false, true] {
        h.get_by_label("Print Titles").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::RadioButton, "Portrait").click();
        h.run_steps(2);
        assert_eq!(h.get_by_role_and_label(Role::RadioButton, "Portrait").accesskit_node().toggled(), Some(Toggled::True));
        if cancel_by_escape {
            h.key_press(Key::Escape);
        } else {
            h.get_by_label_contains("Cancel").click();
        }
        h.run_steps(3);
        assert!(h.state().dialog.is_none());
        assert_eq!(print_settings(&h), &before);
    }
    let workbook = &h.state().session.active().unwrap().wb;
    assert_eq!(workbook.sheet(0).unwrap().print.orientation, Orientation::Portrait);
}
