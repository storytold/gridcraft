//! Leaving manual calculation: what waited in manual mode is calculated, and table headers
//! keep what they hold.

use gridcraft_core::{CellRef, Value};
use serde_json::json;

use super::{s, v};
use crate::Session;

#[test]
fn leaving_manual_mode_calculates_what_waited() {
    // In manual mode an edited cell's dependents wait for the next calculation. Leaving manual
    // mode calculates them, for Automatic and for Automatic except tables alike: an edit elsewhere
    // afterwards doesn't reach them.
    for mode in ["automatic", "automaticExceptTables"] {
        let mut s = s();
        s.execute("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
        s.execute("cell.set", json!({"cell": "B1", "input": "=A1+1"})).unwrap();
        s.execute("formulas.calculationOptions", json!({"mode": "manual"})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": "5"})).unwrap();
        assert_eq!(v(&s, "B1"), Value::Number(2.0), "{mode}: B1 waits in manual mode");
        s.execute("formulas.calculationOptions", json!({"mode": mode})).unwrap();
        assert_eq!(v(&s, "B1"), Value::Number(6.0), "{mode}: leaving manual mode calculates B1");
        s.execute("cell.set", json!({"cell": "C1", "input": "1"})).unwrap();
        assert_eq!(v(&s, "B1"), Value::Number(6.0), "{mode}: after an unrelated edit");
    }
}

#[test]
fn leaving_manual_mode_for_automatic_except_tables_leaves_table_headers_alone() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Price", "Qty"], [10, 1], [20, 2]]})).unwrap();
    s.execute("insert.table", json!({"range": "A1:B3", "header": true})).unwrap();
    s.execute("cell.set", json!({"cell": "D1", "input": "=SUM(Table1[Price])"})).unwrap();
    let header = |s: &Session| s.doc().unwrap().wb.sheets[0].tables[0].columns[0].name.clone();
    let formula =
        |s: &Session| s.doc().unwrap().wb.sheets[0].cell(CellRef::parse("D1").unwrap()).and_then(|c| c.formula.clone()).unwrap().text.clone();
    assert_eq!(v(&s, "A1"), Value::Text("Price".into()));
    assert_eq!(header(&s), "Price");
    assert_eq!(v(&s, "D1"), Value::Number(30.0));
    // An imported header cell can hold a number while the column keeps its stored name: only a
    // structural edit would turn the column name into the cell's text.
    let d = s.doc_mut().unwrap();
    std::sync::Arc::make_mut(&mut d.wb).sheet_mut(0).unwrap().set_value(CellRef::new(0, 0), Value::Number(123.0));
    s.execute("formulas.calculationOptions", json!({"mode": "manual"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "15"})).unwrap();
    assert_eq!(v(&s, "D1"), Value::Number(30.0), "D1 waits in manual mode");
    assert_eq!(v(&s, "A1"), Value::Number(123.0), "the header cell before leaving manual mode");
    s.execute("formulas.calculationOptions", json!({"mode": "automaticExceptTables"})).unwrap();
    assert_eq!(v(&s, "A1"), Value::Number(123.0), "the header cell keeps its number");
    assert_eq!(header(&s), "Price", "the column keeps its name");
    assert_eq!(formula(&s), "SUM(Table1[Price])", "the formula still names the column");
    assert_eq!(v(&s, "D1"), Value::Number(35.0), "leaving manual mode calculates D1");
}
