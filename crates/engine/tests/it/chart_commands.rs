//! Chart formatting and persistence contracts shared by the UI, CLI and MCP.

use std::sync::Arc;

use gridcraft_engine::{Session, core::CellRef, io, model::Chart};
use serde_json::{Value as Json, json};

#[test]
fn chart_theme_defaults_and_explicit_style_choices_survive_xlsx() {
    for kind in ["column", "line", "pie", "doughnut", "stock"] {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range":"A1","values":[["Category","High","Low","Close"],["One",15,8,12],["Two",17,9,14]]})).unwrap();
        let id = s.execute("insert.chart", json!({"type":kind,"range":"A1:D3"})).unwrap()["chart"].as_u64().unwrap();
        let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
        let (restored, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
        assert_eq!(restored.active().unwrap().charts[0].style, 2, "{kind}: new charts use native theme colors");
        s.execute("chart.set", json!({"chart":id,"style":1})).unwrap();
        let bytes = gridcraft_xlsx::write_xlsx(&s.doc().unwrap().wb).unwrap();
        let (restored, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
        assert_eq!(restored.active().unwrap().charts[0].style, 1, "explicit style choices remain intact");
    }
}

fn source() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range":"A1", "values":[
            [null,"North","South","East","West"],
            ["Jan",1,2,3,4], ["Feb",2,3,4,5], ["Mar",3,4,5,6],
            ["Apr",4,5,6,7], ["May",5,6,7,8]
        ]}),
    )
    .unwrap();
    s.execute("insert.chart", json!({"range":"A1:E6","type":"column","title":"Regional sales","at":"G2"})).unwrap();
    assert_eq!(chart(&s).series.len(), 4);
    s
}

fn chart(s: &Session) -> &Chart {
    s.doc().unwrap().wb.active().unwrap().charts.last().unwrap()
}

fn styled(s: &mut Session) {
    s.execute(
        "chart.set",
        json!({"format":{
            "legend_overlay":true,"legend_position":[0.3,0.2],"trendline_label_position":[0.2,0.6],
            "vertical_gridlines":true,"y_axis":{"minimum":0.0,"maximum":20.0},
            "text":{"chart":{"name":"Times New Roman","size":14.0,"italic":true},"title":{"bold":true}},
            "series":{"0":{"line_width":1.0},"1":{"line_width":2.0},"2":{"line_width":3.0},"3":{"line_width":4.0}}
        }}),
    )
    .unwrap();
}

#[test]
fn insert_chart_appearance_is_one_undo_step_and_replays_with_undo_and_redo() {
    let mut s = source();
    let original = chart(&s).clone();
    let before = s.doc().unwrap().wb.clone();
    let history = s.doc().unwrap().undo.len();
    let journal = s.journal.len();
    let params = json!({
        "range":"A1:E6", "type":"column", "style":99, "legend":"top", "dataLabels":true, "gridlines":false,
        "format":{"border_width":2.5,"vertical_gridlines":true,"text":{"title":{"size":18.0,"bold":true}}}
    });
    let (_, preview) = gridcraft_engine::cmd::insert::build_chart(&s, &params).unwrap();
    assert!(Arc::ptr_eq(&before, &s.doc().unwrap().wb));
    assert_eq!(s.doc().unwrap().undo.len(), history);
    let result = s.execute("insert.chart", params.clone()).unwrap();
    assert_eq!(result["chart"].as_u64(), Some(u64::from(preview.id)));
    assert_eq!(chart(&s), &preview);
    assert_eq!(preview.style, 16);
    assert_eq!(preview.legend, gridcraft_engine::model::LegendPos::Top);
    assert!(preview.data_labels && !preview.gridlines);
    assert_eq!(preview.format, serde_json::from_value::<gridcraft_engine::model::ChartFormat>(params["format"].clone()).unwrap());
    assert_eq!(s.doc().unwrap().undo.len(), history + 1);
    assert_eq!(s.journal.len(), journal + 1);
    assert_eq!(s.journal.last().unwrap(), &("insert.chart".into(), params));

    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().charts.as_slice(), std::slice::from_ref(&original));
    let mut replay = Session::new();
    replay.new_workbook();
    for (id, params) in &s.journal {
        replay.execute(id, params.clone()).unwrap();
    }
    assert_eq!(replay.doc().unwrap().wb.active().unwrap().charts, [original]);

    s.execute("edit.redo", json!({})).unwrap();
    replay.execute("edit.redo", json!({})).unwrap();
    assert_eq!(chart(&s), &preview);
    assert_eq!(replay.doc().unwrap().wb.active().unwrap().charts, s.doc().unwrap().wb.active().unwrap().charts);
}

