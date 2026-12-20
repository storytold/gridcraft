//! FILTERXML in a workbook: a column result spills, and a formula that wraps it keeps its sum
//! through save and reopen (Excel reads a formula saved without dynamic-array metadata as
//! `@FILTERXML`, which would give the first value only).

use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use serde_json::json;

fn value(s: &Session, a1: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(a1).unwrap())
}

#[test]
fn filterxml_spills_and_a_wrapped_one_sums_after_save_and_reopen() {
    let mut s = Session::new();
    s.new_workbook();
    let xml = "<r><v>7</v><v><w>2</w></v><v>9</v></r>";
    s.execute("cell.set", json!({"cell": "A1", "input": format!("=FILTERXML(\"{xml}\",\"//v\")")})).unwrap();
    s.execute("cell.set", json!({"cell": "C1", "input": "=SUM(FILTERXML(\"<r><v>7</v><v>9</v></r>\",\"//v\"))"})).unwrap();
    // One row is #VALUE!; the rest of the column is kept.
    assert_eq!(value(&s, "A1"), Value::Number(7.0));
    assert_eq!(value(&s, "A2").display(), "#VALUE!");
    assert_eq!(value(&s, "A3"), Value::Number(9.0));
    assert_eq!(value(&s, "C1"), Value::Number(16.0));

    let saved = s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap();
    let mut back = Session::new();
    back.execute("file.open", json!({"name": "x.xlsx", "base64": saved["base64"]})).unwrap();
    // A1 must reopen as a spilling formula: a plain one would leave A2:A3 as stale cached values.
    let a1 = back.doc().unwrap().wb.active().unwrap().cell(CellRef::parse("A1").unwrap()).unwrap().formula.clone().unwrap();
    assert!(a1.dynamic, "FILTERXML in A1 reopened without dynamic-array metadata");
    assert_eq!(value(&back, "A3"), Value::Number(9.0));
    assert_eq!(value(&back, "C1"), Value::Number(16.0));
}
