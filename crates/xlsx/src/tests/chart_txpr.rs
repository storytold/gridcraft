//! Chart text properties carried natively in each part's `c:txPr` (and a title's rich runs).

use gridcraft_model::{Anchor, Chart, ChartFormat, ChartKind, ChartTextFormat, LegendPos, Series, Workbook};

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
        legend: LegendPos::Right,
        data_labels: true,
        data_table: None,
        gridlines: true,
        style: 2,
        hole_size: 75,
        first_slice_angle: 0,
        x_title: Some("Quarter".into()),
        y_title: Some("Revenue".into()),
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

/// Every text role with its own size, weight, italics, capitals and colour.
fn styled() -> Chart {
    let mut ch = chart();
    let style = |size: f32, bold: Option<bool>, italic: Option<bool>, caps: bool, color: [u8; 4]| ChartTextFormat {
        size: Some(size),
        bold,
        italic,
        caps: Some(caps),
        color: Some(color),
        ..Default::default()
    };
    ch.format.text = [
        ("chart".to_string(), style(11.0, None, None, false, [1, 2, 3, 255])),
        ("title".to_string(), style(18.0, Some(true), Some(true), true, [0x11, 0x22, 0x33, 255])),
        ("legend".to_string(), style(10.0, Some(false), Some(false), false, [4, 5, 6, 255])),
        ("x_axis".to_string(), style(8.0, Some(true), None, true, [7, 8, 9, 255])),
        ("y_axis".to_string(), style(9.0, None, Some(true), false, [10, 11, 12, 255])),
        ("x_axis_title".to_string(), style(12.0, None, None, true, [13, 14, 15, 255])),
        ("y_axis_title".to_string(), style(13.0, Some(true), None, false, [16, 17, 18, 255])),
        ("data_labels".to_string(), style(7.0, None, None, true, [19, 20, 21, 255])),
    ]
    .into_iter()
    .collect();
    ch
}

/// The chart XML without the GridCraft format extension, so only native properties remain.
fn without_extension(xml: &str) -> String {
    let start = xml.rfind("<c:extLst>").expect("format extension");
    format!("{}</c:chartSpace>", &xml[..start])
}

#[test]
fn every_role_is_written_as_native_text_properties() {
    let xml = written(&styled());
    for role in ["chart", "title", "legend", "x_axis", "y_axis", "x_axis_title", "y_axis_title", "data_labels"] {
        assert!(xml.contains("txPr"), "{role}: no native text properties in {xml}");
    }
    assert_eq!(xml.matches("<c:txPr>").count(), 8, "{xml}");
    assert!(
        xml.contains(
            "<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr/></a:pPr><a:r><a:rPr sz=\"1800\" b=\"1\" i=\"1\" cap=\"all\"><a:solidFill><a:srgbClr val=\"112233\"><a:alpha val=\"100000\"/></a:srgbClr></a:solidFill></a:rPr><a:t>Sales</a:t></a:r></a:p></c:rich></c:tx><c:overlay val=\"0\"/><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz=\"1800\" b=\"1\" i=\"1\" cap=\"all\"><a:solidFill><a:srgbClr val=\"112233\"><a:alpha val=\"100000\"/></a:srgbClr></a:solidFill></a:defRPr></a:pPr><a:endParaRPr lang=\"en-US\"/></a:p></c:txPr></c:title>"
        ),
        "title text properties: {xml}"
    );
}

#[test]
fn native_text_properties_read_back_into_every_role() {
    let ch = styled();
    let back = read(&without_extension(&written(&ch)));
    assert_eq!(back.format.text, ch.format.text);
    assert_eq!(back.format.text["title"].caps, Some(true));
    assert_eq!(back.format.text["title"].color, Some([0x11, 0x22, 0x33, 255]));
    assert_eq!(back.format.text["legend"].bold, Some(false), "an explicit `b=\"0\"` stays explicit");
    assert_eq!(back.format.text["legend"].italic, Some(false));
}

#[test]
fn a_chart_with_default_text_writes_no_text_properties() {
    let xml = written(&chart());
    assert!(!xml.contains("txPr"), "{xml}");
}

/// On a scatter chart both axes are value axes; the one along the bottom is still the horizontal
/// axis, so its text style must round-trip through the X roles.
#[test]
fn a_scatter_horizontal_value_axis_keeps_the_x_text_role() {
    let mut ch = chart();
    ch.kind = ChartKind::Scatter;
    ch.series = vec![Series { values: "Data!$B$2:$B$4".into(), ..Default::default() }];
    ch.format.text.insert("x_axis".into(), ChartTextFormat { size: Some(18.0), ..Default::default() });
    ch.format.text.insert("y_axis".into(), ChartTextFormat { size: Some(10.0), ..Default::default() });
    let back = read(&without_extension(&written(&ch)));
    assert_eq!(back.format.text.get("x_axis").and_then(|t| t.size), Some(18.0), "the X style survives the round trip");
    assert_eq!(back.format.text.get("y_axis").and_then(|t| t.size), Some(10.0));
}

/// A horizontal bar chart puts its category axis on the left and its value axis along the
/// bottom; the value axis still owns the Y text roles, or its styles vanish on reload.
#[test]
fn a_bar_chart_value_axis_keeps_the_y_text_role() {
    let mut ch = chart();
    ch.kind = ChartKind::BarClustered;
    ch.format.text.insert("x_axis".into(), ChartTextFormat { size: Some(11.0), ..Default::default() });
    ch.format.text.insert("y_axis".into(), ChartTextFormat { size: Some(14.0), ..Default::default() });
    ch.format.text.insert("x_axis_title".into(), ChartTextFormat { size: Some(12.0), ..Default::default() });
    ch.format.text.insert("y_axis_title".into(), ChartTextFormat { size: Some(16.0), ..Default::default() });
    let back = read(&without_extension(&written(&ch)));
    assert_eq!(back.format.text.get("x_axis").and_then(|t| t.size), Some(11.0));
    assert_eq!(back.format.text.get("y_axis").and_then(|t| t.size), Some(14.0), "the bottom value axis keeps the Y role");
    assert_eq!(back.format.text.get("x_axis_title").and_then(|t| t.size), Some(12.0));
    assert_eq!(back.format.text.get("y_axis_title").and_then(|t| t.size), Some(16.0));
}

#[test]
fn native_text_properties_override_stored_ones() {
    let ch = styled();
    let xml = written(&ch).replace("sz=\"1800\"", "sz=\"1600\"");
    let back = read(&xml);
    assert_eq!(back.format.text["title"].size, Some(16.0), "the file's size wins over the stored one");
    assert_eq!(back.format.text["title"].bold, Some(true));
}
