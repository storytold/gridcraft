use gridcraft_core::{CellRef, Value};
use serde_json::json;

use crate::Session;

fn s() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s
}
fn v(s: &Session, a: &str) -> Value {
    let d = s.doc().unwrap();
    let (sh, body) = super::split_sheet(a);
    let si = sh.map(|n| d.wb.sheet_index(&n).unwrap()).unwrap_or(d.wb.active_sheet());
    d.wb.sheet(si).unwrap().value(CellRef::parse(body).unwrap())
}
fn n(s: &Session, a: &str) -> f64 {
    v(s, a).as_f64().unwrap_or(f64::NAN)
}

#[test]
fn goal_seek_linear_and_nonlinear() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "B2", "input": "1"})).unwrap();
    s.execute("cell.set", json!({"cell": "B5", "input": "=B2*3+4"})).unwrap();
    let r = s.execute("data.goalSeek", json!({"set": "B5", "to": 25, "changing": "B2"})).unwrap();
    assert_eq!(r["converged"], true);
    assert!((n(&s, "B2") - 7.0).abs() < 0.001, "{r}");
    assert!((n(&s, "B5") - 25.0).abs() < 0.001);
    // One undo step restores the input.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(n(&s, "B2"), 1.0);
    // Nonlinear: x^2 = 2 from x = 1.
    s.execute("cell.set", json!({"cell": "C1", "input": "=B2^2"})).unwrap();
    let r = s.execute("data.goalSeek", json!({"set": "C1", "to": 2, "changing": "B2"})).unwrap();
    assert_eq!(r["converged"], true);
    assert!((n(&s, "C1") - 2.0).abs() <= 0.001);
    // Loan payment: what rate makes PMT = -500?
    s.execute("range.setValues", json!({"range": "E1", "values": [[0.01], [10000], [24]]})).unwrap();
    s.execute("cell.set", json!({"cell": "E4", "input": "=PMT(E1/12,E3,E2)"})).unwrap();
    let r = s.execute("data.goalSeek", json!({"set": "E4", "to": -500, "changing": "E1"})).unwrap();
    assert_eq!(r["converged"], true, "{r}");
    assert!((n(&s, "E4") + 500.0).abs() <= 0.001);
    // Starting at zero.
    s.execute("cell.set", json!({"cell": "G1", "input": "0"})).unwrap();
    s.execute("cell.set", json!({"cell": "G2", "input": "=G1*G1*G1-27"})).unwrap();
    let r = s.execute("data.goalSeek", json!({"set": "G2", "to": 0, "changing": "G1"})).unwrap();
    assert_eq!(r["converged"], true, "{r}");
    assert!((n(&s, "G1") - 3.0).abs() < 0.01);
}

#[test]
fn goal_seek_reports_the_value_stored_with_precision_as_displayed() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "0"})).unwrap();
    s.execute("cell.set", json!({"cell": "B1", "input": "=A1"})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A1", "code": "0"})).unwrap();
    s.execute("formulas.calculationOptions", json!({"precisionAsDisplayed": true})).unwrap();
    let r = s.execute("data.goalSeek", json!({"set": "B1", "to": 1, "changing": "A1"})).unwrap();
    assert_eq!(r["converged"], true, "{r}");
    assert_eq!(n(&s, "A1"), 1.0, "{r}");
    assert_eq!(r["value"].as_f64(), Some(n(&s, "A1")), "{r}");
    assert_eq!(r["result"].as_f64(), Some(1.0), "{r}");
}

#[test]
fn goal_seek_leaves_a_locked_editable_cell_unrounded_with_precision_as_displayed() {
    // A locked cell inside a passwordless Allow Edit Range is editable, and the commit keeps
    // its digits, so Goal Seek stores and reports the found value as it is.
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "0"})).unwrap();
    s.execute("cell.set", json!({"cell": "B1", "input": "=A1"})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A1", "code": "0"})).unwrap();
    s.execute("formulas.calculationOptions", json!({"precisionAsDisplayed": true})).unwrap();
    s.execute("review.allowEditRanges", json!({"action": "add", "title": "Open", "range": "A1"})).unwrap();
    s.execute("review.protectSheet", json!({})).unwrap();
    let r = s.execute("data.goalSeek", json!({"set": "B1", "to": 0.37, "changing": "A1"})).unwrap();
    assert_eq!(r["converged"], true, "{r}");
    assert!((n(&s, "A1") - 0.37).abs() < 1e-3, "{r}");
    assert_eq!(r["value"].as_f64(), Some(n(&s, "A1")), "{r}");
}

#[test]
fn goal_seek_errors() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "5"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "=A1"})).unwrap();
    assert!(s.execute("data.goalSeek", json!({"set": "A1", "to": 1, "changing": "A1"})).is_err());
    assert!(s.execute("data.goalSeek", json!({"set": "A2", "to": 1, "changing": "A2"})).is_err());
    assert!(s.execute("data.goalSeek", json!({"set": "A2", "changing": "A1"})).is_err());
    // Unreachable target: not converged, but no error and no crash.
    s.execute("cell.set", json!({"cell": "A3", "input": "=A1^2"})).unwrap();
    let r = s.execute("data.goalSeek", json!({"set": "A3", "to": -4, "changing": "A1"})).unwrap();
    assert_eq!(r["converged"], false);
    assert!(r["iterations"].as_u64().unwrap() <= 100);
}

#[test]
fn seek_unit() {
    let mut f = |x: f64| (x - 1e6) / 3.0;
    let r = super::seek(0.0, &mut f, 100, 0.001);
    assert!(r.converged, "{r:?}");
    let mut g = |x: f64| if x < 0.0 { f64::NAN } else { x.sqrt() - 5.0 };
    let r = super::seek(1.0, &mut g, 100, 0.001);
    assert!(r.converged, "{r:?}");
    let mut h = |_: f64| f64::NAN;
    let r = super::seek(1.0, &mut h, 100, 0.001);
    assert!(!r.converged);
}

