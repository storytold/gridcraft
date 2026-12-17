//! 3-D chart parts: `c:view3D` with a `bar3DChart`, the chart area's `a:scene3d`/`a:sp3d`, the
//! depth axis and `c:shape` read into `Chart::three_d` and written back.

use gridcraft_model::{BevelPreset, ChartKind};

const FIXTURE: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">"#,
    "<c:chart>",
    r#"<c:view3D><c:rotX val="15"/><c:rotY val="20"/><c:depthPercent val="120"/><c:rAngAx val="0"/><c:perspective val="44"/></c:view3D>"#,
    r#"<c:floor><c:thickness val="0"/><c:spPr><a:noFill/><a:ln><a:noFill/></a:ln></c:spPr></c:floor>"#,
    r#"<c:sideWall><c:thickness val="0"/><c:spPr><a:noFill/><a:ln><a:noFill/></a:ln></c:spPr></c:sideWall>"#,
    r#"<c:backWall><c:thickness val="0"/><c:spPr><a:noFill/><a:ln><a:noFill/></a:ln></c:spPr></c:backWall>"#,
    "<c:plotArea><c:layout/><c:bar3DChart><c:barDir val=\"col\"/><c:grouping val=\"clustered\"/><c:varyColors val=\"0\"/>",
    r#"<c:ser><c:idx val="0"/><c:order val="0"/><c:tx><c:strRef><c:f>Data!$B$1</c:f></c:strRef></c:tx>"#,
    r#"<c:cat><c:strRef><c:f>Data!$A$2:$A$4</c:f></c:strRef></c:cat>"#,
    r#"<c:val><c:numRef><c:f>Data!$B$2:$B$4</c:f></c:numRef></c:val></c:ser>"#,
    "<c:gapWidth val=\"150\"/><c:gapDepth val=\"150\"/><c:shape val=\"cylinder\"/>",
    r#"<c:axId val="1"/><c:axId val="2"/><c:axId val="5"/></c:bar3DChart>"#,
    r#"<c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx>"#,
    r#"<c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx>"#,
    r#"<c:serAx><c:axId val="5"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:serAx>"#,
    "</c:plotArea></c:chart>",
    "<c:spPr><a:noFill/><a:ln><a:noFill/></a:ln>",
    r#"<a:scene3d><a:camera prst="orthographicFront"><a:rot lat="0" lon="1200000" rev="0"/></a:camera>"#,
    r#"<a:lightRig rig="flood" dir="t"><a:rot lat="0" lon="0" rev="1200000"/></a:lightRig></a:scene3d>"#,
    r#"<a:sp3d prstMaterial="legacyMetal" extrusionH="12700" contourW="9525" z="0">"#,
    r#"<a:bevelT w="50800" h="50800" prst="circle"/><a:bevelB w="25400" h="25400" prst="cross"/>"#,
    "</a:sp3d></c:spPr></c:chartSpace>",
);

#[test]
fn reads_excel_3d_view_scene_and_shape() {
    let root = crate::xml::parse(FIXTURE.as_bytes()).unwrap();
    let (ch, _) = crate::chart::read_chart(&root).unwrap();
    assert_eq!(ch.kind, ChartKind::ColumnClustered);
    let td = ch.three_d.as_ref().expect("a 3-D chart part gains a view");
    assert_eq!(td.view.rot_x, 15);
    assert_eq!(td.view.rot_y, 20);
    assert_eq!(td.view.depth_percent, 120);
    assert!(!td.view.right_angle_axes);
    assert_eq!(td.view.perspective, Some(44));
    assert_eq!(td.bar_shape, "cylinder");

    let scene = td.scene.as_ref().unwrap();
    assert_eq!(scene.camera.preset, "orthographicFront");
    assert_eq!(scene.light.rig, "flood");
    assert_eq!(scene.light.direction, "t");
    assert_eq!(scene.camera.rotation.unwrap().y, 20.0);

    let format = td.format.as_ref().unwrap();
    assert_eq!(format.material.as_deref(), Some("legacyMetal"));
    let top = format.bevel_top.unwrap();
    assert_eq!(top.width, 4.0);
    assert_eq!(top.height, 4.0);
    assert_eq!(top.preset, BevelPreset::Circle);
    let bottom = format.bevel_bottom.unwrap();
    assert_eq!(bottom.width, 2.0);
    assert_eq!(bottom.height, 2.0);
    assert_eq!(bottom.preset, BevelPreset::Cross);
    assert_eq!(format.extrusion_height, Some(1.0));
    assert_eq!(format.contour_width, Some(0.75));
}

