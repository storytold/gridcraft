//! Native Office ink: an `xdr:contentPart` in `mc:AlternateContent` pointing at an InkML part,
//! with the picture fallback Excel requires. The package is built in code: Excel-produced files
//! are never committed.

use std::sync::Arc;

use gridcraft_core::CellRef;
use gridcraft_model::{Anchor, AnchorMode, Color, InkEffect, InkStyle, InkTool, Shape, ShapeKind, Sheet, Workbook};

use crate::tests::make_zip;
use crate::{read_xlsx, write_xlsx};

const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const NS_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const XDR14: &str = "http://schemas.microsoft.com/office/excel/2010/spreadsheetDrawing";

const GUIDE: &str = "{11111111-2222-4333-8444-555555555555}";

/// The `[Content_Types].xml` of the test package, declaring the ink part and the picture.
fn content_types(ink: bool, png: bool) -> String {
    let mut s = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#.to_string();
    if png {
        s.push_str(r#"<Default Extension="png" ContentType="image/png"/>"#);
    }
    if ink {
        s.push_str(r#"<Override PartName="/xl/ink/ink1.xml" ContentType="application/inkml+xml"/>"#);
    }
    s.push_str("</Types>");
    s
}

/// An Excel-shaped drawing part: one `twoCellAnchor` whose `AlternateContent` names the ink part.
fn drawing(creation: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{A}" xmlns:r="{NS_REL}"><xdr:twoCellAnchor editAs="oneCell"><xdr:from><xdr:col>3</xdr:col><xdr:colOff>76200</xdr:colOff><xdr:row>5</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>4</xdr:col><xdr:colOff>228600</xdr:colOff><xdr:row>7</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><mc:AlternateContent xmlns:mc="{MC}"><mc:Choice xmlns:xdr14="{XDR14}" xmlns:aink="http://schemas.microsoft.com/office/drawing/2016/ink" Requires="xdr14 aink"><xdr:contentPart r:id="rId1"><xdr14:nvContentPartPr><xdr14:cNvPr id="3" name="Ink 2"><a:extLst><a:ext uri="{{FF2B5EF4-FFF2-40B4-BE49-F238E27FC236}}"><a16:creationId xmlns:a16="http://schemas.microsoft.com/office/drawing/2014/main" id="{creation}"/></a:ext></a:extLst></xdr14:cNvPr><xdr14:cNvContentPartPr/></xdr14:nvContentPartPr><xdr14:nvPr macro=""/><xdr14:xfrm><a:off x="1905000" y="952500"/><a:ext cx="762000" cy="381000"/></xdr14:xfrm></xdr:contentPart></mc:Choice><mc:Fallback><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="3" name="Ink 2"/><xdr:cNvPicPr><a:picLocks noChangeAspect="1"/></xdr:cNvPicPr></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId2"/><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="762000" cy="381000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic></mc:Fallback></mc:AlternateContent><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#
    )
}

/// An InkML part with the given trace, pressure channel and brush properties.
fn inkml(trace: &str, f: bool, props: &str) -> String {
    let mut channels = String::from(
        r#"<inkml:channel name="X" type="integer" min="-2.14748E9" max="2.14748E9" units="cm"/><inkml:channel name="Y" type="integer" min="-2.14748E9" max="2.14748E9" units="cm"/>"#,
    );
    let mut cp = String::from(
        r#"<inkml:channelProperty channel="X" name="resolution" value="1000" units="1/cm"/><inkml:channelProperty channel="Y" name="resolution" value="1000" units="1/cm"/>"#,
    );
    if f {
        channels.push_str(r#"<inkml:channel name="F" type="integer" max="32767" units="dev"/>"#);
        cp.push_str(r#"<inkml:channelProperty channel="F" name="resolution" value="0" units="1/dev"/>"#);
    }
    format!(
        r##"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><inkml:ink xmlns:inkml="http://www.w3.org/2003/InkML"><inkml:definitions><inkml:context xml:id="ctx0"><inkml:inkSource xml:id="inkSrc0"><inkml:traceFormat>{channels}</inkml:traceFormat><inkml:channelProperties>{cp}</inkml:channelProperties></inkml:inkSource><inkml:timestamp xml:id="ts0" timeString="2026-11-08T02:47:38.696"/></inkml:context><inkml:brush xml:id="br0">{props}</inkml:brush></inkml:definitions><inkml:trace contextRef="#ctx0" brushRef="#br0">{trace}</inkml:trace></inkml:ink>"##
    )
}

/// A one-pixel transparent PNG, the picture fallback an Excel file carries.
fn tiny_png() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, 1, 1);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&[0, 0, 0, 0]).unwrap();
    }
    out
}

/// A minimal one-sheet package with an Excel-shaped ink drawing.
fn package(trace: &str, f: bool, props: &str, ink: bool, declared: bool, media: bool) -> Vec<u8> {
    package_with(trace, f, props, ink, declared, media, Extra::default())
}

/// What a test adds to the package: a damaged ink entry, or a second stroke in the same part.
#[derive(Clone, Copy, Default)]
struct Extra<'a> {
    damage_ink: bool,
    /// InkML written into the part after its first trace: another `<trace>`, a `<traceGroup>`.
    extra_markup: Option<&'a str>,
    /// The drawing's `a16:creationId`, when a test needs an invalid or differently-cased one.
    creation_id: Option<&'a str>,
}

/// The same package. With `damage_ink`, the ink part is stored uncompressed and one byte of it is
/// flipped, so the entry fails partway (a bad CRC) while the archive and the picture after it stay
/// intact: what a damaged InkML part costs a reader.
fn package_with(trace: &str, f: bool, props: &str, ink: bool, declared: bool, media: bool, extra: Extra<'_>) -> Vec<u8> {
    let wb = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
    let wb_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{NS_REL}"><sheetData/><drawing r:id="rId1"/></worksheet>"#
    );
    let sheet_rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#
    );
    let drels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/customXml" Target="../ink/ink1.xml"/><Relationship Id="rId2" Type="{NS_REL}/image" Target="../media/image1.png"/></Relationships>"#
    );
    let root = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
    let ct = content_types(declared, media);
    let drawing = drawing(extra.creation_id.unwrap_or(GUIDE));
    let mut ink_part = inkml(trace, f, props);
    if let Some(markup) = extra.extra_markup {
        ink_part = ink_part.replace("</inkml:ink>", &format!("{markup}</inkml:ink>"));
    }
    let png = tiny_png();
    let mut parts: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", root.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/drawings/drawing1.xml", drawing.as_bytes()),
        ("xl/drawings/_rels/drawing1.xml.rels", drels.as_bytes()),
    ];
    if ink {
        parts.push(("xl/ink/ink1.xml", ink_part.as_bytes()));
    }
    if media {
        parts.push(("xl/media/image1.png", &png));
    }
    if !extra.damage_ink {
        return make_zip(&parts);
    }
    use std::io::Write as _;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in &parts {
        let opts = if name.ends_with("ink1.xml") {
            zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)
        } else {
            zip::write::SimpleFileOptions::default()
        };
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    let mut z = w.finish().unwrap().into_inner();
    let at = z.windows(9).position(|x| x == b"<inkml:in").expect("the stored ink markup");
    z[at + 8] ^= 0x20;
    z
}

const PEN_PROPS: &str = r##"<inkml:brushProperty name="width" value="0.05" units="cm"/><inkml:brushProperty name="height" value="0.05" units="cm"/><inkml:brushProperty name="color" value="#1F5FC9"/>"##;

