//! Generated reports where repairing or refreshing one value affects another.
use super::*;

const SMALLER: &str = "Sheet1!$K$1:$L$2";

/// The first report's last row disappears during repair. Only a formula in the
/// second report's unused column depends on that row.
fn dependent(header: &str) -> Session {
    let mut s = broken_reports(1);
    s.execute("range.setValues", json!({"range":"K1","values":[["Month","Amount"],["Jan",19]]})).unwrap();
    s.execute("range.setValues", json!({"range":"O1","values":[["Month","Amount",header],["Mar",7,"A"],["Apr",13,"B"]]})).unwrap();
    add_report(&mut s, "Sheet1!$O$1:$Q$3", "Dependent", "T4");
    let mut s = reopen(&mut s);
    s.execute("pivot.refresh", json!({"pivot":"Dependent"})).unwrap();
    assert_eq!(value(&s, "Q1"), Value::text("Unused"));
    assert_eq!(value(&s, "U7"), Value::Number(20.0));
    s
}

#[test]
fn repair_cannot_invalidate_an_unused_dependent_header() {
    for header in [r#"=IF(ISBLANK(G6),"","Unused")"#, r#"=IF(ISBLANK(G6),"  ","Unused")"#] {
        let mut s = dependent(header);
        s.execute("cell.set", json!({"cell":"Z19","input":"retained edit"})).unwrap();
        s.execute("cell.set", json!({"cell":"Z20","input":"redo branch"})).unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        let d = s.doc().unwrap();
        let (before, saved) = (Arc::clone(&d.wb), Arc::clone(&d.saved));
        let history = (d.undo.len(), d.redo.len(), d.is_dirty());
        match s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":SMALLER})) {
            Ok(_) => {
                let header = value(&s, "Q1");
                let exported = s.execute("file.saveBytes", json!({"format":"xlsx"})).is_ok();
                let refresh = s.execute("pivot.refresh", json!({"pivot":"Dependent"}));
                panic!("repair left Q1 as {header:?}, XLSX export succeeded = {exported}, dependent refresh = {refresh:?}");
            }
            Err(error) => {
                let reason = error.to_string();
                assert!(reason.contains("Dependent") && reason.contains("header") && reason.contains("refresh"), "{reason}");
            }
        }
        let d = s.doc().unwrap();
        assert!(Arc::ptr_eq(&before, &d.wb) && Arc::ptr_eq(&saved, &d.saved));
        assert_eq!((d.undo.len(), d.redo.len(), d.is_dirty()), history);
        assert_eq!(value(&s, "Q1"), Value::text("Unused"));
        assert_report(&s, "G6");
        assert_repair_history_still_works(&mut s, true);
        let mut s = reopen(&mut s);
        s.execute("cell.set", json!({"cell":"P3","input":"15"})).unwrap();
        s.execute("pivot.refresh", json!({"pivot":"Dependent"})).unwrap();
        assert_eq!(value(&s, "U7"), Value::Number(22.0));
    }
}

