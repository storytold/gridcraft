//! An auto filter's `ref` is a cell range from corner to corner (ECMA-376 Part 1 §18.3.1.2): a filter over whole columns is not
//! written as `A:C`.

use std::io::Read;

use gridcraft_core::RangeRef;
use gridcraft_model::{AutoFilter, Workbook};

use crate::{read_xlsx, write_xlsx};

fn sheet_xml(bytes: &[u8]) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    zip.by_name("xl/worksheets/sheet1.xml").unwrap().read_to_string(&mut text).unwrap();
    text
}

#[test]
fn a_filter_over_whole_columns_is_written_with_its_first_and_last_cell() {
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().autofilter = Some(AutoFilter { range: RangeRef::cols(0, 2), criteria: vec![] });
    let saved = write_xlsx(&wb).unwrap();
    let xml = sheet_xml(&saved);
    let at = xml.find("<autoFilter ref=\"").expect("an auto filter") + "<autoFilter ref=\"".len();
    let range = &xml[at..at + xml[at..].find('"').unwrap()];
    assert_eq!(range, "A1:C1048576");
    // It reads back as the same columns.
    let (back, _) = read_xlsx(&saved).unwrap();
    let kept = back.sheet(0).unwrap().autofilter.as_ref().unwrap().range;
    assert_eq!(kept, RangeRef::cols(0, 2));
}