/// Reads the test package, failing the test when the workbook does not open.
fn read(bytes: &[u8]) -> (Workbook, crate::ReadReport) {
    read_xlsx(bytes).unwrap()
}

/// The one ink shape the test package holds.
fn ink_shape(wb: &Workbook) -> &Shape {
    let shapes = &wb.sheets[0].shapes;
    assert_eq!(shapes.len(), 1, "{shapes:?}");
    &shapes[0]
}

/// The stroke's points as sheet points.
fn points(shape: &Shape) -> Vec<[f32; 2]> {
    shape.text.split(';').filter_map(|p| p.split_once(',').and_then(|(x, y)| Some([x.parse().ok()?, y.parse().ok()?]))).collect()
}

/// Asserts two brush measurements agree to the millimetre.
fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 0.001, "{a} != {b}");
}

/// An Excel InkML content part reads as an editable ink stroke carrying its brush.
#[test]
fn excel_content_part_is_read_as_editable_ink_with_its_brush() {
    let (wb, _) = read(&package("!0 !0,'1000 '1000,\"0 \"-2000,0 0", false, PEN_PROPS, true, true, true));
    let s = ink_shape(&wb);
    assert_eq!(s.kind, ShapeKind::Ink);
    assert!(wb.sheets[0].images.is_empty(), "the fallback picture is not a separate object");
    let ink = s.ink.as_ref().expect("editable ink");
    assert_eq!(ink.tool, InkTool::Pen);
    assert_eq!(ink.effect, None);
    close(ink.width_cm, 0.05);
    close(ink.height_cm, 0.05);
    assert_eq!(ink.key.as_deref(), Some(GUIDE));
    assert_eq!(s.line, Color::Rgb(0x1F5FC9));
    // The xfrm (200 px, 100 px, 80 × 40 px) gives the anchor: column D (192 px) + 8 px, row 6.
    assert_eq!(s.anchor.cell.a1(), "D6");
    assert_eq!(s.anchor.mode, AnchorMode::MoveOnly);
    close(s.anchor.dx, 8.0);
    close(s.anchor.dy, 0.0);
    close(s.anchor.width, 80.0);
    close(s.anchor.height, 40.0);
}

/// Every numeric prefix Excel writes (`!` absolute, `'` difference, `"` second difference) and the `*` wildcard decode to the points they mean.
#[test]
fn all_trace_prefixes_and_the_wildcard_decode() {
    // X: 0, 1000, 2000, 3000 (thousandths of a cm) and Y: 0, 1000, 0, -1000.
    let (wb, _) = read(&package("!0 !0,'1000 '1000,\"0 \"-2000,0 0", false, PEN_PROPS, true, true, true));
    let points = points(ink_shape(&wb));
    let expected = [[0.0, 0.0], [37.795_276, 37.795_276], [75.590_55, 0.0], [113.385_83, -37.795_276]];
    assert_eq!(points.len(), expected.len());
    for (got, want) in points.iter().zip(&expected) {
        close(got[0], want[0] as f32);
        close(got[1], want[1] as f32);
    }
}

/// Pressure and the brush's effects survive a read and a GridCraft save.
#[test]
fn pressure_and_effects_survive_a_read_and_a_gridcraft_save() {
    let trace = "!0 !0 !1000,'1000 '1000 '1000,\"0 \"-2000 0";
    let props = concat!(
        r##"<inkml:brushProperty name="width" value="0.35" units="cm"/><inkml:brushProperty name="height" value="0.35" units="cm"/><inkml:brushProperty name="color" value="#FF00AA"/>"##,
        r#"<inkml:brushProperty name="inkEffects" value="rosegold"/><inkml:brushProperty name="anchorX" value="-1303.86621"/><inkml:brushProperty name="anchorY" value="-1016"/><inkml:brushProperty name="scaleFactor" value="0.5"/>"#
    );
    let (wb, _) = read(&package(trace, true, props, true, true, true));
    let original = ink_shape(&wb).clone();
    let ink = original.ink.as_ref().unwrap();
    assert_eq!(ink.effect, Some(InkEffect::RoseGold));
    // F's last prefix is `'` (no `"` in the fixture for F), so the third value repeats the first difference.
    assert_eq!(ink.pressure, vec![1000, 2000, 2000]);
    close(ink.anchor[0], -1_303.866_2);
    close(ink.anchor[1], -1016.0);
    close(ink.scale, 0.5);

    // Reopen what GridCraft writes: the brush, pressure and key come back unchanged.
    let (back, _) = read(&write_xlsx(&wb).unwrap());
    let again = ink_shape(&back).clone();
    assert_eq!(again.ink, original.ink);
    assert_eq!(again.line, original.line);
    assert!(back.sheets[0].images.is_empty());
}

/// Every brush and effect GridCraft offers round trips through the stored form.
#[test]
fn every_tool_and_effect_round_trips_through_gridcraft() {
    let tools = [InkTool::Pen, InkTool::Pencil, InkTool::Highlighter, InkTool::FountainPen, InkTool::BrushPen];
    let effects = [
        None,
        Some(InkEffect::Rainbow),
        Some(InkEffect::Galaxy),
        Some(InkEffect::Lava),
        Some(InkEffect::Ocean),
        Some(InkEffect::RoseGold),
        Some(InkEffect::Gold),
        Some(InkEffect::Silver),
        Some(InkEffect::Bronze),
    ];
    let mut shapes = Vec::new();
    let mut id = 1;
    for tool in tools {
        for effect in effects {
            let key = format!("{{00000000-0000-4000-8000-{id:012x}}}");
            shapes.push(Shape {
                id,
                kind: ShapeKind::Ink,
                anchor: Anchor { cell: CellRef::parse("B2").unwrap(), dx: 2.0, dy: 3.0, width: 90.0, height: 45.0, mode: AnchorMode::Absolute },
                fill: Color::Rgb(2 << 16),
                line: Color::Rgb(0xA12BCD),
                text: "0,0;40,20;80,4".into(),
                format: Default::default(),
                math: Default::default(),
                ink: Some(InkStyle {
                    tool,
                    width_cm: 0.1,
                    height_cm: if tool == InkTool::Pencil { 0.6 } else { 0.1 },
                    effect,
                    anchor: [-1_303.866_2, -1016.0],
                    scale: 0.5,
                    pressure: vec![100, 2000, 32767],
                    order: id,
                    texture: None,
                    texture_scale: 1.0,
                    key: Some(key),
                }),

                rotation: 0.0,
            });
            id += 1;
        }
    }
    let sheet = Sheet { shapes, ..Sheet::new("Ink") };
    let wb = Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() };
    let (back, _) = read(&write_xlsx(&wb).unwrap());
    let got = &back.sheets[0].shapes;
    assert_eq!(got.len(), 45, "images={}", back.sheets[0].images.len());
    for (got, want) in got.iter().zip(&wb.sheets[0].shapes) {
        assert_eq!(got.kind, ShapeKind::Ink);
        assert_eq!(got.ink, want.ink, "shape {}", want.id);
        assert_eq!(got.line, want.line);
        close(got.anchor.width, want.anchor.width);
        close(got.anchor.height, want.anchor.height);
        close(got.anchor.dx, want.anchor.dx);
        close(got.anchor.dy, want.anchor.dy);
    }
    assert!(back.sheets[0].images.is_empty());
}

