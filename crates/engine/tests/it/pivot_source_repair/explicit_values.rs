//! Generated reports with recorded source and calculated values, including imported names.
use super::*;
use gridcraft_engine::model::PivotValueOrigin;

/// Compare a modern native copy with the same report saved without origins by the caller.
pub(super) fn assert_column_dropped(original: &mut Session, parameter: &str) {
    let mut s = legacy_integrity::native(original, false);
    let before = s.doc().unwrap().wb.clone();
    let pt = &before.active().unwrap().pivots[0];
    let column = &pt.values[1];
    assert_eq!(column.origin, PivotValueOrigin::Source);
    assert_eq!(column.source_col, pt.calculated_fields[0].name);
    assert_eq!(value(&s, "I13"), Value::Number(30.0));

    let mut params = json!({"pivot":"Repair1"});
    params[parameter] = json!(REPAIRED_SOURCE);
    let repaired = s.execute("pivot.changeSource", params).unwrap();
    assert_eq!(repaired["dropped"], json!([column.source_col]));
    assert_eq!(pivot_source(&s, "Repair1"), REPAIRED_SOURCE);
    assert_report(&s, "H13");
    assert_eq!(value(&s, "I13"), Value::Empty);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0], *pt);
    assert_eq!(value(&s, "I13"), Value::Number(30.0));
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(value(&s, "I13"), Value::Empty);
    let mut s = reopen(&mut s);
    s.execute("cell.set", json!({"cell":"C2","input":"19"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    let restored = &s.doc().unwrap().wb.active().unwrap().pivots[0];
    assert_eq!(restored.calculated_fields, pt.calculated_fields);
    assert_eq!(restored.values.len(), 1);
    assert_eq!(value(&s, "H13"), Value::Number(42.0));
    assert_eq!(value(&s, "I13"), Value::Empty);
}

/// Simulate an imported calculation whose displayed name includes both outer spaces.
fn padded() -> Session {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Margin","formula":"=Amount*0.5"})).unwrap();
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    let pt = &mut wb.sheet_mut(0).unwrap().pivots[0];
    pt.calculated_fields[0].name = " Margin ".into();
    pt.values[1].source_col = " Margin ".into();
    reopen(&mut s)
}

#[test]
fn padded_calculation_survives_repair_and_xlsx_refresh() {
    let mut s = padded();
    let pt = &s.doc().unwrap().wb.active().unwrap().pivots[0];
    assert_eq!(pt.values[1].origin, PivotValueOrigin::Calculated);
    assert_eq!(pt.values[1].source_col, " Margin ");
    assert_eq!(pt.calculated_fields[0].name, " Margin ");
    s.execute("cell.set", json!({"cell":"C2","input":"19"})).unwrap();
    let repair = s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE})).unwrap();
    assert_eq!(repair["dropped"], json!([]));
    assert_eq!(value(&s, "H6"), Value::Number(21.0));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(21.0));
    let mut s = reopen(&mut s);
    s.execute("cell.set", json!({"cell":"C2","input":"25"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(24.0));
}

#[test]
fn refresh_distinguishes_padded_calculation_from_unpadded_neighbour() {
    let mut s = padded();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Margin","formula":"=Amount*2"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
    assert_eq!(value(&s, "I6"), Value::Number(80.0));
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Difference","formula":"=Margin-' Margin '"})).unwrap();
    assert_eq!(value(&s, "J6"), Value::Number(60.0));
    let mut s = reopen(&mut s);
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","range":REPAIRED_SOURCE})).unwrap();
    s.execute("cell.set", json!({"cell":"C2","input":"19"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(21.0));
    assert_eq!(value(&s, "I6"), Value::Number(84.0));
    assert_eq!(value(&s, "J6"), Value::Number(63.0));
}

#[test]
fn a_calculation_can_depend_on_a_padded_field() {
    let mut s = padded();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"=' Margin '*3"})).unwrap();
    assert_eq!(value(&s, "I6"), Value::Number(60.0));
    let mut s = reopen(&mut s);
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE})).unwrap();
    assert_eq!(value(&s, "I6"), Value::Number(60.0));
    let mut s = reopen(&mut s);
    s.execute("cell.set", json!({"cell":"C2","input":"19"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "I6"), Value::Number(63.0));
}

#[test]
fn padded_calculated_dependencies_cannot_hide_a_cycle() {
    for indirect in [false, true] {
        let mut s = padded();
        let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let pt = &mut wb.sheet_mut(0).unwrap().pivots[0];
        // No selected calculation can trigger an unrelated value identity error.
        pt.values.pop().unwrap();
        pt.calculated_fields[0].formula = if indirect { "=Bonus" } else { "=' Margin '" }.into();
        if indirect {
            pt.calculated_fields.push(gridcraft_engine::model::PivotCalcField { name: "Bonus".into(), formula: "=' Margin '*2".into() });
        }
        let mut s = reopen(&mut s);
        rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "refers to itself");
    }
}

#[test]
fn an_unmatched_calculated_value_cannot_disappear_on_export() {
    let mut s = padded();
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().pivots[0].calculated_fields[0].name = "Margin".into();
    let mut s = legacy_integrity::native(&mut s, false);
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "cannot identify calculated field");
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "calculated field");
    assert_eq!(value(&s, "H6"), Value::Number(20.0));
}

/// A selection can still distinguish these names in a native report. XLSX cannot.
#[test]
fn xlsx_must_not_collapse_two_calculations_with_different_results() {
    for (first, second) in [("Écart", "écart"), (" Écart ", " écart ")] {
        let mut s = padded();
        let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let pt = &mut wb.sheet_mut(0).unwrap().pivots[0];
        pt.calculated_fields[0].name = first.into();
        pt.calculated_fields.push(gridcraft_engine::model::PivotCalcField { name: second.into(), formula: "=Amount*2".into() });
        pt.values[1].source_col = second.into();
        let mut s = legacy_integrity::native(&mut s, false);
        s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
        assert_eq!(value(&s, "H6"), Value::Number(80.0));
        rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "same XLSX name");
        rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "same XLSX name");
        assert_eq!(value(&s, "H6"), Value::Number(80.0));
    }
}

/// A header edit can give an existing calculation and a source field the same name.
fn renamed_header(header: &str, formula: &str) -> Session {
    let mut s = padded();
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().pivots[0].values.pop().unwrap();
    s.execute("range.setValues", json!({"range":"D1","parse":false,"values":[[header],[10],[20]]})).unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":formula})).unwrap();
    s
}

#[test]
fn refresh_keeps_a_source_reference_when_a_padded_calculation_shares_the_header() {
    let mut s = renamed_header(" Margin ", "=Margin");
    assert_eq!(value(&s, "H6"), Value::Number(30.0));
    s.execute("cell.set", json!({"cell":"D2","input":"15"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(35.0));
}

#[test]
fn xlsx_must_not_redirect_a_source_reference_to_a_padded_calculation() {
    let mut s = renamed_header("Margin", "=' Margin '*2");
    assert_eq!(value(&s, "H6"), Value::Number(60.0));
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "XLSX formula reference");
}

/// A non-exact spelling in a saved formula used to resolve to the unpadded calculation.
#[test]
fn a_non_exact_spelling_keeps_the_unpadded_dependency() {
    let mut s = padded();
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().pivots[0].values.pop().unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Margin","formula":"=Amount*2","values":false})).unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"='Margin '*3"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(240.0));
    let mut s = reopen(&mut s);
    s.execute("cell.set", json!({"cell":"C2","input":"19"})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(252.0));
}

#[test]
fn repair_cannot_replace_formula_columns_with_a_calculation_or_literal() {
    let mut alias = renamed_header("Margin", "=Margin");
    assert_eq!(value(&alias, "H6"), Value::Number(30.0));
    rejects_without_edit(&mut alias, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "change the meaning");
    assert_eq!(pivot_source(&alias, "Repair1"), OLD_SOURCE);
    assert_eq!(value(&alias, "H6"), Value::Number(30.0));

    let mut boolean = source();
    boolean.execute("range.setValues", json!({"range":"D1","parse":false,"values":[["TRUE"],[7],[8]]})).unwrap();
    add_report(&mut boolean, OLD_SOURCE, "Repair1", "F3");
    boolean.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Profit","formula":"=TRUE*2"})).unwrap();
    assert_eq!(value(&boolean, "H6"), Value::Number(30.0));
    rejects_without_edit(&mut boolean, "pivot.changeSource", json!({"pivot":"Repair1","range":REPAIRED_SOURCE}), "change the meaning");
    assert_eq!(value(&boolean, "H6"), Value::Number(30.0));
}

#[test]
fn repair_does_not_combine_distinct_source_values() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range":"A1","parse":false,"values":[["Month","Fee"," Fee "],["Jan",10,100],["Feb",20,200]]})).unwrap();
    s.execute("range.setValues", json!({"range":"A8","parse":false,"values":[["Month","Fee"],["Jan",10],["Feb",20]]})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Fee"," Fee "]}),
    )
    .unwrap();
    assert_eq!((value(&s, "G6"), value(&s, "H6")), (Value::Number(30.0), Value::Number(300.0)));
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"}), "same");
    assert_eq!((value(&s, "G6"), value(&s, "H6")), (Value::Number(30.0), Value::Number(300.0)));
}

#[test]
fn repair_does_not_combine_distinct_source_values_after_a_header_rename() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range":"A1","parse":false,"values":[["Month","Fee"," Fee "],["Jan",10,100],["Feb",20,200]]})).unwrap();
    s.execute("range.setValues", json!({"range":"A8","parse":false,"values":[["Month","Fee"],["Jan",10],["Feb",20]]})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Fee"," Fee "]}),
    )
    .unwrap();
    s.execute("cell.set", json!({"cell":"C1","input":"Renamed"})).unwrap();
    assert_eq!((value(&s, "G6"), value(&s, "H6")), (Value::Number(30.0), Value::Number(300.0)));
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"}), "same");
}

