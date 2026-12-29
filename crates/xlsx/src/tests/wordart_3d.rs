//! WordArt/text shapes carry `a:scene3d`/`a:sp3d` on `xdr:spPr`; they survive a workbook round trip.

use gridcraft_core::CellRef;
use gridcraft_model::{Anchor, Bevel3d, BevelPreset, Camera3d, Color, Rotation3d, Scene3d, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d, Workbook};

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
    assert_eq!(got.kind, ShapeKind::WordArt, "an absent txBox must not turn WordArt into a rectangle");
    let td = got.format.three_d.as_ref().expect("3-D survives");
    assert_eq!(td.format.material.as_deref(), Some("legacyMetal"));
    assert_eq!(td.format.extrusion_height, Some(6.0));
    assert_eq!(td.format.bevel_top.as_ref().unwrap().preset, BevelPreset::Circle);
    assert!(td.scene.is_some());
}

#[test]
fn explicit_text_frame_false_survives_the_drawing() {
    // Omitting txBox for Some(false) reopens as None, which both renderers read as a text frame.
    let mut wb = Workbook::new();
    let mut shape = word_art(None);
    shape.format.tx_box = Some(false);
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let (back, _) = crate::read_xlsx(&crate::write_xlsx(&wb).unwrap()).unwrap();
    let got = &back.sheet(0).unwrap().shapes[0];
    assert_eq!(got.format.tx_box, Some(false));
    assert_eq!(got.kind, ShapeKind::WordArt, "an explicit false frame keeps WordArt identity");
}

#[test]
fn authored_outline_width_round_trips() {
    let mut wb = Workbook::new();
    let mut shape = word_art(None);
    shape.format.line_width_pt = Some(10.0);
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let bytes = crate::write_xlsx(&wb).unwrap();
    let xml = drawing_xml(&bytes);
    assert!(xml.contains("w=\"127000\""), "10 pt is written as 127000 EMU: {xml}");
    let (back, _) = crate::read_xlsx(&bytes).unwrap();
    assert_eq!(back.sheet(0).unwrap().shapes[0].format.line_width_pt, Some(10.0));
}

#[test]
fn shape_without_3d_writes_none() {
    let mut wb = Workbook::new();
    wb.sheet_mut(0).unwrap().shapes.push(word_art(None));
    let (back, _) = crate::read_xlsx(&crate::write_xlsx(&wb).unwrap()).unwrap();
    assert!(back.sheet(0).unwrap().shapes[0].format.three_d.is_none());
}

#[test]
fn wordart_3d_writes_a_transparent_text_fill_and_an_outline_for_excel() {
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
    // Transparent (alpha 0) rather than noFill, so the chosen colour is still there to read back.
    assert!(xml.contains("<a:alpha val=\"0\"/>"), "the text fill is transparent so the extrusion shows: {xml}");
    assert!(!xml.contains("<a:noFill/></a:rPr>"), "the colour is kept, not dropped for a bare noFill: {xml}");
}

#[test]
fn excel_text_effect_wordart_is_recognised_without_our_warp_marker() {
    // Excel's AddTextEffect writes a rect with no fill, no outline and a:sp3d/a:scene3d, but no
    // prstTxWarp; the shape is WordArt, not a plain text box.
    let drawing = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="1828800" cy="571500"/><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="2" name="WordArt 1"/><xdr:cNvSpPr txBox="1"/></xdr:nvSpPr>
<xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="571500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln><a:scene3d><a:camera prst="orthographicFront"/><a:lightRig rig="flood" dir="t"/></a:scene3d><a:sp3d extrusionH="101600" prstMaterial="legacyMetal"><a:bevelT w="50800" h="50800"/></a:sp3d></xdr:spPr>
<xdr:txBody><a:bodyPr wrap="none"/><a:lstStyle/><a:p><a:pPr algn="ctr"/><a:r><a:rPr lang="en-US" sz="4400"><a:ln w="18000"><a:solidFill><a:srgbClr val="ED7D31"/></a:solidFill></a:ln><a:noFill/></a:rPr><a:t>TRUE WordArt</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#;
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#;
    let bytes = super::minimal(
        r#"<sheetData/><drawing r:id="rId1"/>"#,
        &[("xl/worksheets/_rels/sheet1.xml.rels", rels), ("xl/drawings/drawing1.xml", drawing)],
        "",
        "",
    );
    let (wb, _) = crate::read_xlsx(&bytes).unwrap();
    let shape = &wb.sheet(0).unwrap().shapes[0];
    assert_eq!(shape.kind, ShapeKind::WordArt, "Excel text-effect WordArt reads back as WordArt");
    assert_eq!(shape.format.three_d.as_ref().and_then(|td| td.format.extrusion_height), Some(8.0));
    assert!(shape.format.text_outline.is_some(), "the run outline is kept");
}

