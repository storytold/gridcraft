//! Worksheet settings the model has no field for stay as the file had them through an open and a save, in the order the schema
//! gives (ECMA-376 Part 1 §18.3.1.99 `worksheet`): `sheetCalcPr`, `dataConsolidate`, `phoneticPr` and `cellWatches`.

use std::io::Read;

use super::make_zip;
use crate::{read_xlsx, write_xlsx};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const WORKBOOK: &str = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const RELS: &str = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;

fn sheet_after_roundtrip(sheet_body: &str) -> String {
    roundtrip_parts(sheet_body, None).0
}

/// The saved sheet and the saved styles part, for a file whose styles part is `styles` when given.
fn roundtrip_parts(sheet_body: &str, styles: Option<&str>) -> (String, String) {
    let sheet = format!(r#"<?xml version="1.0"?><worksheet xmlns="{NS}">{sheet_body}</worksheet>"#);
    let rels = RELS.replace("</Relationships>", &format!(r#"<Relationship Id="rId2" Type="{REL}/styles" Target="styles.xml"/></Relationships>"#));
    let mut parts = vec![
        ("[Content_Types].xml", super::CT.as_bytes()),
        ("_rels/.rels", super::ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", WORKBOOK.as_bytes()),
        ("xl/_rels/workbook.xml.rels", if styles.is_some() { rels.as_bytes() } else { RELS.as_bytes() }),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ];
    if let Some(s) = styles {
        parts.push(("xl/styles.xml", s.as_bytes()));
    }
    let bytes = make_zip(&parts);
    let (wb, _) = read_xlsx(&bytes).unwrap();
    let saved = write_xlsx(&wb).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(saved)).unwrap();
    let mut out = String::new();
    zip.by_name("xl/worksheets/sheet1.xml").unwrap().read_to_string(&mut out).unwrap();
    let mut saved_styles = String::new();
    zip.by_name("xl/styles.xml").unwrap().read_to_string(&mut saved_styles).unwrap();
    (out, saved_styles)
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

/// A styles part with three fonts: Normal, a bold one, and one that only the sheet's `phoneticPr` can name.
const THREE_FONTS: &str = r#"<?xml version="1.0"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="3"><font><sz val="11"/><name val="Alpha"/></font><font><b/><sz val="11"/><name val="Alpha"/></font><font><i/><sz val="9"/><name val="Beta Ruby"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" applyFont="1"/></cellXfs></styleSheet>"#;

/// The face name of font `id` in a saved styles part.
fn saved_font_name(styles: &str, id: usize) -> Option<String> {
    let root = crate::xml::parse(styles.as_bytes()).unwrap();
    let font = root.child("fonts")?.kids("font").nth(id)?;
    font.child("name")?.attr("val").map(str::to_string)
}

fn phonetic_font_id(sheet: &str) -> usize {
    let at = sheet.find("<phoneticPr").expect("phoneticPr kept");
    let rest = &sheet[at..];
    let rest = &rest[rest.find("fontId=\"").unwrap() + 8..];
    rest[..rest.find('"').unwrap()].parse().unwrap()
}

#[test]
fn a_phonetic_font_no_cell_format_uses_is_kept_and_named_by_its_new_index() {
    let body = r#"<sheetData><row r="1"><c r="A1" s="1"><v>1</v></c></row></sheetData><phoneticPr fontId="2" type="Hiragana"/>"#;
    let (sheet, styles) = roundtrip_parts(body, Some(THREE_FONTS));
    assert_eq!(saved_font_name(&styles, phonetic_font_id(&sheet)).as_deref(), Some("Beta Ruby"), "{sheet} {styles}");
    assert!(sheet.contains("Hiragana"), "{sheet}");
}

#[test]
fn a_phonetic_font_that_a_cell_format_uses_shares_its_font() {
    let body = r#"<sheetData><row r="1"><c r="A1" s="1"><v>1</v></c></row></sheetData><phoneticPr fontId="1"/>"#;
    let (sheet, styles) = roundtrip_parts(body, Some(THREE_FONTS));
    let id = phonetic_font_id(&sheet);
    assert_eq!(saved_font_name(&styles, id).as_deref(), Some("Alpha"));
    // The font of the cell's own format: Normal has the same name.
    let cell = crate::xml::parse(sheet.as_bytes()).unwrap();
    let cell = cell.child("sheetData").and_then(|d| d.child("row")).and_then(|r| r.child("c")).unwrap();
    let xf: usize = cell.attr("s").unwrap().parse().unwrap();
    let root = crate::xml::parse(styles.as_bytes()).unwrap();
    let font = root.child("cellXfs").and_then(|x| x.kids("xf").nth(xf)).and_then(|x| x.attr("fontId")).map(str::to_string);
    assert_eq!(font, Some(id.to_string()), "{sheet} {styles}");
    assert_eq!(styles.matches("<b/>").count(), 1, "the bold font is written once: {styles}");
}

#[test]
fn a_phonetic_font_that_does_not_exist_is_written_as_the_normal_font() {
    let body = r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><phoneticPr fontId="9"/>"#;
    let (sheet, _) = roundtrip_parts(body, Some(THREE_FONTS));
    assert_eq!(phonetic_font_id(&sheet), 0, "{sheet}");
}
