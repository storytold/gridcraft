//! Per-point data-label overrides (`c:dLbls/c:dLbl`) carried natively in DrawingML, their
//! series-versus-chart-group precedence, and their XLSX round trips.

use gridcraft_model::{
    Anchor, Chart, ChartDataLabels, ChartEffects, ChartFormat, ChartKind, ChartPointLabels, ChartSeriesFormat, ChartShadow, ChartSurface,
    ChartTextFormat, LegendPos, Series, Workbook,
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
    // The group `dLbls` states only default content, so it leaves no chart-wide options behind;
    // its point entries move to the member series.
    assert!(ch.format.data_label_options.is_none(), "group points move to the member series");
    let series = ch.format.series[&0].data_labels.as_ref().expect("series-owned labels");
    assert_eq!(series.points[&1].show_value, Some(false), "the series override wins over the group point");
    assert_eq!(series.points[&1].position.as_deref(), Some("insideEnd"));
    assert_eq!(series.points[&2].show_series_name, Some(true), "series 0 inherits the group point 2");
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

fn chart_with_extension(plot: &str, stored: &ChartFormat) -> String {
    format!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>{plot}<c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart>{}</c:chartSpace>"#,
        crate::chart::format_extension(stored, "c")
    )
}

/// `sourceLinked="1"` on a native `c:numFmt` relinks the labels to the source: the stored
/// extension overrides are cleared at the group, point and series scopes. Native XML that omits
/// `numFmt` keeps them.
#[test]
fn relinked_native_label_number_formats_clear_the_stored_overrides() {
    let mut series_labels = ChartDataLabels { number_format: Some("0.00".into()), ..Default::default() };
    series_labels.points.insert(1, ChartPointLabels { number_format: Some("0.0%".into()), ..Default::default() });
    let mut group_labels = ChartDataLabels { number_format: Some("0.00".into()), ..Default::default() };
    group_labels.points.insert(2, ChartPointLabels { number_format: Some("0.0%".into()), ..Default::default() });
    let stored = ChartFormat {
        data_label_options: Some(group_labels),
        series: [(0usize, ChartSeriesFormat { data_labels: Some(series_labels), ..Default::default() })].into_iter().collect(),
        ..Default::default()
    };
    let relinked = chart_with_extension(
        r#"<c:ser><c:idx val="0"/><c:order val="0"/><c:dLbls><c:numFmt formatCode="0.00" sourceLinked="1"/><c:dLbl><c:idx val="1"/><c:numFmt formatCode="0.0%" sourceLinked="1"/><c:showVal val="1"/></c:dLbl></c:dLbls></c:ser><c:dLbls><c:numFmt formatCode="0.00" sourceLinked="1"/><c:dLbl><c:idx val="2"/><c:numFmt formatCode="0.0%" sourceLinked="1"/><c:showVal val="1"/></c:dLbl><c:showVal val="1"/></c:dLbls>"#,
        &stored,
    );
    let back = read(&relinked);
    let group = back.format.data_label_options.expect("group label options");
    assert_eq!(group.number_format, None, "an explicit source link clears the group override");
    assert!(group.number_format_linked, "the explicit group source link is kept");
    assert_eq!(group.points[&2].number_format, None, "an explicit source link clears the point override");
    assert!(group.points[&2].number_format_linked, "the explicit point source link is kept");
    let series = back.format.series[&0].data_labels.as_ref().expect("series label options");
    assert_eq!(series.number_format, None, "an explicit source link clears the series override");
    assert!(series.number_format_linked, "the explicit series source link is kept");
    assert_eq!(series.points[&1].number_format, None, "an explicit source link clears the series point override");
    assert!(series.points[&1].number_format_linked, "the explicit series point source link is kept");

    let omitted = chart_with_extension(r#"<c:ser><c:idx val="0"/><c:order val="0"/></c:ser><c:dLbls><c:showVal val="1"/></c:dLbls>"#, &stored);
    let back = read(&omitted);
    let group = back.format.data_label_options.expect("group label options");
    assert_eq!(group.number_format.as_deref(), Some("0.00"), "omitted numFmt keeps the stored group override");
    assert_eq!(group.points[&2].number_format.as_deref(), Some("0.0%"), "omitted numFmt keeps the stored point override");
    let series = back.format.series[&0].data_labels.as_ref().expect("series label options");
    assert_eq!(series.number_format.as_deref(), Some("0.00"), "omitted numFmt keeps the stored series override");
    assert_eq!(series.points[&1].number_format.as_deref(), Some("0.0%"));
}

#[test]
fn explicit_source_links_round_trip_at_point_and_series_scopes() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.data_label_options = Some(ChartDataLabels { number_format: Some("0.00".into()), ..Default::default() });
    let mut series_labels = ChartDataLabels { number_format_linked: true, ..Default::default() };
    series_labels.points.insert(1, ChartPointLabels { number_format_linked: true, ..Default::default() });
    ch.format.series.insert(0, ChartSeriesFormat { data_labels: Some(series_labels), ..Default::default() });
    let xml = written(&ch);
    let series = xml.split("<c:ser>").nth(1).and_then(|part| part.split("</c:ser>").next()).expect("series element");
    assert!(series.contains(r#"<c:numFmt formatCode="General" sourceLinked="1"/>"#), "the series source link is written: {xml}");
    assert!(
        series.contains(r#"<c:dLbl><c:idx val="1"/><c:numFmt formatCode="General" sourceLinked="1"/>"#),
        "the point source link is written: {xml}"
    );
    let back = read(&xml);
    let group = back.format.data_label_options.expect("group options stay");
    assert_eq!(group.number_format.as_deref(), Some("0.00"), "the group override is kept");
    let labels = back.format.series[&0].data_labels.as_ref().expect("series label options");
    assert!(labels.number_format_linked, "the series source link survives a reopen");
    assert!(labels.points[&1].number_format_linked, "the point source link survives a reopen");
}

/// With Data Labels off the writer emits only the role's text; reopening must not overwrite an
/// options-layer size with the role's.
#[test]
fn disabling_data_labels_keeps_the_options_text_override() {
    let mut ch = chart();
    ch.data_labels = false;
    ch.format.text.insert("data_labels".into(), ChartTextFormat { size: Some(10.0), ..Default::default() });
    ch.format.data_label_options = Some(ChartDataLabels { text: ChartTextFormat { size: Some(24.0), ..Default::default() }, ..Default::default() });
    let xml = written(&ch);
    assert!(xml.contains(r#"sz="1000""#), "the disabled block carries the role text: {xml}");
    let back = read(&xml);
    assert_eq!(back.format.data_label_options.as_ref().expect("options").text.size, Some(24.0), "the options override survives");
    assert_eq!(back.format.text.get("data_labels").and_then(|style| style.size), Some(10.0), "the role keeps its size");
    let mut reenabled = back;
    reenabled.data_labels = true;
    let on = written(&reenabled);
    assert!(on.contains(r#"sz="2400""#), "re-enabling labels restores the 24 pt override: {on}");
}

/// With only the legend key shown the enabled block still owns the flattened text: reopening
/// keeps the 24 pt options override out of the 10 pt `data_labels` role.
#[test]
fn legend_key_only_labels_keep_the_role_text_size_on_reopen() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.text.insert("data_labels".into(), ChartTextFormat { size: Some(10.0), ..Default::default() });
    ch.format.data_label_options = Some(ChartDataLabels {
        show_value: false,
        show_legend_key: true,
        text: ChartTextFormat { size: Some(24.0), ..Default::default() },
        ..Default::default()
    });
    let xml = written(&ch);
    assert!(xml.contains(r#"<c:showLegendKey val="1"/>"#), "the legend key is shown: {xml}");
    assert!(xml.contains(r#"sz="2400""#), "the effective override is flattened: {xml}");
    let back = read(&xml);
    assert_eq!(back.format.text.get("data_labels").and_then(|style| style.size), Some(10.0), "the role keeps its 10 pt size");
    let options = back.format.data_label_options.as_ref().expect("options stay");
    assert_eq!(options.text.size, Some(24.0), "the options keep their 24 pt override");
    assert!(options.show_legend_key, "the legend key survives");
    let mut cleared = back;
    cleared.format.data_label_options = None;
    let restored = written(&cleared);
    assert!(restored.contains(r#"sz="1000""#), "clearing the override restores the 10 pt role: {restored}");
}

/// A deleted group block is not the enabled writer's flattened block: its text belongs to the
/// role, so a `delete` block must not be routed through the options-layer merge.
#[test]
fn a_deleted_group_block_routes_its_text_to_the_role() {
    let mut stored = ChartFormat::default();
    stored.text.insert("data_labels".into(), ChartTextFormat { size: Some(10.0), ..Default::default() });
    stored.data_label_options = Some(ChartDataLabels { text: ChartTextFormat { size: Some(24.0), ..Default::default() }, ..Default::default() });
    let xml = chart_with_extension(
        r#"<c:dLbls><c:delete val="1"/><c:showLegendKey val="1"/><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="2400"/></a:pPr></a:p></c:txPr></c:dLbls>"#,
        &stored,
    );
    let back = read(&xml);
    assert_eq!(back.format.text.get("data_labels").and_then(|style| style.size), Some(24.0), "a deleted block's native text belongs to the role");
}
#[test]
fn a_series_label_text_override_is_read_natively_and_clears_effects() {
    let stored_labels = ChartDataLabels {
        text: ChartTextFormat {
            size: Some(12.0),
            effects: ChartEffects { outer_shadow: Some(ChartShadow::default()), ..Default::default() },
            ..Default::default()
        },
        ..Default::default()
    };
    let stored = ChartFormat {
        series: [(0usize, ChartSeriesFormat { data_labels: Some(stored_labels), ..Default::default() })].into_iter().collect(),
        ..Default::default()
    };
    let xml = chart_with_extension(
        r#"<c:ser><c:idx val="0"/><c:order val="0"/><c:dLbls><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="1800"><a:effectLst/></a:defRPr></a:pPr></a:p></c:txPr></c:dLbls></c:ser>"#,
        &stored,
    );
    let back = read(&xml);
    let labels = back.format.series[&0].data_labels.as_ref().expect("series label block");
    assert_eq!(labels.text.size, Some(18.0), "native series-label text overrides the stored size");
    assert!(labels.text.effects.is_default(), "an empty native effect list clears the stored label shadow");
}

/// A series `c:dLbls` stating only a `numFmt` keeps inheriting the group's content flags: it
/// must not turn the category-only group into value labels or write series flags on the next save.
#[test]
fn a_series_number_format_only_block_keeps_the_group_content() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/><c:dLbls><c:numFmt formatCode="0.00" sourceLinked="0"/></c:dLbls></c:ser><c:dLbls><c:showVal val="0"/><c:showCatName val="1"/><c:showSerName val="0"/><c:showPercent val="0"/><c:showLegendKey val="0"/></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
    let mut ch = read(xml);
    let group = ch.format.data_label_options.as_ref().expect("group options");
    assert!(!group.show_value && group.show_category_name, "the group shows categories only: {group:?}");
    let style = ch.format.series.get(&0).expect("series labels");
    assert!(style.data_labels_inherit, "a numFmt-only series block inherits the group content");
    let labels = style.data_labels.as_ref().expect("series label block");
    assert_eq!(labels.number_format.as_deref(), Some("0.00"));
    assert!(labels.show_value && !labels.show_category_name, "no native series content flags were read: {labels:?}");

    ch.data_labels = true;
    let saved = written(&ch);
    let series = saved.split("<c:ser>").nth(1).and_then(|part| part.split("</c:ser>").next()).expect("series element");
    assert!(series.contains(r#"<c:numFmt formatCode="0.00" sourceLinked="0"/>"#), "the series format is native: {saved}");
    assert!(!series.contains("<c:showVal") && !series.contains("<c:showCatName"), "a numFmt-only series emits no content flags: {saved}");
    let back = read(&saved);
    let style = back.format.series.get(&0).expect("series labels after save");
    assert!(style.data_labels_inherit, "the numFmt-only block stays inheriting after a save");
    assert_eq!(style.data_labels.as_ref().and_then(|labels| labels.number_format.as_deref()), Some("0.00"));
    let group = back.format.data_label_options.as_ref().expect("group options after save");
    assert!(!group.show_value && group.show_category_name, "the group content survives: {group:?}");
}

/// The writer flattens the role and the option override into one native text block. Reopening an
/// unchanged flattened value must not move it into the other layer; a native edit of an owned
/// property lands on the override so it keeps winning at render time.
#[test]
fn native_label_text_edits_land_on_the_layer_that_owns_the_property() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.text.insert("data_labels".into(), ChartTextFormat { size: Some(10.0), ..Default::default() });
    ch.format.data_label_options = Some(ChartDataLabels { text: ChartTextFormat { size: Some(24.0), ..Default::default() }, ..Default::default() });
    let xml = written(&ch);
    assert!(xml.contains(r#"sz="2400""#), "the effective override is flattened: {xml}");
    let back = read(&xml);
    assert_eq!(back.format.text.get("data_labels").and_then(|style| style.size), Some(10.0), "the flattened override stays out of the role");
    assert_eq!(back.format.data_label_options.as_ref().expect("options").text.size, Some(24.0));
    let mut cleared = back;
    cleared.format.data_label_options = None;
    let restored = written(&cleared);
    assert!(restored.contains(r#"sz="1000""#), "clearing the override restores the role size: {restored}");

    let edited = xml.replace(r#"sz="2400""#, r#"sz="1800""#);
    let back = read(&edited);
    assert_eq!(back.format.text.get("data_labels").and_then(|style| style.size), Some(10.0), "the role size is untouched");
    assert_eq!(back.format.data_label_options.expect("options").text.size, Some(18.0), "the native size edit lands on the override");

    // A native fill edit of an options-owned colour lands on the options, not the role.
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.text.insert("data_labels".into(), ChartTextFormat { color: Some([0, 255, 0, 255]), ..Default::default() });
    ch.format.data_label_options =
        Some(ChartDataLabels { text: ChartTextFormat { color: Some([255, 0, 0, 255]), ..Default::default() }, ..Default::default() });
    let xml = written(&ch);
    assert!(xml.contains(r#"<a:srgbClr val="FF0000">"#), "the options colour is flattened: {xml}");
    let edited = xml.replace(r#"<a:srgbClr val="FF0000">"#, r#"<a:srgbClr val="0000FF">"#);
    assert_ne!(edited, xml);
    let back = read(&edited);
    let role = back.format.text.get("data_labels").expect("role");
    assert_eq!(role.color, Some([0, 255, 0, 255]), "the role colour is untouched by the owned edit");
    let options = back.format.data_label_options.expect("options");
    assert_eq!(options.text.color, Some([0, 0, 255, 255]), "the native blue edit lands on the options colour");
}

/// A point label's typeface (`text.name`) has no native DrawingML serialization. The extension
/// must keep it while Data Labels is on, native edits of supported properties still win, and the
/// reopened point keeps its typeface.
#[test]
fn a_point_label_typeface_survives_a_native_round_trip() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            data_labels: Some(ChartDataLabels {
                show_value: true,
                show_category_name: false,
                points: [(
                    1u16,
                    ChartPointLabels {
                        text: ChartTextFormat { name: Some("Aptos".into()), size: Some(12.0), ..Default::default() },
                        ..Default::default()
                    },
                )]
                .into_iter()
                .collect(),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    let xml = written(&ch);
    assert!(xml.contains(r#"<c:dLbl><c:idx val="1"/>"#), "the point label is written natively: {xml}");
    let native = xml.split("<c:extLst>").next().expect("native part before the extension");
    assert!(!native.contains("Aptos"), "the native point writer cannot state the typeface: {xml}");
    assert!(xml.contains("\"name\":\"Aptos\""), "the extension keeps the typeface: {xml}");
    let back = read(&xml);
    let label = &back.format.series[&0].data_labels.as_ref().expect("labels").points[&1];
    assert_eq!(label.text.name.as_deref(), Some("Aptos"), "the typeface survives reopening");
    assert_eq!(label.text.size, Some(12.0));

    let edited = xml.replace(r#"sz="1200""#, r#"sz="1400""#);
    assert_ne!(edited, xml, "the point size is native: {xml}");
    let back = read(&edited);
    let label = &back.format.series[&0].data_labels.as_ref().expect("labels").points[&1];
    assert_eq!(label.text.name.as_deref(), Some("Aptos"), "the typeface stays across a native edit");
    assert_eq!(label.text.size, Some(14.0), "the native size edit wins");
}
