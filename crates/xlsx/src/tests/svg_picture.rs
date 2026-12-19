//! #4481: an SVG picture's vector source survives an XLSX save. Excel stores an SVG as a PNG
//! fallback (`a:blip`) plus the vector in the `svgBlip` drawing extension; GridCraft used to read
//! and write only the fallback, so a save dropped the SVG part, its `svgBlip` and its relationship.

use std::io::Read;

use gridcraft_core::{CellRef, Value};
use gridcraft_model::{Anchor, Image, Sheet, Workbook};

use super::make_zip;
use crate::{read_xlsx, write_xlsx};

const NS_MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const NS_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

const SVG_EXT_URI: &str = crate::drawing::SVG_BLIP_EXT_URI;

fn png() -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend(std::iter::repeat_n(7u8, 64));
    v
}

fn svg() -> Vec<u8> {
    b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"8\" height=\"8\"></svg>".to_vec()
}

/// A one-sheet package whose picture is an SVG: `a:blip` (PNG, rId1) carrying the `svgBlip`
/// extension (SVG, rId2) under Excel's extension URI. `blip` is the `<a:blip …>…</a:blip>` element
/// the picture carries; `None` writes a blip with no raster embed, as a producer that stores only
/// the vector does.
fn package_with_svg_picture(blip: Option<&str>) -> Vec<u8> {
    let blip = blip
        .map(|b| b.replace("{SVG_EXT_URI}", SVG_EXT_URI))
        .unwrap_or_else(|| {
            format!(r#"<a:blip r:embed="rId1"><a:extLst><a:ext uri="{SVG_EXT_URI}"><asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:embed="rId2"/></a:ext></a:extLst></a:blip>"#)
        });
    let types = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/drawings/drawing1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/></Types>"#;
    let root_rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
    );
    let wb = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_REL}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let wb_rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
    );
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_REL}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>keep me</t></is></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#
    );
    let sheet_rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#
    );
    let drawing = format!(
        r#"<?xml version="1.0"?><xdr:wsDr xmlns:xdr="{NS_XDR}" xmlns:a="{NS_A}" xmlns:r="{NS_REL}"><xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="2" name="Picture 1" descr="Logo"/></xdr:nvPicPr><xdr:blipFill>{blip}<a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr/></xdr:pic><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#
    );
    let drawing_rels = if blip.contains("r:embed=\"rId2\"") {
        format!(
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/image" Target="../media/image1.png"/><Relationship Id="rId2" Type="{NS_REL}/image" Target="../media/image2.svg"/></Relationships>"#
        )
    } else {
        // A dangling vector reference: the blip names an rId the drawing's relationships do not
        // carry, as a damaged or hand-edited file might.
        format!(
            r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/image" Target="../media/image1.png"/></Relationships>"#
        )
    };
    make_zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/drawings/drawing1.xml", drawing.as_bytes()),
        ("xl/drawings/_rels/drawing1.xml.rels", drawing_rels.as_bytes()),
        ("xl/media/image1.png", &png()),
        ("xl/media/image2.svg", &svg()),
    ])
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

fn has_part(bytes: &[u8], name: &str) -> bool {
    zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap().file_names().any(|n| n.is_ok_and(|n| n == name))
}

/// A copy of the package whose `xl/media/image2.svg` entry is damaged in place: the CRC-32 stored
/// in its central-directory record is corrupted while the deflated payload stays intact, so the
/// entry decodes but no longer matches its checksum — a damaged part, as a transfer or disk error
/// would leave. Every other entry is untouched.
fn package_with_damaged_svg(bytes: &[u8]) -> Vec<u8> {
    const CD_SIG: u32 = 0x02014b50;
    let name = b"xl/media/image2.svg";
    let mut out = bytes.to_vec();
    let mut i = 0;
    while i + 46 <= out.len() {
        let sig = u32::from_le_bytes([out[i], out[i + 1], out[i + 2], out[i + 3]]);
        if sig == CD_SIG {
            let name_len = u16::from_le_bytes([out[i + 28], out[i + 29]]) as usize;
            if i + 46 + name_len <= out.len() && &out[i + 46..i + 46 + name_len] == name {
                // The CRC-32 sits at offset 16 of the central-directory file header.
                out[i + 16] ^= 0xFF;
                return out;
            }
        }
        i += 1;
    }
    panic!("no central-directory record for the SVG entry");
}