#[test]
fn repair_does_not_combine_a_value_and_a_distinct_calculated_input() {
    for rename in [false, true] {
        let mut s = report_with_a_distinct_calculated_input();
        if rename {
            s.execute("cell.set", json!({"cell":"B1","input":"Renamed"})).unwrap();
        }
        assert_eq!((value(&s, "G6"), value(&s, "H6")), (Value::Number(30.0), Value::Number(300.0)));
        let message = if rename { "Fee" } else { "same" };
        rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"}), message);
    }
}

fn report_with_a_distinct_calculated_input() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range":"A1","parse":false,"values":[["Month"," Fee ","Fee"],["Jan",100,10],["Feb",200,20]]})).unwrap();
    s.execute("range.setValues", json!({"range":"A8","parse":false,"values":[["Month","Fee"],["Jan",10],["Feb",20]]})).unwrap();
    s.execute("insert.pivotTable", json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Fee"]}))
        .unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"=' Fee '"})).unwrap();
    s
}

#[test]
fn repair_refuses_to_combine_row_and_column_labels() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range":"A1","parse":false,"values":[["Month"," Month ","Fee"],["Jan","X",10],["Jan","Y",20]]})).unwrap();
    s.execute("range.setValues", json!({"range":"A8","parse":false,"values":[["Month","Fee"],["Jan",10],["Feb",20]]})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"columns":[" Month "],"values":["Fee"]}),
    )
    .unwrap();
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"}), "same XLSX source field");
}

#[test]
fn repeated_repair_retains_a_measure_and_formula_on_the_same_column() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range":"A1","parse":false,"values":[["Month"," Fee "],["Jan",10],["Feb",20]]})).unwrap();
    for (row, a, b) in [(8, 11, 21), (15, 12, 22)] {
        s.execute("range.setValues", json!({"range":format!("A{row}"),"parse":false,"values":[["Month","Fee"],["Jan",a],["Feb",b]]})).unwrap();
    }
    s.execute("range.setValues", json!({"range":"A22","parse":false,"values":[["Month","Fee"," Fee "],["Jan",13,130],["Feb",23,230]]})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$B$3","destination":"Sheet1!F3","rows":["Month"],"values":[" Fee "]}),
    )
    .unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"=Fee"})).unwrap();
    for (source, total) in [("Sheet1!$A$8:$B$10", 32.0), ("Sheet1!$A$15:$B$17", 34.0), ("Sheet1!$A$22:$C$24", 36.0)] {
        let changed = s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":source})).unwrap();
        assert_eq!(changed["dropped"], json!([]));
        assert_eq!((value(&s, "G6"), value(&s, "H6")), (Value::Number(total), Value::Number(total)));
        if total == 32.0 {
            s.execute("pivot.addField", json!({"pivot":"Repair1","area":"values","field":"Fee","func":"count"})).unwrap();
        } else {
            assert_eq!(value(&s, "I6"), Value::Number(2.0));
        }
    }
}

#[test]
fn repair_does_not_combine_a_measure_with_a_distinct_filter() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range":"A1","parse":false,"values":[["Month","Fee"," Fee "],["Jan",10,100],["Feb",20,200]]})).unwrap();
    s.execute("range.setValues", json!({"range":"A8","parse":false,"values":[["Month","Fee"],["Jan",10],["Feb",20]]})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":[" Fee "]}),
    )
    .unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"}), "same");
}

#[test]
fn clearing_a_filter_prefers_its_exact_stored_header_over_an_alias() {
    let mut s = source();
    s.execute("range.setValues", json!({"range":"B1","parse":false,"values":[[" Status "],["Open"],["Closed"]]})).unwrap();
    s.execute("range.setValues", json!({"range":"D1","parse":false,"values":[["Status"],["Closed"],["Open"]]})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":OLD_SOURCE,"destination":"Sheet1!F3","rows":["Month"],"filters":[" Status ","Status"],"values":["Amount"]}),
    )
    .unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Status","selected":["Open"]})).unwrap();
    s.execute("cell.set", json!({"cell":"B1","input":"Other"})).unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Status","selected":null})).unwrap();
    let filters = &s.doc().unwrap().wb.active().unwrap().pivots[0].filters;
    assert_eq!(filters[1].source_col, "Status");
    assert_eq!(filters[1].selected, None);
}

fn last_grand_total(s: &Session) -> Value {
    let sheet = s.doc().unwrap().wb.active().unwrap();
    sheet.value(sheet.pivots[0].last_range.unwrap().end)
}

#[test]
fn repaired_filter_keeps_the_same_column_with_or_without_xlsx_reopen() {
    let mut native = Session::new();
    native.new_workbook();
    native.execute("range.setValues", json!({"range":"A1","parse":false,"values":[["Month"," Fee "],["Jan",10],["Feb",20]]})).unwrap();
    native.execute("range.setValues", json!({"range":"A8","parse":false,"values":[["Month","Fee"],["Jan",10],["Feb",20]]})).unwrap();
    native.execute("range.setValues", json!({"range":"A15","parse":false,"values":[["Month","Fee"," Fee "],["Jan",10,20],["Feb",20,10]]})).unwrap();
    native
        .execute(
            "insert.pivotTable",
            json!({"name":"Repair1","source":"Sheet1!$A$1:$B$3","destination":"Sheet1!F3","rows":["Month"],"values":[" Fee "],"filters":[" Fee "]}),
        )
        .unwrap();
    native.execute("pivot.filter", json!({"pivot":"Repair1","field":" Fee ","selected":["10"]})).unwrap();
    native.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"})).unwrap();
    assert_eq!(last_grand_total(&native), Value::Number(10.0));

    let reopened = reopen(&mut native);
    for mut session in [native, reopened] {
        let changed = session.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$15:$C$17"})).unwrap();
        assert_eq!(changed["dropped"], json!([]));
        assert_eq!(last_grand_total(&session), Value::Number(10.0));
        let report = &session.doc().unwrap().wb.active().unwrap().pivots[0];
        assert_eq!(report.filters[0].source_col, "Fee");
        assert_eq!(report.values[0].source_col, "Fee");
        session.execute("edit.undo", json!({})).unwrap();
        assert_eq!(pivot_source(&session, "Repair1"), "Sheet1!$A$8:$B$10");
        session.execute("edit.redo", json!({})).unwrap();
        assert_eq!(last_grand_total(&session), Value::Number(10.0));
    }
}

