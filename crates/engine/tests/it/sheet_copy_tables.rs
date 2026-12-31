//! Copying a sheet copies its tables: each copy is a table of its own under a free name, and what the copied sheet holds
//! reads it, while the original sheet and the other sheets keep the original table.

use std::collections::HashSet;
use std::sync::Arc;

use gridcraft_core::{CellRef, Value};
use gridcraft_engine::model::{Cell, PyCode, Sheet, TotalsFn, Workbook, XmlColumnPr};
use gridcraft_engine::{Session, io};
use serde_json::{Value as Json, json};

fn run(s: &mut Session, command: &str, params: Json) -> Json {
    s.execute(command, params).unwrap()
}

fn wb(s: &Session) -> &Workbook {
    &s.doc().unwrap().wb
}

/// The first sheet, to plant what no command writes.
fn source_mut(s: &mut Session) -> &mut Sheet {
    Arc::make_mut(&mut s.doc_mut().unwrap().wb).sheet_mut(0).unwrap()
}

fn at(cell: &str) -> CellRef {
    CellRef::parse(cell).unwrap()
}

fn text(sh: &Sheet, cell: &str) -> String {
    sh.cell(at(cell)).and_then(|c| c.formula.as_ref()).map(|f| f.text.clone()).unwrap()
}

/// Sheet "Source" with the table `Orders` in A1:B3 (a 10, b 20).
fn orders() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    run(&mut s, "sheet.rename", json!({"name": "Source"}));
    run(&mut s, "range.setValues", json!({"range": "A1", "values": [["Key", "Amount"], ["a", 10], ["b", 20]]}));
    run(&mut s, "insert.table", json!({"range": "A1:B3", "header": true, "name": "Orders"}));
    s
}

/// Copies the first sheet to index 1, which becomes the active sheet.
fn copy_sheet(s: &mut Session) {
    run(s, "sheet.move", json!({"sheet": 0, "to": 1, "copy": true}));
}

/// Every text on sheet `si` (its sheet-level names included) that names a table.
fn held(wb: &Workbook, si: usize) -> Vec<String> {
    let sh = wb.sheet(si).unwrap();
    let mut out: Vec<String> = sh.cells.iter().filter_map(|(_, c)| c.formula.as_ref().map(|f| f.text.clone())).collect();
    out.extend(sh.cells.iter().filter_map(|(_, c)| c.py.as_ref().map(|p| p.code.clone())));
    out.extend(sh.cond_formats.iter().flat_map(|cf| cf.rule.formulas()).cloned());
    out.extend(sh.validations.iter().flat_map(|dv| dv.formulas()).cloned());
    out.extend(sh.charts.iter().flat_map(|ch| ch.source.iter().chain(ch.series.iter().map(|se| &se.values))).cloned());
    out.extend(sh.sparklines.iter().map(|sp| sp.source.clone()));
    out.extend(sh.pivots.iter().map(|pt| pt.source.clone()));
    out.extend(sh.slicers.iter().map(|sl| sl.table.clone()));
    out.extend(sh.tables.iter().flat_map(|t| &t.columns).flat_map(|c| c.formula.iter().chain(&c.totals_label)).cloned());
    out.extend(wb.names.iter().filter(|n| n.scope == Some(si)).map(|n| n.formula.clone()));
    out.retain(|t| t.contains("Orders"));
    out
}

/// Issue #3736: a total on the copy follows the copied data, and a slicer copied along filters it.
#[test]
fn a_copied_sheet_calculates_and_filters_its_own_table() {
    let mut s = orders();
    run(&mut s, "cell.set", json!({"cell": "E2", "input": "=SUM(Orders[Amount])"}));
    run(&mut s, "cell.set", json!({"cell": "F2", "input": "=SUM(Orders[Amount]*2)", "array": true}));
    run(&mut s, "insert.slicer", json!({"table": "Orders", "column": "Key"}));
    let before = wb(&s).clone();
    copy_sheet(&mut s);
    run(&mut s, "cell.set", json!({"cell": "B2", "input": "99"}));
    run(&mut s, "slicer.toggle", json!({"value": "b"}));

    let (source, copy) = (wb(&s).sheet(0).unwrap(), wb(&s).sheet(1).unwrap());
    assert_eq!((source.value(at("E2")), copy.value(at("E2"))), (Value::Number(30.0), Value::Number(119.0)));
    assert_eq!(copy.value(at("F2")), Value::Number(238.0));
    let array = |sh: &Sheet| sh.cell(at("F2")).and_then(|c| c.formula.as_ref()).and_then(|f| f.array);
    assert!(array(copy).is_some() && array(copy) == array(source), "an array formula stays one");
    assert!(copy.is_row_hidden(1) && !copy.is_row_hidden(2), "the copied slicer filters the copied table");
    assert_eq!(source, before.sheet(0).unwrap(), "the original sheet is as it was");

    for _ in 0..3 {
        run(&mut s, "edit.undo", json!({}));
    }
    assert_eq!(wb(&s).sheets, before.sheets, "undoing the copy takes its table along");
}

