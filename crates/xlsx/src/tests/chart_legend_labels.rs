//! Legend boxes, axis display units and chart-group data-label options carried natively in
//! DrawingML, plus their XLSX round trips.

use gridcraft_model::{
    Anchor, Chart, ChartDataLabels, ChartEffects, ChartFormat, ChartKind, ChartShadow, ChartSurface, ChartTextFormat, LegendPos, Series, Workbook,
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

fn legend_xml(xml: &str) -> crate::xml::El {
    crate::xml::parse(xml.as_bytes()).expect("chart XML").path(&["chart", "legend"]).cloned().expect("legend")
}

#[test]
fn legend_fill_and_border_round_trip_through_native_sp_pr() {
    let mut ch = chart();
    ch.format.legend =
        ChartSurface { fill: Some([0x12, 0x34, 0x56, 0xFF]), border: Some([0x65, 0x43, 0x21, 0xFF]), border_width: Some(1.5), ..Default::default() };
    let xml = written(&ch);
    let legend = legend_xml(&xml);
    let sp = legend.child("spPr").expect("legend spPr");
    assert!(sp.child("solidFill").is_some(), "{xml}");
    assert!(sp.path(&["ln", "solidFill"]).is_some(), "{xml}");
    assert_eq!(sp.child("ln").and_then(|ln| ln.attr("w")), Some("19050"), "{xml}");

    assert_eq!(read(&xml).format.legend, ch.format.legend);

    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().charts.push(ch.clone());
    let bytes = crate::write_xlsx(&wb).unwrap();
    let (back, _) = crate::read_xlsx(&bytes).unwrap();
    assert_eq!(back.sheets[0].charts[0].format.legend, ch.format.legend);
}

#[test]
fn native_legend_surface_wins_over_the_stored_extension() {
    let stored = ChartFormat { legend: ChartSurface { fill: Some([0x01, 0x02, 0x03, 0xFF]), ..Default::default() }, ..Default::default() };
    let xml = format!(
        "<c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\">{}\
         <c:chart><c:legend><c:legendPos val=\"b\"/><c:spPr><a:solidFill><a:srgbClr val=\"AABBCC\"/></a:solidFill></c:spPr></c:legend>\
         <c:plotArea><c:barChart><c:barDir val=\"col\"/><c:grouping val=\"clustered\"/><c:ser><c:idx val=\"0\"/><c:order val=\"0\"/></c:ser><c:axId val=\"1\"/><c:axId val=\"2\"/></c:barChart></c:plotArea></c:chart></c:chartSpace>",
        crate::chart::format_extension(&stored, "c")
    );
    let back = read(&xml);
    assert_eq!(back.format.legend.fill, Some([0xAA, 0xBB, 0xCC, 0xFF]));
}

#[test]
fn display_units_map_built_in_names_to_divisors_and_back() {
    for (value, name) in [
        (100.0, "hundreds"),
        (1_000.0, "thousands"),
        (10_000.0, "tenThousands"),
        (100_000.0, "hundredThousands"),
        (1_000_000.0, "millions"),
        (10_000_000.0, "tenMillions"),
        (100_000_000.0, "hundredMillions"),
        (1_000_000_000.0, "billions"),
        (1_000_000_000_000.0, "trillions"),
    ] {
        let mut ch = chart();
        ch.format.y_axis.display_unit = Some(value);
        ch.format.y_axis.display_unit_label = true;
        let xml = written(&ch);
        assert!(xml.contains(&format!("<c:dispUnits><c:builtInUnit val=\"{name}\"/><c:dispUnitsLbl/></c:dispUnits>")), "{name}: {xml}");
        let back = read(&xml);
        assert_eq!(back.format.y_axis.display_unit, Some(value), "{name}");
        assert!(back.format.y_axis.display_unit_label, "{name}");
    }
}

#[test]
fn custom_display_units_are_written_as_custom_units() {
    let mut ch = chart();
    ch.format.y_axis.display_unit = Some(2_500.0);
    let xml = written(&ch);
    assert!(xml.contains("<c:dispUnits><c:custUnit val=\"2500\"/></c:dispUnits>"), "{xml}");
    assert!(!xml.contains("<c:dispUnitsLbl/>"), "{xml}");
    let back = read(&xml);
    assert_eq!(back.format.y_axis.display_unit, Some(2_500.0));
    assert!(!back.format.y_axis.display_unit_label);
}

#[test]
fn native_display_units_without_a_label_round_trip() {
    let ch = chart();
    let xml = written(&ch).replace("<c:valAx>", "<c:valAx><c:dispUnits><c:builtInUnit val=\"thousands\"/></c:dispUnits>");
    let back = read(&xml);
    assert_eq!(back.format.y_axis.display_unit, Some(1_000.0));
    assert!(!back.format.y_axis.display_unit_label);
}

#[test]
fn every_data_label_flag_separator_position_format_fill_and_text_round_trip() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.data_label_options = Some(ChartDataLabels {
        show_value: true,
        show_series_name: true,
        show_category_name: true,
        show_percentage: false,
        show_legend_key: true,
        separator: Some(" | ".into()),
        position: Some("outsideEnd".into()),
        number_format: Some("0.0%".into()),
        fill: ChartSurface {
            fill: Some([0x10, 0x20, 0x30, 0xFF]),
            border: Some([0x40, 0x50, 0x60, 0xFF]),
            border_width: Some(0.75),
            ..Default::default()
        },
        text: ChartTextFormat { size: Some(9.0), bold: Some(true), color: Some([0x70, 0x80, 0x90, 0xFF]), ..Default::default() },
        points: Default::default(),
    });
    let xml = written(&ch);
    for needle in [
        "<c:showLegendKey val=\"1\"/>",
        "<c:showVal val=\"1\"/>",
        "<c:showCatName val=\"1\"/>",
        "<c:showSerName val=\"1\"/>",
        "<c:showPercent val=\"0\"/>",
        "<c:dLblPos val=\"outEnd\"/>",
        "<c:numFmt formatCode=\"0.0%\" sourceLinked=\"0\"/>",
        "<c:separator> | </c:separator>",
        "<a:srgbClr val=\"102030\">",
        "<a:srgbClr val=\"405060\">",
        "sz=\"900\"",
    ] {
        assert!(xml.contains(needle), "missing {needle}: {xml}");
    }
    let back = read(&xml);
    assert_eq!(back.format.data_label_options, ch.format.data_label_options);
    assert!(back.data_labels);
}