/// Reads a hand-written drawing part the way the Excel text-effect test does.
fn read_drawing(drawing: &str) -> Shape {
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#;
    let bytes = super::minimal(
        r#"<sheetData/><drawing r:id="rId1"/>"#,
        &[("xl/worksheets/_rels/sheet1.xml.rels", rels), ("xl/drawings/drawing1.xml", drawing)],
        "",
        "",
    );
    let (wb, _) = crate::read_xlsx(&bytes).unwrap();
    wb.sheet(0).unwrap().shapes[0].clone()
}

#[test]
fn a_transparent_text_box_with_3d_is_not_wordart() {
    // A text box with a transparent shape fill and a 3-D format has no text-effect evidence — no
    // run outline, no transparent run fill — so the sp3d fallback must leave it a text box
    // (#5184 review, "Transparent TextBox with 3-D format reopens as WordArt").
    let drawing = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="1828800" cy="571500"/><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="2" name="TextBox 1"/><xdr:cNvSpPr txBox="1"/></xdr:nvSpPr>
<xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="571500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln><a:scene3d><a:camera prst="orthographicFront"/><a:lightRig rig="flood" dir="t"/></a:scene3d><a:sp3d extrusionH="76200"/></xdr:spPr>
<xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US" sz="1100"/><a:t>label</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#;
    let shape = read_drawing(drawing);
    assert_eq!(shape.kind, ShapeKind::TextBox, "a transparent text box with 3-D stays a text box");
    assert_eq!(shape.format.tx_box, Some(true));
    assert!(shape.format.three_d.is_some(), "the 3-D format is still read");
}

#[test]
fn camera_fov_and_zoom_round_trip_in_drawingml_units() {
    // fov is an ST_FOVAngle (60000ths of a degree) and zoom an ST_PositivePercentage (100000 =
    // 100%); the model holds degrees and a ratio, which the command clamps and the renderers
    // pass through (#5184 review, "Camera fov and zoom use inconsistent units").
    let mut wb = Workbook::new();
    let mut shape = word_art(None);
    shape.format.three_d = Some(Shape3d {
        scene: Some(Scene3d {
            camera: Camera3d { preset: "perspectiveFront".into(), fov: Some(45.0), zoom: Some(1.5), rotation: None },
            ..Scene3d::default()
        }),
        ..Shape3d::default()
    });
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let bytes = crate::write_xlsx(&wb).unwrap();
    let xml = drawing_xml(&bytes);
    assert!(xml.contains("fov=\"2700000\""), "45° in 60000ths: {xml}");
    assert!(xml.contains("zoom=\"150000\""), "1.5 as 150000 (100000 = 100%): {xml}");
    let (back, _) = crate::read_xlsx(&bytes).unwrap();
    let scene = back.sheet(0).unwrap().shapes[0].format.three_d.as_ref().unwrap().scene.as_ref().unwrap();
    assert_eq!(scene.camera.fov, Some(45.0));
    assert_eq!(scene.camera.zoom, Some(1.5));
}

