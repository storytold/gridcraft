//! #1969: a wrapped cell's row must fit WORD-wrapped lines, not the character-fit
//! estimate (words can't split, so each drawn line ends early and narrow columns
//! need more lines than width/estimate suggests).

use gridcraft_engine::Session;
use serde_json::json;

fn session() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s
}

fn row_height(s: &mut Session, row: u32) -> f32 {
    s.doc().unwrap().wb.active().unwrap().row_height(row)
}

#[test]
fn wrapped_row_fits_word_wrapped_lines() {
    let mut s = session();
    // Column fits ~10 characters; six-character words mean only one word per line.
    s.execute("home.columnWidth", json!({"cols": "A:A", "chars": 10})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "aaaaaa bbbbbb cccccc dddddd"})).unwrap();
    let plain = row_height(&mut s, 0);
    s.execute("home.wrapText", json!({"range": "A1", "on": true})).unwrap();
    let wrapped = row_height(&mut s, 0);
    // Word wrap: 4 lines (one word each). The old estimate: ceil(28/10) = 3 lines.
    // Line height at 11pt is ~19.8, so 4 lines need ~79 vs ~59 for 3.
    assert!(wrapped >= plain + 3.0 * 19.0, "4 word-wrapped lines must grow the row by ~4 line heights: plain={plain}, wrapped={wrapped}");
}

#[test]
fn issue_repro_nasa_sentence() {
    let mut s = session();
    s.execute("home.columnWidth", json!({"cols": "A:A", "chars": 12})).unwrap();
    s.execute("cell.set", json!({"cell": "A1", "input": "Since the 1960s, NASA has left hardware across the solar system\u{2013}on the Moon, on Mars, and in deep space."}))
        .unwrap();
    s.execute("home.wrapText", json!({"range": "A1", "on": true})).unwrap();
    let h = row_height(&mut s, 0);
    // Excel shows this at ~10 lines in a 12-char column; the character estimate undercounts.
    assert!(h >= 9.0 * 19.0, "NASA sentence in a 12-char column needs ~10 lines, got height {h}");
}

#[test]
fn enter_autofit_refits_rows_and_recalculates_width_in_one_undo_step() {
    use gridcraft_core::{CellRef, Value};

    let mut s = session();
    s.execute("home.columnWidth", json!({"cols": "A:A", "chars": 8})).unwrap();
    for cell in ["A2", "A3"] {
        s.execute("cell.set", json!({"cell": cell, "input": "aaaaaa bbbbbb cccccc dddddd"})).unwrap();
        s.execute("home.wrapText", json!({"range": cell, "on": true})).unwrap();
    }
    s.execute("home.rowHeight", json!({"rows": "3:3", "height": 74})).unwrap();
    // The width reader references A2, not the cell being edited; its dependent must also update.
    s.execute("cell.set", json!({"cell": "B1", "input": "=CELL(\"width\",A2)"})).unwrap();
    s.execute("cell.set", json!({"cell": "C1", "input": "=B1+1"})).unwrap();
    let snapshot = |s: &Session| {
        let sh = s.doc().unwrap().wb.active().unwrap();
        (
            sh.col_width(0),
            sh.cols.get(&0).unwrap().custom,
            sh.row_height(1),
            sh.row_height(2),
            sh.value(CellRef::new(0, 1)),
            sh.value(CellRef::new(0, 2)),
            sh.value(CellRef::new(0, 0)),
        )
    };
    let before = snapshot(&s);
    assert!(before.1);
    let undo_before = s.doc().unwrap().undo.len();
    s.execute(
        "cell.set",
        json!({"cell": "A1", "input": "A very wide entry that expands the edited column well beyond the wrapped text", "autoFit": true}),
    )
    .unwrap();
    let after = snapshot(&s);
    assert!(after.0 > before.0);
    assert!(!after.1);
    assert!(after.2 < before.2, "the other wrapped row must shrink");
    assert_eq!(after.3, before.3, "the manual row height must be kept");
    let (Value::Number(old), Value::Number(new)) = (&before.4, &after.4) else { panic!("CELL width must be numeric") };
    assert!(new > old, "the width reader must see the expanded column");
    assert_eq!(after.5, Value::Number(new + 1.0));
    assert_eq!(s.doc().unwrap().undo.len(), undo_before + 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(snapshot(&s), before);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(snapshot(&s), after);
}