#[test]
fn each_data_label_flag_round_trips_alone() {
    let flags: [fn(&mut ChartDataLabels); 4] = [
        |labels| labels.show_series_name = true,
        |labels| labels.show_category_name = true,
        |labels| labels.show_percentage = true,
        |labels| labels.show_legend_key = true,
    ];
    for set in flags {
        let mut ch = chart();
        ch.data_labels = true;
        let mut labels = ChartDataLabels { show_value: false, ..Default::default() };
        set(&mut labels);
        ch.format.data_label_options = Some(labels.clone());
        let back = read(&written(&ch));
        assert_eq!(back.format.data_label_options, Some(labels));
    }
}

#[test]
fn native_data_labels_are_read_with_their_formatting() {
    let xml = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/></c:ser><c:dLbls><c:numFmt formatCode="0.00" sourceLinked="0"/><c:spPr><a:solidFill><a:srgbClr val="112233"/></a:solidFill></c:spPr><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="900" b="1"><a:solidFill><a:srgbClr val="445566"/></a:solidFill></a:defRPr></a:p></a:p></c:txPr><c:dLblPos val="ctr"/><c:showLegendKey val="1"/><c:showVal val="1"/><c:showCatName val="1"/><c:showSerName val="0"/><c:showPercent val="0"/><c:showBubbleSize val="0"/><c:separator> / </c:separator></c:dLbls><c:axId val="1"/><c:axId val="2"/></c:barChart><c:valAx><c:axId val="2"/><c:axPos val="l"/><c:dispUnits><c:builtInUnit val="millions"/><c:dispUnitsLbl/></c:dispUnits></c:valAx></c:plotArea></c:chart></c:chartSpace>"#;
    let back = read(xml);
    assert!(back.data_labels);
    assert_eq!(back.format.y_axis.display_unit, Some(1_000_000.0));
    assert!(back.format.y_axis.display_unit_label);
    let labels = back.format.data_label_options.expect("data label options");
    assert!(labels.show_value && labels.show_category_name && labels.show_legend_key);
    assert!(!labels.show_series_name && !labels.show_percentage);
    assert_eq!(labels.separator.as_deref(), Some(" / "));
    assert_eq!(labels.position.as_deref(), Some("center"));
    assert_eq!(labels.number_format.as_deref(), Some("0.00"));
    assert_eq!(labels.fill.fill, Some([0x11, 0x22, 0x33, 0xFF]));
    // Native `dLbls` text properties belong to the chart-wide `data_labels` role, not to the
    // label options: a later Home ▸ Font edit to the role must still render after a reopen.
    assert_eq!(labels.text, ChartTextFormat::default());
    let role = back.format.text.get("data_labels").expect("data label role");
    assert_eq!(role.size, Some(9.0));
    assert_eq!(role.bold, Some(true));
    assert_eq!(role.color, Some([0x44, 0x55, 0x66, 0xFF]));
}

