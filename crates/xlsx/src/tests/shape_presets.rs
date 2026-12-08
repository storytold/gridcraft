//! Shape presets: `a:prstGeom/@prst` reads every ECMA-376 preset and writes it back unchanged,
//! the six legacy kinds keep their old tokens, and an unknown token is tolerated.

use std::io::Read;
use std::sync::Arc;

use gridcraft_model::{Anchor, Color, Shape, ShapeKind, ShapePreset, Sheet, Workbook};

use super::minimal;
use crate::{read_xlsx, write_xlsx};

fn drawing(wb: &Workbook) -> String {
    let bytes = write_xlsx(wb).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut drawing = String::new();
    archive.by_name("xl/drawings/drawing1.xml").unwrap().read_to_string(&mut drawing).unwrap();
    drawing
}

fn read_drawing(drawing: &str) -> Workbook {
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#;
    let bytes = minimal(
        r#"<sheetData/><drawing r:id="rId1"/>"#,
        &[("xl/worksheets/_rels/sheet1.xml.rels", rels), ("xl/drawings/drawing1.xml", drawing)],
        "",
        "",
    );
    read_xlsx(&bytes).unwrap().0
}

fn shape(id: u32, kind: ShapeKind, preset: Option<ShapePreset>) -> Shape {
    Shape {
        id,
        kind,
        preset,
        anchor: Anchor { cell: gridcraft_core::CellRef::parse("B2").unwrap(), dx: 0.0, dy: 0.0, width: 120.0, height: 60.0, ..Default::default() },
        fill: Color::Auto,
        line: Color::Auto,
        text: String::new(),
        format: Default::default(),
        rotation: 0.0,
        math: Default::default(),
    }
}

fn book(shapes: Vec<Shape>) -> Workbook {
    let mut sheet = Sheet::new("Shapes");
    sheet.shapes = shapes;
    Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() }
}

#[test]
fn every_preset_reads_back_equal() {
    let shapes = ShapePreset::ALL.iter().enumerate().map(|(i, preset)| shape(i as u32 + 1, ShapeKind::Rectangle, Some(*preset))).collect();
    let wb = book(shapes);
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let read = &back.sheets[0].shapes;
    assert_eq!(read.len(), ShapePreset::ALL.len());
    for (got, want) in read.iter().zip(ShapePreset::ALL) {
        assert_eq!(got.preset, Some(want), "{} ({})", want.xml_name(), want.label());
    }
}

#[test]
fn legacy_kinds_keep_their_written_tokens_and_read_back() {
    let kinds = [
        (ShapeKind::Rectangle, "rect"),
        (ShapeKind::RoundedRectangle, "roundRect"),
        (ShapeKind::Ellipse, "ellipse"),
        (ShapeKind::Triangle, "triangle"),
        (ShapeKind::Line, "line"),
        (ShapeKind::Arrow, "line"),
    ];
    let wb = book(kinds.iter().enumerate().map(|(i, (kind, _))| shape(i as u32 + 1, *kind, None)).collect());
    let xml = drawing(&wb);
    for (kind, token) in kinds {
        let expected = match kind {
            ShapeKind::Line | ShapeKind::Arrow => 2,
            _ => 1,
        };
        assert_eq!(xml.matches(&format!(r#"<a:prstGeom prst="{token}">"#)).count(), expected, "{kind:?}: {xml}");
    }
    assert!(xml.contains(r#"<a:tailEnd type="triangle"/>"#), "the arrow keeps its head: {xml}");

    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let read = &back.sheets[0].shapes;
    // A written legacy Arrow has the same `line` geometry as a Line but also carries a tailEnd;
    // it comes back without the preset so the legacy arrowheaded painter is used.
    let presets = [
        Some(ShapePreset::Rect),
        Some(ShapePreset::RoundRect),
        Some(ShapePreset::Ellipse),
        Some(ShapePreset::Triangle),
        Some(ShapePreset::Line),
        None,
    ];
    for ((got, (kind, _)), want) in read.iter().zip(kinds).zip(presets) {
        assert_eq!(got.kind, kind);
        assert_eq!(got.preset, want);
    }
}

/// A straight connector with a real line ending must not lose its head to the preset path, while
/// an explicitly disabled ending keeps its connector geometry.
#[test]
fn imported_connectors_keep_their_line_endings() {
    let connector = |end: &str| {
        format!(
            r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>
<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Connector 1"/><xdr:cNvSpPr/></xdr:nvSpPr>
<xdr:spPr><a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom><a:ln><a:tailEnd type="{end}"/></a:ln></xdr:spPr></xdr:sp><xdr:clientData/></xdr:twoCellAnchor>
</xdr:wsDr>"#
        )
    };
    let arrowed = read_drawing(&connector("triangle"));
    let s = &arrowed.sheets[0].shapes[0];
    assert_eq!(s.kind, ShapeKind::Arrow, "the imported connector keeps its arrow");
    assert_eq!(s.preset, None, "preset geometry would draw only the shaft");

    let plain = read_drawing(&connector("none"));
    let s = &plain.sheets[0].shapes[0];
    assert_eq!(s.kind, ShapeKind::Line);
    assert_eq!(s.preset, Some(ShapePreset::StraightConnector1), "without an ending the connector geometry is safe");
}

#[test]
fn unknown_and_missing_preset_geometries_are_tolerated() {
    let unknown = read_drawing(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>
<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Shape 1"/><xdr:cNvSpPr/></xdr:nvSpPr>
<xdr:spPr><a:prstGeom prst="brandNewShape"><a:avLst/></a:prstGeom></xdr:spPr></xdr:sp><xdr:clientData/></xdr:twoCellAnchor>
<xdr:twoCellAnchor><xdr:from><xdr:col>5</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>8</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>
<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="3" name="Shape 2"/><xdr:cNvSpPr/></xdr:nvSpPr>
<xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="571500"/></a:xfrm></xdr:spPr></xdr:sp><xdr:clientData/></xdr:twoCellAnchor>
</xdr:wsDr>"#,
    );
    let shapes = &unknown.sheets[0].shapes;
    assert_eq!(shapes.len(), 2);
    assert_eq!(shapes[0].preset, None);
    assert_eq!(shapes[0].kind, ShapeKind::Rectangle);
    assert_eq!(shapes[1].preset, None);
    assert_eq!(shapes[1].kind, ShapeKind::Rectangle);
}

#[test]
fn every_xml_name_reads_directly_from_the_drawing() {
    let anchors: String = ShapePreset::ALL
        .iter()
        .enumerate()
        .map(|(i, preset)| {
            format!(
                r#"<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{i}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{i}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>
<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="{}" name="Shape {i}"/><xdr:cNvSpPr/></xdr:nvSpPr>
<xdr:spPr><a:prstGeom prst="{}"><a:avLst/></a:prstGeom></xdr:spPr></xdr:sp><xdr:clientData/></xdr:twoCellAnchor>"#,
                i + 2,
                preset.xml_name()
            )
        })
        .collect();
    let wb = read_drawing(&format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">{anchors}</xdr:wsDr>"#
    ));
    let read = &wb.sheets[0].shapes;
    assert_eq!(read.len(), ShapePreset::ALL.len());
    for (got, want) in read.iter().zip(ShapePreset::ALL) {
        assert_eq!(got.preset, Some(want), "{}", want.xml_name());
    }
}
