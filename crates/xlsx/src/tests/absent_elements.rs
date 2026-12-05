//! A worksheet written without `pageMargins` or `sheetFormatPr` stays without them through an open and a save, unless the user
//! changed what they say (ECMA-376 Part 1 §18.3.1.62 `pageMargins`, §18.3.1.81 `sheetFormatPr`): the viewer's own margins and
//! default row height then still apply, as they did.

use std::io::Read;

use super::make_zip;
use crate::{read_xlsx, write_xlsx};

const WORKBOOK: &str = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
const RELS: &str = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
const SHEET_DATA: &str = r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData>"#;

fn package(format_pr: &str, margins: &str) -> Vec<u8> {
    package_in(format_pr, margins, "http://schemas.openxmlformats.org/spreadsheetml/2006/main")
}

/// The package with its workbook and worksheet in the main namespace `ns`.
fn package_in(format_pr: &str, margins: &str, ns: &str) -> Vec<u8> {
    let sheet = format!(r#"<?xml version="1.0"?><worksheet xmlns="{ns}">{format_pr}{SHEET_DATA}{margins}</worksheet>"#);
    // A package is Strict when its root relationship to the workbook has the Strict type.
    let root_rels = if ns.contains("purl.oclc.org") {
        super::ROOT_RELS.replace("http://schemas.openxmlformats.org/officeDocument/2006", &["http:/", "/purl.oclc.org/ooxml/officeDocument"].concat())
    } else {
        super::ROOT_RELS.to_string()
    };
    make_zip(&[
        ("[Content_Types].xml", super::CT.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", WORKBOOK.replace("http://schemas.openxmlformats.org/spreadsheetml/2006/main", ns).as_bytes()),
        ("xl/_rels/workbook.xml.rels", RELS.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ])
}

fn sheet_xml(bytes: &[u8]) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut out = String::new();
    zip.by_name("xl/worksheets/sheet1.xml").unwrap().read_to_string(&mut out).unwrap();
    out
}

#[test]
fn elements_the_file_lacked_are_not_added() {
    let (wb, _) = read_xlsx(&package("", "")).unwrap();
    let xml = sheet_xml(&write_xlsx(&wb).unwrap());
    assert!(!xml.contains("<pageMargins") && !xml.contains("<sheetFormatPr"), "{xml}");
}

#[test]
fn elements_the_file_had_are_kept_even_at_their_defaults() {
    let with = package(
        r#"<sheetFormatPr defaultRowHeight="15"/>"#,
        r#"<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>"#,
    );
    let (wb, _) = read_xlsx(&with).unwrap();
    let xml = sheet_xml(&write_xlsx(&wb).unwrap());
    assert!(xml.contains("<pageMargins") && xml.contains("<sheetFormatPr"), "{xml}");
}

#[test]
fn a_change_after_reading_is_written_whether_the_file_had_the_element_or_not() {
    let (mut wb, _) = read_xlsx(&package("", "")).unwrap();
    let sheet = wb.sheet_mut(0).unwrap();
    sheet.print.margins[0] = 1.25;
    sheet.default_row_height += 10.0;
    let xml = sheet_xml(&write_xlsx(&wb).unwrap());
    assert!(xml.contains("<pageMargins") && xml.contains("<sheetFormatPr"), "{xml}");
}

#[test]
fn a_strict_file_lacking_them_stays_without_them_too() {
    let (wb, _) = read_xlsx(&package_in("", "", &["http:/", "/purl.oclc.org/ooxml/spreadsheetml/main"].concat())).unwrap();
    let xml = sheet_xml(&write_xlsx(&wb).unwrap());
    assert!(!xml.contains("<pageMargins") && !xml.contains("<sheetFormatPr"), "{xml}");
}
