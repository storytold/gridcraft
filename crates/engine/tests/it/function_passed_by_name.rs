//! A function passed by name (`BYROW(A1:B2,SUM)`) keeps its text and result through a saved file.

use std::io::Cursor;

use gridcraft_core::{CellRef, Value};
use gridcraft_engine::{DocState, Session, Trust, io};
use serde_json::json;

fn session(inputs: &[(&str, &str)]) -> Session {
    let mut s = Session::new();
    s.new_workbook();
    for (i, n) in ["1", "2", "3", "4"].iter().enumerate() {
        let cell = ["A1", "B1", "A2", "B2"][i];
        s.execute("cell.set", json!({"cell": cell, "input": n})).unwrap();
    }
    for (cell, input) in inputs {
        s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    s
}

/// Each cell's formula text and value.
fn results(s: &Session, inputs: &[(&str, &str)]) -> Vec<(String, Value)> {
    let sheet = s.doc().unwrap().wb.sheet(0).unwrap();
    let cell = |at: &str| CellRef::parse(at).unwrap();
    inputs.iter().map(|(at, _)| (sheet.cell(cell(at)).unwrap().formula.as_ref().unwrap().text.clone(), sheet.value(cell(at)))).collect()
}

/// The first sheet's XML in the saved workbook.
fn saved_sheet(s: &Session) -> String {
    let bytes = io::save_bytes(&s.doc().unwrap().wb, "book.xlsx").unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    std::io::read_to_string(zip.by_name("xl/worksheets/sheet1.xml").unwrap()).unwrap()
}

/// Saves and opens the workbook again, with every value calculated anew.
fn reopen(s: &mut Session) {
    let bytes = io::save_bytes(&s.doc().unwrap().wb, "book.xlsx").unwrap();
    let (wb, _) = io::open_bytes("book.xlsx", &bytes).unwrap();
    s.add_document(DocState::new(wb, None, "Book".into(), Trust::Local));
    s.execute("formulas.calculateNow", json!({})).unwrap();
}

#[test]
fn functions_passed_by_name_survive_a_save() {
    let inputs = [
        ("D1", "=SUM(BYROW(A1:B2,MAX))"),
        ("D2", "=REDUCE(0,A1:B2,SUM)"),
        ("D3", "=SUM(MAP(A1:B2,SQRT))"),
        ("D4", "=INDEX(GROUPBY(A1:A2,B1:B2,SUM),3,2)"),
        ("D5", "=INDEX(BYROW(A1:B2,CONCAT),2)"),
        ("D6", "=LET(max,LAMBDA(r,MIN(r)),SUM(BYROW(A1:B2,max)))"),
    ];
    let mut s = session(&inputs);
    let before = results(&s, &inputs);
    let values: Vec<_> = before.iter().map(|(_, v)| v.clone()).collect();
    assert_eq!(
        (&values[0], &values[1], &values[3], &values[5]),
        (&Value::Number(6.0), &Value::Number(10.0), &Value::Number(6.0), &Value::Number(4.0))
    );
    assert_eq!(values[4], Value::text("34"));
    // Files mark the function, the evaluator's own included; the text a user sees doesn't change.
    s.execute("cell.set", json!({"cell": "D7", "input": "=BYROW(A1:B2,COLUMNS)"})).unwrap();
    let xml = saved_sheet(&s);
    for marked in ["(A1:B2,_xleta.MAX)", "(0,A1:B2,_xleta.SUM)", "(A1:B2,_xleta.SQRT)", "(A1:A2,B1:B2,_xleta.SUM)", "_xleta.CONCAT", "_xleta.COLUMNS"]
    {
        assert!(xml.contains(marked), "{marked}: {xml}");
    }
    assert_eq!(xml.matches("_xleta.").count(), 6);
    reopen(&mut s);
    assert_eq!(results(&s, &inputs), before);
}

#[test]
fn a_defined_name_spelled_like_a_function_stays_the_name_through_a_save() {
    for scope in ["Workbook", "Sheet1"] {
        let inputs = [("D1", "=SUM(BYROW(A1:B2,Max))"), ("D2", "=Rate*2")];
        let mut s = session(&[]);
        for (name, refers_to) in [("Max", "=LAMBDA(r,MIN(r))"), ("Rate", "=Sheet1!$B$2")] {
            s.execute("formulas.defineName", json!({"name": name, "refersTo": refers_to, "scope": scope})).unwrap();
        }
        for (cell, input) in inputs {
            s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
        }
        let before = results(&s, &inputs);
        assert_eq!((&before[0].1, &before[1].1), (&Value::Number(4.0), &Value::Number(8.0)), "{scope}");
        assert!(!saved_sheet(&s).contains("_xleta."), "{scope}");
        reopen(&mut s);
        assert_eq!(results(&s, &inputs), before, "{scope}");
    }
}
