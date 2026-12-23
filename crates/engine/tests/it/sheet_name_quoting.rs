//! #1458: sheet names are quoted in references the way Excel quotes them, in formulas, saved
//! files, PivotTable sources and ADDRESS.

use std::io::{Cursor, Read, Write};

use gridcraft_engine::core::{CellRef, Value};
use gridcraft_engine::model::{Cell, DefinedName, Formula, Workbook};
use gridcraft_engine::{Session, io};
use serde_json::{Value as Json, json};

fn run(s: &mut Session, command: &str, params: Json) -> Json {
    s.execute(command, params).unwrap()
}

fn formula(s: &Session, cell: &str) -> String {
    s.doc().unwrap().wb.active().unwrap().cell(CellRef::parse(cell).unwrap()).unwrap().formula.as_ref().unwrap().text.clone()
}

#[test]
fn formulas_keep_the_quotes_excel_needs_through_a_save() {
    let mut s = Session::new();
    s.new_workbook();
    for name in [".x", "R1C1", "A1", "Bob's"] {
        run(&mut s, "home.insertSheet", json!({"name": name}));
    }
    run(&mut s, "sheet.activate", json!({"sheet": "Sheet1"}));
    let input = "='.x'!A1+'R1C1'!A1+'A1'!B1+'Bob''s'!A1";
    run(&mut s, "cell.set", json!({"cell": "A1", "input": input}));
    assert_eq!(formula(&s, "A1"), input.trim_start_matches('='));

    let saved = run(&mut s, "file.saveBytes", json!({"format": "xlsx"}));
    let mut reopened = Session::new();
    run(&mut reopened, "file.open", json!({"name": "q.xlsx", "base64": saved["base64"]}));
    run(&mut reopened, "sheet.activate", json!({"sheet": "Sheet1"}));
    assert_eq!(formula(&reopened, "A1"), input.trim_start_matches('='));
}

/// Inserts the unquoted definition directly into the synthetic workbook's XML. The writer
/// normally quotes a parsed definition, which would hide the import failure this test covers.
fn unquoted_name_fixture(wb: &Workbook, refers_to: &str) -> Vec<u8> {
    let bytes = io::save_bytes(wb, "thai.xlsx").unwrap();
    let mut input = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..input.len() {
        let mut part = input.by_index(i).unwrap();
        if part.name().unwrap() == "xl/workbook.xml" {
            let mut xml = String::new();
            part.read_to_string(&mut xml).unwrap();
            let placeholder = "<definedName name=\"Qty\">0</definedName>";
            assert!(xml.contains(placeholder));
            let xml = xml.replace(placeholder, &format!("<definedName name=\"Qty\">{refers_to}</definedName>"));
            output.start_file("xl/workbook.xml", zip::write::SimpleFileOptions::default()).unwrap();
            output.write_all(xml.as_bytes()).unwrap();
        } else {
            output.raw_copy_file(part).unwrap();
        }
    }
    output.finish().unwrap().into_inner()
}

#[test]
fn xlsx_names_with_unquoted_combining_marks_recalculate_and_round_trip() {
    const SHEET: &str = "กรอกข้อมูล";
    const REFERS_TO: &str = "กรอกข้อมูล!$H$115";
    let mut source = Session::new();
    source.new_workbook();
    run(&mut source, "home.insertSheet", json!({"name": SHEET}));
    run(&mut source, "sheet.activate", json!({"sheet": SHEET}));
    run(&mut source, "cell.set", json!({"cell": "H115", "input": "42"}));
    run(&mut source, "sheet.activate", json!({"sheet": "Sheet1"}));

    // The formula cell has no saved result that could mask a failure to calculate.
    let mut workbook = Workbook::clone(&source.doc().unwrap().wb);
    workbook.names.push(DefinedName { name: "Qty".into(), scope: None, formula: "0".into(), comment: String::new(), hidden: false });
    workbook.sheet_mut(0).unwrap().cells.set(CellRef::new(0, 0), Cell::formula(Formula::new("Qty")));
    let input = unquoted_name_fixture(&workbook, REFERS_TO);

    let mut opened = Session::new();
    run(&mut opened, "file.open", json!({"name": "thai.xlsx", "base64": io::base64_encode(&input)}));
    run(&mut opened, "sheet.activate", json!({"sheet": "Sheet1"}));
    run(&mut opened, "formulas.calculateNow", json!({}));
    assert_eq!(run(&mut opened, "cell.get", json!({"cell": "A1"}))["value"].as_f64(), Some(42.0));
    let direct = format!("={REFERS_TO}");
    assert_eq!(run(&mut opened, "formulas.evaluate", json!({"formula": &direct})).as_f64(), Some(42.0));
    run(&mut opened, "cell.set", json!({"cell": "B1", "input": &direct}));
    assert_eq!(run(&mut opened, "cell.get", json!({"cell": "B1"}))["value"].as_f64(), Some(42.0));

    let saved = run(&mut opened, "file.saveBytes", json!({"format": "xlsx"}));
    let mut reopened = Session::new();
    run(&mut reopened, "file.open", json!({"name": "thai-reopened.xlsx", "base64": saved["base64"]}));
    assert_eq!(reopened.doc().unwrap().wb.names[0].formula, format!("'{SHEET}'!$H$115"));
    run(&mut reopened, "sheet.activate", json!({"sheet": SHEET}));
    run(&mut reopened, "cell.set", json!({"cell": "H115", "input": "73"}));
    run(&mut reopened, "sheet.activate", json!({"sheet": "Sheet1"}));
    run(&mut reopened, "formulas.calculateNow", json!({}));
    assert_eq!(run(&mut reopened, "cell.get", json!({"cell": "A1"}))["value"].as_f64(), Some(73.0));
    assert_eq!(run(&mut reopened, "cell.get", json!({"cell": "B1"}))["value"].as_f64(), Some(73.0));
}

#[test]
fn address_and_pivot_source_quote_a_sheet_named_like_a_cell() {
    let mut s = Session::new();
    s.new_workbook();
    run(&mut s, "home.insertSheet", json!({"name": "A1"}));
    run(&mut s, "sheet.activate", json!({"sheet": "A1"}));
    for (cell, input) in [("A1", "K"), ("B1", "V"), ("A2", "a"), ("B2", "1"), ("A3", "b"), ("B3", "2")] {
        run(&mut s, "cell.set", json!({"cell": cell, "input": input}));
    }
    run(&mut s, "cell.set", json!({"cell": "D1", "input": "=ADDRESS(1,1,1,TRUE,\"A1\")"}));
    let d1 = s.doc().unwrap().wb.active().unwrap().value(CellRef::parse("D1").unwrap());
    assert_eq!(d1, Value::from("'A1'!$A$1"));

    run(&mut s, "selection.set", json!({"range": "A2"}));
    let pivot = run(&mut s, "insert.pivotTable", json!({"rows": ["K"], "values": ["V"]}));
    assert_eq!(pivot["source"], json!("'A1'!$A$1:$B$3"));
}
