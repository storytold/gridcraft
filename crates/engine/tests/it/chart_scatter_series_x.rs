use std::io::{Cursor, Read};
use std::sync::Arc;

use gridcraft_engine::{Session, io};
use gridcraft_model::Workbook;
use serde_json::json;

const COMMAND: &str = "chart.setScatterSeriesX";

fn scatter() -> (Session, u64) {
    let mut session = Session::new();
    session.new_workbook();
    session
        .execute(
            "range.setValues",
            json!({
                "range": "A1",
                "values": [["X1", "Live", "Forecast", "X2"], [1, 11, 24, 10], [2, 12, 26, 20], [3, 13, 28, 30]]
            }),
        )
        .unwrap();
    let chart = session.execute("insert.chart", json!({"range": "A1:C4", "type": "scatter"})).unwrap()["chart"].as_u64().unwrap();
    session.execute("chart.changeColors", json!({"chart": chart, "colors": ["#164A72", "#A43A31"]})).unwrap();
    session.execute("selection.set", json!({"range": "F3:G4", "active": "F3"})).unwrap();
    (session, chart)
}

fn assert_points(wb: &Workbook, second_x: [f64; 3]) {
    let chart = &wb.sheet(0).unwrap().charts[0];
    let data = gridcraft_chart::resolve(wb, 0, chart);
    assert_eq!(data.series.len(), 2);
    for (series, (x, y)) in data.series.iter().zip([([1.0, 2.0, 3.0], [11.0, 12.0, 13.0]), (second_x, [24.0, 26.0, 28.0])]) {
        let x = x.map(Some);
        let y = y.map(Some);
        assert_eq!(series.x.as_deref(), Some(x.as_slice()));
        assert_eq!(series.values.as_slice(), y.as_slice());
    }
}

#[test]
fn scatter_series_x_can_be_authored_headlessly_and_survives_xlsx_reopen() {
    let (mut session, id) = scatter();
    let before = session.doc().unwrap();
    assert_points(&before.wb, [1.0, 2.0, 3.0]);
    let selection = before.selection.clone();
    let mut expected = before.wb.sheet(0).unwrap().charts[0].clone();
    expected.series[1].categories = Some("Sheet1!$D$2:$D$4".into());
    expected.source = None;

    assert_eq!(session.execute_headless(COMMAND, json!({"chart": id, "series": 1, "xRange": "D2:D4"})).unwrap()["chart"], id);
    let doc = session.doc().unwrap();
    assert_eq!(doc.selection, selection);
    assert_eq!(doc.wb.sheet(0).unwrap().charts[0], expected);
    assert_points(&doc.wb, [10.0, 20.0, 30.0]);

    let bytes = io::save_bytes(&doc.wb, "scatter.xlsx").unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
    let mut chart_xml = String::new();
    archive.by_name("xl/charts/chart1.xml").unwrap().read_to_string(&mut chart_xml).unwrap();
    let series: Vec<_> = chart_xml.split("<c:ser>").skip(1).collect();
    assert_eq!(series.len(), 2);
    for (series, (x, y)) in series.into_iter().zip([("$A$2:$A$4", "$B$2:$B$4"), ("$D$2:$D$4", "$C$2:$C$4")]) {
        for (element, reference) in [("xVal", x), ("yVal", y)] {
            assert!(
                series
                    .split_once(&format!("<c:{element}>"))
                    .and_then(|(_, part)| part.split_once(&format!("</c:{element}>")))
                    .is_some_and(|(body, _)| body.contains(reference)),
                "{element} {reference}: {series}"
            );
        }
    }

    let (reopened, _) = io::open_bytes("scatter.xlsx", &bytes).unwrap();
    assert_points(&reopened, [10.0, 20.0, 30.0]);
}

#[test]
fn invalid_scatter_x_edits_leave_the_chart_and_history_untouched() {
    let (mut session, id) = scatter();
    let before = session.doc().unwrap();
    let workbook = before.wb.clone();
    let state = (before.selection.clone(), before.is_dirty(), before.undo.len(), before.redo.len(), session.journal.len());
    for params in [
        json!({"chart": id, "series": 2, "xRange": "D2:D4"}),
        json!({"chart": id, "series": 1, "xRange": "D2:D3"}),
        json!({"chart": id, "series": 1, "xRange": "D2:E4"}),
        json!({"chart": id, "series": 1, "xRange": "Missing!D2:D4"}),
        json!({"chart": "bad", "series": 1, "xRange": "D2:D4"}),
    ] {
        assert!(session.execute_headless(COMMAND, params.clone()).is_err(), "{params}");
        let after = session.doc().unwrap();
        assert!(Arc::ptr_eq(&after.wb, &workbook), "{params}");
        assert_eq!((after.selection.clone(), after.is_dirty(), after.undo.len(), after.redo.len(), session.journal.len()), state, "{params}");
    }
}