#[test]
fn scenario_show_restores_a_percentage_cells_stored_number() {
    let mut s = s();
    s.execute("home.numberFormat", json!({"range": "B2", "format": "Percentage"})).unwrap();
    s.execute("cell.set", json!({"cell": "B2", "input": "5"})).unwrap();
    s.execute("data.scenarioAdd", json!({"name": "Low", "changing": "B2"})).unwrap();
    s.execute("cell.set", json!({"cell": "B2", "input": "9"})).unwrap();
    s.execute("data.scenarioShow", json!({"name": "Low"})).unwrap();
    assert_eq!(n(&s, "B2"), 0.05);
}

#[test]
fn scenario_show_refuses_changing_cells_merged_after_capture() {
    for (changing, merge) in [("A2", "A1:A2"), ("A1", "A1:A2"), ("B1", "A1:B1")] {
        let mut s = s();
        s.execute("range.setValues", json!({"range": "A1", "values": [[2], [10]]})).unwrap();
        s.execute("data.scenarioAdd", json!({"name": "Captured", "changing": changing})).unwrap();
        s.execute("home.mergeCells", json!({"range": merge})).unwrap();
        s.execute("cell.set", json!({"cell": "C1", "input": "=A2*2"})).unwrap();
        let (a1, a2, b1, c1) = (v(&s, "A1"), v(&s, "A2"), v(&s, "B1"), v(&s, "C1"));
        assert!(s.execute("data.scenarioShow", json!({"name": "Captured"})).is_err(), "{changing} in {merge}");
        assert_eq!((v(&s, "A1"), v(&s, "A2"), v(&s, "B1"), v(&s, "C1")), (a1, a2, b1, c1), "{changing} in {merge}");
    }
    // A merge elsewhere does not block the scenario.
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [[2], [10]]})).unwrap();
    s.execute("data.scenarioAdd", json!({"name": "Captured", "changing": "A2"})).unwrap();
    s.execute("cell.set", json!({"cell": "A2", "input": "3"})).unwrap();
    s.execute("home.mergeCells", json!({"range": "D1:E1"})).unwrap();
    s.execute("data.scenarioShow", json!({"name": "Captured"})).unwrap();
    assert_eq!(n(&s, "A2"), 10.0);
}

#[test]
fn scenarios() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "B2", "values": [[10], [20]]})).unwrap();
    s.execute("cell.set", json!({"cell": "B10", "input": "=B2*B3"})).unwrap();
    s.execute("data.scenarioAdd", json!({"name": "Base", "changing": "B2:B3"})).unwrap();
    s.execute("data.scenarioAdd", json!({"name": "Best", "changing": "B2:B3", "values": [100, 3], "comment": "optimistic"})).unwrap();
    assert!(s.execute("data.scenarioAdd", json!({"name": "best", "changing": "B2:B3", "values": [1, 2]})).is_err());
    assert!(s.execute("data.scenarioAdd", json!({"name": "Bad", "changing": "B2:B3", "values": [1]})).is_err());
    let l = s.execute("data.scenarioManager", json!({})).unwrap();
    assert_eq!(l["scenarios"].as_array().unwrap().len(), 2);
    assert_eq!(l["scenarios"][1]["comment"], "optimistic");
    s.execute("data.scenarioShow", json!({"name": "Best"})).unwrap();
    assert_eq!(n(&s, "B10"), 300.0);
    s.execute("data.scenarioShow", json!({"name": "Base"})).unwrap();
    assert_eq!(n(&s, "B10"), 200.0);
    // Stored in a hidden workbook name.
    let d = s.doc().unwrap();
    assert!(d.wb.names.iter().any(|n| n.name == super::SCENARIO_NAME && n.hidden));
    assert_eq!(super::load_scenarios(&d.wb).len(), 2);
    // Long data is split into 250-character literals and survives an xlsx round trip.
    s.execute("data.scenarioAdd", json!({"name": "Long", "changing": "B2", "values": [1], "comment": "x".repeat(600)})).unwrap();
    let f = s.doc().unwrap().wb.names.iter().find(|n| n.name == super::SCENARIO_NAME).unwrap().formula.clone();
    assert!(f.matches("\"&\"").count() >= 2, "{f}");
    let b64 = s.execute("file.saveBytes", json!({"format": "xlsx"})).unwrap()["base64"].as_str().unwrap().to_string();
    s.execute("file.open", json!({"name": "sc.xlsx", "base64": b64})).unwrap();
    let l = s.execute("data.scenarioManager", json!({})).unwrap();
    assert_eq!(l["scenarios"].as_array().unwrap().len(), 3, "{l}");
    assert_eq!(l["scenarios"][2]["comment"].as_str().unwrap().len(), 600);
    s.execute("data.scenarioDelete", json!({"name": "Long"})).unwrap();
    let r = s.execute("data.scenarioSummary", json!({"resultCells": "B10"})).unwrap();
    assert_eq!(r["sheet"], "Scenario Summary");
    assert_eq!(s.doc().unwrap().wb.active().unwrap().name, "Scenario Summary");
    assert_eq!(v(&s, "'Scenario Summary'!D3"), Value::from("Base"));
    assert_eq!(v(&s, "'Scenario Summary'!B5"), Value::from("$B$2"));
    assert_eq!(n(&s, "'Scenario Summary'!E5"), 100.0);
    // Result row: current, Base, Best.
    assert_eq!(n(&s, "'Scenario Summary'!C8"), 200.0);
    assert_eq!(n(&s, "'Scenario Summary'!E8"), 300.0);
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    s.execute("data.scenarioDelete", json!({"name": "Best"})).unwrap();
    assert_eq!(s.execute("data.scenarioManager", json!({})).unwrap()["scenarios"].as_array().unwrap().len(), 1);
    s.execute("data.scenarioDelete", json!({"name": "Base"})).unwrap();
    assert!(s.doc().unwrap().wb.names.iter().all(|n| n.name != super::SCENARIO_NAME));
    assert!(s.execute("data.scenarioSummary", json!({})).is_err());
}

