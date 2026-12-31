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

fn definition<'a>(s: &'a Session, name: &str) -> &'a str {
    &s.doc().unwrap().wb.names.iter().find(|n| n.name == name).unwrap().formula
}

#[test]
fn inserting_rows_keeps_the_callers_row_through_redo_and_xlsx_reopen() {
    let mut s = Session::new();
    s.new_workbook();
    define(&mut s, "CurrentAmount", "=Sheet1!$A1", "Workbook");
    define(&mut s, "FirstAmount", "=Sheet1!$A$1", "Workbook");
    for (input, output, amount) in [("A1", "B1", "10"), ("A2", "B2", "20")] {
        set(&mut s, input, amount);
        set(&mut s, output, "=CurrentAmount*2");
    }
    let check = |s: &Session, cells: [&str; 2], first: &str| {
        assert_value(s, "Sheet1", cells[0], 20.0);
        assert_value(s, "Sheet1", cells[1], 40.0);
        assert_eq!(definition(s, "CurrentAmount"), "Sheet1!$A1");
        assert_eq!(definition(s, "FirstAmount"), first);
    };
    check(&s, ["B1", "B2"], "Sheet1!$A$1");
    s.execute("home.insertRows", json!({"rows": "1:1"})).unwrap();
    check(&s, ["B2", "B3"], "Sheet1!$A$2");
    s.execute("edit.undo", json!({})).unwrap();
    check(&s, ["B1", "B2"], "Sheet1!$A$1");
    s.execute("edit.redo", json!({})).unwrap();
    check(&s, ["B2", "B3"], "Sheet1!$A$2");

    let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
    let (mut reopened, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    gridcraft_calc::Calc::new().recalc_all(&mut reopened);
    for (cell, amount) in [("B2", 20.0), ("B3", 40.0)] {
        assert_eq!(reopened.sheet(0).unwrap().value(CellRef::parse(cell).unwrap()), Value::Number(amount));
    }
}

#[test]
fn inserting_columns_keeps_the_callers_column_and_follows_a_moved_absolute_row() {
    let mut s = Session::new();
    s.new_workbook();
    define(&mut s, "TopAmount", "=Sheet1!A$1", "Workbook");
    set(&mut s, "A1", "10");
    set(&mut s, "B1", "20");
    set(&mut s, "A2", "=TopAmount*2");
    set(&mut s, "B2", "=TopAmount*2");
    s.execute("home.insertColumns", json!({"cols": "A:A"})).unwrap();
    assert_value(&s, "Sheet1", "B2", 20.0);
    assert_value(&s, "Sheet1", "C2", 40.0);
    assert_eq!(definition(&s, "TopAmount"), "Sheet1!A$1");
    s.execute("home.insertRows", json!({"rows": "1:1"})).unwrap();
    assert_eq!(definition(&s, "TopAmount"), "Sheet1!A$2");
    set(&mut s, "C2", "30");
    assert_value(&s, "Sheet1", "C3", 60.0);
}

#[test]
fn inserting_on_the_scope_sheet_moves_only_a_names_absolute_coordinates() {
    let mut s = Session::new();
    s.new_workbook();
    define(&mut s, "LocalTotal", "=$A1+$A$1", "Sheet1");
    set(&mut s, "A1", "10");
    set(&mut s, "A2", "20");
    set(&mut s, "B2", "=LocalTotal");
    s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    s.execute("home.insertRows", json!({"rows": "1:1"})).unwrap();
    assert_eq!(definition(&s, "LocalTotal"), "$A1+$A$1");
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("home.insertRows", json!({"rows": "1:1"})).unwrap();
    assert_eq!(definition(&s, "LocalTotal"), "$A1+$A$2");
    assert_value(&s, "Sheet1", "B3", 30.0);
}

#[test]
fn inserting_a_column_preserves_a_wrapped_offset_to_the_left() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("selection.set", json!({"range": "B1"})).unwrap();
    define(&mut s, "LeftAmount", "=Sheet1!A1", "Workbook");
    set(&mut s, "A1", "42");
    set(&mut s, "B1", "=LeftAmount");
    assert_eq!(definition(&s, "LeftAmount"), "Sheet1!XFD1");
    s.execute("home.insertColumns", json!({"cols": "A:A"})).unwrap();
    assert_eq!(definition(&s, "LeftAmount"), "Sheet1!XFD1");
    assert_value(&s, "Sheet1", "C1", 42.0);
}

#[test]
fn inserting_lines_preserves_offsets_at_either_end_of_named_ranges() {
    let mut s = Session::new();
    s.new_workbook();
    let cases = [
        ("BoxRange", "=Sheet1!$A1:B$3", "Sheet1!$B1:B$5"),
        ("ReverseRange", "=Sheet1!B$3:$A1", "Sheet1!B$5:$B1"),
        ("RowSpan", "=Sheet1!2:$3", "Sheet1!2:$5"),
        ("ColumnSpan", "=Sheet1!$A:C", "Sheet1!$B:C"),
        ("FixedSpan", "=Sheet1!$A$1:$C$3", "Sheet1!$B$1:$D$5"),
    ];
    for (name, before, _) in cases {
        define(&mut s, name, before, "Workbook");
    }
    s.execute("home.insertRows", json!({"rows": "2:3"})).unwrap();
    s.execute("home.insertColumns", json!({"cols": "A:A"})).unwrap();
    for (name, _, after) in cases {
        assert_eq!(definition(&s, name), after, "{name}");
    }
}
