//! The document category and the manager survive an open and a save (ECMA-376 Part 1 §15.2.12.2 core properties, §22.2.2.3
//! `Manager`), and the manager, being a person's name, goes with the other personal details when they are not saved.

use std::io::Read;

use super::make_zip;
use crate::{read_xlsx, write_xlsx};

const CORE: &str = r#"<?xml version="1.0"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Plan</dc:title><cp:category>Budgets</cp:category></cp:coreProperties>"#;
const APP: &str = r#"<?xml version="1.0"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Manager>Alex Example</Manager><Company>Example Co</Company></Properties>"#;
const ROOT_RELS: &str = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/></Relationships>"#;
const WORKBOOK: &str = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
const WORKBOOK_RELS: &str = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
const SHEET: &str = r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#;

fn package() -> Vec<u8> {
    make_zip(&[
        ("[Content_Types].xml", super::CT.as_bytes()),
        ("_rels/.rels", ROOT_RELS.as_bytes()),
        ("docProps/core.xml", CORE.as_bytes()),
        ("docProps/app.xml", APP.as_bytes()),
        ("xl/workbook.xml", WORKBOOK.as_bytes()),
        ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS.as_bytes()),
        ("xl/worksheets/sheet1.xml", SHEET.as_bytes()),
    ])
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    zip.by_name(name).unwrap().read_to_string(&mut text).unwrap();
    text
}

#[test]
fn category_and_manager_are_written_back() {
    let (wb, _) = read_xlsx(&package()).unwrap();
    let saved = write_xlsx(&wb).unwrap();
    let (core, app) = (part(&saved, "docProps/core.xml"), part(&saved, "docProps/app.xml"));
    assert!(core.contains("Budgets"), "category lost: {core}");
    assert!(app.contains("Alex Example"), "manager lost: {app}");
    // And they are still read from what was written.
    let (again, _) = read_xlsx(&saved).unwrap();
    assert_eq!(part(&write_xlsx(&again).unwrap(), "docProps/app.xml"), app);
}

#[test]
fn the_manager_is_not_saved_when_personal_details_are_removed() {
    let (mut wb, _) = read_xlsx(&package()).unwrap();
    wb.remove_personal_info = true;
    let saved = write_xlsx(&wb).unwrap();
    assert!(!part(&saved, "docProps/app.xml").contains("Alex Example"));
    assert!(part(&saved, "docProps/core.xml").contains("Budgets"), "the category is not personal");
}