#[test]
fn repaired_formatted_header_keeps_the_same_filter_after_xlsx_reopen() {
    let mut native = Session::new();
    native.new_workbook();
    for row in [1, 8] {
        native
            .execute(
                "range.setValues",
                json!({"range":format!("A{row}"),"parse":false,"values":[["Month","Fee","Amount"],["Jan",10,100],["Feb",20,200]]}),
            )
            .unwrap();
    }
    native
        .execute(
            "range.setValues",
            json!({"range":"A15","parse":false,"values":[["Month","Fee","Amount"," Fee "],["Jan",10,100,20],["Feb",20,200,10]]}),
        )
        .unwrap();
    native.execute("home.numberFormat", json!({"range":"B8","code":r#"0;0;0;" "@" ""#})).unwrap();
    native
        .execute(
            "insert.pivotTable",
            json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Amount"],"filters":["Fee"]}),
        )
        .unwrap();
    native.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    native.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$C$10"})).unwrap();
    let reopened = reopen(&mut native);
    let totals = [native, reopened].map(|mut session| {
        let changed = session.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$15:$D$17"})).unwrap();
        assert_eq!(changed["dropped"], json!([]));
        last_grand_total(&session)
    });
    assert_eq!(totals, [Value::Number(100.0), Value::Number(100.0)]);
}

#[test]
fn accepted_quoted_formula_binding_survives_a_second_repair() {
    for (old_header, header, renamed) in [(" Fee ", "Fee", false), (" F'ee ", "F'ee", false), (" Fee ", "Fee", true)] {
        let mut s = Session::new();
        s.new_workbook();
        for (row, label, first, second) in [(1, old_header, 10, 20), (8, header, 11, 21), (15, header, 12, 22)] {
            s.execute("range.setValues", json!({"range":format!("A{row}"),"parse":false,"values":[["Month",label],["Jan",first],["Feb",second]]}))
                .unwrap();
        }
        s.execute(
            "insert.pivotTable",
            json!({"name":"Repair1","source":"Sheet1!$A$1:$B$3","destination":"Sheet1!F3","rows":["Month"],"values":[old_header]}),
        )
        .unwrap();
        let quoted = format!("'{}'", old_header.replace('\'', "''"));
        let formula = format!(r#"=IF("{quoted}"="{quoted}",{quoted},0)"#);
        s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":formula})).unwrap();
        assert_eq!(last_grand_total(&s), Value::Number(30.0));
        if renamed {
            s.execute("range.setValues", json!({"range":"B1","parse":false,"values":[[header]]})).unwrap();
        }

        s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"})).unwrap();
        assert_eq!(last_grand_total(&s), Value::Number(32.0));
        let reopened = reopen(&mut s);
        for mut session in [s, reopened] {
            session.execute("pivot.changeSource", json!({"pivot":"Repair1","range":"Sheet1!$A$15:$B$17"})).unwrap();
            assert_eq!(last_grand_total(&session), Value::Number(34.0));
            let report = &session.doc().unwrap().wb.active().unwrap().pivots[0];
            assert_eq!(report.values[0].source_col, header);
            assert!(report.calculated_fields[0].formula.contains(&format!(r#""{quoted}"="{quoted}""#)));
        }
    }
}

#[test]
fn renamed_measure_cannot_join_a_distinct_filter_through_a_fallback() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range":"A1","parse":false,"values":[["Month","Fee"," Fee "],["Jan",10,100],["Feb",20,200]]})).unwrap();
    s.execute("range.setValues", json!({"range":"A8","parse":false,"values":[["Month","Fee"],["Jan",10],["Feb",20]]})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":[" Fee "],"filters":["Fee"]}),
    )
    .unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    s.execute("cell.set", json!({"cell":"C1","input":"Renamed"})).unwrap();
    assert_eq!(last_grand_total(&s), Value::Number(100.0));
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"}), "same");
    assert_eq!(last_grand_total(&s), Value::Number(100.0));
}

#[test]
fn clearing_exact_page_filter_next_to_an_axis_alias_keeps_it_in_place() {
    let mut s = source();
    s.execute("range.setValues", json!({"range":"B1","parse":false,"values":[[" Status "],["Open"],["Closed"]]})).unwrap();
    s.execute("range.setValues", json!({"range":"D1","parse":false,"values":[["Status"],["Closed"],["Open"]]})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":OLD_SOURCE,"destination":"Sheet1!F3","rows":[" Status "],"filters":["Status"],"values":["Amount"]}),
    )
    .unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Status","selected":["Open"]})).unwrap();
    s.execute("cell.set", json!({"cell":"B1","input":"Other"})).unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Status","selected":null})).unwrap();
    let report = &s.doc().unwrap().wb.active().unwrap().pivots[0];
    assert_eq!(report.filters.len(), 1);
    assert_eq!(report.filters[0].source_col, "Status");
    assert_eq!(report.filters[0].selected, None);
}

#[test]
fn renamed_filter_cannot_join_a_distinct_calculated_input_through_a_fallback() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range":"A1","parse":false,"values":[["Month"," Fee ","Fee"],["Jan",10,20],["Feb",20,10]]})).unwrap();
    s.execute("range.setValues", json!({"range":"A8","parse":false,"values":[["Month","Fee"],["Jan",10],["Feb",20]]})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Month"],"filters":["Fee"]}),
    )
    .unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"=' Fee '"})).unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    s.execute("cell.set", json!({"cell":"C1","input":"Renamed"})).unwrap();
    assert_eq!(last_grand_total(&s), Value::Number(20.0));
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"}), "same");
    assert_eq!(last_grand_total(&s), Value::Number(20.0));
}

#[test]
fn renamed_quoted_formula_header_cannot_join_a_distinct_filter() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range":"A1","parse":false,"values":[["Month","Fee"," Fee "],["Jan",10,20],["Feb",20,10]]})).unwrap();
    s.execute("range.setValues", json!({"range":"A8","parse":false,"values":[["Month"," Fee "],["Jan",20],["Feb",10]]})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Month"],"filters":[" Fee "]}),
    )
    .unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"='Fee'"})).unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":" Fee ","selected":["10"]})).unwrap();
    s.execute("cell.set", json!({"cell":"B1","input":"Renamed"})).unwrap();
    assert_eq!(last_grand_total(&s), Value::Number(20.0));
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"}), "same");
    assert_eq!(last_grand_total(&s), Value::Number(20.0));
}

#[test]
fn quoted_binding_survives_repair_at_the_formula_length_limit() {
    let mut s = report_with_a_long_quoted_binding(8181);
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"})).unwrap();
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$15:$B$17"})).unwrap();
    assert_eq!(last_grand_total(&s), Value::Number(34.0));
}

#[test]
fn repair_rejects_a_rewritten_formula_that_exceeds_the_length_limit() {
    let mut s = report_with_a_long_quoted_binding(8182);
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"}), "too long");
    assert_eq!(pivot_source(&s, "Repair1"), "Sheet1!$A$1:$B$3");
}

fn report_with_a_long_quoted_binding(padding: usize) -> Session {
    let mut s = Session::new();
    s.new_workbook();
    for (row, label, first, second) in [(1, " Fee ", 10, 20), (8, "  Fee  ", 11, 21), (15, "  Fee  ", 12, 22)] {
        s.execute("range.setValues", json!({"range":format!("A{row}"),"parse":false,"values":[["Month",label],["Jan",first],["Feb",second]]}))
            .unwrap();
    }
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$B$3","destination":"Sheet1!F3","rows":["Month"],"values":[" Fee "]}),
    )
    .unwrap();
    let formula = format!("=' Fee '{}+0", " ".repeat(padding));
    assert_eq!(formula.len(), padding + 10);
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":formula})).unwrap();
    s
}

