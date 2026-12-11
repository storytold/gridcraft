//! An original synthetic drawing that exercises explicit and inherited shape outlines.

use std::fmt::Write as _;
use std::io::{Cursor, Read};

use gridcraft_model::{Color, ShapeKind, Workbook};

use super::minimal;
use crate::{read_xlsx, write_xlsx};

const THEME: &str = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Outline test">
    <a:themeElements>
        <a:clrScheme name="Test"><a:accent1><a:srgbClr val="4472C4"/></a:accent1></a:clrScheme>
        <a:fmtScheme name="Test">
            <a:lnStyleLst>
                <a:ln w="3810"><a:solidFill><a:srgbClr val="1A2837"/></a:solidFill></a:ln>
                <a:ln w="12700" cap="flat" cmpd="sng" algn="ctr">
                    <a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/>
                </a:ln>
                <a:ln w="31750"><a:solidFill><a:srgbClr val="226644"/></a:solidFill></a:ln>
            </a:lnStyleLst>
        </a:fmtScheme>
    </a:themeElements>
</a:theme>"#;

fn fixture(shapes: &[(Option<u32>, &str)]) -> Vec<u8> {
    let mut drawing = String::from(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">"#,
    );
    for (i, &(reference, explicit)) in shapes.iter().enumerate() {
        let row = i * 3;
        let end_row = row + 2;
        let style = reference
            .map(|idx| {
                format!(
                    r#"<xdr:style><a:lnRef idx="{idx}"><a:schemeClr val="accent1"><a:shade val="15000"/></a:schemeClr></a:lnRef>
            <a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef>
            <a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></xdr:style>"#,
                )
            })
            .unwrap_or_default();
        let _ = write!(
            drawing,
            r#"<xdr:twoCellAnchor>
            <xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from>
            <xdr:to><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{end_row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>
            <xdr:sp><xdr:nvSpPr><xdr:cNvPr id="{}" name="Oval {}"/><xdr:cNvSpPr/></xdr:nvSpPr>
            <xdr:spPr><a:prstGeom prst="ellipse"><a:avLst/></a:prstGeom><a:noFill/>{explicit}</xdr:spPr>
            {style}
            </xdr:sp><xdr:clientData/></xdr:twoCellAnchor>"#,
            i + 1,
            i + 1,
        );
    }
    drawing.push_str("</xdr:wsDr>");
    let draw_rel = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdDraw" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#;
    let theme_rel =
        r#"<Relationship Id="rIdTheme" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="theme/theme1.xml"/>"#;
    minimal(
        r#"<sheetData/><drawing r:id="rIdDraw"/>"#,
        &[("xl/worksheets/_rels/sheet1.xml.rels", draw_rel), ("xl/drawings/drawing1.xml", &drawing), ("xl/theme/theme1.xml", THEME)],
        theme_rel,
        "",
    )
}

fn assert_shapes(wb: &Workbook) {
    let shapes = &wb.sheet(0).unwrap().shapes;
    assert_eq!(shapes.len(), 5);
    for (shape, (rgb, points)) in shapes.iter().zip([
        (Some(0x172C51), Some(1.0)),
        (Some(0xB04020), Some(1.5)),
        (None, None),
        (Some(0x226644), Some(2.5)),
        (Some(0x172C51), Some(2.0)),
    ]) {
        assert_eq!(shape.kind, ShapeKind::Ellipse);
        assert_eq!(shape.fill, Color::Auto);
        assert!(shape.format.no_fill);
        assert_eq!(shape.line, rgb.map_or(Color::Auto, Color::Rgb));
        assert_eq!(shape.format.no_line, rgb.is_none());
        assert_eq!(shape.format.stroke_width_pt(), points);
    }
}

fn saved_drawing(bytes: &[u8]) -> crate::xml::El {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut drawing = Vec::new();
    archive.by_name("xl/drawings/drawing1.xml").unwrap().read_to_end(&mut drawing).unwrap();
    crate::xml::parse(&drawing).unwrap()
}

#[test]
fn theme_outline_shade_and_width_survive_xlsx_save() {
    let bytes = fixture(&[
        (Some(2), ""),
        (Some(2), r#"<a:ln w="19050"><a:solidFill><a:srgbClr val="B04020"/></a:solidFill></a:ln>"#),
        (Some(2), "<a:ln><a:noFill/></a:ln>"),
        (Some(3), ""),
        (Some(2), r#"<a:ln w="25400"/>"#),
    ]);
    let (wb, _) = read_xlsx(&bytes).unwrap();
    // #4472C4 at a 15% linear-light shade rounds to #172C51.
    assert_shapes(&wb);
    let bytes = write_xlsx(&wb).unwrap();
    let root = saved_drawing(&bytes);
    let properties: Vec<_> = root.children.iter().filter_map(|anchor| anchor.path(&["sp", "spPr"])).collect();
    assert_eq!(properties.len(), 5);
    for (shape, (width, color)) in properties.into_iter().zip([
        (Some(12700), Some("172C51")),
        (Some(19050), Some("B04020")),
        (None, None),
        (Some(31750), Some("226644")),
        (Some(25400), Some("172C51")),
    ]) {
        assert!(shape.child("noFill").is_some(), "shape fill is explicit");
        assert!(shape.child("solidFill").is_none(), "outline color must not become the shape fill");
        let outline = shape.child("ln").unwrap();
        assert_eq!(outline.attr_u32("w"), width);
        assert_eq!(outline.path(&["solidFill", "srgbClr"]).and_then(|c| c.attr("val")), color);
        assert_eq!(outline.child("noFill").is_some(), color.is_none());
    }
    let (reopened, _) = read_xlsx(&bytes).unwrap();
    assert_shapes(&reopened);
}

#[test]
fn zero_line_reference_suppresses_only_the_inherited_outline() {
    let bytes = fixture(&[
        (Some(0), ""),
        (Some(0), r#"<a:ln w="25400"/>"#),
        (Some(0), r#"<a:ln w="19050"><a:solidFill><a:srgbClr val="B04020"/></a:solidFill></a:ln>"#),
        (Some(0), "<a:ln><a:noFill/></a:ln>"),
        (None, ""),
        (Some(4), ""),
    ]);
    let (wb, _) = read_xlsx(&bytes).unwrap();
    let saved = write_xlsx(&wb).unwrap();
    let (reopened, _) = read_xlsx(&saved).unwrap();
    let expected = [
        (Color::Auto, true, None),
        (Color::Auto, false, Some(2.0)),
        (Color::Rgb(0xB04020), false, Some(1.5)),
        (Color::Auto, true, None),
        (Color::Auto, false, None),
        (Color::Auto, false, None),
    ];
    for workbook in [&wb, &reopened] {
        let shapes = &workbook.sheet(0).unwrap().shapes;
        assert_eq!(shapes.len(), expected.len());
        for (shape, outline) in shapes.iter().zip(expected) {
            assert_eq!((shape.line, shape.format.no_line, shape.format.stroke_width_pt()), outline);
        }
    }

    let root = saved_drawing(&saved);
    let outline = root.children[0].path(&["sp", "spPr", "ln"]).unwrap();
    assert!(outline.child("noFill").is_some());
}

#[test]
fn width_only_outline_survives_xlsx_save_with_automatic_color() {
    let bytes = fixture(&[
        (None, r#"<a:ln w="25400"/>"#),
        (None, r#"<a:ln w="9525"/>"#),
        (
            None,
            r#"<a:ln w="25400"><a:gradFill><a:gsLst>
            <a:gs pos="0"><a:srgbClr val="112233"/></a:gs>
            <a:gs pos="100000"><a:srgbClr val="334455"/></a:gs>
            </a:gsLst><a:lin ang="0" scaled="0"/></a:gradFill></a:ln>"#,
        ),
    ]);
    let (wb, _) = read_xlsx(&bytes).unwrap();
    let saved = write_xlsx(&wb).unwrap();
    let root = saved_drawing(&saved);
    let properties: Vec<_> = root.children.iter().filter_map(|anchor| anchor.path(&["sp", "spPr"])).collect();
    assert_eq!(properties.len(), 3);
    for (shape, width) in properties.iter().zip([25400, 9525]) {
        assert!(shape.child("noFill").is_some());
        let line = shape.child("ln").unwrap();
        assert_eq!(line.attr_u32("w"), Some(width));
        assert!(line.children.is_empty(), "width-only outline must keep automatic color");
    }
    assert!(properties[2].child("ln").is_none(), "unsupported gradient must not become a solid outline");

    let (reopened, _) = read_xlsx(&saved).unwrap();
    for workbook in [&wb, &reopened] {
        let shapes = &workbook.sheet(0).unwrap().shapes;
        assert_eq!(shapes.len(), 3);
        for (shape, width) in shapes.iter().zip([Some(2.0), Some(0.75), None]) {
            assert_eq!(shape.kind, ShapeKind::Ellipse);
            assert!(shape.format.no_fill);
            assert!(!shape.format.no_line);
            assert_eq!(shape.line, Color::Auto);
            assert_eq!(shape.format.stroke_width_pt(), width);
        }
    }
}
