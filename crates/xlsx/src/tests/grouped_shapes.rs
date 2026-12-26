//! #4697: grouped shapes (`xdr:grpSp`) are read onto the sheet through each group's child space,
//! and written back as groups.

use std::io::Read;
use std::sync::Arc;

use gridcraft_model::{Anchor, AnchorMode, Color, GroupMember, ObjectGroup, Shape, ShapeKind, Sheet, Workbook};

use super::{make_zip, minimal};
use crate::xml::{self, El};
use crate::{read_xlsx, write_xlsx};

const CHART: &str = "<c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"><c:chart><c:plotArea><c:lineChart>\
    <c:grouping val=\"standard\"/><c:ser><c:idx val=\"0\"/><c:order val=\"0\"/>\
    <c:val><c:numRef><c:f>Data!$A$1:$A$5</c:f></c:numRef></c:val></c:ser>\
    <c:axId val=\"1\"/><c:axId val=\"2\"/></c:lineChart><c:catAx><c:axId val=\"1\"/></c:catAx><c:valAx><c:axId val=\"2\"/></c:valAx>\
    </c:plotArea></c:chart></c:chartSpace>";

fn sp(id: u32, prst: &str, off: (i64, i64), ext: (i64, i64)) -> String {
    format!(
        r#"<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="{id}" name="Shape {id}"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="{prst}"><a:avLst/></a:prstGeom></xdr:spPr></xdr:sp>"#,
        off.0, off.1, ext.0, ext.1
    )
}

/// A group at 100,100 px, 400 × 200 px, whose child space is 8000 × 4000 units: a rectangle in
/// its top-left quarter, a chart in the top-right, a picture in the bottom-right, and in the
/// bottom-left a nested group (child space 100 × 100 from 10,10) holding an ellipse and a
/// connector side by side.
fn group_drawing() -> String {
    let nested = format!(
        r#"<xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="10" name="Inner"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr><xdr:grpSpPr><a:xfrm><a:off x="0" y="2000"/><a:ext cx="4000" cy="2000"/><a:chOff x="10" y="10"/><a:chExt cx="100" cy="100"/></a:xfrm></xdr:grpSpPr>{}<xdr:cxnSp><xdr:nvCxnSpPr><xdr:cNvPr id="12" name="Line"/><xdr:cNvCxnSpPr/></xdr:nvCxnSpPr><xdr:spPr><a:xfrm><a:off x="60" y="10"/><a:ext cx="50" cy="100"/></a:xfrm><a:prstGeom prst="line"><a:avLst/></a:prstGeom></xdr:spPr></xdr:cxnSp></xdr:grpSp>"#,
        sp(11, "ellipse", (10, 10), (50, 100))
    );
    format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
        <xdr:absoluteAnchor><xdr:pos x="952500" y="952500"/><xdr:ext cx="3810000" cy="1905000"/>
        <xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="2" name="Outer"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr>
        <xdr:grpSpPr><a:xfrm><a:off x="952500" y="952500"/><a:ext cx="3810000" cy="1905000"/><a:chOff x="0" y="0"/><a:chExt cx="8000" cy="4000"/></a:xfrm></xdr:grpSpPr>
        {}
        <xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="4" name="Chart"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="4000" y="0"/><a:ext cx="4000" cy="2000"/></xdr:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rIdChart"/></a:graphicData></a:graphic></xdr:graphicFrame>
        <xdr:pic><xdr:nvPicPr><xdr:cNvPr id="5" name="Logo" descr="logo"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rIdPic"/><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr><a:xfrm><a:off x="4000" y="2000"/><a:ext cx="4000" cy="2000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic>
        {nested}
        </xdr:grpSp><xdr:clientData/></xdr:absoluteAnchor></xdr:wsDr>"#,
        sp(3, "rect", (0, 0), (4000, 2000))
    )
}