/// Saving a workbook read from Excel gives the same bytes the second time.
#[test]
fn a_second_save_is_byte_stable_for_ink_strokes() {
    let (wb, _) = read(&package("!0 !0,'1000 '1000,\"0 \"-2000", false, PEN_PROPS, true, true, true));
    let first = write_xlsx(&wb).unwrap();
    let (again, report) = read(&first);
    let second = write_xlsx(&again).unwrap();
    let names = |b: &[u8]| -> Vec<String> {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(b.to_vec())).unwrap();
        (0..z.len()).map(|i| z.by_index(i).unwrap().name().unwrap().to_string()).collect()
    };
    assert_eq!(names(&first), names(&second), "{:?}", report.warnings);
    let part = |b: &[u8], name: &str| -> Vec<u8> {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(b.to_vec())).unwrap();
        let mut f = z.by_name(name).unwrap();
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut f, &mut out).unwrap();
        out
    };
    for name in names(&first) {
        let (a, b) = (part(&first, &name), part(&second, &name));
        assert_eq!(String::from_utf8_lossy(&a), String::from_utf8_lossy(&b), "part {name}");
        assert_eq!(a, b, "part {name} (bytes)");
    }
    assert_eq!(first, second);
}

/// Oversized and malformed trace values are refused without a panic or an unbounded allocation.
#[test]
fn malformed_or_oversized_ink_is_refused_without_a_panic() {
    let huge = format!("!0 !0,{} 0", "9".repeat(30));
    let mut many = String::from("!0 !0");
    for i in 1..=20_001 {
        many.push_str(&format!(",{i} {i}"));
    }
    let cases = [
        ("too few channels", "!0", false),
        ("too many channels", "!0 !0 0", false),
        ("not a number", "!x !0", false),
        ("over the coordinate cap", huge.as_str(), false),
        ("i64::MIN under the cap", "!-9223372036854775808 !0", false),
        ("over the point cap", many.as_str(), false),
        ("empty", "", false),
    ];
    for (name, trace, f) in cases {
        let (wb, _) = read(&package(trace, f, PEN_PROPS, true, true, true));
        assert!(wb.sheets[0].shapes.is_empty(), "{name}: {:?}", wb.sheets[0].shapes);
        assert_eq!(wb.sheets[0].images.len(), 1, "{name}: the fallback picture is used");
    }
    // Hostile brush values are bounded, not fatal.
    let (wb, _) = read(&package(
        "!0 !0,'1000 '1000",
        false,
        r#"<inkml:brushProperty name="width" value="1e40" units="cm"/><inkml:brushProperty name="color" value="not-a-colour"/>"#,
        true,
        true,
        true,
    ));
    let ink = ink_shape(&wb).ink.as_ref().unwrap();
    assert!(ink.width_cm <= 100.0);
    assert_eq!(ink.tool, InkTool::Pen);
}

/// A missing or undeclared ink part falls back to the drawing's picture.
#[test]
fn a_missing_or_undeclared_ink_part_falls_back_to_the_picture() {
    for (name, ink, declared) in [("part missing", false, true), ("no content type", true, false)] {
        let (wb, report) = read(&package("!0 !0,'1000 '1000", false, PEN_PROPS, ink, declared, true));
        assert!(wb.sheets[0].shapes.is_empty(), "{name}");
        assert_eq!(wb.sheets[0].images.len(), 1, "{name}: the picture is used");
        assert!(report.warnings.iter().any(|w| w.contains("ink") || w.contains("picture")), "{name}: {:?}", report.warnings);
    }
}

/// In first-difference mode the `*` wildcard keeps integrating the stored first difference, so the
/// next point is a full step on, and a later unprefixed value still applies in that mode.
#[test]
fn a_wildcard_continues_the_first_difference() {
    // X: 0, 5, then `*` adds the stored first difference of 5 (X=10); the unprefixed `2` adds 2
    // more (X=12). Y steps by its own written differences.
    let (wb, _) = read(&package("0 0,'5'3,*1,2 1", false, PEN_PROPS, true, true, true));
    assert_eq!(thousandths(ink_shape(&wb)), vec![[0, 0], [5, 3], [10, 4], [12, 5]]);
}

/// In second-difference mode the `*` wildcard adds the stored second difference to the first
/// difference and that to the value, as W3C InkML defines the wildcard.
#[test]
fn a_wildcard_continues_the_second_difference() {
    // X is 11 with a first difference of 6 and a second of 1, so `*` gives 18 and the unprefixed
    // `1` then gives 26; Y integrates its own differences the same way.
    let (wb, _) = read(&package("0 0,'5'3,\"1\"1,*2,1 1", false, PEN_PROPS, true, true, true));
    assert_eq!(thousandths(ink_shape(&wb)), vec![[0, 0], [5, 3], [11, 7], [18, 13], [26, 20]]);
}

/// A damaged ink entry is charged to its own allowance, so the fallback picture still opens.
#[test]
fn a_damaged_ink_part_costs_only_its_own_allowance() {
    // The ink entry fails partway (a bad CRC) inside an intact archive. The read is optional, so
    // the failure is charged to the ink part and the fallback picture still opens.
    let (wb, report) = read(&package_with("!0 !0,'1000 '1000", false, PEN_PROPS, true, true, true, Extra { damage_ink: true, ..Extra::default() }));
    assert!(wb.sheets[0].shapes.is_empty(), "the damaged ink is not read");
    assert_eq!(wb.sheets[0].images.len(), 1, "the fallback picture still loads");
    assert!(report.warnings.iter().any(|w| w.contains("ink part")), "{:?}", report.warnings);
}

/// A legacy custGeom ink shape without an ink style still round trips.
#[test]
fn legacy_custgeom_ink_still_round_trips_without_an_ink_style() {
    let sheet = Sheet {
        shapes: vec![Shape {
            id: 7,
            kind: ShapeKind::Ink,
            anchor: Anchor { cell: CellRef::parse("C3").unwrap(), dx: 4.0, dy: 6.0, width: 100.0, height: 50.0, mode: AnchorMode::Absolute },
            fill: Color::Rgb(3 << 16),
            line: Color::Rgb(0xA12BCD),
            text: "0,0;40,20;90,10".into(),
            format: Default::default(),
            math: Default::default(),
            ink: None,

            rotation: 0.0,
        }],
        ..Sheet::new("Legacy")
    };
    let wb = Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() };
    let (back, _) = read(&write_xlsx(&wb).unwrap());
    let s = &back.sheets[0].shapes[0];
    assert_eq!(s.kind, ShapeKind::Ink);
    assert!(s.ink.is_none());
    assert_eq!(s.line, Color::Rgb(0xA12BCD));
    assert_eq!(s.text, "0,0;40,20;90,10");
}

