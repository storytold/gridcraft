//! The shared Page Setup dialog edits the orientation used by print preview and the saved sheet.

use crate::common::Harness;
use egui::Key;
use egui::accesskit::{Role, Toggled};
use egui_kittest::kittest::{NodeT, Queryable as _};
use gridcraft_engine::io::base64_decode;
use gridcraft_engine::model::{Orientation, PrintSettings};
use gridcraft_ui_egui::control::{Outcome, handle};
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
    h.get_by_role_and_label(Role::Link, "Page Setup…").click();
    h.run_steps(3);
    let portrait = h.get_by_role_and_label(Role::RadioButton, "Portrait");
    assert_eq!(portrait.accesskit_node().toggled(), Some(Toggled::True));
    assert_eq!(h.get_by_role_and_label(Role::RadioButton, "Landscape").accesskit_node().toggled(), Some(Toggled::False));
    // The form focuses its first margin on open. Tab through the form to reach Orientation.
    for _ in 0..12 {
        if h.get_by_role_and_label(Role::RadioButton, "Portrait").is_focused() {
            break;
        }
        h.key_press(Key::Tab);
        h.run_steps(2);
    }
    assert!(h.get_by_role_and_label(Role::RadioButton, "Portrait").is_focused(), "Tab did not reach the Portrait option");
    h.key_press(Key::ArrowDown);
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
    h.get_by_role_and_label(Role::Button, "   OK   ").click();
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
            h.get_by_role_and_label(Role::Button, " Cancel ").click();
        }
        h.run_steps(3);
        assert!(h.state().dialog.is_none());
        assert_eq!(print_settings(&h), &before);
    }
    let workbook = &h.state().session.active().unwrap().wb;
    assert_eq!(workbook.sheet(0).unwrap().print.orientation, Orientation::Portrait);
}

#[test]
fn page_setup_orientation_rejects_ok_after_sheet_change() {
    for delete_origin in [false, true] {
        let mut h = crate::support::blank_harness(4);
        let app = h.state_mut();
        app.run("home.insertSheet", json!({"before": 1})).unwrap();
        app.run("pageLayout.pageSetup", json!({"orientation": "landscape", "left": 1.25})).unwrap();
        app.run("sheet.activate", json!({"sheet": 0})).unwrap();
        app.open_dialog("pageSetup", json!({}));
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(Role::RadioButton, "Portrait").accesskit_node().toggled(), Some(Toggled::True));

        let app = h.state_mut();
        app.run("sheet.activate", json!({"sheet": 1})).unwrap();
        if delete_origin {
            // The other worksheet now occupies the original tab index.
            app.run("home.deleteSheet", json!({"sheet": 0})).unwrap();
            assert_eq!(app.session.active().unwrap().wb.active_sheet(), 0);
        }
        h.run_steps(2);
        let prints = |h: &Harness| h.state().session.active().unwrap().wb.sheets.iter().map(|s| s.print.clone()).collect::<Vec<_>>();
        let before = prints(&h);
        let undo = h.state().session.active().unwrap().undo.len();
        assert_eq!(print_settings(&h).orientation, Orientation::Landscape);
        h.get_by_label_contains("OK").click();
        h.run_steps(3);

        assert!(h.state().dialog.is_some(), "stale Page Setup stays open for cancel or retry");
        assert!(h.state().message.as_ref().is_some_and(|(_, text)| text.contains("Return to the original worksheet")));
        assert_eq!(prints(&h), before, "no worksheet is changed");
        assert_eq!(h.state().session.active().unwrap().undo.len(), undo, "no undo step is added");
    }
}

