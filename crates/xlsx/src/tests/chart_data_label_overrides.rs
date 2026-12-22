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

fn with_points(index: u32, label: ChartPointLabels) -> ChartDataLabels {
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
    assert_eq!(labels.points[&1].delete, None);
}

#[test]
fn a_hidden_only_group_still_reads_back_label_options() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/></c:ser><c:dLbls><c:delete val="1"/><c:dLbl><c:idx val="1"/><c:showSerName val="1"/></c:dLbl><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="1200"/></a:pPr><a:endParaRPr lang="en-US"/></a:p></c:txPr></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
    let back = read(xml);
    assert_eq!(back.format.text.get("data_labels").and_then(|text| text.size), Some(12.0), "the hidden group still supplies the label text style");
    let options = back.format.data_label_options.expect("the explicit point override is kept");
    assert_eq!(options.points.get(&1).and_then(|point| point.show_series_name), Some(true), "a hidden group's explicit point override is read");
    assert!(!options.show_series_name && !options.show_category_name, "the hidden group's disabled content flags are not stored");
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
            delete: Some(true),
            fill: ChartSurface { picture: Some(fill.clone()), ..Default::default() },
            text: ChartTextFormat { picture: Some(fill), ..Default::default() },
            ..Default::default()
        },
    ));
    let xml = written(&ch);
    assert!(xml.contains("<c:dLbl><c:idx val=\"2\"/><c:delete val=\"1\"/></c:dLbl>"), "{xml}");
    let back = read(&xml);
    let label = back.format.data_label_options.expect("data label options").points.remove(&2).expect("point 2 stays");
    assert_eq!(label.delete, Some(true), "the deleted point stays deleted");
    assert_eq!(label.fill.picture.as_ref().map(|p| p.data.to_vec()), Some(vec![1, 2, 3, 4]), "the fill picture survives");
    assert_eq!(label.text.picture.as_ref().map(|p| p.data.to_vec()), Some(vec![1, 2, 3, 4]), "the text picture survives");
}

#[test]
fn a_deleted_point_label_hides_only_that_label() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.data_label_options = Some(with_points(2, ChartPointLabels { delete: Some(true), ..Default::default() }));
    let xml = written(&ch);
    assert!(xml.contains("<c:dLbl><c:idx val=\"2\"/><c:delete val=\"1\"/></c:dLbl>"), "{xml}");
    // The chart-group flags stay on, so the other points keep their labels.
    assert!(xml.contains("<c:showVal val=\"1\"/>"), "{xml}");
    let back = read(&xml);
    let labels = back.format.data_label_options.expect("data label options");
    assert_eq!(labels.points[&2].delete, Some(true));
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
fn series_point_labels_stay_on_their_series_and_win_over_the_chart_group() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/><c:dLbls><c:dLbl><c:idx val="1"/><c:showVal val="0"/><c:dLblPos val="inEnd"/></c:dLbl></c:dLbls></c:ser><c:dLbls><c:dLbl><c:idx val="1"/><c:showVal val="1"/><c:dLblPos val="outEnd"/></c:dLbl><c:dLbl><c:idx val="2"/><c:showSerName val="1"/></c:dLbl><c:showVal val="1"/><c:showCatName val="0"/><c:showSerName val="0"/><c:showPercent val="0"/><c:showLegendKey val="0"/></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
    let back = read(xml);
    let labels = back.format.data_label_options.expect("data label options");
    assert_eq!(labels.points[&1].show_value, Some(true), "the chart-group point stays chart-wide");
    assert_eq!(labels.points[&1].position.as_deref(), Some("outsideEnd"));
    assert_eq!(labels.points[&2].show_series_name, Some(true), "a group-only point still reads");
    let local = &back.format.series[&0].label_points[&1];
    assert_eq!(local.show_value, Some(false), "the series block is more specific for its series");
    assert_eq!(local.position.as_deref(), Some("insideEnd"));
}