#[test]
fn canonicalizing_an_axis_cannot_redirect_its_xlsx_cache_field() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range":"A1","parse":false,"values":[["Month","Fee","Amount"],["Jan","A",10],["Feb","B",20]]})).unwrap();
    s.execute(
        "range.setValues",
        json!({"range":"A8","parse":false,"values":[["Month","Fee","Amount"," Fee "],["Jan","A",10,"X"],["Feb","B",20,"Y"]]}),
    )
    .unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Fee"],"values":["Amount"]}),
    )
    .unwrap();
    s.execute("home.numberFormat", json!({"range":"B8","code":r#"0;0;0;" "@" ""#})).unwrap();
    s.execute("home.numberFormat", json!({"range":"D8","code":r#"0;0;0;"Prefix "@"#})).unwrap();
    let changed = s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$D$10"})).unwrap();
    assert_eq!(changed["dropped"], json!([]));
    let mut reopened = reopen(&mut s);
    reopened.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    for session in [s, reopened] {
        let report = &session.doc().unwrap().wb.active().unwrap().pivots[0];
        assert_eq!(report.rows[0].source_col, "Fee");
        assert_eq!([value(&session, "F4"), value(&session, "F5")], [Value::text("A"), Value::text("B")]);
        assert_eq!(last_grand_total(&session), Value::Number(30.0));
    }
}

#[test]
fn repaired_axes_remap_active_sort_scopes_without_reviving_stale_ones() {
    use gridcraft_engine::model::PivotScopeItem;

    for active in [false, true] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute(
            "range.setValues",
            json!({"range":"A1","parse":false,"values":[["Month","Product"," Product ","Amount"],
            ["North","Apples","Apples",5],["North","Pears","Pears",95],["South","Apples","Apples",20],["South","Pears","Pears",1]]}),
        )
        .unwrap();
        s.execute(
            "range.setValues",
            json!({"range":"A8","parse":false,"values":[["Month","Product","Amount"],
            ["North","Apples",5],["North","Pears",95],["South","Apples",20],["South","Pears",1]]}),
        )
        .unwrap();
        s.execute(
            "insert.pivotTable",
            json!({"name":"Repair1","source":"Sheet1!$A$1:$D$5","destination":"Sheet1!F3","rows":["Month"],
            "columns":["Product"," Product "],"values":["Amount"]}),
        )
        .unwrap();
        s.execute("pivot.sort", json!({"pivot":"Repair1","field":"Month","order":"desc","by":"Sum of Amount"})).unwrap();
        let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        wb.sheet_mut(0).unwrap().pivots[0].rows[0].sort_scope = vec![PivotScopeItem {
            source_col: if active { " Product ".into() } else { "Product".into() },
            item: "Apples".into(),
            ..Default::default()
        }];
        s.execute("pivot.removeField", json!({"pivot":"Repair1","area":"columns","field":"Product"})).unwrap();

        let reopened = reopen(&mut s);
        let expected = if active { ["South", "North"] } else { ["North", "South"] };
        for mut session in [s, reopened] {
            session.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$C$12"})).unwrap();
            let sheet = session.doc().unwrap().wb.active().unwrap();
            let order: Vec<_> = (0..16).map(|r| sheet.value(CellRef::new(r, 5)).display()).filter(|s| s == "North" || s == "South").collect();
            assert_eq!(order, expected);
        }
    }
}

fn report_filtered_by_status() -> Session {
    let mut s = source();
    s.execute("cell.set", json!({"cell":"B3","input":"Closed"})).unwrap();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Status","selected":["Open"]})).unwrap();
    s
}

#[test]
fn replacement_filter_remains_editable_with_the_canonical_header() {
    let mut s = report_filtered_by_status();
    s.execute(
        "range.setValues",
        json!({"range":"A8","parse":false,"values":[["Month"," Status ","Amount"],["2026-01","Open",17],["2026-02","Closed",23]]}),
    )
    .unwrap();
    let changed = s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$C$10"})).unwrap();
    assert_eq!(changed["dropped"], json!([]));
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Status","selected":null})).unwrap();
    assert!(s.doc().unwrap().wb.active().unwrap().pivots[0].filters.iter().all(|f| f.selected.is_none()));
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Status","selected":["Closed"]})).unwrap();
    let filters = &s.doc().unwrap().wb.active().unwrap().pivots[0].filters;
    assert_eq!(filters.len(), 1);
    assert_eq!(filters[0].selected, Some(vec!["Closed".into()]));
    let mut reopened = reopen(&mut s);
    assert_eq!(reopened.doc().unwrap().wb.active().unwrap().pivots[0].filters.len(), 1);
    reopened.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
}

#[test]
fn ambiguous_replacement_header_does_not_drop_the_filter() {
    let mut s = report_filtered_by_status();
    s.execute(
        "range.setValues",
        json!({"range":"A8","parse":false,"values":[
            ["Month"," Status","Status ","Amount"],["2026-01","Open","Closed",17],["2026-02","Closed","Open",23]
        ]}),
    )
    .unwrap();
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$D$10"}), "matches several source headers");
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].filters[0].selected, Some(vec!["Open".into()]));
}

#[test]
fn xlsx_cache_accepts_the_limit_and_rejects_an_extra_calculated_field() {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Profit","formula":"=Amount*2"})).unwrap();
    let mut headers: Vec<String> = vec!["Month".into(), "Status".into(), "Amount".into()];
    headers.extend((4..=16_384).map(|i| format!("Field{i}")));
    s.execute("range.setValues", json!({"range":"A8","parse":false,"values":[headers]})).unwrap();
    s.execute("range.setValues", json!({"range":"A9","parse":false,"values":[["Jan","Open",7]]})).unwrap();
    let oversize = "Sheet1!$A$8:$XFD$9";
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":oversize}), "fields");
    assert_eq!(pivot_source(&s, "Repair1"), OLD_SOURCE);

    let limit = "Sheet1!$A$8:$XFC$9";
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","range":limit})).unwrap();
    let mut reopened = reopen(&mut s);
    reopened.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    let pt = &reopened.doc().unwrap().wb.active().unwrap().pivots[0];
    assert_eq!(pt.calculated_fields[0].name, "Profit");
    assert_eq!(pt.values[1].source_col, "Profit");

    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().pivots[0].source = oversize.into();
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "fields");
}

#[test]
fn filter_added_after_repair_keeps_the_same_column_after_xlsx_reopen() {
    let mut native = Session::new();
    native.new_workbook();
    for row in [1, 8] {
        native
            .execute(
                "range.setValues",
                json!({"range":format!("A{row}"),"parse":false,"values":[["Month","Fee","Amount"],["Jan",10,100],["Feb",20,200]]}),
            )
            .unwrap();
    }
    native
        .execute(
            "range.setValues",
            json!({"range":"A15","parse":false,"values":[["Month","Fee","Amount"," Fee "],["Jan",10,100,20],["Feb",20,200,10]]}),
        )
        .unwrap();
    native.execute("home.numberFormat", json!({"range":"B8","code":r#"0;0;0;" "@" ""#})).unwrap();
    native
        .execute(
            "insert.pivotTable",
            json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Fee"]}),
        )
        .unwrap();
    native.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$C$10"})).unwrap();
    native.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    let reopened = reopen(&mut native);
    let selections = [native, reopened].map(|mut session| {
        let changed = session.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$15:$D$17"})).unwrap();
        assert_eq!(changed["dropped"], json!([]));
        let sheet = session.doc().unwrap().wb.active().unwrap();
        let end = sheet.pivots[0].last_range.unwrap().end;
        (sheet.value(CellRef::new(end.row - 1, end.col - 1)), last_grand_total(&session))
    });
    let expected = (Value::text("Jan"), Value::Number(10.0));
    assert_eq!(selections, [expected.clone(), expected]);
}

#[test]
fn field_list_keeps_the_displayed_name_and_the_active_filter_area() {
    let mut native = Session::new();
    native.new_workbook();
    for row in [1, 8] {
        native
            .execute(
                "range.setValues",
                json!({"range":format!("A{row}"),"parse":false,"values":[["Month","Fee","Amount"],["Jan",10,100],["Feb",20,200]]}),
            )
            .unwrap();
    }
    native
        .execute(
            "range.setValues",
            json!({"range":"A15","parse":false,"values":[["Month","Fee","Amount"," Fee "],["Jan",10,100,20],["Feb",20,200,10]]}),
        )
        .unwrap();
    native.execute("home.numberFormat", json!({"range":"B8","code":r#"0;0;0;" "@" ""#})).unwrap();
    native
        .execute(
            "insert.pivotTable",
            json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Amount"],"filters":["Fee"]}),
        )
        .unwrap();
    native.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    native.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$C$10"})).unwrap();
    let reopened = reopen(&mut native);
    for mut session in [native, reopened] {
        let fields = session.execute("pivot.fields", json!({"pivot":"Repair1"})).unwrap();
        assert_eq!(fields["fields"][1]["name"], " Fee ");
        assert_eq!(fields["fields"][1]["areas"], json!(["filters"]));
    }
}

#[test]
fn measure_added_after_repair_keeps_the_formatted_column() {
    for round_trip in [false, true] {
        assert_added_measure_keeps_its_column(round_trip);
    }
}

fn assert_added_measure_keeps_its_column(round_trip: bool) {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range":"A1","parse":false,"values":[["Month"," Fee "],["Jan",10],["Feb",20]]})).unwrap();
    for (row, a, b) in [(8, 11, 21), (15, 12, 22)] {
        s.execute("range.setValues", json!({"range":format!("A{row}"),"parse":false,"values":[["Month","Fee"],["Jan",a],["Feb",b]]})).unwrap();
    }
    s.execute("range.setValues", json!({"range":"A22","parse":false,"values":[["Month","Fee"," Fee "],["Jan",13,130],["Feb",23,230]]})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$B$3","destination":"Sheet1!F3","rows":["Month"],"values":[" Fee "]}),
    )
    .unwrap();
    s.execute("home.numberFormat", json!({"range":"B8","code":r#"0;0;0;" "@" ""#})).unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"=Fee"})).unwrap();
    for (source, total) in [("Sheet1!$A$8:$B$10", 32.0), ("Sheet1!$A$15:$B$17", 34.0), ("Sheet1!$A$22:$C$24", 36.0)] {
        let changed = s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":source})).unwrap();
        assert_eq!(changed["dropped"], json!([]));
        assert_eq!((value(&s, "G6"), value(&s, "H6")), (Value::Number(total), Value::Number(total)));
        if total == 32.0 {
            s.execute("pivot.addField", json!({"pivot":"Repair1","area":"values","field":"Fee","func":"count"})).unwrap();
            if round_trip {
                s = reopen(&mut s);
            }
        } else {
            assert_eq!(value(&s, "I6"), Value::Number(2.0));
        }
    }
}

#[test]
fn formatted_source_can_add_a_second_measure_before_its_first_repair() {
    let mut s = Session::new();
    s.new_workbook();
    for (row, first, second) in [(1, 10, 20), (8, 11, 21)] {
        s.execute("range.setValues", json!({"range":format!("A{row}"),"parse":false,"values":[["Month","Fee"],["Jan",first],["Feb",second]]}))
            .unwrap();
    }
    s.execute("home.numberFormat", json!({"range":"B1","code":r#"0;0;0;" "@" ""#})).unwrap();
    s.execute("insert.pivotTable", json!({"name":"Repair1","source":"Sheet1!$A$1:$B$3","destination":"Sheet1!F3","rows":["Month"],"values":["Fee"]}))
        .unwrap();
    s.execute("pivot.addField", json!({"pivot":"Repair1","area":"values","field":"Fee","func":"count"})).unwrap();
    let change = s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"})).unwrap();
    assert_eq!(change["dropped"], json!([]));
    assert_eq!((value(&s, "G6"), value(&s, "H6")), (Value::Number(32.0), Value::Number(2.0)));
}

fn report_on_formatted_fee() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    for row in [1, 8] {
        s.execute(
            "range.setValues",
            json!({
                "range": format!("A{row}"),
                "parse": false,
                "values": [["Month", "Fee", "Amount"], ["Jan", 10, 100], ["Feb", 20, 200]]
            }),
        )
        .unwrap();
    }
    s.execute("home.numberFormat", json!({"range":"B8","code":r#"0;0;0;" "@" ""#})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Amount"]
        }),
    )
    .unwrap();
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$C$10"})).unwrap();
    s
}

#[test]
fn formatted_filter_belongs_to_axis_when_the_field_is_added() {
    let mut s = report_on_formatted_fee();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"rows"})).unwrap();
    let fields = s.execute("pivot.fields", json!({"pivot":"Repair1"})).unwrap();
    let xlsx = s.execute("file.saveBytes", json!({"format":"xlsx"})).map(|_| ()).map_err(|e| e.to_string());
    assert_eq!((fields["filters"][0]["report"].clone(), fields["fields"][1]["areas"].clone(), xlsx), (json!(false), json!(["rows"]), Ok(())));
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$1:$C$3"})).unwrap();
}

#[test]
fn formatted_filter_belongs_to_axis_when_the_field_is_moved() {
    let mut s = report_on_formatted_fee();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    s.execute("pivot.moveField", json!({"pivot":"Repair1","field":"Fee","from":"filters","to":"rows"})).unwrap();
    let fields = s.execute("pivot.fields", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(fields["filters"][0]["report"], false);
    s.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap();
}

#[test]
fn formatted_filter_added_to_filters_keeps_single_selection() {
    let mut s = report_on_formatted_fee();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"filters"})).unwrap();
    let info = s.execute("pivot.fields", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(info["filters"].as_array().unwrap().len(), 1);
    assert_eq!(info["filters"][0]["selected"], json!(["10"]));
}

#[test]
fn formatted_measure_added_to_a_filter_keeps_the_same_source_identity() {
    let mut s = report_on_formatted_fee();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"values","func":"count"})).unwrap();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"filters"})).unwrap();
    let changed = s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$1:$C$3"})).unwrap();
    assert_eq!(changed["dropped"], json!([]));
}

#[test]
fn formatted_measure_keeps_its_automatic_caption_when_changing_function() {
    let mut s = report_on_formatted_fee();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"values","func":"count"})).unwrap();
    s.execute("pivot.valueSettings", json!({"pivot":"Repair1","index":1,"func":"average"})).unwrap();
    let report = &s.doc().unwrap().wb.active().unwrap().pivots[0];
    assert_eq!(report.values[1].name, "Average of  Fee ");
}

