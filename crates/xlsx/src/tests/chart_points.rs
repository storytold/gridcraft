//! Per-point chart formatting (`c:dPt`): native read/write, round trips, and the format
//! extension's fallback when the native XML does not state a property.

use std::collections::BTreeMap;

use gridcraft_model::{
    Anchor, Chart, ChartFormat, ChartGradient, ChartKind, ChartPattern, ChartPointFormat, ChartSeriesFormat, LegendPos, Series, Workbook,
};

const EXT_URI: &str = "{CE01AC23-6FC7-453A-BE98-475249444346}";

fn chart(kind: ChartKind) -> Chart {
    Chart {
        id: 1,
        kind,
        anchor: Anchor::default(),
        title: None,
        series: vec![Series {
            name: Some("Data!$B$1".into()),
            categories: Some("{1,2,3,4}".into()),
            values: "{1,2,3,4}".into(),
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

fn write(ch: &Chart) -> String {
    crate::chart::write_chart(&Workbook::default(), 0, ch, "Book1")
}

fn read(xml: &str) -> Chart {
    crate::chart::read_chart(&crate::xml::parse(xml.as_bytes()).expect("chart XML")).expect("chart").0
}

/// A minimal bar chart whose single series is `ser_body`, with an optional format extension.
fn native_chart(ser_body: &str, ext_json: Option<&str>) -> String {
    let ext = ext_json
        .map(|json| {
            format!(r#"<c:extLst><c:ext uri="{EXT_URI}"><gc:format xmlns:gc="urn:gridcraft:chart-format:1">{json}</gc:format></c:ext></c:extLst>"#)
        })
        .unwrap_or_default();
    format!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:plotArea><c:layout/><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/><c:ser><c:idx val="0"/><c:order val="0"/>{ser_body}</c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx></c:plotArea></c:chart>{ext}</c:chartSpace>"#
    )
}

fn dpt(idx: u32, body: &str) -> String {
    format!("<c:dPt><c:idx val=\"{idx}\"/>{body}</c:dPt>")
}

fn rgba(hex: &str) -> String {
    format!(r#"<a:solidFill><a:srgbClr val="{hex}"/></a:solidFill>"#)
}

fn fill_style(hex: &str) -> String {
    format!("<c:spPr>{}</c:spPr>", rgba(hex))
}

/// A native fill written for a gridcraft override must not become the series' own colour: the
/// extension records the base so clearing the override restores it.
#[test]
fn a_classic_fill_override_keeps_the_series_base_colour() {
    let mut ch = chart(ChartKind::ColumnClustered);
    let red = [0xC8, 0x00, 0x00, 0xFF];
    ch.format.series.insert(0, ChartSeriesFormat { fill_color: Some(red), ..Default::default() });
    let xml = write(&ch);
    assert!(xml.contains("C80000"), "the override is written natively: {xml}");

    let back = read(&xml);
    let style = &back.format.series[&0];
    assert_eq!(style.fill_color, Some(red));
    assert!(style.base_fill_color.is_some(), "the base is recorded beside the override");
    assert_ne!(back.series[0].color, Some(gridcraft_model::Color::rgb(red[0], red[1], red[2])), "the native fill is not the base");

    let mut cleared = back;
    cleared.format.series.get_mut(&0).unwrap().fill_color = None;
    let cleared_xml = write(&cleared);
    assert!(!cleared_xml.contains("C80000"), "clearing the override removes the red fill: {cleared_xml}");
}

/// A colour chosen after the override was recorded must survive the next reopen, and a record
/// with no override left must not be written.
#[test]
fn a_stale_base_colour_record_is_refreshed_and_dropped() {
    let mut ch = chart(ChartKind::ColumnClustered);
    let red = [0xC8, 0x00, 0x00, 0xFF];
    let blue = gridcraft_model::Color::rgb(0x1F, 0x77, 0xB4);
    ch.series[0].color = Some(blue);
    ch.format.series.insert(
        0,
        ChartSeriesFormat { fill_color: Some(red), base_fill_color: Some(gridcraft_model::Color::Auto), ..Default::default() },
    );

    let back = read(&write(&ch));
    assert_eq!(back.series[0].color, Some(blue), "the colour chosen after the override is not lost");
    assert_eq!(back.format.series[&0].fill_color, Some(red), "the override itself survives");

    let mut cleared = back;
    cleared.format.series.get_mut(&0).unwrap().fill_color = None;
    let cleared_back = read(&write(&cleared));
    assert!(
        cleared_back.format.series.get(&0).and_then(|series| series.base_fill_color).is_none(),
        "no override left, so no base record: a later native fill is not mistaken for one"
    );
}
#[test]
fn point_fill_line_width_and_marker_round_trip() {
    let mut ch = chart(ChartKind::LineMarkers);
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            points: BTreeMap::from([(
                1,
                ChartPointFormat {
                    fill_color: Some([0xC0, 0x00, 0x00, 0xFF]),
                    gradient: None,
                    pattern: None,
                    line_color: Some([0x00, 0x80, 0x00, 0xFF]),
                    line_width: Some(2.0),
                    marker: Some("diamond".into()),
                    marker_size: Some(9.0),
                },
            )]),
            ..Default::default()
        },
    );

    let xml = write(&ch);
    assert!(
        xml.contains(
            r#"<c:dPt><c:idx val="1"/><c:marker><c:symbol val="diamond"/><c:size val="9"/></c:marker><c:spPr><a:solidFill><a:srgbClr val="C00000"><a:alpha val="100000"/></a:srgbClr></a:solidFill><a:ln w="25400"><a:solidFill><a:srgbClr val="008000"><a:alpha val="100000"/></a:srgbClr></a:solidFill></a:ln></c:spPr></c:dPt>"#
        ),
        "unexpected dPt XML: {xml}"
    );

    let back = read(&xml);
    let point = back.format.series.get(&0).expect("series format").point(1).expect("point 1");
    assert_eq!(
        *point,
        ChartPointFormat {
            fill_color: Some([0xC0, 0x00, 0x00, 0xFF]),
            gradient: None,
            pattern: None,
            line_color: Some([0x00, 0x80, 0x00, 0xFF]),
            line_width: Some(2.0),
            marker: Some("diamond".into()),
            marker_size: Some(9.0),
        }
    );
}

#[test]
fn multiple_points_are_written_in_ascending_index_order_and_round_trip() {
    let mut ch = chart(ChartKind::ColumnClustered);
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            points: BTreeMap::from([
                (0, ChartPointFormat { fill_color: Some([0x11, 0x22, 0x33, 0xFF]), ..Default::default() }),
                (
                    2,
                    ChartPointFormat {
                        fill_color: Some([0x44, 0x55, 0x66, 0xFF]),
                        marker: Some("square".into()),
                        marker_size: Some(7.0),
                        ..Default::default()
                    },
                ),
            ]),
            ..Default::default()
        },
    );

    let xml = write(&ch);
    let first = xml.find(r#"<c:dPt><c:idx val="0"/>"#).expect("point 0");
    let second = xml.find(r#"<c:dPt><c:idx val="2"/>"#).expect("point 2");
    assert!(first < second, "dPt entries are not ascending: {xml}");

    let back = read(&xml);
    let points = &back.format.series.get(&0).expect("series format").points;
    assert_eq!(points.len(), 2);
    assert_eq!(points.get(&0).and_then(|p| p.fill_color), Some([0x11, 0x22, 0x33, 0xFF]));
    assert_eq!(points.get(&2).and_then(|p| p.fill_color), Some([0x44, 0x55, 0x66, 0xFF]));
    assert_eq!(points.get(&2).and_then(|p| p.marker.as_deref()), Some("square"));
    assert_eq!(points.get(&2).and_then(|p| p.marker_size), Some(7.0));
}

#[test]
fn an_empty_point_map_writes_no_dpt() {
    let plain = chart(ChartKind::ColumnClustered);
    assert!(!write(&plain).contains("<c:dPt>"));

    let mut styled = chart(ChartKind::ColumnClustered);
    styled.format.series.insert(0, ChartSeriesFormat { fill_color: Some([0x12, 0x34, 0x56, 0xFF]), ..Default::default() });
    assert!(!write(&styled).contains("<c:dPt>"), "an empty point map must not emit c:dPt");
}

#[test]
fn out_of_range_and_duplicate_indices_are_tolerated() {
    let ser = format!(
        "{}{}{}<c:val><c:numLit><c:ptCount val=\"3\"/></c:numLit></c:val>",
        dpt(1, &fill_style("111111")),
        dpt(1, &fill_style("222222")),
        dpt(3, &fill_style("333333")),
    );
    let chart = read(&native_chart(&ser, None));
    let points = &chart.format.series.get(&0).expect("series format").points;
    assert_eq!(points.len(), 1, "only the first in-range entry for index 1 is kept");
    assert_eq!(points.get(&1).and_then(|p| p.fill_color), Some([0x11, 0x11, 0x11, 0xFF]));
    assert!(!points.contains_key(&3), "a point past the series' data is ignored");

    // Without a cache the data length is unknown; an index past u16::MAX cannot be addressed at
    // all, so the entry is dropped instead of being clamped onto another point.
    let ser = format!("{}{}", dpt(70_000, &fill_style("ABCDEF")), "<c:val><c:numLit/></c:val>");
    let chart = read(&native_chart(&ser, None));
    assert!(
        chart.format.series.get(&0).is_none_or(|series| series.points.is_empty()),
        "an unrepresentable index leaves no point override behind"
    );
}

#[test]
fn native_dpt_wins_over_the_extension_per_property() {
    let ser = format!(
        "{}{}",
        dpt(
            1,
            r#"<c:spPr><a:solidFill><a:srgbClr val="00FF00"/></a:solidFill><a:ln w="25400"><a:solidFill><a:srgbClr val="0000FF"/></a:solidFill></a:ln></c:spPr>"#
        ),
        "<c:val><c:numLit><c:ptCount val=\"4\"/></c:numLit></c:val>",
    );
    let ext = r#"{"series":{"0":{"line_width":1.5,"line_color":[255,0,0,255],"points":{"1":{"fill_color":[255,0,0,255],"line_color":[255,0,0,255],"line_width":1.5,"marker":"circle","marker_size":6}}}}}"#;
    let chart = read(&native_chart(&ser, Some(ext)));
    let point = chart.format.series.get(&0).expect("series format").point(1).expect("merges native point");
    assert_eq!(point.fill_color, Some([0x00, 0xFF, 0x00, 0xFF]), "the native fill wins");
    assert_eq!(point.line_color, Some([0x00, 0x00, 0xFF, 0xFF]), "the native line colour wins");
    assert_eq!(point.line_width, Some(2.0), "the native width wins");
    assert_eq!(point.marker.as_deref(), Some("circle"), "the extension supplies the absent marker");
    assert_eq!(point.marker_size, Some(6.0), "the extension supplies the absent size");
}

#[test]
fn point_gradient_round_trips() {
    let mut gradient = ChartGradient::two_stop([0x10, 0x20, 0x30, 0xFF], [0x40, 0x50, 0x60, 0xFF]);
    gradient.angle = Some(45.0);
    let mut ch = chart(ChartKind::ColumnClustered);
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            points: BTreeMap::from([(1, ChartPointFormat { gradient: Some(gradient.clone()), ..Default::default() })]),
            ..Default::default()
        },
    );

    let xml = write(&ch);
    let start = xml.find(r#"<c:dPt><c:idx val="1"/>"#).expect("gradient-only point is written");
    let end = start + xml[start..].find("</c:dPt>").expect("dPt closes");
    let fragment = &xml[start..end];
    assert!(fragment.contains("<c:spPr><a:gradFill><a:gsLst>"), "unexpected point XML: {fragment}");
    assert!(fragment.contains(r#"<a:lin ang="2700000"/>"#), "unexpected point XML: {fragment}");
    assert!(!fragment.contains("<a:solidFill>"), "a gradient replaces the solid fill: {fragment}");

    let back = read(&xml);
    let point = back.format.series.get(&0).expect("series format").point(1).expect("point 1");
    assert_eq!(point.gradient, gradient.sanitized(), "the gradient round-trips");
    assert_eq!(point.fill_color, None);
}

#[test]
fn a_point_gradient_replaces_its_solid_fill() {
    let mut gradient = ChartGradient::two_stop([0x00, 0x11, 0x22, 0xFF], [0x33, 0x44, 0x55, 0xFF]);
    gradient.angle = Some(0.0);
    let mut ch = chart(ChartKind::ColumnClustered);
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            points: BTreeMap::from([(
                1,
                ChartPointFormat { fill_color: Some([0xAA, 0xBB, 0xCC, 0xFF]), gradient: Some(gradient.clone()), ..Default::default() },
            )]),
            ..Default::default()
        },
    );

    let xml = write(&ch);
    let start = xml.find(r#"<c:dPt><c:idx val="1"/>"#).expect("point is written");
    let end = start + xml[start..].find("</c:dPt>").expect("dPt closes");
    let fragment = &xml[start..end];
    assert!(fragment.contains("<a:gradFill>"), "the gradient is the fill: {fragment}");
    assert!(!fragment.contains("<a:solidFill>"), "the solid fill is omitted: {fragment}");
    assert!(!fragment.contains("AABBCC"), "the solid fill colour is not written: {fragment}");

    let back = read(&xml);
    let point = back.format.series.get(&0).expect("series format").point(1).expect("point 1");
    assert_eq!(point.gradient, gradient.sanitized());
    assert_eq!(point.fill_color, None, "only the gradient fill survives a round trip");
}

fn diag_cross_pattern() -> ChartPattern {
    ChartPattern { preset: "diagCross".into(), foreground: [10, 20, 30, 255], background: [200, 210, 220, 128] }
}

#[test]
fn point_pattern_round_trips() {
    let pattern = diag_cross_pattern();
    let mut ch = chart(ChartKind::ColumnClustered);
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            points: BTreeMap::from([(1, ChartPointFormat { pattern: Some(pattern.clone()), ..Default::default() })]),
            ..Default::default()
        },
    );

    let xml = write(&ch);
    let start = xml.find(r#"<c:dPt><c:idx val="1"/>"#).expect("pattern-only point is written");
    let end = start + xml[start..].find("</c:dPt>").expect("dPt closes");
    let fragment = &xml[start..end];
    assert!(fragment.contains("<c:spPr><a:pattFill prst=\"diagCross\">"), "unexpected point XML: {fragment}");
    assert!(fragment.contains(r#"<a:fgClr><a:srgbClr val="0A141E">"#), "foreground: {fragment}");
    assert!(fragment.contains(r#"<a:bgClr><a:srgbClr val="C8D2DC"><a:alpha val="50196"/>"#), "background: {fragment}");
    assert!(!fragment.contains("<a:solidFill>"), "the pattern is the fill: {fragment}");
    assert!(!fragment.contains("<a:gradFill>"), "the pattern is the fill: {fragment}");

    let back = read(&xml);
    let point = back.format.series.get(&0).expect("series format").point(1).expect("point 1");
    assert_eq!(point.pattern, Some(pattern.sanitized().expect("known preset")));
    assert_eq!(point.fill_color, None);
    assert_eq!(point.gradient, None);
}

#[test]
fn a_point_pattern_wins_over_a_gradient_and_solid_fill() {
    let pattern = diag_cross_pattern();
    let gradient = ChartGradient::two_stop([0x11, 0x22, 0x33, 0xFF], [0x44, 0x55, 0x66, 0xFF]);
    let mut ch = chart(ChartKind::ColumnClustered);
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            points: BTreeMap::from([(
                1,
                ChartPointFormat {
                    fill_color: Some([0xAA, 0xBB, 0xCC, 0xFF]),
                    gradient: Some(gradient),
                    pattern: Some(pattern.clone()),
                    ..Default::default()
                },
            )]),
            ..Default::default()
        },
    );

    let xml = write(&ch);
    let start = xml.find(r#"<c:dPt><c:idx val="1"/>"#).expect("point is written");
    let end = start + xml[start..].find("</c:dPt>").expect("dPt closes");
    let fragment = &xml[start..end];
    assert!(fragment.contains(r#"<a:pattFill prst="diagCross">"#), "the pattern is the fill: {fragment}");
    assert!(!fragment.contains("<a:gradFill>"), "the gradient is suppressed: {fragment}");
    assert!(!fragment.contains("AABBCC"), "the solid fill colour is not written: {fragment}");

    let back = read(&xml);
    let point = back.format.series.get(&0).expect("series format").point(1).expect("point 1");
    assert_eq!(point.pattern, Some(pattern.sanitized().expect("known preset")));
    assert_eq!(point.gradient, None, "only the pattern fill survives a round trip");
    assert_eq!(point.fill_color, None, "only the pattern fill survives a round trip");
}

#[test]
fn an_unrenderable_point_pattern_falls_back_to_the_fill_it_cannot_replace() {
    let unknown = ChartPattern { preset: "notAPreset".into(), ..Default::default() };
    let gradient = ChartGradient::two_stop([0x11, 0x22, 0x33, 0xFF], [0x44, 0x55, 0x66, 0xFF]);
    let mut ch = chart(ChartKind::ColumnClustered);
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            points: BTreeMap::from([(
                1,
                ChartPointFormat { fill_color: Some([0xAA, 0xBB, 0xCC, 0xFF]), pattern: Some(unknown.clone()), ..Default::default() },
            )]),
            ..Default::default()
        },
    );
    let xml = write(&ch);
    let start = xml.find(r#"<c:dPt><c:idx val="1"/>"#).expect("point is written");
    let end = start + xml[start..].find("</c:dPt>").expect("dPt closes");
    let fragment = &xml[start..end];
    assert!(!fragment.contains("<a:pattFill"), "an unknown preset is not written: {fragment}");
    assert!(fragment.contains("AABBCC"), "the solid fill still applies: {fragment}");

    let mut ch = chart(ChartKind::ColumnClustered);
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            points: BTreeMap::from([(
                1,
                ChartPointFormat { gradient: Some(gradient.clone()), pattern: Some(unknown.clone()), ..Default::default() },
            )]),
            ..Default::default()
        },
    );
    let xml = write(&ch);
    let start = xml.find(r#"<c:dPt><c:idx val="1"/>"#).expect("point is written");
    let end = start + xml[start..].find("</c:dPt>").expect("dPt closes");
    let fragment = &xml[start..end];
    assert!(!fragment.contains("<a:pattFill"), "an unknown preset is not written: {fragment}");
    assert!(fragment.contains("<a:gradFill>"), "the gradient still applies: {fragment}");
}

#[test]
fn a_native_point_gradient_wins_over_the_extension() {
    let mut native = ChartGradient::two_stop([0x00, 0xFF, 0x00, 0xFF], [0x00, 0x00, 0xFF, 0xFF]);
    native.angle = Some(0.0);
    let stored = ChartGradient::two_stop([0xFF, 0x00, 0x00, 0xFF], [0xFF, 0xFF, 0x00, 0xFF]);
    let gradient_xml = |gradient: &ChartGradient| {
        let angle = gradient.angle.unwrap_or(0.0);
        let stops: String = gradient
            .stops
            .iter()
            .map(|stop| {
                format!(
                    r#"<a:gs pos="{}"><a:srgbClr val="{:02X}{:02X}{:02X}"/></a:gs>"#,
                    u32::from(stop.pos) * 100,
                    stop.color[0],
                    stop.color[1],
                    stop.color[2]
                )
            })
            .collect();
        format!(r#"<c:spPr><a:gradFill><a:gsLst>{stops}</a:gsLst><a:lin ang="{}"/></a:gradFill></c:spPr>"#, (angle * 60000.0) as i64)
    };
    let ser = format!("{}{}", dpt(1, &gradient_xml(&native)), "<c:val><c:numLit><c:ptCount val=\"4\"/></c:numLit></c:val>",);
    let ext = format!(
        r#"{{"series":{{"0":{{"points":{{"1":{{"gradient":{{"stops":[{{"pos":0,"color":[{},{},{},255]}},{{"pos":1000,"color":[{},{},{},255]}}],"angle":0}}}}}}}}}}}}"#,
        stored.stops[0].color[0],
        stored.stops[0].color[1],
        stored.stops[0].color[2],
        stored.stops[1].color[0],
        stored.stops[1].color[1],
        stored.stops[1].color[2],
    );
    let chart = read(&native_chart(&ser, Some(&ext)));
    let point = chart.format.series.get(&0).expect("series format").point(1).expect("point 1");
    let expected = native.sanitized().expect("native gradient");
    assert_eq!(point.gradient, Some(expected), "the native gradient wins over the stored extension");
}

#[test]
fn point_no_fill_imports_as_transparency_and_stays_unfilled() {
    let xml = native_chart(&dpt(1, r#"<c:spPr><a:noFill/></c:spPr>"#), None);
    let mut ch = read(&xml);
    let point = ch.format.series.get(&0).expect("series format").point(1).expect("point 1");
    assert_eq!(point.fill_color, Some([0, 0, 0, 0]), "noFill is transparent, not automatic");
    assert_eq!(point.gradient, None);
    assert_eq!(point.pattern, None);

    // Saving keeps the point invisible instead of letting Excel apply the accent fill.
    let written = write(&ch);
    assert!(
        written.contains(
            r#"<c:dPt><c:idx val="1"/><c:spPr><a:solidFill><a:srgbClr val="000000"><a:alpha val="0"/></a:srgbClr></a:solidFill></c:spPr></c:dPt>"#
        ),
        "unexpected dPt XML: {written}"
    );
    ch = read(&written);
    assert_eq!(
        ch.format.series.get(&0).expect("series format").point(1).expect("point 1").fill_color,
        Some([0, 0, 0, 0]),
        "a second round trip keeps the point transparent"
    );
}

#[test]
fn series_no_fill_imports_as_transparency_and_stays_unfilled() {
    let xml = native_chart(r#"<c:spPr><a:noFill/></c:spPr>"#, None);
    let mut ch = read(&xml);
    let series = ch.format.series.get(&0).expect("series format");
    assert_eq!(series.fill_color, Some([0, 0, 0, 0]), "noFill is transparent, not automatic");

    let written = write(&ch);
    assert!(
        written.contains(r#"<c:spPr><a:solidFill><a:srgbClr val="000000"><a:alpha val="0"/></a:srgbClr></a:solidFill>"#),
        "unexpected series XML: {written}"
    );
    ch = read(&written);
    assert_eq!(ch.format.series.get(&0).expect("series format").fill_color, Some([0, 0, 0, 0]), "a second round trip keeps the series transparent");
}
