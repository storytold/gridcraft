//! The walk over the spilled values a sheet stores: `stored_spill_in` gives the cells of a range,
//! in the same order, that a look-up row by row gives, and `spills_as_before` the answer a
//! look-up cell by cell gives.

use super::*;
use crate::recalc::{spills_as_before, stored_spill_in};
use gridcraft_core::{Array, RangeRef};
use gridcraft_model::Sheet;

/// The stored spilled values in `range`, one look-up per row: the form the walk replaced.
fn row_by_row(sheet: &Sheet, range: RangeRef) -> Vec<(CellRef, Value)> {
    let mut found = Vec::new();
    for row in range.start.row..=range.end.row {
        for (at, value) in sheet.spill.range(CellRef::new(row, range.start.col)..=CellRef::new(row, range.end.col)) {
            found.push((*at, value.clone()));
        }
    }
    found
}

/// The stored spilled values `stored_spill_in` passes on for `range`, stopping after `limit`.
fn walked(sheet: &Sheet, range: RangeRef, limit: usize) -> Vec<(CellRef, Value)> {
    let mut found = Vec::new();
    stored_spill_in(sheet, range, &mut |at, value| {
        found.push((at, value.clone()));
        found.len() < limit
    });
    found
}

/// A value for `at` that differs from its neighbours': numbers, with a text and an error among them.
fn value_for(at: CellRef) -> Value {
    match (at.row * 7 + at.col * 3) % 11 {
        4 => Value::Text(format!("label {}", at.a1()).into()),
        9 => Value::Error(CellError::NA),
        other => Value::Number(f64::from(at.row) * 100.0 + f64::from(at.col) + f64::from(other) / 10.0),
    }
}

fn store(sheet: &mut Sheet, area: &str) {
    for at in RangeRef::parse(area).unwrap().iter() {
        sheet.spill.insert(at, value_for(at));
    }
}

/// Checks the walk against the row-by-row look-up over `range`, whole and stopped early.
fn check_walk(sheet: &Sheet, range: RangeRef, label: &str) {
    let expected = row_by_row(sheet, range);
    let what = format!("{} ({label})", range.a1());
    assert!((range.height() as usize) < sheet.spill.len(), "{what}: the walk is taken only for fewer rows than stored values");
    assert_eq!(walked(sheet, range, usize::MAX), expected, "{what}");
    for limit in [1, 2, expected.len() / 2 + 1] {
        let stopped = walked(sheet, range, limit);
        assert_eq!(stopped[..], expected[..limit.min(expected.len())], "{what} stopped after {limit}");
    }
}

#[test]
fn the_spill_walk_gives_the_cells_a_look_up_by_row_gives() {
    // The range under test is E4:I13 (columns E to I). Stored areas left of it (B3:C9, and A12
    // alone), right of it (K6:M10, and U4 alone on its first row), across its left edge (D7:F8),
    // inside it (G5:H6, E9 alone in its first column, I4 alone at its first row's end), across
    // its last column (I10:J11), J13 just past its end, and below and above it. Row 12 holds
    // values only outside the range's columns, row 14 (in E1:E16) none at all.
    let mut wb = Workbook::new();
    let sheet = wb.sheet_mut(0).unwrap();
    for area in ["B3:C9", "A12", "K6:M10", "U4", "D7:F8", "G5:H6", "E9", "I10:J11", "J13", "B12:D12", "K12:L12", "E15:I16", "F1:G2", "I4"] {
        store(sheet, area);
    }
    let ranges = [
        ("E4:I13", "the range under test"),
        ("E1:E16", "its first column"),
        ("I3:I14", "its last column"),
        ("J1:J15", "a column no area fills inside it"),
        ("A7:Z7", "one row"),
        ("A4:I13", "its rows with every column from A"),
        ("E12:H12", "a row with values only outside the columns"),
        ("N1:T20", "rows with no values in the columns"),
        ("D3:L11", "columns ending one past an area"),
        ("N6:N10", "the first column past an area"),
    ];
    for (range, what) in ranges {
        check_walk(sheet, RangeRef::parse(range).unwrap(), what);
    }
}

#[test]
fn the_spill_walk_gives_the_cells_a_look_up_by_row_gives_over_scattered_areas() {
    // Areas of varied sizes at scattered places from a fixed generator, and every range on a
    // coarse grid of corners over them: ranges left of, right of, across and inside the areas.
    let mut wb = Workbook::new();
    let sheet = wb.sheet_mut(0).unwrap();
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = |bound: u32| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % u64::from(bound)) as u32
    };
    for _ in 0..40 {
        let (row, col) = (next(30), next(24));
        let (rows, cols) = (1 + next(4), 1 + next(5));
        for at in RangeRef::new(CellRef::new(row, col), CellRef::new(row + rows - 1, col + cols - 1)).iter() {
            sheet.spill.insert(at, value_for(at));
        }
    }
    let corners = [0u32, 2, 5, 9, 14, 17, 23, 28];
    let mut checked = 0;
    for &top in &corners {
        for &bottom in corners.iter().filter(|&&b| b >= top) {
            for &left in &corners {
                for &right in corners.iter().filter(|&&r| r >= left) {
                    check_walk(sheet, RangeRef::new(CellRef::new(top, left), CellRef::new(bottom, right)), "on the grid");
                    checked += 1;
                }
            }
        }
    }
    assert!(checked > 1_000, "{checked} ranges");
}

