//! GETPIVOTDATA readers of a report read from a file: the report carries no value index, which
//! the first lookup builds in the calculation that opens the workbook, after the graph was built.

use serde_json::json;

use super::{pt, reopen, sales, val};
use gridcraft_core::Value;

/// Three readers of different shapes, out of row order, and a static reader of two of them,
/// saved and reopened: once the open's calculation built the index, the readers are static
/// readers of the report, so an edit nothing reads calculates no formula, before and after an
/// undo and a redo (which build the graph again), with the values the report shows.
#[test]
fn getpivotdata_readers_of_a_reopened_report_turn_static_once_indexed() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    let at = pt(&s).last_range.unwrap().start.a1();
    for (cell, input) in [
        ("K4", format!(r#"=GETPIVOTDATA("Sales",{at},"Region","West","Product","Pears")"#)),
        ("K1", format!(r#"=GETPIVOTDATA("Sales",{at},"Region","East")"#)),
        ("M2", format!(r#"=GETPIVOTDATA("Sales",{at})"#)),
        ("N7", "=K1*3-M2".to_string()),
    ] {
        s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }
    reopen(&mut s);
    assert!(pt(&s).data_index.cells().is_some(), "the open's calculation built the index");
    let values = |s: &crate::Session| ["K1", "K4", "M2", "N7"].map(|at| val(s, at));
    let expected = [415.0, 45.0, 835.0, 410.0].map(Value::Number);
    assert_eq!(values(&s), expected, "after the open");
    let mut counts = Vec::new();
    for input in ["7", "11", "2"] {
        s.execute("cell.set", json!({"cell": "Q40", "input": input})).unwrap();
        counts.push(s.doc().unwrap().calc.last_recalc_cells);
    }
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(val(&s, "Q40"), Value::Number(11.0), "the undo put back Q40");
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(val(&s, "Q40"), Value::Number(2.0), "the redo put back Q40");
    s.execute("cell.set", json!({"cell": "Q40", "input": "5"})).unwrap();
    counts.push(s.doc().unwrap().calc.last_recalc_cells);
    assert_eq!(counts, [0, 0, 0, 0], "formulas calculated by edits nothing reads");
    assert_eq!(values(&s), expected, "after the edits");
    // The readers still read the report: report cells themselves can't be typed over, so changing
    // the West/Pears source row and refreshing updates the report cells and the readers follow.
    let report = pt(&s);
    let start = report.last_range.unwrap().start;
    let cells = report.data_index.cells().unwrap();
    let west_pears = cells
        .iter()
        .find(|cell| cell.items.len() == 2 && ["West", "Pears"].iter().all(|label| cell.items.iter().any(|item| item.label == *label)))
        .unwrap();
    let shown = gridcraft_core::CellRef::new(start.row + west_pears.row, start.col + west_pears.col);
    assert_eq!(val(&s, &shown.a1()), expected[1], "the report cell K4 shows");
    assert!(s.execute("cell.set", json!({"cell": shown.a1(), "input": "61"})).is_err(), "report cells stay protected");
    s.execute("cell.set", json!({"sheet": "Sheet1", "cell": "E9", "input": "61"})).unwrap();
    s.execute("pivot.refresh", json!({})).unwrap();
    assert_eq!(val(&s, &shown.a1()), Value::Number(61.0), "after refreshing the source change");
    assert_eq!(values(&s), [415.0, 61.0, 851.0, 394.0].map(Value::Number), "after the report changed");
    s.execute("cell.set", json!({"cell": "Q40", "input": "9"})).unwrap();
    assert_eq!(s.doc().unwrap().calc.last_recalc_cells, 0, "readers stay static after refresh");
}

/// A reopened report with no reader: the open's calculation has no lookup, so the index is not
/// built then. A reader entered afterwards builds it in that edit's calculation, which resolves it
/// again as a static reader of the report, so later edits nothing reads, of different cells and
/// kinds of value, calculate no formula, with the value the report shows.
#[test]
fn a_getpivotdata_reader_entered_after_the_open_turns_static_in_its_own_calculation() {
    let mut s = sales();
    s.execute("insert.pivotTable", json!({"rows": ["Region"], "columns": ["Product"], "values": ["Sales"]})).unwrap();
    let at = pt(&s).last_range.unwrap().start.a1();
    reopen(&mut s);
    assert!(pt(&s).data_index.cells().is_none(), "no lookup at the open, so no index yet");
    s.execute("cell.set", json!({"cell": "K4", "input": format!(r#"=GETPIVOTDATA("Sales",{at},"Region","East")"#)})).unwrap();
    assert!(pt(&s).data_index.cells().is_some(), "the reader's calculation built the index");
    let mut counts = Vec::new();
    for (cell, input) in [("Q40", "7"), ("R12", "north"), ("Q40", "-2.5"), ("S3", "7"), ("Q41", "TRUE")] {
        s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
        counts.push(s.doc().unwrap().calc.last_recalc_cells);
    }
    assert_eq!(counts, [0, 0, 0, 0, 0], "formulas calculated by edits nothing reads");
    assert_eq!(val(&s, "K4"), Value::Number(415.0));
}
