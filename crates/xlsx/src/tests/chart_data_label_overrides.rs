//! Per-point data-label overrides (`c:dLbls/c:dLbl`) carried natively in DrawingML, their
//! series-versus-chart-group precedence, and their XLSX round trips.

use gridcraft_model::{
    Anchor, Chart, ChartDataLabels, ChartFormat, ChartKind, ChartPointLabels, ChartSurface, ChartTextFormat, LegendPos, Series, Workbook,
};

fn chart() -> Chart {
    Chart {
        id: 1,
        kind: ChartKind::ColumnClustered,
        anchor: Anchor::default(),
        title: Some("Sales".into()),
        series: vec![Series {
            name: Some("Sales".into()),
            values: "Data!$B$2:$B$4".into(),
            categories: Some("Data!$A$2:$A$4".into()),
            ..Default::default()
        }],
        legend: LegendPos::Bottom,
        data_labels: false,
        data_table: None,
        gridlines: true,
        style: 2,
        hole_size: 75,
        first_slice_angle: 0,
        x_title: None,
        y_title: None,
        source: None,
        by_rows: false,
        pivot: None,
        format: ChartFormat::default(),
    }
}

fn written(ch: &Chart) -> String {
    crate::chart::write_chart(&Workbook::new(), 0, ch, "Book1")
}

fn read(xml: &str) -> Chart {
    crate::chart::read_chart(&crate::xml::parse(xml.as_bytes()).expect("chart XML")).expect("chart").0
}

fn with_points(index: u16, label: ChartPointLabels) -> ChartDataLabels {
    ChartDataLabels { points: std::iter::once((index, label)).collect(), ..Default::default() }
}

#[test]
fn a_value_only_point_override_round_trips() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.data_label_options =
        Some(with_points(1, ChartPointLabels { show_value: Some(true), show_category_name: Some(false), ..Default::default() }));
    let xml = written(&ch);
    assert!(xml.contains("<c:dLbl><c:idx val=\"1\"/><c:showVal val=\"1\"/><c:showCatName val=\"0\"/></c:dLbl>"), "{xml}");
    let back = read(&xml);
    let labels = back.format.data_label_options.expect("data label options");
    assert_eq!(labels.points[&1].show_value, Some(true));
    assert_eq!(labels.points[&1].show_category_name, Some(false));
    assert!(!labels.points[&1].delete);
}

#[test]
fn a_deleted_point_label_keeps_its_picture_fills() {
    use gridcraft_model::ChartPictureFill;
    let fill = ChartPictureFill { data: std::sync::Arc::new(vec![1, 2, 3, 4]), mime: "image/png".into(), ..Default::default() };
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.data_label_options = Some(with_points(
        2,
        ChartPointLabels {
            delete: true,
            fill: ChartSurface { picture: Some(fill.clone()), ..Default::default() },
            text: ChartTextFormat { picture: Some(fill), ..Default::default() },
            ..Default::default()
        },
    ));
    let xml = written(&ch);
    assert!(xml.contains("<c:dLbl><c:idx val=\"2\"/><c:delete val=\"1\"/></c:dLbl>"), "{xml}");
    let back = read(&xml);
    let label = back.format.data_label_options.expect("data label options").points.remove(&2).expect("point 2 stays");
    assert!(label.delete, "the deleted point stays deleted");
    assert_eq!(label.fill.picture.as_ref().map(|p| p.data.to_vec()), Some(vec![1, 2, 3, 4]), "the fill picture survives");
    assert_eq!(label.text.picture.as_ref().map(|p| p.data.to_vec()), Some(vec![1, 2, 3, 4]), "the text picture survives");
}

#[test]
fn a_deleted_point_label_hides_only_that_label() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.data_label_options = Some(with_points(2, ChartPointLabels { delete: true, ..Default::default() }));
    let xml = written(&ch);
    assert!(xml.contains("<c:dLbl><c:idx val=\"2\"/><c:delete val=\"1\"/></c:dLbl>"), "{xml}");
    // The chart-group flags stay on, so the other points keep their labels.
    assert!(xml.contains("<c:showVal val=\"1\"/>"), "{xml}");
    let back = read(&xml);
    let labels = back.format.data_label_options.expect("data label options");
    assert!(labels.points[&2].delete);
    assert_eq!(labels.points.len(), 1);
}

#[test]
fn point_position_number_format_fill_and_text_round_trip() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.data_label_options = Some(with_points(
        1,
        ChartPointLabels {
            show_value: Some(true),
            position: Some("outsideEnd".into()),
            number_format: Some("0.0%".into()),
            fill: ChartSurface {
                fill: Some([0x10, 0x20, 0x30, 0xFF]),
                border: Some([0x40, 0x50, 0x60, 0xFF]),
                border_width: Some(0.75),
                ..Default::default()
            },
            text: ChartTextFormat { size: Some(9.0), bold: Some(true), color: Some([0x70, 0x80, 0x90, 0xFF]), ..Default::default() },
            ..Default::default()
        },
    ));
    let xml = written(&ch);
    for needle in [
        "<c:idx val=\"1\"/>",
        "<c:numFmt formatCode=\"0.0%\" sourceLinked=\"0\"/>",
        "<c:dLblPos val=\"outEnd\"/>",
        "<a:srgbClr val=\"102030\">",
        "<a:srgbClr val=\"405060\">",
        "sz=\"900\"",
    ] {
        assert!(xml.contains(needle), "missing {needle}: {xml}");
    }
    let back = read(&xml);
    assert_eq!(back.format.data_label_options, ch.format.data_label_options);
}

#[test]
fn series_point_labels_win_over_the_chart_group() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/><c:dLbls><c:dLbl><c:idx val="1"/><c:showVal val="0"/><c:dLblPos val="inEnd"/></c:dLbl></c:dLbls></c:ser><c:dLbls><c:dLbl><c:idx val="1"/><c:showVal val="1"/><c:dLblPos val="outEnd"/></c:dLbl><c:dLbl><c:idx val="2"/><c:showSerName val="1"/></c:dLbl><c:showVal val="1"/><c:showCatName val="0"/><c:showSerName val="0"/><c:showPercent val="0"/><c:showLegendKey val="0"/></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
    let labels = read(xml).format.data_label_options.expect("data label options");
    assert_eq!(labels.points[&1].show_value, Some(false), "the series block is more specific");
    assert_eq!(labels.points[&1].position.as_deref(), Some("insideEnd"));
    assert_eq!(labels.points[&2].show_series_name, Some(true), "a group-only point still reads");
}

#[test]
fn default_charts_write_no_point_labels() {
    for labels in [false, true] {
        let mut ch = chart();
        ch.data_labels = labels;
        let xml = written(&ch);
        assert!(!xml.contains("<c:dLbl>"), "no per-point entries by default: {xml}");
        assert_eq!(read(&xml).format.data_label_options, None);
    }
}
