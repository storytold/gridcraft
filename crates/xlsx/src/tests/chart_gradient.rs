//! Gradient fills (`a:gradFill`) in the classic chart part: native read/write, round trips, and
//! native-over-extension precedence.

use gridcraft_model::{
    Anchor, Chart, ChartFormat, ChartGradient, ChartGradientPath, ChartGradientStop, ChartKind, ChartSeriesFormat, ChartSurface, ChartTextFormat,
    LegendPos, Series, Workbook,
};

const EXT_URI: &str = "{CE01AC23-6FC7-453A-BE98-475249444346}";

fn stop(pos: u16, hex: [u8; 3], alpha: Option<u8>) -> ChartGradientStop {
    ChartGradientStop { pos, color: [hex[0], hex[1], hex[2], 255], alpha }
}

fn two_stop(from: [u8; 3], to: [u8; 3], angle: f32) -> ChartGradient {
    ChartGradient { stops: vec![stop(0, from, None), stop(1000, to, None)], angle: Some(angle), path: None }
}

fn chart() -> Chart {
    Chart {
        id: 1,
        kind: ChartKind::ColumnClustered,
        anchor: Anchor::default(),
        title: Some("Gradient".into()),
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

fn native_gradient(hexes: [&str; 2]) -> String {
    format!(
        r#"<c:spPr><a:gradFill><a:gsLst><a:gs pos="0"><a:srgbClr val="{}"/></a:gs><a:gs pos="100000"><a:srgbClr val="{}"/></a:gs></a:gsLst><a:lin ang="600000"/></a:gradFill></c:spPr>"#,
        hexes[0], hexes[1]
    )
}

#[test]
fn two_stop_gradient_round_trips_on_chart_and_plot_areas() {
    let mut ch = chart();
    let chart_gradient =
        ChartGradient { stops: vec![stop(0, [0xFF, 0x00, 0x00], None), stop(1000, [0x00, 0x00, 0xFF], None)], angle: Some(45.0), path: None };
    let plot_gradient = two_stop([0x00, 0xFF, 0x00], [0xFF, 0xFF, 0xFF], 135.0);
    ch.format.chart_area = ChartSurface { gradient: Some(chart_gradient.clone()), ..Default::default() };
    ch.format.plot_area = ChartSurface { gradient: Some(plot_gradient.clone()), ..Default::default() };

    let xml = write(&ch);
    assert!(
        xml.contains(
            r#"<a:gradFill><a:gsLst><a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs></a:gsLst><a:lin ang="2700000"/></a:gradFill>"#
        ),
        "{xml}"
    );
    assert!(xml.contains(r#"<a:gs pos="0"><a:srgbClr val="00FF00"/></a:gs>"#));
    assert!(xml.contains(r#"<a:lin ang="8100000"/>"#));
    assert!(!xml.contains(r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#));

    let back = read(&xml);
    assert_eq!(back.format.chart_area.gradient, chart_gradient.sanitized());
    assert_eq!(back.format.chart_area.solid_fill(), None);
    assert_eq!(back.format.chart_area.fill, None);
    assert_eq!(back.format.plot_area.gradient, plot_gradient.sanitized());
}

#[test]
fn three_stop_gradient_round_trips_on_series_and_text() {
    let mut ch = chart();
    let series_gradient = ChartGradient {
        stops: vec![stop(0, [0x11, 0x22, 0x33], Some(20)), stop(500, [0x44, 0x55, 0x66], None), stop(1000, [0x77, 0x88, 0x99], Some(100))],
        angle: Some(90.0),
        path: None,
    };
    let text_gradient = ChartGradient {
        stops: vec![stop(0, [0xAA, 0x00, 0x00], None), stop(250, [0x00, 0xBB, 0x00], Some(35)), stop(1000, [0x00, 0x00, 0xCC], None)],
        angle: None,
        path: Some(ChartGradientPath::Circle),
    };
    let legend_gradient = ChartGradient {
        stops: vec![stop(0, [0x01, 0x02, 0x03], None), stop(750, [0x04, 0x05, 0x06], None), stop(1000, [0x07, 0x08, 0x09], Some(60))],
        angle: None,
        path: Some(ChartGradientPath::Rect),
    };
    ch.format.series.insert(0, ChartSeriesFormat { gradient: Some(series_gradient.clone()), ..Default::default() });
    ch.format.text.insert("title".into(), ChartTextFormat { gradient: Some(text_gradient.clone()), ..Default::default() });
    ch.format.text.insert("legend".into(), ChartTextFormat { gradient: Some(legend_gradient.clone()), ..Default::default() });

    let xml = write(&ch);
    assert!(xml.contains(r#"<a:gs pos="0"><a:srgbClr val="112233"><a:alpha val="20000"/></a:srgbClr></a:gs>"#), "{xml}");
    assert!(xml.contains(r#"<a:alpha val="100000"/>"#));
    assert!(xml.contains(r#"<a:path path="circle"/>"#));
    assert!(xml.contains(r#"<a:path path="rect"/>"#));

    let back = read(&xml);
    assert_eq!(back.format.series[&0].gradient, series_gradient.sanitized());
    assert_eq!(back.format.text["title"].gradient, text_gradient.sanitized());
    assert_eq!(back.format.text["legend"].gradient, legend_gradient.sanitized());
}

#[test]
fn gradient_path_variants_round_trip() {
    for (path, token) in [(ChartGradientPath::Circle, "circle"), (ChartGradientPath::Rect, "rect"), (ChartGradientPath::Shape, "shape")] {
        let mut ch = chart();
        let gradient =
            ChartGradient { stops: vec![stop(0, [0x01, 0x02, 0x03], None), stop(1000, [0x04, 0x05, 0x06], None)], angle: None, path: Some(path) };
        ch.format.plot_area = ChartSurface { gradient: Some(gradient.clone()), ..Default::default() };
        let xml = write(&ch);
        assert!(xml.contains(&format!(r#"<a:path path="{token}"/>"#)), "{xml}");
        assert_eq!(read(&xml).format.plot_area.gradient, Some(gradient));
    }
}

#[test]
fn gradient_alpha_is_written_in_thousandths_and_omitted_when_opaque() {
    let mut ch = chart();
    ch.format.plot_area = ChartSurface {
        gradient: Some(ChartGradient {
            stops: vec![stop(0, [0x10, 0x20, 0x30], Some(20)), stop(1000, [0x40, 0x50, 0x60], Some(100))],
            angle: Some(0.0),
            path: None,
        }),
        ..Default::default()
    };
    let xml = write(&ch);
    assert!(xml.contains(r#"<a:gs pos="0"><a:srgbClr val="102030"><a:alpha val="20000"/></a:srgbClr></a:gs>"#), "{xml}");
    assert!(xml.contains(r#"<a:gs pos="100000"><a:srgbClr val="405060"><a:alpha val="100000"/></a:srgbClr></a:gs>"#), "{xml}");
    assert_eq!(read(&xml).format.plot_area.gradient.as_ref().unwrap().stops[0].alpha, Some(20));
}

#[test]
fn absent_gradient_keeps_solid_fill_and_writes_no_grad_fill() {
    let plain = write(&chart());
    assert!(!plain.contains("gradFill"));

    let mut ch = chart();
    ch.format.chart_area = ChartSurface { fill: Some([0x01, 0x02, 0x03, 0xFF]), ..Default::default() };
    ch.format.series.insert(0, ChartSeriesFormat { fill_color: Some([0x0A, 0x0B, 0x0C, 0xFF]), ..Default::default() });
    let xml = write(&ch);
    assert!(!xml.contains("gradFill"));
    assert!(xml.contains(r#"<a:solidFill><a:srgbClr val="010203">"#));
    assert!(xml.contains(r#"<a:solidFill><a:srgbClr val="0A0B0C">"#));

    let back = read(&xml);
    assert_eq!(back.format.chart_area.fill, Some([0x01, 0x02, 0x03, 0xFF]));
    assert_eq!(back.format.chart_area.gradient, None);
    assert_eq!(back.format.series[&0].fill_color, Some([0x0A, 0x0B, 0x0C, 0xFF]));
    assert_eq!(back.format.series[&0].gradient, None);
}

#[test]
fn native_gradient_overrides_the_extension_gradient() {
    let stored = ChartFormat {
        chart_area: ChartSurface { gradient: Some(two_stop([0xAA, 0xAA, 0xAA], [0xBB, 0xBB, 0xBB], 10.0)), ..Default::default() },
        series: [(0, ChartSeriesFormat { gradient: Some(two_stop([0xCC, 0xCC, 0xCC], [0xDD, 0xDD, 0xDD], 20.0)), ..Default::default() })]
            .into_iter()
            .collect(),
        ..Default::default()
    };
    let json = serde_json::to_string(&stored).unwrap();

    let native = native_chart(&native_gradient(["111111", "222222"]), &native_gradient(["333333", "444444"]), Some(&json));

    let chart = read(&native);
    assert_eq!(chart.format.chart_area.gradient.as_ref().unwrap().stops[0].color, [0x11, 0x11, 0x11, 255]);
    assert_eq!(chart.format.chart_area.gradient.as_ref().unwrap().angle, Some(10.0));
    assert_eq!(chart.format.series[&0].gradient.as_ref().unwrap().stops[1].color, [0x44, 0x44, 0x44, 255]);
    assert_eq!(chart.format.series[&0].gradient.as_ref().unwrap().angle, Some(10.0));

    // With no native fill, the stored extension gradient survives.
    let extension_only = native_chart("", "", Some(&json));
    let chart = read(&extension_only);
    assert_eq!(chart.format.chart_area.gradient, stored.chart_area.gradient.as_ref().and_then(|gradient| gradient.sanitized()));
    assert_eq!(chart.format.series[&0].gradient, stored.series[&0].gradient.as_ref().and_then(|gradient| gradient.sanitized()));
}

#[test]
fn the_title_gradient_is_written_inside_txpr_and_a_native_one_reads_back() {
    let mut ch = chart();
    ch.title = Some("T".into());
    let gradient = two_stop([0xAB, 0x00, 0x00], [0x00, 0x00, 0xCD], 90.0);
    ch.format.text.insert("title".into(), ChartTextFormat { gradient: Some(gradient.clone()), ..Default::default() });
    let xml = write(&ch);
    let title = xml.find("<c:title>").expect("title part");
    let txpr = xml[title..].find("<c:txPr>").map(|i| title + i).expect("title txPr");
    let end = xml[txpr..].find("</c:txPr>").map(|i| txpr + i).expect("title txPr end");
    assert!(xml[txpr..end].contains("<a:gradFill>"), "the gradient is in the title's text properties: {xml}");
    assert!(xml[txpr..end].contains(r#"<a:gs pos="0"><a:srgbClr val="AB0000"/></a:gs>"#), "{xml}");
    assert!(xml[txpr..end].contains(r#"<a:lin ang="5400000"/>"#), "{xml}");
    assert_eq!(read(&xml).format.text["title"].gradient, gradient.sanitized());

    // A native title whose txPr defRPr states a gradFill (as Excel writes it) reads into the model.
    let native = native_chart("", "", None).replace(
        "<c:plotArea>",
        concat!(
            "<c:title><c:tx><c:rich><a:p><a:r><a:t>T</a:t></a:r></a:p></c:rich></c:tx>",
            "<c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr>",
            r#"<a:gradFill><a:gsLst><a:gs pos="0"><a:srgbClr val="12AB34"/></a:gs><a:gs pos="100000"><a:srgbClr val="5678CD"><a:alpha val="50000"/></a:srgbClr></a:gs></a:gsLst><a:lin ang="2700000"/></a:gradFill>"#,
            "</a:defRPr></a:pPr><a:endParaRPr lang=\"en-US\"/></a:p></c:txPr></c:title><c:plotArea>"
        ),
    );
    let back = read(&native);
    assert_eq!(
        back.format.text["title"].gradient,
        Some(ChartGradient {
            stops: vec![stop(0, [0x12, 0xAB, 0x34], None), stop(1000, [0x56, 0x78, 0xCD], Some(50))],
            angle: Some(45.0),
            path: Some(ChartGradientPath::Linear),
        })
    );
}
