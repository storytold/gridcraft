//! Text boxes and shapes keep their paragraphs' right-to-left direction (`a:pPr rtl`).

use std::io::Read;
use std::sync::Arc;

use gridcraft_model::{Anchor, Color, Shape, ShapeFormat, ShapeKind, ShapeTextAlign, Sheet, Workbook};

use super::minimal;
use crate::{read_xlsx, write_xlsx};

const ARABIC_TEXT_BOX: &str = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>
<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="2" name="TextBox 1"/><xdr:cNvSpPr txBox="1"/></xdr:nvSpPr>
<xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="571500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr>
<xdr:txBody><a:bodyPr vertOverflow="clip" wrap="square" rtlCol="0" anchor="t"/><a:lstStyle/>
<a:p><a:pPr algn="r" rtl="1"/><a:r><a:rPr lang="ar-SA" sz="1100"/><a:t>مرحبا بالعالم</a:t></a:r></a:p>
</xdr:txBody></xdr:sp><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#;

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

fn written_drawing(wb: &Workbook) -> String {
    let bytes = write_xlsx(wb).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut drawing = String::new();
    archive.by_name("xl/drawings/drawing1.xml").unwrap().read_to_string(&mut drawing).unwrap();
    drawing
}

fn text_box(text: &str, format: ShapeFormat) -> Workbook {
    let mut sheet = Sheet::new("Sheet1");
    sheet.shapes.push(Shape {
        id: 1,
        kind: ShapeKind::TextBox,
        anchor: Anchor { width: 120.0, height: 40.0, ..Default::default() },
        fill: Color::Auto,
        line: Color::Auto,
        text: text.into(),
        format,
        rotation: 0.0,
        math: Default::default(),
    });
    Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() }
}

