//! Picture fills (`a:blipFill`) in the classic chart part: media parts, chart-part relationships,
//! and a complete XLSX write/read round trip.

use std::io::Read;
use std::sync::Arc;

use gridcraft_model::{
    Anchor, Chart, ChartFormat, ChartKind, ChartPictureFill, ChartSeriesFormat, ChartSurface, ChartTextFormat, ChartTile, LegendPos, Series, Sheet,
    Workbook,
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
fn two_charts_sharing_bytes_write_distinct_media_parts() {
    let fill = picture();
    let mut first = chart();
    first.format.chart_area = ChartSurface { picture: Some(fill.clone()), ..Default::default() };
    let mut second = chart();
    second.id = 2;
    second.format.chart_area = ChartSurface { picture: Some(fill), ..Default::default() };

    let bytes = write_xlsx(&workbook(vec![first, second])).unwrap();
    let media: Vec<String> = names(&bytes).into_iter().filter(|n| n.starts_with("xl/media/")).collect();
    assert_eq!(media.len(), 2, "{media:?}");
    let first_rels = text(&bytes, "xl/charts/_rels/chart1.xml.rels");
    let second_rels = text(&bytes, "xl/charts/_rels/chart2.xml.rels");
    assert_ne!(first_rels, second_rels);
    assert!(media.iter().any(|name| first_rels.contains(name.rsplit('/').next().unwrap())));
    assert!(media.iter().any(|name| second_rels.contains(name.rsplit('/').next().unwrap())));

    let back = read_xlsx(&bytes).unwrap().0;
    let pictures: Vec<ChartPictureFill> = back.sheets[0].charts.iter().filter_map(|ch| ch.format.chart_area.picture.clone()).collect();
    assert_eq!(pictures.len(), 2);
    assert_eq!(pictures[0].data.to_vec(), png());
    assert_eq!(pictures[1].data.to_vec(), png());
}
