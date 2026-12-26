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

/// An offset can put an object's top above the row it is anchored to, or below it.
#[test]
fn an_edge_outside_its_anchor_row_stays_in_the_row_it_stands_in() {
    // (offset in rows from the top of row 3, the row deleted, the top row after, the offset there, the rows lost)
    for (offset, deleted, top, left, less) in
        [(-0.5, "3:3", 1, 0.5, 1.0), (1.5, "3:3", 2, 0.5, 0.0), (-0.5, "2:3", 1, 0.0, 1.5), (1.5, "3:4", 2, 0.0, 0.5)]
    {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("insert.chart", json!({"range": "A1:A2"})).unwrap();
        let sh = Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap();
        let row = sh.row_top(1) as f32;
        let a = &mut sh.charts[0].anchor;
        (a.cell, a.dx, a.dy, a.height, a.mode) = (CellRef::new(2, 3), 0.0, row * offset, row * 5.0, AnchorMode::MoveAndSize);
        s.execute("home.deleteRows", json!({"rows": deleted})).unwrap();
        let a = s.doc().unwrap().wb.sheets[0].charts[0].anchor;
        assert_eq!(a.cell.row, top, "{offset} rows, {deleted}");
        assert!((a.dy / row - left).abs() < 0.05, "{offset} rows, {deleted}: {} rows down", a.dy / row);
        assert!((a.height / row - (5.0 - less)).abs() < 0.05, "{offset} rows, {deleted}: {} rows high", a.height / row);
    }
}
