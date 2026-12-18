//! Pattern fills (`a:pattFill`) in the classic and chartex chart parts: native read/write, round
//! trips, and native-over-extension precedence.

use gridcraft_model::{
    Anchor, Chart, ChartDataLabels, ChartFormat, ChartGradient, ChartKind, ChartPattern, ChartSeriesFormat, ChartSurface, ChartTextFormat, LegendPos,
    Series, Workbook,
};

const EXT_URI: &str = "{CE01AC23-6FC7-453A-BE98-475249444346}";

fn pattern(preset: &str, foreground: [u8; 4], background: [u8; 4]) -> ChartPattern {
    ChartPattern { preset: preset.into(), foreground, background }
}

fn chart() -> Chart {
    Chart {
        id: 1,
        kind: ChartKind::ColumnClustered,
        anchor: Anchor::default(),
        title: Some("Pattern".into()),
        series: vec![Series { categories: Some("{1,2,3}".into()), values: "{1,2,3}".into(), ..Default::default() }],
        legend: LegendPos::Bottom,
        data_labels: false,
        data_table: None,
        gridlines: true,
        style: 2,
        x_title: None,
        y_title: None,
        source: None,
        by_rows: false,
        pivot: None,
        hole_size: 75,
        first_slice_angle: 0,
        format: ChartFormat::default(),
    }
}

fn write(ch: &Chart) -> String {
    crate::chart::write_chart(&Workbook::default(), 0, ch, "Book1")
}

fn read(xml: &str) -> Chart {
    crate::chart::read_chart(&crate::xml::parse(xml.as_bytes()).expect("chart XML")).expect("chart").0
}

/// A minimal bar chart with optional native fills on the chart area and its single series, plus
/// an optional format extension.
fn native_chart(root_sp: &str, ser_sp: &str, ext_json: Option<&str>) -> String {
    let ext = ext_json
        .map(|json| {
            format!(r#"<c:extLst><c:ext uri="{EXT_URI}"><gc:format xmlns:gc="urn:gridcraft:chart-format:1">{json}</gc:format></c:ext></c:extLst>"#)
        })
        .unwrap_or_default();
    format!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:layout/><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/><c:ser><c:idx val="0"/><c:order val="0"/>{ser_sp}</c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx></c:plotArea></c:chart>{root_sp}{ext}</c:chartSpace>"#
    )
}

fn native_pattern(preset: &str, fg: &str, bg: &str) -> String {
    format!(
        r#"<c:spPr><a:pattFill prst="{preset}"><a:fgClr><a:srgbClr val="{fg}"/></a:fgClr><a:bgClr><a:srgbClr val="{bg}"/></a:bgClr></a:pattFill></c:spPr>"#
    )
}

fn alpha(value: u8) -> u32 {
    (u32::from(value) * 100_000 + 127) / 255
}

