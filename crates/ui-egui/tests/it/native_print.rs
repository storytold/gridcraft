//! Native print onboarding preserves engine PDF generation and submits the selected settings.
use gridcraft_engine::Session;
use gridcraft_ui_egui::printing::{Destination, Duplex, Feedback, Paper, Printer};
use gridcraft_ui_egui::{Services, SheetApp};
use serde_json::json;
use std::{cell::RefCell, rc::Rc};

#[test]
/// Opening settings and exporting do not spool; a configured native print submits its settings, and a spool error is reported.
fn native_print_uses_selected_settings_and_reports_spool_errors() {
    let mut session = Session::new();
    session.new_workbook();
    let mut app = SheetApp::new(session, Services::default());
    app.run("cell.set", json!({"cell":"A1", "input":"A sheet to print"})).unwrap();
    let jobs = Rc::new(RefCell::new(Vec::new()));
    let observed = jobs.clone();
    app.services.print_native = Some(Box::new(move |bytes, settings, _| {
        observed.borrow_mut().push((bytes, settings));
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(Err("printer is offline".into())).unwrap();
        receiver
    }));
    app.run_or_alert("file.print", json!({}));
    assert!(app.backstage.is_some(), "a shortcut opens settings without submitting");
    let pdf = app.run("file.print", json!({"sheets":"active"})).unwrap();
    assert!(pdf["base64"].as_str().is_some(), "the engine still returns PDF bytes without submitting");
    assert!(jobs.borrow().is_empty(), "opening settings/exporting does not spool");
    app.printing.printers.push(Printer::new("Chosen queue"));
    let configured = app.run("ui.printSettings", json!({"printer":"Chosen queue", "copies":3,"duplex":"shortEdge","grayscale":true})).unwrap();
    assert_eq!(configured["ready"], true);
    assert_eq!(configured["printers"][0]["name"], "Chosen queue");
    app.run("ui.printSubmit", json!({"sheets":"active"})).unwrap();
    assert!(app.printing.busy());
    let jobs = jobs.borrow();
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].0.starts_with(b"%PDF"));
    assert_eq!(jobs[0].1.destination, Destination::Printer("Chosen queue".into()));
    assert_eq!(jobs[0].1.copies, 3);
    assert_eq!(jobs[0].1.duplex, Some(Duplex::ShortEdge));
    assert!(jobs[0].1.grayscale);
    app.poll_printing(&egui::Context::default());
    assert_eq!(app.printing.message, Some(Feedback::Failed("printer is offline".into())));
    assert!(app.message.as_ref().unwrap().1.contains("printer is offline"));
}