#[test]
fn formatted_measure_can_sort_by_the_public_field_name() {
    let mut s = report_on_formatted_fee();
    let added = s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"values","func":"count"})).unwrap();
    s.execute("pivot.sort", json!({"pivot":"Repair1","field":"Month","by":added["field"],"order":"desc"})).unwrap();
}

#[test]
fn formatted_measure_can_share_a_column_with_an_explicit_formula_added_after_repair() {
    let mut s = report_on_formatted_fee();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"=' Fee '"})).unwrap();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"values","func":"count"})).unwrap();
    let changed = s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$1:$C$3"})).unwrap();
    assert_eq!(changed["dropped"], json!([]));
}

#[test]
fn formatted_filter_can_share_a_column_with_an_explicit_formula_added_after_repair() {
    let mut s = report_on_formatted_fee();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"=' Fee '"})).unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    let changed = s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$1:$C$3"})).unwrap();
    assert_eq!(changed["dropped"], json!([]));
    assert_eq!(last_grand_total(&s), Value::Number(10.0));
}

fn report_for_role_order() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    for row in [1, 8] {
        s.execute(
            "range.setValues",
            json!({
                "range": format!("A{row}"),
                "parse": false,
                "values": [["Month", "Fee", "Amount"], ["Jan", 10, 100], ["Feb", 20, 200]]
            }),
        )
        .unwrap();
    }
    s.execute("home.numberFormat", json!({"range":"B8","code":r#"0;0;0;" "@" ""#})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Amount"]
        }),
    )
    .unwrap();
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$C$10"})).unwrap();
    s
}

fn add_quoted_fee(s: &mut Session) {
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"=' Fee '"})).unwrap();
}

fn repair_after_role_and_formula(s: &mut Session) {
    let result = s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$1:$C$3"})).unwrap();
    assert_eq!(result["dropped"], json!([]));
}

#[test]
fn formatted_role_order_measure_before_formula() {
    let mut s = report_for_role_order();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"values","func":"count"})).unwrap();
    add_quoted_fee(&mut s);
    repair_after_role_and_formula(&mut s);
    assert_eq!(last_grand_total(&s), Value::Number(30.0));
}

#[test]
fn formatted_role_order_axis_before_formula() {
    let mut s = report_for_role_order();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"rows"})).unwrap();
    add_quoted_fee(&mut s);
    repair_after_role_and_formula(&mut s);
    assert_eq!(last_grand_total(&s), Value::Number(30.0));
}

#[test]
fn formatted_role_order_page_filter_before_formula() {
    let mut s = report_for_role_order();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"filters"})).unwrap();
    add_quoted_fee(&mut s);
    repair_after_role_and_formula(&mut s);
    assert_eq!(last_grand_total(&s), Value::Number(30.0));
}

#[test]
fn formatted_role_order_formula_first_then_save_and_reopen() {
    let mut s = report_for_role_order();
    add_quoted_fee(&mut s);
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"values","func":"count"})).unwrap();
    let mut reopened = reopen(&mut s);
    repair_after_role_and_formula(&mut reopened);
    assert_eq!(last_grand_total(&reopened), Value::Number(2.0));
}

#[test]
fn formatted_role_order_moving_after_a_manual_rename_preserves_the_existing_filter() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({
            "range":"A1","parse":false,"values":[["Month","Fee"],["Jan",10],["Feb",20]]
        }),
    )
    .unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "name":"Repair1","source":"Sheet1!$A$1:$B$3","destination":"Sheet1!F3","rows":["Month"],"values":["Fee"]
        }),
    )
    .unwrap();
    s.execute("range.setValues", json!({"range":"B1","parse":false,"values":[[" Fee "]]})).unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    s.execute("pivot.moveField", json!({"pivot":"Repair1","field":"Fee","from":"values","to":"filters"})).unwrap();
    let fields = s.execute("pivot.fields", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(fields["filters"].as_array().unwrap().len(), 1);
    assert_eq!(fields["filters"][0]["selected"], json!(["10"]));
    let mut reopened = reopen(&mut s);
    let fields = reopened.execute("pivot.fields", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(fields["filters"].as_array().unwrap().len(), 1);
    assert_eq!(fields["filters"][0]["selected"], json!(["10"]));
}

#[test]
fn formatted_role_order_removing_a_formula_keeps_the_same_filter_after_reopen() {
    let mut s = report_for_role_order();
    s.execute(
        "range.setValues",
        json!({
            "range":"A15","parse":false,"values":[["Month","Fee","Amount"," Fee "],["Jan",10,100,20],["Feb",20,200,10]]
        }),
    )
    .unwrap();
    add_quoted_fee(&mut s);
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","delete":true})).unwrap();
    let reopened = reopen(&mut s);
    let totals = [s, reopened].map(|mut session| {
        session.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$15:$D$17"})).unwrap();
        last_grand_total(&session)
    });
    assert_eq!(totals, [Value::Number(100.0), Value::Number(100.0)]);
}

#[test]
fn formatted_role_order_duplicate_raw_headers_do_not_prove_a_formula_binding() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({
            "range":"A1","parse":false,"values":[["Month","Fee","Fee"],["Jan",10,100],["Feb",20,200]]
        }),
    )
    .unwrap();
    s.execute(
        "range.setValues",
        json!({
            "range":"A8","parse":false,"values":[["Month","Fee"],["Jan",11],["Feb",21]]
        }),
    )
    .unwrap();
    s.execute("home.numberFormat", json!({"range":"B1","code":r#"0;0;0;" "@" ""#})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Fee"]
        }),
    )
    .unwrap();
    add_quoted_fee(&mut s);
    assert_eq!(last_grand_total(&s), Value::Number(30.0));
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"}), "same");
    assert_eq!(last_grand_total(&s), Value::Number(30.0));
}

#[test]
fn formatted_role_order_renaming_a_duplicate_header_does_not_merge_distinct_columns() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({
            "range":"A1","parse":false,"values":[["Month","Fee","Fee"],["Jan",10,100],["Feb",20,200]]
        }),
    )
    .unwrap();
    s.execute(
        "range.setValues",
        json!({
            "range":"A8","parse":false,"values":[["Month","Fee"],["Jan",11],["Feb",21]]
        }),
    )
    .unwrap();
    s.execute("home.numberFormat", json!({"range":"B1","code":r#"0;0;0;" "@" ""#})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Fee"]
        }),
    )
    .unwrap();
    add_quoted_fee(&mut s);
    assert_eq!(last_grand_total(&s), Value::Number(30.0));
    s.execute("range.setValues", json!({"range":"C1","parse":false,"values":[["Renamed"]]})).unwrap();
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"}), "same");
    assert_eq!(last_grand_total(&s), Value::Number(30.0));
}

#[test]
fn identity_review_moving_axis_does_not_replace_a_distinct_historical_axis() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({
            "range":"A1","parse":false,"values":[["Month"," Month ","Fee"],["Jan","X",10],["Jan","Y",20]]
        }),
    )
    .unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"columns":[" Month "],"values":["Fee"]
        }),
    )
    .unwrap();
    s.execute("range.setValues", json!({"range":"B1","parse":false,"values":[["Other"]]})).unwrap();
    let moved = s.execute("pivot.moveField", json!({"pivot":"Repair1","field":"Month","from":"rows","to":"columns"}));
    let pt = &s.doc().unwrap().wb.active().unwrap().pivots[0];
    if moved.is_ok() {
        assert!(pt.rows.is_empty());
        assert_eq!(pt.columns.iter().map(|f| f.source_col.as_str()).collect::<Vec<_>>(), [" Month ", "Month"]);
    } else {
        assert_eq!(pt.rows[0].source_col, "Month");
        assert_eq!(pt.columns[0].source_col, " Month ");
    }
}

#[test]
fn identity_review_formatted_numeric_header_can_be_used_by_a_formula_and_measure() {
    let mut s = Session::new();
    s.new_workbook();
    for row in [1, 8] {
        s.execute(
            "range.setValues",
            json!({"range":format!("A{row}"),"parse":false,
            "values":[["Month",10,"Amount"],["Jan",10,100],["Feb",20,200]]}),
        )
        .unwrap();
    }
    s.execute("home.numberFormat", json!({"range":"B8","code":r#"" "0" ""#})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Amount"]
        }),
    )
    .unwrap();
    s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$C$10"})).unwrap();
    let fields = s.execute("pivot.fields", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(fields["fields"][1]["name"], " 10 ");
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"=' 10 '"})).unwrap();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"10","area":"values","func":"count"})).unwrap();
    let result = s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$1:$C$3"})).unwrap();
    assert_eq!(result["dropped"], json!([]));
}

#[test]
fn identity_review_formula_created_after_manual_rename_does_not_prove_a_previous_role() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({
            "range":"A1","parse":false,"values":[["Month","Fee","Fee"],["Jan",10,100],["Feb",20,200]]
        }),
    )
    .unwrap();
    s.execute(
        "range.setValues",
        json!({
            "range":"A8","parse":false,"values":[["Month","Fee"],["Jan",11],["Feb",21]]
        }),
    )
    .unwrap();
    s.execute("home.numberFormat", json!({"range":"B1","code":r#"0;0;0;" "@" ""#})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"values":["Fee"]
        }),
    )
    .unwrap();
    s.execute("range.setValues", json!({"range":"C1","parse":false,"values":[["Renamed"]]})).unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"=' Fee '"})).unwrap();
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$8:$B$10"}), "same");
}