fn package(drawing: &str) -> Vec<u8> {
    let sheet_rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdDraw" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#;
    let drawing_rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdChart" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart" Target="../charts/chart1.xml"/><Relationship Id="rIdPic" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/></Relationships>"#;
    minimal(
        r#"<sheetData/><drawing r:id="rIdDraw"/>"#,
        &[
            ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels),
            ("xl/drawings/drawing1.xml", drawing),
            ("xl/drawings/_rels/drawing1.xml.rels", drawing_rels),
            ("xl/charts/chart1.xml", CHART),
            ("xl/media/image1.png", "picture bytes"),
        ],
        "",
        "",
    )
}

/// Left, top, width, height on the sheet in pixels.
fn frame(sheet: &Sheet, a: &Anchor) -> [f64; 4] {
    [sheet.col_left(a.cell.col) + f64::from(a.dx), sheet.row_top(a.cell.row) + f64::from(a.dy), f64::from(a.width), f64::from(a.height)]
}

fn near(a: [f64; 4], b: [f64; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01)
}

/// The frames of the rectangle, chart, picture, ellipse and connector, in that order.
fn frames(sheet: &Sheet) -> [[f64; 4]; 5] {
    let shape = |k: ShapeKind| frame(sheet, &sheet.shapes.iter().find(|s| s.kind == k).unwrap().anchor);
    [
        shape(ShapeKind::Rectangle),
        frame(sheet, &sheet.charts[0].anchor),
        frame(sheet, &sheet.images[0].anchor),
        shape(ShapeKind::Ellipse),
        shape(ShapeKind::Line),
    ]
}

fn drawing_xml(bytes: Vec<u8>) -> El {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut drawing = String::new();
    archive.by_name("xl/drawings/drawing1.xml").unwrap().read_to_string(&mut drawing).unwrap();
    xml::parse(drawing.as_bytes()).unwrap()
}

fn count(e: &El, name: &str) -> usize {
    usize::from(e.name == name) + e.children.iter().map(|c| count(c, name)).sum::<usize>()
}

#[test]
fn grouped_shapes_are_read_in_their_place_and_kept_as_groups() {
    let (wb, report) = read_xlsx(&package(&group_drawing())).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("group")), "{:?}", report.warnings);
    let sheet = wb.sheet(0).unwrap();
    assert_eq!((sheet.shapes.len(), sheet.charts.len(), sheet.images.len()), (3, 1, 1));

    // Each child lands where the group's child space puts it inside the group's frame.
    let [g_x, g_y, g_w, g_h] = [100.0, 100.0, 400.0, 200.0];
    let (half_w, half_h) = (g_w / 2.0, g_h / 2.0);
    let [rect, chart, pic, ellipse, line] = frames(sheet);
    assert!(near(rect, [g_x, g_y, half_w, half_h]), "top-left quarter: {rect:?}");
    assert!(near(chart, [g_x + half_w, g_y, half_w, half_h]), "top-right quarter: {chart:?}");
    assert!(near(pic, [g_x + half_w, g_y + half_h, half_w, half_h]), "bottom-right quarter: {pic:?}");
    // The nested group fills the bottom-left quarter; its children split it in two.
    assert!(near(ellipse, [g_x, g_y + half_h, half_w / 2.0, half_h]), "left half of the nested group: {ellipse:?}");
    assert!(near(line, [g_x + half_w / 2.0, g_y + half_h, half_w / 2.0, half_h]), "right half of the nested group: {line:?}");

    // The grouping is kept: the outer group lists the rectangle, chart and picture and the
    // nested group, which lists the ellipse and the connector.
    let id = |k: ShapeKind| sheet.shapes.iter().find(|s| s.kind == k).unwrap().id;
    assert_eq!(
        sheet.groups,
        vec![ObjectGroup {
            name: "Outer".into(),
            members: vec![
                GroupMember::Object(id(ShapeKind::Rectangle)),
                GroupMember::Object(sheet.charts[0].id),
                GroupMember::Object(sheet.images[0].id),
                GroupMember::Group(ObjectGroup {
                    name: "Inner".into(),
                    members: vec![GroupMember::Object(id(ShapeKind::Ellipse)), GroupMember::Object(id(ShapeKind::Line))]
                }),
            ],
        }]
    );
}

