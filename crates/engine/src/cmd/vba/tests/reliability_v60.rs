//! Original integration regressions, MIT OR Apache-2.0. No external fixtures.
use super::*;
fn run(name: &str) -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute("vba.saveModule", json!({"name":"Excel60","source":include_str!("../../../../../../validation/v60/Excel60.bas")})).unwrap();
    s.execute("vba.run", json!({"name":format!("Excel60.{name}")})).unwrap();
    s
}
fn check(s: &Session, cells: &[(&str, Value)]) {
    let sh = s.doc().unwrap().wb.active().unwrap();
    for (address, expected) in cells {
        assert_eq!(&sh.value(CellRef::parse(address).unwrap()), expected, "{address}");
    }
}
fn live_v60_aggregates_propagate_errors_and_keep_count_rules() {
    let s = run("Aggregates");
    check(
        &s,
        &[
            ("D1", Value::Number(1004.0)),
            ("D2", Value::Number(1004.0)),
            ("D3", Value::Number(1004.0)),
            ("D4", Value::Number(1004.0)),
            ("D5", Value::Number(2.0)),
            ("D6", Value::Number(7.0)),
            ("D7", Value::Number(4.0)),
            ("D8", Value::Number(2.0)),
            ("D9", Value::Number(3.0)),
            ("D10", Value::Number(30.0)),
            ("D11", Value::Number(15.0)),
            ("D12", Value::Number(10.0)),
            ("D13", Value::Number(20.0)),
        ],
    );
}
fn live_v60_index_and_lookup_accept_matrix_variants_and_lower_bounds() {
    let s = run("Matrices");
    check(
        &s,
        &[
            ("F1", Value::Number(200.0)),
            ("F2", Value::Number(200.0)),
            ("F3", Value::text("a\";b,c")),
            ("F4", Value::text("first")),
            ("F5", Value::Number(200.0)),
            ("F6", Value::Number(30.0)),
            ("F7", Value::Number(200.0)),
            ("F8", Value::Number(200.0)),
        ],
    );
}
fn live_v60_formula_returns_constants_formulas_blanks_and_keeps_recalculation() {
    let s = run("Formulas");
    check(
        &s,
        &[
            ("F1", Value::text("Double")),
            ("F2", Value::Number(10.0)),
            ("F3", Value::text("Boolean")),
            ("F4", Value::Bool(true)),
            ("F5", Value::text("text")),
            ("F6", Value::text("formula:=A1*2")),
            ("F7", Value::text("String")),
            ("F8", Value::Number(0.0)),
            ("F9", Value::Bool(true)),
            ("F10", Value::Number(10.0)),
            ("F11", Value::Number(20.0)),
            ("F12", Value::Number(60.0)),
            ("F13", Value::text("formula:=A1*2")),
        ],
    );
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v60_aggregates_propagate_errors_and_keep_count_rules => [],
        live_v60_index_and_lookup_accept_matrix_variants_and_lower_bounds => [],
        live_v60_formula_returns_constants_formulas_blanks_and_keeps_recalculation => [],
    );
}
