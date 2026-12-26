//! Each sheet keeps its own selection while sheets are inserted, moved, copied or deleted: going
//! back to a sheet shows the cells that were selected on it when it was left.

use gridcraft_engine::Session;
use serde_json::json;

/// Sheets Sheet1, Two and Three with B2:C3, D4 and E5:F6 selected, Three shown.
fn three_sheets() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "Two"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Three"})).unwrap();
    for range in ["Sheet1!B2:C3", "Two!D4", "Three!E5:F6"] {
        s.execute("selection.set", json!({"range": range})).unwrap();
    }
    s
}

fn shown(s: &Session) -> String {
    s.doc().unwrap().selection.a1()
}

/// The selection each sheet comes back with, showing them in this order.
fn selections(s: &mut Session, sheets: &[&str]) -> Vec<String> {
    sheets
        .iter()
        .map(|sheet| {
            s.execute("sheet.activate", json!({"sheet": sheet})).unwrap();
            shown(s)
        })
        .collect()
}

#[test]
fn inserting_a_sheet_keeps_each_sheets_selection() {
    let mut s = three_sheets();
    s.execute("home.insertSheet", json!({"name": "New", "before": 1})).unwrap();
    assert_eq!(selections(&mut s, &["Sheet1", "Two", "Three", "New"]), ["B2:C3", "D4", "E5:F6", "A1"]);
}

#[test]
fn undoing_an_inserted_sheet_keeps_each_sheets_selection() {
    let mut s = three_sheets();
    s.execute("home.insertSheet", json!({"name": "New", "before": 0})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(selections(&mut s, &["Sheet1", "Two", "Three"]), ["B2:C3", "D4", "E5:F6"]);
}

#[test]
fn moving_a_sheet_keeps_each_sheets_selection() {
    let mut s = three_sheets();
    s.execute("sheet.move", json!({"sheet": "Sheet1", "to": 2})).unwrap();
    // The moved sheet is shown, with its own selection.
    assert_eq!(shown(&s), "B2:C3");
    assert_eq!(selections(&mut s, &["Two", "Three", "Sheet1"]), ["D4", "E5:F6", "B2:C3"]);
}

#[test]
fn a_copied_sheet_starts_with_its_sources_selection() {
    let mut s = three_sheets();
    s.execute("sheet.move", json!({"sheet": "Sheet1", "to": 1, "copy": true})).unwrap();
    assert_eq!(shown(&s), "B2:C3");
    assert_eq!(selections(&mut s, &["Sheet1", "Two", "Three", "Sheet1 (2)"]), ["B2:C3", "D4", "E5:F6", "B2:C3"]);
}

#[test]
fn deleting_a_sheet_keeps_the_other_sheets_selections() {
    let mut s = three_sheets();
    s.execute("home.deleteSheet", json!({"sheet": "Sheet1"})).unwrap();
    // The sheet shown stays as it was.
    assert_eq!(shown(&s), "E5:F6");
    // Deleting the sheet shown shows its neighbour with that sheet's own selection.
    s.execute("home.deleteSheet", json!({"sheet": "Three"})).unwrap();
    assert_eq!(shown(&s), "D4");
}

#[test]
fn a_pivot_table_on_a_new_sheet_keeps_the_source_sheets_selection() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]})).unwrap();
    s.execute("selection.set", json!({"range": "D5:E6"})).unwrap();
    s.execute("insert.pivotTable", json!({"source": "A1:B3", "rows": ["Region"], "values": ["Sales"]})).unwrap();
    assert_eq!(selections(&mut s, &["Sheet1"]), ["D5:E6"]);
}