#[test]
fn page_setup_orientation_rejects_control_confirmation_after_workbook_change() {
    let mut h = crate::support::blank_harness(4);
    let app = h.state_mut();
    app.run("pageLayout.pageSetup", json!({"orientation": "landscape", "left": 1.25})).unwrap();
    let origin = app.session.active_index();
    app.open_dialog("pageSetup", json!({}));
    // Let the session switch before the per-window UI can park the old dialog.
    let other = app.session.new_workbook();
    assert_ne!(origin, other);
    assert_eq!(app.session.active_index(), other);
    let before = |app: &gridcraft_ui_egui::SheetApp| {
        app.session.documents().iter().map(|doc| (doc.wb.active().unwrap().print.clone(), doc.undo.len())).collect::<Vec<_>>()
    };
    let saved = before(app);
    assert_eq!(saved[origin].0.orientation, Orientation::Landscape);
    assert_eq!(saved[other].0.orientation, Orientation::Portrait);

    let Outcome::Done(reply) = handle(app, &egui::Context::default(), "ui.dialog.confirm", &json!({})) else {
        panic!("Page Setup confirmation answers immediately");
    };
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().is_some_and(|text| text.contains("Return to the original worksheet")), "{reply}");
    assert!(app.dialog.is_some());
    assert_eq!(before(app), saved, "neither workbook changes or gains an undo step");
}

#[test]
fn page_setup_draft_quality_shows_and_updates_only_the_active_sheet() {
    let mut h = crate::support::blank_harness(4);
    let app = h.state_mut();
    app.run("home.insertSheet", json!({"before": 1})).unwrap();
    app.run("sheet.activate", json!({"sheet": 1})).unwrap();
    app.run("pageLayout.pageSetup", json!({"draft": true, "left": 1.25})).unwrap();
    let before = print_settings(&h).clone();
    let other = h.state().session.active().unwrap().wb.sheet(0).unwrap().print.clone();

    h.state_mut().open_dialog("pageSetup", json!({}));
    h.run_steps(3);
    let draft = h.get_by_role_and_label(Role::CheckBox, "Draft quality");
    assert_eq!(draft.accesskit_node().toggled(), Some(Toggled::True));
    draft.click();
    h.run_steps(2);
    assert_eq!(h.get_by_role_and_label(Role::CheckBox, "Draft quality").accesskit_node().toggled(), Some(Toggled::False));
    assert_eq!(print_settings(&h), &before, "the checkbox edits the dialog until OK");
    h.get_by_role_and_label(Role::Button, "   OK   ").click();
    h.run_steps(3);
    assert!(h.state().dialog.is_none());
    let cleared = PrintSettings { draft: false, ..before.clone() };
    assert_eq!(print_settings(&h), &cleared, "clearing Draft keeps other print settings");
    assert_eq!(h.state().session.active().unwrap().wb.sheet(0).unwrap().print, other);

    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(print_settings(&h), &before, "one Undo restores Draft");
    h.state_mut().run("sheet.activate", json!({"sheet": 0})).unwrap();
    h.state_mut().open_dialog("pageSetup", json!({"tab": "Sheet"}));
    h.run_steps(3);
    assert_eq!(h.get_by_role_and_label(Role::CheckBox, "Draft quality").accesskit_node().toggled(), Some(Toggled::False));
    h.get_by_role_and_label(Role::CheckBox, "Draft quality").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "   OK   ").click();
    h.run_steps(3);
    assert_eq!(print_settings(&h), &PrintSettings { draft: true, ..other });
    assert_eq!(h.state().session.active().unwrap().wb.sheet(1).unwrap().print, before);
}

fn control(h: &mut Harness, method: &str, params: serde_json::Value) -> serde_json::Value {
    let ctx = h.ctx.clone();
    match handle(h.state_mut(), &ctx, method, &params) {
        Outcome::Done(v) => v,
        Outcome::Screenshot { .. } => json!(null),
    }
}