#[test]
fn data_tables() {
    let mut s = s();
    // Loan: rate B1, amount B2; payment formula.
    s.execute("range.setValues", json!({"range": "B1", "values": [[0.05], [1000]]})).unwrap();
    // One-variable, column oriented: amounts down D3:D5, formula in E2.
    s.execute("range.setValues", json!({"range": "D3", "values": [[100], [200], [300]]})).unwrap();
    s.execute("cell.set", json!({"cell": "E2", "input": "=B2*(1+B1)"})).unwrap();
    s.execute("cell.set", json!({"cell": "F2", "input": "=B2*2"})).unwrap();
    let r = s.execute("data.dataTable", json!({"range": "D2:F5", "columnInput": "B2"})).unwrap();
    assert_eq!(r["cells"], 6);
    assert!((n(&s, "E3") - 105.0).abs() < 1e-9);
    assert_eq!(n(&s, "F5"), 600.0);
    // The input cell is untouched.
    assert_eq!(n(&s, "B2"), 1000.0);
    // Row oriented: rates across H2:J2, formula in G3.
    s.execute("range.setValues", json!({"range": "H2", "values": [[0.1, 0.2, 0.3]]})).unwrap();
    s.execute("cell.set", json!({"cell": "G3", "input": "=B2*(1+B1)"})).unwrap();
    s.execute("data.dataTable", json!({"range": "G2:J3", "rowInput": "B1"})).unwrap();
    assert!((n(&s, "J3") - 1300.0).abs() < 1e-9);
    // Two-variable: formula at L1, rates across, amounts down.
    s.execute("cell.set", json!({"cell": "L1", "input": "=B2*(1+B1)"})).unwrap();
    s.execute("range.setValues", json!({"range": "M1", "values": [[0.5, 1]]})).unwrap();
    s.execute("range.setValues", json!({"range": "L2", "values": [[10], [20]]})).unwrap();
    let r = s.execute("data.dataTable", json!({"range": "L1:N3", "rowInput": "B1", "columnInput": "B2"})).unwrap();
    assert_eq!(r["mode"], "twoVariable");
    assert_eq!(n(&s, "M2"), 15.0);
    assert_eq!(n(&s, "N3"), 40.0);
    assert!(s.execute("data.dataTable", json!({"range": "L1:N3"})).is_err());
    assert!(s.execute("data.dataTable", json!({"range": "A1:XFD100000", "columnInput": "B2"})).is_err());
    assert!(s.execute("data.dataTable", json!({"range": "L1:N3", "columnInput": "M2"})).is_err());
}

#[test]
fn data_table_refuses_merged_result_cells() {
    for merge in ["D4:E4", "E4:F4"] {
        let mut s = s();
        s.execute("range.setValues", json!({"range": "A1", "values": [[10, 20]]})).unwrap();
        s.execute("range.setValues", json!({"range": "C3", "values": [["=$A$1+10*$B$1", 1, 2], [3, 777, null], [4, 999, 111]]})).unwrap();
        s.execute("home.mergeCells", json!({"range": merge})).unwrap();
        let before = s.execute("sheet.read", json!({"range": "C3:F5"})).unwrap();
        assert!(s.execute("data.dataTable", json!({"range": "C3:E5", "rowInput": "A1", "columnInput": "B1"})).is_err(), "{merge}");
        assert_eq!(s.execute("sheet.read", json!({"range": "C3:F5"})).unwrap(), before, "{merge}");
    }
    // A merge outside the table is fine.
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [[10, 20]]})).unwrap();
    s.execute("range.setValues", json!({"range": "C3", "values": [["=$A$1+10*$B$1", 1, 2], [3, 0, 0], [4, 0, 0]]})).unwrap();
    s.execute("home.mergeCells", json!({"range": "G4:H4"})).unwrap();
    s.execute("data.dataTable", json!({"range": "C3:E5", "rowInput": "A1", "columnInput": "B1"})).unwrap();
}

#[test]
fn advanced_filter_in_place_and_copy() {
    let mut s = s();
    s.execute(
        "range.setValues",
        json!({"range": "A1", "values": [["Region", "Sales"], ["East", 50], ["West", 150], ["East", 200], ["North", 120], ["East", 200]]}),
    )
    .unwrap();
    // East AND Sales > 100, OR North.
    s.execute("range.setValues", json!({"range": "H1", "values": [["Region", "Sales"], ["East", ">100"], ["North", null]]})).unwrap();
    let r = s.execute("data.advancedFilter", json!({"range": "A1:B6", "criteria": "H1:I3"})).unwrap();
    assert_eq!(r["matched"], 3);
    let sh = || s.doc().unwrap().wb.active().unwrap().clone();
    assert!(sh().is_row_hidden(1));
    assert!(sh().is_row_hidden(2));
    assert!(!sh().is_row_hidden(3));
    assert!(!sh().is_row_hidden(4));
    // Unique, copied.
    let r = s.execute("data.advancedFilter", json!({"range": "A1:B6", "criteria": "H1:I3", "copyTo": "K1", "unique": true})).unwrap();
    assert_eq!(r["matched"], 2);
    assert_eq!(r["range"], "K1:L3");
    assert_eq!(v(&s, "K1"), Value::from("Region"));
    assert_eq!(v(&s, "K2"), Value::from("East"));
    assert_eq!(n(&s, "L2"), 200.0);
    assert_eq!(v(&s, "K3"), Value::from("North"));
    assert_eq!(v(&s, "K4"), Value::Empty);
    // Wildcards and exact text.
    s.execute("range.setValues", json!({"range": "H5", "values": [["Region"], ["*st"]]})).unwrap();
    let r = s.execute("data.advancedFilter", json!({"range": "A1:B6", "criteria": "H5:H6"})).unwrap();
    assert_eq!(r["matched"], 4);
    // Computed criterion (blank header): Sales above 100.
    s.execute("cell.set", json!({"cell": "J8", "input": "=B2>100"})).unwrap();
    let r = s.execute("data.advancedFilter", json!({"range": "A1:B6", "criteria": "J7:J8"})).unwrap();
    assert_eq!(r["matched"], 4);
    // Overlap is rejected.
    assert!(s.execute("data.advancedFilter", json!({"range": "A1:B6", "criteria": "H1:I3", "copyTo": "B2"})).is_err());
}

