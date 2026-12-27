use gridcraft_core::{CellRef, Value};
use gridcraft_engine::Session;
use serde_json::json;

fn define(s: &mut Session, name: &str, refers_to: &str, scope: &str) {
    s.execute("formulas.defineName", json!({"name": name, "refersTo": refers_to, "scope": scope})).unwrap();
}

fn set(s: &mut Session, cell: &str, input: &str) {
    s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
}

fn assert_value(s: &Session, sheet: &str, cell: &str, expected: f64) {
    let wb = &s.doc().unwrap().wb;
    let value = wb.sheet(wb.sheet_index(sheet).unwrap()).unwrap().value(CellRef::parse(cell).unwrap());
    assert_eq!(value, Value::Number(expected), "{sheet}!{cell}");
}

#[test]
fn named_formulas_recalculate_outside_the_callers_bindings() {
    let mut s = Session::new();
    s.new_workbook();
    set(&mut s, "A1", "10");
    for (name, formula) in [
        ("leaf", "=Sheet1!$A$1"),
        ("middle", "=leaf*2"),
        ("top", "=middle+leaf"),
        ("addleaf", "=LAMBDA(x,x+leaf)"),
        ("ownleaf", "=LET(leaf,5,LAMBDA(x,x+leaf))"),
        ("factorial", "=LAMBDA(n,IF(n<2,1,n*factorial(n-1)))"),
    ] {
        define(&mut s, name, formula, "Workbook");
    }

    let cases = [
        ("B1", "=top", 30.0, 60.0),
        ("B2", "=LET(leaf,100,top+leaf)", 130.0, 160.0),
        ("B3", "=LET(leaf,100,addleaf(1))", 11.0, 21.0),
        ("B4", "=LAMBDA(leaf,top)(100)", 30.0, 60.0),
        ("B5", "=LET(leaf,100,leaf)", 100.0, 100.0),
        ("B6", "=factorial(5)", 120.0, 120.0),
        ("B7", "=LET(leaf,100,ownleaf(leaf))", 105.0, 105.0),
    ];
    for (cell, formula, _, _) in cases {
        set(&mut s, cell, formula);
    }
    for (cell, _, before, _) in cases {
        assert_value(&s, "Sheet1", cell, before);
    }
    set(&mut s, "A1", "20");
    for (cell, _, _, after) in cases {
        assert_value(&s, "Sheet1", cell, after);
    }
}

#[test]
fn named_formulas_keep_sheet_scope_and_relative_references() {
    let mut s = Session::new();
    s.new_workbook();
    set(&mut s, "A1", "10");
    set(&mut s, "A2", "7");
    define(&mut s, "ScopeProbe", "=7", "Workbook");
    define(&mut s, "ScopeProbe", "=$A$1", "Sheet1");
    define(&mut s, "RowProbe", "=$A1", "Sheet1");
    set(&mut s, "B1", "=ScopeProbe");
    set(&mut s, "C1", "=RowProbe");
    set(&mut s, "C2", "=RowProbe");

    s.execute("home.insertSheet", json!({"name": "Sheet2"})).unwrap();
    set(&mut s, "B1", "=ScopeProbe");
    set(&mut s, "B2", "=Sheet1!ScopeProbe");
    set(&mut s, "B3", "=LET(ScopeProbe,100,ScopeProbe+Sheet1!ScopeProbe)");
    let cases = [
        ("Sheet1", "B1", 10.0, 20.0),
        ("Sheet1", "C1", 10.0, 20.0),
        ("Sheet1", "C2", 7.0, 7.0),
        ("Sheet2", "B1", 7.0, 7.0),
        ("Sheet2", "B2", 10.0, 20.0),
        ("Sheet2", "B3", 110.0, 120.0),
    ];
    for (sheet, cell, before, _) in cases {
        assert_value(&s, sheet, cell, before);
    }
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    set(&mut s, "A1", "20");
    for (sheet, cell, _, after) in cases {
        assert_value(&s, sheet, cell, after);
    }
}