#[test]
fn pattern_families_round_trip_on_surfaces() {
    for preset in ["pct5", "horz", "cross", "dkUpDiag", "horzBrick", "weave"] {
        let mut ch = chart();
        let fill = pattern(preset, [0x11, 0x22, 0x33, 0xFF], [0x44, 0x55, 0x66, 0xFF]);
        ch.format.plot_area = ChartSurface { pattern: Some(fill.clone()), ..Default::default() };

        let xml = write(&ch);
        assert!(xml.contains(&format!(r#"<a:pattFill prst="{preset}">"#)), "{xml}");
        assert!(!xml.contains("<a:solidFill><a:srgbClr val=\"112233\""), "the pattern replaces the solid fill: {xml}");
        assert!(!xml.contains("gradFill"));

        let back = read(&xml);
        assert_eq!(back.format.plot_area.pattern, Some(fill.clone()), "{preset}");
        assert_eq!(back.format.plot_area.solid_fill(), None, "{preset}");
        assert_eq!(back.format.plot_area.fill, None, "{preset}");
        assert_eq!(back.format.plot_area.gradient, None, "{preset}");
    }
}

#[test]
fn pattern_colours_and_alpha_round_trip() {
    let mut ch = chart();
    let fill = pattern("horzBrick", [0x11, 0x22, 0x33, 128], [0x44, 0x55, 0x66, 64]);
    ch.format.chart_area = ChartSurface { pattern: Some(fill.clone()), ..Default::default() };

    let xml = write(&ch);
    let expected = format!(
        r#"<a:pattFill prst="horzBrick"><a:fgClr><a:srgbClr val="112233"><a:alpha val="{}"/></a:srgbClr></a:fgClr><a:bgClr><a:srgbClr val="445566"><a:alpha val="{}"/></a:srgbClr></a:bgClr></a:pattFill>"#,
        alpha(128),
        alpha(64)
    );
    assert!(xml.contains(&expected), "{xml}");

    let back = read(&xml);
    let stored = back.format.chart_area.pattern.expect("pattern read back");
    assert_eq!(stored.preset, "horzBrick");
    assert_eq!(stored.foreground, [0x11, 0x22, 0x33, 128]);
    assert_eq!(stored.background, [0x44, 0x55, 0x66, 64]);
}

#[test]
fn pattern_round_trips_on_series_and_text() {
    let mut ch = chart();
    let series_fill = pattern("cross", [0x01, 0x02, 0x03, 0xFF], [0x04, 0x05, 0x06, 0xFF]);
    let title_fill = pattern("weave", [0x0A, 0x0B, 0x0C, 255], [0x0D, 0x0E, 0x0F, 255]);
    let legend_fill = pattern("pct5", [0x21, 0x22, 0x23, 200], [0x31, 0x32, 0x33, 255]);
    ch.format.series.insert(0, ChartSeriesFormat { pattern: Some(series_fill.clone()), ..Default::default() });
    ch.format.text.insert("title".into(), ChartTextFormat { pattern: Some(title_fill.clone()), ..Default::default() });
    ch.format.legend = ChartSurface { pattern: Some(legend_fill.clone()), ..Default::default() };

    let xml = write(&ch);
    assert!(xml.contains(r#"<a:pattFill prst="cross">"#), "{xml}");
    assert!(xml.contains(r#"<a:pattFill prst="weave">"#), "{xml}");
    assert!(xml.contains(r#"<a:pattFill prst="pct5">"#), "{xml}");

    let back = read(&xml);
    assert_eq!(back.format.series[&0].pattern, Some(series_fill));
    assert_eq!(back.format.text["title"].pattern, Some(title_fill));
    assert_eq!(back.format.legend.pattern, Some(legend_fill));
}

#[test]
fn pattern_round_trips_on_data_labels_and_their_text() {
    let mut ch = chart();
    ch.data_labels = true;
    let fill = pattern("smGrid", [0x51, 0x52, 0x53, 255], [0x61, 0x62, 0x63, 128]);
    let text_fill = pattern("plaid", [0x71, 0x72, 0x73, 255], [0x81, 0x82, 0x83, 255]);
    ch.format.data_label_options = Some(ChartDataLabels {
        fill: ChartSurface { pattern: Some(fill.clone()), ..Default::default() },
        text: ChartTextFormat { pattern: Some(text_fill.clone()), ..Default::default() },
        ..Default::default()
    });

    let xml = write(&ch);
    assert!(xml.contains(r#"<a:pattFill prst="smGrid">"#), "{xml}");
    assert!(xml.contains(r#"<a:pattFill prst="plaid">"#), "{xml}");

    let back = read(&xml);
    let options = back.format.data_label_options.expect("data label options survive");
    assert_eq!(options.fill.pattern, Some(fill));
    assert_eq!(options.text.pattern, Some(text_fill));
}

#[test]
fn an_unknown_preset_is_ignored() {
    let mut ch = chart();
    ch.format.plot_area = ChartSurface {
        fill: Some([0xAA, 0xBB, 0xCC, 0xFF]),
        pattern: Some(pattern("notAPreset", [0, 0, 0, 255], [255, 255, 255, 255])),
        ..Default::default()
    };
    let xml = write(&ch);
    assert!(!xml.contains("pattFill"), "{xml}");
    assert!(xml.contains(r#"<a:solidFill><a:srgbClr val="AABBCC""#), "the solid fill is the fallback: {xml}");
    let back = read(&xml);
    assert_eq!(back.format.plot_area.pattern, None);
    assert_eq!(back.format.plot_area.fill, Some([0xAA, 0xBB, 0xCC, 0xFF]));

    // A native pattern with an unknown preset reads as no fill at all.
    let native = native_chart(&native_pattern("notAPreset", "112233", "445566"), "", None);
    assert_eq!(read(&native).format.chart_area.pattern, None);
    assert_eq!(read(&native).format.chart_area.fill, None);
}

#[test]
fn native_pattern_overrides_the_extension_fill() {
    let stored = ChartFormat {
        chart_area: ChartSurface { gradient: Some(ChartGradient::two_stop([0xAA, 0xAA, 0xAA, 255], [0xBB, 0xBB, 0xBB, 255])), ..Default::default() },
        series: [(0, ChartSeriesFormat { pattern: Some(pattern("weave", [0xCC; 4], [0xDD; 4])), ..Default::default() })].into_iter().collect(),
        ..Default::default()
    };
    let json = serde_json::to_string(&stored).unwrap();

    let native = native_chart(&native_pattern("horzBrick", "111111", "222222"), &native_pattern("dkUpDiag", "333333", "444444"), Some(&json));
    let chart = read(&native);
    let area = chart.format.chart_area.pattern.as_ref().expect("native pattern wins the fill slot");
    assert_eq!(area.preset, "horzBrick");
    assert_eq!(area.foreground, [0x11, 0x11, 0x11, 255]);
    assert_eq!(chart.format.chart_area.gradient, None, "the extension gradient loses to the native pattern");
    assert_eq!(chart.format.chart_area.fill, None);
    let series = &chart.format.series[&0];
    assert_eq!(series.pattern.as_ref().map(|pattern| pattern.preset.as_str()), Some("dkUpDiag"));
    assert_eq!(series.gradient, None);

    // With no native fill, the stored extension fills survive.
    let extension_only = native_chart("", "", Some(&json));
    let chart = read(&extension_only);
    assert_eq!(chart.format.chart_area.gradient, stored.chart_area.gradient.as_ref().and_then(|gradient| gradient.sanitized()));
    assert_eq!(chart.format.chart_area.pattern, None);
    assert_eq!(chart.format.series[&0].pattern, stored.series[&0].pattern.clone());
}

#[test]
fn a_default_chart_writes_no_pattern() {
    let plain = write(&chart());
    assert!(!plain.contains("pattFill"), "{plain}");
}

/// A `schemeClr` in `a:pattFill` is a supported colour: it resolves against the workbook theme
/// instead of silently becoming the default colour.
#[test]
fn a_pattern_resolves_theme_colours() {
    let sp = r#"<c:spPr><a:pattFill prst="upDiag"><a:fgClr><a:schemeClr val="accent1"/></a:fgClr><a:bgClr><a:schemeClr val="bg1"/></a:bgClr></a:pattFill></c:spPr>"#;
    let back = read(&native_chart(sp, "", None));
    let pattern = back.format.chart_area.pattern.as_ref().expect("the native pattern is read");
    let accent = gridcraft_model::Color::Theme(4, 0).resolve(&Default::default()).expect("accent1");
    let background = gridcraft_model::Color::Theme(0, 0).resolve(&Default::default()).expect("bg1");
    assert_eq!(pattern.foreground, [accent[0], accent[1], accent[2], 255], "{pattern:?}");
    assert_eq!(pattern.background, [background[0], background[1], background[2], 255], "{pattern:?}");
}

#[test]
fn chartex_series_patterns_round_trip() {
    let mut ch = chart();
    ch.kind = ChartKind::Treemap;
    let fill = pattern("dkUpDiag", [0x21, 0x43, 0x65, 0xFF], [0x87, 0xA9, 0xCB, 0xFF]);
    ch.format.series.insert(0, ChartSeriesFormat { pattern: Some(fill.clone()), ..Default::default() });

    let xml = crate::chartex::write_chartex(&Workbook::default(), 0, &ch, &mut Vec::new());
    assert!(xml.contains(r#"<a:pattFill prst="dkUpDiag">"#), "{xml}");
    let round = crate::chartex::read_chartex(&crate::xml::parse(xml.as_bytes()).expect("chartex XML")).expect("chartex");
    assert_eq!(round.format.series.get(&0).and_then(|style| style.pattern.as_ref()), Some(&fill));
    assert_eq!(round.format.series.get(&0).and_then(|style| style.gradient.as_ref()), None);
}

/// A box-whisker series keeps its outline (`a:ln`) even when a custom fill is written.
#[test]
fn a_box_whisker_custom_fill_keeps_its_outline() {
    let mut ch = chart();
    ch.kind = ChartKind::BoxWhisker;
    ch.format.series.insert(0, ChartSeriesFormat { fill_color: Some([255, 0, 0, 255]), ..Default::default() });

    let xml = crate::chartex::write_chartex(&Workbook::default(), 0, &ch, &mut Vec::new());
    let ser = xml
        .split_once("<cx:series")
        .and_then(|(_, rest)| rest.split_once("</cx:series>"))
        .map(|(ser, _)| ser)
        .unwrap_or_else(|| panic!("missing series element: {xml}"));
    assert!(ser.contains("<a:ln"), "the series outline survives the custom fill: {xml}");
}
