//! Original language/host regressions, MIT OR Apache-2.0. No external fixtures.
use super::*;
fn ready() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute("vba.saveModule", json!({"name":"Language63","source":include_str!("../../../../../../validation/v63/Language63.bas")})).unwrap();
    s
}
fn run(s: &mut Session, name: &str) {
    s.execute("vba.run", json!({"name":format!("Language63.{name}")})).unwrap();
}
fn check(s: &Session, cells: &[(&str, Value)]) {
    let sh = s.doc().unwrap().wb.active().unwrap();
    for (c, v) in cells {
        assert_eq!(&sh.value(CellRef::parse(c).unwrap()), v, "{c}");
    }
}
fn live_v63_date_literals_constants_and_defaults_keep_date_identity() {
    let mut s = ready();
    run(&mut s, "Dates");
    check(
        &s,
        &[
            ("D1", Value::text("Date")),
            ("D2", Value::Number(7.0)),
            ("D3", Value::Bool(true)),
            ("D4", Value::Number(20.0)),
            ("D5", Value::Number(2029.0)),
            ("D6", Value::Number(1930.0)),
            ("D7", Value::Number(-1.25)),
            ("D8", Value::text("Double")),
            ("D9", Value::Number(23.0)),
            ("D10", Value::Number(2.0)),
        ],
    );
}
fn live_v63_utf16_and_odd_bstr_bytes_survive_separate_macro_checkpoints() {
    let mut s = ready();
    run(&mut s, "UnicodePrepare");
    run(&mut s, "ReadBack");
    check(
        &s,
        &[
            ("F1", Value::Number(4.0)),
            ("F2", Value::Number(3.0)),
            ("F3", Value::text("B")),
            ("F4", Value::Number(4.0)),
            ("F5", Value::Number(-10179.0)),
            ("F6", Value::Bool(true)),
            ("F7", Value::Number(-1.0)),
            ("F8", Value::Number(-1.0)),
            ("F9", Value::Number(-10179.0)),
            ("F10", Value::Number(1.0)),
            ("F11", Value::Number(3.0)),
            ("F12", Value::Number(255.0)),
        ],
    );
}
fn live_v63_byte_intrinsics_qbcolor_named_arguments_and_errors() {
    let mut s = ready();
    run(&mut s, "BytesAndColor");
    check(
        &s,
        &[
            ("H1", Value::Number(3.0)),
            ("H2", Value::Number(0.0)),
            ("H3", Value::Number(65.0)),
            ("H4", Value::Number(2.0)),
            ("H5", Value::Bool(true)),
            ("H6", Value::Bool(true)),
            ("H7", Value::Bool(true)),
            ("H8", Value::Number(3.0)),
            ("H9", Value::Bool(true)),
            ("H10", Value::Number(5.0)),
            ("H11", Value::Number(5.0)),
        ],
    );
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v63_date_literals_constants_and_defaults_keep_date_identity => [],
        live_v63_utf16_and_odd_bstr_bytes_survive_separate_macro_checkpoints => [],
        live_v63_byte_intrinsics_qbcolor_named_arguments_and_errors => [],
    );
}
