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

/// Changing the region recalculates arithmetic on date text while VALUE and ABS stay canonical.
#[test]
fn regional_date_arithmetic_recalculates_while_value_stays_canonical() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range":"A1", "values":[
            ["'02/01/2026", "=MONTH(A1)", "=VALUE(A1)", "=A1+0", "=MONTH(C1)", "=MONTH(D1)", "=ABS(\"02/01/2026\")"],
            ["'45000", "=MONTH(A2)", "=VALUE(A2)", "=A2+0", "=MONTH(C2)", "=MONTH(D2)", "=ABS(\"45000\")"]
        ]}),
    )
    .unwrap();
    for (region, month, serial) in [("en-US", 2.0, 46054.0), ("it-IT", 1.0, 46024.0), ("en-US", 2.0, 46054.0)] {
        s.set_region(region).unwrap();
        assert_eq!(value(&s, "B1"), Value::Number(month));
        assert_eq!(value(&s, "C1"), Value::Number(46054.0), "{region}");
        assert_eq!(value(&s, "G1"), Value::Number(46054.0), "{region}");
        assert_eq!(value(&s, "D1"), Value::Number(serial), "{region}");
        assert_eq!(value(&s, "E1"), Value::Number(2.0), "{region}");
        assert_eq!(value(&s, "F1"), Value::Number(month), "{region}");
        for cell in ["B2", "E2", "F2"] {
            assert_eq!(value(&s, cell), Value::Number(3.0), "{region}: {cell}");
        }
        for cell in ["C2", "D2", "G2"] {
            assert_eq!(value(&s, cell), Value::Number(45000.0), "{region}: {cell}");
        }
    }
}

