//! WordArt/text shapes carry `a:scene3d`/`a:sp3d` on `xdr:spPr`; they survive a workbook round trip.

use gridcraft_core::CellRef;
use gridcraft_model::{Anchor, Bevel3d, BevelPreset, Color, Scene3d, Shape, ShapeFormat, Shape3d, ShapeKind, Sp3d, Workbook};

fn word_art(three_d: Option<Shape3d>) -> Shape {
    Shape {
        id: 1,
        kind: ShapeKind::WordArt,
        anchor: Anchor { cell: CellRef::new(2, 2), width: 420.0, height: 140.0, ..Anchor::default() },
        fill: Color::Rgb(0x2F6FB5),
        line: Color::Rgb(0x1B2A49),
        text: "WordArt 3D".into(),
        format: ShapeFormat { three_d, ..ShapeFormat::default() },
        rotation: 0.0,
        math: Default::default(),
    }
}

#[test]
fn wordart_3d_round_trips_through_the_drawing() {
    let mut wb = Workbook::new();
    let shape = word_art(Some(Shape3d {
        format: Sp3d {
            bevel_top: Some(Bevel3d { width: 4.0, height: 4.0, preset: BevelPreset::Circle }),
            material: Some("legacyMetal".into()),
            extrusion_height: Some(6.0),
            ..Default::default()
        },
        scene: Some(Scene3d::default()),
    }));
    wb.sheet_mut(0).unwrap().shapes.push(shape.clone());
    let bytes = crate::write_xlsx(&wb).unwrap();
    let (back, _) = crate::read_xlsx(&bytes).unwrap();
    let got = &back.sheet(0).unwrap().shapes[0];
    assert_eq!(got.text, "WordArt 3D");
    let td = got.format.three_d.as_ref().expect("3-D survives");
    assert_eq!(td.format.material.as_deref(), Some("legacyMetal"));
    assert_eq!(td.format.extrusion_height, Some(6.0));
    assert_eq!(td.format.bevel_top.as_ref().unwrap().preset, BevelPreset::Circle);
    assert!(td.scene.is_some());
}

#[test]
fn shape_without_3d_writes_none() {
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().shapes.push(word_art(None));
    let (back, _) = crate::read_xlsx(&crate::write_xlsx(&wb).unwrap()).unwrap();
    assert!(back.sheet(0).unwrap().shapes[0].format.three_d.is_none());
}

#[test]
fn wordart_3d_writes_a_text_outline_and_no_fill_for_excel() {
    let mut wb = Workbook::new();
    let mut shape = word_art(Some(Shape3d {
        format: Sp3d { extrusion_height: Some(10.0), material: Some("plastic".into()), ..Default::default() },
        scene: Some(Scene3d::default()),
    }));
    shape.format.text_color = Some(Color::Rgb(0x112233));
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let bytes = crate::write_xlsx(&wb).unwrap();
    let z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut archive = z;
    let mut xml = String::new();
    use std::io::Read as _;
    archive.by_name("xl/drawings/drawing1.xml").unwrap().read_to_string(&mut xml).unwrap();
    assert!(xml.contains("<a:sp3d"), "3-D format is written: {xml}");
    assert!(xml.contains("extrusionH=\"127000\""), "extrusion height in EMU: {xml}");
    assert!(xml.contains("<a:ln w=\"19050\">"), "WordArt 3-D gets a text outline: {xml}");
    assert!(xml.contains("<a:noFill/>"), "the text fill is transparent so the extrusion shows: {xml}");
}