fn set_equality_criterion(s: &mut Session, target: f64, explicit: bool) {
    s.execute("range.setValues", json!({"range": "C1", "values": [["Amount"], [target]]})).unwrap();
    if explicit {
        // A leading apostrophe stores the criterion as text rather than evaluating a formula.
        s.execute("cell.set", json!({"cell": "C2", "input": format!("'={target}")})).unwrap();
        assert_eq!(v(s, "C2"), Value::from(format!("={target}")));
    } else {
        assert_eq!(v(s, "C2"), Value::Number(target));
    }
}

#[test]
fn advanced_filter_numeric_equality_copies_only_the_equal_number() {
    for (target, near, far) in [(0.0, 5e-13, 5e-12), (1.0, 1.0 + 5e-13, 1.0 + 5e-12), (1e9, 1e9 + 0.0005, 1e9 + 0.005)] {
        for explicit in [false, true] {
            let mut s = s();
            s.execute("range.setValues", json!({"range": "A1", "values": [["Amount"], [target], [near], [far]]})).unwrap();
            set_equality_criterion(&mut s, target, explicit);
            let result = s.execute("data.advancedFilter", json!({"range": "A1:A4", "criteria": "C1:C2", "copyTo": "E1"})).unwrap();
            assert_eq!(result["matched"], 1, "target {target}, explicit equality {explicit}");
            assert_eq!(result["range"], "E1:E2");
            assert_eq!(v(&s, "E1"), Value::from("Amount"));
            assert_eq!(v(&s, "E2"), Value::Number(target));
            assert_eq!(v(&s, "E3"), Value::Empty);
            assert_eq!(v(&s, "A3"), Value::Number(near));
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(v(&s, "E1"), Value::Empty);
            s.execute("edit.redo", json!({})).unwrap();
            assert_eq!(v(&s, "E2"), Value::Number(target));
            let bytes = crate::io::save_bytes(&s.doc().unwrap().wb, "filter.xlsx").unwrap();
            let (wb, _) = crate::io::open_bytes("filter.xlsx", &bytes).unwrap();
            let sheet = wb.active().unwrap();
            assert_eq!(sheet.value(CellRef::parse("E2").unwrap()), Value::Number(target));
            assert_eq!(sheet.value(CellRef::parse("E3").unwrap()), Value::Empty);
            assert_eq!(sheet.value(CellRef::parse("A3").unwrap()), Value::Number(near));
        }
    }
}

#[test]
fn advanced_filter_numeric_equality_hides_distinct_nearby_numbers() {
    for (target, near) in [(0.0, 5e-13), (1.0, 1.0 + 5e-13), (1e9, 1e9 + 0.0005)] {
        for explicit in [false, true] {
            let mut s = s();
            s.execute("range.setValues", json!({"range": "A1", "values": [["Amount"], [target], [near]]})).unwrap();
            set_equality_criterion(&mut s, target, explicit);
            let result = s.execute("data.advancedFilter", json!({"range": "A1:A3", "criteria": "C1:C2"})).unwrap();
            assert_eq!(result["matched"], 1, "target {target}, explicit equality {explicit}");
            assert!(!s.doc().unwrap().wb.active().unwrap().is_row_hidden(1));
            assert!(s.doc().unwrap().wb.active().unwrap().is_row_hidden(2));
            s.execute("edit.undo", json!({})).unwrap();
            assert!(!s.doc().unwrap().wb.active().unwrap().is_row_hidden(2));
            s.execute("edit.redo", json!({})).unwrap();
            assert!(s.doc().unwrap().wb.active().unwrap().is_row_hidden(2));
            assert_eq!(v(&s, "A3"), Value::Number(near));
        }
    }
}

#[test]
fn advanced_filter_plain_text_number_criterion_is_exact() {
    for (target, near, far) in [(0.0, 5e-13, 5e-12), (1.0, 1.0 + 5e-13, 1.0 + 5e-12), (1e9, 1e9 + 0.0005, 1e9 + 0.005)] {
        let mut s = s();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Amount"], [target], [near], [far]]})).unwrap();
        s.execute("range.setValues", json!({"range": "C1", "values": [["Amount"]]})).unwrap();
        // A leading apostrophe stores the criterion as plain text, with no operator in front of the number.
        s.execute("cell.set", json!({"cell": "C2", "input": format!("'{target}")})).unwrap();
        assert_eq!(v(&s, "C2"), Value::from(format!("{target}")));
        let result = s.execute("data.advancedFilter", json!({"range": "A1:A4", "criteria": "C1:C2"})).unwrap();
        assert_eq!(result["matched"], 1, "target {target}");
        let sheet = s.doc().unwrap().wb.active().unwrap();
        assert!(!sheet.is_row_hidden(1), "target {target} stays visible");
        assert!(sheet.is_row_hidden(2), "{near} is not {target}");
        assert!(sheet.is_row_hidden(3), "{far} is not {target}");
        assert_eq!(v(&s, "A3"), Value::Number(near));
    }
}

#[test]
fn advanced_filter_copy_preserves_cells_beyond_result() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Name", "Score"], ["A", 1], ["B", 2], ["C", 3]]})).unwrap();
    s.execute("range.setValues", json!({"range": "H1", "values": [["Name"], ["B"]]})).unwrap();
    s.execute("cell.set", json!({"cell": "K4", "input": "Keep me"})).unwrap();
    let r = s.execute("data.advancedFilter", json!({"range": "A1:B4", "criteria": "H1:H2", "copyTo": "K1"})).unwrap();
    assert_eq!(r["range"], "K1:L2");
    assert_eq!(v(&s, "K2"), Value::from("B"));
    assert_eq!(v(&s, "K4"), Value::from("Keep me"));
}

#[test]
fn advanced_filter_copy_rejects_overflow_without_mutation() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Name", "Score"], ["A", 1]]})).unwrap();
    s.execute("range.setValues", json!({"range": "H1", "values": [["Name"], ["A"]]})).unwrap();
    for dest in ["XFD1", "K1048576"] {
        s.execute("cell.set", json!({"cell": dest, "input": "Keep me"})).unwrap();
        assert!(s.execute("data.advancedFilter", json!({"range": "A1:B2", "criteria": "H1:H2", "copyTo": dest})).is_err());
        assert_eq!(v(&s, dest), Value::from("Keep me"));
    }
}