#[test]
fn identity_review_formula_can_outlive_its_legacy_measure_and_share_a_new_filter() {
    let mut s = Session::new();
    s.new_workbook();
    for row in [1, 8] {
        s.execute(
            "range.setValues",
            json!({"range":format!("A{row}"),"parse":false,
            "values":[["Month","Fee","Amount"],["Jan",10,100],["Feb",20,200]]}),
        )
        .unwrap();
    }
    s.execute("home.numberFormat", json!({"range":"B8","code":r#"0;0;0;" "@" ""#})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "name":"Repair1","source":"Sheet1!$A$8:$C$10","destination":"Sheet1!F3","rows":["Month"],"values":["Fee","Amount"]
        }),
    )
    .unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"=' Fee '"})).unwrap();
    s.execute("pivot.removeField", json!({"pivot":"Repair1","field":"Fee","area":"values"})).unwrap();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"filters"})).unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    let result = s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":"Sheet1!$A$1:$C$3"})).unwrap();
    assert_eq!(result["dropped"], json!([]));
    assert_eq!(last_grand_total(&s), Value::Number(10.0));
}

#[test]
fn identity_review_native_reopen_preserves_the_explicit_source_binding() {
    let mut s = report_for_role_order();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"values","func":"count"})).unwrap();
    let saved = s.execute("file.saveBytes", json!({"format":"json"})).unwrap();
    let mut reopened = Session::new();
    reopened.execute("file.open", json!({"name":"repair.json","base64":saved["base64"]})).unwrap();
    add_quoted_fee(&mut reopened);
    repair_after_role_and_formula(&mut reopened);
    assert_eq!(last_grand_total(&reopened), Value::Number(30.0));
}

#[test]
fn identity_roundtrip_xlsx_role_before_entering_a_quoted_formula() {
    let mut s = report_for_role_order();
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"values","func":"count"})).unwrap();
    let mut reopened = reopen(&mut s);
    add_quoted_fee(&mut reopened);
    repair_after_role_and_formula(&mut reopened);
    assert_eq!(last_grand_total(&reopened), Value::Number(30.0));
}

#[test]
fn identity_roundtrip_move_between_axes_keeps_a_distinct_page_filter() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({
            "range":"A1","parse":false,"values":[["Month"," Month ","Fee"],["Jan","X",10],["Jan","Y",20]]
        }),
    )
    .unwrap();
    s.execute(
        "insert.pivotTable",
        json!({
            "name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3","rows":["Month"],"filters":[" Month "],"values":["Fee"]
        }),
    )
    .unwrap();
    s.execute("range.setValues", json!({"range":"B1","parse":false,"values":[["Other"]]})).unwrap();
    let moved = s.execute("pivot.moveField", json!({"pivot":"Repair1","field":"Month","from":"rows","to":"columns"}));
    let pt = &s.doc().unwrap().wb.active().unwrap().pivots[0];
    let filter_names: Vec<_> = pt.filters.iter().map(|f| f.source_col.as_str()).collect();
    assert_eq!(filter_names, [" Month "]);
    if moved.is_ok() {
        assert!(pt.rows.is_empty());
        assert_eq!(pt.columns[0].source_col, "Month");
    } else {
        assert_eq!(pt.rows[0].source_col, "Month");
    }
}

#[test]
fn xlsx_inserted_role_preserves_a_quoted_formula_on_source_change() {
    for (area, destination) in [("rows", "new"), ("columns", "Sheet1!F3"), ("values", "Sheet1!F3"), ("filters", "Sheet1!F3")] {
        let mut s = Session::new();
        s.new_workbook();
        for row in [1, 8] {
            s.execute(
                "range.setValues",
                json!({"range":format!("A{row}"),"parse":false,
                    "values":[["Month","Fee","Amount"],["Jan",10,100],["Feb",20,200]]}),
            )
            .unwrap();
        }
        s.execute("home.numberFormat", json!({"range":"B8","code":r#"0;0;0;" "@" ""#})).unwrap();
        let mut insert = json!({"name":"Repair1","source":"Sheet1!$A$8:$C$10","destination":destination,
            "rows":["Month"],"columns":[],"values":["Amount"],"filters":[]});
        let field = if area == "values" { json!({"field":"Fee","name":"Original fees"}) } else { json!("Fee") };
        insert[area].as_array_mut().unwrap().push(field);
        s.execute("insert.pivotTable", insert).unwrap();

        let mut reopened = reopen(&mut s);
        add_quoted_fee(&mut reopened);
        repair_after_role_and_formula(&mut reopened);
        let pivot = &reopened.doc().unwrap().wb.active().unwrap().pivots[0];
        let has_role = match area {
            "rows" => pivot.rows.iter().any(|f| f.source_col == "Fee"),
            "columns" => pivot.columns.iter().any(|f| f.source_col == "Fee"),
            "values" => pivot.values.iter().any(|f| f.source_col == "Fee" && f.name == "Original fees"),
            _ => pivot.filters.iter().any(|f| f.source_col == "Fee"),
        };
        assert!(has_role, "initial {area} role lost");
        assert_eq!(last_grand_total(&reopened), Value::Number(30.0), "initial {area} role");
    }
}

#[test]
fn xlsx_insert_does_not_prove_a_generated_cache_name() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range":"A1","parse":false,
            "values":[["Month","Fee","Fee"],["Jan",10,100],["Feb",20,200]]}),
    )
    .unwrap();
    s.execute("home.numberFormat", json!({"range":"C1","code":r#"0;0;0;" "@"2 ""#})).unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3",
            "rows":["Month"],"values":[" Fee2 "]}),
    )
    .unwrap();
    let pivot = &s.doc().unwrap().wb.active().unwrap().pivots[0];
    assert_eq!(pivot.values[0].source_col, " Fee2 ");
    assert!(pivot.alias_proofs.is_empty());
    assert_eq!(last_grand_total(&s), Value::Number(300.0));
}

#[test]
fn xlsx_initial_roles_keep_their_displayed_header_when_another_column_takes_the_cache_name() {
    for area in ["filters", "values"] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute(
            "range.setValues",
            json!({"range":"A1","parse":false,
                "values":[["Month","Fee","Amount","Other"],["Jan",10,100,20],["Feb",20,200,10]]}),
        )
        .unwrap();
        s.execute("home.numberFormat", json!({"range":"B1","code":r#"0;0;0;" "@" ""#})).unwrap();
        let mut insert = json!({"name":"Repair1","source":"Sheet1!$A$1:$D$3","destination":"Sheet1!F3",
            "rows":["Month"],"values":["Amount"],"filters":[]});
        insert[area].as_array_mut().unwrap().push(json!("Fee"));
        s.execute("insert.pivotTable", insert).unwrap();
        if area == "filters" {
            s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
        }
        s.execute("home.numberFormat", json!({"range":"B1","code":"General"})).unwrap();
        s.execute("range.setValues", json!({"range":"B1","parse":false,"values":[[" Fee "]]})).unwrap();
        s.execute("range.setValues", json!({"range":"D1","parse":false,"values":[["Fee"]]})).unwrap();
        s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();

        let reopened = reopen(&mut s);
        let pivot = &reopened.doc().unwrap().wb.active().unwrap().pivots[0];
        let expected = if area == "filters" { 100.0 } else { 30.0 };
        assert_eq!(last_grand_total(&reopened), Value::Number(expected), "initial {area} role");
        assert!(pivot.alias_proofs.is_empty(), "the cache alias now belongs to another column");
    }
}

#[test]
fn xlsx_initial_alias_proof_does_not_pass_to_a_role_added_on_another_column() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range":"A1","parse":false,
            "values":[["Month","Fee","Amount","Other"],["Jan",10,100,1],["Feb",20,200,2]]}),
    )
    .unwrap();
    let formatted = r#"0;0;0;" "@" ""#;
    let headers = |s: &mut Session, b: &str, format: &str, d: &str| {
        s.execute("range.setValues", json!({"range":"B1","parse":false,"values":[[b]]})).unwrap();
        s.execute("home.numberFormat", json!({"range":"B1","code":format})).unwrap();
        s.execute("range.setValues", json!({"range":"D1","parse":false,"values":[[d]]})).unwrap();
    };
    headers(&mut s, "Fee", formatted, "Other");
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$D$3","destination":"Sheet1!F3",
            "rows":["Month"],"values":["Amount",{"field":"Fee","name":"Initial"}]}),
    )
    .unwrap();
    // Adding an unrelated field leaves the still-valid proof available for XLSX export.
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Other","area":"values"})).unwrap();
    assert!(reopen(&mut s).doc().unwrap().wb.active().unwrap().pivots[0].alias_proofs.contains_key("fee"));

    headers(&mut s, " Fee ", "General", "Fee");
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Amount","area":"values","name":"During rename"})).unwrap();
    headers(&mut s, "Fee", formatted, "Other");
    assert!(reopen(&mut s).doc().unwrap().wb.active().unwrap().pivots[0].alias_proofs.contains_key("fee"));

    headers(&mut s, " Fee ", "General", "Fee");
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"values","name":"Later"})).unwrap();
    headers(&mut s, "Fee", formatted, "Other");
    add_quoted_fee(&mut s);
    headers(&mut s, " Fee ", "General", "Fee");
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(last_grand_total(&s), Value::Number(30.0));
}