/// Whatever on the copy names the table names the copy's table; the original sheet, and a sheet
/// that reads it, keep theirs.
#[test]
fn everything_on_the_copy_names_the_copied_table() {
    let mut s = orders();
    run(&mut s, "cell.set", json!({"cell": "D1", "input": "=ROWS(Orders)"}));
    run(&mut s, "formulas.defineName", json!({"name": "Total", "refersTo": "=SUM(Orders[Amount])", "scope": "Source"}));
    let rule = json!({"type": "expression", "formula": "=COUNTA(Orders[Key])>0"});
    run(&mut s, "home.conditionalFormat", json!({"range": "D1:D3", "rule": rule, "style": {"fill": "#FFC7CE"}}));
    run(&mut s, "data.validation", json!({"range": "D5", "type": "custom", "formula1": "=COUNTIF(Orders[Key],D5)>0"}));
    run(&mut s, "insert.chart", json!({"range": "A1:B3", "type": "column"}));
    run(&mut s, "insert.sparkline", json!({"range": "B2:B3", "location": "D7"}));
    run(&mut s, "insert.slicer", json!({"table": "Orders", "column": "Key"}));
    run(&mut s, "insert.pivotTable", json!({"source": "Orders", "destination": "Source!H3", "rows": ["Key"], "values": ["Amount"]}));
    {
        let sh = source_mut(&mut s);
        sh.charts[0].source = Some("Orders[#All]".into());
        sh.charts[0].series[0].values = "=Orders[Amount]".into();
        sh.sparklines[0].source = "Orders[Amount]".into();
        sh.set_cell(at("D9"), Cell { py: Some(Arc::new(PyCode::new("xl(\"Orders[Amount]\")"))), ..Cell::default() });
        let column = &mut sh.tables[0].columns[1];
        column.formula = Some("ROWS(Orders[Key])".into());
        (column.totals, column.totals_label) = (TotalsFn::Custom, Some("SUM(Orders[Amount])".into()));
    }
    run(&mut s, "home.insertSheet", json!({"name": "Report"}));
    run(&mut s, "cell.set", json!({"cell": "A1", "input": "=SUM(Orders[Amount])"}));
    let (source, report) = (wb(&s).sheet_index("Source").unwrap(), wb(&s).sheet_index("Report").unwrap());
    let (before, original) = (wb(&s).clone(), held(wb(&s), source));
    assert_eq!(original.len(), 12, "every kind of holder is in the test: {original:?}");

    run(&mut s, "sheet.move", json!({"sheet": source, "to": 2, "copy": true}));
    let copy = wb(&s).active_sheet();
    let table = &wb(&s).sheet(copy).unwrap().tables[0].name;
    assert_ne!(table, "Orders");
    assert_eq!(held(wb(&s), copy), original.iter().map(|t| t.replace("Orders", table)).collect::<Vec<_>>());
    assert_eq!(wb(&s).sheet(source), before.sheet(source));
    assert_eq!(wb(&s).sheet(report), before.sheet(report));
}

/// A local variable or a defined name spelled like the table is not the table.
#[test]
fn a_name_spelled_like_the_copied_table_is_left_alone() {
    let mut s = orders();
    run(&mut s, "cell.set", json!({"cell": "D1", "input": "=LET(Orders,2,Orders*SUM(Orders[Amount]))"}));
    run(&mut s, "cell.set", json!({"cell": "D2", "input": "=LET(Orders2,2,Orders2*ROWS(Orders))"}));
    copy_sheet(&mut s);
    let sh = wb(&s).sheet(1).unwrap();
    assert!(text(sh, "D1").starts_with("LET(Orders,2,Orders*SUM("), "{}", text(sh, "D1"));
    assert_eq!((sh.value(at("D1")), sh.value(at("D2"))), (Value::Number(60.0), Value::Number(4.0)));

    let mut s = orders();
    run(&mut s, "cell.set", json!({"cell": "E1", "input": "7"}));
    run(&mut s, "formulas.defineName", json!({"name": "Orders", "refersTo": "=Source!$E$1"}));
    run(&mut s, "cell.set", json!({"cell": "D1", "input": "=Orders"}));
    copy_sheet(&mut s);
    assert_eq!(wb(&s).sheet(1).unwrap().value(at("D1")), Value::Number(7.0));
}