#[test]
fn advanced_filter_copy_allows_output_above_source_when_only_old_clear_area_overlaps() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "C4", "values": [["Name", "Score"], ["A", 1], ["B", 2], ["C", 3]]})).unwrap();
    s.execute("range.setValues", json!({"range": "H1", "values": [["Name"], ["A"]]})).unwrap();
    let r = s.execute("data.advancedFilter", json!({"range": "C4:D7", "criteria": "H1:H2", "copyTo": "B1"})).unwrap();
    assert_eq!(r["range"], "B1:C2");
    assert_eq!(v(&s, "C4"), Value::from("Name"));
    assert_eq!(v(&s, "C2"), Value::Number(1.0));
}

#[test]
fn advanced_filter_unique_without_criteria() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Name"], ["A"], ["A"], ["B"]]})).unwrap();
    let r = s.execute("data.advancedFilter", json!({"range": "A1:A4", "copyTo": "C1", "unique": true})).unwrap();
    assert_eq!(r["matched"], 2);
    assert_eq!(r["range"], "C1:C3");
    assert_eq!(v(&s, "C2"), Value::from("A"));
    assert_eq!(v(&s, "C3"), Value::from("B"));
}

#[test]
fn criteria_semantics() {
    use super::criterion_matches as m;
    let t = |x: &str| Value::from(x);
    assert!(m(&Value::Number(150.0), "150", &t(">100")));
    assert!(!m(&Value::Number(50.0), "50", &t(">100")));
    assert!(!m(&t("abc"), "abc", &t(">100")));
    assert!(m(&t("Apple"), "Apple", &t("a")));
    assert!(m(&t("apple pie"), "apple pie", &t("=apple*")));
    assert!(!m(&t("apple pie"), "apple pie", &t("=apple")));
    assert!(m(&Value::Empty, "", &t("=")));
    assert!(m(&t("x"), "x", &t("<>")));
    assert!(m(&Value::Number(5.0), "5", &Value::Number(5.0)));
    assert!(m(&t("b"), "b", &t(">a")));
    assert!(m(&t("x"), "x", &t("<>y")));
}