#[test]
fn page_setup_print_titles_prefill_change_clear_and_reject_independently() {
    let mut h = crate::support::blank_harness(4);
    {
        let app = h.state_mut();
        app.run(
            "pageLayout.pageSetup",
            json!({"titleRows": "1:2", "titleCols": "A:B", "left": 1.25, "pageOrder": "overThenDown", "printArea": "A1:D4"}),
        )
        .unwrap();
    }
    let before = print_settings(&h).clone();
    assert_eq!(before.title_rows, Some((0, 1)));
    assert_eq!(before.title_cols, Some((0, 1)));

    h.state_mut().run("ui.ribbonTab", json!({"tab": "Page Layout"})).unwrap();
    h.run_steps(3);
    h.get_by_label("Print Titles").click();
    h.run_steps(3);
    let dialog = h.state().dialog.as_ref().expect("Print Titles opens Page Setup");
    assert_eq!(dialog.values["titleRows"], json!("1:2"));
    assert_eq!(dialog.values["titleCols"], json!("A:B"));

    // Change only the rows; the columns, margins, order and print area stay.
    let set = control(&mut h, "ui.dialog.set", json!({"field": "titleRows", "value": "2:3"}));
    assert_eq!(set["ok"], json!(true));
    assert_eq!(set["result"]["titleRows"], json!("2:3"));
    assert_eq!(control(&mut h, "ui.dialog.confirm", json!({}))["ok"], json!(true));
    let changed = print_settings(&h).clone();
    assert_eq!(changed.title_rows, Some((1, 2)));
    assert_eq!(changed.title_cols, Some((0, 1)));
    assert_eq!(changed.margins, before.margins);
    assert_eq!(changed.page_order, before.page_order);
    assert_eq!(changed.print_area, before.print_area);

    // Reopening prefills both axes; blanking the rows clears only the rows.
    control(&mut h, "ui.dialog", json!({"name": "pageSetup", "tab": "Sheet"}));
    assert_eq!(h.state().dialog.as_ref().unwrap().values["titleRows"], json!("2:3"));
    assert_eq!(h.state().dialog.as_ref().unwrap().values["titleCols"], json!("A:B"));
    control(&mut h, "ui.dialog.set", json!({"field": "titleRows", "value": "  "}));
    assert_eq!(control(&mut h, "ui.dialog.confirm", json!({}))["ok"], json!(true));
    assert_eq!(print_settings(&h).title_rows, None);
    assert_eq!(print_settings(&h).title_cols, Some((0, 1)));

    // One undo restores the cleared rows and keeps the columns.
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(print_settings(&h).title_rows, Some((1, 2)));
    assert_eq!(print_settings(&h).title_cols, Some((0, 1)));

    // Malformed input is refused and erases neither axis.
    control(&mut h, "ui.dialog", json!({"name": "pageSetup"}));
    control(&mut h, "ui.dialog.set", json!({"field": "titleRows", "value": "not-rows"}));
    assert_eq!(control(&mut h, "ui.dialog.confirm", json!({}))["ok"], json!(false));
    assert!(h.state().dialog.is_some());
    assert_eq!(print_settings(&h).title_rows, Some((1, 2)));
    assert_eq!(print_settings(&h).title_cols, Some((0, 1)));
    h.state_mut().dialog = None;

    // Cross-axis and cell input is refused before either axis can change.
    for (field, value) in [("titleRows", "A:B"), ("titleCols", "1:2"), ("titleRows", "A1:B2"), ("titleCols", "A1:B2")] {
        control(&mut h, "ui.dialog", json!({"name": "pageSetup"}));
        control(&mut h, "ui.dialog.set", json!({"field": field, "value": value}));
        assert_eq!(control(&mut h, "ui.dialog.confirm", json!({}))["ok"], json!(false), "{field}={value}");
        assert!(h.state().dialog.is_some(), "{field}={value} keeps the dialog open");
        assert_eq!(print_settings(&h).title_rows, Some((1, 2)), "{field}={value}");
        assert_eq!(print_settings(&h).title_cols, Some((0, 1)), "{field}={value}");
        h.state_mut().dialog = None;
    }

    // Absolute endpoints round trip through the engine and reopen normalized.
    control(&mut h, "ui.dialog", json!({"name": "pageSetup"}));
    control(&mut h, "ui.dialog.set", json!({"field": "titleRows", "value": "$1:$2"}));
    control(&mut h, "ui.dialog.set", json!({"field": "titleCols", "value": "$A:$B"}));
    assert_eq!(control(&mut h, "ui.dialog.confirm", json!({}))["ok"], json!(true));
    assert_eq!(print_settings(&h).title_rows, Some((0, 1)));
    assert_eq!(print_settings(&h).title_cols, Some((0, 1)));
    control(&mut h, "ui.dialog", json!({"name": "pageSetup"}));
    assert_eq!(h.state().dialog.as_ref().unwrap().values["titleRows"], json!("1:2"));
    assert_eq!(h.state().dialog.as_ref().unwrap().values["titleCols"], json!("A:B"));
    h.state_mut().dialog = None;

    // A doubled `$` or a `$`-prefixed cell is still rejected without changing either axis.
    for (field, value) in [("titleRows", "$$1:$$2"), ("titleCols", "$$A:$$B"), ("titleRows", "$1:$B"), ("titleCols", "$A:$2")] {
        control(&mut h, "ui.dialog", json!({"name": "pageSetup"}));
        control(&mut h, "ui.dialog.set", json!({"field": field, "value": value}));
        assert_eq!(control(&mut h, "ui.dialog.confirm", json!({}))["ok"], json!(false), "{field}={value}");
        assert!(h.state().dialog.is_some(), "{field}={value} keeps the dialog open");
        assert_eq!(print_settings(&h).title_rows, Some((0, 1)), "{field}={value}");
        assert_eq!(print_settings(&h).title_cols, Some((0, 1)), "{field}={value}");
        h.state_mut().dialog = None;
    }

    // Page Layout also reaches the existing Header & Footer dialog and its &P of &N footer.
    h.state_mut().run("ui.ribbonTab", json!({"tab": "Page Layout"})).unwrap();
    h.run_steps(3);
    h.get_by_label("Header & Footer").click();
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().unwrap().name, "headerFooter");
    control(&mut h, "ui.dialog.set", json!({"field": "footer", "value": "&C&P of &N"}));
    assert_eq!(control(&mut h, "ui.dialog.confirm", json!({}))["ok"], json!(true));
    assert_eq!(print_settings(&h).footer, "&C&P of &N");
    assert_eq!(print_settings(&h).title_rows, Some((0, 1)));
}

