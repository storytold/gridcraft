//! An object left out of printing (`xdr:clientData fPrintsWithSheet`) keeps that setting through a load and a save.

use std::sync::Arc;

use gridcraft_core::CellRef;
use gridcraft_model::{Anchor, Chart, ChartKind, Color, Image, LegendPos, Series, Shape, ShapeKind, Sheet, Workbook};

use super::minimal;
use crate::{read_xlsx, write_xlsx};

fn anchor(row: u32, no_print: bool) -> Anchor {
    Anchor { cell: CellRef::new(row, 3), width: 120.0, height: 40.0, no_print, ..Default::default() }
}

fn shape(id: u32, kind: ShapeKind, text: &str, no_print: bool) -> Shape {
    Shape {
        id,
        kind,
        anchor: anchor(id, no_print),
        fill: Color::Auto,
        line: Color::Auto,
        text: text.into(),
        format: Default::default(),
        rotation: 0.0,
        math: Default::default(),
    }
}

fn chart(id: u32, kind: ChartKind, no_print: bool) -> Chart {
    Chart {
        id,
        kind,
        anchor: anchor(id, no_print),
        title: None,
        series: vec![Series { values: "Sheet1!$A$1:$A$3".into(), ..Default::default() }],
        legend: LegendPos::None,
        data_labels: false,
        data_table: None,
        gridlines: false,
        style: 2,
        hole_size: 75,
        first_slice_angle: 0,
        x_title: None,
        y_title: None,
        source: None,
        by_rows: false,
        pivot: None,
    }
}

/// Which pictures, shapes and charts of the first sheet are left out of printing.
fn left_out(wb: &Workbook) -> [Vec<bool>; 3] {
    let sheet = wb.sheet(0).unwrap();
    [
        sheet.images.iter().map(|o| o.anchor.no_print).collect(),
        sheet.shapes.iter().map(|o| o.anchor.no_print).collect(),
        sheet.charts.iter().map(|o| o.anchor.no_print).collect(),
    ]
}

#[test]
fn objects_left_out_of_printing_stay_left_out_after_a_save() {
    let mut sheet = Sheet::new("Sheet1");
    // Each kind of object the writer has its own path for, once left out and once printed.
    for (id, no_print) in [(1, true), (2, false)] {
        let data = b"\x89PNG\r\n\x1a\n0000IHDRfake".to_vec().into();
        sheet.images.push(Image { id, anchor: anchor(id, no_print), data, mime: "image/png".into(), alt: String::new() });
    }
    for (id, kind, text, no_print) in [
        (3, ShapeKind::Rectangle, "Box", true),
        (4, ShapeKind::Rectangle, "Box", false),
        (5, ShapeKind::Equation, "x^2", true),
        (6, ShapeKind::Equation, "x^2", false),
    ] {
        let mut s = shape(id, kind, text, no_print);
        s.math.refresh(text);
        sheet.shapes.push(s);
    }
    for (id, kind, no_print) in [
        (7, ChartKind::ColumnClustered, true),
        (8, ChartKind::ColumnClustered, false),
        (9, ChartKind::Waterfall, true),
        (10, ChartKind::Waterfall, false),
    ] {
        sheet.charts.push(chart(id, kind, no_print));
    }
    let wb = Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() };
    let want = left_out(&wb);
    assert_eq!(want, [vec![true, false], vec![true, false, true, false], vec![true, false, true, false]]);

    let (once, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(left_out(&once), want);
    let (twice, _) = read_xlsx(&write_xlsx(&once).unwrap()).unwrap();
    assert_eq!(left_out(&twice), want);
}

#[test]
fn an_object_prints_unless_the_file_says_otherwise() {
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#;
    for (client_data, no_print) in [
        (r#"<xdr:clientData fPrintsWithSheet="0"/>"#, true),
        (r#"<xdr:clientData fLocksWithSheet="1" fPrintsWithSheet="false"/>"#, true),
        (r#"<xdr:clientData fPrintsWithSheet="1"/>"#, false),
        (r#"<xdr:clientData fLocksWithSheet="0"/>"#, false),
        ("<xdr:clientData/>", false),
        ("", false),
    ] {
        let anchor = format!(
            r#"<xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="914400" cy="457200"/><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Box"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr></xdr:sp>{client_data}</xdr:oneCellAnchor>"#
        );
        // On its own, and as the choice of alternate content, which holds whole anchors.
        let choice = format!(
            r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice Requires="a">{anchor}</mc:Choice></mc:AlternateContent>"#
        );
        let drawing = format!(
            r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">{anchor}{choice}</xdr:wsDr>"#
        );
        let parts = [("xl/worksheets/_rels/sheet1.xml.rels", rels), ("xl/drawings/drawing1.xml", drawing.as_str())];
        let (wb, _) = read_xlsx(&minimal(r#"<sheetData/><drawing r:id="rId1"/>"#, &parts, "", "")).unwrap();
        assert_eq!(left_out(&wb), [vec![], vec![no_print; 2], vec![]], "{client_data}");
    }
}