/// The answer `spills_as_before` gave before the walk: each cell of the area but the anchor
/// looked up on its own.
fn cell_by_cell(sheet: &Sheet, anchor: CellRef, range: RangeRef, arr: &Array) -> bool {
    let end = CellRef::new(anchor.row + arr.rows as u32 - 1, anchor.col + arr.cols as u32 - 1);
    RangeRef::new(anchor, end) == range
        && !sheet.merges.iter().any(|m| m.intersects(&range))
        && (arr.data.len() <= 1 || !sheet.tables.iter().any(|t| t.range.contains(anchor)))
        && range
            .iter()
            .enumerate()
            .all(|(i, c)| c == anchor || (!sheet.cells.has(c) && sheet.spill.get(&c) == Some(arr.data.get(i).unwrap_or(&Value::Empty))))
}

/// A sheet storing `arr` spilled from `anchor`, with stored values around it from other areas
/// when `around`.
fn spilled(anchor: CellRef, arr: &Array, around: bool) -> (Workbook, RangeRef) {
    let mut wb = Workbook::new();
    let sheet = wb.sheet_mut(0).unwrap();
    let range = RangeRef::new(anchor, CellRef::new(anchor.row + arr.rows as u32 - 1, anchor.col + arr.cols as u32 - 1));
    for (i, at) in range.iter().enumerate().skip(1) {
        sheet.spill.insert(at, arr.data[i].clone());
    }
    for area in ["A1:B9", "H3:I4", "E12", "C10:F10"].into_iter().filter(|_| around) {
        store(sheet, area);
    }
    (wb, range)
}

#[test]
fn spills_as_before_gives_the_answer_a_look_up_by_cell_gives() {
    // C3:F5 (with an empty value stored in it), E6:E9 (one column) with and without stored
    // areas around it (without, it stores fewer values than it has rows, which `stored_spill_in`
    // scans in one pass instead of walking), and D7 alone.
    let wide = Array::new(3, 4, (0..12).map(|i| if i == 6 { Value::Empty } else { value_for(CellRef::new(i, 2)) }).collect()).unwrap();
    let tall = Array::new(4, 1, (0..4).map(|i| value_for(CellRef::new(i + 5, 4))).collect()).unwrap();
    let single = Array::new(1, 1, vec![Value::Number(5.0)]).unwrap();
    for (anchor, arr, around) in [(c("C3"), &wide, true), (c("E6"), &tall, true), (c("E6"), &tall, false), (c("D7"), &single, true)] {
        let check = |wb: &Workbook, range: RangeRef, expected: bool, what: &str| {
            let sheet = wb.sheet(0).unwrap();
            assert_eq!(cell_by_cell(sheet, anchor, range, arr), expected, "{} {what}: the reference", anchor.a1());
            assert_eq!(spills_as_before(sheet, anchor, range, arr), expected, "{} {what}", anchor.a1());
        };
        let (wb, range) = spilled(anchor, arr, around);
        check(&wb, range, true, "laid out as stored");
        // The anchor's own stored value is not part of the spill: one there changes nothing.
        let mut with_anchor = wb.clone();
        with_anchor.sheet_mut(0).unwrap().spill.insert(anchor, Value::Number(-1.0));
        check(&with_anchor, range, true, "with a value stored at the anchor");
        if range.is_single() {
            continue;
        }
        let last = range.end;
        let middle = CellRef::new(range.start.row + 1, range.start.col);
        for at in [last, middle] {
            let mut differing = wb.clone();
            differing.sheet_mut(0).unwrap().spill.insert(at, Value::Text("other".into()));
            check(&differing, range, false, &format!("with {} differing", at.a1()));
            let mut missing = wb.clone();
            missing.sheet_mut(0).unwrap().spill.remove(&at);
            check(&missing, range, false, &format!("with {} missing", at.a1()));
            let mut blocked = wb.clone();
            blocked.sheet_mut(0).unwrap().cells.set(at, Cell::value(Value::Number(1.0)));
            check(&blocked, range, false, &format!("with {} blocked", at.a1()));
        }
        // A value stored just outside the area, after its last cell, is not part of it.
        let mut beside = wb.clone();
        beside.sheet_mut(0).unwrap().spill.insert(CellRef::new(last.row, last.col + 1), Value::Number(2.0));
        check(&beside, range, true, "with a value stored beside its last cell");
    }
}
