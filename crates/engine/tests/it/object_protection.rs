//! Charts, shapes and ink on a protected sheet change only when it allows editing objects.

use gridcraft_engine::Session;
use serde_json::{Value as Json, json};

/// A session with two shapes, an ink stroke and a chart of the Data sheet on Sheet1; and the ids of
/// the chart and the shapes.
fn session() -> (Session, u64, [u64; 2]) {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({"name": "Data"})).unwrap();
    s.execute("range.setValues", json!({"range": "Data!A1", "values": [["N", "Q"], ["a", 1], ["b", 2]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("range.setValues", json!({"range": "A1", "values": [["N", "Q"], ["a", 1], ["b", 2]]})).unwrap();
    let shapes = [(); 2].map(|()| s.execute("insert.shape", json!({"kind": "rectangle", "at": "H2"})).unwrap()["shape"].as_u64().unwrap());
    s.execute("draw.stroke", json!({"points": [[10, 10], [60, 40], [90, 20]]})).unwrap();
    let chart = s.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap()["chart"].as_u64().unwrap();
    s.execute("chart.selectData", json!({"chart": chart, "range": "Data!A1:B3"})).unwrap();
    (s, chart, shapes)
}

fn commands(chart: u64, [a, b]: [u64; 2]) -> Vec<(&'static str, Json)> {
    vec![
        ("insert.chart", json!({"range": "A1:B3", "type": "line"})),
        ("insert.shape", json!({"kind": "ellipse"})),
        ("insert.textBox", json!({"text": "Hi"})),
        ("insert.icons", json!({"name": "check"})),
        ("draw.stroke", json!({"points": [[10, 10], [60, 40], [90, 20]]})),
        ("draw.inkToShape", json!({})),
        ("chart.set", json!({"chart": chart, "title": "New"})),
        ("chart.changeType", json!({"chart": chart, "type": "line"})),
        ("chart.switchRowColumn", json!({"chart": chart})),
        ("chart.addElement", json!({"chart": chart, "element": "legend", "position": "top"})),
        ("chart.selectData", json!({"chart": chart, "range": "A1:B2"})),
        ("chart.quickLayout", json!({"chart": chart, "layout": 2})),
        ("chart.move", json!({"chart": chart, "at": "F20"})),
        ("chart.move", json!({"chart": chart, "sheet": "Data"})),
        ("object.move", json!({"kind": "chart", "id": chart, "at": "F20"})),
        ("object.move", json!({"kind": "shape", "id": a, "at": "F20"})),
        ("object.delete", json!({"kind": "shape", "id": a})),
        ("arrange.bringForward", json!({"kind": "shape", "id": a})),
        ("arrange.align", json!({"kind": "shape", "ids": [a, b], "align": "left"})),
        ("arrange.rotate", json!({"id": a})),
        ("chart.delete", json!({"chart": chart})),
    ]
}

#[test]
fn a_protected_sheet_keeps_its_charts_and_shapes_unless_it_allows_editing_objects() {
    let (_, chart, shapes) = session();
    for (command, params) in commands(chart, shapes) {
        let (mut s, ..) = session();
        s.execute("review.protectSheet", json!({})).unwrap();
        let before = s.doc().unwrap().wb.clone();
        let refused = s.execute(command, params.clone()).expect_err(command).to_string();
        assert!(refused.contains("protected sheet"), "{command}: {refused}");
        assert_eq!(s.doc().unwrap().wb.sheets, before.sheets, "{command} changed the workbook");

        let (mut s, ..) = session();
        s.execute("review.protectSheet", json!({"editObjects": true})).unwrap();
        s.execute(command, params).unwrap_or_else(|e| panic!("{command} with editObjects: {e}"));
    }
}

#[test]
fn a_chart_cannot_be_moved_onto_a_protected_sheet() {
    let (mut s, chart, _) = session();
    s.execute("sheet.activate", json!({"sheet": "Data"})).unwrap();
    s.execute("review.protectSheet", json!({})).unwrap();
    s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
    s.execute("chart.move", json!({"chart": chart, "sheet": "Data"})).unwrap_err();
    s.execute("chart.move", json!({"chart": chart, "at": "F20"})).unwrap();
}

#[test]
fn a_chart_on_a_protected_sheet_still_follows_its_data() {
    let (mut s, ..) = session();
    s.execute("review.protectSheet", json!({})).unwrap();
    let values = |s: &Session| s.doc().unwrap().wb.sheets.iter().find(|sh| sh.name == "Sheet1").unwrap().charts[0].series[0].values.clone();
    let before = values(&s);
    s.execute("sheet.activate", json!({"sheet": "Data"})).unwrap();
    s.execute("sheet.rename", json!({"sheet": "Data", "name": "Costs"})).unwrap();
    let renamed = values(&s);
    assert_ne!(renamed, before);
    s.execute("home.insertRows", json!({"at": 1, "count": 1})).unwrap();
    assert_ne!(values(&s), renamed);
}