#[test]
fn consolidate_by_position_and_label() {
    let mut s = s();
    s.execute("home.insertSheet", json!({})).unwrap();
    s.execute("sheet.rename", json!({"name": "East"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1", "values": [["", "Q1", "Q2"], ["Apples", 10, 20], ["Pears", 5, 6]]})).unwrap();
    s.execute("home.insertSheet", json!({})).unwrap();
    s.execute("sheet.rename", json!({"name": "West"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1", "values": [["", "Q2", "Q3"], ["Pears", 1, 2], ["Plums", 7, 8]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    let r = s
        .execute("data.consolidate", json!({"sources": ["East!A1:C3", "West!A1:C3"], "destination": "A1", "topRow": true, "leftColumn": true}))
        .unwrap();
    assert_eq!(r["range"], "A1:D4");
    assert_eq!(v(&s, "Sheet1!B1"), Value::from("Q1"));
    assert_eq!(v(&s, "Sheet1!D1"), Value::from("Q3"));
    assert_eq!(v(&s, "Sheet1!A3"), Value::from("Pears"));
    assert_eq!(n(&s, "Sheet1!C3"), 7.0);
    assert_eq!(n(&s, "Sheet1!D4"), 8.0);
    assert_eq!(v(&s, "Sheet1!B4"), Value::Empty);
    // By position, average.
    let r = s.execute("data.consolidate", json!({"sources": ["East!B2:C3", "West!B2:C3"], "destination": "F1", "function": "average"})).unwrap();
    assert_eq!(r["range"], "F1:G2");
    assert_eq!(n(&s, "Sheet1!F1"), 5.5);
    assert_eq!(n(&s, "Sheet1!G2"), 7.0);
    assert!(s.execute("data.consolidate", json!({"sources": []})).is_err());
    assert!(s.execute("data.consolidate", json!({"sources": ["A1"], "function": "median"})).is_err());
}

#[test]
fn advanced_filter_refuses_a_list_times_criteria_product_over_the_work_limit() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Name"], ["A"]]})).unwrap();
    s.execute("range.setValues", json!({"range": "H1", "values": [["Name"], ["A"]]})).unwrap();
    // A sparse million-row list against 9,999 blank criteria rows would be ~10 billion tests.
    assert!(s.execute("data.advancedFilter", json!({"range": "A2:A1048576", "criteria": "H1:H10000"})).is_err());
}

/// A hundred thousand positional rows take one key lookup each; a tall source and a wide one
/// whose keys would meet in a table of 160 million cells are refused before it is built.
#[test]
fn consolidate_keys_are_indexed_and_the_output_is_bounded() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [[1], [2]]})).unwrap();
    let r = s.execute("data.consolidate", json!({"sources": ["A1:A100000"], "destination": "C1"})).unwrap();
    assert_eq!(r["rows"], 100_000);
    assert_eq!(n(&s, "Sheet1!C2"), 2.0);
    let r = s.execute("data.consolidate", json!({"sources": ["A1:A10000", "A1:XFC1"], "destination": "A1"}));
    assert!(r.unwrap_err().to_string().contains("too large"));
}

/// A destination that starts inside a source on the same sheet is refused before any cell
/// changes, so source values and formulas survive (#3799). A destination outside every source is
/// still accepted, even when the written table then reaches into a source.
#[test]
fn consolidate_refuses_a_destination_that_starts_inside_a_source() {
    let mut s = s();
    s.execute("range.setValues", json!({"range": "A1", "values": [[10, 20]]})).unwrap();
    let r = s.execute("data.consolidate", json!({"sources": ["Sheet1!A1", "Sheet1!B1"], "destination": "A1"}));
    assert!(r.unwrap_err().to_string().contains("overlaps the destination"));
    assert_eq!(n(&s, "Sheet1!A1"), 10.0);
    assert_eq!(n(&s, "Sheet1!B1"), 20.0);
    // Inside a larger source's interior or edge.
    s.execute("range.setValues", json!({"range": "B2", "values": [[10, 20], [30, 40]]})).unwrap();
    assert!(s.execute("data.consolidate", json!({"sources": ["B2:C3"], "destination": "C3"})).is_err());
    assert_eq!(n(&s, "Sheet1!C3"), 40.0);
    // A source formula keeps its formula.
    s.execute("cell.set", json!({"cell": "E1", "input": "=F1*2"})).unwrap();
    s.execute("cell.set", json!({"cell": "F1", "input": "5"})).unwrap();
    assert!(s.execute("data.consolidate", json!({"sources": ["E1"], "destination": "E1"})).is_err());
    let d = s.doc().unwrap();
    let sh = d.wb.sheet(0).unwrap();
    assert!(sh.cell(CellRef::new(0, 4)).and_then(|c| c.formula.as_ref()).is_some());
    // Same address on another sheet, or outside the source: accepted.
    s.execute("home.insertSheet", json!({})).unwrap();
    s.execute("sheet.rename", json!({"name": "Out"})).unwrap();
    let r = s.execute("data.consolidate", json!({"sources": ["Sheet1!A1", "Sheet1!B1"], "destination": "Out!A1"})).unwrap();
    assert_eq!(r["range"], "A1");
    assert_eq!(n(&s, "Out!A1"), 30.0);
    let r = s.execute("data.consolidate", json!({"sources": ["Sheet1!A1", "Sheet1!B1"], "destination": "Sheet1!D1"})).unwrap();
    assert_eq!(r["range"], "D1");
    assert_eq!(n(&s, "Sheet1!D1"), 30.0);
}

#[test]
fn scenario_summary_refuses_a_matrix_over_its_cell_limit() {
    let mut s = s();
    // 200 scenarios of 32 disjoint cells: 6,400 changing cells x 200 scenarios = 1.28 million cells.
    for i in 0..200 {
        let (a, b) = (i * 32 + 1, i * 32 + 32);
        s.execute("data.scenarioAdd", json!({"name": format!("S{i}"), "changing": format!("A{a}:A{b}")})).unwrap();
    }
    assert!(s.execute("data.scenarioSummary", json!({})).is_err());
}

#[test]
fn scenario_summary_counts_result_rows_in_its_cell_limit() {
    let mut s = s();
    // 900 scenarios of one distinct cell each are 810,000 cells; 255 result rows take it past the limit.
    for i in 0..900 {
        s.execute("data.scenarioAdd", json!({"name": format!("S{i}"), "changing": format!("A{}", i + 1)})).unwrap();
    }
    let err = s.execute("data.scenarioSummary", json!({"resultCells": "C1:C255"})).unwrap_err().to_string();
    assert!(err.contains("too many cells"), "{err}");
}

#[test]
fn scenario_summary_precision_as_displayed_rounds_trial_inputs_only() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "0.5"})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A1", "code": "0"})).unwrap();
    s.execute("cell.set", json!({"cell": "B1", "input": "=A1*2"})).unwrap();
    for (name, value) in [("Half", 0.5), ("Fraction", 0.4), ("Negative", -0.6)] {
        s.execute("data.scenarioAdd", json!({"name": name, "changing": "A1", "values": [value]})).unwrap();
    }
    s.execute("formulas.calculationOptions", json!({"precisionAsDisplayed": true})).unwrap();
    let source_values = (n(&s, "A1"), n(&s, "B1"));
    let stored = super::load_scenarios(&s.doc().unwrap().wb);

    s.execute("data.scenarioSummary", json!({"resultCells": "B1"})).unwrap();

    // Trial inputs follow the source format. Existing report formatting and stored values remain.
    assert_eq!((n(&s, "'Scenario Summary'!D7"), n(&s, "'Scenario Summary'!E7"), n(&s, "'Scenario Summary'!F7")), (2.0, 0.0, -2.0));
    assert_eq!((n(&s, "'Scenario Summary'!D5"), n(&s, "'Scenario Summary'!E5"), n(&s, "'Scenario Summary'!F5")), (1.0, 0.0, -1.0));
    assert_eq!((n(&s, "Sheet1!A1"), n(&s, "Sheet1!B1")), source_values);
    assert_eq!(super::load_scenarios(&s.doc().unwrap().wb), stored);
    let d = s.doc().unwrap();
    let source = d.wb.sheet(0).unwrap();
    assert_eq!(source.cell(CellRef::new(0, 1)).unwrap().formula.as_ref().map(|f| f.text.as_str()), Some("A1*2"));
    assert_eq!(d.wb.styles.get(source.style_id(CellRef::new(0, 0))).num_fmt.as_str(), "0");
    let summary = d.wb.sheet(1).unwrap();
    assert!(summary.cell(CellRef::new(6, 3)).unwrap().formula.is_none());
    assert_eq!(d.wb.styles.get(summary.cell(CellRef::new(4, 3)).unwrap().style).num_fmt.as_str(), "0");

    // The summary remains one undoable structural edit.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.sheets.len(), 1);
    assert_eq!(s.doc().unwrap().wb.active().unwrap().name, "Sheet1");
    assert_eq!((n(&s, "A1"), n(&s, "B1")), source_values);
}

#[test]
fn scenario_summary_keeps_full_precision_when_precision_as_displayed_is_off() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "0.5"})).unwrap();
    s.execute("home.numberFormat", json!({"range": "A1", "code": "0"})).unwrap();
    s.execute("cell.set", json!({"cell": "B1", "input": "=A1*2"})).unwrap();
    for (name, value) in [("Half", 0.5), ("Fraction", 0.4), ("Negative", -0.6)] {
        s.execute("data.scenarioAdd", json!({"name": name, "changing": "A1", "values": [value]})).unwrap();
    }

    s.execute("data.scenarioSummary", json!({"resultCells": "B1"})).unwrap();

    assert_eq!((n(&s, "'Scenario Summary'!D7"), n(&s, "'Scenario Summary'!E7"), n(&s, "'Scenario Summary'!F7")), (1.0, 0.8, -1.2));
    assert_eq!((n(&s, "Sheet1!A1"), n(&s, "Sheet1!B1")), (0.5, 1.0));
}

