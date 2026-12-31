//! The AutoFilter of an .xls sheet (its range and the criteria of its columns) reaches the model and the saved .xlsx. Every
//! record is assembled here from [MS-XLS] 2.4.6 and 2.5.19; no Excel-produced file is used.

use gridcraft_model::FilterCriterion;

use super::xls_tests::{cat, compound, rec, u16s};
use crate::{read_xls, read_xlsx, write_xlsx};

/// A sheet filtered over A1:D6 (the `_FilterDatabase` name and AutoFilterInfo) with the given AutoFilter records.
fn xls_with(filter_records: &[Vec<u8>]) -> Vec<u8> {
    let bof = |dt: u16| rec(0x0809, &cat(&[&u16s(&[0x0600, dt, 0x0DBB, 0x07CC]), &[0; 8]]));
    let eof = || rec(0x000A, &[]);
    let area = cat(&[&[0x3B], &0u16.to_le_bytes(), &u16s(&[0, 5, 0, 3])]);
    let lbl = rec(0x0018, &cat(&[&u16s(&[0x0021]), &[0, 1], &u16s(&[area.len() as u16, 0, 1]), &[0; 4], &[0, 13], &area]));
    let names = cat(&[&rec(0x01AE, &u16s(&[1, 0x0401])), &rec(0x0017, &cat(&[&u16s(&[1]), &u16s(&[0, 0, 0])])), &lbl]);
    let globals = |pos: u32| cat(&[&bof(0x0005), &names, &rec(0x0085, &cat(&[&pos.to_le_bytes(), &[0, 0, 6, 0], b"Sheet1"])), &eof()]);
    let sheet = cat(&[&bof(0x0010), &rec(0x009D, &u16s(&[4])), &filter_records.concat(), &eof()]);
    compound("Workbook", &cat(&[&globals(globals(0).len() as u32), &sheet]))
}

/// An AutoFilter record on column `column`: "greater than 5.5 and at most 9" (numbers), or the top 3 items.
fn between(column: u16) -> Vec<u8> {
    let number = |sign: u8, n: f64| {
        let mut d = [0u8; 10];
        d[0] = 4;
        d[1] = sign;
        d[2..].copy_from_slice(&n.to_le_bytes());
        d
    };
    rec(0x009E, &cat(&[&u16s(&[column, 0]), &number(4, 5.5), &number(3, 9.0)]))
}

fn top3(column: u16) -> Vec<u8> {
    rec(0x009E, &cat(&[&u16s(&[column, 0x0010 | 0x0020 | (3 << 7)]), &[0; 20]]))
}

#[test]
fn an_xls_filters_range_and_column_criteria_are_in_the_model() {
    let (wb, _) = read_xls(&xls_with(&[between(1), top3(2)])).unwrap();
    let af = wb.sheet(0).unwrap().autofilter.as_ref().expect("a filter");
    assert_eq!((af.range.start.col, af.range.end.col, af.range.end.row), (0, 3, 5));
    let [(c1, FilterCriterion::Custom { a, b, and }), (c2, FilterCriterion::Top10 { bottom, percent, count })] = &af.criteria[..] else {
        panic!("{:?}", af.criteria)
    };
    assert_eq!((*c1, a.clone(), b.clone(), *and), (1, (">".to_string(), "5.5".to_string()), Some(("<=".to_string(), "9".to_string())), true));
    assert_eq!((*c2, *bottom, *percent, *count), (2, false, false, 3));
}

#[test]
fn what_the_xls_had_survives_saving_as_xlsx() {
    let (wb, _) = read_xls(&xls_with(&[between(1)])).unwrap();
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let af = back.sheet(0).unwrap().autofilter.as_ref().expect("a filter");
    assert_eq!(af.criteria.len(), 1);
    assert_eq!(af.criteria, wb.sheet(0).unwrap().autofilter.as_ref().unwrap().criteria);
}