#[test]
fn a_series_local_label_deletion_is_not_promoted_chart_wide() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/></c:ser><c:ser><c:idx val="1"/><c:order val="1"/><c:dLbls><c:dLbl><c:idx val="0"/><c:delete val="1"/></c:dLbl></c:dLbls></c:ser><c:dLbls><c:showVal val="1"/></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
    let back = read(xml);
    assert!(
        back.format.data_label_options.as_ref().is_none_or(|options| !options.points.contains_key(&0)),
        "the series deletion must not become a chart-wide point override"
    );
    assert_eq!(back.format.series[&1].label_points[&0].delete, Some(true), "the deletion stays with series B");
    assert!(back.format.series.get(&0).is_none_or(|style| style.label_points.is_empty()), "series A keeps its label");

    let saved = crate::chart::write_chart(&Workbook::new(), 0, &back, "Book1");
    let root = crate::xml::parse(saved.as_bytes()).expect("chart XML");
    let group = root.path(&["chart", "plotArea", "barChart"]).expect("barChart");
    let group_points: Vec<_> =
        group.child("dLbls").and_then(|dl| dl.child("dLbl")).map_or(Vec::new(), |_| group.kids("dLbls").flat_map(|dl| dl.kids("dLbl")).collect());
    assert!(group_points.is_empty(), "no chart-wide delete is written: {saved}");
    let series: Vec<_> = group.kids("ser").collect();
    let deleted = series[1].path(&["dLbls", "dLbl", "delete"]).and_then(|d| d.attr("val"));
    assert_eq!(deleted, Some("1"), "series B keeps its native deletion: {saved}");
    assert!(series[0].child("dLbls").is_none(), "series A gets no deletion: {saved}");

    let back = read(&saved);
    assert_eq!(back.format.series[&1].label_points[&0].delete, Some(true));
    assert!(back.format.data_label_options.as_ref().is_none_or(|options| !options.points.contains_key(&0)));
}

const EXT_URI: &str = "{CE01AC23-6FC7-453A-BE98-475249444346}";

/// A classic chart part with native chart-group `c:dLbls` children and a GridCraft format extension.
fn native_data_labels(d_lbls: &str, ext_json: &str) -> String {
    format!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/></c:ser><c:dLbls>{d_lbls}</c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart><c:extLst><c:ext uri="{EXT_URI}"><gc:format xmlns:gc="urn:gridcraft:chart-format:1">{ext_json}</gc:format></c:ext></c:extLst></c:chartSpace>"#
    )
}

#[test]
fn an_explicitly_linked_point_number_format_clears_the_stored_override() {
    let xml = native_data_labels(
        r#"<c:dLbl><c:idx val="1"/><c:numFmt formatCode="General" sourceLinked="1"/><c:showVal val="1"/></c:dLbl><c:showVal val="1"/>"#,
        r#"{"data_label_options":{"points":{"1":{"number_format":"0.0%"}}}}"#,
    );
    let labels = read(&xml).format.data_label_options.expect("label options");
    assert_eq!(labels.points[&1].number_format, None, "sourceLinked=1 states the property and clears the stored override");
}

#[test]
fn an_explicit_empty_effect_list_clears_point_label_shadows() {
    let shadow = serde_json::json!({"color": [0, 0, 0, 255], "alpha": 50, "blur": 2.0, "distance": 2.0, "direction": 90.0});
    let ext = serde_json::json!({
        "data_label_options": {"points": {"1": {
            "fill": {"effects": {"outer_shadow": shadow.clone()}},
            "text": {"effects": {"inner_shadow": shadow}}
        }}}
    })
    .to_string();
    let xml = native_data_labels(
        r#"<c:dLbl><c:idx val="1"/><c:spPr><a:effectLst/></c:spPr><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr><a:effectLst/></a:defRPr></a:pPr></a:p></c:txPr><c:showVal val="1"/></c:dLbl><c:showVal val="1"/>"#,
        &ext,
    );
    let labels = read(&xml).format.data_label_options.expect("label options");
    let point = &labels.points[&1];
    assert!(point.fill.effects.is_default(), "an explicit empty fill effect list clears the stored shadow");
    assert!(point.text.effects.is_default(), "an explicit empty text effect list clears the stored shadow");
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
fn a_native_label_style_edit_replaces_the_stored_option_override() {
    // Stored role: 12 pt regular. Stored option: 18 pt bold red. Native XML was edited to
    // 24 pt non-bold blue: the native styling must win on render and on the next export.
    let ext = r#"{"text":{"data_labels":{"size":12.0,"bold":false}},"data_label_options":{"text":{"size":18.0,"bold":true,"color":[255,0,0,255]}}}"#;
    let xml = native_data_labels(
        r#"<c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="2400" b="0"><a:solidFill><a:srgbClr val="0000FF"/></a:solidFill></a:defRPr></a:p></a:p></c:txPr><c:showVal val="1"/>"#,
        ext,
    );
    let back = read(&xml);
    let style = back.format.data_label_style();
    assert_eq!(style.size, Some(24.0), "the native size wins over the stale 18 pt option");
    assert_eq!(style.bold, Some(false));
    assert_eq!(style.color, Some([0, 0, 255, 255]));
    assert_eq!(back.format.data_label_options.and_then(|options| options.text.size), None, "the masking option is cleared");

    // A property the native XML did not change keeps its stored slot.
    let unchanged = native_data_labels(
        r#"<c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="1800" b="1"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:defRPr></a:p></a:p></c:txPr><c:showVal val="1"/>"#,
        ext,
    );
    let back = read(&unchanged);
    assert_eq!(back.format.data_label_style().size, Some(18.0));
    assert_eq!(back.format.data_label_options.and_then(|options| options.text.size), Some(18.0));
    assert_eq!(back.format.text.get("data_labels").and_then(|role| role.size), Some(12.0), "the unchanged role keeps its slot");
}

#[test]
fn series_local_label_inherits_the_group_position_instead_of_copying_it() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/><c:dLbls><c:dLbl><c:idx val="1"/><c:showSerName val="1"/></c:dLbl></c:dLbls></c:ser><c:dLbls><c:dLbl><c:idx val="1"/><c:dLblPos val="outEnd"/></c:dLbl><c:showVal val="1"/></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
    let back = read(xml);
    let group = back.format.data_label_options.as_ref().expect("label options").points[&1].clone();
    assert_eq!(group.position.as_deref(), Some("outsideEnd"));
    let local = &back.format.series[&0].label_points[&1];
    assert_eq!(local.show_series_name, Some(true), "the series keeps its own flag");
    assert_eq!(local.position, None, "the inherited group position stays out of the local record");

    let saved = written(&back);
    let root = crate::xml::parse(saved.as_bytes()).expect("chart XML");
    let group = root.path(&["chart", "plotArea", "barChart"]).expect("barChart");
    let series = group.kids("ser").next().expect("series");
    assert!(series.path(&["dLbls", "dLbl", "dLblPos"]).is_none(), "the series does not pin the group position: {saved}");
    assert_eq!(series.path(&["dLbls", "dLbl", "showSerName"]).and_then(|e| e.attr("val")), Some("1"), "{saved}");
    let group_pos = group.path(&["dLbls", "dLbl", "dLblPos"]).and_then(|e| e.attr("val"));
    assert_eq!(group_pos, Some("outEnd"), "the chart-group point keeps its position: {saved}");
}