#[test]
fn label_options_are_ignored_when_the_master_switch_is_off() {
    let mut ch = chart();
    ch.data_labels = false;
    ch.format.data_label_options = Some(ChartDataLabels {
        show_series_name: true,
        separator: Some(" | ".into()),
        position: Some("outsideEnd".into()),
        number_format: Some("0.0".into()),
        fill: ChartSurface { fill: Some([1, 2, 3, 255]), ..Default::default() },
        ..Default::default()
    });
    let xml = written(&ch);
    assert!(xml.contains("<c:showVal val=\"0\"/>"), "{xml}");
    assert!(!xml.contains("<c:showSerName val=\"1\"/>"), "{xml}");
    assert!(!xml.contains("<c:dLblPos"), "{xml}");
    assert!(!xml.contains("<c:numFmt formatCode=\"0.0\""), "{xml}");
    assert!(!xml.contains("<c:separator>"), "{xml}");
    assert!(!read(&xml).data_labels);
}

#[test]
fn default_charts_write_no_new_elements() {
    for labels in [false, true] {
        let mut ch = chart();
        ch.data_labels = labels;
        let xml = written(&ch);
        let legend = legend_xml(&xml);
        assert!(legend.child("spPr").is_none(), "legend spPr: {xml}");
        assert!(!xml.contains("dispUnits"), "display units: {xml}");
        let expected = format!(
            "<c:dLbls><c:showLegendKey val=\"0\"/><c:showVal val=\"{}\"/><c:showCatName val=\"0\"/><c:showSerName val=\"0\"/><c:showPercent val=\"0\"/><c:showBubbleSize val=\"0\"/></c:dLbls>",
            u8::from(labels)
        );
        assert!(xml.contains(&expected), "default labels for {labels}: {xml}");
        let back = read(&xml);
        assert_eq!(back.format.data_label_options, None, "read back for {labels}");
        assert_eq!(back.data_labels, labels);
    }
}