#[test]
fn an_svg_pictures_vector_source_survives_a_save() {
    let (imported, report) = read_xlsx(&package_with_svg_picture(None)).unwrap();
    assert!(report.warnings.iter().all(|w| !w.contains("SVG")), "{:?}", report.warnings);
    let img = &imported.sheets[0].images[0];
    assert_eq!(img.data.as_ref(), png().as_slice(), "the PNG fallback is kept");
    assert_eq!(img.svg.as_ref().map(|s| s.as_slice()), Some(svg().as_slice()), "the vector source is read into the model");

    // Save: the SVG part, its relationship and the `svgBlip` extension are all written back.
    let saved = write_xlsx(&imported).unwrap();
    assert!(has_part(&saved, "xl/media/image2.svg"), "the SVG media part is written");
    let drawing = part(&saved, "xl/drawings/drawing1.xml");
    assert!(drawing.contains("svgBlip"), "the drawing carries the svgBlip extension: {drawing}");
    assert!(drawing.contains(SVG_EXT_URI), "under Excel's extension URI");
    // The element's namespace must be declared on the root, or the file is not well-formed XML
    // for Excel even though GridCraft's own reader tolerates the undeclared prefix.
    assert!(
        drawing.contains("xmlns:asvg=\"http://schemas.microsoft.com/office/drawing/2016/SVG/main\""),
        "the asvg namespace is declared: {drawing}"
    );
    let rels = part(&saved, "xl/drawings/_rels/drawing1.xml.rels");
    assert!(rels.contains(".svg"), "a relationship points at the SVG part: {rels}");
    // The svgBlip's relationship id names the SVG part, not the PNG fallback.
    let svg_rel = rels
        .split("<Relationship ")
        .find(|r| r.contains(".svg"))
        .and_then(|r| r.split("Id=\"").nth(1).and_then(|s| s.split('"').next().map(str::to_string)));
    let embed = drawing.split("asvg:svgBlip").nth(1).and_then(|s| s.split("r:embed=\"").nth(1)).and_then(|s| s.split('"').next().map(str::to_string));
    assert!(embed.is_some() && svg_rel.is_some() && embed == svg_rel, "the svgBlip embeds the SVG relationship: {embed:?} {svg_rel:?}");

    // Reopen: the vector is still there, and a second save is stable.
    let (reopened, _) = read_xlsx(&saved).unwrap();
    assert_eq!(reopened.sheets[0].images[0].svg.as_ref().map(|s| s.as_slice()), Some(svg().as_slice()));
    let again = write_xlsx(&reopened).unwrap();
    assert!(has_part(&again, "xl/media/image2.svg"));
}

#[test]
fn a_picture_without_a_vector_source_is_unchanged() {
    let mut s = Sheet::new("Data");
    s.images.push(Image {
        id: 1,
        anchor: Anchor { cell: CellRef::parse("B2").unwrap(), width: 40.0, height: 30.0, ..Default::default() },
        data: png().into(),
        mime: "image/png".into(),
        alt: String::new(),
        svg: None,
    });
    let wb = Workbook { sheets: vec![std::sync::Arc::new(s)], ..Default::default() };
    let bytes = write_xlsx(&wb).unwrap();
    let drawing = part(&bytes, "xl/drawings/drawing1.xml");
    assert!(!drawing.contains("svgBlip"), "no extension is written for a plain picture: {drawing}");
    let (back, _) = read_xlsx(&bytes).unwrap();
    assert!(back.sheets[0].images[0].svg.is_none());
}

/// A picture whose blip carries only the `svgBlip` extension — no raster embed, as producers that
/// store the vector alone write it. The vector is kept (with a warning about the missing fallback)
/// and a save writes the vector back without an embed.
#[test]
fn an_svg_only_picture_keeps_its_vector() {
    let only_vector = r#"<a:blip><a:extLst><a:ext uri="{SVG_EXT_URI}"><asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:embed="rId2"/></a:ext></a:extLst></a:blip>"#;
    let (imported, report) = read_xlsx(&package_with_svg_picture(Some(only_vector))).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("no raster fallback")), "{:?}", report.warnings);
    let img = &imported.sheets[0].images[0];
    assert_eq!(img.svg.as_ref().map(|s| s.as_slice()), Some(svg().as_slice()), "the vector is read");
    assert!(img.data.is_empty(), "there are no raster bytes to read");
    let saved = write_xlsx(&imported).unwrap();
    assert!(has_part(&saved, "xl/media/image1.svg"), "the vector is written as the only media part");
    let drawing = part(&saved, "xl/drawings/drawing1.xml");
    assert!(drawing.contains("svgBlip") && drawing.contains(SVG_EXT_URI), "the extension is written back: {drawing}");
    // The blip element itself carries no raster embed; the only `r:embed` in the document is the
    // svgBlip's own vector reference, which is how a producer that writes no fallback does it.
    let blip_el = drawing.split("<a:blip").nth(1).and_then(|s| s.split('>').next());
    assert!(blip_el.is_some_and(|b| !b.contains("r:embed")), "the blip element carries no raster embed: {blip_el:?}");
    assert_eq!(drawing.matches("r:embed=").count(), 1, "the only embed is the svgBlip's vector reference: {drawing}");
    let (reopened, _) = read_xlsx(&saved).unwrap();
    assert_eq!(reopened.sheets[0].images[0].svg.as_ref().map(|s| s.as_slice()), Some(svg().as_slice()));
}