#[test]
fn out_of_range_native_label_text_does_not_clear_the_stored_option() {
    let ext = r#"{"text":{"data_labels":{"size":12.0}},"data_label_options":{"text":{"size":18.0,"name":"Arial"}}}"#;
    let long_name = "S".repeat(300);
    let xml = native_data_labels(
        &format!(
            r#"<c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="15000"><a:latin typeface="{long_name}"/></a:defRPr></a:p></a:p></c:txPr><c:showVal val="1"/>"#
        ),
        ext,
    );
    let back = read(&xml);
    assert_eq!(back.format.data_label_style().size, Some(18.0), "the supported stored size survives the oversized native size");
    assert_eq!(back.format.data_label_options.as_ref().and_then(|options| options.text.size), Some(18.0));
    assert_eq!(back.format.data_label_style().name.as_deref(), Some("Arial"), "the supported stored typeface survives the oversized native one");
    assert_eq!(back.format.data_label_options.as_ref().and_then(|options| options.text.name.clone()), Some("Arial".into()));

    // A supported native edit still overrides the stored option.
    let supported = native_data_labels(
        r#"<c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="2400"><a:latin typeface="Calibri"/></a:defRPr></a:p></a:p></c:txPr><c:showVal val="1"/>"#,
        ext,
    );
    let back = read(&supported);
    assert_eq!(back.format.data_label_style().size, Some(24.0));
    assert_eq!(back.format.data_label_style().name.as_deref(), Some("Calibri"));
    assert_eq!(back.format.data_label_options.and_then(|options| options.text.size), None, "the masking option is cleared");
}

