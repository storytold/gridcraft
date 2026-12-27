//! The native file chooser hands a selected workbook to the import dialog.
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::control::{Outcome, handle};
use serde_json::json;

/// Clicks a button of the prompt that lists the files a workbook's queries read.
fn answer_sources(h: &mut crate::common::Harness, label: &str) {
    use egui_kittest::kittest::Queryable as _;
    h.run_steps(4);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("querySources"));
    h.get_by_label(&format!(" {label} ")).click();
    h.run_steps(3);
}

#[test]
fn importing_on_a_host_with_only_an_open_picker_cannot_replace_the_current_workbook() {
    use std::{cell::Cell, rc::Rc};
    let mut h = crate::support::blank_harness(6);
    let app = h.state_mut();
    let opened = Rc::new(Cell::new(false));
    let flag = opened.clone();
    app.services.open_async = Some(Box::new(move || flag.set(true)));
    app.open_dialog("open", json!({"getData":true,"sourceKind":"workbook"}));
    assert!(!opened.get());
    assert!(app.message.is_some());
    app.open_dialog("open", json!({}));
    assert!(opened.get());
}

#[test]
fn synced_picker_imports_the_selected_sheet_and_leaves_the_original_in_place() {
    let mut h = crate::support::blank_harness(6);
    let app = h.state_mut();
    app.begin_edit(Some("Keep".into()), false);
    let mut source = gridcraft_engine::Session::new();
    source.new_workbook();
    source.execute("cell.set", json!({"cell":"A1","input":"Other"})).unwrap();
    source.execute("home.insertSheet", json!({"name":"Report"})).unwrap();
    source.execute("range.setValues", json!({"range":"A1","values":[["Qty"],[42]]})).unwrap();
    let path = std::env::temp_dir().join(format!("gridcraft-picker-{}.xlsx", std::process::id()));
    let bytes = gridcraft_engine::io::save_bytes(&source.active().unwrap().wb, "source.xlsx").unwrap();
    use std::io::Write;
    std::fs::File::create_new(&path).unwrap().write_all(&bytes).unwrap();
    let selected = path.clone();
    app.services.pick_synced_file = Some(Box::new(move || Some(selected.display().to_string())));
    app.open_dialog("syncedLibrary", json!({}));
    assert_eq!(app.session.active().unwrap().wb.sheet(0).unwrap().value(CellRef::new(0, 0)), Value::text("Keep"));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    let d = h.state().dialog.as_ref().unwrap();
    let choices = d.values["choices"].as_array().unwrap();
    let index = choices.iter().position(|c| c["sourceSheet"] == "Report").unwrap();
    handle(h.state_mut(), &ctx, "ui.dialog.set", &json!({"field":"choice","value":index}));
    let result = handle(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({}));
    std::fs::remove_file(path).unwrap();
    assert!(matches!(result,Outcome::Done(v) if v["ok"]==true));
    let book = &h.state().session.active().unwrap().wb;
    assert_eq!(book.sheets.len(), 2);
    assert_eq!(book.sheet(0).unwrap().value(CellRef::new(0, 0)), Value::text("Keep"));
    assert_eq!(book.active().unwrap().value(CellRef::new(1, 0)), Value::Number(42.0));
}

