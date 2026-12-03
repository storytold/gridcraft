//! The page setup of an .xls sheet reaches the model and the saved .xlsx. Every record is assembled here from [MS-XLS]; no
//! Excel-produced file is used.

use gridcraft_model::{Orientation, PageOrder};

use super::xls_tests::{cat, compound, rec, u16s};
use crate::{read_xls, read_xlsx, write_xlsx};

fn xls_with(sheet_records: &[Vec<u8>]) -> Vec<u8> {
    let bof = |dt: u16| rec(0x0809, &cat(&[&u16s(&[0x0600, dt, 0x0DBB, 0x07CC]), &[0; 8]]));
    let eof = || rec(0x000A, &[]);
    let globals = |pos: u32| cat(&[&bof(0x0005), &rec(0x0085, &cat(&[&pos.to_le_bytes(), &[0, 0, 6, 0], b"Sheet1"])), &eof()]);
    let sheet = cat(&[&bof(0x0010), &sheet_records.concat(), &eof()]);
    compound("Workbook", &cat(&[&globals(globals(0).len() as u32), &sheet]))
}

/// Setup: paper, scale, first page, fit width and height, flags, header and footer margins.
fn setup(paper: u16, scale: u16, first: u16, fit: (u16, u16), flags: u16, margins: (f64, f64)) -> Vec<u8> {
    rec(0x00A1, &cat(&[&u16s(&[paper, scale, first, fit.0, fit.1, flags, 600, 600]), &margins.0.to_le_bytes(), &margins.1.to_le_bytes(), &[1, 0]]))
}

fn xstr(s: &str) -> Vec<u8> {
    cat(&[&(s.len() as u16).to_le_bytes(), &[0], s.as_bytes()])
}

const USE_FIRST_PAGE: u16 = 0x0080;

fn records() -> Vec<Vec<u8>> {
    vec![
        // Landscape (bit 1 clear), pages numbered across, from page 3.
        setup(9, 85, 3, (2, 4), USE_FIRST_PAGE | 0x0001, (0.4, 0.6)),
        rec(0x0081, &u16s(&[0x0100])),
        rec(0x0026, &0.5f64.to_le_bytes()),
        rec(0x0083, &u16s(&[1])),
        rec(0x002B, &u16s(&[1])),
        rec(0x0014, &xstr("&CTop line")),
        rec(0x001B, &cat(&[&u16s(&[2]), &u16s(&[10, 0, 255]), &u16s(&[30, 0, 255])])),
    ]
}

#[test]
fn an_xls_sheets_page_setup_is_in_the_model() {
    let (wb, _) = read_xls(&xls_with(&records())).unwrap();
    let p = &wb.sheet(0).unwrap().print;
    assert_eq!(p.orientation, Orientation::Landscape);
    assert_eq!((p.scale, p.fit_to, p.first_page_number), (85, Some((2, 4)), Some(3)));
    assert_eq!(p.page_order, PageOrder::OverThenDown);
    assert_eq!((p.margins[0], p.margins[4], p.margins[5]), (0.5, 0.4, 0.6));
    assert!(p.center_h && !p.center_v && p.gridlines && !p.headings);
    assert_eq!((p.header.as_str(), p.row_breaks.clone()), ("&CTop line", vec![10, 30]));
    assert_eq!(p.paper, "A4", "paper size 9");
}

#[test]
fn what_the_xls_had_survives_saving_as_xlsx() {
    let (wb, _) = read_xls(&xls_with(&records())).unwrap();
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let (a, b) = (&wb.sheet(0).unwrap().print, &back.sheet(0).unwrap().print);
    assert_eq!((b.orientation, b.scale, b.fit_to, b.paper.as_str()), (Orientation::Landscape, 85, Some((2, 4)), "A4"));
    assert_eq!((a.margins, a.header.clone(), a.row_breaks.clone()), (b.margins, b.header.clone(), b.row_breaks.clone()));
    assert_eq!(b.header, "&CTop line");
}

#[test]
fn a_sheet_that_never_set_its_printer_stays_portrait_at_full_scale() {
    // fNoPls (0x0004): the paper, scale and orientation bits mean nothing, whatever they hold.
    let (wb, _) = read_xls(&xls_with(&[setup(9, 300, 1, (1, 1), 0x0004, (0.3, 0.3))])).unwrap();
    let p = &wb.sheet(0).unwrap().print;
    assert_eq!((p.orientation, p.scale), (Orientation::Portrait, 100));
}