/// A host region with `.` as time separator reads both ISO and local times after a date.
#[test]
fn custom_time_separator_keeps_iso_date_times_in_formulas() {
    use gridcraft_engine::core::region::{EN_US, Region};
    use std::sync::LazyLock;
    static DOTTED: LazyLock<Region> = LazyLock::new(|| Region { time_sep: '.', ..EN_US });

    for system in [true, false] {
        let mut s = Session::new();
        if system {
            s.set_system_region(&DOTTED);
        }
        s.new_workbook();
        if !system {
            s.set_region_override(&DOTTED);
        }
        s.execute(
            "range.setValues",
            json!({"range":"A1", "values":[
                ["'2026-01-31 12:00", "=A1+0", "=DAY(A1)", "=HOUR(A1)", "=VALUE(A1)"],
                ["'2026-01-31 12.00", "=A2+0", "=DAY(A2)", "=HOUR(A2)", "=VALUE(A2)"],
                ["'12:00", "=A3+0", "=+A1", "=SUMPRODUCT(A1:A2+0)", "=DATEVALUE(\"2026-01-31\")"]
            ]}),
        )
        .unwrap();
        for (cell, expected) in [("B1", 46053.5), ("B2", 46053.5), ("B3", 0.5), ("D3", 92107.0), ("E1", 46053.5), ("E3", 46053.0)] {
            assert_eq!(value(&s, cell), Value::Number(expected), "system={system}: {cell}");
        }
        // Implicit date arguments share the parser, so they accept both notations too.
        for (cell, expected) in [("C1", 31.0), ("C2", 31.0), ("D1", 12.0), ("D2", 12.0)] {
            assert_eq!(value(&s, cell), Value::Number(expected), "system={system}: {cell}");
        }
        // VALUE stays canonical and unary plus keeps text.
        assert_eq!(value(&s, "E2"), Value::Error(CellError::Value), "system={system}");
        assert_eq!(value(&s, "C3"), Value::text("2026-01-31 12:00"), "system={system}");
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

/// A referenced JSON cell contributes one holiday. Actual lists still contribute every entry.
#[test]
fn holiday_lists_distinguish_cells_from_explicit_arrays_and_ranges() {
    use gridcraft_engine::core::{Array, date::serial_from_ymd};
    use gridcraft_engine::io::{base64_encode, save_bytes};
    use gridcraft_model::Workbook;

    let mut wb = Workbook::new();
    let sheet = wb.sheet_mut(0).unwrap();
    let dates = vec![Value::text("02/01/2026"), Value::text("05/01/2026")];
    sheet.set_value(CellRef::parse("A1").unwrap(), Array::row(dates).into());
    sheet.set_value(CellRef::parse("A3").unwrap(), Value::text("05/01/2026"));
    let input = save_bytes(&wb, "list.json").unwrap();
    let mut s = Session::new();
    s.set_region("it-IT").unwrap();
    s.execute("file.open", json!({"name":"list.json", "base64":base64_encode(&input)})).unwrap();
    s.execute("cell.set", json!({"cell":"A5","input":"={\"02/01/2026\",\"05/01/2026\"}"})).unwrap();
    s.execute(
        "range.setValues",
        json!({"range":"B1","values":[
            ["=WORKDAY(DATE(2026,1,1),1,A1)", "=WORKDAY(DATE(2026,1,1),1,A1:A2)",
             "=WORKDAY(DATE(2026,1,1),1,(A1,A2))", "=WORKDAY(DATE(2026,1,1),1,@A1)",
             "=WORKDAY(DATE(2026,1,1),1,A5)", "=WORKDAY(DATE(2026,1,1),1,@TRANSPOSE(A1:A2))",
             "=WORKDAY(DATE(2026,1,1),1,TRANSPOSE(A1))", "=WORKDAY(DATE(2026,1,1),1,TRANSPOSE(A1:A2))", "=WORKDAY(DATE(2026,1,1),1,@TRANSPOSE(A1))"],
            ["=WORKDAY(DATE(2026,1,1),1,{\"02/01/2026\",\"05/01/2026\"})", "=WORKDAY(DATE(2026,1,1),1,A1:A3)",
             "=WORKDAY(DATE(2026,1,1),1,(A1,A3))", "=WORKDAY(DATE(2026,1,1),1,(A1:A2,A3))",
             "=WORKDAY(DATE(2026,1,1),1,A5#)", "=WORKDAY(DATE(2026,1,1),1,TRANSPOSE(A1:A3))",
             "=WORKDAY(DATE(2026,1,1),1,TRANSPOSE(A5#))", "=WORKDAY(DATE(2026,1,1),1,TRANSPOSE({\"02/01/2026\",\"05/01/2026\"}))", "=WORKDAY(DATE(2026,1,1),1,(A5#,A3))"]
        ]}),
    )
    .unwrap();
    let check = |s: &Session| {
        for (row, day) in [(1, 5), (2, 6)] {
            for col in ["B", "C", "D", "E", "F", "G", "H", "I", "J"] {
                let cell = format!("{col}{row}");
                assert_eq!(value(s, &cell), Value::Number(serial_from_ymd(wb.date_system, 2026, 1, day).unwrap()), "{cell}");
            }
        }
    };
    check(&s);
    let bytes = save_bytes(&s.doc().unwrap().wb, "list.xlsx").unwrap();
    s.execute("file.open", json!({"name":"list.xlsx", "base64":base64_encode(&bytes)})).unwrap();
    check(&s);
}

/// A JSON cell can hold a nested array. A range containing it must read the same holiday as a direct reference.
#[test]
fn nested_holiday_references_agree_in_json_and_in_the_xlsx_cache() {
    use gridcraft_engine::core::{Array, DateSystem, date::serial_from_ymd};
    use gridcraft_engine::io::{base64_encode, save_bytes};
    use gridcraft_model::Workbook;

    for sys in [DateSystem::D1900, DateSystem::D1904] {
        let mut wb = Workbook::new();
        wb.date_system = sys;
        let mut holiday = Value::from(Array::scalar(Value::text("02/01/2026")));
        if sys == DateSystem::D1904 {
            holiday = Array::scalar(Array::scalar(holiday).into()).into();
        }
        wb.sheet_mut(0).unwrap().set_value(CellRef::parse("A1").unwrap(), holiday);
        let input = save_bytes(&wb, "holidays.json").unwrap();
        let mut s = Session::new();
        s.set_region("it-IT").unwrap();
        s.execute("file.open", json!({"name":"holidays.json", "base64":base64_encode(&input)})).unwrap();
        assert!(matches!(value(&s, "A1"), Value::Array(_)));
        s.execute(
            "range.setValues",
            json!({"range":"B1","values":[
                ["=NETWORKDAYS(DATE(2026,1,1),DATE(2026,1,2),A1)", "=NETWORKDAYS(DATE(2026,1,1),DATE(2026,1,2),A1:A2)",
                 "=WORKDAY(DATE(2026,1,1),1,A1)", "=WORKDAY(DATE(2026,1,1),1,A1:A2)"],
                ["=NETWORKDAYS.INTL(DATE(2026,1,1),DATE(2026,1,2),1,A1)", "=NETWORKDAYS.INTL(DATE(2026,1,1),DATE(2026,1,2),1,A1:A2)",
                 "=WORKDAY.INTL(DATE(2026,1,1),1,1,A1)", "=WORKDAY.INTL(DATE(2026,1,1),1,1,A1:A2)"]
            ]}),
        )
        .unwrap();

        let check = |book: &Workbook, count, day| {
            let read = |cell| book.active().unwrap().value(CellRef::parse(cell).unwrap());
            for cell in ["B1", "C1", "B2", "C2"] {
                assert_eq!(read(cell), Value::Number(count), "{sys:?} {cell}");
            }
            for cell in ["D1", "E1", "D2", "E2"] {
                assert_eq!(read(cell), Value::Number(serial_from_ymd(sys, 2026, 1, day).unwrap()), "{sys:?} {cell}");
            }
        };
        check(&s.doc().unwrap().wb, 1.0, 5);
        s.set_region("en-US").unwrap();
        check(&s.doc().unwrap().wb, 2.0, 2);
        s.set_region("it-IT").unwrap();
        let bytes = save_bytes(&s.doc().unwrap().wb, "holidays.xlsx").unwrap();
        let (cached, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
        check(&cached, 1.0, 5);
        let mut reopened = Session::new();
        reopened.set_region("it-IT").unwrap();
        reopened.execute("file.open", json!({"name":"holidays.xlsx", "base64":base64_encode(&bytes)})).unwrap();
        check(&reopened.doc().unwrap().wb, 1.0, 5);
        assert_eq!(value(&reopened, "A1"), Value::text("02/01/2026"));
        reopened.execute("cell.set", json!({"cell":"A1","input":"'06/01/2026"})).unwrap();
        check(&reopened.doc().unwrap().wb, 2.0, 2);
        let updated = save_bytes(&reopened.doc().unwrap().wb, "updated.xlsx").unwrap();
        let (cached, _) = gridcraft_xlsx::read_xlsx(&updated).unwrap();
        check(&cached, 2.0, 2);
    }
}

/// Checks the open workbook, the values cached in its XLSX file, and that file once reopened.
fn check_through_xlsx(s: &Session, check: &dyn Fn(&gridcraft_model::Workbook)) {
    use gridcraft_engine::io::{base64_encode, save_bytes};

    check(&s.doc().unwrap().wb);
    let bytes = save_bytes(&s.doc().unwrap().wb, "fictional.xlsx").unwrap();
    let (cached, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    check(&cached);
    let mut reopened = Session::new();
    reopened.execute("file.open", json!({"name":"fictional.xlsx", "base64":base64_encode(&bytes)})).unwrap();
    check(&reopened.doc().unwrap().wb);
}

/// A blank nested in a JSON cell spills as 0, a holiday on day 0. Read directly it stays blank.
#[test]
fn nested_blanks_spill_as_zero_holidays() {
    use gridcraft_engine::core::{Array, DateSystem};
    use gridcraft_engine::io::{base64_encode, save_bytes};
    use gridcraft_model::Workbook;

    // Day 0 is a Friday in the 1904 system and a Saturday in the 1900 one, where only Sunday is off.
    for (sys, weekend, start) in [(DateSystem::D1904, 1, 3), (DateSystem::D1900, 11, 2)] {
        let mut wb = Workbook::new();
        wb.date_system = sys;
        let sheet = wb.sheet_mut(0).unwrap();
        sheet.set_value(CellRef::parse("A1").unwrap(), Value::Number(7.0));
        sheet.set_value(CellRef::parse("A2").unwrap(), Array::scalar(Value::Empty).into());
        sheet.set_value(CellRef::parse("A3").unwrap(), Array::scalar(Value::Number(0.0)).into());
        let input = save_bytes(&wb, "blanks.json").unwrap();
        let mut s = Session::new();
        s.execute("file.open", json!({"name":"blanks.json", "base64":base64_encode(&input)})).unwrap();
        s.execute("cell.set", json!({"cell":"B1","input":"=TRANSPOSE(A1:A2)"})).unwrap();
        s.execute(
            "range.setValues",
            json!({"range":"E1","values":[
                ["=NETWORKDAYS(0,0,B1#)"],
                [format!("=WORKDAY({start},-1,B1#)")],
                [format!("=NETWORKDAYS.INTL(0,0,{weekend},B1#)")],
                [format!("=WORKDAY.INTL({start},-1,{weekend},B1#)")],
                [format!("=NETWORKDAYS.INTL(0,0,{weekend},A1:A2)")],
                [format!("=NETWORKDAYS.INTL(0,0,{weekend},A1:A3)")]
            ]}),
        )
        .unwrap();
        // The XLSX reader alone exposes the spill anchor. Check the follower on the live sheet.
        assert_eq!(value(&s, "C1"), Value::Number(0.0));
        check_through_xlsx(&s, &|book| {
            let read = |cell| book.active().unwrap().value(CellRef::parse(cell).unwrap());
            for (cell, expected) in [("B1", 7.0), ("E1", 0.0), ("E3", 0.0), ("E5", 1.0), ("E6", 0.0)] {
                assert_eq!(read(cell), Value::Number(expected), "{sys:?} {cell}");
            }
            for cell in ["E2", "E4"] {
                assert_eq!(read(cell), Value::Error(CellError::Num), "{sys:?} {cell}");
            }
        });
    }
}

/// A blank nested in a JSON cell is trimmed like a blank cell, live, cached in XLSX and reopened.
#[test]
fn nested_blanks_are_trimmed_in_json_and_xlsx() {
    use gridcraft_engine::core::Array;
    use gridcraft_engine::io::{base64_encode, save_bytes};
    use gridcraft_model::Workbook;

    let nested = Value::from(Array::scalar(Array::scalar(Value::Empty).into()));
    let mut wb = Workbook::new();
    let sheet = wb.sheet_mut(0).unwrap();
    sheet.set_value(CellRef::parse("A1").unwrap(), nested.clone());
    sheet.set_value(CellRef::parse("A2").unwrap(), Value::Number(7.0));
    sheet.set_value(CellRef::parse("E2").unwrap(), nested);
    let input = save_bytes(&wb, "trim.json").unwrap();
    let mut s = Session::new();
    s.execute("file.open", json!({"name":"trim.json", "base64":base64_encode(&input)})).unwrap();
    assert!(matches!(value(&s, "A1"), Value::Array(_)));
    s.execute("cell.set", json!({"cell":"E1","input":"=3+4"})).unwrap();
    s.execute(
        "range.setValues",
        json!({"range":"G1","values":[
            ["=ROWS(TRIMRANGE(A1:A2))", "=COLUMNS(TRIMRANGE(TRANSPOSE(A1:A2)))"],
            ["=ROWS(TRIMRANGE(E1:E2))", "=COLUMNS(TRIMRANGE(TRANSPOSE(E1:E2)))"],
            ["=ROWS(A1.:.A2)", "=ROWS(E1:.E2)"],
            ["=ROWS(TRIMRANGE(A1:A2,0,0))", "=ROWS(TRIMRANGE(E1:E2,0,0))"]
        ]}),
    )
    .unwrap();
    check_through_xlsx(&s, &|book| {
        let read = |cell| book.active().unwrap().value(CellRef::parse(cell).unwrap());
        for cell in ["G1", "H1", "G2", "H2", "G3", "H3"] {
            assert_eq!(read(cell), Value::Number(1.0), "{cell}");
        }
        for cell in ["G4", "H4"] {
            assert_eq!(read(cell), Value::Number(2.0), "{cell}");
        }
    });
}

/// A number nested in a JSON cell counts once, alone or in a range, and JSON keeps its array.
#[test]
fn nested_numbers_aggregate_once_in_json_and_xlsx() {
    use gridcraft_engine::core::Array;
    use gridcraft_engine::io::{base64_encode, save_bytes};
    use gridcraft_model::Workbook;

    let two = Value::from(Array::scalar(Array::scalar(Value::Number(7.0)).into()));
    let three = Value::from(Array::scalar(two.clone()));
    for nested in [two, three] {
        let mut wb = Workbook::new();
        let sheet = wb.sheet_mut(0).unwrap();
        sheet.set_value(CellRef::parse("A1").unwrap(), nested.clone());
        sheet.set_value(CellRef::parse("A2").unwrap(), Value::Number(3.0));
        sheet.set_value(CellRef::parse("A3").unwrap(), Array::scalar(Value::Error(CellError::Div0)).into());
        sheet.set_value(CellRef::parse("A4").unwrap(), Array::scalar(Value::text("label")).into());
        let input = save_bytes(&wb, "numbers.json").unwrap();
        let mut s = Session::new();
        s.execute("file.open", json!({"name":"numbers.json", "base64":base64_encode(&input)})).unwrap();
        s.execute(
            "range.setValues",
            json!({"range":"C1","values":[
                ["=SUM(A1)", "=COUNT(A1)", "=AVERAGE(A1)", "=SUM(@A1)"],
                ["=SUM(A1:A2)", "=COUNT(A1:A2)", "=AVERAGE(A1:A2)", "=SUM((A1,A2))"],
                ["=SUM(A1:A3)", "=COUNT(A1:A3)", "=SUBTOTAL(9,A1)", "=AGGREGATE(9,6,A1:A3)"],
                ["=CELL(\"contents\",A1)", "=CELL(\"type\",A4)"]
            ]}),
        )
        .unwrap();
        check_through_xlsx(&s, &|book| {
            let read = |cell| book.active().unwrap().value(CellRef::parse(cell).unwrap());
            for (cell, expected) in
                [("C1", 7.0), ("D1", 1.0), ("E1", 7.0), ("F1", 7.0), ("C2", 10.0), ("D2", 2.0), ("E2", 5.0), ("F2", 10.0), ("D3", 2.0)]
            {
                assert_eq!(read(cell), Value::Number(expected), "{cell}");
            }
            assert_eq!(read("C3"), Value::Error(CellError::Div0));
            assert_eq!(read("E3"), Value::Number(7.0));
            assert_eq!(read("F3"), Value::Number(10.0));
            assert_eq!(read("C4"), Value::Number(7.0));
            assert_eq!(read("D4"), Value::text("l"));
        });
        let saved = save_bytes(&s.doc().unwrap().wb, "numbers.json").unwrap();
        s.execute("file.open", json!({"name":"numbers.json", "base64":base64_encode(&saved)})).unwrap();
        assert_eq!(value(&s, "A1"), nested);
    }
}

/// Preserve explicit English months in old workbooks without accepting a US numeric date in a day-first region.
#[test]
fn implicit_english_months_survive_regional_recalculation() {
    let mut source = Session::new();
    source.set_region("en-US").unwrap();
    source.new_workbook();
    source
        .execute(
            "range.setValues",
            json!({"range":"A1","values":[
                ["'31-Jan-2026", "=DAY(A1)", "=A1+0"],
                ["'January 31, 2026 12:30", "=HOUR(A2)"],
                ["'31-gen-2026", "=DAY(A3)"],
                ["'01/31/2026", "=DAY(A4)"],
                ["'02/01/2026", "=DAY(A5)"],
                ["' 31-Jan-2026 ", "=DAY(A6)"]
            ]}),
        )
        .unwrap();
    let saved = source.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap();
    let mut s = Session::new();
    s.set_region("it-IT").unwrap();
    s.execute("file.open", json!({"name":"months.xlsx","base64":saved["base64"]})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Number(31.0));
    assert_eq!(value(&s, "B2"), Value::Number(12.0));
    assert_eq!(value(&s, "B3"), value(&s, "B1"));
    assert_eq!(value(&s, "B4"), Value::Error(CellError::Value));
    assert_eq!(value(&s, "B5"), Value::Number(2.0));
    assert_eq!(value(&s, "B6"), Value::Error(CellError::Value));
    assert!(!s.doc().unwrap().is_dirty());
    assert_eq!(value(&s, "C1"), Value::Number(46053.0));
    s.execute("cell.set", json!({"cell":"A1","input":"'February 1, 2026"})).unwrap();
    assert_eq!(value(&s, "B1"), Value::Number(1.0));
    assert_eq!(value(&s, "C1"), Value::Number(46054.0));
}