#[test]
fn label_text_reconciles_from_the_visible_chart_group() {
    let tx = |size: &str| format!(r#"<c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="{size}"/></a:pPr></a:p></c:txPr>"#);
    let chart = |ext: &str| {
        format!(
            r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/></c:ser><c:dLbls><c:delete val="1"/>{}</c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart><c:lineChart><c:grouping val="standard"/><c:ser><c:idx val="1"/><c:order val="1"/></c:ser><c:dLbls><c:showVal val="1"/>{}</c:dLbls><c:axId val="1"/><c:axId val="2"/></c:lineChart></c:plotArea></c:chart>{ext}</c:chartSpace>"#,
            tx("1200"),
            tx("1800"),
        )
    };
    let ext = format!(
        r#"<c:extLst><c:ext uri="{EXT_URI}"><gc:format xmlns:gc="urn:gridcraft:chart-format:1">{{"text":{{"data_labels":{{"size":12.0}}}},"data_label_options":{{"text":{{"size":18.0}}}}}}</gc:format></c:ext></c:extLst>"#
    );
    let back = read(&chart(&ext));
    assert_eq!(back.format.data_label_style().size, Some(18.0), "the visible group's 18 pt matches the effective style");
    assert_eq!(
        back.format.data_label_options.as_ref().and_then(|options| options.text.size),
        Some(18.0),
        "the matching option is not cleared by the hidden group"
    );
    assert_eq!(back.format.text.get("data_labels").and_then(|role| role.size), Some(12.0), "the role keeps its own size");

    let native_only = read(&chart(""));
    assert_eq!(native_only.format.data_label_style().size, Some(18.0), "native text imports from the visible group");
}

#[test]
fn a_series_point_label_can_explicitly_keep_a_group_deleted_label() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/><c:dLbls><c:dLbl><c:idx val="0"/><c:delete val="0"/></c:dLbl></c:dLbls></c:ser><c:dLbls><c:dLbl><c:idx val="0"/><c:delete val="1"/></c:dLbl><c:showVal val="1"/></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
    let back = read(xml);
    let local = &back.format.series[&0].label_points[&0];
    assert_eq!(local.delete, Some(false), "explicit false is kept on the series-local record");
    assert_eq!(back.format.data_label_options.as_ref().expect("label options").points[&0].delete, Some(true), "the group still deletes point 0");

    let saved = written(&back);
    let root = crate::xml::parse(saved.as_bytes()).expect("chart XML");
    let group = root.path(&["chart", "plotArea", "barChart"]).expect("barChart");
    let series = group.kids("ser").next().expect("series");
    assert_eq!(series.path(&["dLbls", "dLbl", "delete"]).and_then(|e| e.attr("val")), Some("0"), "the local explicit keep is written: {saved}");
    assert_eq!(group.path(&["dLbls", "dLbl", "delete"]).and_then(|e| e.attr("val")), Some("1"), "the group deletion is written: {saved}");
    let round = read(&saved);
    assert_eq!(round.format.series[&0].label_points[&0].delete, Some(false));
}

#[test]
fn a_combo_group_point_label_stays_with_its_member_series() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/></c:ser><c:dLbls><c:showVal val="1"/></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart><c:lineChart><c:grouping val="standard"/><c:ser><c:idx val="1"/><c:order val="1"/></c:ser><c:dLbls><c:dLbl><c:idx val="0"/><c:delete val="1"/></c:dLbl><c:showVal val="1"/></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:lineChart></c:plotArea></c:chart></c:chartSpace>"#;
    let back = read(xml);
    assert_eq!(
        back.format.series.get(&1).and_then(|style| style.label_points.get(&0)).and_then(|label| label.delete),
        Some(true),
        "the line group's point deletion stays on its member series"
    );
    assert!(
        back.format.data_label_options.is_none_or(|options| !options.points.contains_key(&0)),
        "the group point deletion is not promoted to the chart-wide map"
    );
}

#[test]
fn a_point_only_override_does_not_reenable_a_disabled_master_switch() {
    let mut ch = chart();
    ch.data_labels = false;
    ch.format.data_label_options = Some(with_points(1, ChartPointLabels { show_value: Some(true), ..Default::default() }));
    let xml = written(&ch);
    let back = read(&xml);
    assert!(!back.data_labels, "retained point overrides must not turn a disabled master switch back on");
    assert_eq!(back.format.data_label_options.and_then(|o| o.points.get(&1).and_then(|p| p.show_value)), Some(true));
}

#[test]
fn an_absent_native_legend_keeps_the_stored_overlay_setting() {
    let mut ch = chart();
    ch.legend = gridcraft_model::LegendPos::None;
    ch.format.legend_overlay = true;
    let xml = written(&ch);
    assert!(!xml.contains("<c:legend>"), "a hidden legend is not written: {xml}");
    let back = read(&xml);
    assert!(back.format.legend_overlay, "the extension keeps the overlay placement for a later show");
}

#[test]
fn a_point_label_override_past_u16_limit_roundtrips() {
    let mut c = chart();
    c.data_labels = true;
    c.format.data_label_options = Some(with_points(100_000, ChartPointLabels { show_value: Some(true), ..Default::default() }));
    let xml = written(&c);
    assert!(xml.contains("val=\"100000\""), "large point index is written natively: {xml}");
    let back = read(&xml);
    assert!(back.format.data_label_options.unwrap().points.contains_key(&100_000));
}