#[test]
fn a_protected_sheet_refuses_replacing_or_deleting_its_scenarios() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "10"})).unwrap();
    s.execute("home.lockCell", json!({"range": "A1", "on": false})).unwrap();
    s.execute("data.scenarioAdd", json!({"name": "High", "changing": "A1", "values": [30]})).unwrap();
    s.execute("data.scenarioAdd", json!({"name": "Low", "changing": "A1", "values": [5]})).unwrap();
    s.execute("review.protectSheet", json!({})).unwrap();
    let e = s.execute("data.scenarioAdd", json!({"name": "High", "changing": "A1", "values": [10], "replace": true})).unwrap_err();
    assert!(e.to_string().contains("protected"), "{e}");
    assert!(s.execute("data.scenarioDelete", json!({"name": "Low"})).is_err());
    let list = s.execute("data.scenarioManager", json!({})).unwrap();
    assert_eq!(list["scenarios"][0]["values"], json!([30]), "{list}");
    assert_eq!(list["scenarios"][1]["name"], "Low", "{list}");
    // Unprotected, both go through.
    s.execute("review.unprotectSheet", json!({})).unwrap();
    s.execute("data.scenarioAdd", json!({"name": "High", "changing": "A1", "values": [10], "replace": true})).unwrap();
    s.execute("data.scenarioDelete", json!({"name": "Low"})).unwrap();
    let list = s.execute("data.scenarioManager", json!({})).unwrap();
    assert_eq!(list["scenarios"].as_array().unwrap().len(), 1, "{list}");
}