#[test]
fn a_saved_group_reads_back_in_the_same_place_and_grouping() {
    let (wb, _) = read_xlsx(&package(&group_drawing())).unwrap();
    let bytes = write_xlsx(&wb).unwrap();
    let root = drawing_xml(bytes.clone());
    assert_eq!(root.children.len(), 1, "one anchor holds the whole group");
    assert_eq!(count(&root, "grpSp"), 2, "the outer group and the nested one");

    let (again, report) = read_xlsx(&bytes).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("group")), "{:?}", report.warnings);
    let (before, after) = (wb.sheet(0).unwrap(), again.sheet(0).unwrap());
    for (a, b) in frames(before).into_iter().zip(frames(after)) {
        assert!(near(a, b), "{a:?} moved to {b:?}");
    }
    let shape = |g: &ObjectGroup| g.members.iter().map(|m| matches!(m, GroupMember::Group(_))).collect::<Vec<_>>();
    assert_eq!(after.groups.len(), 1);
    assert_eq!(shape(&after.groups[0]), shape(&before.groups[0]));
    assert_eq!(after.groups[0].object_ids().len(), 5);
}

#[test]
fn objects_outside_a_group_stay_outside_it_and_a_deleted_member_is_left_out() {
    let mut sheet = Sheet::new("Data");
    for (id, x) in [(1, 0.0), (2, 200.0), (3, 400.0)] {
        sheet.shapes.push(Shape {
            id,
            kind: ShapeKind::Rectangle,
            anchor: Anchor { dx: x, width: 100.0, height: 50.0, mode: AnchorMode::Absolute, ..Default::default() },
            fill: Color::Auto,
            line: Color::Auto,
            text: String::new(),
            format: Default::default(),
            rotation: 0.0,
            math: Default::default(),
        });
    }
    // Shape 9 was deleted; shape 3 was never in the group.
    sheet.groups.push(ObjectGroup { name: String::new(), members: vec![GroupMember::Object(1), GroupMember::Object(9), GroupMember::Object(2)] });
    let wb = Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() };
    let root = drawing_xml(write_xlsx(&wb).unwrap());
    assert_eq!(root.children.len(), 2, "the group and the lone shape");
    assert_eq!(count(&root, "grpSp"), 1);
    assert_eq!(count(&root.children[0], "sp"), 2, "the group holds the two shapes left of it");

    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let back = back.sheet(0).unwrap();
    assert_eq!(back.groups.len(), 1);
    assert_eq!(back.groups[0].object_ids().len(), 2);
    let lone = back.shapes.iter().find(|s| !back.groups[0].object_ids().contains(&s.id)).unwrap();
    assert!(frame(back, &lone.anchor)[0] > 300.0, "the shape outside the group is the one at 400 px");
}

#[test]
fn ink_in_a_group_stays_ink() {
    let mut sheet = Sheet::new("Data");
    let anchor = Anchor { dx: 50.0, dy: 30.0, width: 100.0, height: 50.0, mode: AnchorMode::Absolute, ..Default::default() };
    let shape = |id, kind, anchor: Anchor, text: &str| Shape {
        id,
        kind,
        anchor,
        fill: Color::Rgb(3 << 16),
        line: Color::Rgb(0xA12BCD),
        text: text.into(),
        format: Default::default(),
        rotation: 0.0,
        math: Default::default(),
    };
    sheet.shapes.push(shape(1, ShapeKind::Ink, anchor, "-10.0,5.0;50.0,40.0;90.0,10.0"));
    sheet.shapes.push(shape(2, ShapeKind::Rectangle, Anchor { dx: 300.0, ..anchor }, ""));
    sheet.groups.push(ObjectGroup { name: String::new(), members: vec![GroupMember::Object(1), GroupMember::Object(2)] });
    let wb = Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() };
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let back = back.sheet(0).unwrap();
    assert_eq!(back.groups[0].object_ids().len(), 2);
    let ink = back.shapes.iter().find(|s| s.kind == ShapeKind::Ink).expect("the stroke is still ink");
    assert!(near(frame(back, &ink.anchor), frame(wb.sheet(0).unwrap(), &anchor)), "in its place");
}