#[test]
fn negative_camera_rotation_writes_in_range_sphere_coordinates() {
    // ST_SphereCoords: each axis at least 0 and below 21_600_000, so -30° is written as its
    // equivalent 330° and a full turn as 0 (#5184 review, "Normalize rotations before writing
    // sphere coordinates").
    let mut wb = Workbook::new();
    let mut shape = word_art(None);
    shape.format.three_d = Some(Shape3d {
        scene: Some(Scene3d {
            camera: Camera3d { rotation: Some(Rotation3d { x: -30.0, y: 360.0, z: 0.0 }), ..Camera3d::default() },
            ..Scene3d::default()
        }),
        ..Shape3d::default()
    });
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let xml = drawing_xml(&crate::write_xlsx(&wb).unwrap());
    assert!(xml.contains("lat=\"19800000\""), "-30° is 330° in 60000ths: {xml}");
    assert!(xml.contains("lon=\"0\""), "360° wraps to 0: {xml}");
    for axis in ["lat", "lon", "rev"] {
        let v: i64 = xml
            .split(&format!("{axis}=\""))
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("{axis} written: {xml}"));
        assert!((0..21_600_000).contains(&v), "{axis}={v} in range");
    }
}

#[test]
fn backdrop_contents_survive_a_save_and_raw_markup_does_not() {
    let mut wb = Workbook::new();
    let mut shape = word_art(None);
    shape.format.three_d = Some(Shape3d {
        scene: Some(Scene3d {
            backdrop: Some("<a:anchor x=\"100\" y=\"200\" z=\"0\"/><a:norm dx=\"0\" dy=\"0\" dz=\"1\"/><a:up dx=\"0\" dy=\"1\" dz=\"0\"/>".into()),
            ..Scene3d::default()
        }),
        ..Shape3d::default()
    });
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let xml = drawing_xml(&crate::write_xlsx(&wb).unwrap());
    assert!(xml.contains("<a:backdrop><a:anchor x=\"100\""), "the backdrop children are written: {xml}");
    let (back, _) = crate::read_xlsx(&crate::write_xlsx(&wb).unwrap()).unwrap();
    let backdrop = back.sheet(0).unwrap().shapes[0].format.three_d.as_ref().unwrap().scene.as_ref().unwrap().backdrop.clone();
    assert!(backdrop.as_deref().is_some_and(|b| b.contains("anchor") && b.contains("100")), "read back: {backdrop:?}");

    // A script can put anything in the model string; only structure the parser accepts is
    // written back, never the raw text.
    let mut evil = Workbook::new();
    let mut shape = word_art(None);
    shape.format.three_d = Some(Shape3d {
        scene: Some(Scene3d { backdrop: Some("</a:backdrop><a:evil x=\"1\"/>".into()), ..Scene3d::default() }),
        ..Shape3d::default()
    });
    evil.sheet_mut(0).unwrap().shapes.push(shape);
    let xml = drawing_xml(&crate::write_xlsx(&evil).unwrap());
    assert!(!xml.contains("evil"), "markup from the model string is dropped: {xml}");
    assert!(!xml.contains("<a:backdrop"), "an invalid backdrop is omitted, not written empty: {xml}");
}