/// A fountain or brush pen with no pressure keeps its tool and writes an empty pressure rather than a fabricated one.
#[test]
fn a_fountain_or_brush_pen_without_pressure_keeps_its_tool_and_an_empty_pressure() {
    for tool in [InkTool::FountainPen, InkTool::BrushPen] {
        let sheet = Sheet {
            shapes: vec![Shape {
                id: 9,
                kind: ShapeKind::Ink,
                anchor: Anchor { cell: CellRef::parse("B2").unwrap(), dx: 0.0, dy: 0.0, width: 60.0, height: 30.0, mode: AnchorMode::Absolute },
                fill: Color::Rgb(2 << 16),
                line: Color::Rgb(0x1F5FC9),
                text: "0,0;30,20".into(),
                format: Default::default(),
                math: Default::default(),
                rotation: 0.0,
                ink: Some(InkStyle { tool, key: Some("{aaaaaaaa-1111-4111-8111-111111111111}".into()), ..InkStyle::default() }),
            }],
            ..Sheet::new("Pen")
        };
        let wb = Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() };
        let (back, _) = read(&write_xlsx(&wb).unwrap());
        let ink = back.sheets[0].shapes[0].ink.as_ref().expect("editable ink");
        assert_eq!(ink.tool, tool, "the GridCraft-only brush property keeps the subtype");
        assert!(ink.pressure.is_empty(), "no F channel was recorded, so none comes back: {:?}", ink.pressure);
        assert_eq!(ink.key.as_deref(), Some("{aaaaaaaa-1111-4111-8111-111111111111}"));
    }
}

/// The fallback picture is a transparent PNG tinted with the stroke's colour.
#[test]
fn the_fallback_picture_is_a_transparent_png_in_the_stroke_colour() {
    let sheet = Sheet {
        shapes: vec![Shape {
            id: 4,
            kind: ShapeKind::Ink,
            anchor: Anchor { cell: CellRef::parse("B2").unwrap(), dx: 0.0, dy: 0.0, width: 90.0, height: 45.0, mode: AnchorMode::Absolute },
            fill: Color::Rgb(2 << 16),
            line: Color::Rgb(0xA12BCD),
            text: "10,10;80,35".into(),
            format: Default::default(),
            math: Default::default(),
            rotation: 0.0,
            ink: Some(InkStyle { tool: InkTool::Pen, width_cm: 0.1, height_cm: 0.1, key: Some(GUIDE.into()), ..InkStyle::default() }),
        }],
        ..Sheet::new("Picture")
    };
    let wb = Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() };
    let bytes = write_xlsx(&wb).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut file = archive.by_name("xl/media/image1.png").expect("the fallback picture");
    let mut png = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut png).unwrap();

    let decoder = png::Decoder::new(std::io::Cursor::new(png));
    let mut reader = decoder.read_info().expect("a valid PNG");
    let (width, height, color_type) = {
        let info = reader.info();
        (info.width, info.height, info.color_type)
    };
    assert_eq!((width, height), (94, 49), "the picture expands the anchor bounds by the brush radius");
    assert_eq!(color_type, png::ColorType::Rgba);
    let size = reader.output_buffer_size().expect("allocated size");
    let mut pixels = vec![0; size];
    let frame = reader.next_frame(&mut pixels).expect("one frame");
    let pixel = |x: usize, y: usize| -> [u8; 4] {
        let i = y * width as usize * 4 + x * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    };
    assert_eq!(pixel(0, 0)[3], 0, "the background is transparent");
    let painted = (0..height as usize).flat_map(|y| (0..width as usize).map(move |x| (x, y))).map(|(x, y)| pixel(x, y)).find(|p| p[3] > 0);
    let painted = painted.expect("the stroke is drawn");
    assert_eq!(&painted[..3], &[0xA1, 0x2B, 0xCD], "the stroke uses its colour");
    assert_eq!(frame.color_type, png::ColorType::Rgba);
}

/// The decoded points back in the trace's 1/1000 cm units (what Excel wrote).
fn thousandths(shape: &Shape) -> Vec<[i64; 2]> {
    const PX_PER_CM: f64 = 96.0 / 2.54;
    points(shape)
        .iter()
        .map(|p| [(f64::from(p[0]) / PX_PER_CM * 1000.0).round() as i64, (f64::from(p[1]) / PX_PER_CM * 1000.0).round() as i64])
        .collect()
}

/// The compact values Excel 365 writes, with no whitespace before prefixes or signs, decode to the same points.
#[test]
fn excel_compact_values_without_whitespace_decode() {
    // The two strings Excel 365 itself wrote (observed in a file saved by Excel, gc_ink_rt.xlsx):
    // no whitespace before the prefixed or signed values of the second and later points.
    for (trace, points) in
        [("0 0,'2117'529,\"-1\"-1058", vec![[0, 0], [2117, 529], [4233, 0]]), ("0 0,'2646'1058,\"0\"-2116", vec![[0, 0], [2646, 1058], [5292, 0]])]
    {
        let (wb, _) = read(&package(trace, false, PEN_PROPS, true, true, true));
        assert_eq!(thousandths(ink_shape(&wb)), points, "{trace}");
    }
}

/// Compact three-channel values with pressure decode to points and pressures.
#[test]
fn excel_compact_three_channel_values_with_pressure_decode() {
    let trace = "2748 1756 24575,'0'0'0,\"29\"0\"0,53 0 0,30 4 0";
    let (wb, _) = read(&package(trace, true, PEN_PROPS, true, true, true));
    let shape = ink_shape(&wb);
    assert_eq!(thousandths(shape), vec![[2748, 1756], [2748, 1756], [2777, 1756], [2859, 1756], [2971, 1760]]);
    assert_eq!(shape.ink.as_ref().unwrap().pressure, vec![24575; 5]);
}

/// The `*` wildcard repeats a channel's value in the compact form too.
#[test]
fn the_wildcard_repeats_a_channel_in_compact_form() {
    let (wb, _) = read(&package("!10 !20,**", false, PEN_PROPS, true, true, true));
    assert_eq!(thousandths(ink_shape(&wb)), vec![[10, 20], [10, 20]]);
}

/// A compact package reads as editable ink and does not fall back to its picture.
#[test]
fn a_compact_package_round_trips_as_editable_ink_not_the_fallback() {
    let (wb, _) = read(&package("0 0,'2117'529,\"-1\"-1058", false, PEN_PROPS, true, true, true));
    assert!(wb.sheets[0].images.is_empty(), "the fallback is not read when the ink parses");
    assert_eq!(wb.sheets[0].shapes.len(), 1);
    let (back, report) = read(&write_xlsx(&wb).unwrap());
    assert!(report.warnings.iter().all(|w| !w.contains("ink part")), "{:?}", report.warnings);
    assert!(back.sheets[0].images.is_empty(), "a GridCraft save stays editable ink");
    assert_eq!(thousandths(ink_shape(&back)), vec![[0, 0], [2117, 529], [4233, 0]]);
}