/// A damaged SVG part — its stored bytes no longer match the entry's CRC-32, as a transfer or disk
/// error would leave — must not take the sheet down with it. The warning is said, the sheet keeps
/// its cells and the PNG fallback, and the save stays valid.
#[test]
fn a_damaged_svg_part_warns_and_keeps_the_sheet_and_picture() {
    let bytes = package_with_svg_picture(None);
    let damaged = package_with_damaged_svg(&bytes);
    let (imported, report) = read_xlsx(&damaged).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("could not be read")), "the damaged vector is warned about: {:?}", report.warnings);
    let sheet = &imported.sheets[0];
    assert_eq!(sheet.value(CellRef::parse("A1").unwrap()), Value::Text("keep me".into()), "the sheet keeps its cells");
    let img = &sheet.images[0];
    assert_eq!(img.data.as_ref(), png().as_slice(), "the PNG fallback is kept");
    assert!(img.svg.is_none(), "the vector that could not be read is none");
    let saved = write_xlsx(&imported).unwrap();
    let (back, _) = read_xlsx(&saved).unwrap();
    assert_eq!(back.sheets[0].value(CellRef::parse("A1").unwrap()), Value::Text("keep me".into()));
    assert_eq!(back.sheets[0].images[0].data.as_ref(), png().as_slice());
}

/// A `svgBlip` whose relationship does not resolve — a dangling reference, as a damaged or
/// hand-edited file might carry. The warning is said, the raster picture is still kept, and the
/// save stays valid: a broken vector never refuses the picture.
#[test]
fn a_dangling_svg_relationship_warns_and_keeps_the_picture() {
    let dangling = r#"<a:blip r:embed="rId1"><a:extLst><a:ext uri="{SVG_EXT_URI}"><asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:embed="rId9"/></a:ext></a:extLst></a:blip>"#;
    let (imported, report) = read_xlsx(&package_with_svg_picture(Some(dangling))).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("no embedded relationship")), "the dangling vector is warned about: {:?}", report.warnings);
    let img = &imported.sheets[0].images[0];
    assert_eq!(img.data.as_ref(), png().as_slice(), "the raster picture is kept");
    assert!(img.svg.is_none(), "the vector that could not be read is none");
    let saved = write_xlsx(&imported).unwrap();
    let drawing = part(&saved, "xl/drawings/drawing1.xml");
    assert!(!drawing.contains("svgBlip"), "the save carries no dangling extension: {drawing}");
    let (back, _) = read_xlsx(&saved).unwrap();
    assert_eq!(back.sheets[0].images[0].data.as_ref(), png().as_slice());
}

/// Rewrites the central-directory **uncompressed-size** field (u32 LE at record offset 24) of the
/// named media entry, leaving every other byte of the archive untouched — a part that declares far
/// more than it stores, as a truncated or corrupted package would. Assumes the archive carries no
/// ZIP64 extra fields: `make_zip` cannot emit them at these sizes, and the zip reader only consults
/// them when the 32-bit slot holds the `0xFFFFFFFF` sentinel, so a future ZIP64-emitting writer
/// would make this rewrite fail loudly at the size assertion rather than pass silently.
fn rewrite_cd_uncompressed_size(bytes: &[u8], entry: &[u8], size: u32) -> Vec<u8> {
    const CD_SIG: u32 = 0x02014b50;
    let mut out = bytes.to_vec();
    let mut i = 0;
    while i + 46 <= out.len() {
        let sig = u32::from_le_bytes([out[i], out[i + 1], out[i + 2], out[i + 3]]);
        if sig == CD_SIG {
            let name_len = u16::from_le_bytes([out[i + 28], out[i + 29]]) as usize;
            if i + 46 + name_len <= out.len() && &out[i + 46..i + 46 + name_len] == entry {
                // The uncompressed size sits at offset 24 of the central-directory file header.
                out[i + 24..i + 28].copy_from_slice(&size.to_le_bytes());
                return out;
            }
        }
        i += 1;
    }
    panic!("no central-directory record for {}", String::from_utf8_lossy(entry));
}

