//! Text that is text because of an apostrophe says so in the file, or Excel turns it into a number
//! as soon as the cell is edited.

use std::io::Read;

use gridcraft_core::{CellRef, Value};
use gridcraft_model::{Cell, NumFmt, Workbook};

use crate::{read_xlsx, write_xlsx};

fn part(bytes: &[u8], name: &str) -> crate::xml::El {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = Vec::new();
    zip.by_name(name).unwrap().read_to_end(&mut xml).unwrap();
    crate::xml::parse(&xml).unwrap()
}

/// Whether the format of each cell of the first sheet's first column has the prefix.
fn prefixed(bytes: &[u8]) -> Vec<bool> {
    let styles = part(bytes, "xl/styles.xml");
    let formats: Vec<bool> = styles.child("cellXfs").unwrap().kids("xf").map(|x| x.flag("quotePrefix", false)).collect();
    let sheet = part(bytes, "xl/worksheets/sheet1.xml");
    let rows = sheet.child("sheetData").unwrap().kids("row");
    rows.map(|r| formats[r.child("c").unwrap().attr_u32("s").unwrap_or(0) as usize]).collect()
}

#[test]
fn text_that_would_be_read_as_something_else_keeps_its_apostrophe() {
    let mut wb = Workbook::new();
    let mut bold = wb.styles.get(Default::default()).clone();
    bold.font.bold = true;
    let as_text = gridcraft_model::Style { num_fmt: NumFmt::new("@"), ..bold.clone() };
    let (bold, as_text) = (wb.styles.intern(bold), wb.styles.intern(as_text));
    let cells = [
        (Value::text("00123"), bold, true),
        (Value::text("00123"), Default::default(), true),
        (Value::text("TRUE"), bold, true),
        (Value::text("1/2/2026"), bold, true),
        (Value::text("=A1"), bold, true),
        (Value::text("'quoted"), bold, true),
        (Value::text("Unit 5"), bold, false),
        (Value::Number(123.0), bold, false),
        // Formatted as Text, it stays text without one.
        (Value::text("00123"), as_text, false),
    ];
    for (r, (value, style, _)) in cells.iter().enumerate() {
        wb.sheet_mut(0).unwrap().set_cell(CellRef::new(r as u32, 0), Cell { style: *style, ..Cell::value(value.clone()) });
    }
    let expected: Vec<bool> = cells.iter().map(|c| c.2).collect();
    let bytes = write_xlsx(&wb).unwrap();
    assert_eq!(prefixed(&bytes), expected);

    let (back, _) = read_xlsx(&bytes).unwrap();
    let sheet = back.sheet(0).unwrap();
    for (r, (value, style, _)) in cells.iter().enumerate() {
        let cell = sheet.cell(CellRef::new(r as u32, 0)).unwrap();
        assert_eq!((&cell.value, back.styles.get(cell.style)), (value, wb.styles.get(*style)));
    }
    let again = write_xlsx(&back).unwrap();
    assert_eq!(prefixed(&again), expected);
    let formats = |bytes: &[u8]| part(bytes, "xl/styles.xml").child("cellXfs").unwrap().kids("xf").count();
    assert_eq!(formats(&again), formats(&bytes), "saving again adds no formats");
}

/// Excel reads what is typed in the reader's region, and the file doesn't say which that is, so
/// text is marked when either the workbook's region or en-US would read it as something else.
#[test]
fn numbers_and_dates_of_the_workbooks_region_keep_their_apostrophe_too() {
    let texts = ["1,5", "05.12.2026", "Mar 4, 2026", "1.5", "Unit 1,5", "10:30:15,1234"];
    let marked = |region: &str| {
        let mut wb = Workbook::new();
        wb.region = gridcraft_core::region::find(region).unwrap();
        for (r, text) in texts.iter().enumerate() {
            wb.sheet_mut(0).unwrap().set_cell(CellRef::new(r as u32, 0), Cell::value(Value::text(*text)));
        }
        prefixed(&write_xlsx(&wb).unwrap())
    };
    assert_eq!(marked("de-DE"), [true, true, true, true, false, true]);
    assert_eq!(marked("en-US"), [false, true, true, true, false, false]);
}