#[test]
fn insert_chart_appearance_matches_chart_set_parsing_and_defaults() {
    for (legend, style) in [("none", 0_u32), ("bottom", 1), ("top", 16), ("left", 17), ("right", u32::MAX), ("unknown", 2)] {
        let mut inserted = source();
        let mut updated = source();
        let params = json!({"legend":legend,"style":style,"dataLabels":true,"gridlines":false,"format":{"border_width":2.0}});
        let mut insertion = params.clone();
        insertion["range"] = json!("A1:E6");
        inserted.execute("insert.chart", insertion).unwrap();
        updated.execute("insert.chart", json!({"range":"A1:E6"})).unwrap();
        updated.execute("chart.set", params).unwrap();
        assert_eq!(chart(&inserted), chart(&updated), "{legend}, {style}");
    }
    let s = source();
    for kind in ["column", "pie", "doughnut", "treemap", "sunburst", "funnel"] {
        let (_, c) = gridcraft_engine::cmd::insert::build_chart(&s, &json!({"range":"A1:E6","type":kind})).unwrap();
        let pie = matches!(kind, "pie" | "doughnut");
        assert_eq!(c.legend, if pie { gridcraft_engine::model::LegendPos::Right } else { gridcraft_engine::model::LegendPos::Bottom });
        assert_eq!(c.gridlines, kind == "column");
        assert!(!c.data_labels);
        assert_eq!(c.style, 2);
        assert_eq!(c.format, Default::default());
    }
}

#[test]
fn insert_chart_invalid_format_preserves_workbook_history_redo_and_journal() {
    let mut s = source();
    s.execute("cell.set", json!({"cell":"G10","input":"42"})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    let before = s.doc().unwrap().wb.clone();
    let history = s.doc().unwrap().undo.len();
    let redo = s.doc().unwrap().redo.clone();
    let revision = s.doc().unwrap().revision;
    let journal = s.journal.clone();
    for format in [
        Json::Null,
        json!("not a format"),
        json!({"text":{"title":{"size":0}}}),
        json!({"legend_position":[2,0]}),
        json!({"y_axis":{"minimum":30,"maximum":20}}),
        json!({"series":{"0":{"marker":"bogus"}}}),
    ] {
        let params = json!({"range":"A1:E6","style":16,"legend":"none","dataLabels":true,"gridlines":false,"format":format});
        assert!(gridcraft_engine::cmd::insert::build_chart(&s, &params).is_err(), "{params}");
        assert!(s.execute("insert.chart", params.clone()).is_err(), "{params}");
        assert!(Arc::ptr_eq(&before, &s.doc().unwrap().wb), "{params}");
        assert_eq!(s.doc().unwrap().undo.len(), history);
        assert_eq!(s.doc().unwrap().redo.len(), redo.len());
        assert!(s.doc().unwrap().redo.iter().zip(&redo).all(|(a, b)| Arc::ptr_eq(&a.wb, &b.wb)));
        assert_eq!(s.doc().unwrap().revision, revision);
        assert_eq!(s.journal, journal);
    }
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.doc().unwrap().wb.active().unwrap().value(CellRef::parse("G10").unwrap()).as_f64(), Some(42.0));
}

#[test]
fn invalid_chart_format_reports_the_command_that_was_called() {
    let mut s = source();
    for command in ["insert.chart", "chart.set"] {
        for format in [
            json!({"legend_position":[2,0]}),
            json!({"text":{"title":{"size":0}}}),
            json!({"y_axis":{"minimum":30,"maximum":20}}),
            json!({"horizontal_gridline":{"width":21}}),
            json!({"series":{"0":{"marker":"bogus"}}}),
        ] {
            let error = s.execute(command, json!({"range":"A1:E6","format":format})).unwrap_err();
            assert!(matches!(error, gridcraft_engine::EngineError::BadParams { cmd, .. } if cmd == command));
        }
    }
}

#[test]
fn deleting_series_remaps_styles_and_keeps_the_last_series() {
    let mut s = source();
    styled(&mut s);
    let original = chart(&s).clone();
    s.execute("chart.selectData", json!({"removeSeries":[0,2,2,99]})).unwrap();
    let current = chart(&s);
    assert_eq!(current.series, [original.series[1].clone(), original.series[3].clone()]);
    assert_eq!(current.format.series.len(), 2);
    assert_eq!(current.format.series.get(&0), original.format.series.get(&1));
    assert_eq!(current.format.series.get(&1), original.format.series.get(&3));
    assert_eq!(current.format.text, original.format.text);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(chart(&s), &original);
    s.execute("chart.selectData", json!({"removeSeries":[0,1,2,3]})).unwrap();
    let last = chart(&s).clone();
    assert_eq!(last.series.len(), 1);
    assert_eq!(last.format.series.get(&0), original.format.series.get(&0));
    s.execute("chart.selectData", json!({"removeSeries":[0]})).unwrap();
    assert_eq!(chart(&s), &last);
}

