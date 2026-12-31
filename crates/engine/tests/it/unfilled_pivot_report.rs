//! A file can hold a PivotTable's definition with a blank report (Google Sheets writes them so),
//! beside formulas saved with values calculated from that report.

use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_engine::model::{Cell, Formula};
use serde_json::{Value as Json, json};

fn run(s: &mut Session, command: &str, params: Json) -> Json {
    s.execute(command, params).unwrap()
}

fn at(cell: &str) -> CellRef {
    CellRef::parse(cell).unwrap()
}

#[test]
fn formulas_reading_a_blank_report_keep_their_saved_values_until_it_is_refreshed() {
    let mut s = Session::new();
    s.new_workbook();
    run(&mut s, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    run(&mut s, "selection.set", json!({"range": "A1"}));
    run(&mut s, "insert.pivotTable", json!({"rows": ["Region"], "values": ["Sales"]}));
    let mut wb = (*s.doc().unwrap().wb).clone();
    let si = wb.active_sheet();
    let sh = wb.sheet_mut(si).unwrap();
    let report = sh.pivots[0].last_range.unwrap();
    let total = report.end.a1();
    let pivot = sh.pivots[0].name.clone();
    sh.take_cells(report);
    let saved = |formula: &str, value: f64| Cell { value: Value::Number(value), ..Cell::formula(Formula::new(formula)) };
    sh.set_cell(at("H1"), saved(&format!("={total}*2"), 77.0));
    sh.set_cell(at("H2"), saved("=H1+1", 5.0));
    sh.set_cell(at("H3"), Cell::formula(Formula::new(&format!("={total}+3"))));
    sh.set_cell(at("H4"), saved(&format!("={total}+J2"), 99.0));
    sh.set_cell(at("J1"), Cell::formula(Formula::new("=SEQUENCE(2)")));
    let bytes = gridcraft_xlsx::write_xlsx(&wb).unwrap();

    let (wb, _) = gridcraft_engine::io::open_bytes("blank-report.xlsx", &bytes).unwrap();
    let mut s = Session::new();
    s.add_document(gridcraft_engine::DocState::new(wb, None, "blank-report".into(), gridcraft_engine::Trust::FromFile));
    let value = |s: &Session, cell: &str| s.doc().unwrap().wb.sheet(si).unwrap().value(at(cell));
    assert_eq!(value(&s, "H1"), Value::Number(77.0), "a reader of the blank report keeps its saved value");
    assert_eq!(value(&s, "H2"), Value::Number(78.0), "a formula reading it calculates from the saved value");
    assert_eq!(value(&s, "H3"), Value::Number(3.0), "a reader saved without a value is calculated");

    assert_eq!(value(&s, "J2"), Value::Number(2.0));
    assert_eq!(value(&s, "H4"), Value::Number(99.0), "a spill beside it does not recalculate a reader");

    run(&mut s, "pivot.refresh", json!({"pivot": pivot}));
    assert_eq!(value(&s, "H1"), Value::Number(60.0), "the refreshed report feeds its readers");
    assert_eq!(value(&s, "H2"), Value::Number(61.0));
    assert_eq!(value(&s, "H4"), Value::Number(32.0));
}
