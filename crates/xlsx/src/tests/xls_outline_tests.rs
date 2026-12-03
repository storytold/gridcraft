//! Where an .xls sheet's outline summaries sit reaches the model and the saved .xlsx. WsBool is assembled here from
//! [MS-XLS] 2.4.351; no Excel-produced file is used.

use super::xls_tests::{cat, compound, rec, u16s};
use crate::{read_xls, read_xlsx, write_xlsx};

fn xls_with(ws_bool: u16) -> Vec<u8> {
    let bof = |dt: u16| rec(0x0809, &cat(&[&u16s(&[0x0600, dt, 0x0DBB, 0x07CC]), &[0; 8]]));
    let eof = || rec(0x000A, &[]);
    let globals = |pos: u32| cat(&[&bof(0x0005), &rec(0x0085, &cat(&[&pos.to_le_bytes(), &[0, 0, 6, 0], b"Sheet1"])), &eof()]);
    let sheet = cat(&[&bof(0x0010), &rec(0x0081, &ws_bool.to_le_bytes()), &eof()]);
    compound("Workbook", &cat(&[&globals(globals(0).len() as u32), &sheet]))
}

const ROWS_BELOW: u16 = 0x0040;
const COLS_RIGHT: u16 = 0x0080;

fn summaries(ws_bool: u16) -> (bool, bool) {
    let (wb, _) = read_xls(&xls_with(ws_bool)).unwrap();
    let s = wb.sheet(0).unwrap();
    (s.summary_below, s.summary_right)
}

#[test]
fn outline_summaries_sit_where_the_xls_sheet_put_them() {
    assert_eq!(summaries(ROWS_BELOW | COLS_RIGHT), (true, true));
    assert_eq!(summaries(COLS_RIGHT), (false, true), "rows above");
    assert_eq!(summaries(ROWS_BELOW), (true, false), "columns left");
}

#[test]
fn what_the_xls_had_survives_saving_as_xlsx() {
    let (wb, _) = read_xls(&xls_with(COLS_RIGHT)).unwrap();
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!((back.sheet(0).unwrap().summary_below, back.sheet(0).unwrap().summary_right), (false, true));
}