/// Excel's brush properties alone infer pen, pencil and highlighter, with no channel saying so.
#[test]
fn excel_brush_properties_infer_pen_pencil_and_highlighter_without_a_channel() {
    // The six brush-property sets Excel 365 wrote in research_brushes.xlsx (observed file): a
    // Galaxy pen, a plain Red pen, a Pencil, a Highlighter, a Fountain Pen and a Brush Pen. Excel
    // writes an F channel for every plain pen, so the channel says nothing about the tool.
    let galaxy = concat!(
        r##"<inkml:brushProperty name="width" value="0.035" units="cm"/><inkml:brushProperty name="height" value="0.035" units="cm"/>"##,
        r##"<inkml:brushProperty name="color" value="#AE198D"/><inkml:brushProperty name="inkEffects" value="galaxy"/>"##,
        r##"<inkml:brushProperty name="anchorX" value="0"/><inkml:brushProperty name="anchorY" value="0"/><inkml:brushProperty name="scaleFactor" value="0.5"/>"##,
    );
    let red = r##"<inkml:brushProperty name="width" value="0.035" units="cm"/><inkml:brushProperty name="height" value="0.035" units="cm"/><inkml:brushProperty name="color" value="#E71224"/>"##;
    let pencil = r##"<inkml:brushProperty name="width" value="0.05" units="cm"/><inkml:brushProperty name="height" value="0.3" units="cm"/><inkml:brushProperty name="color" value="#849398"/><inkml:brushProperty name="ignorePressure" value="1"/><inkml:brushProperty name="inkEffects" value="pencil"/>"##;
    let highlighter = r##"<inkml:brushProperty name="width" value="0.3" units="cm"/><inkml:brushProperty name="height" value="0.6" units="cm"/><inkml:brushProperty name="color" value="#FFFC00"/><inkml:brushProperty name="tip" value="rectangle"/><inkml:brushProperty name="rasterOp" value="maskPen"/><inkml:brushProperty name="ignorePressure" value="1"/>"##;
    let fountain = r##"<inkml:brushProperty name="width" value="0.1" units="cm"/><inkml:brushProperty name="height" value="0.1" units="cm"/><inkml:brushProperty name="color" value="#004F8B"/>"##;
    let brush_pen = r##"<inkml:brushProperty name="width" value="0.1" units="cm"/><inkml:brushProperty name="height" value="0.1" units="cm"/><inkml:brushProperty name="color" value="#008C3A"/>"##;
    let cases = [
        (galaxy, true, InkTool::Pen, Some(InkEffect::Galaxy), 0.035),
        (red, true, InkTool::Pen, None, 0.035),
        (pencil, false, InkTool::Pencil, None, 0.05),
        (highlighter, false, InkTool::Highlighter, None, 0.3),
        (fountain, true, InkTool::Pen, None, 0.1),
        (brush_pen, true, InkTool::Pen, None, 0.1),
    ];
    for (props, f, tool, effect, width) in cases {
        let trace = if f { "0 0 0,'1000 1000 1000" } else { "0 0,'1000 1000" };
        let (wb, _) = read(&package(trace, f, props, true, true, true));
        let ink = ink_shape(&wb).ink.as_ref().expect("editable ink").clone();
        assert_eq!(ink.tool, tool, "{props}");
        assert_eq!(ink.effect, effect, "{props}");
        close(ink.width_cm, width);
    }
}

/// A part holding two traces reads as two editable strokes, not one.
#[test]
fn a_part_with_two_traces_reads_as_two_strokes() {
    // An InkML trace is a stroke: a part that holds two of them is two editable strokes, not one
    // first stroke and a silently dropped second.
    let second = "<inkml:trace contextRef=\"#ctx0\" brushRef=\"#br0\">!500 !500,'50'50</inkml:trace>";
    let (wb, _) = read(&package_with("!0 !0,'100'100", false, PEN_PROPS, true, true, true, Extra { extra_markup: Some(second), ..Extra::default() }));
    let shapes = &wb.sheets[0].shapes;
    assert_eq!(shapes.len(), 2, "{shapes:?}");
    assert_eq!(thousandths(&shapes[0]), vec![[0, 0], [100, 100]]);
    assert_eq!(thousandths(&shapes[1]), vec![[500, 500], [550, 550]]);
    let (a, b) = (shapes[0].ink.as_ref().expect("ink"), shapes[1].ink.as_ref().expect("ink"));
    assert_eq!(a.width_cm, b.width_cm, "both keep the part's brush");
    assert_eq!(shapes[0].line, shapes[1].line, "both keep the part's colour");
    assert_ne!(a.key, b.key, "each stroke keeps its own creation id");
    let orders: Vec<u32> = shapes.iter().filter_map(|s| s.ink.as_ref().map(|i| i.order)).collect();
    assert_eq!(orders, vec![0, 1], "traces keep their document order as the draw order");
    // Saving writes one part per stroke, and reopening finds both again.
    let (back, _) = read(&write_xlsx(&wb).unwrap());
    assert_eq!(back.sheets[0].shapes.len(), 2);
    let keys: std::collections::HashSet<String> = back.sheets[0].shapes.iter().filter_map(|s| s.ink.as_ref()?.key.clone()).collect();
    assert_eq!(keys.len(), 2, "{keys:?}");
}

/// Every trace under nested trace groups is a stroke, in the order the part writes them.
#[test]
fn nested_trace_groups_read_every_stroke_in_document_order() {
    // A group names a brush and may hold other groups: every trace below it, at any depth, is a
    // stroke, in the order the part writes them.
    let markup = "<inkml:traceGroup>\
        <inkml:trace contextRef=\"#ctx0\" brushRef=\"#br0\">!100 !0</inkml:trace>\
        <inkml:traceGroup>\
            <inkml:trace contextRef=\"#ctx0\" brushRef=\"#br0\">!200 !0</inkml:trace>\
            <inkml:trace contextRef=\"#ctx0\" brushRef=\"#br0\">!300 !0</inkml:trace>\
        </inkml:traceGroup>\
    </inkml:traceGroup>";
    let (wb, _) = read(&package_with("!0 !0", false, PEN_PROPS, true, true, true, Extra { extra_markup: Some(markup), ..Extra::default() }));
    let shapes = &wb.sheets[0].shapes;
    assert_eq!(shapes.len(), 4, "{shapes:?}");
    for (shape, x) in shapes.iter().zip([0, 100, 200, 300]) {
        assert_eq!(thousandths(shape), vec![[x, 0]], "document order: {shapes:?}");
    }
    let orders: Vec<u32> = shapes.iter().filter_map(|s| s.ink.as_ref().map(|i| i.order)).collect();
    assert_eq!(orders, vec![0, 1, 2, 3], "nested traces keep their document order");
    let keys: std::collections::HashSet<String> = shapes.iter().filter_map(|s| s.ink.as_ref()?.key.clone()).collect();
    assert_eq!(keys.len(), 4, "{keys:?}");
    let (back, _) = read(&write_xlsx(&wb).unwrap());
    assert_eq!(back.sheets[0].shapes.len(), 4, "a save writes one part per stroke");
}

/// The bytes of one part of a written package.
fn zip_part(bytes: &[u8], name: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut file = archive.by_name(name).unwrap();
    let mut out = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut out).unwrap();
    out
}

/// A malformed stored creation id is replaced with a valid one.
#[test]
fn a_malformed_creation_id_is_replaced_with_a_valid_one() {
    let extra = Extra { creation_id: Some("{x}"), ..Extra::default() };
    let (wb, _) = read(&package_with("!0 !0,'1000 1000", false, PEN_PROPS, true, true, true, extra));
    let key = ink_shape(&wb).ink.as_ref().and_then(|i| i.key.clone()).expect("a valid key is minted");
    assert_eq!(gridcraft_model::ink_guid(&key).as_deref(), Some(key.as_str()), "{key} is an ST_Guid");
    assert_ne!(key, "{x}");
}

/// A valid creation id is lowercased rather than duplicated.
#[test]
fn a_valid_creation_id_is_normalised_to_lowercase_not_duplicated() {
    let upper = "{ABCDEF01-2345-6789-ABCD-EF0123456789}";
    let lower = "{abcdef01-2345-6789-abcd-ef0123456789}";
    for creation in [upper, lower] {
        let extra = Extra { creation_id: Some(creation), ..Extra::default() };
        let (wb, _) = read(&package_with("!0 !0,'1000 1000", false, PEN_PROPS, true, true, true, extra));
        assert_eq!(ink_shape(&wb).ink.as_ref().unwrap().key.as_deref(), Some(lower), "{creation}");
    }
}