/// Copies of copies: every table name is free, valid and different from every defined name, and
/// every table has an id of its own.
#[test]
fn copied_tables_get_free_valid_names_and_ids() {
    let mut s = orders();
    run(&mut s, "formulas.defineName", json!({"name": "orders2", "refersTo": "=Source!$A$1"}));
    // A number right after these would read as a cell, run into the name's own, or be too long.
    for (range, name) in [("D1:D2", "Tax"), ("F1:F2", "Table1"), ("H1:H2", &"n".repeat(255))] {
        run(&mut s, "range.setValues", json!({"range": range, "values": [["Head"], [1]]}));
        run(&mut s, "insert.table", json!({"range": range, "header": true, "name": name}));
    }
    copy_sheet(&mut s);
    copy_sheet(&mut s);
    run(&mut s, "sheet.move", json!({"sheet": 1, "to": 1, "copy": true}));
    let tables: Vec<(String, u32)> = wb(&s).sheets.iter().flat_map(|sh| sh.tables.iter().map(|t| (t.name.clone(), t.id))).collect();
    assert_eq!(tables.len(), 16);
    assert_eq!(tables.iter().map(|(n, _)| n.to_lowercase()).collect::<HashSet<_>>().len(), 16, "{tables:?}");
    assert_eq!(tables.iter().map(|(_, id)| id).collect::<HashSet<_>>().len(), 16, "{tables:?}");
    for (name, _) in &tables {
        // Renaming a table to its own name is refused when the name isn't valid or is a defined name.
        run(&mut s, "table.rename", json!({"table": name, "name": name}));
    }
}

/// Both tables come back from an XLSX file, and only the original stays bound to its query and
/// its XML map.
#[test]
fn a_copied_table_is_saved_as_a_table_of_its_own() {
    let query = r#"<queryTable xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="ExternalData_1" connectionId="1"><queryTableRefresh nextId="2"><queryTableFields count="1"><queryTableField id="1" name="Key" tableColumnId="1"/></queryTableFields></queryTableRefresh></queryTable>"#;
    let mut s = orders();
    run(&mut s, "cell.set", json!({"cell": "E2", "input": "=SUM(Orders[Amount])"}));
    {
        let t = &mut source_mut(&mut s).tables[0];
        (t.table_type, t.connection_id, t.query_table) = (Some("queryTable".into()), Some(1), Some(query.into()));
        (t.columns[0].unique_name, t.columns[0].query_field_id) = (Some("Key".into()), Some(1));
        t.columns[1].xml = Some(XmlColumnPr { map_id: 1, xpath: "/o/amount".into(), data_type: "integer".into(), denormalized: false });
    }
    copy_sheet(&mut s);
    run(&mut s, "cell.set", json!({"cell": "B2", "input": "99"}));
    let (mut back, _) = io::open_bytes("t.xlsx", &io::save_bytes(wb(&s), "t.xlsx").unwrap()).unwrap();
    gridcraft_engine::calc::Calc::new().recalc_all(&mut back);
    for (si, total) in [(0, 30.0), (1, 119.0)] {
        let (sh, kept) = (back.sheet(si).unwrap(), wb(&s).sheet(si).unwrap());
        assert_eq!(sh.value(at("E2")), Value::Number(total));
        let [t] = sh.tables.as_slice() else { panic!("{} tables on sheet {si}", sh.tables.len()) };
        assert_eq!((&t.name, t.range), (&kept.tables[0].name, kept.tables[0].range));
        assert_eq!(t.query_table.is_some(), si == 0);
        assert_eq!(t.connection_id.is_some(), si == 0);
        assert_eq!(t.columns.iter().any(|c| c.xml.is_some() || c.unique_name.is_some() || c.query_field_id.is_some()), si == 0);
    }
    assert_ne!(back.sheet(0).unwrap().tables[0].name, back.sheet(1).unwrap().tables[0].name);
}
