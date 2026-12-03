//! Worksheet settings the model has no field for stay as the file had them through an open and a save, in the order the schema
//! gives (ECMA-376 Part 1 §18.3.1.99 `worksheet`): `sheetCalcPr`, `dataConsolidate`, `phoneticPr` and `cellWatches`.

use std::io::Read;

use super::make_zip;
use crate::{read_xlsx, write_xlsx};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const WORKBOOK: &str = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
const RELS: &str = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;

fn sheet_after_roundtrip(sheet_body: &str) -> String {
    let sheet = format!(r#"<?xml version="1.0"?><worksheet xmlns="{NS}">{sheet_body}</worksheet>"#);
    let bytes = make_zip(&[
        ("[Content_Types].xml", super::CT.as_bytes()),
        ("_rels/.rels", super::ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", WORKBOOK.as_bytes()),
        ("xl/_rels/workbook.xml.rels", RELS.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ]);
    let (wb, _) = read_xlsx(&bytes).unwrap();
    let saved = write_xlsx(&wb).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(saved)).unwrap();
    let mut out = String::new();
    zip.by_name("xl/worksheets/sheet1.xml").unwrap().read_to_string(&mut out).unwrap();
    out
}

/// `<name attrs>kids</name>`.
fn el(name: &str, attrs: &str, kids: &str) -> String {
    format!("<{name}{attrs}>{kids}</{name}>")
}

#[test]
fn calculation_consolidation_phonetic_and_watch_settings_are_written_back_in_schema_order() {
    let data = r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData>"#;
    let consolidate = el("dataConsolidate", " function=\"max\"", &el("dataRefs", " count=\"1\"", "<dataRef ref=\"C3:C9\" sheet=\"Data\"/>"));
    let watches = el("cellWatches", "", "<cellWatch r=\"B7\"/>");
    let body = format!("{data}<sheetCalcPr fullCalcOnLoad=\"1\"/>{consolidate}<phoneticPr fontId=\"2\" type=\"halfwidthKatakana\"/>{watches}");
    let out = sheet_after_roundtrip(&body);
    let at: Vec<Option<usize>> =
        ["</sheetData>", "<sheetCalcPr", "<dataConsolidate", "<phoneticPr", "<cellWatches"].iter().map(|t| out.find(t)).collect();
    assert!(at.iter().all(Option::is_some), "a setting was dropped: {out}");
    assert!(at.windows(2).all(|w| w[0] < w[1]), "not in schema order: {at:?}");
    for kept in ["fullCalcOnLoad=\"1\"", "function=\"max\"", "C3:C9", "halfwidthKatakana", "B7"] {
        assert!(out.contains(kept), "{kept} lost: {out}");
    }
}

#[test]
fn a_sheet_without_them_gets_none() {
    let out = sheet_after_roundtrip(r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData>"#);
    assert!(!["sheetCalcPr", "dataConsolidate", "phoneticPr", "cellWatches"].iter().any(|t| out.contains(t)), "{out}");
}

#[test]
fn the_calculation_settings_come_before_the_sheet_protection() {
    let body = r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><sheetCalcPr fullCalcOnLoad="1"/><sheetProtection sheet="1"/>"#;
    let out = sheet_after_roundtrip(body);
    let (calc, protection) = (out.find("<sheetCalcPr"), out.find("<sheetProtection"));
    assert!(calc.is_some() && protection.is_some() && calc < protection, "{out}");
}

#[test]
fn a_consolidation_from_another_workbook_is_not_written_without_its_relationship() {
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let source = format!("<dataRef ref=\"A1:B2\" xmlns:r=\"{rel}\" r:id=\"rId9\"/>");
    let consolidate = el("dataConsolidate", " function=\"sum\"", &el("dataRefs", " count=\"1\"", &source));
    let body = format!(r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData>{consolidate}"#);
    let out = sheet_after_roundtrip(&body);
    assert!(!out.contains("<dataRef ref=\"A1:B2\" id="), "{out}");
}
