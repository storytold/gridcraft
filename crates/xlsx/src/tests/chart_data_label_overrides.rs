//! Per-point data-label overrides (`c:dLbls/c:dLbl`) carried natively in DrawingML, their
//! series-versus-chart-group precedence, and their XLSX round trips.

use gridcraft_model::{
    Anchor, Chart, ChartDataLabels, ChartFormat, ChartKind, ChartPointLabels, ChartSeriesFormat, ChartSurface, ChartTextFormat, LegendPos, Series,
    Workbook,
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
fn series_point_labels_stay_with_their_series() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/><c:dLbls><c:dLbl><c:idx val="1"/><c:showVal val="0"/><c:dLblPos val="inEnd"/></c:dLbl></c:dLbls></c:ser><c:dLbls><c:dLbl><c:idx val="1"/><c:showVal val="1"/><c:dLblPos val="outEnd"/></c:dLbl><c:dLbl><c:idx val="2"/><c:showSerName val="1"/></c:dLbl><c:showVal val="1"/><c:showCatName val="0"/><c:showSerName val="0"/><c:showPercent val="0"/><c:showLegendKey val="0"/></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
    let ch = read(xml);
    let labels = ch.format.data_label_options.expect("data label options");
    assert_eq!(labels.points[&1].show_value, Some(true), "the group keeps its own point");
    assert_eq!(labels.points[&1].position.as_deref(), Some("outsideEnd"));
    assert_eq!(labels.points[&2].show_series_name, Some(true));
    let series = ch.format.series[&0].data_labels.as_ref().expect("series-owned labels");
    assert_eq!(series.points[&1].show_value, Some(false), "the series override is separate");
    assert_eq!(series.points[&1].position.as_deref(), Some("insideEnd"));
}

/// A point-only series `dLbls` must not turn the group's category labels into values: it only
/// carries the point overrides and inherits content settings from the chart group.
#[test]
fn a_point_only_series_block_inherits_the_group_content() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/><c:dLbls><c:dLbl><c:idx val="1"/><c:delete val="1"/></c:dLbl></c:dLbls></c:ser><c:dLbls><c:showVal val="0"/><c:showCatName val="1"/><c:showSerName val="0"/><c:showPercent val="0"/><c:showLegendKey val="0"/></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
    let mut ch = read(xml);
    let group = ch.format.data_label_options.as_ref().expect("group options");
    assert!(!group.show_value && group.show_category_name, "the group shows categories only");
    let style = ch.format.series.get(&0).expect("series point overrides");
    assert!(style.data_labels_inherit, "the point-only block inherits the group content");
    assert!(style.data_labels.as_ref().expect("series label block").points[&1].delete);

    ch.data_labels = true;
    let saved = written(&ch);
    let series = saved.split("<c:ser>").nth(1).and_then(|part| part.split("</c:ser>").next()).expect("series element");
    assert!(!series.contains("<c:showVal") && !series.contains("<c:showCatName"), "a point-only block emits no content flags: {saved}");
    let back = read(&saved);
    let style = back.format.series.get(&0).expect("series point overrides after save");
    assert!(style.data_labels_inherit, "the point-only block stays point-only after a save");
    assert!(style.data_labels.as_ref().expect("series label block").points[&1].delete);
    let group = back.format.data_label_options.as_ref().expect("group options after save");
    assert!(!group.show_value && group.show_category_name);
}

/// Explicit series content flags without point overrides must be native XML, not just an
/// extension record, so a reader that ignores the extension still sees them.
#[test]
fn explicit_series_flags_are_written_natively_without_point_overrides() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.data_label_options = Some(ChartDataLabels { show_value: false, show_category_name: true, ..Default::default() });
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            data_labels: Some(ChartDataLabels { show_value: true, show_category_name: false, ..Default::default() }),
            data_labels_inherit: false,
            ..Default::default()
        },
    );
    let xml = written(&ch);
    let series = xml.split("<c:ser>").nth(1).and_then(|part| part.split("</c:ser>").next()).expect("series element");
    assert!(series.contains("<c:dLbls>"), "the series states its own label block: {xml}");
    assert!(series.contains("<c:showVal val=\"1\"/>") && series.contains("<c:showCatName val=\"0\"/>"), "series content flags are native: {xml}");
    let start = xml.find("<c:extLst>").expect("extension");
    let end = xml.find("</c:extLst>").expect("extension end") + "</c:extLst>".len();
    let native_only = format!("{}{}", &xml[..start], &xml[end..]);
    let back = read(&native_only);
    let style = back.format.series.get(&0).expect("series label block in native-only XML");
    assert!(!style.data_labels_inherit);
    let labels = style.data_labels.as_ref().expect("series labels");
    assert!(labels.show_value && !labels.show_category_name, "native series flags beat the group content: {labels:?}");
}

