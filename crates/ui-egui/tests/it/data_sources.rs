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
