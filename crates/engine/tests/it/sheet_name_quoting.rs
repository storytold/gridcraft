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

/// Inserts unquoted text directly into the synthetic workbook's XML, in place of `placeholder` in
/// one part. The writer normally quotes a parsed formula, which would hide the import failure
/// these tests cover.
fn unquoted_fixture(wb: &Workbook, part_name: &str, placeholder: &str, unquoted: &str) -> Vec<u8> {
    let bytes = io::save_bytes(wb, "source.xlsx").unwrap();
    let mut input = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..input.len() {
        let mut part = input.by_index(i).unwrap();
        if part.name().unwrap() == part_name {
            let mut xml = String::new();
            part.read_to_string(&mut xml).unwrap();
            assert!(xml.contains(placeholder), "{xml}");
            let xml = xml.replace(placeholder, unquoted);
            output.start_file(part_name, zip::write::SimpleFileOptions::default()).unwrap();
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
    let placeholder = "<definedName name=\"Qty\">0</definedName>";
    let input = unquoted_fixture(&workbook, "xl/workbook.xml", placeholder, &placeholder.replace('0', REFERS_TO));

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

/// #3640: the formula of the report, on smaller sheets: it stacks two sheets, one with `、` in its
/// name and no quotes around it, keeps the rows with a wanted label and numbers them.
#[test]
fn xlsx_formula_with_an_unquoted_span_of_punctuated_sheet_names_calculates_and_round_trips() {
    const SPAN: &str = "金库、道北离行:灵石新建街";
    let mut source = Session::new();
    source.new_workbook();
    let rows = [("金库、道北离行", json!([[10, "甲"], [20, "其他"]])), ("灵石新建街", json!([[30, "乙"], [null, null]]))];
    for (i, (sheet, values)) in rows.into_iter().enumerate() {
        run(&mut source, "home.insertSheet", json!({"name": sheet, "before": i + 1}));
        run(&mut source, "sheet.activate", json!({"sheet": sheet}));
        run(&mut source, "range.setValues", json!({"range": "A1", "values": values}));
    }
    let mut workbook = Workbook::clone(&source.doc().unwrap().wb);
    let names: Vec<&str> = workbook.sheets.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Sheet1", "金库、道北离行", "灵石新建街"], "the first sheet stands outside the span");
    let placeholder = Formula { dynamic: true, ..Formula::new("0") };
    workbook.sheet_mut(0).unwrap().cells.set(CellRef::new(0, 0), Cell::formula(placeholder));
    let written = format!(
        "_xlfn.LET(_xlpm.raw,_xlfn.VSTACK({SPAN}!A1:B2),_xlpm.keep,(_xlfn.VSTACK({SPAN}!B1:B2)&lt;&gt;\"\")*(_xlfn.VSTACK({SPAN}!B1:B2)&lt;&gt;\"其他\"),\
         _xlpm.kept,_xlfn._xlws.FILTER(_xlpm.raw,_xlpm.keep),_xlfn.HSTACK(_xlfn.SEQUENCE(ROWS(_xlpm.kept)),_xlpm.kept))"
    );
    let input = unquoted_fixture(&workbook, "xl/worksheets/sheet1.xml", ">0</f>", &format!(">{written}</f>"));

    let check = |bytes: Json, step: &str| {
        let mut opened = Session::new();
        run(&mut opened, "file.open", json!({"name": "report.xlsx", "base64": bytes}));
        run(&mut opened, "sheet.activate", json!({"sheet": "Sheet1"}));
        run(&mut opened, "formulas.calculateNow", json!({}));
        let text = formula(&opened, "A1");
        assert!(text.starts_with("LET(raw,VSTACK(") && !text.contains("_xl"), "{step}: {text}");
        assert_eq!(text.matches(&format!("'{SPAN}'!")).count(), 3, "{step}: {text}");
        let shown = run(&mut opened, "sheet.read", json!({"range": "A1:C3", "sheet": "Sheet1"}));
        assert_eq!(shown["values"], json!([[1.0, 10.0, "甲"], [2.0, 30.0, "乙"], [null, null, null]]), "{step}");
        run(&mut opened, "file.saveBytes", json!({"format": "xlsx"}))["base64"].clone()
    };
    let saved = check(json!(io::base64_encode(&input)), "opened");
    check(saved, "saved and reopened");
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
