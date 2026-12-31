//! #2871: Google Sheets' XLSX export writes a formula that uses a function it thinks Excel lacks
//! as `IFERROR(__xludf.DUMMYFUNCTION("<formula, quotes doubled>"),<cached value>)`. GridCraft
//! reads the formula inside when GridCraft calculates every function it calls, keeps the file's
//! cached value, and saves the real formula.

use gridcraft_core::{CellRef, Value};
use gridcraft_model::{Formula, Workbook};

use crate::package::Package;
use crate::{read_xlsx, read_xlsx_with, write_xlsx};

fn at(s: &str) -> CellRef {
    CellRef::parse(s).unwrap()
}

/// The issue's formula as Google writes it, with real newlines in the string literal.
const HEBREW: &str = "IFERROR(__xludf.DUMMYFUNCTION(\"MAX(\n IFERROR(MAX(FILTER(ROW(C:C), C:C=\"\"שולם\"\")), 0),\n IFERROR(MAX(FILTER(ROW(D:D), D:D=\"\"שולם\"\")), 0)\n)\"),40)";
const HEBREW_MODEL: &str = "MAX(IFERROR(MAX(FILTER(ROW(C:C),C:C=\"שולם\")),0),IFERROR(MAX(FILTER(ROW(D:D),D:D=\"שולם\")),0))";

/// A sheet as Google's export writes it: plain, `t="array"` and shared formulas, a wrapper inside
/// a larger formula, one whose inner text doesn't parse and one with a Google-only function.
fn google_book() -> Vec<u8> {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let body = format!(
        concat!(
            "<sheetData>",
            r#"<row r="1"><c r="A1"><f>{hebrew}</f><v>40</v></c><c r="B1"><v>1</v></c>"#,
            r#"<c r="E1"><f t="array" ref="E1:E2">_xlfn.IFERROR(__xludf.DUMMYFUNCTION("FILTER(B1:B3,B1:B3>1)"),2)</f><v>2</v></c>"#,
            r#"<c r="F1"><f t="shared" ref="F1:F3" si="0">IFERROR(__xludf.DUMMYFUNCTION("B1*2"),2)</f><v>2</v></c>"#,
            r#"<c r="G1"><f>1+IFERROR(__xludf.DUMMYFUNCTION("B1+B2"),5)</f><v>6</v></c>"#,
            r#"<c r="H1"><f>IFERROR(__xludf.DUMMYFUNCTION("SUM("),5)</f><v>5</v></c>"#,
            r#"<c r="I1" t="str"><f>IFERROR(__xludf.dummyfunction("""a""&amp;B1&amp;CHAR(10)&amp;&#10;B2"),"a1")</f><v>a1</v></c>"#,
            r#"<c r="J1" t="str"><f>IFERROR(__xludf.DUMMYFUNCTION("GOOGLETRANSLATE(""hello"",""en"",""fr"")"),"bonjour")</f><v>bonjour</v></c></row>"#,
            r#"<row r="2"><c r="B2"><v>4</v></c><c r="E2"><v>3</v></c><c r="F2"><f t="shared" si="0"/><v>8</v></c></row>"#,
            r#"<row r="3"><c r="B3"><v>3</v></c><c r="F3"><f t="shared" si="0"/><v>6</v></c></row>"#,
            "</sheetData>"
        ),
        hebrew = esc(HEBREW),
    );
    super::minimal(&body, &[], "", "")
}

fn formula(wb: &Workbook, cell: &str) -> Formula {
    let c = wb.sheets[0].cell(at(cell)).unwrap();
    Formula::clone(c.formula.as_ref().unwrap_or_else(|| panic!("{cell} has no formula")))
}

fn value(wb: &Workbook, cell: &str) -> Value {
    wb.sheets[0].cell(at(cell)).unwrap().value.clone()
}

fn assert_google_book(wb: &Workbook) {
    assert_eq!(formula(wb, "A1").text, HEBREW_MODEL);
    let e1 = formula(wb, "E1");
    assert_eq!(e1.text, "FILTER(B1:B3,B1:B3>1)");
    assert_eq!(e1.array, Some(gridcraft_core::RangeRef::parse("E1:E2").unwrap()));
    assert_eq!(formula(wb, "F1").text, "B1*2");
    assert_eq!(formula(wb, "F2").text, "B2*2");
    assert_eq!(formula(wb, "F3").text, "B3*2");
    assert_eq!(formula(wb, "G1").text, "1+(B1+B2)");
    assert_eq!(formula(wb, "H1").text, "IFERROR(__XLUDF.DUMMYFUNCTION(\"SUM(\"),5)");
    assert_eq!(formula(wb, "I1").text, "\"a\"&B1&CHAR(10)&B2");
    // GridCraft has no GOOGLETRANSLATE: the wrapper stays, so the cell shows the cached text.
    assert_eq!(formula(wb, "J1").text, "IFERROR(__XLUDF.DUMMYFUNCTION(\"GOOGLETRANSLATE(\"\"hello\"\",\"\"en\"\",\"\"fr\"\")\"),\"bonjour\")");
    // The cached values are the file's (inside an array range the reader keeps only the anchor's).
    for (cell, v) in [("A1", 40.0), ("E1", 2.0), ("F1", 2.0), ("F2", 8.0), ("F3", 6.0), ("G1", 6.0), ("H1", 5.0)] {
        assert_eq!(value(wb, cell), Value::Number(v), "{cell}");
    }
    assert_eq!(value(wb, "I1"), Value::text("a1"));
    assert_eq!(value(wb, "J1"), Value::text("bonjour"));
    // Every unwrapped formula parses.
    for cell in ["A1", "E1", "F1", "F2", "F3", "G1", "I1"] {
        assert!(formula(wb, cell).expr().is_some(), "{cell}");
    }
}