#[test]
/// Print settings stay visible and accessible in an 800x700 window; toggling Grayscale updates the settings and readiness.
fn print_settings_are_visible_in_a_narrow_window() {
    use egui_kittest::kittest::{NodeT, Queryable};
    let mut session = Session::new();
    session.new_workbook();
    let mut app = crate::common::prepare(SheetApp::new(session, Services::default()));
    app.run("cell.set", json!({"cell":"A1", "input":"A sheet to print"})).unwrap();
    app.services.printers = Some(Box::new(|| {
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(vec![Printer::new("Test queue").is_default(true)]).unwrap();
        receiver
    }));
    app.services.print_native = Some(Box::new(|_, _, _| {
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(Ok("queued".into())).unwrap();
        receiver
    }));
    app.run("ui.backstage", json!({"page":"print"})).unwrap();
    let mut harness = crate::common::builder().with_size(egui::vec2(800.0, 700.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    harness.run_steps(5);
    assert!(!harness.get_by_label("Refresh").accesskit_node().is_disabled());
    assert!(!harness.get_by_label("Grayscale").accesskit_node().is_disabled());
    harness.get_by_label("Grayscale").click();
    harness.run_steps(2);
    assert!(harness.state().printing.settings.grayscale);
    assert!(harness.state().printing.ready());
}

#[test]
/// Every malformed print-settings request errors and leaves the prior settings unchanged.
fn invalid_print_settings_are_rejected_without_partial_changes() {
    let mut session = Session::new();
    session.new_workbook();
    let mut app = SheetApp::new(session, Services::default());
    app.printing.printers.push(Printer::new("Queue").is_default(true));
    let before = app.run("ui.printSettings", json!({})).unwrap();
    for params in [
        json!({"printer":"Missing"}),
        json!({"copies":0}),
        json!({"copies":1000}),
        json!({"copies":1.5}),
        json!({"copies":-1}),
        json!({"copies":"3"}),
        json!({"duplex":"maybe"}),
        json!({"grayscale":"yes"}),
        json!({"refresh":"yes"}),
        json!({"copies":3,"duplex":"invalid"}),
        json!([]),
    ] {
        assert!(app.run("ui.printSettings", params.clone()).is_err(), "{params}");
        assert_eq!(app.run("ui.printSettings", json!({})).unwrap(), before, "no partial update: {params}");
    }
}

#[test]
/// Two fast jobs each surface the same receipt exactly once.
fn repeated_fast_jobs_each_surface_an_identical_receipt() {
    let mut session = Session::new();
    session.new_workbook();
    let mut app = SheetApp::new(session, Services::default());
    app.printing.printers.push(Printer::new("Queue").is_default(true));
    app.run("ui.printSettings", json!({"printer":"Queue"})).unwrap();
    app.services.print_native = Some(Box::new(|_, _, _| {
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(Ok("same receipt".into())).unwrap();
        receiver
    }));
    for _ in 0..2 {
        app.toast = None;
        app.run("ui.printSubmit", json!({})).unwrap();
        // Completion may be consumed by the shared widget before the app's logic pass.
        app.printing.poll(&egui::Context::default());
        app.poll_printing(&egui::Context::default());
        assert!(app.toast.as_ref().unwrap().0.contains("same receipt"));
        app.toast = None;
        app.poll_printing(&egui::Context::default());
        assert!(app.toast.is_none());
    }
}

#[test]
fn queue_papers_ignore_late_answers_and_are_used_only_for_the_selected_queue() {
    let mut session = Session::new();
    session.new_workbook();
    let mut app = SheetApp::new(session, Services::default());
    app.run("cell.set", json!({"cell":"A1", "input":"Paper choice fixture"})).unwrap();
    app.printing.printers = vec![Printer::new("Label queue"), Printer::new("Office queue")];

    let (label_send, label_receive) = std::sync::mpsc::channel();
    let (office_send, office_receive) = std::sync::mpsc::channel();
    let replies = RefCell::new(std::collections::HashMap::from([("Label queue", label_receive), ("Office queue", office_receive)]));
    app.services.printer_papers = Some(Box::new(move |queue| replies.borrow_mut().remove(queue).unwrap()));
    let jobs = Rc::new(RefCell::new(Vec::new()));
    let observed = jobs.clone();
    app.services.print_native = Some(Box::new(move |bytes, settings, paper| {
        observed.borrow_mut().push((bytes, settings, paper));
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(Ok("queued".into())).unwrap();
        receiver
    }));

    let ctx = egui::Context::default();
    app.run("ui.printSettings", json!({"printer":"Label queue"})).unwrap();
    app.poll_printing(&ctx);
    app.run("ui.printSettings", json!({"printer":"Office queue"})).unwrap();
    app.poll_printing(&ctx);
    let office =
        Paper { id: "Legal".into(), name: "Office Legal".into(), width: 612.0, height: 1008.0, cups_media: Some("Legal".into()), windows_form: None };
    let side_feed =
        Paper { id: "LegalSideFeed".into(), name: "Office Legal Side Feed".into(), cups_media: Some("LegalSideFeed".into()), ..office.clone() };
    office_send.send(vec![office.clone(), side_feed.clone()]).unwrap();
    label_send
        .send(vec![Paper { id: "Label".into(), name: "Label".into(), width: 144.0, height: 216.0, cups_media: None, windows_form: None }])
        .unwrap();
    app.poll_printing(&ctx);
    assert!(app.run("ui.printSettings", json!({"paper":"Label"})).is_err());
    let configured = app.run("ui.printSettings", json!({"paper":"Legal"})).unwrap();
    assert_eq!(configured["papers"].as_array().unwrap().len(), 2);
    assert_eq!(configured["paper"], "Legal");

    app.run("ui.printSubmit", json!({})).unwrap();
    app.poll_printing(&ctx);
    let configured = app.run("ui.printSettings", json!({"paper":"LegalSideFeed"})).unwrap();
    assert_eq!(configured["paper"], "LegalSideFeed");
    app.run("ui.printSubmit", json!({})).unwrap();
    app.poll_printing(&ctx);
    let preview = app.run("file.printPreview", json!({})).unwrap();
    assert_eq!(preview["pageList"][0]["height"], 792.0, "workbook Page Setup stays Letter");
    assert!(app.run("ui.printSettings", json!({"printer":"Label queue","paper":"Legal"})).is_err());
    assert_eq!(app.run("ui.printSettings", json!({})).unwrap()["printer"], "Office queue");
    let switched = app.run("ui.printSettings", json!({"printer":"Label queue"})).unwrap();
    assert_eq!(switched["paper"], serde_json::Value::Null);
    app.run("ui.printSubmit", json!({})).unwrap();

    let jobs = jobs.borrow();
    assert_eq!(jobs.len(), 3);
    assert_eq!(jobs[0].1.destination, Destination::Printer("Office queue".into()));
    assert_eq!(jobs[0].2.as_ref(), Some(&office));
    assert!(String::from_utf8_lossy(&jobs[0].0).contains("/MediaBox [0 0 612 1008]"));
    assert_eq!(jobs[1].1.destination, Destination::Printer("Office queue".into()));
    assert_eq!(jobs[1].2.as_ref(), Some(&side_feed));
    assert!(String::from_utf8_lossy(&jobs[1].0).contains("/MediaBox [0 0 612 1008]"));
    assert_eq!(jobs[2].1.destination, Destination::Printer("Label queue".into()));
    assert!(jobs[2].2.is_none());
    assert!(String::from_utf8_lossy(&jobs[2].0).contains("/MediaBox [0 0 612 792]"));
}
