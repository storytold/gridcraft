//! Chart alt text lives on the drawing frame: `xdr:cNvPr@title`, `@descr` and the Office 2019
//! `adec:decorative` extension. A chart without alt text writes none of them.

use std::collections::BTreeMap;
use std::io::Read;

use gridcraft_core::CellRef;
use gridcraft_model::{Anchor, Chart, Series, Workbook};

use crate::{read_xlsx, write_xlsx};

const DECORATIVE_URI: &str = "{C183D7F6-B498-43B3-948B-1728B52AA6E4}";
const DECORATIVE_NS: &str = "http://schemas.microsoft.com/office/drawing/2017/decorative";

fn chart() -> Chart {
    let xml = concat!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart">"#,
        "<c:chart><c:plotArea><c:barChart><c:barDir val=\"col\"/><c:grouping val=\"clustered\"/>",
        r#"<c:ser><c:idx val="0"/><c:order val="0"/></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#,
    );
    let mut chart = crate::chart::read_chart(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap().0;
    chart.id = 1;
    chart.anchor = Anchor { cell: CellRef::new(0, 3), width: 480.0, height: 300.0, ..Anchor::default() };
    chart.series =
        vec![Series { name: Some("Sales".into()), categories: Some(r#"{"Q1","Q2"}"#.into()), values: "{10,20}".into(), ..Series::default() }];
    chart
}

fn workbook(chart: Chart) -> Workbook {
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().charts.push(chart);
    wb
}

fn unzip(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut parts = BTreeMap::new();
    for i in 0..z.len() {
        let mut file = z.by_index(i).unwrap();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        parts.insert(file.name().unwrap().to_string(), data);
    }
    parts
}

fn drawing(bytes: &[u8]) -> String {
    let parts = unzip(bytes);
    String::from_utf8(parts.iter().find(|(name, _)| name.starts_with("xl/drawings/drawing")).unwrap().1.clone()).unwrap()
}

#[test]
fn alt_text_round_trips_through_the_drawing_frame() {
    let mut chart = chart();
    chart.format.alt_title = Some("Revenue & costs".into());
    chart.format.alt_description = Some("Bars comparing <revenue> to costs.".into());

    let bytes = write_xlsx(&workbook(chart)).unwrap();
    let drawing = drawing(&bytes);
    assert!(
        drawing.contains(r#"<xdr:cNvPr id="2" name="Chart 1" title="Revenue &amp; costs" descr="Bars comparing &lt;revenue&gt; to costs."/>"#),
        "{drawing}"
    );

    let (back, _) = read_xlsx(&bytes).unwrap();
    let format = &back.sheets[0].charts[0].format;
    assert_eq!(format.alt_title.as_deref(), Some("Revenue & costs"));
    assert_eq!(format.alt_description.as_deref(), Some("Bars comparing <revenue> to costs."));
    assert!(!format.alt_decorative);
}

#[test]
fn decorative_marker_round_trips_and_has_no_description() {
    let mut chart = chart();
    chart.format.alt_title = Some("Decorative bars".into());
    chart.format.alt_decorative = true;

    let bytes = write_xlsx(&workbook(chart)).unwrap();
    let drawing = drawing(&bytes);
    assert!(
        drawing.contains(&format!(
            r#"<xdr:cNvPr id="2" name="Chart 1" title="Decorative bars"><a:extLst><a:ext uri="{DECORATIVE_URI}"><adec:decorative xmlns:adec="{DECORATIVE_NS}" val="1"/></a:ext></a:extLst></xdr:cNvPr>"#
        )),
        "{drawing}"
    );

    let (back, _) = read_xlsx(&bytes).unwrap();
    let format = &back.sheets[0].charts[0].format;
    assert_eq!(format.alt_title.as_deref(), Some("Decorative bars"));
    assert_eq!(format.alt_description, None);
    assert!(format.alt_decorative);
}

#[test]
fn chartex_alt_text_round_trips_in_both_frames() {
    let mut chart = chart();
    chart.kind = gridcraft_model::ChartKind::Waterfall;
    chart.format.alt_title = Some("Waterfall".into());
    chart.format.alt_description = Some("Sales by stage".into());

    let bytes = write_xlsx(&workbook(chart)).unwrap();
    let drawing = drawing(&bytes);
    let frame = r#"title="Waterfall" descr="Sales by stage""#;
    assert_eq!(drawing.matches(frame).count(), 2, "the choice and fallback frames carry the alt text: {drawing}");

    let (back, _) = read_xlsx(&bytes).unwrap();
    let format = &back.sheets[0].charts[0].format;
    assert_eq!(format.alt_title.as_deref(), Some("Waterfall"));
    assert_eq!(format.alt_description.as_deref(), Some("Sales by stage"));
    assert!(!format.alt_decorative);
}

#[test]
fn default_chart_writes_no_alt_attributes_or_decorative_extension() {
    let bytes = write_xlsx(&workbook(chart())).unwrap();
    let drawing = drawing(&bytes);
    assert!(drawing.contains(r#"<xdr:cNvPr id="2" name="Chart 1"/>"#), "{drawing}");
    for absent in [" title=", " descr=", "decorative", DECORATIVE_URI] {
        assert!(!drawing.contains(absent), "{absent} in {drawing}");
    }
}