#[test]
fn shape_text_keeps_right_to_left_paragraphs() {
    let wb = read_drawing(ARABIC_TEXT_BOX);
    let shape = &wb.sheet(0).unwrap().shapes[0];
    assert_eq!(shape.text, "مرحبا بالعالم");
    assert!(shape.format.rtl, "rtl=\"1\" on the first paragraph is read");
    assert_eq!(shape.format.align, Some(ShapeTextAlign::Right));

    let xml = written_drawing(&wb);
    assert!(xml.contains(r#"<a:pPr algn="r" rtl="1"/>"#), "saved paragraph keeps rtl: {xml}");

    let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let after = &reopened.sheet(0).unwrap().shapes[0];
    assert!(after.format.rtl);
    assert_eq!(after.format.align, Some(ShapeTextAlign::Right));
    assert_eq!(after.text, "مرحبا بالعالم");

    let xml = written_drawing(&text_box("سطر\nآخر", ShapeFormat { rtl: true, ..Default::default() }));
    assert_eq!(xml.matches(r#"<a:pPr rtl="1"/>"#).count(), 2, "every paragraph is right-to-left without an alignment: {xml}");
}

#[test]
fn shape_text_without_rtl_writes_unchanged_ppr() {
    let wb = read_drawing(&ARABIC_TEXT_BOX.replace(r#" rtl="1""#, ""));
    assert!(!wb.sheet(0).unwrap().shapes[0].format.rtl);
    let wb = read_drawing(&ARABIC_TEXT_BOX.replace(r#" rtl="1""#, r#" rtl="0""#));
    assert!(!wb.sheet(0).unwrap().shapes[0].format.rtl);

    let xml = written_drawing(&text_box("left\nto right", ShapeFormat { align: Some(ShapeTextAlign::Right), ..Default::default() }));
    assert_eq!(xml.matches(r#"<a:pPr algn="r"/>"#).count(), 2, "{xml}");
    assert!(!xml.contains("rtl=\"1\""), "{xml}");

    let xml = written_drawing(&text_box("plain", ShapeFormat::default()));
    assert!(!xml.contains("<a:pPr"), "no paragraph properties without alignment or direction: {xml}");
}

#[test]
fn a_rotation_that_is_not_a_finite_number_reads_as_zero() {
    for rot in ["NaN", "inf", "-inf"] {
        let wb = read_drawing(&ARABIC_TEXT_BOX.replace("<a:xfrm>", &format!("<a:xfrm rot=\"{rot}\">")));
        assert_eq!(wb.sheet(0).unwrap().shapes[0].rotation, 0.0, "rot={rot}");
    }
}

#[test]
fn word_art_keeps_right_to_left_paragraphs() {
    let mut wb = text_box("مرحبا\nبالعالم", ShapeFormat { rtl: true, align: Some(ShapeTextAlign::Right), ..Default::default() });
    wb.sheet_mut(0).unwrap().shapes[0].kind = ShapeKind::WordArt;
    let xml = written_drawing(&wb);
    assert!(xml.contains(r#"<a:prstTxWarp prst="textNoShape">"#));
    assert_eq!(xml.matches(r#"<a:pPr algn="r" rtl="1"/>"#).count(), 2);
    let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let shape = &reopened.sheet(0).unwrap().shapes[0];
    assert_eq!(shape.kind, ShapeKind::WordArt);
    assert!(shape.format.rtl);
    assert_eq!(shape.format.align, Some(ShapeTextAlign::Right));
    assert_eq!(shape.text, "مرحبا\nبالعالم");
}

#[test]
fn word_art_with_empty_text_keeps_its_kind() {
    let mut wb = text_box("", ShapeFormat::default());
    wb.sheet_mut(0).unwrap().shapes[0].kind = ShapeKind::WordArt;
    let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(reopened.sheet(0).unwrap().shapes[0].kind, ShapeKind::WordArt);
}

#[test]
fn a_text_warp_on_a_filled_ellipse_does_not_make_it_word_art() {
    let drawing = ARABIC_TEXT_BOX
        .replace(r#"<xdr:cNvSpPr txBox="1"/>"#, "<xdr:cNvSpPr/>")
        .replace(r#"prst="rect""#, r#"prst="ellipse""#)
        .replace(r#"anchor="t"/>"#, r#"anchor="t"><a:prstTxWarp prst="textTriangle"><a:avLst/></a:prstTxWarp></a:bodyPr>"#);
    let wb = read_drawing(&drawing);
    assert_eq!(wb.sheet(0).unwrap().shapes[0].kind, ShapeKind::Ellipse);
}

/// `textNoShape` is the standard "no text warp" value, so on its own it does not make an ordinary
/// shape WordArt: a filled ellipse that carries it reads and saves as the same filled ellipse.
#[test]
fn an_explicit_no_warp_on_a_filled_ellipse_stays_an_ellipse() {
    let drawing = ARABIC_TEXT_BOX
        .replace(r#"<xdr:cNvSpPr txBox="1"/>"#, "<xdr:cNvSpPr/>")
        .replace(
            r#"<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#,
            r#"<a:prstGeom prst="ellipse"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#,
        )
        .replace(r#"anchor="t"/>"#, r#"anchor="t"><a:prstTxWarp prst="textNoShape"><a:avLst/></a:prstTxWarp></a:bodyPr>"#);
    let wb = read_drawing(&drawing);
    let shape = &wb.sheet(0).unwrap().shapes[0];
    assert_eq!(shape.kind, ShapeKind::Ellipse);
    assert_eq!(shape.fill, Color::Rgb(0xFF0000));
    let xml = written_drawing(&wb);
    assert!(xml.contains(r#"<a:prstGeom prst="ellipse">"#), "{xml}");
    assert!(xml.contains(r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#), "{xml}");
    assert!(!xml.contains(r#"txBox="1""#), "{xml}");
    let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(reopened.sheet(0).unwrap().shapes[0].kind, ShapeKind::Ellipse);
    // The same warp on a filled rectangle that is not a text box keeps it a rectangle too.
    let rect = drawing.replace(r#"prst="ellipse""#, r#"prst="rect""#);
    assert_eq!(read_drawing(&rect).sheet(0).unwrap().shapes[0].kind, ShapeKind::Rectangle);
    // WordArt as written (a text box) or as a fill-less, line-less rectangle still reads as WordArt.
    let text_box = ARABIC_TEXT_BOX.replace(r#"anchor="t"/>"#, r#"anchor="t"><a:prstTxWarp prst="textNoShape"><a:avLst/></a:prstTxWarp></a:bodyPr>"#);
    assert_eq!(read_drawing(&text_box).sheet(0).unwrap().shapes[0].kind, ShapeKind::WordArt);
    let bare = text_box
        .replace(r#"<xdr:cNvSpPr txBox="1"/>"#, "<xdr:cNvSpPr/>")
        .replace(r#"<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#, r#"<a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/>"#);
    assert_eq!(read_drawing(&bare).sheet(0).unwrap().shapes[0].kind, ShapeKind::WordArt);
}

/// #2170: a shape font typeface holding `"`, `<` or `&` is escaped as an attribute, so it can't
/// close the `typeface` attribute early and inject others; it survives a save and reopen.
#[test]
fn shape_font_typeface_is_attribute_escaped() {
    let font = r#"a"b<c&d' injected="x"#;
    let wb = text_box("hi", ShapeFormat { font: Some(font.into()), ..Default::default() });
    let xml = written_drawing(&wb);
    assert!(xml.contains(r#"<a:latin typeface="a&quot;b&lt;c&amp;d"#), "typeface is attribute-escaped: {xml}");
    assert!(!xml.contains(r#" injected="x""#), "no attribute injected: {xml}");

    let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    let after = &reopened.sheet(0).unwrap().shapes[0];
    assert_eq!(after.format.font.as_deref(), Some(font));
    assert_eq!(after.text, "hi");
}

#[test]
fn shape_text_reads_east_asian_and_complex_script_typefaces() {
    // Excel writes CJK shape fonts on `a:ea` (often with a `+mn-lt` theme placeholder on
    // `a:latin`) and complex-script fonts on `a:cs`.
    let ea = ARABIC_TEXT_BOX.replace(
        r#"<a:rPr lang="ar-SA" sz="1100"/>"#,
        r#"<a:rPr lang="ko-KR" sz="1400"><a:latin typeface="+mn-lt"/><a:ea typeface="맑은 고딕"/></a:rPr>"#,
    );
    let wb = read_drawing(&ea);
    let shape = &wb.sheet(0).unwrap().shapes[0];
    assert_eq!(shape.format.font.as_deref(), Some("맑은 고딕"));
    let xml = written_drawing(&wb);
    assert!(xml.contains(r#"<a:ea typeface="맑은 고딕"/>"#), "{xml}");
    let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(reopened.sheet(0).unwrap().shapes[0].format.font.as_deref(), Some("맑은 고딕"));

    let cs = ARABIC_TEXT_BOX.replace(r#"<a:rPr lang="ar-SA" sz="1100"/>"#, r#"<a:rPr lang="ar-SA" sz="1400"><a:cs typeface="Tahoma"/></a:rPr>"#);
    assert_eq!(read_drawing(&cs).sheet(0).unwrap().shapes[0].format.font.as_deref(), Some("Tahoma"));
}

#[test]
fn shape_text_inherits_def_rpr_and_skips_zero_alpha_outline() {
    // Excel often places `sz` and `solidFill` on `lstStyle/lvl1pPr/defRPr` (or `pPr/defRPr`) and a
    // transparent (`alpha val="0"`) `a:ln` on `a:rPr`.
    let drawing = r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>
<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="2" name="Rect 1"/><xdr:cNvSpPr/></xdr:nvSpPr>
<xdr:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="F37321"/></a:solidFill></xdr:spPr>
<xdr:txBody><a:bodyPr wrap="square" rtlCol="0" anchor="ctr"/>
<a:lstStyle><a:lvl1pPr algn="l"><a:defRPr sz="1800" b="1"><a:solidFill><a:schemeClr val="lt1"/></a:solidFill><a:latin typeface="+mn-lt"/><a:ea typeface="+mn-ea"/></a:defRPr></a:lvl1pPr></a:lstStyle>
<a:p><a:pPr algn="ctr"/><a:r><a:rPr lang="ko-KR" b="0"><a:ln><a:solidFill><a:srgbClr val="FFFFFF"><a:lumMod val="75000"/><a:alpha val="0"/></a:srgbClr></a:solidFill></a:ln><a:ea typeface="맑은 고딕"/></a:rPr><a:t>산출물 목록</a:t></a:r></a:p>
</xdr:txBody></xdr:sp><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#;
    let wb = read_drawing(drawing);
    let f = &wb.sheet(0).unwrap().shapes[0].format;
    assert_eq!(f.font_size, Some(18.0), "size inherited from lvl1pPr/defRPr");
    assert!(!f.bold, "explicit b=\"0\" on rPr overrides defRPr b=\"1\"");
    assert_eq!(f.text_color, Some(Color::Theme(0, 0)), "fill inherited from lvl1pPr/defRPr");
    assert_eq!(f.font.as_deref(), Some("맑은 고딕"));
    assert_eq!(f.text_outline, None, "alpha=0 outline is not imported as an opaque line");
}

/// `ARABIC_TEXT_BOX` with its list style and paragraphs replaced.
fn text_box_body(lst_style: &str, paragraphs: &str) -> String {
    let (head, rest) = ARABIC_TEXT_BOX.split_once("<a:lstStyle/>").unwrap();
    let (_, tail) = rest.split_once("</xdr:txBody>").unwrap();
    format!("{head}<a:lstStyle>{lst_style}</a:lstStyle>{paragraphs}</xdr:txBody>{tail}")
}

#[test]
fn shape_text_defaults_come_from_the_selected_runs_paragraph() {
    // The first paragraph is empty, so the run is the second's, and so are its defaults.
    let drawing = text_box_body(
        "",
        r#"<a:p><a:pPr algn="ctr"><a:defRPr sz="800" i="1"/></a:pPr></a:p><a:p><a:pPr algn="r"><a:defRPr sz="2400"/></a:pPr><a:r><a:rPr b="1"/><a:t>x</a:t></a:r></a:p>"#,
    );
    let wb = read_drawing(&drawing);
    let f = &wb.sheet(0).unwrap().shapes[0].format;
    assert_eq!(f.font_size, Some(24.0));
    assert!(f.bold);
    assert!(!f.italic, "the empty first paragraph's defaults do not apply");
    assert_eq!(f.align, Some(ShapeTextAlign::Center), "alignment is still the first paragraph's");
}

#[test]
fn shape_text_list_defaults_follow_the_paragraph_level() {
    let styles =
        r#"<a:defPPr><a:defRPr sz="900"/></a:defPPr><a:lvl1pPr><a:defRPr sz="1200"/></a:lvl1pPr><a:lvl2pPr><a:defRPr sz="2400"/></a:lvl2pPr>"#;
    let size = |ppr: &str| {
        let wb = read_drawing(&text_box_body(styles, &format!(r#"<a:p>{ppr}<a:r><a:rPr lang="en-US"/><a:t>x</a:t></a:r></a:p>"#)));
        wb.sheet(0).unwrap().shapes[0].format.font_size
    };
    assert_eq!(size(""), Some(12.0), "no level is the first level");
    assert_eq!(size(r#"<a:pPr lvl="0"/>"#), Some(12.0));
    assert_eq!(size(r#"<a:pPr lvl="1"/>"#), Some(24.0), "lvl=\"1\" is lvl2pPr");
    assert_eq!(size(r#"<a:pPr lvl="2"/>"#), Some(9.0), "a level without its own style falls back to defPPr");
    // Out-of-range levels from a hostile file are clamped to the schema's 0..=8.
    assert_eq!(size(r#"<a:pPr lvl="-5"/>"#), Some(12.0));
    assert_eq!(size(r#"<a:pPr lvl="9223372036854775807"/>"#), Some(9.0));
}

/// The format read from one run with `rpr`, in a paragraph whose `a:defRPr` is `def_rpr`.
fn format_with_defaults(def_rpr: &str, rpr: &str) -> ShapeFormat {
    let wb = read_drawing(&text_box_body("", &format!("<a:p><a:pPr>{def_rpr}</a:pPr><a:r>{rpr}<a:t>x</a:t></a:r></a:p>")));
    wb.sheet(0).unwrap().shapes[0].format.clone()
}

#[test]
fn an_empty_effect_list_on_the_run_stops_shadow_inheritance() {
    let def = r#"<a:defRPr><a:effectLst><a:outerShdw><a:srgbClr val="FF0000"/></a:outerShdw></a:effectLst></a:defRPr>"#;
    assert_eq!(format_with_defaults(def, "<a:rPr/>").text_shadow, Some(Color::Rgb(0xFF0000)), "no effect list inherits");
    assert_eq!(format_with_defaults(def, "<a:rPr><a:effectLst/></a:rPr>").text_shadow, None);
}

#[test]
fn shape_text_outline_width_and_fill_inherit_separately() {
    let red = Color::Rgb(0xFF0000);
    let def = r#"<a:defRPr><a:ln w="12700"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:ln></a:defRPr>"#;
    let outline = |rpr: &str| format_with_defaults(def, rpr).text_outline;
    assert_eq!(outline("<a:rPr/>"), Some((red, 1.0)));
    assert_eq!(outline(r#"<a:rPr><a:ln w="25400"/></a:rPr>"#), Some((red, 2.0)), "the run's width, the default's fill");
    let blue = r#"<a:rPr><a:ln><a:solidFill><a:srgbClr val="0000FF"/></a:solidFill></a:ln></a:rPr>"#;
    assert_eq!(outline(blue), Some((Color::Rgb(0x0000FF), 1.0)), "the run's fill, the default's width");
    assert_eq!(outline(r#"<a:rPr><a:ln w="25400"><a:noFill/></a:ln></a:rPr>"#), None);
}