/// Reads a file as the engine opens one.
fn open(bytes: &[u8]) -> Workbook {
    read_xlsx_with(bytes, &crate::fmla::test_known_function).unwrap().0
}

#[test]
fn google_sheets_wrapper_reads_as_the_original_formula() {
    let (wb, report) = read_xlsx_with(&google_book(), &crate::fmla::test_known_function).unwrap();
    assert_google_book(&wb);
    let message = &report.warnings[0];
    assert!(message.contains("Affected cells (2 total): Data!H1, Data!J1."), "{report:?}");
    assert!(message.contains("Unsupported functions include GOOGLETRANSLATE."), "{report:?}");
    // Without a function list the reader keeps the file's formula.
    let (wb, _) = read_xlsx(&google_book()).unwrap();
    assert!(formula(&wb, "A1").text.contains("DUMMYFUNCTION"));
}

#[test]
fn google_sheets_fallback_warning_counts_cells_and_limits_examples() {
    let bytes = super::minimal(
        concat!(
            r#"<sheetData><row r="1">"#,
            r#"<c r="A1"><f t="shared" ref="A1:A5" si="0">IFERROR(__xludf.DUMMYFUNCTION("QUERY(B1)"),7)</f><v>7</v></c>"#,
            r#"<c r="C1"><f>IFERROR(__xludf.DUMMYFUNCTION("B1*2"),7)</f><v>7</v></c>"#,
            r#"<c r="D1"><f>IFERROR(1/0,7)</f><v>7</v></c>"#,
            r#"<c r="E1" t="str"><f>"IFERROR(__xludf.DUMMYFUNCTION(""QUERY(B1)""),7)"</f></c>"#,
            r#"<c r="F1"><f>IFERROR(__xludf.DUMMYFUNCTION("B1*2"),7)+IFERROR(__xludf.DUMMYFUNCTION("QUERY(B1)"),7)+IFERROR(__xludf.DUMMYFUNCTION("SPLIT(B1)"),7)</f><v>21</v></c></row>"#,
            r#"<row r="2"><c r="A2"><f t="shared" si="0"/><v>7</v></c></row>"#,
            r#"<row r="3"><c r="A3"><f t="shared" si="0"/><v>7</v></c></row>"#,
            r#"<row r="4"><c r="A4"><f t="shared" si="0"/><v>7</v></c></row>"#,
            r#"<row r="5"><c r="A5"><f t="shared" si="0"/><v>7</v></c></row></sheetData>"#,
        ),
        &[],
        "",
        "",
    );
    let (wb, report) = read_xlsx_with(&bytes, &crate::fmla::test_known_function).unwrap();
    let warnings: Vec<_> = report.warnings.iter().filter(|w| w.contains("Google Sheets")).collect();
    assert_eq!(warnings.len(), 1, "{report:?}");
    let message = warnings[0];
    assert!(message.contains("Affected cells (6 total): Data!A1, Data!F1, Data!A2, Data!A3."), "{message}");
    assert!(message.contains("Unsupported functions include QUERY, SPLIT."), "{message}");
    assert_eq!(formula(&wb, "C1").text, "B1*2");
    assert_eq!(formula(&wb, "A5").text, r#"IFERROR(__XLUDF.DUMMYFUNCTION("QUERY(B1)"),7)"#);
    assert_eq!(value(&wb, "A5"), Value::Number(7.0));
}

#[test]
fn google_sheets_warning_finds_functions_after_the_cell_example_limit() {
    let rows: String =
        ["SUM(", "SUM(", "SUM(", "SUM(", "Query(B1)", "QUERY(B1)", "SPLIT(B1)", "GOOGLETRANSLATE(B1)", "GOOGLEFINANCE(B1)", "IMPORTRANGE(B1)"]
            .into_iter()
            .enumerate()
            .map(|(index, inner)| {
                let row = index + 1;
                let cached = row + 40;
                format!(r#"<row r="{row}"><c r="A{row}"><f>IFERROR(__xludf.DUMMYFUNCTION("{inner}"),{cached})</f><v>{cached}</v></c></row>"#)
            })
            .collect();
    let bytes = super::minimal(&format!("<sheetData>{rows}</sheetData>"), &[], "", "");
    let (wb, report) = read_xlsx_with(&bytes, &crate::fmla::test_known_function).unwrap();
    let message = report.warnings.iter().find(|message| message.starts_with("Some Google Sheets formulas ")).unwrap();
    assert!(message.contains("Affected cells (10 total): Data!A1, Data!A2, Data!A3, Data!A4."), "{message}");
    assert!(message.ends_with("Unsupported functions include QUERY, SPLIT, GOOGLETRANSLATE, GOOGLEFINANCE."), "{message}");
    assert_eq!(formula(&wb, "A5").text, r#"IFERROR(__XLUDF.DUMMYFUNCTION("Query(B1)"),45)"#);
    assert_eq!(value(&wb, "A5"), Value::Number(45.0));
}

#[test]
fn google_sheets_warning_counts_array_cells_and_ignores_local_lambda_calls() {
    let bytes = super::minimal(
        concat!(
            r#"<sheetData><row r="1">"#,
            r#"<c r="B1"><f t="array" ref="B1:C2">IFERROR(__xludf.DUMMYFUNCTION("LET(localCalc,LAMBDA(x,x+1),localCalc(3)+QUERY(A3))"),7)</f><v>7</v></c>"#,
            r#"<c r="C1"><v>7</v></c>"#,
            r#"<c r="E1"><f>IFERROR(__xludf.DUMMYFUNCTION("SPLIT(A3)"),9)</f><v>9</v></c></row>"#,
            r#"<row r="2"><c r="B2"><v>7</v></c><c r="C2"><v>7</v></c></row></sheetData>"#,
        ),
        &[],
        "",
        "",
    );
    let (wb, report) = read_xlsx_with(&bytes, &crate::fmla::test_known_function).unwrap();
    let message = report.warnings.iter().find(|message| message.starts_with(crate::GOOGLE_SHEETS_ADVISORY_PREFIX)).unwrap();
    assert!(message.contains("Affected cells (5 total): Data!B1:C2, Data!E1."), "{message}");
    assert!(message.ends_with("Unsupported functions include QUERY, SPLIT."), "{message}");
    assert_eq!(formula(&wb, "B1").array, gridcraft_core::RangeRef::parse("B1:C2"));
    assert_eq!(value(&wb, "B1"), Value::Number(7.0));
}

/// Saving writes the real formula, with the file prefixes Excel expects, as for any formula
/// GridCraft reads; reopening gives the same workbook.
#[test]
fn google_sheets_wrapper_saves_the_real_formula() {
    let wb = open(&google_book());
    let saved = write_xlsx(&wb).unwrap();
    let mut pkg = Package::open(&saved).unwrap();
    let xml = String::from_utf8(pkg.read("xl/worksheets/sheet1.xml").unwrap().unwrap()).unwrap();
    assert!(xml.contains("MAX(IFERROR(MAX(_xlfn._xlws.FILTER(ROW(C:C),C:C=\"שולם\")),0)"), "{xml}");
    assert!(xml.contains("_xlfn._xlws.FILTER(B1:B3,B1:B3&gt;1)"), "{xml}");
    // Only the formula whose inner text doesn't parse and the Google-only one keep their wrapper.
    assert_eq!(xml.matches("DUMMYFUNCTION").count(), 2, "{xml}");
    assert_google_book(&open(&saved));
}

#[test]
fn google_sheets_wrapper_keeps_prefixes_on_surviving_and_inserted_calls() {
    let book = super::minimal(
        concat!(
            r#"<sheetData><row r="1">"#,
            r#"<c r="A1"><f>_xlfn.FUTUREFUNC(A3)+_xlfn.IFERROR(__xludf.DUMMYFUNCTION("B1+2"),_xlfn.FUTUREFUNC(C3))</f><v>5</v></c>"#,
            r#"<c r="B1"><f>IFERROR(__xludf.DUMMYFUNCTION("_xlfn.FILTER(A3:A5,C3:C5)"),_xlfn._xlws.FILTER(D3:D5,C3:C5))+_xlfn._xlws.FILTER(E3:E5,C3:C5)</f><v>3</v></c>"#,
            "</row></sheetData>"
        ),
        &[],
        "",
        "",
    );
    let wb = open(&book);
    assert_eq!(formula(&wb, "A1").text, "FUTUREFUNC(A3)+(B1+2)");
    assert_eq!(formula(&wb, "B1").text, "FILTER(A3:A5,C3:C5)+FILTER(E3:E5,C3:C5)");
    let saved = write_xlsx(&wb).unwrap();
    let mut pkg = Package::open(&saved).unwrap();
    let xml = String::from_utf8(pkg.read("xl/worksheets/sheet1.xml").unwrap().unwrap()).unwrap();
    assert!(xml.contains("_xlfn.FUTUREFUNC(A3)+(B1+2)</f>"), "{xml}");
    assert!(xml.contains("_xlfn.FILTER(A3:A5,C3:C5)+_xlfn._xlws.FILTER(E3:E5,C3:C5)</f>"), "{xml}");
    for cell in ["A1", "B1"] {
        let reopened = formula(&open(&saved), cell);
        let first = formula(&wb, cell);
        assert_eq!((reopened.text, reopened.file_functions), (first.text, first.file_functions));
    }
}
