//! Structural edits (insert and delete of lines, sheet rename and delete) rewrite only the formulas
//! whose tree they change. A formula they leave alone keeps its stored text and its flags.

use std::sync::Arc;

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_engine::{DocState, Session, Trust, io};
use gridcraft_model::{Cell, Formula, Workbook};
use serde_json::{Value as Json, json};

fn run(s: &mut Session, command: &str, params: Json) {
    s.execute(command, params).unwrap();
}

fn workbook() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    run(&mut s, "home.insertSheet", json!({"name": "Other"}));
    run(&mut s, "home.insertSheet", json!({"name": "Spare"}));
    run(&mut s, "sheet.activate", json!({"sheet": "Sheet1"}));
    s
}

fn formula(s: &Session, sheet: &str, cell: &str) -> Arc<Formula> {
    let wb = &s.doc().unwrap().wb;
    wb.sheet(wb.sheet_index(sheet).unwrap()).unwrap().cell(CellRef::parse(cell).unwrap()).unwrap().formula.clone().unwrap()
}

/// Stores a formula with this exact text and no cached tree, as a JSON workbook loads it.
fn put_raw(s: &mut Session, cell: &str, text: &str) {
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    let i = wb.sheet_index("Sheet1").unwrap();
    let f = Formula { text: text.to_string(), expr: None, array: None, dynamic: false };
    wb.sheet_mut(i).unwrap().cells.set(CellRef::parse(cell).unwrap(), Cell::formula(f));
}

#[test]
fn an_edit_that_leaves_a_formula_alone_keeps_its_stored_text() {
    // The rewrite compares trees, not printed text, so a stored non-canonical text is not
    // re-printed by an edit that does not change the formula. An edit that changes it prints it.
    let mut s = workbook();
    put_raw(&mut s, "C1", "sum(a1,  Other!b2)");
    run(&mut s, "home.insertRows", json!({"rows": "5:5"}));
    run(&mut s, "home.insertColumns", json!({"cols": "F:F"}));
    run(&mut s, "sheet.rename", json!({"sheet": "Spare", "name": "Spare2"}));
    run(&mut s, "home.deleteSheet", json!({"sheet": "Spare2"}));
    assert_eq!(formula(&s, "Sheet1", "C1").text, "sum(a1,  Other!b2)");

    run(&mut s, "home.insertRows", json!({"rows": "1:1"}));
    assert_eq!(formula(&s, "Sheet1", "C2").text, "SUM(A2,Other!B2)");
}

#[test]
fn renaming_a_referenced_sheet_rewrites_the_formula() {
    let mut s = workbook();
    put_raw(&mut s, "C1", "sum(a1,  Other!b2)");
    run(&mut s, "sheet.rename", json!({"sheet": "Other", "name": "Data"}));
    assert_eq!(formula(&s, "Sheet1", "C1").text, "SUM(A1,Data!B2)");
    run(&mut s, "home.deleteSheet", json!({"sheet": "Data"}));
    assert_eq!(formula(&s, "Sheet1", "C1").text, "SUM(A1,#REF!)");
}

#[test]
fn inserting_rows_above_a_legacy_array_moves_its_range_when_the_formula_is_unchanged() {
    let mut s = workbook();
    run(&mut s, "range.setValues", json!({"range": "B1", "values": [[1], [2]]}));
    run(&mut s, "selection.set", json!({"range": "C5:C6"}));
    run(&mut s, "cell.set", json!({"cell": "C5", "input": "=B1:B2*2", "array": true}));
    assert_eq!(formula(&s, "Sheet1", "C5").array, Some(RangeRef::parse("C5:C6").unwrap()));
    run(&mut s, "home.insertRows", json!({"rows": "3:3"}));
    let f = formula(&s, "Sheet1", "C6");
    assert_eq!(f.text, "B1:B2*2");
    assert_eq!(f.array, Some(RangeRef::parse("C6:C7").unwrap()));
}

#[test]
fn deleting_an_unrelated_sheet_keeps_legacy_arrays() {
    let mut s = workbook();
    run(&mut s, "range.setValues", json!({"range": "B1", "values": [[1], [2]]}));
    run(&mut s, "selection.set", json!({"range": "C1:C2"}));
    run(&mut s, "cell.set", json!({"cell": "C1", "input": "=B1:B2*2", "array": true}));
    run(&mut s, "home.deleteSheet", json!({"sheet": "Spare"}));
    assert_eq!(formula(&s, "Sheet1", "C1").array, Some(RangeRef::parse("C1:C2").unwrap()));
}

fn open_query_workbook() -> Session {
    let bytes = include_bytes!("../../../xlsx/src/tests/passthrough_tests/power_query/loaded_to_sheet.xlsx");
    let (wb, _) = io::open_bytes("query.xlsx", bytes).unwrap();
    let mut s = Session::new();
    s.add_document(DocState::new(wb, None, "query.xlsx".into(), Trust::FromFile));
    s
}

fn reopen_query_workbook(s: &Session) -> Workbook {
    let bytes = io::save_bytes(&s.doc().unwrap().wb, "query.xlsx").unwrap();
    io::open_bytes("query.xlsx", &bytes).unwrap().0
}

#[test]
fn shifted_query_ranges_follow_a_resize_that_moves_the_left_edge() {
    for (range, expected) in [("C1:C3", "Sheet1!$C$1:$C$3"), ("A1:C3", "Sheet1!$A$1:$C$3")] {
        let mut s = open_query_workbook();
        run(&mut s, "home.insertColumns", json!({"range": "A:A"}));
        run(&mut s, "table.resize", json!({"table": "Loaded", "range": range}));
        let saved = reopen_query_workbook(&s);
        let table = &saved.sheets[0].tables[0];
        assert_eq!(table.range, RangeRef::parse(range).unwrap());
        assert!(table.query_table.is_some());
        let name = saved.names.iter().find(|n| n.name == "ExternalData_1").unwrap();
        assert!(name.hidden);
        assert_eq!(name.scope, Some(0));
        assert_eq!(name.formula, expected);
    }
}

#[test]
fn shifted_query_ranges_disappear_when_their_table_is_removed_or_replaced() {
    for replace in [false, true] {
        let mut s = open_query_workbook();
        run(&mut s, "home.insertRows", json!({"range": "1:1"}));
        run(&mut s, "table.convertToRange", json!({"table": "Loaded"}));
        if replace {
            run(&mut s, "insert.table", json!({"range": "A2:B4", "name": "Loaded", "header": true}));
        }
        let saved = reopen_query_workbook(&s);
        assert_eq!(saved.sheets[0].tables.len(), usize::from(replace));
        if replace {
            assert!(saved.sheets[0].tables[0].query_table.is_none());
        }
        assert!(saved.names.iter().all(|n| n.name != "ExternalData_1"));
    }
}

#[test]
fn deleting_query_table_rows_or_columns_does_not_save_a_broken_output_name() {
    for (command, range) in [("home.deleteRows", "1:3"), ("home.deleteColumns", "A:B")] {
        let mut s = open_query_workbook();
        run(&mut s, command, json!({"range": range}));
        let saved = reopen_query_workbook(&s);
        assert!(saved.sheets[0].tables.is_empty());
        assert!(saved.names.iter().all(|n| n.name != "ExternalData_1"), "{command}");
    }
}