#[test]
fn advanced_filter_computed_criteria_on_separate_sheet_matches_excel() {
    let mut s = s();
    s.execute("sheet.rename", json!({"name": "Input Data"})).unwrap();
    s.execute("home.insertSheet", json!({"name": "Rules"})).unwrap();
    s.execute("range.setValues", json!({"sheet": "Input Data", "range": "A1", "values": [["ID", "Score"], [101, 10], [102, 30], [103, 20]]}))
        .unwrap();
    s.execute("range.setValues", json!({"sheet": "Rules", "range": "B2", "values": [[100], [0], [100]]})).unwrap();
    s.execute("cell.set", json!({"sheet": "Rules", "cell": "D1", "input": "Probe"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Input Data"})).unwrap();

    for (formula, expected) in [
        ("=B2>24", vec![102.0]),
        ("=$B2>24", vec![102.0]),
        ("='Input Data'!B2>24", vec![102.0]),
        ("=B$2>24", vec![101.0, 102.0, 103.0]),
        ("=Rules!B2>24", vec![101.0, 102.0, 103.0]),
    ] {
        s.execute("cell.set", json!({"sheet": "Rules", "cell": "D2", "input": formula})).unwrap();
        let r =
            s.execute("data.advancedFilter", json!({"range": "'Input Data'!A1:B4", "criteria": "Rules!D1:D2", "copyTo": "'Input Data'!F1"})).unwrap();
        assert_eq!(r["matched"], expected.len(), "formula {formula}");
        let got: Vec<f64> = (0..expected.len()).map(|i| n(&s, &format!("'Input Data'!F{}", i + 2))).collect();
        assert_eq!(got, expected, "formula {formula}");
    }
}

#[test]
fn consolidate_propagates_source_errors_in_arithmetic_modes() {
    let mut s = s();
    s.execute("cell.set", json!({"cell": "A1", "input": "=NA()"})).unwrap();
    s.execute("cell.set", json!({"cell": "B1", "input": "10"})).unwrap();
    for func in ["sum", "average", "max", "min", "product"] {
        s.execute(
            "data.consolidate",
            json!({"sources": ["Sheet1!A1", "Sheet1!B1"], "destination": "D1", "function": func, "topRow": false, "leftColumn": false}),
        )
        .unwrap();
        assert_eq!(v(&s, "D1"), Value::Error(gridcraft_core::CellError::NA), "function {func} should propagate #N/A");
    }
    s.execute(
        "data.consolidate",
        json!({"sources": ["Sheet1!A1", "Sheet1!B1"], "destination": "D1", "function": "count", "topRow": false, "leftColumn": false}),
    )
    .unwrap();
    assert_eq!(n(&s, "D1"), 2.0);
    s.execute(
        "data.consolidate",
        json!({"sources": ["Sheet1!A1", "Sheet1!B1"], "destination": "D1", "function": "countNums", "topRow": false, "leftColumn": false}),
    )
    .unwrap();
    assert_eq!(n(&s, "D1"), 1.0);

    s.execute("cell.set", json!({"cell": "A2", "input": "=1/0"})).unwrap();
    s.execute("cell.set", json!({"cell": "B2", "input": "0"})).unwrap();
    for func in ["sum", "average", "max", "min", "product"] {
        s.execute(
            "data.consolidate",
            json!({"sources": ["Sheet1!A2", "Sheet1!B2"], "destination": "D2", "function": func, "topRow": false, "leftColumn": false}),
        )
        .unwrap();
        assert_eq!(v(&s, "D2"), Value::Error(gridcraft_core::CellError::Div0), "function {func} should propagate #DIV/0!");
    }
}

#[test]
fn advanced_filter_matches_headers_by_value_not_formatted_display() {
    // Case 1: source text header `Code` formatted `0;0;0;"X"@` displays `XCode`, alongside literal `XCode`.
    let mut s1 = s();
    s1.execute("range.setValues", json!({"range": "A1", "values": [["Code", "XCode", "ID"], [1, 9, 101], [9, 1, 102]]})).unwrap();
    s1.execute("home.numberFormat", json!({"range": "A1", "code": "0;0;0;\"X\"@"})).unwrap();
    s1.execute("cell.set", json!({"cell": "E1", "input": "XCode"})).unwrap();
    s1.execute("cell.set", json!({"cell": "E2", "input": "'=9"})).unwrap();
    let r = s1.execute("data.advancedFilter", json!({"range": "A1:C3", "criteria": "E1:E2", "copyTo": "H1", "unique": false})).unwrap();
    assert_eq!(r["matched"], 1);
    assert_eq!(n(&s1, "J2"), 101.0);

    // Case 2: source numeric header `7` formatted `00` displays `07`, alongside literal `07`.
    let mut s2 = s();
    s2.execute("range.setValues", json!({"range": "A1", "values": [[7, "'07", "ID"], [1, 9, 101], [9, 1, 102]]})).unwrap();
    s2.execute("home.numberFormat", json!({"range": "A1", "code": "00"})).unwrap();
    s2.execute("cell.set", json!({"cell": "E1", "input": "'07"})).unwrap();
    s2.execute("cell.set", json!({"cell": "E2", "input": "'=9"})).unwrap();
    let r = s2.execute("data.advancedFilter", json!({"range": "A1:C3", "criteria": "E1:E2", "copyTo": "H1", "unique": false})).unwrap();
    assert_eq!(r["matched"], 1);
    assert_eq!(n(&s2, "J2"), 101.0);

    // Case 3: criterion text header `Code` formatted `0;0;0;"X"@` displays `XCode`.
    let mut s3 = s();
    s3.execute("range.setValues", json!({"range": "A1", "values": [["Code", "XCode", "ID"], [1, 9, 101], [9, 1, 102]]})).unwrap();
    s3.execute("cell.set", json!({"cell": "E1", "input": "Code"})).unwrap();
    s3.execute("home.numberFormat", json!({"range": "E1", "code": "0;0;0;\"X\"@"})).unwrap();
    s3.execute("cell.set", json!({"cell": "E2", "input": "'=9"})).unwrap();
    let r = s3.execute("data.advancedFilter", json!({"range": "A1:C3", "criteria": "E1:E2", "copyTo": "H1", "unique": false})).unwrap();
    assert_eq!(r["matched"], 1);
    assert_eq!(n(&s3, "J2"), 102.0);

    // Case 4: criterion numeric header `7` formatted `00` displays `07`, alongside source `7` and `07`.
    let mut s4 = s();
    s4.execute("range.setValues", json!({"range": "A1", "values": [[7, "'07", "ID"], [1, 9, 101], [9, 1, 102]]})).unwrap();
    s4.execute("cell.set", json!({"cell": "E1", "input": "7"})).unwrap();
    s4.execute("home.numberFormat", json!({"range": "E1", "code": "00"})).unwrap();
    s4.execute("cell.set", json!({"cell": "E2", "input": "'=9"})).unwrap();
    let r = s4.execute("data.advancedFilter", json!({"range": "A1:C3", "criteria": "E1:E2", "copyTo": "H1", "unique": false})).unwrap();
    assert_eq!(r["matched"], 1);
    assert_eq!(n(&s4, "J2"), 102.0);

    // Case 5: source header `Code` hidden by format `;;;` still matches criterion `Code`.
    let mut s5 = s();
    s5.execute("range.setValues", json!({"range": "A1", "values": [["Code", "ID"], [9, 102]]})).unwrap();
    s5.execute("home.numberFormat", json!({"range": "A1", "code": ";;;"})).unwrap();
    s5.execute("cell.set", json!({"cell": "E1", "input": "Code"})).unwrap();
    s5.execute("cell.set", json!({"cell": "E2", "input": "'=9"})).unwrap();
    let r = s5.execute("data.advancedFilter", json!({"range": "A1:B2", "criteria": "E1:E2", "copyTo": "H1", "unique": false})).unwrap();
    assert_eq!(r["matched"], 1);
    assert_eq!(n(&s5, "I2"), 102.0);

    // Case 6: numeric headers too long for General's 11-character width stay distinct, though
    // both show `1.23457E+11` in a cell.
    let mut s6 = s();
    s6.execute("cell.set", json!({"cell": "A1", "input": "123456789012"})).unwrap();
    s6.execute("cell.set", json!({"cell": "B1", "input": "123456789013"})).unwrap();
    s6.execute("cell.set", json!({"cell": "C1", "input": "ID"})).unwrap();
    s6.execute("range.setValues", json!({"range": "A2", "values": [[9, 1, 101], [1, 9, 102]]})).unwrap();
    s6.execute("cell.set", json!({"cell": "E1", "input": "123456789013"})).unwrap();
    s6.execute("cell.set", json!({"cell": "E2", "input": "'=9"})).unwrap();
    let r = s6.execute("data.advancedFilter", json!({"range": "A1:C3", "criteria": "E1:E2", "copyTo": "H1", "unique": false})).unwrap();
    assert_eq!(r["matched"], 1);
    assert_eq!(n(&s6, "J2"), 102.0);
}

#[test]
fn advanced_filter_unmatched_header_error_shows_display_label() {
    // Date criterion header should report `1/1/2024`, not its serial `45292`.
    let mut s1 = s();
    s1.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10]]})).unwrap();
    s1.execute("cell.set", json!({"cell": "E1", "input": "1/1/2024"})).unwrap();
    s1.execute("cell.set", json!({"cell": "E2", "input": "'=10"})).unwrap();
    let err = s1.execute("data.advancedFilter", json!({"range": "A1:B2", "criteria": "E1:E2"})).unwrap_err().to_string();
    assert!(err.contains("`1/1/2024`"), "{err}");
    assert!(!err.contains("45292"), "{err}");

    // Formatted numeric criterion header reports its displayed text (`07`).
    let mut s2 = s();
    s2.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10]]})).unwrap();
    s2.execute("cell.set", json!({"cell": "E1", "input": "7"})).unwrap();
    s2.execute("home.numberFormat", json!({"range": "E1", "code": "00"})).unwrap();
    s2.execute("cell.set", json!({"cell": "E2", "input": "'=10"})).unwrap();
    let err = s2.execute("data.advancedFilter", json!({"range": "A1:B2", "criteria": "E1:E2"})).unwrap_err().to_string();
    assert!(err.contains("`07`"), "{err}");

    // Format `;;;` hides display text; fall back to the unformatted value (`Missing`).
    let mut s3 = s();
    s3.execute("range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10]]})).unwrap();
    s3.execute("cell.set", json!({"cell": "E1", "input": "Missing"})).unwrap();
    s3.execute("home.numberFormat", json!({"range": "E1", "code": ";;;"})).unwrap();
    s3.execute("cell.set", json!({"cell": "E2", "input": "'=10"})).unwrap();
    let err = s3.execute("data.advancedFilter", json!({"range": "A1:B2", "criteria": "E1:E2"})).unwrap_err().to_string();
    assert!(err.contains("`Missing`"), "{err}");
}
