//! The zoom and frozen panes of an .xls sheet reach the model and the saved .xlsx. Every record is assembled here from
//! [MS-XLS] (Window2, Scl, Pane); no Excel-produced file is used.

use super::xls_tests::{cat, compound, rec, u16s};
use crate::{read_xls, read_xlsx, write_xlsx};

fn xls_with(sheet_records: &[Vec<u8>]) -> Vec<u8> {
    let bof = |dt: u16| rec(0x0809, &cat(&[&u16s(&[0x0600, dt, 0x0DBB, 0x07CC]), &[0; 8]]));
    let eof = || rec(0x000A, &[]);
    let globals = |pos: u32| cat(&[&bof(0x0005), &rec(0x0085, &cat(&[&pos.to_le_bytes(), &[0, 0, 6, 0], b"Sheet1"])), &eof()]);
    let sheet = cat(&[&bof(0x0010), &sheet_records.concat(), &eof()]);
    compound("Workbook", &cat(&[&globals(globals(0).len() as u32), &sheet]))
}

/// Window2 (gridlines on), with `fFrozen` when `frozen`.
fn window2(frozen: bool) -> Vec<u8> {
    let flags = 0x0002 | if frozen { 0x0008 } else { 0 };
    rec(0x023E, &cat(&[&u16s(&[flags, 0, 0]), &[0; 4], &u16s(&[0, 0]), &[0; 4]]))
}

fn records() -> Vec<Vec<u8>> {
    // Zoom 3/2 (150 percent); two columns and three rows frozen.
    vec![window2(true), rec(0x00A0, &u16s(&[3, 2])), rec(0x0041, &u16s(&[2, 3, 3, 2, 0]))]
}

#[test]
fn an_xls_sheets_zoom_and_frozen_panes_are_in_the_model() {
    let (wb, _) = read_xls(&xls_with(&records())).unwrap();
    let s = wb.sheet(0).unwrap();
    assert_eq!((s.zoom, s.freeze), (150, Some((3, 2))), "rows, then columns");
    let (plain, _) = read_xls(&xls_with(&[window2(false)])).unwrap();
    let p = plain.sheet(0).unwrap();
    assert_eq!((p.zoom, p.freeze), (100, None));
}

#[test]
fn what_the_xls_had_survives_saving_as_xlsx() {
    let (wb, _) = read_xls(&xls_with(&records())).unwrap();
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let b = back.sheet(0).unwrap();
    assert_eq!((b.zoom, b.freeze), (150, Some((3, 2))));
}
