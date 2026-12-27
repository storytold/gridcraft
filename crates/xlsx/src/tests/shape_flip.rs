//! DrawingML `a:xfrm` flips (`flipH`/`flipV`, ECMA-376 Part 1 §20.1.7.6) survive an XLSX save
//! and reopen.

use std::fmt::Write as _;
use std::io::{Cursor, Read};

use gridcraft_model::ShapeKind;

use super::minimal;
use crate::{read_xlsx, write_xlsx};

fn fixture(objects: &[&str]) -> Vec<u8> {
    let mut drawing = String::from(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">"#,
    );
    for (i, object) in objects.iter().enumerate() {
        let row = i * 3;
        let end_row = row + 2;
        let _ = write!(
            drawing,
            r#"<xdr:twoCellAnchor>
            <xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from>
            <xdr:to><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{end_row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>
            {object}<xdr:clientData/></xdr:twoCellAnchor>"#,
        );
    }
    drawing.push_str("</xdr:wsDr>");
    let draw_rel = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdDraw" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#;
    minimal(
        r#"<sheetData/><drawing r:id="rIdDraw"/>"#,
        &[("xl/worksheets/_rels/sheet1.xml.rels", draw_rel), ("xl/drawings/drawing1.xml", &drawing)],
        "",
        "",
    )
}

fn saved_drawing(bytes: &[u8]) -> crate::xml::El {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut drawing = Vec::new();
    archive.by_name("xl/drawings/drawing1.xml").unwrap().read_to_end(&mut drawing).unwrap();
    crate::xml::parse(&drawing).unwrap()
}

const ARROW_LINE: &str = r#"<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="1" name="Tick"/><xdr:cNvSpPr/></xdr:nvSpPr>
    <xdr:spPr><a:xfrm flipH="1" flipV="1"><a:off x="0" y="0"/><a:ext cx="95250" cy="95250"/></a:xfrm>
    <a:prstGeom prst="line"><a:avLst/></a:prstGeom>
    <a:ln><a:tailEnd type="triangle"/></a:ln></xdr:spPr></xdr:sp>"#;

const CONNECTOR: &str = r#"<xdr:cxnSp><xdr:nvCxnSpPr><xdr:cNvPr id="2" name="Connector 1"/><xdr:cNvCxnSpPr/></xdr:nvCxnSpPr>
    <xdr:spPr><a:xfrm flipH="true"><a:off x="0" y="0"/><a:ext cx="95250" cy="95250"/></a:xfrm>
    <a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom>
    <a:ln><a:tailEnd type="triangle"/></a:ln></xdr:spPr></xdr:cxnSp>"#;

const PLAIN_TRIANGLE: &str = r#"<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="3" name="Triangle 1"/><xdr:cNvSpPr/></xdr:nvSpPr>
    <xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="95250" cy="95250"/></a:xfrm>
    <a:prstGeom prst="triangle"><a:avLst/></a:prstGeom></xdr:spPr></xdr:sp>"#;

#[test]
fn xfrm_flip_attributes_survive_an_xlsx_round_trip() {
    let bytes = fixture(&[ARROW_LINE, CONNECTOR, PLAIN_TRIANGLE]);
    let (wb, _) = read_xlsx(&bytes).unwrap();
    let shapes = &wb.sheet(0).unwrap().shapes;
    assert_eq!(shapes.len(), 3);
    assert_eq!(shapes[0].kind, ShapeKind::Arrow);
    assert!(shapes[0].flip_h && shapes[0].flip_v, "flipH=\"1\" flipV=\"1\" are read");
    assert_eq!(shapes[1].kind, ShapeKind::Arrow);
    assert!(shapes[1].flip_h && !shapes[1].flip_v, "flipH=\"true\" is read from a connector's xfrm");
    assert_eq!(shapes[2].kind, ShapeKind::Triangle);
    assert!(!shapes[2].flip_h && !shapes[2].flip_v);

    let saved = write_xlsx(&wb).unwrap();
    let root = saved_drawing(&saved);
    let xfrms: Vec<_> = root.children.iter().filter_map(|anchor| anchor.path(&["sp", "spPr", "xfrm"])).collect();
    assert_eq!(xfrms.len(), 3);
    assert_eq!((xfrms[0].attr("flipH"), xfrms[0].attr("flipV")), (Some("1"), Some("1")));
    assert_eq!((xfrms[1].attr("flipH"), xfrms[1].attr("flipV")), (Some("1"), None));
    assert_eq!((xfrms[2].attr("flipH"), xfrms[2].attr("flipV")), (None, None), "unflipped shapes gain no flip attributes");

    let (reopened, _) = read_xlsx(&saved).unwrap();
    let back = &reopened.sheet(0).unwrap().shapes;
    assert_eq!(back.len(), 3);
    assert!(back[0].flip_h && back[0].flip_v);
    assert!(back[1].flip_h && !back[1].flip_v);
    assert!(!back[2].flip_h && !back[2].flip_v);
}
