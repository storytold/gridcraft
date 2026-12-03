//! QA-only native File > Print check using a synthetic workbook and two disposable file queues.
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable as _};
use gridcraft_engine::Session;
use gridcraft_ui_egui::{Services, SheetApp};
use serde_json::{Value, json};
use std::thread::sleep;
use std::time::{Duration, Instant};

fn until(harness: &mut Harness<'_, SheetApp>, ready: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        harness.run_steps(1);
        let settings = harness.state_mut().run("ui.printSettings", json!({})).unwrap();
        if ready(&settings) {
            return settings;
        }
        assert!(Instant::now() < deadline, "Print did not reach the expected state: {settings}");
        sleep(Duration::from_millis(40));
    }
}

#[test]
fn file_print_switches_windows_stock_and_only_prints_the_visible_worksheet_selection() {
    let Ok(tag) = std::env::var("GRIDCRAFT_WINDOWS_PRINT_TEST") else {
        return;
    };
    assert_eq!(tag.len(), 32);
    assert!(tag.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let mut session = Session::new();
    session.new_workbook();
    let mut app = SheetApp::new(
        session,
        Services {
            printers: Some(super::discover()),
            printer_papers: Some(super::discover_papers()),
            print_native: Some(super::submit()),
            ..Default::default()
        },
    );
    for (cell, text) in [("A1", "AUTUMN LANTERN"), ("D4", "WINTER ANCHOR"), ("H20", "EXCLUDED ORCHARD")] {
        app.run("cell.set", json!({"cell": cell, "input": text})).unwrap();
    }
    // Keep each marker inside its own cell. A print selection clips text at its range boundary.
    for column in ["A:A", "D:D", "H:H"] {
        app.run("home.columnWidth", json!({"cols":column,"width":200})).unwrap();
    }
    app.run("pageLayout.pageSetup", json!({"paper":"Letter","printArea":"F10:H20"})).unwrap();
    app.run("ui.backstage", json!({"page":"print"})).unwrap();
    app.run("ui.printSettings", json!({"refresh":true})).unwrap();

    let mut harness = Harness::builder().with_size(egui::vec2(1280.0, 960.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    harness.run_steps(4);
    assert!(harness.query_by_label("Sheet1 · F10:H20").is_some());
    harness.query_by_label("Print What").or_else(|| harness.query_by_label("Print Active Sheets")).expect("print scope dropdown").click();
    harness.run_steps(3);
    harness.get_by_label("Print Selection").click();
    harness.run_steps(4);

    for (case, width, height, range) in [("a4", 595.28, 841.89, "A1:B2"), ("legal", 612.0, 1008.0, "D4:E5")] {
        let queue = format!("GridCraft QA {tag} {case}");
        until(&mut harness, |settings| settings["printers"].as_array().unwrap().iter().any(|printer| printer["name"] == queue));
        let reset = harness.state_mut().run("ui.printSettings", json!({"printer":queue})).unwrap();
        assert!(reset["paper"].is_null(), "switching queues resets the previous paper: {reset}");
        let catalog = until(&mut harness, |settings| settings["papersLoading"] == false && !settings["papers"].as_array().unwrap().is_empty());
        let paper = catalog["papers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|paper| (paper["width"].as_f64().unwrap() - width).abs() < 1.0 && (paper["height"].as_f64().unwrap() - height).abs() < 1.0)
            .expect("the private queue must advertise the stock in real PrintCapabilities");
        let picked = harness.state_mut().run("ui.printSettings", json!({"paper":paper["id"]})).unwrap();
        assert_eq!(picked["paper"], paper["id"]);
        harness.state_mut().run("selection.set", json!({"range":range})).unwrap();
        harness.run_steps(4);
        assert!(harness.query_by_label(format!("Sheet1 · {range}").as_str()).is_some());
        assert!(harness.query_by_label("Sheet1 · F10:H20").is_none());
        harness.get_all_by_role_and_label(Role::Button, "Print").last().expect("File > Print button").click();
        let result = until(&mut harness, |settings| matches!(settings["status"].as_str(), Some("submitted" | "failed" | "workerStopped")));
        assert_eq!(result["status"], "submitted", "{case}: {result}");
        assert_eq!(result["detail"], "spooled 1 sheet(s)", "{case}: {result}");
        println!("WINDOWS_GRIDCRAFT_RECEIPT {case} {paper} {}", result["detail"].as_str().unwrap());
    }
    let preview = harness.state_mut().run("file.printPreview", json!({})).unwrap();
    assert_eq!(preview["pageList"][0]["height"], 792.0, "the print overrides left the workbook's saved Letter stock intact");
}