/// Two drawing parts carrying the same creation id (a copied sheet, another tool's file) must
/// not share one stroke key: the later part's first trace mints a free key instead, so the
/// hidden sheet's extras stay with their own stroke.
#[test]
fn a_repeated_part_guid_is_not_reused_for_a_second_stroke() {
    // Pins the first-trace behaviour: the part's own GUID names its first stroke and the second
    // trace mints a free key. (A duplicate GUID across two parts is the same filter path: the
    // later part's first trace takes the mint branch when the key is already reserved.)
    let second = "<inkml:trace contextRef=\"#ctx0\" brushRef=\"#br0\">!500 !500,'50'50</inkml:trace>";
    let extra = Extra { extra_markup: Some(second), ..Extra::default() };
    let (wb, _) = read(&package_with("!0 !0,'100'100", false, PEN_PROPS, true, true, true, extra));
    let keys: Vec<String> = wb.sheets[0].shapes.iter().filter_map(|s| s.ink.as_ref()?.key.clone()).collect();
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert_eq!(keys[0].as_str(), GUIDE, "the part's own GUID names its first stroke");
    assert_ne!(keys[1].as_str(), GUIDE, "the second trace mints a free key: {keys:?}");
}

/// An unkeyed trace in an earlier part never mints the GUID a later part carries: every part GUID
/// in the drawing is reserved before any trace mints a key, so the earlier trace mints a free key
/// and the later part keeps its own GUID for the hidden sheet's extras lookup.
#[test]
fn an_unkeyed_trace_never_mints_a_later_parts_guid() {
    // Two anchors in one drawing. The first part has no creation id, so its trace must mint; the
    // second part carries GUIDE. The next mint candidate is forced to GUIDE, so without the
    // reservation the earlier trace would take it and the second part could not keep its own.
    let bytes = package_two_parts_with_guids("!0 !0,'100'100", "!400 !400,'500'500", None, Some(GUIDE));
    crate::drawing::push_mint_candidates([GUIDE.to_string()]);
    let (wb, _) = read(&bytes);
    let keys: Vec<String> = wb.sheets[0].shapes.iter().filter_map(|s| s.ink.as_ref()?.key.clone()).collect();
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert_ne!(keys[0].as_str(), GUIDE, "the unkeyed trace mints a free key: {keys:?}");
    assert_eq!(keys[1].as_str(), GUIDE, "the later part keeps its own GUID: {keys:?}");
}

/// A persisted part GUID missed by the workbook-wide scan still owns its key: the unkeyed stroke
/// that minted it earlier is rekeyed before hidden metadata is applied.
#[test]
fn a_missed_scan_guid_rekeys_the_earlier_unkeyed_stroke() {
    let workbook = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/><sheet name="Data2" sheetId="2" r:id="rId2"/></sheets></workbook>"#;
    let workbook_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/></Relationships>"#;
    let sheet = r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheetData/><drawing r:id="rId1"/></worksheet>"#;
    let sheet_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#;
    let sheet2_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing2.xml"/></Relationships>"#;
    let drels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml" Target="../ink/ink1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/></Relationships>"#;
    let drels2 = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml" Target="../ink/ink2.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/></Relationships>"#;
    let root = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
    let drawing1 = drawing("");
    let drawing2 = drawing(GUIDE);
    let first = inkml("!0 !0,'100'100", false, PEN_PROPS);
    let second = inkml("!400 !400,'500'500", false, PEN_PROPS);
    let png = tiny_png();
    let ct = content_types_two();
    let parts: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", root.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", workbook_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/worksheets/sheet2.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet2.xml.rels", sheet2_rels.as_bytes()),
        ("xl/drawings/drawing1.xml", drawing1.as_bytes()),
        ("xl/drawings/drawing2.xml", drawing2.as_bytes()),
        ("xl/drawings/_rels/drawing1.xml.rels", drels.as_bytes()),
        ("xl/drawings/_rels/drawing2.xml.rels", drels2.as_bytes()),
        ("xl/ink/ink1.xml", first.as_bytes()),
        ("xl/ink/ink2.xml", second.as_bytes()),
        ("xl/media/image1.png", &png),
    ];
    let bytes = make_zip(&parts);
    crate::drawing::set_max_scan_part_for_test(Some(1));
    crate::drawing::push_mint_candidates([GUIDE.to_string()]);
    let (wb, report) = read_xlsx(&bytes).expect("reads");
    crate::drawing::set_max_scan_part_for_test(None);
    let keys: Vec<String> = wb.sheets.iter().flat_map(|s| s.shapes.iter()).filter_map(|s| s.ink.as_ref()?.key.clone()).collect();
    assert_eq!(keys.len(), 2, "{keys:?} {:?}", report.warnings);
    assert_ne!(keys[0].as_str(), GUIDE, "the earlier unkeyed stroke is rekeyed: {keys:?}");
    assert_eq!(keys[1].as_str(), GUIDE, "the persisted stroke keeps its key: {keys:?}");
    assert_ne!(keys[0], keys[1], "the two strokes never share a key: {keys:?}");
}

/// Two parts carrying the same GUID keep distinct hidden-sheet extras across a save and reopen:
/// each stroke's own draw order and brush subtype follow its distinct key.
#[test]
fn two_parts_with_the_same_guid_keep_distinct_extras_across_a_save() {
    let bytes = package_two_parts_with_guids("!0 !0,'100'100", "!400 !400,'500'500", Some(GUIDE), Some(GUIDE));
    let (mut wb, _) = read(&bytes);
    {
        let shapes = &mut Arc::make_mut(&mut wb.sheets[0]).shapes;
        assert_eq!(shapes.len(), 2, "{shapes:?}");
        for (i, shape) in shapes.iter_mut().enumerate() {
            let ink = shape.ink.as_mut().expect("an ink stroke");
            ink.tool = if i == 0 { InkTool::FountainPen } else { InkTool::BrushPen };
            ink.order = 3 + i as u32 * 5;
        }
    }
    let saved = write_xlsx(&wb).expect("writes");
    let (back, _) = read(&saved);
    let inks: Vec<&InkStyle> = back.sheets[0].shapes.iter().filter_map(|s| s.ink.as_ref()).collect();
    assert_eq!(inks.len(), 2, "both strokes keep their hidden-sheet extras");
    let keys: std::collections::HashSet<&str> = inks.iter().filter_map(|i| i.key.as_deref()).collect();
    assert_eq!(keys.len(), 2, "the duplicate GUID stays split: {keys:?}");
    let mut orders: Vec<u32> = inks.iter().map(|i| i.order).collect();
    orders.sort_unstable();
    assert_eq!(orders, vec![3, 8], "each stroke keeps its own order: {orders:?}");
    let tools: Vec<InkTool> = inks.iter().map(|i| i.tool).collect();
    assert!(tools.contains(&InkTool::FountainPen) && tools.contains(&InkTool::BrushPen), "each stroke keeps its own subtype: {tools:?}");
}