#[test]
fn writes_back_the_3d_group_and_chart_properties() {
    let root = crate::xml::parse(FIXTURE.as_bytes()).unwrap();
    let (ch, _) = crate::chart::read_chart(&root).unwrap();
    let xml = crate::chart::write_chart(&gridcraft_model::Workbook::new(), 0, &ch, "Book1");
    for tag in [
        "<c:view3D>",
        "<c:bar3DChart>",
        "<c:shape val=\"cylinder\"/>",
        "<c:serAx>",
        "<a:scene3d>",
        "prstMaterial=\"legacyMetal\"",
        "<a:bevelT w=\"50800\" h=\"50800\" prst=\"circle\"/>",
        "<a:bevelB w=\"25400\" h=\"25400\" prst=\"cross\"/>",
    ] {
        assert!(xml.contains(tag), "missing {tag} in\n{xml}");
    }
    let back = crate::chart::read_chart(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(back.three_d, ch.three_d);
}

#[test]
fn a_3d_group_without_view3d_still_gets_the_default_view() {
    let xml = FIXTURE.replace(
        r#"<c:view3D><c:rotX val="15"/><c:rotY val="20"/><c:depthPercent val="120"/><c:rAngAx val="0"/><c:perspective val="44"/></c:view3D>"#,
        "",
    );
    let root = crate::xml::parse(xml.as_bytes()).unwrap();
    let (ch, _) = crate::chart::read_chart(&root).unwrap();
    let td = ch.three_d.expect("bar3DChart alone marks the chart three-dimensional");
    assert_eq!((td.view.rot_x, td.view.rot_y, td.view.depth_percent), (15, 20, 100));
    assert!(td.view.right_angle_axes);
    assert_eq!(td.view.perspective, None);
}

#[test]
fn native_pyramid_to_max_shape_round_trips() {
    let xml = FIXTURE.replace(r#"<c:shape val="cylinder"/>"#, r#"<c:shape val="pyramidToMax"/>"#);
    let root = crate::xml::parse(xml.as_bytes()).unwrap();
    let (ch, _) = crate::chart::read_chart(&root).unwrap();
    assert_eq!(ch.three_d.as_ref().map(|t| t.bar_shape.as_str()), Some("pyramidToMax"));
    let written = crate::chart::write_chart(&gridcraft_model::Workbook::new(), 0, &ch, "Book1");
    assert!(written.contains(r#"<c:shape val="pyramidToMax"/>"#), "missing native shape in\n{written}");
    let back = crate::chart::read_chart(&crate::xml::parse(written.as_bytes()).unwrap()).unwrap().0;
    assert_eq!(back.three_d, ch.three_d);
}

#[test]
fn bar3d_gap_width_and_overlap_round_trip() {
    let root = crate::xml::parse(FIXTURE.as_bytes()).unwrap();
    let (mut ch, _) = crate::chart::read_chart(&root).unwrap();
    ch.format.gap_width = Some(80.0);
    ch.format.overlap = Some(50.0);
    let xml = crate::chart::write_chart(&gridcraft_model::Workbook::new(), 0, &ch, "Book1");
    assert!(xml.contains(r#"<c:gapWidth val="80"/><c:gapDepth val="150"/><c:shape val="cylinder"/>"#), "{xml}");
    assert!(!xml.contains("<c:overlap"), "CT_Bar3DChart has no overlap element: {xml}");
    let parsed = crate::xml::parse(xml.as_bytes()).unwrap();
    let stored = crate::chart::read_custom_format(&parsed).expect("the GridCraft format extension");
    assert_eq!(stored.overlap, Some(50.0), "3-D overlap stays in the extension");
    let back = crate::chart::read_chart(&parsed).unwrap().0;
    assert_eq!(back.format.gap_width, Some(80.0));
    assert_eq!(back.format.overlap, Some(50.0));
}

#[test]
fn horizontal_bar3d_disp_units_import_into_the_value_axis_role() {
    let xml = FIXTURE
        .replace(r#"<c:barDir val="col"/>"#, r#"<c:barDir val="bar"/>"#)
        .replace(
            r#"<c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx>"#,
            r#"<c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:dispUnits><c:builtInUnit val="thousands"/><c:dispUnitsLbl/></c:dispUnits><c:crossAx val="1"/></c:valAx>"#,
        );
    let (ch, _) = crate::chart::read_chart(&crate::xml::parse(xml.as_bytes()).unwrap()).unwrap();
    assert_eq!(ch.kind, ChartKind::BarClustered);
    assert_eq!(ch.format.y_axis.display_unit, Some(1000.0), "the bottom value axis keeps the y role");
    assert!(ch.format.y_axis.display_unit_label);
    assert_eq!(ch.format.x_axis.display_unit, None, "the left category axis has no value units");
}

#[test]
fn fractional_camera_zoom_writes_an_integer() {
    let root = crate::xml::parse(FIXTURE.as_bytes()).unwrap();
    let (mut ch, _) = crate::chart::read_chart(&root).unwrap();
    ch.three_d.as_mut().unwrap().scene.as_mut().unwrap().camera.zoom = Some(1.1);
    let xml = crate::chart::write_chart(&gridcraft_model::Workbook::new(), 0, &ch, "Book1");
    let zoom = xml.split("zoom=\"").nth(1).and_then(|rest| rest.split('"').next());
    assert_eq!(zoom, Some("110000"), "a:camera@zoom must be integer thousandths of a percent");
}
