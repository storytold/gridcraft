//! Shapes with a custom geometry: without a path command there is nothing to paint.

use gridcraft_model::{Color, Shape, ShapeKind, Workbook};

use super::minimal;
use crate::{read_xlsx, write_xlsx};

const WHITE_WITH_BLACK_LINE: &str =
    r#"<a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill><a:ln w="9525"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln>"#;
const TRIANGLE: &str = r#"<a:path w="10" h="10"><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:lnTo><a:pt x="10" y="0"/></a:lnTo><a:lnTo><a:pt x="5" y="10"/></a:lnTo><a:close/></a:path>"#;

/// The shape read from a drawing that holds one custom geometry with these paths and this text.
fn read_shape(paths: &str, text: &str) -> Workbook {
    let body = if text.is_empty() {
        String::new()
    } else {
        format!("<xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></xdr:txBody>")
    };
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><xdr:oneCellAnchor>
        <xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>0</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="952500" cy="190500"/>
        <xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Freeform 1"/><xdr:cNvSpPr/></xdr:nvSpPr>
        <xdr:spPr><a:custGeom><a:avLst/>{paths}</a:custGeom>{WHITE_WITH_BLACK_LINE}</xdr:spPr>{body}</xdr:sp><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#
    );
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#;
    let bytes = minimal(
        r#"<sheetData/><drawing r:id="rId1"/>"#,
        &[("xl/worksheets/_rels/sheet1.xml.rels", rels), ("xl/drawings/drawing1.xml", &drawing)],
        "",
        "",
    );
    read_xlsx(&bytes).unwrap().0
}

fn only_shape(wb: &Workbook) -> &Shape {
    let [shape] = wb.sheet(0).unwrap().shapes.as_slice() else { panic!("one shape is read") };
    shape
}

/// Whether the renderers fill or outline the shape's box.
fn paints_a_box(wb: &Workbook) -> bool {
    let shape = only_shape(wb);
    shape.fill.resolve(&wb.theme).is_some() || !shape.format.no_line
}

#[test]
fn a_custom_shape_without_a_path_paints_no_box() {
    for paths in ["<a:pathLst/>", r#"<a:pathLst><a:path w="10" h="10"/><a:path/></a:pathLst>"#, ""] {
        for text in ["", "Approved"] {
            let wb = read_shape(paths, text);
            assert!(!paints_a_box(&wb), "{paths:?}: {:?}", only_shape(&wb));
            assert_eq!(only_shape(&wb).text, text, "the text still shows");
            // The saved file must not bring the box back, here or in another reader.
            let back = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap().0;
            assert!(!paints_a_box(&back) && only_shape(&back).format.no_fill, "{paths:?} after a save: {:?}", only_shape(&back));
            assert_eq!(only_shape(&back).text, text);
        }
    }
}

#[test]
fn a_custom_shape_with_a_path_keeps_its_fill_and_outline() {
    // An empty path beside one with commands doesn't make the shape empty.
    for paths in [format!("<a:pathLst>{TRIANGLE}</a:pathLst>"), format!("<a:pathLst><a:path/>{TRIANGLE}</a:pathLst>")] {
        let wb = read_shape(&paths, "");
        let shape = only_shape(&wb);
        assert_eq!((shape.kind, shape.fill, shape.line), (ShapeKind::Rectangle, Color::Rgb(0xFFFFFF), Color::Rgb(0)));
        assert!(!shape.format.no_fill && !shape.format.no_line);
    }
}