/// Explicit content flags on a series `dLbls` are series-local overrides, not inherited content.
#[test]
fn explicit_series_label_flags_win_over_the_group_content() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/><c:dLbls><c:dLbl><c:idx val="2"/><c:delete val="1"/></c:dLbl><c:showVal val="1"/><c:showCatName val="0"/><c:showSerName val="0"/><c:showPercent val="0"/><c:showLegendKey val="0"/></c:dLbls></c:ser><c:dLbls><c:showVal val="0"/><c:showCatName val="1"/><c:showSerName val="0"/><c:showPercent val="0"/><c:showLegendKey val="0"/></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
    let mut ch = read(xml);
    let style = ch.format.series.get(&0).expect("series label overrides");
    assert!(!style.data_labels_inherit, "explicit series flags are not inherited");
    let labels = style.data_labels.as_ref().expect("series label block");
    assert!(labels.show_value && !labels.show_category_name, "the series flags win");
    assert!(labels.points[&2].delete);

    ch.data_labels = true;
    let back = read(&written(&ch));
    let style = back.format.series.get(&0).expect("series label overrides after save");
    assert!(!style.data_labels_inherit, "the explicit series block stays explicit");
    let labels = style.data_labels.as_ref().expect("series label block after save");
    assert!(labels.show_value && !labels.show_category_name, "series flags survive the round trip");
    assert!(labels.points[&2].delete);
}

/// Turning the chart-level Data Labels toggle off suppresses the series' native content flags
/// while keeping the stored series configuration, so re-enabling labels restores it.
#[test]
fn disabling_data_labels_suppresses_series_flags_and_keeps_them_stored() {
    let mut ch = chart();
    ch.data_labels = false;
    let mut labels = ChartDataLabels { show_value: true, show_category_name: false, ..Default::default() };
    labels.points.insert(1, ChartPointLabels { delete: true, ..Default::default() });
    ch.format.series.insert(0, ChartSeriesFormat { data_labels: Some(labels), data_labels_inherit: false, ..Default::default() });
    let xml = written(&ch);
    let series = xml.split("<c:ser>").nth(1).and_then(|part| part.split("</c:ser>").next()).expect("series element");
    assert!(!series.contains("<c:showVal val=\"1\"/>"), "disabled labels emit no enabled series flags: {xml}");
    assert!(series.contains("<c:delete val=\"1\"/>"), "point overrides stay native: {xml}");
    assert!(xml.contains("<c:showVal val=\"0\"/>"), "the chart group states labels are off: {xml}");
    let back = read(&xml);
    assert!(!back.data_labels, "disabled labels stay disabled after a save: {xml}");
    let style = back.format.series.get(&0).expect("stored series label configuration");
    assert!(!style.data_labels_inherit);
    let stored = style.data_labels.as_ref().expect("series labels");
    assert!(stored.show_value && !stored.show_category_name, "the stored configuration is kept: {stored:?}");
    assert!(stored.points[&1].delete, "the point override survives the disabled save: {stored:?}");

    let mut reenabled = back;
    reenabled.data_labels = true;
    let xml = written(&reenabled);
    let series = xml.split("<c:ser>").nth(1).and_then(|part| part.split("</c:ser>").next()).expect("series element");
    assert!(
        series.contains("<c:showVal val=\"1\"/>") && series.contains("<c:showCatName val=\"0\"/>"),
        "re-enabling labels restores the explicit series flags: {xml}"
    );
    let back = read(&xml);
    assert!(back.data_labels);
    let style = back.format.series.get(&0).expect("series label configuration after re-enable");
    assert!(!style.data_labels_inherit);
    let labels = style.data_labels.as_ref().expect("series labels after re-enable");
    assert!(labels.show_value && !labels.show_category_name, "explicit series flags survive the round trip: {labels:?}");
    assert!(labels.points[&1].delete, "the point override survives re-enabling: {labels:?}");
}

#[test]
fn native_series_labels_follow_model_position_not_native_idx() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="7"/><c:order val="0"/><c:dLbls><c:showVal val="1"/><c:showCatName val="0"/></c:dLbls></c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx></c:plotArea></c:chart></c:chartSpace>"#;
    let ch = read(xml);
    let labels = ch.format.series.get(&0).and_then(|style| style.data_labels.as_ref()).expect("native series labels");
    assert!(labels.show_value && !labels.show_category_name, "the block stays on model position 0: {labels:?}");
}

