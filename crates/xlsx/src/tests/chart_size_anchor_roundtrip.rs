//! Chart drawing frames keep the requested size with the sheet's real row and column metrics:
//! the written anchors use those metrics, and a frame whose `a:ext` Excel zeroed reads its size
//! from the anchor extents.

use std::io::Read;

use gridcraft_core::CellRef;
use gridcraft_model::{Anchor, Chart, LineInfo, Series, Sheet, Workbook};

use crate::{read_xlsx, write_xlsx};

fn chart(cell: CellRef, width: f32, height: f32) -> Chart {
    let xml = concat!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart">"#,
        "<c:chart><c:plotArea><c:barChart><c:barDir val=\"col\"/><c:grouping val=\"clustered\"/>",
        r#"<c:ser><c:idx val="0"/><c:order val="0"/></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#,
    );
    let mut chart = crate::chart::read_chart(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap().0;
    chart.id = 1;
    chart.anchor = Anchor { cell, width, height, ..Anchor::default() };
    chart.series =
        vec![Series { name: Some("Sales".into()), categories: Some(r#"{"Q1","Q2"}"#.into()), values: "{10,20}".into(), ..Series::default() }];
    chart
}

fn workbook(sheet: Sheet) -> Workbook {
    let mut wb = Workbook::new();
    wb.sheets = vec![std::sync::Arc::new(sheet)];
    wb
}

fn unzip(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut parts = Vec::new();
    for i in 0..z.len() {
        let mut file = z.by_index(i).unwrap();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        parts.push((file.name().unwrap().to_string(), data));
    }
    parts
}

fn part<'a>(parts: &'a [(String, Vec<u8>)], prefix: &str) -> &'a str {
    let (_, data) = parts.iter().find(|(name, _)| name.starts_with(prefix)).unwrap();
    std::str::from_utf8(data).unwrap()
}

/// The `xdr:from`/`xdr:to` markers of the drawing's first anchor, as (col, colOff, row, rowOff).
fn markers(drawing: &str) -> ([i64; 4], [i64; 4]) {
    let doc = crate::xml::parse(drawing.as_bytes()).unwrap();
    let anchor = doc.child("twoCellAnchor").unwrap();
    let read = |tag: &str| {
        let marker = anchor.child(tag).unwrap();
        let num = |name: &str| marker.child(name).unwrap().text.trim().parse::<i64>().unwrap();
        [num("col"), num("colOff"), num("row"), num("rowOff")]
    };
    (read("from"), read("to"))
}

#[test]
fn drawing_chart_anchors_follow_the_sheets_real_row_and_column_metrics() {
    // Excel's rows for Calibri 11: 14.4 pt = 19.2 px, not the model's 20 px default.
    let mut sheet = Sheet::new("Sales");
    sheet.default_row_height = 19.2;
    sheet.cols.insert(1, LineInfo { size: Some(140.0), ..LineInfo::default() });
    // 5.17" x 2.81" at 96 dpi.
    sheet.charts.push(chart(CellRef::new(2, 10), 496.32, 269.76));

    let bytes = write_xlsx(&workbook(sheet)).unwrap();
    let parts = unzip(&bytes);
    let sheet_xml = part(&parts, "xl/worksheets/sheet1.xml");
    let drawing = part(&parts, "xl/drawings/drawing");

    // The declared default is marked custom so Excel uses 14.4 pt instead of recomputing it
    // from the Normal font.
    assert!(sheet_xml.contains(r#"<sheetFormatPr defaultRowHeight="14.4" customHeight="1""#), "{sheet_xml}");
    // The frame states the requested size in EMU.
    assert!(drawing.contains(r#"<a:ext cx="4727448" cy="2569464"/>"#), "{drawing}");
    // The anchors are computed with 19.2 px rows: K3 (row 2) to row 16 with a 0.96 px offset,
    // not row 15 with the 10 px offset the fixed 15 pt/20 px default would give.
    let (from, to) = markers(drawing);
    assert_eq!(from, [10, 0, 2, 0], "{drawing}");
    assert_eq!((to[2], to[3]), (16, 9144), "{drawing}");
    // The width spans seven default columns (7 x 64 px) plus 48.32 px in R.
    assert_eq!(to[1], 460_248, "{drawing}");

    let (reloaded, _) = read_xlsx(&bytes).unwrap();
    let got = reloaded.sheet(0).unwrap().charts[0].anchor;
    assert_eq!((got.width, got.height), (496.32, 269.76));
}

#[test]
fn drawing_zero_frame_ext_reads_the_anchored_size() {
    // Excel's save: `a:ext` of the chart frame is 0x0 and the size is only in the anchors,
    // whose cells are 14.4 pt rows and 64 px columns.
    let body = r#"<sheetFormatPr defaultRowHeight="14.4"/><sheetData/><drawing r:id="rId1"/>"#;
    let chart_xml = concat!(
        r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart">"#,
        "<c:chart><c:plotArea><c:barChart><c:barDir val=\"col\"/><c:grouping val=\"clustered\"/>",
        r#"<c:ser><c:idx val="0"/><c:order val="0"/></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#,
    );
    let drawing = |cx: i64, cy: i64| {
        format!(
            r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><xdr:twoCellAnchor><xdr:from><xdr:col>10</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>17</xdr:col><xdr:colOff>457200</xdr:colOff><xdr:row>15</xdr:row><xdr:rowOff>95250</xdr:rowOff></xdr:to><xdr:graphicFrame><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Chart 1"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></xdr:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rId1"/></a:graphicData></a:graphic></xdr:graphicFrame></xdr:twoCellAnchor></xdr:wsDr>"#
        )
    };
    let rel = |kind: &str, target: &str| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"/></Relationships>"#
        )
    };
    let read = |cx: i64, cy: i64| {
        let (srels, drels) = (rel("drawing", "../drawings/drawing1.xml"), rel("chart", "../charts/chart1.xml"));
        let d = drawing(cx, cy);
        let parts = [
            ("xl/worksheets/_rels/sheet1.xml.rels", srels.as_str()),
            ("xl/drawings/drawing1.xml", d.as_str()),
            ("xl/drawings/_rels/drawing1.xml.rels", drels.as_str()),
            ("xl/charts/chart1.xml", chart_xml),
        ];
        let (wb, _) = crate::read_xlsx(&super::minimal(body, &parts, "", "")).unwrap();
        wb.sheet(0).unwrap().charts[0].anchor
    };

    // From K3 (col 10, row 2) to R16 (row 15) + 10 px: 7 x 64 px + 48 px wide, and
    // 13 x 19.2 px + 10 px high.
    let got = read(0, 0);
    assert_eq!(got.cell, CellRef::new(2, 10));
    assert_eq!((got.dx, got.dy), (0.0, 0.0));
    assert!((got.width - 496.0).abs() < 0.01, "width {}", got.width);
    assert!((got.height - 259.6).abs() < 0.01, "height {}", got.height);

    // A real frame ext wins over the anchors: Excel keeps the requested size there until it
    // rewrites the frame itself.
    let got = read(4_727_448, 2_569_464);
    assert!((got.width - 496.32).abs() < 0.01, "width {}", got.width);
    assert!((got.height - 269.76).abs() < 0.01, "height {}", got.height);
}

#[test]
fn drawing_default_sheet_chart_size_is_unchanged() {
    let mut sheet = Sheet::new("Sales");
    sheet.charts.push(chart(CellRef::new(2, 10), 480.0, 288.0));
    let bytes = write_xlsx(&workbook(sheet)).unwrap();
    let (reloaded, _) = read_xlsx(&bytes).unwrap();
    let got = reloaded.sheet(0).unwrap().charts[0].anchor;
    assert_eq!((got.width, got.height), (480.0, 288.0));
}
