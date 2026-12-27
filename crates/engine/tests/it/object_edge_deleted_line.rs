//! An object that moves and sizes with cells loses only the size of the deleted rows or columns,
//! wherever its corners stand.

use std::sync::Arc;

use gridcraft_core::CellRef;
use gridcraft_engine::Session;
use gridcraft_model::AnchorMode;
use serde_json::json;

/// A chart from the middle of row 2 to the middle of row 10, `rows` deleted: the row its top is in
/// now, and its height in rows.
fn after_deleting(rows: &str) -> (u32, f32) {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("insert.chart", json!({"range": "A1:A2"})).unwrap();
    let sh = Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap();
    let row = sh.row_top(1) as f32;
    let a = &mut sh.charts[0].anchor;
    (a.cell, a.dx, a.dy, a.height, a.mode) = (CellRef::new(1, 3), 0.0, row / 2.0, row * 8.0, AnchorMode::MoveAndSize);
    s.execute("home.deleteRows", json!({"rows": rows})).unwrap();
    let a = s.doc().unwrap().wb.sheets[0].charts[0].anchor;
    (a.cell.row, a.height / row)
}

#[test]
fn deleted_rows_take_only_their_own_height() {
    // (rows deleted, the object's top row, the height it loses in rows)
    for (rows, top, less) in [("1:1", 0, 0.0), ("4:4", 1, 1.0), ("10:10", 1, 0.5), ("9:12", 1, 1.5), ("2:3", 1, 1.5)] {
        let (row, height) = after_deleting(rows);
        assert_eq!(row, top, "{rows}");
        assert!((height - (8.0 - less)).abs() < 0.05, "{rows}: {height} rows high");
    }
}

#[test]
fn an_object_whose_rows_are_all_deleted_has_no_height() {
    let (row, height) = after_deleting("2:10");
    assert_eq!((row, height), (1, 0.0));
}

#[test]
fn deleted_columns_take_only_their_own_width() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("insert.chart", json!({"range": "A1:A2"})).unwrap();
    let sh = Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap();
    let col = sh.col_left(1) as f32;
    let a = &mut sh.charts[0].anchor;
    // From the middle of column B to the middle of column F.
    (a.cell, a.dx, a.dy, a.width, a.mode) = (CellRef::new(3, 1), col / 2.0, 0.0, col * 4.0, AnchorMode::MoveAndSize);
    s.execute("home.deleteColumns", json!({"cols": "F:F"})).unwrap();
    let a = s.doc().unwrap().wb.sheets[0].charts[0].anchor;
    assert_eq!(a.cell.col, 1);
    assert!((a.width / col - 3.5).abs() < 0.05, "{} columns wide", a.width / col);
}

/// An offset can put an object's corner above or left of the line it is anchored to, or beyond it:
/// the line the corner stands in decides, whether or not the anchor's own line stays.
#[test]
fn an_edge_outside_its_anchor_line_goes_with_the_line_it_stands_in() {
    // (offset in lines from the start of line 3, the edit, the lines, the edge after in lines from the sheet's start, the lines lost)
    let cases = [
        // The anchor's own line is deleted.
        (-0.5, "delete", (3, 3), 1.5, 1.0),
        (1.5, "delete", (3, 3), 2.5, 0.0),
        (-0.5, "delete", (2, 3), 1.0, 1.5),
        (1.5, "delete", (3, 4), 2.0, 0.5),
        // It stays; the line the edge stands in is deleted.
        (1.5, "delete", (4, 4), 3.0, 0.5),
        (-0.5, "delete", (2, 2), 1.0, 0.5),
        // Both stay; the line between them is deleted, or one is put there.
        (2.5, "delete", (4, 4), 3.5, 0.0),
        (-1.5, "delete", (2, 2), 0.5, 1.0),
        (1.5, "insert", (4, 4), 4.5, 0.0),
        (-0.5, "insert", (3, 3), 1.5, -1.0),
    ];
    for by_rows in [true, false] {
        for (offset, edit, (first, last), start, less) in cases {
            let mut s = Session::new();
            s.new_workbook();
            s.execute("insert.chart", json!({"range": "A1:A2"})).unwrap();
            let sh = Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap();
            let line = if by_rows { sh.row_top(1) } else { sh.col_left(1) } as f32;
            let a = &mut sh.charts[0].anchor;
            (a.cell, a.dx, a.dy, a.mode) = (CellRef::new(2, 2), 0.0, 0.0, AnchorMode::MoveAndSize);
            if by_rows {
                (a.dy, a.height) = (line * offset, line * 5.0);
            } else {
                (a.dx, a.width) = (line * offset, line * 5.0);
            }
            let (command, params) = if by_rows {
                (format!("home.{edit}Rows"), json!({"rows": format!("{first}:{last}")}))
            } else {
                let name = |n: u8| char::from(b'A' + n - 1);
                (format!("home.{edit}Columns"), json!({"cols": format!("{}:{}", name(first), name(last))}))
            };
            s.execute(&command, params).unwrap();
            let sh = &s.doc().unwrap().wb.sheets[0];
            let a = sh.charts[0].anchor;
            let (at, size) =
                if by_rows { (sh.row_top(a.cell.row) as f32 + a.dy, a.height) } else { (sh.col_left(a.cell.col) as f32 + a.dx, a.width) };
            let case = format!("{offset} lines, {edit} {first} to {last}, rows: {by_rows}");
            assert!((at / line - start).abs() < 0.05, "{case}: starts at {}", at / line);
            assert!((size / line - (5.0 - less)).abs() < 0.05, "{case}: {} lines long", size / line);
        }
    }
}