#[test]
fn disabling_data_labels_hides_a_point_show_value_override_and_restores_it() {
    let mut ch = chart();
    ch.data_labels = false;
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            data_labels: Some(with_points(0, ChartPointLabels { show_value: Some(true), ..Default::default() })),
            ..Default::default()
        },
    );
    let xml = written(&ch);
    let series = xml.split("<c:ser>").nth(1).and_then(|part| part.split("</c:ser>").next()).expect("series element");
    assert!(!series.contains("<c:showVal val=\"1\"/>"), "disabled labels write no showing point block: {series}");
    let back = read(&xml);
    let stored = back.format.series[&0].data_labels.as_ref().expect("stored labels");
    assert_eq!(stored.points[&0].show_value, Some(true), "the point override survives the disabled save");
    let mut reenabled = back;
    reenabled.data_labels = true;
    let xml = written(&reenabled);
    let series = xml.split("<c:ser>").nth(1).and_then(|part| part.split("</c:ser>").next()).expect("series element");
    assert!(series.contains("<c:showVal val=\"1\"/>"), "re-enabling restores the point override: {series}");
}

#[test]
fn a_deleted_point_label_keeps_its_stored_formatting() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            data_labels: Some(with_points(0, ChartPointLabels { delete: true, number_format: Some("0.00".into()), ..Default::default() })),
            ..Default::default()
        },
    );
    let xml = written(&ch);
    let back = read(&xml);
    let label = &back.format.series[&0].data_labels.as_ref().expect("labels").points[&0];
    assert!(label.delete);
    assert_eq!(label.number_format.as_deref(), Some("0.00"), "deleted point formatting stays stored");
    let mut shown = back;
    shown.format.series.get_mut(&0).expect("series").data_labels.as_mut().expect("labels").points.get_mut(&0).expect("point").delete = false;
    let xml = written(&shown);
    let series = xml.split("<c:ser>").nth(1).and_then(|part| part.split("</c:ser>").next()).expect("series element");
    assert!(series.contains("formatCode=\"0.00\""), "un-deleting restores the format: {series}");

    let mut grouped = chart();
    grouped.data_labels = true;
    grouped.format.data_label_options =
        Some(with_points(0, ChartPointLabels { delete: true, number_format: Some("0.0".into()), ..Default::default() }));
    let back = read(&written(&grouped));
    let stored = &back.format.data_label_options.expect("group options").points[&0];
    assert!(stored.delete && stored.number_format.as_deref() == Some("0.0"), "group point formatting survives: {stored:?}");
}

#[test]
fn a_series_label_number_format_round_trips_natively() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            data_labels: Some(ChartDataLabels { show_value: true, number_format: Some("0.00".into()), ..Default::default() }),
            ..Default::default()
        },
    );
    let xml = written(&ch);
    let series = xml.split("<c:ser>").nth(1).and_then(|part| part.split("</c:ser>").next()).expect("series element");
    assert!(series.contains(r#"<c:numFmt formatCode="0.00" sourceLinked="0"/>"#), "series numFmt is written: {series}");
    let back = read(&xml);
    assert_eq!(
        back.format.series[&0].data_labels.as_ref().and_then(|labels| labels.number_format.as_deref()),
        Some("0.00"),
        "series numFmt round-trips"
    );
}

/// Deleting one point in one series must not hide that point in the other series.
#[test]
fn a_point_delete_in_one_series_does_not_reach_another() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.series.push(Series { name: Some("Second".into()), values: "Data!$C$2:$C$4".into(), ..Default::default() });
    ch.format.series.insert(
        0,
        gridcraft_model::ChartSeriesFormat {
            data_labels: Some(with_points(0, ChartPointLabels { delete: true, ..Default::default() })),
            ..Default::default()
        },
    );
    let xml = written(&ch);
    let series: Vec<&str> = xml.split("<c:ser>").skip(1).map(|part| part.split("</c:ser>").next().unwrap()).collect();
    assert!(series[0].contains("<c:delete val=\"1\"/>"), "the override is written on its own series: {xml}");
    assert!(!series[1].contains("<c:delete val=\"1\"/>"), "the other series has none");
    let group = xml.rsplit_once("</c:ser>").map_or("", |(_, after)| after);
    assert!(!group.contains("<c:dLbl><c:idx val=\"0\"/><c:delete"), "the group did not gain it");

    let back = read(&xml);
    assert!(back.format.series[&0].data_labels.as_ref().unwrap().points[&0].delete, "the scoped delete survives a reopen");
    assert!(back.format.series.get(&1).and_then(|s| s.data_labels.as_ref()).is_none());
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

#[test]
fn line_label_above_and_below_round_trip_through_native_t_and_b() {
    for (model, drawing) in [("above", "t"), ("below", "b")] {
        let mut ch = chart();
        ch.kind = ChartKind::LineMarkers;
        ch.data_labels = true;
        ch.format.data_label_options = Some(ChartDataLabels { position: Some(model.into()), ..Default::default() });
        let xml = written(&ch);
        assert!(xml.contains(&format!(r#"<c:dLblPos val="{drawing}"/>"#)), "{model}: {xml}");
        let back = read(&xml);
        let labels = back.format.data_label_options.expect("data label options");
        assert_eq!(labels.position.as_deref(), Some(model), "{model} must survive reopening");
    }
}