#[test]
fn groups_nested_too_deep_are_skipped_with_a_message() {
    let depth = 40;
    let mut inner = sp(1, "rect", (0, 0), (100, 100));
    for i in 0..depth {
        inner = format!(
            r#"<xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="{}" name="G"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr><xdr:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="100" cy="100"/><a:chOff x="0" y="0"/><a:chExt cx="100" cy="100"/></a:xfrm></xdr:grpSpPr>{inner}{}</xdr:grpSp>"#,
            i + 2,
            if i == depth - 1 { sp(99, "ellipse", (0, 0), (100, 100)) } else { String::new() }
        );
    }
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="952500" cy="952500"/>{inner}<xdr:clientData/></xdr:absoluteAnchor></xdr:wsDr>"#
    );
    let (wb, report) = read_xlsx(&package(&drawing)).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("nested")), "{:?}", report.warnings);
    let sheet = wb.sheet(0).unwrap();
    assert_eq!(sheet.shapes.len(), 1, "the outermost group's own shape is read, the deep one is not");
    assert_eq!(sheet.shapes[0].kind, ShapeKind::Ellipse);
}

fn rect(id: u32, anchor: Anchor) -> Shape {
    Shape {
        id,
        kind: ShapeKind::Rectangle,
        anchor,
        fill: Color::Auto,
        line: Color::Auto,
        text: String::new(),
        format: Default::default(),
        rotation: 0.0,
        math: Default::default(),
    }
}

#[test]
fn a_group_spanning_far_apart_rows_keeps_its_members_in_place() {
    let mut sheet = Sheet::new("Data");
    let near_top = Anchor { width: 100.0, height: 100.0, mode: AnchorMode::MoveAndSize, ..Default::default() };
    // Some 15,000,000 px down: further from the first member than one object can be large.
    let far_down = Anchor { cell: gridcraft_core::CellRef::new(750_000, 2), ..near_top };
    sheet.shapes.push(rect(1, near_top));
    sheet.shapes.push(rect(2, far_down));
    sheet.groups.push(ObjectGroup { name: String::new(), members: vec![GroupMember::Object(1), GroupMember::Object(2)] });
    let wb = Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() };
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let (before, after) = (wb.sheet(0).unwrap(), back.sheet(0).unwrap());
    assert_eq!(after.groups[0].object_ids().len(), 2);
    for (a, b) in before.shapes.iter().zip(&after.shapes) {
        let (a, b) = (frame(before, &a.anchor), frame(after, &b.anchor));
        assert!(near(a, b), "{a:?} moved to {b:?}");
    }
}

/// Another application can resize a group GridCraft saved: it changes the group's size and keeps
/// its child extent, so the members grow with it.
#[test]
fn ink_in_a_group_another_application_resized_stays_ink_and_grows() {
    let mut sheet = Sheet::new("Data");
    let anchor = Anchor { dx: 50.0, dy: 30.0, width: 100.0, height: 50.0, mode: AnchorMode::Absolute, ..Default::default() };
    sheet.shapes.push(Shape {
        id: 1,
        kind: ShapeKind::Ink,
        anchor,
        fill: Color::Rgb(3 << 16),
        line: Color::Rgb(0xA12BCD),
        text: "-10.0,5.0;50.0,40.0;90.0,10.0".into(),
        format: Default::default(),
        rotation: 0.0,
        math: Default::default(),
    });
    sheet.shapes.push(rect(2, Anchor { dx: 300.0, ..anchor }));
    sheet.groups.push(ObjectGroup { name: String::new(), members: vec![GroupMember::Object(1), GroupMember::Object(2)] });
    let wb = Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() };
    let bytes = write_xlsx(&wb).unwrap();

    // Halving the child extent makes every child unit two of the group's: the members double.
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..archive.len() {
        let mut f = archive.by_index(i).unwrap();
        let name = f.name().unwrap().to_string();
        let mut data = Vec::new();
        f.read_to_end(&mut data).unwrap();
        if name == "xl/drawings/drawing1.xml" {
            let xml = String::from_utf8(data).unwrap();
            let start = xml.find("<a:chExt").unwrap();
            let end = start + xml[start..].find("/>").unwrap() + 2;
            let ch = xml::parse(&xml.as_bytes()[start..end]).unwrap();
            let half = |k: &str| ch.attr(k).unwrap().parse::<i64>().unwrap() / 2;
            data = format!("{}<a:chExt cx=\"{}\" cy=\"{}\"/>{}", &xml[..start], half("cx"), half("cy"), &xml[end..]).into_bytes();
        }
        parts.push((name, data));
    }
    let parts: Vec<(&str, &[u8])> = parts.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    let (back, _) = read_xlsx(&make_zip(&parts)).unwrap();
    let back = back.sheet(0).unwrap();
    let ink = back.shapes.iter().find(|s| s.kind == ShapeKind::Ink).expect("the stroke is still ink");
    assert!(ink.anchor.width > 1.9 * anchor.width && ink.anchor.height > 1.9 * anchor.height, "it grew with the group: {:?}", ink.anchor);
}