#[test]
fn xlsx_moving_a_filtered_value_to_an_axis_keeps_the_selection() {
    for axis in ["rows", "columns"] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute(
            "range.setValues",
            json!({"range":"A1","parse":false,
                "values":[["Month","Fee","Amount"],["Jan",10,100],["Feb",20,200]]}),
        )
        .unwrap();
        s.execute(
            "insert.pivotTable",
            json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3",
                "rows":["Month"],"values":["Fee","Amount"]}),
        )
        .unwrap();
        s.execute("home.numberFormat", json!({"range":"B1","code":r#"0;0;0;" "@" ""#})).unwrap();
        s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
        s.execute("pivot.moveField", json!({"pivot":"Repair1","field":"Fee","from":"values","to":axis})).unwrap();

        let reopened = reopen(&mut s);
        let pivot = &reopened.doc().unwrap().wb.active().unwrap().pivots[0];
        let fields = if axis == "rows" { &pivot.rows } else { &pivot.columns };
        let field = fields.iter().find(|f| f.source_col.trim() == "Fee").unwrap();
        assert_eq!(pivot.filters.len(), 1);
        assert_eq!(pivot.filters[0].source_col, field.source_col);
        assert_eq!(pivot.filters[0].selected, Some(vec!["10".into()]));
        assert_eq!(last_grand_total(&reopened), Value::Number(100.0));
    }
}

#[test]
fn xlsx_move_refused_after_a_header_rename_keeps_the_file_exportable() {
    for (axis, add_filter) in [("rows", false), ("columns", true)] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute(
            "range.setValues",
            json!({"range":"A1","parse":false,
                "values":[["Month","Fee","Amount"],["Jan",10,100],["Feb",20,200]]}),
        )
        .unwrap();
        s.execute(
            "insert.pivotTable",
            json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3",
                "rows":["Month"],"values":["Fee","Amount"]}),
        )
        .unwrap();
        s.execute("range.setValues", json!({"range":"B1","parse":false,"values":[[" Fee "]]})).unwrap();
        if add_filter {
            s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"filters"})).unwrap();
        }
        s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
        let movement = json!({"pivot":"Repair1","field":"Fee","from":"values","to":axis});
        rejects_without_edit(&mut s, "pivot.moveField", movement.clone(), "XLSX source field");
        assert_eq!(last_grand_total(&reopen(&mut s)), Value::Number(100.0));

        // Once the stored names agree, the move succeeds and keeps the selection.
        s.execute("range.setValues", json!({"range":"B1","parse":false,"values":[["Fee"]]})).unwrap();
        s.execute("pivot.removeField", json!({"pivot":"Repair1","field":" Fee ","area":"filters"})).unwrap();
        s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
        s.execute("pivot.moveField", movement).unwrap();
        assert_eq!(last_grand_total(&reopen(&mut s)), Value::Number(100.0));
    }
}

#[test]
fn xlsx_moving_a_value_cannot_join_a_distinct_filter_after_a_rename() {
    for axis in ["rows", "columns"] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute(
            "range.setValues",
            json!({"range":"A1","parse":false,
                "values":[["Month","Fee","Amount"," Fee "],["Jan",10,100,20],["Feb",20,200,10]]}),
        )
        .unwrap();
        s.execute(
            "insert.pivotTable",
            json!({"name":"Repair1","source":"Sheet1!$A$1:$D$3","destination":"Sheet1!F3",
                "rows":["Month"],"values":["Fee","Amount"],"filters":[" Fee "]}),
        )
        .unwrap();
        s.execute("pivot.filter", json!({"pivot":"Repair1","field":" Fee ","selected":["10"]})).unwrap();
        s.execute("range.setValues", json!({"range":"D1","parse":false,"values":[["Other"]]})).unwrap();
        s.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap();
        rejects_without_edit(&mut s, "pivot.moveField", json!({"pivot":"Repair1","field":"Fee","from":"values","to":axis}), "XLSX source field");
        s.execute("range.setValues", json!({"range":"D1","parse":false,"values":[[" Fee "]]})).unwrap();
        s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
        assert_eq!(last_grand_total(&s), Value::Number(200.0));
    }
}

#[test]
fn xlsx_filter_stays_on_the_selected_column_when_a_header_is_restored() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range":"A1","parse":false,
            "values":[["Month","Fee","Amount"," Fee "],["Jan",10,100,20],["Feb",20,200,10]]}),
    )
    .unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$D$3","destination":"Sheet1!F3",
            "rows":["Month"],"values":["Fee","Amount"]}),
    )
    .unwrap();
    s.execute("range.setValues", json!({"range":"B1","parse":false,"values":[["Other"]]})).unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    s.execute("range.setValues", json!({"range":"B1","parse":false,"values":[["Fee"]]})).unwrap();
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    let reopened = reopen(&mut s);
    let filters = &reopened.doc().unwrap().wb.active().unwrap().pivots[0].filters;
    assert_eq!(filters[0].source_col, " Fee ");
    assert_eq!(last_grand_total(&reopened), Value::Number(200.0));
}

#[test]
fn xlsx_move_refuses_to_turn_a_valid_one_item_page_filter_into_an_unexportable_axis_filter() {
    assert_one_item_page_filter_conversion("pivot.moveField", Some("values"));
}

#[test]
fn xlsx_move_directly_from_filters_preserves_one_item_page_selection() {
    assert_one_item_page_filter_conversion("pivot.moveField", Some("filters"));
}

#[test]
fn xlsx_move_via_add_field_preserves_one_item_page_selection() {
    assert_one_item_page_filter_conversion("pivot.addField", None);
}

fn assert_one_item_page_filter_conversion(method: &str, from: Option<&str>) {
    for axis in ["rows", "columns"] {
        for imported in [false, true] {
            let mut s = Session::new();
            s.new_workbook();
            s.execute(
                "range.setValues",
                json!({"range":"A1","parse":false,
                    "values":[["Month","Fee","Amount"],["Jan",10,100],["Feb",10,200]]}),
            )
            .unwrap();
            s.execute(
                "insert.pivotTable",
                json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3",
                    "rows":["Month"],"values":["Fee","Amount"]}),
            )
            .unwrap();
            s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
            // The one selected item is representable as a page filter before the move.
            let round_trip = reopen(&mut s);
            assert_eq!(last_grand_total(&round_trip), Value::Number(300.0));
            if imported {
                s = round_trip;
            }
            let placement = match from {
                Some(from) => json!({"pivot":"Repair1","field":"Fee","from":from,"to":axis}),
                None => json!({"pivot":"Repair1","field":"Fee","area":axis}),
            };
            rejects_without_edit(&mut s, method, placement.clone(), "XLSX filter selection");
            assert_eq!(last_grand_total(&reopen(&mut s)), Value::Number(300.0));

            // With a genuinely excluded item, the same move is representable and undoable.
            s.execute("range.setValues", json!({"range":"B3","parse":false,"values":[[20]]})).unwrap();
            let before = s.doc().unwrap().wb.active().unwrap().pivots[0].clone();
            s.execute(method, placement).unwrap();
            let after = s.doc().unwrap().wb.active().unwrap().pivots[0].clone();
            let assert_axis_selection = |pt: &gridcraft_engine::model::PivotTable| {
                assert_eq!(pt.rows.iter().any(|f| f.source_col == "Fee"), axis == "rows");
                assert_eq!(pt.columns.iter().any(|f| f.source_col == "Fee"), axis == "columns");
                assert_eq!(pt.values.iter().any(|v| v.source_col == "Fee"), from != Some("values"));
                assert_eq!(pt.filters.iter().find(|f| f.source_col == "Fee").unwrap().selected, Some(vec!["10".into()]));
            };
            assert_axis_selection(&after);
            assert_eq!(last_grand_total(&s), Value::Number(100.0));
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0], before);
            s.execute("edit.redo", json!({})).unwrap();
            assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0], after);
            let mut reopened = reopen(&mut s);
            reopened.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
            assert_axis_selection(&reopened.doc().unwrap().wb.active().unwrap().pivots[0]);
            assert_eq!(last_grand_total(&reopened), Value::Number(100.0));
        }
    }
}

#[test]
fn xlsx_move_does_not_use_an_unrelated_cache_column_to_veto_a_native_edit() {
    for (method, placement) in [
        ("pivot.moveField", json!({"pivot":"Repair1","field":"Fee","from":"filters","to":"rows"})),
        ("pivot.addField", json!({"pivot":"Repair1","field":"Fee","area":"rows"})),
    ] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute(
            "range.setValues",
            json!({"range":"A1","parse":false,
                "values":[["Month","Fee","Fee","Amount"],["Jan",10,10,100],["Feb",10,20,200]]}),
        )
        .unwrap();
        // The displayed header Fee names C, while raw XLSX header Fee names B.
        s.execute("home.numberFormat", json!({"range":"B1","code":"0;0;0;\" \"@\" \""})).unwrap();
        s.execute(
            "insert.pivotTable",
            json!({"name":"Repair1","source":"Sheet1!$A$1:$D$3","destination":"Sheet1!F3",
                "rows":["Month"],"values":["Month","Amount"]}),
        )
        .unwrap();
        s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
        assert_eq!(last_grand_total(&s), Value::Number(100.0));
        let error = s.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap_err();
        assert!(error.to_string().contains("XLSX source field binding"), "{error}");

        s.execute(method, placement).unwrap();
        assert!(s.doc().unwrap().wb.active().unwrap().pivots[0].rows.iter().any(|f| f.source_col == "Fee"));
        assert_eq!(last_grand_total(&s), Value::Number(100.0));
        s.execute("edit.undo", json!({})).unwrap();
        assert!(!s.doc().unwrap().wb.active().unwrap().pivots[0].rows.iter().any(|f| f.source_col == "Fee"));
        s.execute("edit.redo", json!({})).unwrap();
        assert!(s.doc().unwrap().wb.active().unwrap().pivots[0].rows.iter().any(|f| f.source_col == "Fee"));
        assert_eq!(last_grand_total(&s), Value::Number(100.0));
    }
}