#[test]
fn rebuilding_series_resets_only_series_formats() {
    for (command, params) in [("chart.switchRowColumn", json!({})), ("chart.selectData", json!({"range":"A1:D6"}))] {
        let mut s = source();
        styled(&mut s);
        let original = chart(&s).clone();
        s.execute(command, params).unwrap();
        let mut expected = original.format.clone();
        expected.series.clear();
        assert_eq!(chart(&s).format, expected, "{command}");
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(chart(&s), &original);
    }
}

#[test]
fn format_selection_and_element_deletion_preserve_whole_chart_until_explicit_delete() {
    let mut s = source();
    styled(&mut s);
    let original = chart(&s).clone();
    s.execute("chart.formatSelection", json!({"series":1,"color":"#123456"})).unwrap();
    assert_eq!(chart(&s).series[1].color, gridcraft_engine::model::Color::from_hex("#123456"));
    assert_eq!(chart(&s).format, original.format);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(chart(&s), &original);
    for params in [json!({"title":""}), json!({"legend":"none"}), json!({"xTitle":null}), json!({"yTitle":null}), json!({"gridlines":false})] {
        s.execute("chart.set", params).unwrap();
        assert_eq!(s.doc().unwrap().wb.active().unwrap().charts.len(), 1);
        assert_eq!(chart(&s).format, original.format);
    }
    let before_delete = chart(&s).clone();
    s.execute("chart.delete", json!({"chart":original.id})).unwrap();
    assert!(s.doc().unwrap().wb.active().unwrap().charts.is_empty());
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(chart(&s), &before_delete);
}

#[test]
fn chart_text_format_reaches_html_and_pdf() {
    let mut s = source();
    styled(&mut s);
    let out = s.execute("file.exportPdf", json!({})).unwrap();
    let pdf = io::base64_decode(out["base64"].as_str().unwrap()).unwrap();
    let pdf = String::from_utf8_lossy(&pdf);
    assert!(pdf.contains("/BaseFont /Times-BoldItalic"), "chart title font missing");
    assert!(pdf.contains("Regional sales"));

    s.execute("chart.set", json!({"format":{"text":{"title":{"name":"A \" & <Serif>","italic":true}}}})).unwrap();
    let html = io::to_html(&s.doc().unwrap().wb, 0).unwrap();
    assert!(
        html.contains("font-family=\"A &quot; &amp; &lt;Serif&gt;, Helvetica, Arial, sans-serif\""),
        "chart font must be escaped and retain a generic fallback in HTML"
    );
    assert!(html.contains("font-style=\"italic\""));
}

#[test]
fn an_imported_horizontal_3d_bar_applies_its_value_axis_display_unit_in_the_preview() {
    use std::io::Read;

    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range":"A1","values":[["Category","Values"],["A",1000],["B",3000]]})).unwrap();
    let id = s.execute("insert.chart", json!({"type":"bar","range":"A1:B3","at":"D2"})).unwrap()["chart"].as_u64().unwrap();
    s.execute("chart.set", json!({"chart":id,"threeD":{"barShape":"box"},"format":{"y_axis":{"display_unit":1000.0,"display_unit_label":true}}}))
        .unwrap();
    let wb = s.doc().unwrap().wb.clone();
    let bytes = gridcraft_xlsx::write_xlsx(&wb).unwrap();
    let mut xml = String::new();
    zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap().by_name("xl/charts/chart1.xml").unwrap().read_to_string(&mut xml).unwrap();
    assert!(xml.contains("<c:dispUnits><c:builtInUnit val=\"thousands\"/><c:dispUnitsLbl/></c:dispUnits>"), "{xml}");
    assert!(xml.contains("<c:bar3DChart>"), "{xml}");

    let (back, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let chart = &back.sheets[0].charts[0];
    assert_eq!(chart.kind, gridcraft_model::ChartKind::BarClustered);
    assert!(chart.three_d.is_some());
    assert_eq!(chart.format.y_axis.display_unit, Some(1000.0), "import keeps the value-axis unit in the y role");
    let data = gridcraft_chart::resolve(&back, 0, chart);
    let prims = gridcraft_chart::render(chart, &data, 480.0, 320.0, &gridcraft_chart::ApproxMeasure);
    let ticks: Vec<_> = prims
        .iter()
        .filter_map(|p| match p {
            gridcraft_chart::Prim::Text { text, role, .. } if role == "y_axis" => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(ticks.contains(&"Thousands"), "the preview draws the imported unit label: {ticks:?}");
    let values: Vec<f64> = ticks.iter().filter_map(|t| t.parse::<f64>().ok()).collect();
    assert!(!values.is_empty(), "the preview draws numeric value ticks: {ticks:?}");
    assert_eq!(values, vec![0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0], "the preview scales the ticks by the imported unit: {ticks:?}");
}
