//! The default column width of an .xls sheet reaches the model and the saved .xlsx. Every record is assembled here from
//! [MS-XLS] 2.4.269 and 2.4.89; no Excel-produced file is used.

use gridcraft_model::DEFAULT_COL_WIDTH;

use super::xls_tests::{cat, compound, rec, u16s};
use crate::{read_xls, read_xlsx, write_xlsx};

fn xls_with(sheet_records: &[Vec<u8>]) -> Vec<u8> {
    let bof = |dt: u16| rec(0x0809, &cat(&[&u16s(&[0x0600, dt, 0x0DBB, 0x07CC]), &[0; 8]]));
    let eof = || rec(0x000A, &[]);
    let globals = |pos: u32| cat(&[&bof(0x0005), &rec(0x0085, &cat(&[&pos.to_le_bytes(), &[0, 0, 6, 0], b"Sheet1"])), &eof()]);
    let sheet = cat(&[&bof(0x0010), &sheet_records.concat(), &rec(0x0203, &cat(&[&u16s(&[0, 0, 0]), &7.0f64.to_le_bytes()])), &eof()]);
    compound("Workbook", &cat(&[&globals(globals(0).len() as u32), &sheet]))
}

fn default_width(sheet_records: &[Vec<u8>]) -> f32 {
    read_xls(&xls_with(sheet_records)).unwrap().0.sheet(0).unwrap().default_col_width
}

#[test]
fn a_standard_width_the_sheet_states_is_its_default_column_width() {
    let standard = |w: u16| rec(0x0099, &w.to_le_bytes());
    // 24.5 and 3 characters, in 1/256 of a character.
    let (wide, narrow) = (default_width(&[standard(6272)]), default_width(&[standard(768)]));
    assert!(wide > DEFAULT_COL_WIDTH && narrow < DEFAULT_COL_WIDTH, "{wide} {narrow}");
    assert_eq!(default_width(&[]), DEFAULT_COL_WIDTH, "a sheet that states none keeps the default");
    assert_eq!(default_width(&[rec(0x0055, &8u16.to_le_bytes())]), DEFAULT_COL_WIDTH, "Excel's own default width");
}

#[test]
fn the_default_column_width_survives_saving_as_xlsx() {
    let (wb, _) = read_xls(&xls_with(&[rec(0x0099, &6272u16.to_le_bytes())])).unwrap();
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert!(back.sheet(0).unwrap().default_col_width > DEFAULT_COL_WIDTH);
    assert_eq!(back.sheet(0).unwrap().default_col_width, wb.sheet(0).unwrap().default_col_width);
}
