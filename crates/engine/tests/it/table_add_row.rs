//! `table.addRow`, what Tab in a table's last cell does (#5085): one row at the end of the
//! table's data, above a total row, with cells under the table moved down when the row below
//! isn't free.

use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, RangeRef};
use serde_json::{Value, json};

/// Table1 on A1:C3: Item, Qty and a calculated Total column (`=B2*2` filled down), Qty in bold.
fn session() -> Session {
    session_with(|_| {})
}

/// [`session`], with `around` run before the table is made: data typed right below a table would
/// join it.
fn session_with(around: impl FnOnce(&mut Session)) -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Item", "Qty", "Total"], ["a", 2], ["b", 3]]})).unwrap();
    s.execute("cell.set", json!({"cell": "C2", "input": "=B2*2"})).unwrap();
    s.execute("cell.set", json!({"cell": "C3", "input": "=B3*2"})).unwrap();
    s.execute("home.formatCells", json!({"range": "B2:B3", "style": {"font": {"bold": true}}})).unwrap();
    around(&mut s);
    s.execute("insert.table", json!({"range": "A1:C3", "header": true})).unwrap();
    s
}

fn table_range(s: &Session) -> RangeRef {
    s.doc().unwrap().wb.active().unwrap().tables[0].range
}

fn get(s: &mut Session, a: &str) -> Value {
    s.execute("cell.get", json!({"cell": a})).unwrap()
}

fn bold(s: &Session, a: &str) -> bool {
    let wb = &s.doc().unwrap().wb;
    wb.styles.get(wb.active().unwrap().style_id(CellRef::parse(a).unwrap())).font.bold
}

#[test]
fn a_row_is_added_below_the_data_with_the_columns_formulas_and_formats() {
    let mut s = session();
    let before = table_range(&s);
    let out = s.execute("table.addRow", json!({"table": "Table1"})).unwrap();
    assert_eq!(out["range"], "A4:C4");
    let after = table_range(&s);
    assert_eq!((after.start, after.end.row), (before.start, before.end.row + 1), "the table takes in the next row");
    assert_eq!(get(&mut s, "C4")["formula"], "=B4*2", "the calculated column fills the new row");
    assert!(bold(&s, "B4"), "the new row takes the format of the row above");
    assert!(get(&mut s, "A4")["value"].is_null(), "the new row's own cells stay empty");

    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(table_range(&s), before, "one Undo removes the added row");
    assert!(get(&mut s, "C4")["formula"].is_null());
}

#[test]
fn the_active_cells_table_is_used_when_none_is_named() {
    let mut s = session();
    s.execute("selection.set", json!({"cell": "C3"})).unwrap();
    s.execute("table.addRow", json!({})).unwrap();
    assert_eq!(table_range(&s).end.row, 3);
    s.execute("selection.set", json!({"cell": "E1"})).unwrap();
    assert!(s.execute("table.addRow", json!({})).is_err(), "outside a table there's no table to add to");
}

#[test]
fn with_a_total_row_the_new_row_goes_above_it() {
    let mut s = session();
    s.execute("table.totalRow", json!({"on": true, "table": "Table1"})).unwrap();
    let before = table_range(&s);
    // The default total is a sum under the last column, the calculated Total.
    let total_before = get(&mut s, &CellRef::new(before.end.row, 2).a1());
    s.execute("table.addRow", json!({"table": "Table1"})).unwrap();
    let t = s.doc().unwrap().wb.active().unwrap().tables[0].clone();
    assert!(t.totals_row);
    assert_eq!(t.range.end.row, before.end.row + 1, "the total row moves down one row");
    let new_row = before.end.row;
    assert_eq!(get(&mut s, &CellRef::new(new_row, 2).a1())["formula"], "=B4*2", "the new row sits between the data and the totals");
    let total = CellRef::new(t.range.end.row, 2).a1();
    assert_eq!(get(&mut s, &total)["formula"], total_before["formula"], "the total row keeps its formula");
    s.execute("cell.set", json!({"cell": CellRef::new(new_row, 1).a1(), "input": "10"})).unwrap();
    assert_ne!(get(&mut s, &total)["value"], total_before["value"], "the totals cover the new row");
}

#[test]
fn cells_under_the_table_move_down_only_in_its_columns() {
    let mut s = session_with(|s| {
        s.execute("range.setValues", json!({"range": "A4", "values": [["under"]]})).unwrap();
        s.execute("range.setValues", json!({"range": "E4", "values": [["beside"]]})).unwrap();
        s.execute("cell.set", json!({"cell": "G1", "input": "=A4"})).unwrap();
    });
    s.execute("table.addRow", json!({"table": "Table1"})).unwrap();
    assert_eq!(table_range(&s), RangeRef::parse("A1:C4").unwrap());
    assert!(get(&mut s, "A4")["value"].is_null(), "the new row starts empty");
    assert_eq!(get(&mut s, "A5")["value"], "under", "the cell under the table moved down");
    assert_eq!(get(&mut s, "E4")["value"], "beside", "a cell beside the table stays put");
    assert_eq!(get(&mut s, "G1")["formula"], "=A5", "references follow the moved cell");
}

#[test]
fn a_wider_table_below_refuses_the_new_row() {
    let mut s = session_with(|s| {
        s.execute("range.setValues", json!({"range": "A4", "values": [["X", "Y", "Z", "W"], [1, 2, 3, 4]]})).unwrap();
        s.execute("insert.table", json!({"range": "A4:D5", "header": true, "name": "Lower"})).unwrap();
    });
    let before = s.doc().unwrap().wb.active().unwrap().tables.clone();
    assert!(s.execute("table.addRow", json!({"table": "Table1"})).is_err(), "it would shift part of the table below");
    assert_eq!(s.doc().unwrap().wb.active().unwrap().tables, before, "nothing changes");
}

#[test]
fn a_protected_sheet_refuses_the_new_row() {
    // Plain values: the new row would change no cell, only the table's range.
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Item", "Qty"], ["a", 2]]})).unwrap();
    s.execute("insert.table", json!({"range": "A1:B2", "header": true})).unwrap();
    s.execute("review.protectSheet", json!({})).unwrap();
    let before = table_range(&s);
    assert!(s.execute("table.addRow", json!({"table": "Table1"})).is_err());
    assert_eq!(table_range(&s), before);
}
