//! A print area of several areas (`Sheet!$A$1:$C$9,Sheet!$F$1:$H$9`) is kept whole through an open and a save; a comma in a
//! quoted sheet name is not a separator (ECMA-376 Part 1 §18.2.5 `definedName`, `_xlnm.Print_Area`).

use std::io::Read;

use super::make_zip;
use crate::{read_xlsx, write_xlsx};

fn package(sheet_name: &str, print_area: &str) -> Vec<u8> {
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="{sheet_name}" sheetId="1" r:id="rId1"/></sheets><definedNames><definedName name="_xlnm.Print_Area" localSheetId="0">{print_area}</definedName></definedNames></workbook>"#
    );
    let rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
    let sheet = r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#;
    make_zip(&[
        ("[Content_Types].xml", super::CT.as_bytes()),
        ("_rels/.rels", super::ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ])
}

fn print_area_name(bytes: &[u8]) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    zip.by_name("xl/workbook.xml").unwrap().read_to_string(&mut xml).unwrap();
    let start = xml.find("_xlnm.Print_Area").expect("a print area name");
    let from = xml[start..].find('>').unwrap() + start + 1;
    xml[from..from + xml[from..].find("</definedName>").unwrap()].to_string()
}

#[test]
fn every_area_of_a_print_area_is_written_back() {
    let (wb, _) = read_xlsx(&package("Data", "Data!$A$1:$C$9,Data!$F$1:$H$9")).unwrap();
    let name = print_area_name(&write_xlsx(&wb).unwrap());
    assert!(name.contains("$A$1:$C$9") && name.contains("$F$1:$H$9"), "{name}");
    assert_eq!(name.matches("Data!").count(), 2, "each area names its sheet: {name}");
}

#[test]
fn a_comma_in_the_sheet_name_does_not_split_the_areas() {
    let (wb, _) = read_xlsx(&package("Q1, East", "'Q1, East'!$A$1:$C$9,'Q1, East'!$F$1:$H$9")).unwrap();
    let name = print_area_name(&write_xlsx(&wb).unwrap());
    assert!(name.contains("$A$1:$C$9") && name.contains("$F$1:$H$9"), "{name}");
}