/// Corrupts the central-directory CRC-32 (record offset 16) of every named entry, leaving the
/// payloads intact — each entry decodes but no longer matches its checksum, as a transfer or disk
/// error would leave.
fn damage_cd_crcs(bytes: &[u8], entries: &[&[u8]]) -> Vec<u8> {
    const CD_SIG: u32 = 0x02014b50;
    let mut out = bytes.to_vec();
    let mut damaged = 0;
    let mut i = 0;
    while i + 46 <= out.len() {
        let sig = u32::from_le_bytes([out[i], out[i + 1], out[i + 2], out[i + 3]]);
        if sig == CD_SIG {
            let name_len = u16::from_le_bytes([out[i + 28], out[i + 29]]) as usize;
            if i + 46 + name_len <= out.len() && entries.iter().any(|e| &out[i + 46..i + 46 + name_len] == *e) {
                out[i + 16] ^= 0xFF;
                damaged += 1;
            }
        }
        i += 1;
    }
    assert_eq!(damaged, entries.len(), "every named entry has a central-directory record");
    out
}

/// A one-sheet package with TWO SVG pictures, each a PNG fallback plus its `svgBlip` vector:
/// rId1→image1.png with svgBlip rId2→image2.svg, rId3→image3.png with svgBlip rId4→image4.svg.
fn package_with_two_svg_pictures() -> Vec<u8> {
    let svg_b = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"9\" height=\"9\"></svg>".to_vec();
    let svg_ext = |rid: &str| {
        format!(r#"<a:extLst><a:ext uri="{SVG_EXT_URI}"><asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:embed="{rid}"/></a:ext></a:extLst>"#)
            .replace("{SVG_EXT_URI}", SVG_EXT_URI)
    };
    let pic = |id: u32, name: &str, rid: &str, svg_rid: &str| {
        format!(
            r#"<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="{id}" name="{name}" descr="Logo"/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="{rid}">{svg}</a:blip><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr/></xdr:pic>"#,
            svg = svg_ext(svg_rid)
        )
    };
    let types = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/drawings/drawing1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/></Types>"#;
    let root_rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
    );
    let wb = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_REL}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let wb_rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
    );
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_REL}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>keep me</t></is></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#
    );
    let sheet_rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#
    );
    let anchor_open = r#"<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>"#;
    let anchor_close = "</xdr:twoCellAnchor>";
    let anchor1 = format!("{anchor_open}{}{anchor_close}", pic(2, "Picture 1", "rId1", "rId2"));
    let anchor2 = format!("{anchor_open}{}{anchor_close}", pic(3, "Picture 2", "rId3", "rId4"));
    let drawing = format!(
        r#"<?xml version="1.0"?><xdr:wsDr xmlns:xdr="{NS_XDR}" xmlns:a="{NS_A}" xmlns:r="{NS_REL}">{anchor1}<xdr:clientData/>{anchor2}<xdr:clientData/></xdr:wsDr>"#
    );
    let drawing_rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{NS_REL}/image" Target="../media/image1.png"/><Relationship Id="rId2" Type="{NS_REL}/image" Target="../media/image2.svg"/><Relationship Id="rId3" Type="{NS_REL}/image" Target="../media/image3.png"/><Relationship Id="rId4" Type="{NS_REL}/image" Target="../media/image4.svg"/></Relationships>"#
    );
    make_zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/drawings/drawing1.xml", drawing.as_bytes()),
        ("xl/drawings/_rels/drawing1.xml.rels", drawing_rels.as_bytes()),
        ("xl/media/image1.png", &png()),
        ("xl/media/image2.svg", &svg()),
        ("xl/media/image3.png", &png()),
        ("xl/media/image4.svg", svg_b.as_slice()),
    ])
}