fn one_anchor(anchor_open: &str, anchor_close: &str, group_body: &str) -> String {
    format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">{anchor_open}<xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="2" name="G"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr><xdr:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="952500" cy="952500"/><a:chOff x="0" y="0"/><a:chExt cx="952500" cy="952500"/></a:xfrm></xdr:grpSpPr>{group_body}</xdr:grpSp><xdr:clientData/>{anchor_close}</xdr:wsDr>"#
    )
}

#[test]
fn an_absolute_group_far_down_the_sheet_is_read_in_its_place() {
    // 15,000,000 px down: further than one object's size cap.
    let y = 15_000_000i64 * 9525;
    let drawing = one_anchor(
        &format!(r#"<xdr:absoluteAnchor><xdr:pos x="0" y="{y}"/><xdr:ext cx="952500" cy="952500"/>"#),
        "</xdr:absoluteAnchor>",
        &sp(3, "rect", (0, 0), (952500, 952500)),
    );
    let (wb, _) = read_xlsx(&package(&drawing)).unwrap();
    let sheet = wb.sheet(0).unwrap();
    let [_, top, _, _] = frame(sheet, &sheet.shapes[0].anchor);
    assert!((top - 15_000_000.0).abs() < 0.5, "at the group's place: {top}");
}

#[test]
fn objects_in_one_alternative_inside_a_group_keep_their_own_places() {
    // The choice has nothing GridCraft reads instead, so the fallback's two shapes are read.
    let body = format!(
        r#"<mc:AlternateContent><mc:Choice Requires="x"><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="3" name="C"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/></xdr:sp></mc:Choice><mc:Fallback>{}{}</mc:Fallback></mc:AlternateContent>"#,
        sp(4, "rect", (0, 0), (476250, 476250)),
        sp(5, "ellipse", (476250, 476250), (476250, 476250))
    );
    let drawing = one_anchor(r#"<xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="952500" cy="952500"/>"#, "</xdr:absoluteAnchor>", &body);
    let (wb, _) = read_xlsx(&package(&drawing)).unwrap();
    let sheet = wb.sheet(0).unwrap();
    let at = |k: ShapeKind| frame(sheet, &sheet.shapes.iter().find(|s| s.kind == k).unwrap().anchor);
    let (r, e) = (at(ShapeKind::Rectangle), at(ShapeKind::Ellipse));
    assert!(e[0] > r[0] + r[2] - 0.01 && e[1] > r[1] + r[3] - 0.01, "the ellipse is below and right of the rectangle: {r:?} {e:?}");
    assert_eq!(sheet.groups[0].object_ids().len(), 2);
}

#[test]
fn a_group_past_the_last_row_keeps_its_size_through_a_save() {
    // 40,000,000 px down: past the last row, so the saved markers carry it in their offsets.
    let y = 40_000_000i64 * 9525;
    let drawing = one_anchor(
        &format!(r#"<xdr:absoluteAnchor><xdr:pos x="0" y="{y}"/><xdr:ext cx="952500" cy="952500"/>"#),
        "</xdr:absoluteAnchor>",
        &sp(3, "rect", (0, 0), (952500, 952500)),
    );
    let (wb, _) = read_xlsx(&package(&drawing)).unwrap();
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let (before, after) = (wb.sheet(0).unwrap(), back.sheet(0).unwrap());
    let (a, b) = (frame(before, &before.shapes[0].anchor), frame(after, &after.shapes[0].anchor));
    assert!(near(a, b), "{a:?} moved to {b:?}");
}

#[test]
fn a_group_member_with_only_a_choice_is_read_and_an_empty_one_is_reported() {
    let body = format!(
        r#"<mc:AlternateContent><mc:Choice Requires="x">{}</mc:Choice></mc:AlternateContent><mc:AlternateContent><mc:Choice Requires="x"/></mc:AlternateContent>"#,
        sp(4, "ellipse", (0, 0), (476250, 476250))
    );
    let drawing = one_anchor(r#"<xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="952500" cy="952500"/>"#, "</xdr:absoluteAnchor>", &body);
    let (wb, report) = read_xlsx(&package(&drawing)).unwrap();
    let sheet = wb.sheet(0).unwrap();
    assert!(sheet.shapes.iter().any(|s| s.kind == ShapeKind::Ellipse), "the choice's shape is read");
    assert_eq!(sheet.groups[0].object_ids().len(), 1);
    assert!(report.warnings.iter().any(|w| w.contains("no content")), "{:?}", report.warnings);
}

fn saved_and_read(sheet: Sheet) -> (Workbook, Workbook) {
    let wb = Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() };
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    (wb, back)
}

fn pair(a: Anchor, b: Anchor) -> Sheet {
    let mut sheet = Sheet::new("Data");
    sheet.shapes.push(rect(1, a));
    sheet.shapes.push(Shape { kind: ShapeKind::Ellipse, ..rect(2, b) });
    sheet.groups.push(ObjectGroup { name: String::new(), members: vec![GroupMember::Object(1), GroupMember::Object(2)] });
    sheet
}

#[test]
fn members_moving_with_the_cells_differently_each_keep_their_way() {
    let a = Anchor { dx: 10.0, dy: 10.0, width: 50.0, height: 50.0, mode: AnchorMode::MoveOnly, ..Default::default() };
    let b = Anchor { dx: 100.0, mode: AnchorMode::Absolute, ..a };
    let (_, back) = saved_and_read(pair(a, b));
    let modes: Vec<AnchorMode> = back.sheet(0).unwrap().shapes.iter().map(|s| s.anchor.mode).collect();
    assert!(modes.contains(&AnchorMode::MoveOnly) && modes.contains(&AnchorMode::Absolute), "{modes:?}");
}

#[test]
fn a_member_brought_forward_stays_in_front_after_a_save() {
    let a = Anchor { dx: 10.0, dy: 10.0, width: 50.0, height: 50.0, mode: AnchorMode::Absolute, ..Default::default() };
    let mut sheet = pair(a, Anchor { dx: 30.0, ..a });
    // Bring Forward on the rectangle: the sheet's order changes, the group's list does not.
    sheet.shapes.swap(0, 1);
    let (_, back) = saved_and_read(sheet);
    let kinds: Vec<ShapeKind> = back.sheet(0).unwrap().shapes.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [ShapeKind::Ellipse, ShapeKind::Rectangle], "the rectangle is still in front");
}

#[test]
fn a_member_moved_past_the_sheet_edge_leaves_the_others_in_place() {
    let inside = Anchor { dx: 100.0, dy: 100.0, width: 50.0, height: 50.0, mode: AnchorMode::Absolute, ..Default::default() };
    let past = Anchor { dx: -40.0, dy: -30.0, ..inside };
    let (wb, back) = saved_and_read(pair(past, inside));
    let (before, after) = (wb.sheet(0).unwrap(), back.sheet(0).unwrap());
    let at = |s: &Sheet| frame(s, &s.shapes.iter().find(|x| x.kind == ShapeKind::Ellipse).unwrap().anchor);
    assert!(near(at(before), at(after)), "{:?} moved to {:?}", at(before), at(after));
}