#[test]
fn a_chosen_text_colour_survives_a_3d_wordart_save() {
    // The 3-D fill must stay transparent, but a colour written as alpha 0 solidFill reads back
    // as the text colour, where a bare noFill would drop it (#5184 review, "Preserve the selected
    // text color when writing 3-D WordArt").
    let mut wb = Workbook::new();
    let mut shape = word_art(Some(Shape3d { format: Sp3d { extrusion_height: Some(6.0), ..Default::default() }, scene: Some(Scene3d::default()) }));
    shape.format.text_color = Some(Color::Rgb(0x112233));
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let xml = drawing_xml(&crate::write_xlsx(&wb).unwrap());
    assert!(xml.contains("<a:srgbClr val=\"112233\"><a:alpha val=\"0\"/>"), "transparent fill keeps the colour: {xml}");
    let (back, _) = crate::read_xlsx(&crate::write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(back.sheet(0).unwrap().shapes[0].format.text_color, Some(Color::Rgb(0x112233)));
}

#[test]
fn the_depth_a_renderer_draws_is_the_depth_the_file_says() {
    // None renders as the 6 pt default, so the file says 76200 EMU (an absent extrusionH is
    // depth 0 to Excel); an explicit 0 writes 0 and reads back as 0 (#5184 review, "Missing
    // extrusion height is shown as 0 pt but rendered as 6 pt").
    for (stored, written, read_back) in [(None, "extrusionH=\"76200\"", Some(6.0)), (Some(0.0), "extrusionH=\"0\"", Some(0.0))] {
        let mut wb = Workbook::new();
        let shape = word_art(Some(Shape3d { format: Sp3d { extrusion_height: stored, ..Default::default() }, scene: None }));
        wb.sheet_mut(0).unwrap().shapes.push(shape);
        let xml = drawing_xml(&crate::write_xlsx(&wb).unwrap());
        assert!(xml.contains(written), "{stored:?} written as {written}: {xml}");
        let (back, _) = crate::read_xlsx(&crate::write_xlsx(&wb).unwrap()).unwrap();
        assert_eq!(back.sheet(0).unwrap().shapes[0].format.three_d.as_ref().and_then(|td| td.format.extrusion_height), read_back);
    }
}

#[test]
fn an_imported_sp3d_without_extrusion_h_keeps_zero_depth() {
    let drawing = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="1828800" cy="571500"/><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="2" name="WordArt 1"/><xdr:cNvSpPr/></xdr:nvSpPr>
<xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="571500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln><a:sp3d><a:bevelT w="50800" h="50800" prst="circle"/></a:sp3d></xdr:spPr>
<xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US" sz="1100"/><a:t>label</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#;
    let shape = read_drawing(drawing);
    assert_eq!(shape.format.three_d.as_ref().unwrap().format.extrusion_height, Some(0.0), "an absent depth means zero on import");
}

#[test]
fn a_backdrop_with_duplicate_attributes_is_not_written_back() {
    let mut wb = Workbook::new();
    let mut shape = word_art(None);
    shape.format.three_d = Some(Shape3d {
        scene: Some(Scene3d { backdrop: Some("<a:anchor x=\"1\" x=\"2\" y=\"0\" z=\"0\"/>".into()), ..Scene3d::default() }),
        ..Shape3d::default()
    });
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let xml = drawing_xml(&crate::write_xlsx(&wb).unwrap());
    assert!(!xml.contains("x=\"2\""), "duplicate attributes are rejected: {xml}");
    assert!(!xml.contains("<a:backdrop"), "the rejected backdrop is omitted, not written empty: {xml}");
}

#[test]
fn a_backdrop_with_a_repeated_child_is_not_written_back() {
    let mut wb = Workbook::new();
    let mut shape = word_art(None);
    shape.format.three_d = Some(Shape3d {
        scene: Some(Scene3d {
            backdrop: Some(
                "<a:anchor x=\"100\" y=\"200\" z=\"0\"/><a:anchor x=\"1\" y=\"2\" z=\"3\"/><a:norm dx=\"0\" dy=\"0\" dz=\"1\"/><a:up dx=\"0\" dy=\"1\" dz=\"0\"/>"
                    .into(),
            ),
            ..Scene3d::default()
        }),
        ..Shape3d::default()
    });
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let xml = drawing_xml(&crate::write_xlsx(&wb).unwrap());
    assert!(!xml.contains("<a:backdrop"), "a repeated child is rejected: {xml}");
}

#[test]
fn a_negative_z_coordinate_survives_a_save_and_reopen() {
    let mut wb = Workbook::new();
    let mut shape = word_art(None);
    shape.format.three_d = Some(Shape3d { format: Sp3d { z: Some(-10.0), ..Sp3d::default() }, ..Shape3d::default() });
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let bytes = crate::write_xlsx(&wb).unwrap();
    assert!(drawing_xml(&bytes).contains("z=\"-127000\""), "negative z is written signed");
    let (back, _) = crate::read_xlsx(&bytes).unwrap();
    assert_eq!(back.sheet(0).unwrap().shapes[0].format.three_d.as_ref().unwrap().format.z, Some(-10.0));
}

#[test]
fn an_empty_text_box_keeps_its_no_wrap_setting() {
    let mut wb = Workbook::new();
    let mut shape = word_art(None);
    shape.kind = ShapeKind::TextBox;
    shape.text = String::new();
    shape.format.no_wrap = true;
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let (back, _) = crate::read_xlsx(&crate::write_xlsx(&wb).unwrap()).unwrap();
    assert!(back.sheet(0).unwrap().shapes[0].format.no_wrap, "wrap=\"none\" survives an empty body");
}

#[test]
fn the_generated_wordart_outline_is_marked_and_clamped_z_stays_in_schema() {
    let mut wb = Workbook::new();
    let mut shape = word_art(Some(Shape3d { format: Sp3d { z: Some(2_147_483_648.0), ..Sp3d::default() }, ..Shape3d::default() }));
    shape.format.text_outline = None;
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let bytes = crate::write_xlsx(&wb).unwrap();
    let xml = drawing_xml(&bytes);
    assert!(xml.contains("z=\"27273042316900\""), "z clamps to the DrawingML coordinate bound: {xml}");
    let (back, _) = crate::read_xlsx(&bytes).unwrap();
    let fmt = &back.sheet(0).unwrap().shapes[0].format;
    assert_eq!(fmt.text_outline, Some((gridcraft_model::Color::Rgb(0x1F3864), 1.5)));
    assert!(fmt.generated_outline, "the generated outline is marked as generated");
}

#[test]
fn an_authored_outline_of_the_generated_colour_is_not_marked_generated() {
    let mut wb = Workbook::new();
    let mut shape = word_art(Some(Shape3d::default()));
    shape.format.text_outline = Some((gridcraft_model::Color::Rgb(0x1F3864), 1.5));
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let (back, _) = crate::read_xlsx(&crate::write_xlsx(&wb).unwrap()).unwrap();
    let fmt = &back.sheet(0).unwrap().shapes[0].format;
    assert_eq!(fmt.text_outline, Some((gridcraft_model::Color::Rgb(0x1F3864), 1.5)));
    assert!(!fmt.generated_outline, "an authored outline with the same colour and width is not generated");
}

#[test]
fn a_later_runs_generated_marker_does_not_mark_an_authored_outline_generated() {
    // The first text-bearing run supplies the selected red outline; a later run's generated
    // marker must not mark that authored outline as generated (disabling 3-D would delete it).
    // The removal marker on that later run is still recovered.
    let drawing = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="1828800" cy="571500"/><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="2" name="WordArt 1"/><xdr:cNvSpPr txBox="1"/></xdr:nvSpPr>
<xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="571500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln><a:scene3d><a:camera prst="orthographicFront"/><a:lightRig rig="flood" dir="t"/></a:scene3d><a:sp3d extrusionH="101600"/></xdr:spPr>
<xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US" sz="2400"><a:ln w="19050"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:ln></a:rPr><a:t>RED</a:t></a:r><a:r><a:rPr lang="en-US" sz="2400"><a:extLst><a:ext uri="{6E4C1B0A-5A7D-4D2E-9E6B-3F1C2A8D7E10}"/><a:ext uri="{7B1D4E62-2C9A-4F83-A6D0-91E5C3B78F22}"/></a:extLst></a:rPr><a:t>MORE</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#;
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#;
    let bytes = super::minimal(
        r#"<sheetData/><drawing r:id="rId1"/>"#,
        &[("xl/worksheets/_rels/sheet1.xml.rels", rels), ("xl/drawings/drawing1.xml", drawing)],
        "",
        "",
    );
    let (wb, _) = crate::read_xlsx(&bytes).unwrap();
    let fmt = &wb.sheet(0).unwrap().shapes[0].format;
    assert_eq!(fmt.text_outline, Some((Color::Rgb(0xFF0000), 1.5)), "the first text-bearing run's authored outline is selected");
    assert!(!fmt.generated_outline, "a later run's generated marker does not mark the authored outline generated");
    assert!(fmt.outline_removed, "the removal marker is still recovered from any run's formatting");
}

#[test]
fn the_generated_outline_marker_survives_a_second_round_trip() {
    let mut wb = Workbook::new();
    let mut shape = word_art(Some(Shape3d::default()));
    shape.format.text_outline = None;
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let once = crate::write_xlsx(&wb).unwrap();
    let (wb2, _) = crate::read_xlsx(&once).unwrap();
    let twice = crate::write_xlsx(&wb2).unwrap();
    let (wb3, _) = crate::read_xlsx(&twice).unwrap();
    let fmt = &wb3.sheet(0).unwrap().shapes[0].format;
    assert!(fmt.generated_outline, "the second save keeps the provenance marker");
}

#[test]
fn explicit_outline_removal_survives_while_wordart_is_flat() {
    let mut wb = Workbook::new();
    let mut shape = word_art(None);
    shape.format.outline_removed = true;
    shape.format.text_outline = None;
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let bytes = crate::write_xlsx(&wb).unwrap();
    let (back, _) = crate::read_xlsx(&bytes).unwrap();
    let fmt = &back.sheet(0).unwrap().shapes[0].format;
    assert!(fmt.outline_removed, "the removal marker survives a flat save and reopen");
    assert!(fmt.text_outline.is_none(), "no outline was written for the removed outline");
    // Re-enabling 3-D after the round trip still respects the explicit removal.
    let mut round = back;
    round.sheet_mut(0).unwrap().shapes[0].format.three_d = Some(Shape3d::default());
    let xml = drawing_xml(&crate::write_xlsx(&round).unwrap());
    assert!(!xml.contains("1F3864"), "enabling 3-D does not regenerate the removed outline: {xml}");
}

#[test]
fn outline_removal_survives_newline_only_wordart() {
    let mut wb = Workbook::new();
    let mut shape = word_art(None);
    shape.text = "\n".into();
    shape.format.outline_removed = true;
    shape.format.text_outline = None;
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let (back, _) = crate::read_xlsx(&crate::write_xlsx(&wb).unwrap()).unwrap();
    let fmt = &back.sheet(0).unwrap().shapes[0].format;
    assert!(fmt.outline_removed, "the removal marker survives a newline-only body");
    let mut round = back;
    round.sheet_mut(0).unwrap().shapes[0].text = "A".into();
    round.sheet_mut(0).unwrap().shapes[0].format.three_d = Some(Shape3d::default());
    let xml = drawing_xml(&crate::write_xlsx(&round).unwrap());
    assert!(!xml.contains("1F3864"), "restoring visible text and 3-D keeps the outline removed: {xml}");
}

#[test]
fn outline_removed_3d_wordart_keeps_its_text_fill_visible() {
    let mut wb = Workbook::new();
    let mut shape = word_art(Some(Shape3d { format: Sp3d { extrusion_height: Some(0.0), ..Sp3d::default() }, scene: None }));
    shape.format.outline_removed = true;
    shape.format.text_outline = None;
    shape.format.text_color = Some(Color::Rgb(0x112233));
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let bytes = crate::write_xlsx(&wb).unwrap();
    let xml = drawing_xml(&bytes);
    assert!(!xml.contains("1F3864"), "the removed generated outline is not written: {xml}");
    assert!(xml.contains("srgbClr val=\"112233\""), "the configured text colour is filled: {xml}");
    assert!(!xml.contains("<a:alpha val=\"0\"/>"), "the text fill is not made transparent without an outline: {xml}");
    let (back, _) = crate::read_xlsx(&bytes).unwrap();
    let fmt = &back.sheet(0).unwrap().shapes[0].format;
    assert!(fmt.outline_removed);
    assert_eq!(fmt.text_outline, None);
}

#[test]
fn an_empty_run_still_reads_the_paragraph_end_mark() {
    let drawing = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="1828800" cy="571500"/><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="2" name="WordArt 1"/><xdr:cNvSpPr/></xdr:nvSpPr>
<xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="571500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr>
<xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t/></a:r><a:endParaRPr lang="en-US" b="1"/></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#;
    let shape = read_drawing(drawing);
    assert!(shape.format.bold, "a paragraph with no visible run content falls back to the paragraph-end mark");
}

#[test]
fn end_paragraph_formatting_is_not_applied_to_a_visible_run() {
    let drawing = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="1828800" cy="571500"/><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="2" name="WordArt 1"/><xdr:cNvSpPr/></xdr:nvSpPr>
<xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="571500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr>
<xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>A</a:t></a:r><a:endParaRPr lang="en-US" b="1"/></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#;
    let shape = read_drawing(drawing);
    assert!(!shape.format.bold, "the paragraph-end mark does not format the visible run");
}

#[test]
fn an_omitted_bevel_dimension_uses_the_six_point_default() {
    let drawing = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="1828800" cy="571500"/><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="2" name="WordArt 1"/><xdr:cNvSpPr/></xdr:nvSpPr>
<xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="571500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:sp3d><a:bevelT/></a:sp3d></xdr:spPr>
<xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US" sz="1100"/><a:t>label</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#;
    let shape = read_drawing(drawing);
    let bevel = shape.format.three_d.as_ref().unwrap().format.bevel_top.unwrap();
    assert_eq!(bevel.width, 6.0);
    assert_eq!(bevel.height, 6.0);
}

#[test]
fn a_nonfinite_camera_rotation_imports_as_zero() {
    let drawing = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="1828800" cy="571500"/><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="2" name="WordArt 1"/><xdr:cNvSpPr/></xdr:nvSpPr>
<xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="571500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:scene3d><a:camera prst="orthographicFront"><a:rot lat="1e99" lon="60000" rev="0"/></a:camera><a:lightRig rig="flood" dir="t"/></a:scene3d><a:sp3d/></xdr:spPr>
<xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US" sz="1100"/><a:t>label</a:t></a:r></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#;
    let shape = read_drawing(drawing);
    let rot = shape.format.three_d.as_ref().unwrap().scene.as_ref().unwrap().camera.rotation.as_ref().unwrap();
    assert!(rot.x.is_finite() && rot.x == 0.0, "a nonfinite lat falls back to zero: {}", rot.x);
    assert_eq!(rot.y, 1.0);
}

#[test]
fn a_backdrop_coordinate_outside_the_drawingml_range_is_rejected() {
    let mut wb = Workbook::new();
    let mut shape = word_art(None);
    shape.format.three_d = Some(Shape3d {
        scene: Some(Scene3d {
            backdrop: Some(
                "<a:anchor x=\"27273042316901\" y=\"0\" z=\"0\"/><a:norm dx=\"0\" dy=\"0\" dz=\"1\"/><a:up dx=\"0\" dy=\"1\" dz=\"0\"/>".into(),
            ),
            ..Scene3d::default()
        }),
        ..Shape3d::default()
    });
    wb.sheet_mut(0).unwrap().shapes.push(shape);
    let xml = drawing_xml(&crate::write_xlsx(&wb).unwrap());
    assert!(!xml.contains("<a:backdrop"), "an out-of-range coordinate is rejected: {xml}");
}

/// The sheet's drawing part as text, for asserting what was written.
fn drawing_xml(bytes: &[u8]) -> String {
    use std::io::Read as _;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut xml = String::new();
    archive.by_name("xl/drawings/drawing1.xml").unwrap().read_to_string(&mut xml).unwrap();
    xml
}
