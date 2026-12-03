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
        json!({"from":0}),
        json!({"from":-1}),
        json!({"from":2.5}),
        json!({"from":"2"}),
        json!({"to":"x"}),
        json!({"to":true}),
        json!({"to":u64::MAX}),
        json!({"from":2,"to":0}),
        json!({"pages":2}),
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

/// A workbook of 5 pages (A1:A50, a page break every 10 rows) whose footer numbers its pages.
fn five_pages() -> Session {
    let mut session = Session::new();
    session.new_workbook();
    let rows: Vec<Vec<serde_json::Value>> = (1..=50).map(|r| vec![json!(format!("R{r}"))]).collect();
    session.run("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    session.run("pageLayout.pageSetup", json!({"rowBreaks": [11, 21, 31, 41], "footer": "&CPage &P of &N"})).unwrap();
    session
}

/// Replaces the text of the field labelled `label` with `text` (empty clears it), as typed.
fn type_into(h: &mut egui_kittest::Harness<'_, SheetApp>, label: &str, text: &str) {
    use egui::accesskit::Role;
    use egui_kittest::kittest::Queryable;
    let rect = h.get_by_role_and_label(Role::TextInput, label).rect();
    h.input_mut().events.push(egui::Event::PointerMoved(rect.center()));
    h.run_steps(1);
    h.get_by_role_and_label(Role::TextInput, label).click();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(1);
    if text.is_empty() {
        h.key_press(egui::Key::Backspace);
    } else {
        h.input_mut().events.push(egui::Event::Text(text.into()));
    }
    h.run_steps(3);
}

/// The footers a PDF prints, in page order.
fn footers(pdf: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(pdf).lines().filter_map(|l| l.strip_prefix("(Page ")?.strip_suffix(") Tj")).map(|f| format!("Page {f}")).collect()
}

#[test]
/// `ui.printSettings` holds the Print view's page range: `from` and `to` are set, read back and
/// cleared with `null`, and `ui.printSubmit` prints that range unless the call names its own.
fn print_settings_hold_the_page_range_that_print_submit_prints() {
    let mut app = SheetApp::new(five_pages(), Services::default());
    app.printing.printers.push(Printer::new("Queue").is_default(true));
    let jobs = Rc::new(RefCell::new(Vec::new()));
    let observed = jobs.clone();
    app.services.print_native = Some(Box::new(move |bytes, _, _| {
        observed.borrow_mut().push(bytes);
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(Ok("queued".into())).unwrap();
        receiver
    }));
    let unknown = app.run("ui.printSettings", json!({"pages": 2})).unwrap_err();
    assert!(unknown.contains("from, to"), "the error lists the settings it takes: {unknown}");
    let set = app.run("ui.printSettings", json!({"printer": "Queue", "from": 2, "to": 3})).unwrap();
    assert_eq!((&set["from"], &set["to"]), (&json!(2), &json!(3)));
    assert_eq!(app.run("ui.printSettings", json!({})).unwrap()["from"], 2, "the range stays until changed");
    let submit = |app: &mut SheetApp, params: serde_json::Value| {
        app.run("ui.printSubmit", params).unwrap();
        app.printing.poll(&egui::Context::default());
        app.poll_printing(&egui::Context::default());
        footers(&jobs.borrow_mut().pop().unwrap())
    };
    assert_eq!(submit(&mut app, json!({})), ["Page 2 of 5", "Page 3 of 5"]);
    // A call that names a range prints it instead: `from` alone runs to the last page.
    assert_eq!(submit(&mut app, json!({"from": 4})), ["Page 4 of 5", "Page 5 of 5"]);
    assert_eq!(submit(&mut app, json!({"from": null})).len(), 5, "an explicit null prints every page");
    // `null` clears one bound, then the other.
    let set = app.run("ui.printSettings", json!({"to": null})).unwrap();
    assert_eq!((&set["from"], &set["to"]), (&json!(2), &json!(null)));
    assert_eq!(submit(&mut app, json!({})), ["Page 2 of 5", "Page 3 of 5", "Page 4 of 5", "Page 5 of 5"]);
    app.run("ui.printSettings", json!({"from": null})).unwrap();
    assert_eq!(app.print_pages, gridcraft_ui_egui::printing::PageRange::default());
    assert_eq!(submit(&mut app, json!({})).len(), 5);
    // A range after the last page is refused when printing, with nothing sent to the printer.
    app.run("ui.printSettings", json!({"from": 6})).unwrap();
    let e = app.run("ui.printSubmit", json!({})).unwrap_err();
    assert!(e.contains("nothing to print"), "{e}");
    assert!(jobs.borrow().is_empty());
}

#[test]
/// Each window keeps its own page range: a range set in one window's Print view doesn't print
/// from another window, and comes back when its window is active again.
fn each_window_keeps_its_own_page_range() {
    use gridcraft_ui_egui::printing::PageRange;
    let mut app = SheetApp::new(five_pages(), Services::default());
    // The first frame makes the window's interface state its own.
    app.follow_active_window();
    let first = app.session.active_window().unwrap();
    app.run("ui.printSettings", json!({"from": 4})).unwrap();
    app.run("view.newWindow", json!({})).unwrap();
    let second = app.session.active_window().unwrap();
    assert_ne!(first, second);
    assert_eq!(app.print_pages, PageRange::default(), "a new window prints every page");
    app.run("ui.printSettings", json!({"from": 2, "to": 3})).unwrap();
    app.run("window.activate", json!({"window": first})).unwrap();
    assert_eq!(app.print_pages, PageRange { from: Some(4), to: None });
    assert_eq!(app.run("ui.printSettings", json!({})).unwrap()["from"], 4);
    app.run("window.activate", json!({"window": second})).unwrap();
    assert_eq!(app.print_pages, PageRange { from: Some(2), to: Some(3) });
}

#[test]
/// `ui.printSettings` and `ui.printSubmit` sent to another window through the control channel
/// read, change and print that window's page range, and leave the active window's alone.
fn print_calls_for_another_window_use_its_page_range() {
    use gridcraft_ui_egui::control::{Outcome, handle};
    use gridcraft_ui_egui::printing::PageRange;
    let mut app = SheetApp::new(five_pages(), Services::default());
    app.printing.printers.push(Printer::new("Queue").is_default(true));
    let jobs = Rc::new(RefCell::new(Vec::new()));
    let observed = jobs.clone();
    app.services.print_native = Some(Box::new(move |bytes, _, _| {
        observed.borrow_mut().push(bytes);
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(Ok("queued".into())).unwrap();
        receiver
    }));
    app.follow_active_window();
    let first = app.session.active_window().unwrap();
    app.run("ui.printSettings", json!({"printer": "Queue", "from": 4})).unwrap();
    app.run("view.newWindow", json!({})).unwrap();
    let second = app.session.active_window().unwrap();
    let ctx = egui::Context::default();
    let call = |app: &mut SheetApp, command: &str, params: serde_json::Value| match handle(
        app,
        &ctx,
        "engine.execute",
        &json!({"command": command, "params": params, "window": first}),
    ) {
        Outcome::Done(v) => v,
        Outcome::Screenshot { .. } => panic!("{command} took a screenshot"),
    };
    let read = call(&mut app, "ui.printSettings", json!({}));
    assert_eq!(read["result"]["from"], 4, "{read}");
    let set = call(&mut app, "ui.printSettings", json!({"to": 4}));
    assert_eq!((&set["result"]["from"], &set["result"]["to"]), (&json!(4), &json!(4)), "{set}");
    assert_eq!(app.session.active_window(), Some(second), "the active window stays active");
    assert_eq!(app.print_pages, PageRange::default(), "the active window's range is untouched");
    let printed = call(&mut app, "ui.printSubmit", json!({}));
    assert_eq!(printed["ok"], true, "{printed}");
    app.printing.poll(&ctx);
    app.poll_printing(&ctx);
    assert_eq!(footers(&jobs.borrow_mut().pop().unwrap()), ["Page 4 of 5"]);
    app.run("window.activate", json!({"window": first})).unwrap();
    assert_eq!(app.print_pages, PageRange { from: Some(4), to: Some(4) });
}

#[test]
/// File › Print's Pages … to … fields set the page range, the preview shows the pages that will
/// print under their own numbers, and the fields follow `ui.printSettings`. In German too.
fn the_print_views_page_fields_set_the_range_and_the_preview_follows() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::{NodeT, Queryable};
    let mut app = crate::common::prepare(SheetApp::new(five_pages(), Services::default()));
    app.run("ui.backstage", json!({"page": "print"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 900.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    assert!(h.query_by_label("Page 1 of 5").is_some());
    type_into(&mut h, "Pages", "2");
    type_into(&mut h, "to", "3x");
    let range = h.state().print_pages;
    assert_eq!((range.from, range.to), (Some(2), Some(3)), "digits only");
    assert!(h.query_by_label("Page 2 of 5").is_some(), "the preview starts at the range's first page, under its own number");
    h.get_by_label("▶").click();
    h.run_steps(3);
    assert!(h.query_by_label("Page 3 of 5").is_some());
    assert!(h.get_by_label("▶").accesskit_node().is_disabled(), "page 3 is the last page that prints");
    assert!(h.get_all_by_role_and_label(Role::Button, "Print").all(|b| !b.accesskit_node().is_disabled()));
    // A range changed by automation also returns the preview to the start of the new range.
    h.state_mut().run("ui.printSettings", json!({"from": 1, "to": 2})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_label("Page 1 of 5").is_some());
    // An emptied field has no bound; a range after the last page has nothing to print, and Print is off.
    type_into(&mut h, "to", "");
    assert_eq!(h.state().print_pages.to, None);
    type_into(&mut h, "Pages", "9");
    assert!(h.query_by_label("Nothing to print.").is_some());
    // The square Print button, not the navigation entry of the same name.
    assert!(h.get_all_by_role_and_label(Role::Button, "Print").any(|b| b.accesskit_node().is_disabled()));
    // The fields show what `ui.printSettings` sets once they are left (Tab moves on to "to").
    h.key_press(egui::Key::Tab);
    h.run_steps(2);
    h.state_mut().run("ui.printSettings", json!({"from": 4, "to": null})).unwrap();
    h.run_steps(3);
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Pages").value().as_deref(), Some("4"));
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "to").value().as_deref(), Some(""));
    assert!(h.query_by_label("Page 4 of 5").is_some());
    // German labels.
    h.state_mut().run("app.language.set", json!({"language": "de"})).unwrap();
    h.run_steps(3);
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Seiten").value().as_deref(), Some("4"));
    assert!(h.query_by_role_and_label(Role::TextInput, "bis").is_some());
    assert!(h.query_by_label("Seite 4 von 5").is_some());
}

#[test]
/// Export › Create PDF exports the page range typed under it.
fn create_pdf_exports_the_page_range_under_it() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::Queryable;
    let dir = std::env::temp_dir().join(format!("gridcraft-export-range-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("Range.pdf");
    let path = target.to_string_lossy().into_owned();
    let services = Services { pick_save: Some(Box::new(move |_| Some(path.clone()))), ..Default::default() };
    let mut app = crate::common::prepare(SheetApp::new(five_pages(), services));
    app.run("ui.backstage", json!({"page": "export"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 900.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    type_into(&mut h, "Pages", "4");
    h.get_by_role_and_label(Role::Button, "Create PDF").click();
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    assert_eq!(footers(&std::fs::read(&target).unwrap()), ["Page 4 of 5", "Page 5 of 5"]);
    assert_eq!(h.state().print_pages, gridcraft_ui_egui::printing::PageRange::default(), "File › Print keeps its own range");
    let _ = std::fs::remove_dir_all(&dir);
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