/// A chart anchored to `line` (from 0) with its corner `offset` points from it and `size` long, line
/// `sized.0` made `sized.1` points, after an edit of lines `first` to `last`: where it starts, its
/// size and its anchor line.
fn after(by_rows: bool, line: u32, offset: f32, size: f32, sized: Option<(u32, f32)>, edit: &str, (first, last): (u32, u32)) -> (f32, f32, u32) {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("insert.chart", json!({"range": "A1:A2"})).unwrap();
    let sh = Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap();
    let lines = if by_rows { &mut sh.rows } else { &mut sh.cols };
    if let Some((at, points)) = sized {
        lines.entry(at).or_default().size = Some(points);
    }
    let a = &mut sh.charts[0].anchor;
    (a.cell, a.dx, a.dy, a.mode) = (CellRef::new(2, 2), 0.0, 0.0, AnchorMode::MoveAndSize);
    if by_rows {
        (a.cell.row, a.dy, a.height) = (line, offset, size);
    } else {
        (a.cell.col, a.dx, a.width) = (line, offset, size);
    }
    let name = |n: u32| CellRef::new(0, n - 1).to_string().trim_end_matches('1').to_string();
    let (command, params) = if by_rows {
        (format!("home.{edit}Rows"), json!({"rows": format!("{first}:{last}")}))
    } else {
        (format!("home.{edit}Columns"), json!({"cols": format!("{}:{}", name(first), name(last))}))
    };
    s.execute(&command, params).unwrap();
    let sh = &s.doc().unwrap().wb.sheets[0];
    let a = sh.charts[0].anchor;
    assert!(a.cell.is_valid());
    if by_rows { (sh.row_top(a.cell.row) as f32 + a.dy, a.height, a.cell.row) } else { (sh.col_left(a.cell.col) as f32 + a.dx, a.width, a.cell.col) }
}

/// The part of an object above or left of the sheet stands in no line, so deleting line 1 takes
/// nothing from it.
#[test]
fn an_edge_off_the_sheet_stays_there() {
    for by_rows in [true, false] {
        let sh = gridcraft_model::Sheet::new("S");
        let line = if by_rows { sh.row_top(1) } else { sh.col_left(1) } as f32;
        // Anchored to line 1, and to line 3 with the corner as far out.
        for (at, offset) in [(0, -10.0), (2, -10.0 - 2.0 * line)] {
            let (start, size, _) = after(by_rows, at, offset, line * 5.0, None, "delete", (1, 1));
            assert!((start + 10.0).abs() < 0.05, "from line {at}, rows: {by_rows}: starts at {start}");
            assert!((size - line * 4.0).abs() < 0.05, "from line {at}, rows: {by_rows}: {size} long");
        }
    }
}

/// An inserted line is as high as the one before it, and the object grows by that.
#[test]
fn an_inserted_line_counts_with_the_size_it_takes() {
    for by_rows in [true, false] {
        let sh = gridcraft_model::Sheet::new("S");
        let line = if by_rows { sh.row_top(1) } else { sh.col_left(1) } as f32;
        let (start, size, _) = after(by_rows, 0, 0.0, line * 8.0, Some((2, line * 2.0)), "insert", (4, 4));
        assert_eq!(start, 0.0);
        assert!((size - line * 10.0).abs() < 0.05, "rows: {by_rows}: {} lines long", size / line);
    }
}

/// A corner pushed past the last line keeps its place in the offset from that line.
#[test]
fn an_object_pushed_off_the_end_keeps_a_cell_of_the_sheet() {
    use gridcraft_core::{MAX_COLS, MAX_ROWS};
    for (by_rows, max) in [(true, MAX_ROWS), (false, MAX_COLS)] {
        let sh = gridcraft_model::Sheet::new("S");
        let line = if by_rows { sh.row_top(1) } else { sh.col_left(1) };
        let (start, _, at) = after(by_rows, max - 2, line as f32 * 1.5, line as f32, None, "insert", (max, max));
        assert_eq!(at, max - 1);
        // (single precision is coarse this far down)
        assert!((f64::from(start) - line * (f64::from(max) + 0.5)).abs() < 2.0, "rows: {by_rows}: starts at {start}");
    }
}