/// Two parts carrying the same GUID keep distinct stroke keys: the first part claims the GUID
/// into `ink_keys`, so the second part's `insert` finds the key already owned and mints a free
/// key instead. Consuming the reservation never removes the owned key.
#[test]
fn two_parts_with_the_same_guid_keep_distinct_stroke_keys() {
    // A copied sheet (or another tool's file) names both parts GUIDE.
    let bytes = package_two_parts_with_guids("!0 !0,'100'100", "!400 !400,'500'500", Some(GUIDE), Some(GUIDE));
    let (wb, _) = read(&bytes);
    let keys: Vec<String> = wb.sheets[0].shapes.iter().filter_map(|s| s.ink.as_ref()?.key.clone()).collect();
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert_eq!(keys[0].as_str(), GUIDE, "the first part claims its GUID: {keys:?}");
    assert_ne!(keys[1].as_str(), GUIDE, "the duplicate GUID is not reused: {keys:?}");
    assert_ne!(keys[0], keys[1], "each stroke keeps its own key: {keys:?}");
}

/// A drawing with two ink anchors: GUIDs come from `first_guid`/`second_guid`, so the builder
/// covers both the unkeyed and the duplicate-GUID shapes. Both ink parts hold one trace each.
fn package_two_parts_with_guids(first_trace: &str, second_trace: &str, first_guid: Option<&str>, second_guid: Option<&str>) -> Vec<u8> {
    let wb = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
    let wb_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{NS_REL}"><sheetData/><drawing r:id="rId1"/></worksheet>"#
    );
    let sheet_rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#
    );
    let drels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/customXml" Target="../ink/ink1.xml"/><Relationship Id="rId2" Type="{NS_REL}/customXml" Target="../ink/ink2.xml"/><Relationship Id="rId3" Type="{NS_REL}/image" Target="../media/image1.png"/></Relationships>"#
    );
    let root = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
    let ct = content_types_two();
    let drawing = drawing_two_anchors_with(first_guid, second_guid);
    let first = inkml(first_trace, false, PEN_PROPS);
    let second = inkml(second_trace, false, PEN_PROPS);
    let png = tiny_png();
    let parts: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", root.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/drawings/drawing1.xml", drawing.as_bytes()),
        ("xl/drawings/_rels/drawing1.xml.rels", drels.as_bytes()),
        ("xl/ink/ink1.xml", first.as_bytes()),
        ("xl/ink/ink2.xml", second.as_bytes()),
        ("xl/media/image1.png", &png),
    ];
    make_zip(&parts)
}

/// `[Content_Types].xml` declaring both ink parts and the picture fallback.
fn content_types_two() -> String {
    r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/xl/ink/ink1.xml" ContentType="application/inkml+xml"/><Override PartName="/xl/ink/ink2.xml" ContentType="application/inkml+xml"/></Types>"#.to_string()
}

