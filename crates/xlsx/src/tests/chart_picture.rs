//! Picture fills (`a:blipFill`) in the classic chart part: media parts, chart-part relationships,
//! and a complete XLSX write/read round trip.

use std::io::Read;
use std::sync::Arc;

use gridcraft_model::{
    Anchor, Chart, ChartDataLabels, ChartFormat, ChartKind, ChartPictureFill, ChartPointLabels, ChartSeriesFormat, ChartSurface, ChartTextFormat,
    ChartTile, LegendPos, Series, Sheet, Workbook,
};

use crate::{read_xlsx, write_xlsx};

fn png() -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend((0..=255u8).cycle().take(1024));
    v
}

fn picture() -> ChartPictureFill {
    ChartPictureFill { data: Arc::new(png()), mime: "image/png".into(), ..Default::default() }
}

fn chart() -> Chart {
    Chart {
        id: 1,
        kind: ChartKind::ColumnClustered,
        anchor: Anchor::default(),
        title: Some("Picture".into()),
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
        three_d: None,
        hole_size: 75,
        first_slice_angle: 0,
        format: ChartFormat::default(),
    }
}

fn workbook(charts: Vec<Chart>) -> Workbook {
    let mut sheet = Sheet::new("Data");
    sheet.charts = charts;
    Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() }
}

fn names(bytes: &[u8]) -> Vec<String> {
    let z = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    z.file_names().map(|n| n.unwrap().into_owned()).collect()
}