#[test]
fn repair_allows_a_renamed_unused_header_and_an_already_invalid_report() {
    let mut s = dependent(r#"=IF(ISBLANK(G6),"Notes","Unused")"#);
    let params = json!({"pivot":"Repair1","range":SMALLER});
    s.execute("pivot.changeSource", params.clone()).unwrap();
    assert_eq!(value(&s, "Q1"), Value::text("Notes"));
    let mut s = reopen(&mut s);
    s.execute("pivot.refresh", json!({"pivot":"Dependent"})).unwrap();
    assert_eq!(value(&s, "U7"), Value::Number(20.0));

    let mut s = dependent("Unused");
    s.execute("edit.clearContents", json!({"range":"Q1"})).unwrap();
    s.execute("cell.set", json!({"cell":"Q2","input":r#"=IF(ISBLANK(G6),"Changed","Before")"#})).unwrap();
    rejects_without_edit(&mut s, "pivot.refresh", json!({"pivot":"Dependent"}), "field name is not valid");
    s.execute("pivot.changeSource", params).unwrap();
    assert_eq!(value(&s, "Q2"), Value::text("Changed"));
}

#[test]
fn repair_cannot_bind_a_dependent_literal_to_a_new_source_column() {
    let mut s = dependent(r#"=IF(ISBLANK(G6),"TRUE","Unused")"#);
    s.execute("pivot.calculatedField", json!({"pivot":"Dependent","name":"Bonus","formula":"=IF(TRUE,Amount,0)"})).unwrap();
    assert_eq!(value(&s, "V7"), Value::Number(20.0));
    rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":SMALLER}), "Dependent");
    assert_eq!(value(&s, "Q1"), Value::text("Unused"));
    s.execute("pivot.refresh", json!({"pivot":"Dependent"})).unwrap();
    assert_eq!(value(&s, "V7"), Value::Number(20.0));
}

#[test]
fn repair_allows_a_dependent_cache_that_was_already_too_wide() {
    let mut s = dependent("Unused");
    s.execute("pivot.calculatedField", json!({"pivot":"Dependent","name":"Bonus","formula":"=Amount*2"})).unwrap();
    let mut headers: Vec<String> = vec!["Month".into(), "Amount".into(), "Notes".into()];
    headers.extend((4..=16_384).map(|i| format!("Field{i}")));
    s.execute("range.setValues", json!({"range":"A20","parse":false,"values":[headers]})).unwrap();
    s.execute("range.setValues", json!({"range":"A21","parse":false,"values":[["Jan",7]]})).unwrap();
    s.execute("cell.set", json!({"cell":"C21","input":"=IF(ISBLANK(G6),1,2)"})).unwrap();
    let oversize = "Sheet1!$A$20:$XFD$21";
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    wb.sheet_mut(0).unwrap().pivots.iter_mut().find(|pt| pt.name == "Dependent").unwrap().source = oversize.into();
    assert_eq!(value(&s, "C21"), Value::Number(2.0));
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "cache fields");

    s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":SMALLER})).unwrap();
    assert_eq!(pivot_source(&s, "Repair1"), SMALLER);
    assert_eq!(pivot_source(&s, "Dependent"), oversize);
    assert_eq!(value(&s, "C21"), Value::Number(1.0));
    rejects_without_edit(&mut s, "file.saveBytes", json!({"format":"xlsx"}), "cache fields");
}

/// Model names that a user cannot create through the trimmed name input.
fn aliases(formula: &str) -> Session {
    let mut s = source();
    add_report(&mut s, OLD_SOURCE, "Repair1", "F3");
    for (name, expr, values) in [
        ("First", "=Amount/2", false),
        ("Second", "=Amount*2", false),
        ("Bonus", "=First", true),
        ("Net", "=Bonus*2", true),
        ("Safe", "=IFERROR(Bonus,Amount)", true),
    ] {
        s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":name,"formula":expr,"values":values})).unwrap();
    }
    let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
    let fields = &mut wb.sheet_mut(0).unwrap().pivots[0].calculated_fields;
    fields[0].name = "Margin ".into();
    fields[1].name = " Margin".into();
    fields[2].formula = formula.into();
    reopen(&mut s)
}

#[test]
fn refresh_explains_ambiguous_calculations_at_the_affected_cells() {
    for formula in ["=Margin", "='Margin'"] {
        let mut s = aliases(formula);
        s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
        let audit = s.execute("formulas.errorChecking", json!({})).unwrap();
        for at in ["H4", "H6"] {
            let cell = s.execute("cell.get", json!({"cell":at})).unwrap();
            assert_eq!(cell["value"]["error"], "#NAME?");
            let reason = cell["errorDetail"].as_str().unwrap_or_default();
            assert!(reason.contains("ambiguous") && reason.contains("Margin") && reason.contains("Bonus"), "{at} has #NAME? with detail {reason:?}");
            let entry = audit["errors"].as_array().unwrap().iter().find(|e| e["cell"] == at).unwrap();
            assert_eq!(entry["errorDetail"], reason);
        }
        assert_eq!(s.execute("cell.get", json!({"cell":"I6"})).unwrap()["value"]["error"], "#NAME?");
        assert_eq!(value(&s, "J6"), Value::Number(40.0));
        assert!(s.execute("cell.get", json!({"cell":"J6"})).unwrap().get("errorDetail").is_none());
        rejects_without_edit(&mut s, "pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE}), "ambiguous");
        let mut s = reopen(&mut s);
        s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
        let reason = s.execute("cell.get", json!({"cell":"H6"})).unwrap()["errorDetail"].clone();
        assert!(reason.as_str().unwrap().contains("ambiguous"));
        s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Bonus","formula":"='Margin '"})).unwrap();
        assert_eq!(value(&s, "H6"), Value::Number(20.0));
        assert_eq!(value(&s, "I6"), Value::Number(40.0));
        assert!(s.execute("cell.get", json!({"cell":"H6"})).unwrap().get("errorDetail").is_none());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.execute("cell.get", json!({"cell":"H6"})).unwrap()["errorDetail"], reason);
        s.execute("edit.redo", json!({})).unwrap();
        assert!(s.execute("cell.get", json!({"cell":"H6"})).unwrap().get("errorDetail").is_none());
        let mut s = reopen(&mut s);
        s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
        assert_eq!(value(&s, "H6"), Value::Number(20.0));
    }
}

#[test]
fn ambiguous_aliases_do_not_hide_missing_fields_or_exact_names() {
    let mut s = aliases("=' Margin'");
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(80.0));
    let edit = |f: &str| json!({"pivot":"Repair1","name":"Bonus","formula":f});
    rejects_without_edit(&mut s, "pivot.calculatedField", edit("=Missing"), "no field named");
    rejects_without_edit(&mut s, "pivot.calculatedField", edit("=Margin"), "ambiguous");
    s.execute("cell.set", json!({"cell":"D1","input":"Margin"})).unwrap();
    s.execute("cell.set", json!({"cell":"D2","input":"7"})).unwrap();
    s.execute("pivot.calculatedField", edit("=Margin")).unwrap();
    assert_eq!(value(&s, "H6"), Value::Number(7.0));
}

/// A bare field can also look like a cell address, for example a quarter.
#[test]
fn ambiguous_quarter_names_are_distinct_from_cell_references() {
    for (quarter, other) in [("Q1", "Q01"), ("Q01", "Q1")] {
        let mut s = aliases(&format!("={quarter}"));
        let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let fields = &mut wb.sheet_mut(0).unwrap().pivots[0].calculated_fields;
        fields[0].name = format!("{quarter} ");
        fields[1].name = format!(" {quarter}");
        let mut s = reopen(&mut s);
        s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
        let cell = s.execute("cell.get", json!({"cell":"H6"})).unwrap();
        assert_eq!(cell["value"]["error"], "#NAME?");
        let edit = |f: &str| json!({"pivot":"Repair1","name":"Bonus","formula":f});
        for formula in
            ["=Q2", "=$Q$1", &format!("={other}"), &format!("={other}+{quarter}"), &format!("={quarter}!#REF!+Q2"), &format!("={quarter}#")]
        {
            rejects_without_edit(&mut s, "pivot.calculatedField", edit(formula), "can't refer to cells");
        }
        rejects_without_edit(&mut s, "pivot.calculatedField", edit(&format!("={quarter}")), "ambiguous");
        let reason = cell["errorDetail"].as_str().unwrap_or_default();
        assert!(reason.contains("ambiguous") && reason.contains(quarter), "{cell}");
        s.execute("pivot.calculatedField", edit(&format!("=' {quarter}'"))).unwrap();
        assert_eq!(value(&s, "H6"), Value::Number(80.0));
    }
}

/// A token without an exact field match may still be a literal or a function.
#[test]
fn padded_aliases_do_not_break_boolean_literals_or_function_calls() {
    for word in ["TRUE", "FALSE", "SUM"] {
        let mut s = aliases("=IF(TRUE,SUM(Amount),FALSE)");
        let wb = Arc::make_mut(&mut s.doc_mut().unwrap().wb);
        let fields = &mut wb.sheet_mut(0).unwrap().pivots[0].calculated_fields;
        fields[0].name = format!("{word} ");
        fields[1].name = format!(" {word}");
        s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
        assert_eq!(value(&s, "H6"), Value::Number(40.0), "{word}");
        s.execute("pivot.changeSource", json!({"pivot":"Repair1","source":REPAIRED_SOURCE})).unwrap();
        assert_eq!(value(&s, "H6"), Value::Number(40.0));
    }
}

#[test]
fn a_handled_ambiguity_does_not_explain_an_unrelated_error() {
    let mut s = aliases("=Margin");
    s.execute("pivot.calculatedField", json!({"pivot":"Repair1","name":"Net","formula":"=IFERROR(Bonus,NOT_A_FUNCTION())"})).unwrap();
    let cell = s.execute("cell.get", json!({"cell":"I6"})).unwrap();
    assert_eq!(cell["value"]["error"], "#NAME?");
    assert!(!cell["errorDetail"].as_str().unwrap_or_default().contains("Bonus"), "misattributed error: {}", cell["errorDetail"]);
}

#[test]
fn replacing_a_report_error_does_not_restore_an_old_diagnostic() {
    let mut s = aliases("=Margin");
    s.execute("pivot.refresh", json!({"pivot":"Repair1"})).unwrap();
    s.execute("cell.set", json!({"cell":"H6","input":"17"})).unwrap();
    s.execute("cell.set", json!({"cell":"H6","input":"#NAME?"})).unwrap();
    let cell = s.execute("cell.get", json!({"cell":"H6"})).unwrap();
    assert_eq!(cell["value"]["error"], "#NAME?");
    assert!(cell.get("errorDetail").is_none(), "unexpected explanation: {}", cell["errorDetail"]);
}
