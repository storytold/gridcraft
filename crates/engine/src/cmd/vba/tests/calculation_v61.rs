//! Original application-calculation regressions, MIT OR Apache-2.0.
use super::*;
use gridcraft_model::CalcMode;
fn ready() -> Session {
    let mut s = session();
    s.vba.executable = Some(std::env::var_os("GRIDCRAFT_TEST_VBA").expect("set GRIDCRAFT_TEST_VBA").into());
    s.execute("vba.saveModule", json!({"name":"Calculation61","source":include_str!("../../../../../../validation/v61/Calculation61.bas")})).unwrap();
    s
}
fn run(s: &mut Session, name: &str) {
    s.execute("vba.run", json!({"name":format!("Calculation61.{name}")})).unwrap();
}
fn check(s: &Session, owner: u64, expected: &[(&str, f64)]) {
    let sh = s.documents().iter().find(|d| d.uid == owner).unwrap().wb.sheet(0).unwrap();
    for (cell, value) in expected {
        assert_eq!(sh.value(CellRef::parse(cell).unwrap()), Value::Number(*value), "{cell}");
    }
}
fn live_v61_manual_explicit_and_automatic_recalculation_read_fresh_values() {
    let mut s = ready();
    let owner = s.doc().unwrap().uid;
    run(&mut s, "ManualAndExplicit");
    check(
        &s,
        owner,
        &[
            ("D1", -4105.0),
            ("D2", 4.0),
            ("D3", 20.0),
            ("D4", 5.0),
            ("D5", 21.0),
            ("D6", 23.0),
            ("D7", 25.0),
            ("D8", 2.0),
            ("D9", 1004.0),
            ("D10", -4105.0),
        ],
    );
    assert_eq!(s.doc().unwrap().wb.calc.mode, CalcMode::Automatic);
}
fn live_v61_sheet_row_and_whole_column_calculation_respect_scope() {
    let mut s = ready();
    let owner = s.doc().unwrap().uid;
    s.execute("home.insertSheet", json!({"name":"Other"})).unwrap();
    run(&mut s, "Scoped");
    check(&s, owner, &[("D1", 4.0), ("D2", 60.0), ("D3", 20.0), ("D4", 5.0), ("D5", 21.0), ("D6", -4135.0)]);
    assert_eq!(s.doc().unwrap().wb.calc.mode, CalcMode::Manual);
}
fn live_v61_application_affects_all_books_and_new_book_inherits_manual_mode() {
    let mut s = ready();
    let owner = s.doc().unwrap().uid;
    run(&mut s, "MultipleBooks");
    check(&s, owner, &[("D1", 4.0), ("D2", 9.0), ("D3", 20.0), ("D4", 60.0), ("D5", 22.0), ("D6", 63.0)]);
    assert_eq!(s.documents().len(), 2);
    assert!(s.documents().iter().all(|d| d.wb.calc.mode == CalcMode::Automatic));
    assert_ne!(s.doc().unwrap().uid, owner, "VBA active workbook is preserved");
}
fn live_v61_mode_persists_between_macros_and_undo_restores_the_real_setting() {
    let mut s = ready();
    run(&mut s, "SetManual");
    assert_eq!(s.doc().unwrap().wb.calc.mode, CalcMode::Manual);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.calc.mode, CalcMode::Automatic);
    run(&mut s, "ReadMode");
    check(&s, s.doc().unwrap().uid, &[("Z1", -4105.0)]);
    run(&mut s, "SetManual");
    run(&mut s, "ReadMode");
    check(&s, s.doc().unwrap().uid, &[("Z1", -4135.0)]);
}
fn live_v61_failure_and_cancellation_restore_all_workbooks_and_cached_results() {
    for cancel in [false, true] {
        let mut s = ready();
        let owner = s.doc().unwrap().uid;
        let other = s.new_workbook();
        s.execute("cell.set", json!({"cell":"A1","input":"3"})).unwrap();
        s.execute("cell.set", json!({"cell":"B1","input":"=A1*3"})).unwrap();
        s.set_active(s.document_index(owner).unwrap());
        s.execute("cell.set", json!({"cell":"A1","input":"2"})).unwrap();
        s.execute("cell.set", json!({"cell":"B1","input":"=A1*2"})).unwrap();
        let before = s.documents().iter().map(|d| (d.uid, d.wb.clone())).collect::<Vec<_>>();
        if cancel {
            s.execute("vba.start", json!({"name":"Calculation61.WaitForCancel"})).unwrap();
            let changed = |s: &Session| {
                s.documents().iter().all(|d| d.wb.calc.mode == CalcMode::Manual)
                    && s.documents().iter().find(|d| d.uid == owner).unwrap().wb.sheet(0).unwrap().value(CellRef::parse("B1").unwrap())
                        == Value::Number(1998.0)
            };
            // Bounded polling; retains every state and rollback assertion.
            for _ in 0..5_000 {
                if changed(&s) {
                    break;
                }
                s.execute("vba.poll", json!({})).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert!(changed(&s), "macro did not reach the recalculated manual state");
            s.execute("vba.cancel", json!({})).unwrap();
        } else {
            assert!(s.execute("vba.run", json!({"name":"Calculation61.Failure"})).is_err());
        }
        for (uid, wb) in before {
            assert_eq!(&*s.documents().iter().find(|d| d.uid == uid).unwrap().wb, &*wb);
        }
        assert!(other < s.documents().len());
        run(&mut s, "ReadMode");
        check(&s, owner, &[("Z1", -4105.0)]);
    }
}

#[test]
fn calculation_v61_invalid_sheet_selectors_do_not_calculate_the_active_sheet() {
    let mut s = session();
    for command in ["formulas.calculateSheet", "formulas.calculateRange"] {
        for sheet in [json!(-1), json!(true), json!(null), json!(999), json!("missing")] {
            assert!(s.execute(command, json!({"sheet":sheet,"range":"A1"})).is_err());
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    crate::vba_runtime_tests::cases!(out;
        live_v61_manual_explicit_and_automatic_recalculation_read_fresh_values => [],
        live_v61_sheet_row_and_whole_column_calculation_respect_scope => [],
        live_v61_application_affects_all_books_and_new_book_inherits_manual_mode => [],
        live_v61_mode_persists_between_macros_and_undo_restores_the_real_setting => [],
        live_v61_failure_and_cancellation_restore_all_workbooks_and_cached_results => [],
    );
}