fn text(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

fn media(bytes: &[u8]) -> Vec<u8> {
    let name = names(bytes).into_iter().find(|n| n.starts_with("xl/media/")).expect("a media part");
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut data = Vec::new();
    z.by_name(&name).unwrap().read_to_end(&mut data).unwrap();
    data
}

fn saved_chart(ch: &Chart) -> (Vec<u8>, String, String) {
    let bytes = write_xlsx(&workbook(vec![ch.clone()])).unwrap();
    let xml = text(&bytes, "xl/charts/chart1.xml");
    let rels = text(&bytes, "xl/charts/_rels/chart1.xml.rels");
    (bytes, xml, rels)
}

#[test]
fn png_picture_round_trips_through_xlsx() {
    let data = png();
    let fill = ChartPictureFill { data: Arc::new(data.clone()), mime: "image/png".into(), ..Default::default() };
    let mut ch = chart();
    ch.format.chart_area = ChartSurface { picture: Some(fill), ..Default::default() };

    let (bytes, xml, rels) = saved_chart(&ch);
    assert!(xml.contains("<a:blipFill><a:blip r:embed=\"rId1\"/><a:stretch><a:fillRect/></a:stretch></a:blipFill>"), "{xml}");
    assert!(!xml.contains("\"picture\""), "picture bytes stay out of the extension: {xml}");
    assert!(
        rels.contains(r#"Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png""#),
        "{rels}"
    );
    assert_eq!(names(&bytes).into_iter().filter(|n| n.starts_with("xl/media/")).count(), 1);
    assert_eq!(media(&bytes), data);

    let back = read_xlsx(&bytes).unwrap().0;
    let stored = back.sheets[0].charts[0].format.chart_area.picture.clone().expect("picture read back");
    assert_eq!(stored.data.to_vec(), data);
    assert_eq!(stored.mime, "image/png");
    assert_eq!(stored.alpha, None);
    assert_eq!(stored.tile, None);
    assert_eq!(stored.source_rect, None);

    // Saving what was read (the kept chart part path) keeps the media and its relationship.
    let again = write_xlsx(&back).unwrap();
    assert_eq!(names(&again).into_iter().filter(|n| n.starts_with("xl/media/")).count(), 1);
    let second = read_xlsx(&again).unwrap().0;
    let stored = second.sheets[0].charts[0].format.chart_area.picture.clone().expect("picture read back after a second save");
    assert_eq!(stored.data.to_vec(), data);
}

#[test]
fn tiling_round_trips() {
    let tile = ChartTile {
        offset_x: Some(10.0),
        offset_y: Some(-5.0),
        scale_x: Some(50.0),
        scale_y: Some(25.0),
        align: Some("ctr".into()),
        mirror: Some("xy".into()),
    };
    let fill = ChartPictureFill { tile: Some(tile.clone()), ..picture() };
    let mut ch = chart();
    ch.format.plot_area = ChartSurface { picture: Some(fill), ..Default::default() };

    let (bytes, xml, _) = saved_chart(&ch);
    assert!(xml.contains(r#"<a:tile tx="10000" ty="-5000" sx="50000" sy="25000" algn="ctr" flip="xy"/>"#), "{xml}");
    assert!(!xml.contains("<a:stretch>"), "{xml}");

    let back = read_xlsx(&bytes).unwrap().0;
    let stored = back.sheets[0].charts[0].format.plot_area.picture.clone().expect("picture read back");
    assert_eq!(stored.tile, Some(tile));
}

#[test]
fn crop_and_alpha_round_trip() {
    let fill = ChartPictureFill { alpha: Some(40), source_rect: Some([10.0, 20.0, 30.0, 40.0]), ..picture() };
    let mut ch = chart();
    ch.format.series.insert(0, ChartSeriesFormat { picture: Some(fill), ..Default::default() });

    let (bytes, xml, _) = saved_chart(&ch);
    assert!(xml.contains("<a:blip r:embed=\"rId1\"><a:alphaModFix amt=\"40000\"/></a:blip>"), "{xml}");
    assert!(xml.contains(r#"<a:srcRect l="10000" t="20000" r="30000" b="40000"/>"#), "{xml}");

    let back = read_xlsx(&bytes).unwrap().0;
    let stored = back.sheets[0].charts[0].format.series.get(&0).and_then(|style| style.picture.clone()).expect("series picture read back");
    assert_eq!(stored.alpha, Some(40));
    assert_eq!(stored.source_rect, Some([10.0, 20.0, 30.0, 40.0]));
}

#[test]
fn pictures_on_text_and_surfaces_round_trip() {
    let fill = picture();
    let mut ch = chart();
    ch.format.chart_area = ChartSurface { picture: Some(fill.clone()), ..Default::default() };
    ch.format.legend = ChartSurface { picture: Some(fill.clone()), ..Default::default() };
    ch.format.text.insert("title".into(), ChartTextFormat { picture: Some(fill.clone()), ..Default::default() });

    let (bytes, xml, rels) = saved_chart(&ch);
    assert!(xml.matches("<a:blipFill>").count() >= 3, "{xml}");
    // Repeated fills of one chart share the media part and its relationship.
    assert_eq!(rels.matches("relationships/image").count(), 1, "{rels}");
    assert_eq!(names(&bytes).into_iter().filter(|n| n.starts_with("xl/media/")).count(), 1);

    let back = read_xlsx(&bytes).unwrap().0;
    let format = &back.sheets[0].charts[0].format;
    assert_eq!(format.chart_area.picture.as_ref().map(|p| p.data.to_vec()), Some(png()));
    assert_eq!(format.legend.picture.as_ref().map(|p| p.data.to_vec()), Some(png()));
    assert_eq!(format.text.get("title").and_then(|style| style.picture.as_ref()).map(|p| p.data.to_vec()), Some(png()));
}

#[test]
fn a_default_chart_writes_no_media_or_chart_rels() {
    let (bytes, xml, _) = {
        let bytes = write_xlsx(&workbook(vec![chart()])).unwrap();
        (bytes.clone(), text(&bytes, "xl/charts/chart1.xml"), ())
    };
    assert!(!xml.contains("blipFill"), "{xml}");
    let names = names(&bytes);
    assert!(!names.iter().any(|n| n.starts_with("xl/media/")), "{names:?}");
    assert!(!names.iter().any(|n| n.starts_with("xl/charts/_rels/")), "{names:?}");
}

#[test]
fn two_charts_sharing_bytes_write_one_media_part() {
    let fill = picture();
    let mut first = chart();
    first.format.chart_area = ChartSurface { picture: Some(fill.clone()), ..Default::default() };
    let mut second = chart();
    second.id = 2;
    second.format.chart_area = ChartSurface { picture: Some(fill), ..Default::default() };

    let bytes = write_xlsx(&workbook(vec![first, second])).unwrap();
    let media: Vec<String> = names(&bytes).into_iter().filter(|n| n.starts_with("xl/media/")).collect();
    assert_eq!(media.len(), 1, "{media:?}");
    let first_rels = text(&bytes, "xl/charts/_rels/chart1.xml.rels");
    let second_rels = text(&bytes, "xl/charts/_rels/chart2.xml.rels");
    assert_eq!(first_rels, second_rels, "both charts point at the same media part");
    assert!(media.iter().any(|name| first_rels.contains(name.rsplit('/').next().unwrap())));
    assert!(media.iter().any(|name| second_rels.contains(name.rsplit('/').next().unwrap())));

    let back = read_xlsx(&bytes).unwrap().0;
    let pictures: Vec<ChartPictureFill> = back.sheets[0].charts.iter().filter_map(|ch| ch.format.chart_area.picture.clone()).collect();
    assert_eq!(pictures.len(), 2);
    assert_eq!(pictures[0].data.to_vec(), png());
    assert_eq!(pictures[1].data.to_vec(), png());
}
#[test]
fn picture_on_a_hidden_legend_survives_a_reopen() {
    let mut ch = chart();
    ch.legend = LegendPos::None;
    ch.format.legend.picture = Some(picture());
    let bytes = write_xlsx(&workbook(vec![ch.clone()])).unwrap();
    let xml = text(&bytes, "xl/charts/chart1.xml");
    assert!(!xml.contains("<c:legend"), "a hidden legend has no native fill: {xml}");
    assert!(xml.contains("\"picture\""), "its picture stays in the extension: {xml}");

    let back = read_xlsx(&bytes).unwrap().0;
    let stored = back.sheets[0].charts[0].format.legend.picture.clone().expect("legend picture read back");
    assert_eq!(stored.data.to_vec(), png());

    // Once the legend is shown, the native relationship owns the bytes again.
    let mut shown = back.sheets[0].charts[0].clone();
    shown.legend = LegendPos::Bottom;
    let shown_bytes = write_xlsx(&workbook(vec![shown])).unwrap();
    let shown_xml = text(&shown_bytes, "xl/charts/chart1.xml");
    assert!(shown_xml.contains("<c:legend"), "the legend is written: {shown_xml}");
    assert!(!shown_xml.contains("\"picture\""), "the picture is not duplicated: {shown_xml}");
}
#[test]
fn hidden_legend_sharing_bytes_with_the_chart_area_keeps_its_picture() {
    let mut ch = chart();
    ch.legend = LegendPos::None;
    ch.format.chart_area = ChartSurface { picture: Some(picture()), ..Default::default() };
    ch.format.legend = ChartSurface { picture: Some(picture()), ..Default::default() };
    let bytes = write_xlsx(&workbook(vec![ch])).unwrap();
    let back = read_xlsx(&bytes).unwrap().0;
    assert!(back.sheets[0].charts[0].format.chart_area.picture.is_some(), "the visible chart area keeps its picture");
    assert!(back.sheets[0].charts[0].format.legend.picture.is_some(), "the hidden legend's picture survives");
}

#[test]
fn data_label_point_picture_is_cleared_from_the_format_extension() {
    let mut ch = chart();
    ch.data_labels = true;
    ch.format.data_label_options = Some(ChartDataLabels {
        points: [(0, ChartPointLabels { fill: ChartSurface { picture: Some(picture()), ..Default::default() }, ..Default::default() })]
            .into_iter()
            .collect(),
        ..Default::default()
    });
    let (bytes, xml, _) = saved_chart(&ch);
    assert!(xml.contains("<a:blipFill>"), "the point label picture is written natively: {xml}");
    assert!(!xml.contains("\"picture\""), "the point label picture is not duplicated in the extension: {xml}");
    let back = read_xlsx(&bytes).unwrap().0;
    let points = back.sheets[0].charts[0].format.data_label_options.as_ref().expect("label options").points.clone();
    assert!(points.get(&0).and_then(|p| p.fill.picture.as_ref()).is_some(), "the point label picture reads back");
}

#[test]
fn stock_picture_keeps_the_stock_line_and_marker_defaults() {
    let mut ch = chart();
    ch.kind = ChartKind::Stock;
    ch.series = (0..3).map(|i| Series { name: Some(format!("S{i}")), values: "{1,2,3}".into(), ..Default::default() }).collect();
    ch.format.series.insert(0, ChartSeriesFormat { picture: Some(picture()), ..Default::default() });

    let (bytes, xml, _) = saved_chart(&ch);
    assert!(xml.contains("<a:blipFill>"), "the picture is written natively: {xml}");
    assert!(xml.contains("<a:ln w=\"19050\"><a:noFill/></a:ln>"), "the stock no-line default survives: {xml}");
    assert!(!xml.contains("<a:ln w=\"28575\""), "no generic solid line is introduced: {xml}");
    let series: Vec<&str> = xml.split("<c:ser>").skip(1).map(|part| part.split("</c:ser>").next().unwrap()).collect();
    assert!(series[0].contains("<c:symbol val=\"none\"/>"), "the pictured non-close series has no marker: {}", series[0]);
    assert!(series[2].contains("<c:symbol val=\"dash\"/>"), "the close series keeps its dash: {}", series[2]);
    let back = read_xlsx(&bytes).unwrap().0;
    assert!(back.sheets[0].charts[0].format.series[&0].picture.is_some(), "the picture round-trips");
}
#[test]
fn charts_pointing_at_one_media_part_share_the_payload() {
    use std::io::Write as _;

    let fill = picture();
    let mut first = chart();
    first.format.chart_area.picture = Some(fill.clone());
    let mut second = chart();
    second.id = 2;
    second.format.chart_area.picture = Some(fill);
    let bytes = write_xlsx(&workbook(vec![first, second])).unwrap();
    let image_target = |n: u32| {
        let rels = text(&bytes, &format!("xl/charts/_rels/chart{n}.xml.rels"));
        rels.split("<Relationship ")
            .find(|part| part.contains("relationships/image\""))
            .and_then(|part| part.split("Target=\"").nth(1))
            .map(|part| part.split('"').next().unwrap().to_string())
            .expect("an image relationship")
    };
    let (target1, target2) = (image_target(1), image_target(2));
    assert_eq!(target1, target2, "the writer shares one media part for identical bytes");

    // Point the second chart at the first chart's media part, as a foreign workbook can.
    let mut source = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..source.len() {
        let mut entry = source.by_index(i).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        if name == "xl/charts/_rels/chart2.xml.rels" {
            data = String::from_utf8(data).unwrap().replace(&target2, &target1).into_bytes();
        }
        out.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        out.write_all(&data).unwrap();
    }
    let shared = out.finish().unwrap().into_inner();

    let back = read_xlsx(&shared).unwrap().0;
    let fills: Vec<_> = back.sheets[0].charts.iter().map(|ch| ch.format.chart_area.picture.clone().unwrap()).collect();
    assert!(std::sync::Arc::ptr_eq(&fills[0].data, &fills[1].data), "one payload is shared by both charts");
    assert_eq!(fills[1].data.to_vec(), png());
}

#[test]
fn chart_media_over_the_retention_budget_is_not_loaded() {
    let first = png();
    let mut second = png();
    second.extend([7, 8]);
    let mut ch = chart();
    ch.format.chart_area = ChartSurface {
        picture: Some(ChartPictureFill { data: Arc::new(first.clone()), mime: "image/png".into(), ..Default::default() }),
        ..Default::default()
    };
    ch.format.series.insert(
        0,
        ChartSeriesFormat {
            picture: Some(ChartPictureFill { data: Arc::new(second.clone()), mime: "image/png".into(), ..Default::default() }),
            ..Default::default()
        },
    );
    let (bytes, _, rels) = saved_chart(&ch);
    assert_eq!(rels.matches("relationships/image").count(), 2, "two distinct images: {rels}");

    crate::drawing::CHART_MEDIA_FOR_TEST.with(|c| c.set(first.len() + 1));
    let read = read_xlsx(&bytes);
    crate::drawing::CHART_MEDIA_FOR_TEST.with(|c| c.set(crate::drawing::MAX_CHART_MEDIA));
    let back = read.unwrap().0;
    let chart = &back.sheets[0].charts[0];
    let area = chart.format.chart_area.picture.as_ref().map(|p| p.data.to_vec());
    let series = chart.format.series.get(&0).and_then(|s| s.picture.as_ref()).map(|p| p.data.to_vec());
    assert_eq!(usize::from(area.is_some()) + usize::from(series.is_some()), 1, "the media budget retains one image: area={area:?} series={series:?}");
    assert!(
        area.as_deref() == Some(first.as_slice()) || series.as_deref() == Some(first.as_slice()),
        "only the image that fits the budget is retained"
    );

    let back = read_xlsx(&bytes).unwrap().0;
    let chart = &back.sheets[0].charts[0];
    assert!(chart.format.chart_area.picture.is_some(), "the default budget keeps the chart-area image");
    assert_eq!(
        chart.format.series.get(&0).and_then(|s| s.picture.as_ref()).map(|p| p.data.to_vec()),
        Some(second),
        "the default budget keeps the series image"
    );
}