#[test]
fn role_and_option_label_text_merge_on_export() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.text.insert("data_labels".into(), ChartTextFormat { bold: Some(true), ..Default::default() });
    ch.format.data_label_options = Some(ChartDataLabels { text: ChartTextFormat { size: Some(12.0), ..Default::default() }, ..Default::default() });
    let xml = written(&ch);
    assert!(xml.contains("b=\"1\""), "the role's bold reaches Excel: {xml}");
    assert!(xml.contains("sz=\"1200\""), "the option's size reaches Excel: {xml}");

    // An explicit option value overrides the role, including turning bold off.
    ch.format.data_label_options = Some(ChartDataLabels { text: ChartTextFormat { bold: Some(false), ..Default::default() }, ..Default::default() });
    let xml = written(&ch);
    assert!(xml.contains("b=\"0\""), "an explicit option bold=false wins: {xml}");
}

#[test]
fn a_role_and_option_merge_does_not_copy_option_text_into_the_role() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.text.insert("data_labels".into(), ChartTextFormat { bold: Some(true), ..Default::default() });
    ch.format.data_label_options = Some(ChartDataLabels { text: ChartTextFormat { size: Some(12.0), ..Default::default() }, ..Default::default() });
    let xml = written(&ch);
    assert!(xml.contains("b=\"1\""), "the role's bold reaches Excel: {xml}");
    assert!(xml.contains("sz=\"1200\""), "the option's size reaches Excel: {xml}");
    let back = read(&xml);
    let role = back.format.text.get("data_labels").expect("the role stays");
    assert_eq!(role.bold, Some(true), "the role keeps its own bold");
    assert_eq!(role.size, None, "the option's size stays in the options, not copied into the role");
    assert_eq!(back.format.data_label_options.and_then(|options| options.text.size), Some(12.0));
}

#[test]
fn source_linked_controls_whether_a_native_label_format_is_kept() {
    let xml = |num_fmt: &str| {
        format!(
            r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/></c:ser><c:dLbls>{num_fmt}<c:showVal val="1"/></c:dLbls></c:barChart></c:plotArea></c:chart></c:chartSpace>"#
        )
    };
    let options = |xml: &str| read(xml).format.data_label_options.unwrap_or_default();
    assert_eq!(options(&xml(r#"<c:numFmt formatCode="0.00" sourceLinked="false"/>"#)).number_format.as_deref(), Some("0.00"));
    assert_eq!(options(&xml(r#"<c:numFmt formatCode="0.00" sourceLinked="0"/>"#)).number_format.as_deref(), Some("0.00"));
    assert_eq!(
        options(&xml(r#"<c:numFmt formatCode="0.00" sourceLinked="1"/>"#)).number_format,
        None,
        "a linked format keeps the extension override (none here)"
    );
    assert_eq!(options(&xml(r#"<c:numFmt formatCode="0.00"/>"#)).number_format, None, "sourceLinked defaults to true");
}

#[test]
fn an_empty_native_effect_list_clears_a_stored_label_shadow() {
    let stored = ChartFormat {
        data_label_options: Some(ChartDataLabels {
            text: ChartTextFormat {
                effects: ChartEffects { outer_shadow: Some(ChartShadow::default()), ..Default::default() },
                ..Default::default()
            },
            ..Default::default()
        }),
        ..Default::default()
    };
    let json = serde_json::to_string(&stored).unwrap();
    let xml = format!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:ser><c:idx val="0"/><c:order val="0"/></c:ser><c:dLbls><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr><a:effectLst/></a:defRPr></a:p></a:p></c:txPr><c:showVal val="1"/></c:dLbls></c:barChart></c:plotArea></c:chart><c:extLst><c:ext uri="{{CE01AC23-6FC7-453A-BE98-475249444346}}"><gc:format xmlns:gc="urn:gridcraft:chart-format:1">{json}</gc:format></c:ext></c:extLst></c:chartSpace>"#
    );
    let back = read(&xml);
    let effects = back.format.data_label_options.as_ref().map(|options| &options.text.effects).cloned().unwrap_or_default();
    assert!(effects.is_default(), "an explicit empty effect list clears the stored shadow");
}