#[test]
fn xlsx_move_keeps_a_native_edit_available_when_an_old_alias_already_shares_the_filter_column() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range":"A1","parse":false,
            "values":[["Month","Fee","Amount"," Fee "],["Jan",10,100,5],["Feb",10,200,7]]}),
    )
    .unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$D$3","destination":"Sheet1!F3",
            "rows":["Month"," Fee "],"values":["Amount"]}),
    )
    .unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee","selected":["10"]})).unwrap();
    assert_eq!(last_grand_total(&reopen(&mut s)), Value::Number(300.0));

    s.execute("range.setValues", json!({"range":"D1","parse":false,"values":[["Other"]]})).unwrap();
    let error = s.execute("file.saveBytes", json!({"format":"xlsx"})).unwrap_err();
    assert!(error.to_string().contains("would use the same XLSX source field"), "{error}");
    s.execute("pivot.moveField", json!({"pivot":"Repair1","field":"Fee","from":"filters","to":"columns"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].columns[0].source_col, "Fee");
    assert_eq!(last_grand_total(&s), Value::Number(300.0));
}

#[test]
fn xlsx_move_refuses_an_axis_filter_that_loses_its_excluded_item_during_recalculation() {
    let mut s = page_filter_reading_its_report("Open", "Closed");
    assert_eq!(value(&s, "B3"), Value::Text("Closed".into()));
    assert_eq!(last_grand_total(&reopen(&mut s)), Value::Number(100.0));
    rejects_without_edit(
        &mut s,
        "pivot.moveField",
        json!({"pivot":"Repair1","field":"Status","from":"filters","to":"rows"}),
        "XLSX filter selection",
    );
    assert_eq!(value(&s, "B3"), Value::Text("Closed".into()));
    assert_eq!(last_grand_total(&reopen(&mut s)), Value::Number(100.0));
}

#[test]
fn xlsx_move_allows_an_axis_filter_that_gains_an_excluded_item_during_recalculation() {
    let mut s = page_filter_reading_its_report("Closed", "Open");
    assert_eq!(value(&s, "B3"), Value::Text("Open".into()));
    s.execute("pivot.moveField", json!({"pivot":"Repair1","field":"Status","from":"filters","to":"rows"})).unwrap();
    assert_eq!(value(&s, "B3"), Value::Text("Closed".into()));
    assert_eq!(last_grand_total(&s), Value::Number(100.0));
    let mut reopened = reopen(&mut s);
    reopened.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(last_grand_total(&reopened), Value::Number(100.0));
}

#[test]
fn xlsx_move_refuses_an_axis_filter_that_loses_its_selected_item_during_recalculation() {
    let mut s = page_filter_for_move();
    s.execute("range.setValues", json!({"range":"B2","values":[["=IF(ISBLANK(F1),\"Closed\",\"Open\")"]]})).unwrap();
    assert_eq!(last_grand_total(&reopen(&mut s)), Value::Number(100.0));
    rejects_without_edit(
        &mut s,
        "pivot.moveField",
        json!({"pivot":"Repair1","field":"Status","from":"filters","to":"rows"}),
        "XLSX filter selection",
    );
    assert_eq!(value(&s, "B2"), Value::Text("Open".into()));
}

#[test]
fn xlsx_move_refuses_an_axis_filter_that_changes_xlsx_membership_during_recalculation() {
    let mut s = page_filter_for_move();
    s.execute("range.setValues", json!({"range":"B2:B3","values":[["=IF(ISBLANK(F1),1,\"1\")"],[2]]})).unwrap();
    s.execute("home.numberFormat", json!({"range":"B2:B3","code":"0.00"})).unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Status","selected":["1"]})).unwrap();
    assert_eq!(value(&s, "B2"), Value::Text("1".into()));
    assert_eq!(last_grand_total(&reopen(&mut s)), Value::Number(100.0));
    rejects_without_edit(
        &mut s,
        "pivot.moveField",
        json!({"pivot":"Repair1","field":"Status","from":"filters","to":"rows"}),
        "Use distinct, matching item labels",
    );
    assert_eq!(value(&s, "B2"), Value::Text("1".into()));
}

fn page_filter_reading_its_report(without_page: &str, with_page: &str) -> Session {
    let mut s = page_filter_for_move();
    let formula = format!("=IF(ISBLANK(F1),\"{without_page}\",\"{with_page}\")");
    s.execute("range.setValues", json!({"range":"B3","values":[[formula]]})).unwrap();
    s
}

fn page_filter_for_move() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range":"A1","parse":false,
            "values":[["Month","Status","Amount","Scope"],["Jan","Open",100,"Keep"],["Feb","Closed",200,"Skip"]]}),
    )
    .unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$D$3","destination":"Sheet1!F4",
            "rows":["Month"],"values":["Amount"]}),
    )
    .unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Status","selected":["Open"]})).unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Scope","selected":["Keep"]})).unwrap();
    assert_eq!(value(&s, "F1"), Value::Text("Status".into()));
    s
}

#[test]
fn xlsx_move_does_not_replace_a_missing_axis_source_with_a_calculation() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range":"A1","parse":false,
            "values":[["Month","Amount","Unused"],["Jan",100,7],["Feb",200,9]]}),
    )
    .unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3",
            "rows":["Month"],"values":["Amount"]}),
    )
    .unwrap();
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Extra","formula":"=Amount*2","values":false})).unwrap();
    let rename = |s: &mut Session, label| {
        s.execute("range.setValues", json!({"range":"C1","parse":false,"values":[[label]]})).unwrap();
    };
    rename(&mut s, "Extra");
    s.execute("pivot.addField", json!({"pivot":"Repair1","field":"Extra","area":"rows"})).unwrap();
    let movement = json!({"pivot":"Repair1","field":"Extra","from":"rows","to":"values"});
    rename(&mut s, "Renamed");
    rejects_without_edit(&mut s, "pivot.moveField", movement.clone(), "no field `Extra` in the source data");

    rename(&mut s, "Extra");
    s.execute("pivot.moveField", movement).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].values[1].origin, PivotValueOrigin::Source);
    assert_eq!(last_grand_total(&s), Value::Number(16.0));
}

#[test]
fn xlsx_move_keeps_an_unrelated_filter_when_a_later_header_matches_the_value_caption() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range":"A1","parse":false,
            "values":[["Month","Fee","Amount","Unused"],["Jan",10,100,10],["Feb",20,200,10],["Mar",30,400,20]]}),
    )
    .unwrap();
    s.execute(
        "insert.pivotTable",
        json!({"name":"Repair1","source":"Sheet1!$A$1:$D$4","destination":"Sheet1!F3",
            "rows":["Month"],"values":["Fee","Amount"]}),
    )
    .unwrap();
    s.execute("pivot.valueSettings", json!({"pivot":"Repair1","field":"Fee","name":"Fee for this report"})).unwrap();
    s.execute("range.setValues", json!({"range":"D1","parse":false,"values":[["Fee for this report"]]})).unwrap();
    s.execute("pivot.filter", json!({"pivot":"Repair1","field":"Fee for this report","selected":["10"]})).unwrap();
    // Both rows selected by the page filter must still contribute after moving Fee by its caption.
    let filter = s.doc().unwrap().wb.active().unwrap().pivots[0].filters[0].clone();
    s.execute("pivot.moveField", json!({"pivot":"Repair1","field":"Fee for this report","from":"values","to":"rows"})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].filters, vec![filter]);
    assert_eq!(last_grand_total(&s), Value::Number(300.0));
    let mut reopened = reopen(&mut s);
    reopened.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(last_grand_total(&reopened), Value::Number(300.0));
}

#[test]
fn xlsx_move_keeps_a_calculated_value_distinct_from_a_new_same_named_source_column() {
    for imported in [false, true] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute(
            "range.setValues",
            json!({"range":"A1","parse":false,
                "values":[["Month","Amount","Unused"],["Jan",100,7],["Feb",200,9]]}),
        )
        .unwrap();
        s.execute(
            "insert.pivotTable",
            json!({"name":"Repair1","source":"Sheet1!$A$1:$C$3","destination":"Sheet1!F3",
                "rows":["Month"],"values":["Amount"]}),
        )
        .unwrap();
        s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Extra","formula":"=Amount*2"})).unwrap();
        if imported {
            s = reopen(&mut s);
        }
        let rename = |s: &mut Session, label| {
            s.execute("range.setValues", json!({"range":"C1","parse":false,"values":[[label]]})).unwrap();
            s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
        };
        rename(&mut s, "Extra");
        let caption = {
            let pt = &s.doc().unwrap().wb.active().unwrap().pivots[0];
            assert_eq!(pt.values[1].origin, PivotValueOrigin::Calculated);
            pt.values[1].name.clone()
        };
        assert_eq!(last_grand_total(&s), Value::Number(600.0));
        for area in ["rows", "columns", "filters"] {
            rejects_without_edit(
                &mut s,
                "pivot.moveField",
                json!({"pivot":"Repair1","field":caption,"from":"values","to":area}),
                "calculated field can only be placed in the Values area",
            );
        }

        // The same value can still be reordered within Values and reopened.
        s.execute("pivot.moveField", json!({"pivot":"Repair1","field":caption,"from":"values","to":"values","position":0})).unwrap();
        assert_eq!(s.doc().unwrap().wb.active().unwrap().pivots[0].values[0].origin, PivotValueOrigin::Calculated);
        rename(&mut s, "Unused");
        let mut reopened = reopen(&mut s);
        reopened.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
        assert_eq!(reopened.doc().unwrap().wb.active().unwrap().pivots[0].values[0].origin, PivotValueOrigin::Calculated);
        assert_eq!(last_grand_total(&reopened), Value::Number(300.0));
    }
}