/// An SVG vector part that declares far more than it stores — over both the new 64 MiB allowance
/// and the old 512 MiB one — is warned about and skipped: the sheet keeps its cells and the PNG
/// fallback, and the save stays valid. (Fix 1: bounded allowance + warn+skip for every failure.)
#[test]
fn an_oversized_svg_vector_is_warned_and_the_sheet_survives() {
    let bytes = package_with_svg_picture(None);
    let oversized = rewrite_cd_uncompressed_size(&bytes, b"xl/media/image2.svg", 600 * 1024 * 1024);
    let (imported, report) = read_xlsx(&oversized).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("was not read")), "the oversized vector is warned about: {:?}", report.warnings);
    let sheet = &imported.sheets[0];
    assert_eq!(sheet.value(CellRef::parse("A1").unwrap()), Value::Text("keep me".into()), "the sheet keeps its cells");
    let img = &sheet.images[0];
    assert_eq!(img.data.as_ref(), png().as_slice(), "the PNG fallback is kept");
    assert!(img.svg.is_none(), "the oversized vector is none");
    let saved = write_xlsx(&imported).unwrap();
    let (back, _) = read_xlsx(&saved).unwrap();
    assert_eq!(back.sheets[0].value(CellRef::parse("A1").unwrap()), Value::Text("keep me".into()));
    assert_eq!(back.sheets[0].images[0].data.as_ref(), png().as_slice());
}

/// Two damaged SVG vectors in one workbook must not sink it: at the old 512 MiB allowance the two
/// failed reads exhausted the package's 1 GB budget and the whole workbook was refused. With the
/// bounded allowance both are warned about and both pictures keep their PNG fallback. (Fix 1.)
#[test]
fn two_damaged_svg_vectors_still_keep_the_sheet_and_both_pictures() {
    let bytes = package_with_two_svg_pictures();
    let damaged = damage_cd_crcs(&bytes, &[b"xl/media/image2.svg", b"xl/media/image4.svg"]);
    let (imported, report) = read_xlsx(&damaged).unwrap();
    let could_not = report.warnings.iter().filter(|w| w.contains("could not be read")).count();
    assert_eq!(could_not, 2, "both damaged vectors are warned about: {:?}", report.warnings);
    let sheet = &imported.sheets[0];
    assert_eq!(sheet.value(CellRef::parse("A1").unwrap()), Value::Text("keep me".into()), "the sheet keeps its cells");
    assert_eq!(sheet.images.len(), 2, "both pictures are kept");
    assert_eq!(sheet.images[0].data.as_ref(), png().as_slice(), "the first PNG fallback is kept");
    assert_eq!(sheet.images[1].data.as_ref(), png().as_slice(), "the second PNG fallback is kept");
    assert!(sheet.images[0].svg.is_none() && sheet.images[1].svg.is_none(), "both damaged vectors are none");
    let saved = write_xlsx(&imported).unwrap();
    let (back, _) = read_xlsx(&saved).unwrap();
    assert_eq!(back.sheets[0].value(CellRef::parse("A1").unwrap()), Value::Text("keep me".into()));
    assert_eq!(back.sheets[0].images.len(), 2);
}

/// The writer enforces the reader's size contract: a model carrying an SVG vector over the
/// allowance is refused before anything is written, rather than saving a file the reader would
/// drop the vector from. Only a hand-built model can carry one this large.
#[test]
fn an_oversized_svg_vector_is_refused_on_save() {
    let mut s = Sheet::new("Data");
    s.images.push(Image {
        id: 1,
        anchor: Anchor { cell: CellRef::parse("B2").unwrap(), width: 40.0, height: 30.0, ..Default::default() },
        data: png().into(),
        mime: "image/png".into(),
        alt: String::new(),
        // One byte over the reader's allowance: the writer must refuse, not write a file the
        // reader would come back and strip the vector from.
        svg: Some(vec![b'x'; crate::drawing::MAX_SVG_PART_BYTES as usize + 1].into()),
    });
    let wb = Workbook { sheets: vec![std::sync::Arc::new(s)], ..Default::default() };
    assert!(matches!(write_xlsx(&wb), Err(crate::IoError::Format(ref m)) if m.contains("larger than")), "an oversized vector is refused on save");

    // At the allowance the vector is kept and the file round-trips.
    let mut at_limit = Sheet::new("Data");
    at_limit.images.push(Image {
        id: 1,
        anchor: Anchor { cell: CellRef::parse("B2").unwrap(), width: 40.0, height: 30.0, ..Default::default() },
        data: png().into(),
        mime: "image/png".into(),
        alt: String::new(),
        svg: Some(vec![b'x'; crate::drawing::MAX_SVG_PART_BYTES as usize].into()),
    });
    let wb = Workbook { sheets: vec![std::sync::Arc::new(at_limit)], ..Default::default() };
    let bytes = write_xlsx(&wb).unwrap();
    let (back, _) = read_xlsx(&bytes).unwrap();
    assert_eq!(back.sheets[0].images[0].svg.as_ref().map(|s| s.len()), Some(crate::drawing::MAX_SVG_PART_BYTES as usize));
}