#[test]
fn header_footer_confirm_after_sheet_switch_is_rejected() {
    let mut h = crate::support::blank_harness(4);
    let app = h.state_mut();
    app.run("home.insertSheet", json!({"before": 1})).unwrap();
    // Insertion activates the new tab (index 1); make the origin sheet 0 active first.
    app.run("sheet.activate", json!({"sheet": 0})).unwrap();
    assert_eq!(app.session.active().unwrap().wb.active_sheet(), 0);
    app.run("pageLayout.headerFooter", json!({"footer": "&COrigin"})).unwrap();
    control(&mut h, "ui.dialog", json!({"name": "headerFooter"}));
    assert_eq!(h.state().dialog.as_ref().unwrap().values["footer"], json!("&COrigin"));
    h.state_mut().run("sheet.activate", json!({"sheet": 1})).unwrap();
    assert_eq!(h.state().session.active().unwrap().wb.active_sheet(), 1);
    let undo_before = h.state().session.active().unwrap().undo.len();
    control(&mut h, "ui.dialog.set", json!({"field": "footer", "value": "&CWrong"}));
    assert_eq!(control(&mut h, "ui.dialog.confirm", json!({}))["ok"], json!(false));
    assert!(h.state().dialog.is_some(), "stale Header & Footer stays open");
    assert_eq!(h.state().session.active().unwrap().undo.len(), undo_before, "no undo step is added");
    let wb = &h.state().session.active().unwrap().wb;
    assert_eq!(wb.sheet(0).unwrap().print.footer, "&COrigin", "the origin sheet is unchanged");
    assert_eq!(wb.sheet(1).unwrap().print.footer, "", "the switched-to sheet is not written");
}
