//! The native file chooser hands a selected workbook to the import dialog.
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::control::{Outcome, handle};
use serde_json::json;

#[test]
fn synced_picker_imports_the_selected_sheet_and_leaves_the_original_in_place() {
    let mut h = crate::support::blank_harness(6);
    let app = h.state_mut();
    app.run("cell.set", json!({"cell":"A1","input":"Keep"})).unwrap();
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
    // Queries & Connections opens the task pane and lists the saved query.
    h.state_mut().run_or_alert("data.queriesConnections", json!({}));
    assert_eq!(h.state().grid.pane.as_deref(), Some("queries"));
    h.run_steps(2);
    // Refresh All (empty params) refreshes the saved query and reports back.
    h.state_mut().run_or_alert("data.refreshAll", json!({}));
    h.run_steps(2);
    let refreshed = matches!(&h.state().message, Some((_, text)) if text.contains("Refreshed 1 query"));
    assert!(refreshed, "{:?}", h.state().message);
    // Transform Data reopens the Navigator on the saved query.
    let query = listed["queries"][0].clone();
    h.state_mut().edit_data_query(&query);
    let d = h.state().dialog.as_ref().unwrap();
    assert_eq!(d.name, "workbookSource");
    assert_eq!(d.values.get("refreshQuery").and_then(serde_json::Value::as_str), Some(query["name"].as_str().unwrap()));
    std::fs::remove_file(path).unwrap();
}
