//! Print scaling through the visible Page Setup dialog and the normal XLSX save/open commands.

use crate::common::Harness;
use egui::{Event, Key, Modifiers, accesskit::Role};
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::model::PrintSettings;
use serde_json::json;

fn open(h: &mut Harness) {
    h.state_mut().open_dialog("pageSetup", json!({}));
    h.run_steps(3);
}

fn click(h: &mut Harness, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(2);
}

fn enter_number(h: &mut Harness, label: &str, number: u16) {
    h.get_by_role_and_label(Role::SpinButton, label).click();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    h.input_mut().events.push(Event::Text(number.to_string()));
    h.run_steps(2);
}

fn confirm(h: &mut Harness) {
    h.get_by_label_contains("OK").click();
    h.run_steps(2);
    assert!(h.state().dialog.is_none(), "OK closes Page Setup");
}

fn reopen_xlsx(h: &mut Harness) {
    let app = h.state_mut();
    let saved = app.run("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    app.run("file.open", json!({"name": "page-setup.xlsx", "base64": saved["base64"]})).unwrap();
    h.run_steps(3);
}

fn print(h: &Harness) -> &PrintSettings {
    &h.state().session.doc().unwrap().wb.active().unwrap().print
}

#[test]
fn page_setup_keeps_exact_fit_counts_when_reopened_from_xlsx() {
    let mut h = crate::support::blank_harness(4);
    for (width, height) in [(1, 0), (0, 1), (2, 3)] {
        open(&mut h);
        click(&mut h, "Fit to pages");
        enter_number(&mut h, "Pages wide:", width);
        enter_number(&mut h, "Pages tall:", height);
        confirm(&mut h);
        assert_eq!(print(&h).fit_to, Some((width, height)));

        reopen_xlsx(&mut h);
        assert_eq!(print(&h).fit_to, Some((width, height)), "after reopening XLSX");
        if width == 0 || height == 0 {
            open(&mut h);
            let label = if width == 0 { "Pages wide:" } else { "Pages tall:" };
            assert_eq!(h.get_by_role_and_label(Role::SpinButton, label).value().as_deref(), Some("Automatic"));
            confirm(&mut h);
            assert_eq!(print(&h).fit_to, Some((width, height)), "opening and accepting the dialog preserves automatic dimensions");
        }
    }
}

#[test]
fn page_setup_restores_both_scaling_settings_across_mode_switches_and_xlsx() {
    let mut h = crate::support::blank_harness(4);
    open(&mut h);
    enter_number(&mut h, "Scale (%):", 73);
    confirm(&mut h);
    assert_eq!((print(&h).scale, print(&h).fit_to), (73, None));
    reopen_xlsx(&mut h);
    assert_eq!((print(&h).scale, print(&h).fit_to), (73, None));

    open(&mut h);
    click(&mut h, "Fit to pages");
    enter_number(&mut h, "Pages wide:", 2);
    enter_number(&mut h, "Pages tall:", 3);
    confirm(&mut h);
    reopen_xlsx(&mut h);
    assert_eq!((print(&h).scale, print(&h).fit_to), (73, Some((2, 3))), "fit mode retains the last percentage");

    open(&mut h);
    click(&mut h, "Scale by percentage");
    confirm(&mut h);
    reopen_xlsx(&mut h);
    assert_eq!((print(&h).scale, print(&h).fit_to), (73, None));
    open(&mut h);
    click(&mut h, "Fit to pages");
    confirm(&mut h);
    assert_eq!(print(&h).fit_to, Some((2, 3)), "percent mode retains the last fit dimensions");
}