#[test]
fn importing_saves_a_query_that_the_queries_pane_can_refresh() {
    let mut h = crate::support::blank_harness(6);
    let app = h.state_mut();
    let mut source = gridcraft_engine::Session::new();
    source.new_workbook();
    source.execute("range.setValues", json!({"range":"A1","values":[["Qty"],[42]]})).unwrap();
    let path = std::env::temp_dir().join(format!("gridcraft-queries-{}.xlsx", std::process::id()));
    let bytes = gridcraft_engine::io::save_bytes(&source.active().unwrap().wb, "source.xlsx").unwrap();
    use std::io::Write;
    std::fs::File::create_new(&path).unwrap().write_all(&bytes).unwrap();
    let selected = path.clone();
    app.services.pick_synced_file = Some(Box::new(move || Some(selected.display().to_string())));
    app.open_dialog("syncedLibrary", json!({}));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    let result = handle(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({}));
    assert!(matches!(result, Outcome::Done(v) if v["ok"] == true));
    let listed = h.state_mut().run("data.queries", json!({})).unwrap();
    assert_eq!(listed["queries"].as_array().map(Vec::len), Some(1), "{listed}");
    // Open the pane and list the saved query.
    h.state_mut().run_or_alert("data.queriesConnections", json!({}));
    assert_eq!(h.state().grid.pane.as_deref(), Some("queries"));
    h.run_steps(2);
    // Refresh All (empty params) refreshes the saved query and reports back.
    h.state_mut().run_or_alert("data.refreshAll", json!({}));
    h.run_steps(2);
    let refreshed = matches!(&h.state().message, Some((_, text)) if text.contains("Refreshed 1 query"));
    assert!(refreshed, "{:?}", h.state().message);
    // Editing reopens the saved query with its original source.
    let query = listed["queries"][0].clone();
    h.state_mut().edit_data_query(&query);
    let d = h.state().dialog.as_ref().unwrap();
    assert_eq!(d.name, "workbookSource");
    assert_eq!(d.values.get("refreshQuery").and_then(serde_json::Value::as_str), Some(query["name"].as_str().unwrap()));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn open_query_pane_follows_import_and_undo() {
    use egui_kittest::kittest::Queryable as _;
    let mut h = crate::support::blank_harness(6);
    h.state_mut().run_or_alert("data.queriesConnections", json!({}));
    h.run_steps(3);
    let name = "Quarterly stock";
    let bytes = gridcraft_engine::io::base64_encode(b"Part,Qty\nPen,3\n");
    let remote = json!({"site":"example.invalid","drive":"stock","item":"quarter"});
    h.state_mut().run("data.getData", json!({"queryName":name,"connectionOnly":true,"format":"csv","remote":remote,"bytes":bytes})).unwrap();
    h.run_steps(3);
    h.get_by_label(name);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    h.run_steps(3);
    assert!(h.query_by_label(name).is_none());
    assert_eq!(h.state().grid.pane.as_deref(), Some("queries"));
}

#[test]
fn workbook_transform_survives_reopen_and_keyboard_refresh() {
    use egui::{Event, Key, Modifiers};
    let dir = std::env::temp_dir().join(format!("gridcraft-reopen-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let source = dir.join("Input.xlsx");
    let output = dir.join("Result.xlsx");
    let write = |qty: i32| {
        let mut s = crate::support::blank_session();
        s.execute("range.setValues", json!({"range":"A1","values":[["Item","Qty"],["Pens",qty]]})).unwrap();
        std::fs::write(&source, gridcraft_engine::io::save_bytes(&s.active().unwrap().wb, "Input.xlsx").unwrap()).unwrap();
    };
    write(2);
    let mut h = crate::support::blank_harness(6);
    let selected = source.clone();
    h.state_mut().services.pick_source = Some(Box::new(move |kind| (kind == "workbook").then(|| selected.display().to_string())));
    h.state_mut().open_dialog("open", json!({"getData":true,"sourceKind":"workbook"}));
    h.run_steps(4);
    let ctx = h.ctx.clone();
    handle(h.state_mut(), &ctx, "ui.dialog.set", &json!({"field":"steps","value":[{"op":"select","columns":["Qty"]}]}));
    let result = handle(h.state_mut(), &ctx, "ui.dialog.confirm", &json!({}));
    assert!(matches!(result,Outcome::Done(v) if v["ok"]==true));
    h.state_mut().run("file.save", json!({"path":output})).unwrap();
    write(9);
    let mut session = gridcraft_engine::Session::new();
    session.execute("file.open", json!({"path":output})).unwrap();
    let mut h = crate::support::harness(session, 6);
    let value = |app: &gridcraft_ui_egui::SheetApp, row| {
        let wb = &app.session.active().unwrap().wb;
        wb.sheet(wb.sheet_index("Input").unwrap()).unwrap().value(CellRef::new(row, 0))
    };
    assert_eq!(value(h.state(), 0), Value::text("Qty"));
    assert_eq!(value(h.state(), 1), Value::Number(2.));
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key {
            key: Key::F5,
            physical_key: Some(Key::F5),
            pressed,
            repeat: false,
            modifiers: Modifiers::CTRL | Modifiers::COMMAND | Modifiers::ALT,
        });
    }
    h.run_steps(3);
    assert_eq!(value(h.state(), 1), Value::Number(2.), "nothing is read before the answer");
    answer_sources(&mut h, "Read files");
    assert_eq!(value(h.state(), 1), Value::Number(9.), "{:?}", h.state().message);
    std::fs::remove_file(source).unwrap();
    std::fs::remove_file(output).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn refresh_all_resizes_a_reopened_pivot_and_skips_stale_dependencies() {
    let mut h = crate::support::blank_harness(6);
    let app = h.state_mut();
    let dir = std::env::temp_dir().join(format!("gridcraft-pivot-refresh-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let base = dir.join("base.csv");
    let other = dir.join("other.csv");
    std::fs::write(&base, "Region,Qty\nEast,3\nWest,6\nEast,4\nWest,2\nEast,5\n").unwrap();
    std::fs::write(&other, "Region,Qty\nSouth,1\n").unwrap();
    let loaded = app.run("data.getData", json!({"path":base,"queryName":"Sales","pivotTable":true})).unwrap();
    let report = loaded["pivot"]["sheet"].as_str().unwrap();
    app.run("data.getData", json!({"path":other,"queryName":"Combined","steps":[{"op":"append","sheet":"Sales"}]})).unwrap();
    app.run("data.getData", json!({"path":other,"queryName":"Independent"})).unwrap();
    let book = gridcraft_engine::io::save_bytes(&app.session.active().unwrap().wb, "test.xlsx").unwrap();
    let output = dir.join("test.xlsx");
    std::fs::write(&output, book).unwrap();
    let mut session = gridcraft_engine::Session::new();
    session.execute("file.open", json!({"path":output})).unwrap();
    let mut reopened = crate::support::harness(session, 6);
    let app = reopened.state_mut();
    let value = |app: &gridcraft_ui_egui::SheetApp, name: &str, row| {
        let wb = &app.session.active().unwrap().wb;
        wb.sheet(wb.sheet_index(name).unwrap()).unwrap().value(CellRef::new(row, 1))
    };
    assert_eq!(value(app, report, 5), Value::Number(20.));
    std::fs::write(&base, "Region,Qty\nEast,3\nWest,6\nEast,4\nWest,2\nEast,5\nNorth,10\n").unwrap();
    app.run_or_alert("data.refreshAll", json!({}));
    answer_sources(&mut reopened, "Read files");
    let app = reopened.state_mut();
    assert_eq!(value(app, report, 6), Value::Number(30.), "{:?}", app.message);
    std::fs::remove_file(&base).unwrap();
    std::fs::write(&other, "Region,Qty\nSouth,99\n").unwrap();
    app.run("cell.set", json!({"cell":"Sales!B2","input":"100"})).unwrap();
    app.run_or_alert("data.refreshAll", json!({}));
    assert_eq!(value(app, report, 6), Value::Number(30.));
    assert_eq!(value(app, "Combined", 1), Value::Number(1.));
    assert_eq!(value(app, "Independent", 1), Value::Number(99.));
    assert!(app.message.as_ref().unwrap().1.contains("Combined"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn refresh_all_does_not_load_a_query_from_a_report_it_has_yet_to_rebuild() {
    let mut h = crate::support::blank_harness(6);
    let app = h.state_mut();
    let path = std::env::temp_dir().join(format!("gridcraft-query-reads-report-{}.csv", std::process::id()));
    std::fs::write(&path, "Region,Qty\nSouth,1\n").unwrap();
    app.run("range.setValues", json!({"range":"A1","values":[["Region","Qty"],["East",3]]})).unwrap();
    let measures = json!([{"name":"Qty","formula":"SUM(Data[Qty])"}]);
    let report = app.run("pivot.modelReport", json!({"source":"A1:B2","rows":["Region"],"linked":true,"measures":measures})).unwrap();
    app.run("data.getData", json!({"path":path,"queryName":"Late","steps":[{"op":"append","sheet":report["sheet"]}]})).unwrap();
    app.run_or_alert("data.refreshAll", json!({}));
    let told = app.message.as_ref().is_some_and(|(_, text)| text.contains("Refreshed 0 queries and 1 pivot report") && text.contains("Late: "));
    assert!(told, "{:?}", app.message);
    std::fs::remove_file(path).unwrap();
}

/// A workbook someone sent names a file on this computer. Refreshing it reads nothing until the
/// user approves that file, and the approval covers no other file.
#[test]
fn a_received_workbook_cannot_choose_files_to_read() {
    use egui_kittest::kittest::Queryable as _;
    let dir = std::env::temp_dir().join(format!("gridcraft-received-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (first, second) = (dir.join("first.csv"), dir.join("second.csv"));
    std::fs::write(&first, "Name\nold\n").unwrap();
    std::fs::write(&second, "Name\nold\n").unwrap();
    let mut sender = crate::support::blank_session();
    sender.execute("data.getData", json!({"path": first, "queryName": "First"})).unwrap();
    let mut h = crate::support::harness(sender, 6);
    std::fs::write(&first, "Name\nprivate\n").unwrap();
    std::fs::write(&second, "Name\nprivate\n").unwrap();
    let value = |h: &crate::common::Harness, name: &str| {
        let wb = &h.state().session.active().unwrap().wb;
        wb.sheet(wb.sheet_index(name).unwrap()).unwrap().value(CellRef::new(1, 0))
    };
    h.state_mut().run_or_alert("data.refreshAll", json!({}));
    h.run_steps(2);
    assert_eq!(h.state().dialog.as_ref().unwrap().values["paths"], json!([first]));
    answer_sources(&mut h, "Cancel");
    assert_eq!(value(&h, "First"), Value::text("old"));
    // The pane's own button asks too.
    h.get_by_label("Refresh").click();
    answer_sources(&mut h, "Cancel");
    assert_eq!(value(&h, "First"), Value::text("old"));
    h.get_by_label("Edit import steps").click();
    answer_sources(&mut h, "Cancel");
    h.get_by_label("Refresh").click();
    answer_sources(&mut h, "Read files");
    assert_eq!(value(&h, "First"), Value::text("private"));
    // Another file is another question; the approved one is not asked about again.
    h.state_mut().message = None;
    h.state_mut().session.execute("data.getData", json!({"path": second, "queryName": "Second"})).unwrap();
    std::fs::write(&second, "Name\nlater\n").unwrap();
    h.state_mut().run_or_alert("data.refreshAll", json!({}));
    h.run_steps(2);
    let asked = h.state().dialog.as_ref().unwrap().values["paths"].clone();
    assert_eq!(asked, json!([second]));
    answer_sources(&mut h, "Cancel");
    assert_eq!(value(&h, "Second"), Value::text("private"));
    std::fs::remove_dir_all(dir).unwrap();
}