/// An Excel-shaped drawing part with two ink anchors: GUIDs from the arguments.
fn drawing_two_anchors_with(first: Option<&str>, second: Option<&str>) -> String {
    let anchor = |rid: &str, id: u32, creation: Option<&str>| {
        let guid = creation
            .map(|c| format!(r#"<a16:creationId xmlns:a16="http://schemas.microsoft.com/office/drawing/2014/main" id="{c}"/>"#))
            .unwrap_or_default();
        format!(
            r#"<xdr:twoCellAnchor editAs="oneCell"><xdr:from><xdr:col>3</xdr:col><xdr:colOff>76200</xdr:colOff><xdr:row>5</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>4</xdr:col><xdr:colOff>228600</xdr:colOff><xdr:row>7</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><mc:AlternateContent xmlns:mc="{MC}"><mc:Choice xmlns:xdr14="{XDR14}" xmlns:aink="http://schemas.microsoft.com/office/drawing/2016/ink" Requires="xdr14 aink"><xdr:contentPart r:id="{rid}"><xdr14:nvContentPartPr><xdr14:cNvPr id="{id}" name="Ink {id}"><a:extLst><a:ext uri="{{FF2B5EF4-FFF2-40B4-BE49-F238E27FC236}}">{guid}</a:ext></a:extLst></xdr14:cNvPr><xdr14:cNvContentPartPr/></xdr14:nvContentPartPr><xdr14:nvPr macro=""/><xdr14:xfrm><a:off x="1905000" y="952500"/><a:ext cx="762000" cy="381000"/></a:xfrm></xdr:contentPart></mc:Choice><mc:Fallback><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="{id}" name="Ink {id}"/><xdr:cNvPicPr><a:picLocks noChangeAspect="1"/></xdr:cNvPicPr></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId3"/><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="762000" cy="381000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic></mc:Fallback></mc:AlternateContent><xdr:clientData/></xdr:twoCellAnchor>"#,
        )
    };
    format!(
        r#"<?xml version="1.0"?><xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{A}" xmlns:r="{NS_REL}">{}{}</xdr:wsDr>"#,
        anchor("rId1", 3, first),
        anchor("rId2", 4, second),
    )
}

/// A key that reached the model from JSON or a hand edit is replaced before it becomes an invalid creation id.
#[test]
fn an_invalid_stored_key_is_replaced_before_it_is_written() {
    // A key can reach the model from JSON or a hand edit; it must never become an invalid
    // `a16:creationId` in the file.
    let sheet = Sheet {
        shapes: vec![Shape {
            id: 11,
            kind: ShapeKind::Ink,
            anchor: Anchor { cell: CellRef::parse("B2").unwrap(), dx: 0.0, dy: 0.0, width: 60.0, height: 30.0, mode: AnchorMode::Absolute },
            fill: Color::Rgb(2 << 16),
            line: Color::Rgb(0x1F5FC9),
            text: "0,0;30,20".into(),
            format: Default::default(),
            math: Default::default(),
            rotation: 0.0,
            ink: Some(InkStyle { tool: InkTool::Pen, key: Some("{x}".into()), ..InkStyle::default() }),
        }],
        ..Sheet::new("Keys")
    };
    let wb = Workbook { sheets: vec![Arc::new(sheet)], ..Default::default() };
    let saved = write_xlsx(&wb).unwrap();
    let drawing = String::from_utf8(zip_part(&saved, "xl/drawings/drawing1.xml")).unwrap();
    let id = drawing
        .split("a16:creationId")
        .nth(1)
        .and_then(|s| s.split("id=\"").nth(1))
        .and_then(|s| s.split('"').next())
        .expect("the drawing carries a creation id");
    assert_eq!(gridcraft_model::ink_guid(id).as_deref(), Some(id), "{id} is an ST_Guid");
    assert_ne!(id, "{x}");
    // Reopening keeps that replacement, so the next save writes the same id.
    let (back, _) = read(&saved);
    assert_eq!(back.sheets[0].shapes[0].ink.as_ref().unwrap().key.as_deref(), Some(id));
}

/// The content-types part is read once for the whole workbook, not once per drawing part.
#[test]
fn the_content_types_part_is_read_once_for_the_whole_workbook() {
    // `[Content_Types].xml` is a whole-part decompression and parse, and every read spends the
    // package's budget. Two sheets with ink are two drawing parts: the declared InkML set is read
    // once, not once per drawing, and a drawing without a contentPart reads it not at all.
    let ink = |id: u32| Shape {
        id,
        kind: ShapeKind::Ink,
        anchor: Anchor { cell: CellRef::parse("B2").unwrap(), dx: 0.0, dy: 0.0, width: 60.0, height: 30.0, mode: AnchorMode::Absolute },
        fill: Color::Rgb(2 << 16),
        line: Color::Rgb(0x1F5FC9),
        text: "0,0;30,20".into(),
        format: Default::default(),
        math: Default::default(),
        rotation: 0.0,
        ink: Some(InkStyle { tool: InkTool::Pen, width_cm: 0.05, height_cm: 0.05, key: Some(GUIDE.into()), ..InkStyle::default() }),
    };
    let wb = Workbook {
        sheets: vec![Arc::new(Sheet { shapes: vec![ink(1)], ..Sheet::new("One") }), Arc::new(Sheet { shapes: vec![ink(2)], ..Sheet::new("Two") })],
        ..Default::default()
    };
    let (back, report) = read(&write_xlsx(&wb).unwrap());
    assert_eq!(back.sheets.len(), 2);
    assert!(back.sheets.iter().all(|s| s.shapes.len() == 1 && s.shapes[0].kind == ShapeKind::Ink), "both drawings keep their ink");
    assert_eq!(report.content_types_reads, 1, "read once per package, not once per drawing");
}

/// A key minted for a stroke no other stroke in the workbook holds, across parts.
#[test]
fn minted_ink_keys_never_repeat_a_workbook_id() {
    // A second trace in a part needs a new creation id. Minting against sets that live for the
    // whole workbook (rather than one part's keys) keeps two parts from handing out the same id.
    let mut held = std::collections::HashSet::new();
    let reserved = std::collections::HashSet::new();
    let a = crate::drawing::mint_ink_key(&mut held, &reserved);
    let b = crate::drawing::mint_ink_key(&mut held, &reserved);
    assert_ne!(a, b, "the second mint repeats an id the workbook already holds");
    held.insert("{11111111-2222-4333-8444-555555555555}".into());
    let c = crate::drawing::mint_ink_key(&mut held, &reserved);
    assert_ne!(c, "{11111111-2222-4333-8444-555555555555}", "a key already in the workbook is not minted again");
    assert!(held.iter().filter(|k| ***k == c).count() == 1, "the mint is reserved");
}

/// A brush that states a width but no height is as tall as it is wide, not the model's 0.05 cm.
#[test]
fn a_brush_without_a_height_is_as_tall_as_it_is_wide() {
    // The old reader compared against `InkStyle::default`'s height (0.05), so the missing-height
    // check never ran and a 0.35 cm brush read back 0.05 cm tall.
    const WIDTH_ONLY: &str = r##"<inkml:brushProperty name="width" value="0.35" units="cm"/>"##;
    let (wb, _) = read(&package("!0 !0,'1000 '1000", false, WIDTH_ONLY, true, true, true));
    let ink = ink_shape(&wb).ink.as_ref().expect("editable ink");
    close(ink.width_cm, 0.35);
    close(ink.height_cm, 0.35);
}

/// A stroke whose fallback picture does not fit the save's raster budget still gets its InkML
/// part, with a 1×1 transparent picture instead of an expensive one.
#[test]
fn a_fallback_picture_past_the_save_budget_is_a_placeholder() {
    let shape = Shape {
        id: 9,
        kind: ShapeKind::Ink,
        anchor: Anchor { cell: CellRef::parse("B2").unwrap(), dx: 0.0, dy: 0.0, width: 300.0, height: 200.0, mode: AnchorMode::Absolute },
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        text: "10,10;80,35".into(),
        format: Default::default(),
        math: Default::default(),
        rotation: 0.0,
        ink: Some(InkStyle { tool: InkTool::Pen, width_cm: 0.1, height_cm: 0.1, key: Some(GUIDE.into()), ..InkStyle::default() }),
    };
    let mut budget = 0u64;
    let parts =
        crate::drawing::ink_parts(&shape, &Sheet::new("x"), &gridcraft_model::Theme::default(), &mut budget).expect("the stroke is still native ink");
    assert!(parts.xml.contains("<inkml:trace"), "the InkML part is written");
    let reader = png::Decoder::new(std::io::Cursor::new(parts.png)).read_info().expect("a valid PNG");
    assert_eq!((reader.info().width, reader.info().height), (1, 1), "the placeholder is one transparent pixel");
    assert_eq!(budget, 0, "a placeholder spends nothing");
}

/// A horizontal stroke's centreline bounds are only one unit high; the fallback canvas still
/// includes the brush radius above and below so the picture is not clipped to a thin strip.
#[test]
fn a_horizontal_stroke_fallback_is_padded_by_the_brush_radius() {
    let shape = Shape {
        id: 11,
        kind: ShapeKind::Ink,
        anchor: Anchor { cell: CellRef::parse("B2").unwrap(), dx: 0.0, dy: 0.0, width: 90.0, height: 1.0, mode: AnchorMode::Absolute },
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        text: "10,10;80,10".into(),
        format: Default::default(),
        math: Default::default(),
        rotation: 0.0,
        ink: Some(InkStyle { tool: InkTool::Pen, width_cm: 0.4, height_cm: 0.4, key: Some(GUIDE.into()), ..InkStyle::default() }),
    };
    let shape = Shape { text: "10,0.5;80,0.5".into(), ..shape };
    let mut budget = 1_000_000u64;
    let parts = crate::drawing::ink_parts(&shape, &Sheet::new("x"), &gridcraft_model::Theme::default(), &mut budget).expect("native ink");
    let decoder = png::Decoder::new(std::io::Cursor::new(parts.png));
    let mut reader = decoder.read_info().expect("a valid PNG");
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    assert!(height > 1, "the 1-unit anchor is padded to the brush height, not clamped to one pixel: {height}");
    let mut buf = vec![0; reader.output_buffer_size().expect("output buffer size")];
    reader.next_frame(&mut buf).expect("frame");
    let row_has_ink = |y: u32| (0..width).any(|x| buf[((y * width + x) * 4 + 3) as usize] > 0);
    assert!(row_has_ink(height / 4) && row_has_ink(3 * height / 4), "the brush paints on both sides of the centreline");
}

/// A fallback whose budget covers the canvas but only part of the stroke is the placeholder, never
/// a dab: a reader that needs the picture must not see a dot where the stroke was.
#[test]
fn a_partial_fallback_picture_is_the_placeholder() {
    let shape = Shape {
        id: 10,
        kind: ShapeKind::Ink,
        anchor: Anchor { cell: CellRef::parse("B2").unwrap(), dx: 0.0, dy: 0.0, width: 300.0, height: 200.0, mode: AnchorMode::Absolute },
        fill: Color::Auto,
        line: Color::rgb(0x1F, 0x5F, 0xC9),
        text: "10,10;80,35".into(),
        format: Default::default(),
        math: Default::default(),
        rotation: 0.0,
        ink: Some(InkStyle { tool: InkTool::Pen, width_cm: 0.1, height_cm: 0.1, key: Some(GUIDE.into()), ..InkStyle::default() }),
    };
    // The 300x200 canvas plus two stamps fits, but the whole line needs far more.
    let mut budget = 300 * 200 + 100;
    let parts =
        crate::drawing::ink_parts(&shape, &Sheet::new("x"), &gridcraft_model::Theme::default(), &mut budget).expect("the stroke is still native ink");
    assert!(parts.xml.contains("<inkml:trace"), "the InkML part is written");
    let reader = png::Decoder::new(std::io::Cursor::new(parts.png)).read_info().expect("a valid PNG");
    assert_eq!((reader.info().width, reader.info().height), (1, 1), "a stroke the budget cannot paint whole is the placeholder");
    assert_eq!(budget, 300 * 200 + 100, "a placeholder spends nothing");
}
