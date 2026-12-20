//! Generated regressions for regional text in implicit date arguments.

use gridcraft_engine::Session;
use gridcraft_engine::core::{CellError, CellRef, Value};
use serde_json::json;

fn value(s: &Session, cell: &str) -> Value {
    s.doc().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap())
}

/// Keep date text intact while changing its interpreted year/month and dependent formula.
#[test]
fn referenced_italian_dates_recalculate_on_open_and_region_change() {
    let mut source = Session::new();
    source.new_workbook();
    source
        .execute(
            "range.setValues",
            json!({"range":"A1", "values":[
                ["'31/01/2026", "=YEAR(A1)", "=MONTH(A1)", "=DAY(A1)", "=B1&\"-\"&RIGHT(\"00\"&C1,2)"],
                ["'03/02/2026", "=YEAR(A2)", "=MONTH(A2)", "=DAY(A2)", "=B2&\"-\"&RIGHT(\"00\"&C2,2)"]
            ]}),
        )
        .unwrap();
    let saved = source.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap();
    let mut s = Session::new();
    s.set_region("it-IT").unwrap();
    s.execute("file.open", json!({"name":"fictional-regional-parts.xlsx", "base64":saved["base64"]})).unwrap();
    for (cell, expected) in [("B1", 2026.0), ("C1", 1.0), ("D1", 31.0), ("B2", 2026.0), ("C2", 2.0), ("D2", 3.0)] {
        assert_eq!(value(&s, cell), Value::Number(expected), "{cell}");
    }
    assert_eq!(value(&s, "E1"), Value::text("2026-01"));
    assert_eq!(value(&s, "E2"), Value::text("2026-02"));
    assert!(!s.doc().unwrap().is_dirty(), "regional recalculation is not a document edit");
    s.set_region("en-US").unwrap();
    assert_eq!(value(&s, "C2"), Value::Number(3.0));
    assert_eq!(value(&s, "D2"), Value::Number(2.0));
    s.set_region("it-IT").unwrap();
    assert_eq!(value(&s, "C2"), Value::Number(2.0));
    assert_eq!(value(&s, "A1"), Value::text("31/01/2026"));
    assert_eq!(value(&s, "A2"), Value::text("03/02/2026"));
    assert!(!s.doc().unwrap().is_dirty());
}

/// Changing the region recalculates arithmetic on date text while VALUE keeps its current rules.
#[test]
fn regional_date_arithmetic_recalculates_while_value_stays_canonical() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range":"A1", "values":[
            ["'02/01/2026", "=MONTH(A1)", "=VALUE(A1)", "=A1+0", "=MONTH(C1)", "=MONTH(D1)"],
            ["'45000", "=MONTH(A2)", "=VALUE(A2)", "=A2+0", "=MONTH(C2)", "=MONTH(D2)"]
        ]}),
    )
    .unwrap();
    for (region, month, serial) in [("en-US", 2.0, 46054.0), ("it-IT", 1.0, 46024.0), ("en-US", 2.0, 46054.0)] {
        s.set_region(region).unwrap();
        assert_eq!(value(&s, "B1"), Value::Number(month));
        assert_eq!(value(&s, "C1"), Value::Number(46054.0), "{region}");
        assert_eq!(value(&s, "D1"), Value::Number(serial), "{region}");
        assert_eq!(value(&s, "E1"), Value::Number(2.0), "{region}");
        assert_eq!(value(&s, "F1"), Value::Number(month), "{region}");
        for cell in ["B2", "E2", "F2"] {
            assert_eq!(value(&s, cell), Value::Number(3.0), "{region}: {cell}");
        }
        for cell in ["C2", "D2"] {
            assert_eq!(value(&s, cell), Value::Number(45000.0), "{region}: {cell}");
        }
    }
}

/// Keep padded date errors and padded numeric serials intact across an XLSX round trip.
#[test]
fn regional_date_whitespace_errors_survive_save_and_reopen() {
    let mut source = Session::new();
    source.new_workbook();
    source
        .execute(
            "range.setValues",
            json!({"range":"A1", "values":[
                ["'01/02/2026", "=DAY(A1)"],
                ["'   01/02/2026  ", "=DAY(A2)"],
                ["' 45000.5 ", "=HOUR(A3)"]
            ]}),
        )
        .unwrap();
    let saved = source.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap();
    for (region, day) in [("en-US", 2.0), ("it-IT", 1.0)] {
        let mut s = Session::new();
        s.set_region(region).unwrap();
        s.execute("file.open", json!({"name":"fictional-date-whitespace.xlsx", "base64":saved["base64"]})).unwrap();
        assert_eq!(value(&s, "A2"), Value::text("   01/02/2026  "));
        assert_eq!(value(&s, "B1"), Value::Number(day));
        assert_eq!(value(&s, "B2"), Value::Error(CellError::Value));
        assert_eq!(value(&s, "B3"), Value::Number(12.0));
        assert!(!s.doc().unwrap().is_dirty());
    }
}

/// System and explicit regions can share a tag but use different fractional-second separators.
#[test]
fn automatic_region_recalculates_date_arguments_with_system_symbols() {
    use gridcraft_engine::core::region::{EN_US, Region};
    use std::sync::LazyLock;
    static SYSTEM: LazyLock<Region> = LazyLock::new(|| EN_US.with_number_symbols(',', Some('\u{202f}')));

    let mut source = Session::new();
    source.new_workbook();
    source
        .execute(
            "range.setValues",
            json!({"range":"A1", "values":[
                ["'10:30:15,75", "=SECOND(A1)", "=HOUR(\" 45000.5 \")", "=VALUE(\"1,234.5\")"],
                ["'03/02/2026", "=MONTH(A2)", "=MONTH(A2+0)", "=\"1,234.5\"+0"],
                ["' 10:30:15,75 ", "=SECOND(A1+0)", "=SECOND(A3+0)"]
            ]}),
        )
        .unwrap();
    let saved = source.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap();
    let mut s = Session::new();
    s.set_system_region(&SYSTEM);
    s.execute("file.open", json!({"name":"fictional-system-dates.xlsx", "base64":saved["base64"]})).unwrap();
    let check = |s: &Session, seconds: Value, month: f64| {
        assert_eq!(value(s, "B1"), seconds);
        assert_eq!(value(s, "B2"), Value::Number(month));
        assert_eq!(value(s, "C2"), Value::Number(month));
        assert_eq!(value(s, "D2"), Value::Number(1234.5));
        assert_eq!(value(s, "B3"), seconds);
        assert_eq!(value(s, "C3"), seconds);
        assert_eq!(value(s, "C1"), Value::Number(12.0));
        assert_eq!(value(s, "D1"), Value::Number(1234.5));
        assert!(!s.doc().unwrap().is_dirty());
    };
    check(&s, Value::Number(16.0), 3.0);
    s.set_region("en-US").unwrap();
    check(&s, Value::Error(CellError::Value), 3.0);
    s.set_region_override(gridcraft_engine::find_region("it-IT").unwrap());
    check(&s, Value::Number(16.0), 2.0);
    s.set_region("auto").unwrap();
    check(&s, Value::Number(16.0), 3.0);
}
