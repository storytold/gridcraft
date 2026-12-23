//! Original range/function/protection regressions, MIT OR Apache-2.0.
use super::*;
fn ready() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute("vba.saveModule", json!({"name":"Easy62","source":include_str!("../../../../../../validation/v62/Easy62.bas")})).unwrap();
    s
}
fn run(s: &mut Session, name: &str) {
    s.execute("vba.run", json!({"name":format!("Easy62.{name}")})).unwrap();
}
fn check(s: &Session, cells: &[(&str, Value)]) {
    let sh = s.doc().unwrap().wb.active().unwrap();
    for (cell, v) in cells {
        assert_eq!(&sh.value(CellRef::parse(cell).unwrap()), v, "{cell}");
    }
}
fn live_v62_hasformula_checks_all_cells_and_areas_without_dense_column_reads() {
    let mut s = ready();
    run(&mut s, "FormulaFlags");
    check(
        &s,
        &[
            ("D1", Value::Bool(false)),
            ("D2", Value::Bool(true)),
            ("D3", Value::Bool(true)),
            ("D4", Value::Bool(true)),
            ("D5", Value::Bool(false)),
            ("D6", Value::Bool(true)),
            ("D7", Value::Bool(true)),
            ("D8", Value::Bool(true)),
            ("D9", Value::Bool(false)),
        ],
    );
}
fn live_v62_worksheet_functions_use_criteria_arrays_text_and_error_rules() {
    let mut s = ready();
    run(&mut s, "WorksheetFunctions");
    check(
        &s,
        &[
            ("F1", Value::Number(25.0)),
            ("F2", Value::Number(20.0)),
            ("F3", Value::Number(2.0)),
            ("F4", Value::Number(55.0)),
            ("F5", Value::text("12.50")),
            ("F6", Value::Number(32.0)),
            ("F7", Value::Number(531.0)),
            ("F8", Value::Number(1004.0)),
            ("F9", Value::Number(1004.0)),
            ("F10", Value::Number(1004.0)),
            ("F11", Value::Number(1004.0)),
        ],
    );
}
fn live_v62_protection_flags_are_mixed_idempotent_guarded_and_undoable() {
    let mut s = ready();
    let before = s.doc().unwrap().wb.clone();
    run(&mut s, "Protection");
    check(
        &s,
        &[
            ("D1", Value::Bool(false)),
            ("D2", Value::Bool(true)),
            ("D3", Value::Bool(true)),
            ("D4", Value::Bool(true)),
            ("D5", Value::Bool(false)),
            ("D6", Value::Bool(true)),
            ("D7", Value::Bool(true)),
            ("D8", Value::Number(1004.0)),
            ("D9", Value::Number(1004.0)),
            ("D10", Value::Number(1004.0)),
        ],
    );
    let wb = &s.doc().unwrap().wb;
    let sh = wb.active().unwrap();
    assert!(crate::display::formula_hidden(wb, sh, CellRef::parse("A1").unwrap()));
    let a = wb.styles.get(sh.style_id(CellRef::parse("A1").unwrap()));
    assert!(!a.protection.locked && a.protection.hidden);
    let a = wb.styles.get(sh.style_id(CellRef::parse("A2").unwrap()));
    assert!(a.protection.locked && !a.protection.hidden);
    assert!(s.execute("cell.set", json!({"cell":"A2","input":"99"})).is_err());
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::parse("A2").unwrap()), Value::Empty);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(&*s.doc().unwrap().wb, &*before);
}
fn live_v62_sln_syd_and_named_arguments_execute_with_double_results() {
    let mut s = ready();
    run(&mut s, "Depreciation");
    check(
        &s,
        &[
            ("F1", Value::Number(2000.0)),
            ("F4", Value::Number(2000.0)),
            ("F5", Value::text("Double")),
            ("F6", Value::Number(5.0)),
            ("F7", Value::Number(5.0)),
        ],
    );
    let sh = s.doc().unwrap().wb.active().unwrap();
    for (cell, want) in [("F2", 10000.0 / 3.0), ("F3", 10000.0 / 15.0)] {
        assert!((sh.value(CellRef::parse(cell).unwrap()).as_f64().unwrap() - want).abs() < 1e-9);
    }
}
#[test]
fn hasformula_v62_uses_formula_metadata_and_handles_sparse_whole_sheet() {
    let mut s = session();
    let wb = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    let sh = wb.sheet_mut(0).unwrap();
    sh.cells.set(CellRef::new(0, 0), gridcraft_model::Cell::value(Value::text("=literal")));
    sh.cells.set(CellRef::new(1, 0), gridcraft_model::Cell::formula(gridcraft_model::Formula::new("=1/0")));
    for (address, want) in [("A1", json!(false)), ("A2", json!(true)), ("A1:A2", Json::Null), ("B:B", json!(false)), ("A1:XFD1048576", Json::Null)] {
        let got = action(&mut s, &json!({"op":"load","path":path(address),"props":["hasFormula"]})).unwrap();
        assert_eq!(got["hasFormula"], want, "{address}");
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v62_hasformula_checks_all_cells_and_areas_without_dense_column_reads => [],
        live_v62_worksheet_functions_use_criteria_arrays_text_and_error_rules => [],
        live_v62_protection_flags_are_mixed_idempotent_guarded_and_undoable => [],
        live_v62_sln_syd_and_named_arguments_execute_with_double_results => [],
    );
}
