//! Pass-through of unmodelled package content (custom XML, external links, connections, query
//! tables, printer settings, form controls, OLE objects). Packages are built in code.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;

use gridcraft_model::Sheet;

use super::make_zip;
use crate::package::{normalize, resolve, split_dir};
use crate::xml;
use crate::{read_xlsx, write_xlsx};

const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const PRINTER: &[u8] = &[0, 1, 2, 3, 250, 251, 252, 253, 9, 9, 9];
const OLE: &[u8] = b"\xD0\xCF\x11\xE0 not really a compound file";
const EMF: &[u8] = b"\x01\x00\x00\x00 preview";
const CUSTOM_XML: &str = r#"<?xml version="1.0"?><root xmlns="urn:example:data"><v>42</v></root>"#;
const CUSTOM_PROPS: &str = r#"<?xml version="1.0"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"/>"#;

fn rels(items: &[(&str, &str, &str)]) -> String {
    let mut s = String::from(r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#);
    for (id, ty, target) in items {
        let ty = if ty.starts_with("http") { ty.to_string() } else { format!("{NS_R}/{ty}") };
        let ext = if target.contains("://") { r#" TargetMode="External""# } else { "" };
        s.push_str(&format!(r#"<Relationship Id="{id}" Type="{ty}" Target="{target}"{ext}/>"#));
    }
    s.push_str("</Relationships>");
    s
}

const CONTENT_TYPES: &str = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="bin" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.printerSettings"/><Default Extension="emf" ContentType="image/x-emf"/><Default Extension="vml" ContentType="application/vnd.openxmlformats-officedocument.vmlDrawing"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/embeddings/oleObject1.bin" ContentType="application/vnd.openxmlformats-officedocument.oleObject"/><Override PartName="/customXml/itemProps1.xml" ContentType="application/vnd.openxmlformats-officedocument.customXmlProperties+xml"/><Override PartName="/xl/externalLinks/externalLink1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.externalLink+xml"/><Override PartName="/xl/connections.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml"/><Override PartName="/xl/queryTables/queryTable1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.queryTable+xml"/><Override PartName="/xl/ctrlProps/ctrlProp1.xml" ContentType="application/vnd.ms-excel.controlproperties+xml"/><Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/><Override PartName="/xl/comments1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml"/></Types>"#;

const EXTERNAL_LINK: &str = r#"<?xml version="1.0"?><externalLink xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><externalBook r:id="rId1"><sheetNames><sheetName val="Sheet1"/></sheetNames><sheetDataSet><sheetData sheetId="0"><row r="1"><cell r="A1"><v>7</v></cell></row></sheetData></sheetDataSet></externalBook></externalLink>"#;
const CONNECTIONS: &str = r#"<?xml version="1.0"?><connections xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><connection id="1" name="Query" type="5" refreshedVersion="6"><dbPr connection="Provider=Example" command="SELECT 1"/></connection></connections>"#;
const QUERY_TABLE: &str = r#"<?xml version="1.0"?><queryTable xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" name="ExternalData_1" connectionId="1" autoFormatId="16" applyNumberFormats="0" applyBorderFormats="0" applyFontFormats="0" applyPatternFormats="0" applyAlignmentFormats="0" applyWidthHeightFormats="0"/>"#;
const QUERY_TABLE_TYPES: &str = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/connections.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml"/><Override PartName="/xl/queryTables/queryTable1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.queryTable+xml"/><Override PartName="/xl/tables/table1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml"/></Types>"#;
const CTRL_PROP: &str = r#"<?xml version="1.0"?><formControlPr xmlns="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" objectType="CheckBox" fmlaLink="$C$1" lockText="1"/>"#;
const COMMENTS: &str = r#"<?xml version="1.0"?><comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><authors><author>A</author></authors><commentList><comment ref="A1" authorId="0"><text><t>note</t></text></comment></commentList></comments>"#;
const VML: &str = r##"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:x="urn:schemas-microsoft-com:office:excel"><o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data="1"/></o:shapelayout><v:shapetype id="_x0000_t75" coordsize="21600,21600" o:spt="75"/><v:shape id="_x0000_s1025" type="#_x0000_t75" style="position:absolute"><v:imagedata o:relid="rId1" o:title=""/><x:ClientData ObjectType="Pict"><x:Anchor>1, 0, 1, 0, 3, 0, 5, 0</x:Anchor><x:CF>Pict</x:CF></x:ClientData></v:shape><v:shape id="_x0000_s1026" type="#_x0000_t201" style="position:absolute"><x:ClientData ObjectType="Checkbox"><x:Anchor>4, 0, 1, 0, 6, 0, 2, 0</x:Anchor><x:FmlaLink>$C$1</x:FmlaLink></x:ClientData></v:shape><v:shape id="_x0000_s1027" type="#_x0000_t202" style="position:absolute"><v:textbox><div>old note<br></div></v:textbox><x:ClientData ObjectType="Note"><x:Row>0</x:Row><x:Column>0</x:Column></x:ClientData></v:shape></xml>"##;

/// A workbook with every kind of kept content: package root custom properties, custom XML, an
/// external link (with formulas using it), a connection, and on sheet "Data" a query table,
/// printer settings, an OLE object (in `mc:AlternateContent`), a form control, a note and the VML
/// drawing all of them share.
fn rich_package() -> Vec<u8> {
    rich_package_with(CONTENT_TYPES, false)
}

/// [`rich_package`] with other content types; `twin` makes sheet "Other" a copy of "Data" that
/// shares its VML drawing and embedded parts.
fn rich_package_with(content_types: &str, twin: bool) -> Vec<u8> {
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/><sheet name="Other" sheetId="2" r:id="rId2"/></sheets><externalReferences><externalReference r:id="rId3"/></externalReferences><definedNames><definedName name="ExternalData_1" localSheetId="0" hidden="1">Data!$E$1:$E$2</definedName></definedNames></workbook>"#
    );
    let sheet1 = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" mc:Ignorable="x14"><sheetData><row r="1"><c r="A1"><f>[1]Sheet1!$A$1</f><v>7</v></c><c r="B1"><f>SUM([1]Sheet1!A1:A3)*2</f><v>14</v></c></row></sheetData><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/><pageSetup orientation="landscape" r:id="rId1"/><legacyDrawing r:id="rId2"/><mc:AlternateContent><mc:Choice Requires="x14"><oleObjects><mc:AlternateContent><mc:Choice Requires="x14"><oleObject progId="Package" shapeId="1025" r:id="rId3"><objectPr defaultSize="0" r:id="rId4"><anchor moveWithCells="1"><from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></from><to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>5</xdr:row><xdr:rowOff>0</xdr:rowOff></to></anchor></objectPr></oleObject></mc:Choice><mc:Fallback><oleObject progId="Package" shapeId="1025" r:id="rId3"/></mc:Fallback></mc:AlternateContent></oleObjects></mc:Choice></mc:AlternateContent><controls><control shapeId="1026" r:id="rId5" name="Check Box 1"/></controls></worksheet>"#
    );
    let sheet2 = if twin {
        sheet1.clone()
    } else {
        format!(r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}"><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData></worksheet>"#)
    };
    let root_rels = rels(&[("rId1", "officeDocument", "xl/workbook.xml"), ("rId2", "custom-properties", "docProps/custom.xml")]);
    let wb_rels = rels(&[
        ("rId1", "worksheet", "worksheets/sheet1.xml"),
        ("rId2", "worksheet", "worksheets/sheet2.xml"),
        ("rId3", "externalLink", "externalLinks/externalLink1.xml"),
        ("rId4", "customXml", "../customXml/item1.xml"),
        ("rId5", "connections", "connections.xml"),
    ]);
    let sheet1_rels = rels(&[
        ("rId1", "printerSettings", "../printerSettings/printerSettings1.bin"),
        ("rId2", "vmlDrawing", "../drawings/vmlDrawing1.vml"),
        ("rId3", "oleObject", "../embeddings/oleObject1.bin"),
        ("rId4", "image", "../media/image1.emf"),
        ("rId5", "http://schemas.openxmlformats.org/officeDocument/2006/relationships/ctrlProp", "../ctrlProps/ctrlProp1.xml"),
        ("rId6", "queryTable", "../queryTables/queryTable1.xml"),
        ("rId7", "comments", "../comments1.xml"),
    ]);
    let custom_rels = rels(&[("rId1", "customXmlProps", "itemProps1.xml")]);
    let link_rels = rels(&[("rId1", "externalLinkPath", "file:///C:/never/opened/Book2.xlsx")]);
    let vml_rels = rels(&[("rId1", "image", "../media/image1.emf")]);
    let item_props = r#"<?xml version="1.0"?><ds:datastoreItem ds:itemID="{11111111-2222-3333-4444-555555555555}" xmlns:ds="http://schemas.openxmlformats.org/officeDocument/2006/customXml"/>"#;
    let mut files: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("docProps/custom.xml", CUSTOM_PROPS.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet1.as_bytes()),
        ("xl/worksheets/sheet2.xml", sheet2.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet1_rels.as_bytes()),
        ("xl/printerSettings/printerSettings1.bin", PRINTER),
        ("xl/drawings/vmlDrawing1.vml", VML.as_bytes()),
        ("xl/drawings/_rels/vmlDrawing1.vml.rels", vml_rels.as_bytes()),
        ("xl/embeddings/oleObject1.bin", OLE),
        ("xl/media/image1.emf", EMF),
        ("xl/ctrlProps/ctrlProp1.xml", CTRL_PROP.as_bytes()),
        ("xl/queryTables/queryTable1.xml", QUERY_TABLE.as_bytes()),
        ("xl/comments1.xml", COMMENTS.as_bytes()),
        ("customXml/item1.xml", CUSTOM_XML.as_bytes()),
        ("customXml/_rels/item1.xml.rels", custom_rels.as_bytes()),
        ("customXml/itemProps1.xml", item_props.as_bytes()),
        ("xl/externalLinks/externalLink1.xml", EXTERNAL_LINK.as_bytes()),
        ("xl/externalLinks/_rels/externalLink1.xml.rels", link_rels.as_bytes()),
        ("xl/connections.xml", CONNECTIONS.as_bytes()),
    ];
    if twin {
        files.push(("xl/worksheets/_rels/sheet2.xml.rels", sheet1_rels.as_bytes()));
    }
    make_zip(&files)
}

/// An unpacked package: parts by name, content types, resolved relationships.
struct Unpacked {
    parts: HashMap<String, Vec<u8>>,
}

/// (id, type, resolved target, external)
type RelList = Vec<(String, String, String, bool)>;

impl Unpacked {
    fn new(bytes: &[u8]) -> Unpacked {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut parts = HashMap::new();
        for i in 0..z.len() {
            let mut f = z.by_index(i).unwrap();
            let mut v = vec![];
            f.read_to_end(&mut v).unwrap();
            parts.insert(f.name().unwrap().to_string(), v);
        }
        Unpacked { parts }
    }
    fn text(&self, name: &str) -> String {
        String::from_utf8(self.parts.get(name).unwrap_or_else(|| panic!("no part {name}")).clone()).unwrap()
    }
    fn rels(&self, part: &str) -> RelList {
        let (dir, file) = split_dir(part);
        let name = if dir.is_empty() { format!("_rels/{file}.rels") } else { format!("{dir}/_rels/{file}.rels") };
        let Some(b) = self.parts.get(&name) else { return vec![] };
        let root = xml::parse(b).unwrap();
        root.kids("Relationship")
            .map(|r| {
                let ext = r.attr("TargetMode") == Some("External");
                let t = r.attr("Target").unwrap();
                (r.attr("Id").unwrap().into(), r.attr("Type").unwrap().into(), if ext { t.into() } else { resolve(dir, t) }, ext)
            })
            .collect()
    }
    fn target(&self, part: &str, id: &str) -> (String, String) {
        let r = self.rels(part).into_iter().find(|r| r.0 == id).unwrap_or_else(|| panic!("{part}: no relationship {id}"));
        (r.1, r.2)
    }
    /// Every part has a content type, every internal relationship target exists, rel ids are
    /// unique per part.
    fn assert_valid(&self) {
        let types = xml::parse(self.parts.get("[Content_Types].xml").unwrap()).unwrap();
        let defaults: Vec<String> = types.kids("Default").map(|d| d.attr("Extension").unwrap().to_ascii_lowercase()).collect();
        let overrides: Vec<String> = types.kids("Override").map(|d| normalize(d.attr("PartName").unwrap())).collect();
        let mut seen_override = std::collections::HashSet::new();
        for o in &overrides {
            assert!(seen_override.insert(o.clone()), "duplicate override {o}");
            assert!(self.parts.keys().any(|p| normalize(p) == *o), "override for a missing part {o}");
        }
        for name in self.parts.keys().filter(|n| *n != "[Content_Types].xml") {
            let ext = name.rsplit('.').next().unwrap().to_ascii_lowercase();
            assert!(overrides.contains(&normalize(name)) || defaults.contains(&ext), "{name} has no content type");
            if name.ends_with(".rels") {
                let source = name.replace("_rels/", "").trim_end_matches(".rels").to_string();
                let rels = self.rels(&source);
                let mut ids = std::collections::HashSet::new();
                for (id, _, target, ext) in rels {
                    assert!(ids.insert(id.clone()), "{name}: duplicate id {id}");
                    if !ext {
                        assert!(self.parts.keys().any(|p| normalize(p) == normalize(&target)), "{name}: {id} → missing {target}");
                    }
                }
            }
        }
    }
    /// The part holding exactly `data`.
    fn find(&self, data: &[u8]) -> Vec<&String> {
        self.parts.iter().filter(|(_, v)| v.as_slice() == data).map(|(k, _)| k).collect()
    }
}

/// The value of attribute `attr` of the first `<tag …>` in `x` (`r:id` of `<pageSetup`).
fn attr_of(x: &str, tag: &str, attr: &str) -> String {
    let i = x.find(&format!("<{tag} ")).unwrap_or_else(|| panic!("no <{tag}> in {x}"));
    let head = &x[i..i + x[i..].find('>').unwrap()];
    let j = head.find(&format!(" {attr}=\"")).unwrap_or_else(|| panic!("no {attr} in {head}")) + attr.len() + 3;
    head[j..j + head[j..].find('"').unwrap()].to_string()
}

fn sheet_part(u: &Unpacked, sheet: &str) -> String {
    let wb = u.text("xl/workbook.xml");
    let i = wb.find(&format!("<sheet name=\"{sheet}\"")).unwrap();
    let id = attr_of(&wb[i..], "sheet", "r:id");
    u.target("xl/workbook.xml", &id).1
}

#[test]
fn unmodelled_parts_survive_a_round_trip() {
    let (wb, rep) = read_xlsx(&rich_package()).unwrap();
    assert!(wb.preserved.is_some(), "{:?}", rep.warnings);
    let data = wb.sheet(0).unwrap();
    assert!(data.preserved.is_some(), "{:?}", rep.warnings);
    assert!(!rep.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep.warnings);
    assert_eq!(data.comments.len(), 1, "the note is modelled");

    let out = write_xlsx(&wb).unwrap();
    let u = Unpacked::new(&out);
    u.assert_valid();
    assert_kept_workbook_parts(&u);
    let sheet = sheet_part(&u, "Data");
    let sx = u.text(&sheet);
    assert_kept_sheet_parts(&u, &sheet, &sx);
    assert_round_trip_kept_content(&wb, &out);
}

fn assert_kept_workbook_parts(u: &Unpacked) {
    // Every kept part is in the output byte for byte.
    for d in [
        PRINTER,
        OLE,
        EMF,
        CUSTOM_XML.as_bytes(),
        CUSTOM_PROPS.as_bytes(),
        EXTERNAL_LINK.as_bytes(),
        CONNECTIONS.as_bytes(),
        QUERY_TABLE.as_bytes(),
        CTRL_PROP.as_bytes(),
    ] {
        assert_eq!(u.find(d).len(), 1, "kept part missing or duplicated: {}", String::from_utf8_lossy(d));
    }
    // Package root: custom properties.
    assert!(u.rels("").iter().any(|r| r.1.ends_with("/custom-properties") && u.parts.get(&r.2).is_some_and(|b| b == CUSTOM_PROPS.as_bytes())));
    // Workbook: external link in <externalReferences>, its path kept as an external target.
    let wbx = u.text("xl/workbook.xml");
    let link_id = attr_of(&wbx, "externalReference", "r:id");
    let (ty, link) = u.target("xl/workbook.xml", &link_id);
    assert!(ty.ends_with("/externalLink"));
    assert_eq!(u.parts.get(&link).unwrap(), EXTERNAL_LINK.as_bytes());
    let path = u.rels(&link);
    assert_eq!(path.len(), 1);
    assert_eq!((path[0].0.as_str(), path[0].2.as_str(), path[0].3), ("rId1", "file:///C:/never/opened/Book2.xlsx", true));
    assert!(wbx.find("</sheets>").unwrap() < wbx.find("<externalReferences").unwrap());
    assert!(wbx.find("<externalReferences").unwrap() < wbx.find("<definedNames").unwrap());
    // The custom XML item keeps its properties part.
    let item = u.find(CUSTOM_XML.as_bytes())[0].clone();
    assert!(u.rels(&item).iter().any(|r| r.1.ends_with("/customXmlProps")));
    // Formulas using the link are written as they were.
    let sheet = sheet_part(u, "Data");
    let sx = u.text(&sheet);
    assert!(sx.contains("<f>[1]Sheet1!$A$1</f>"), "{sx}");
    assert!(sx.contains("<f>SUM([1]Sheet1!A1:A3)*2</f>"), "{sx}");
}

fn assert_kept_sheet_parts(u: &Unpacked, sheet: &str, sx: &str) {
    // Printer settings (#324).
    let ps = attr_of(sx, "pageSetup", "r:id");
    let (ty, target) = u.target(sheet, &ps);
    assert!(ty.ends_with("/printerSettings"));
    assert_eq!(u.parts.get(&target).unwrap(), PRINTER);
    // The OLE object and its preview image, re-linked.
    let ole = attr_of(sx, "oleObject", "r:id");
    assert_eq!(u.parts.get(&u.target(sheet, &ole).1).unwrap(), OLE);
    let preview = attr_of(sx, "objectPr", "r:id");
    assert_eq!(u.parts.get(&u.target(sheet, &preview).1).unwrap(), EMF);
    // Namespace declarations travel with the fragment.
    assert_eq!(attr_of(sx, "mc:AlternateContent", "xmlns:mc"), "http://schemas.openxmlformats.org/markup-compatibility/2006");
    assert_eq!(attr_of(sx, "mc:AlternateContent", "xmlns:x14"), "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main");
    // The form control.
    let ctrl = attr_of(sx, "control", "r:id");
    assert_eq!(u.parts.get(&u.target(sheet, &ctrl).1).unwrap(), CTRL_PROP.as_bytes());
    // Schema order: pageSetup < legacyDrawing < oleObjects < controls.
    let pos = |t: &str| sx.find(t).unwrap_or_else(|| panic!("no {t}"));
    assert!(pos("<pageSetup") < pos("<legacyDrawing") && pos("<legacyDrawing") < pos("<oleObjects") && pos("<oleObjects") < pos("<controls"));
    // Query table: a sheet relationship only.
    assert!(u.rels(sheet).iter().any(|r| r.1.ends_with("/queryTable") && u.parts.get(&r.2).is_some_and(|b| b == QUERY_TABLE.as_bytes())));
    // One VML drawing: the kept control shapes plus GridCraft's note, in a fresh shape block.
    let vml_id = attr_of(sx, "legacyDrawing", "r:id");
    let vml_part = u.target(sheet, &vml_id).1;
    let vml = u.text(&vml_part);
    assert!(vml.contains("_x0000_s1025") && vml.contains("_x0000_s1026"));
    assert!(!vml.contains("old note") && !vml.contains("_x0000_s1027"), "the source's note shape is replaced");
    assert_eq!(vml.matches("ObjectType=\"Note\"").count(), 1);
    assert!(vml.contains("_x0000_s2049") && vml.contains("data=\"1,2\""), "{vml}");
    let img = u.rels(&vml_part);
    assert_eq!(img.len(), 1);
    assert_eq!(u.parts.get(&img[0].2).unwrap(), EMF);
}

fn assert_round_trip_kept_content(wb: &gridcraft_model::Workbook, out: &[u8]) {
    // Reading the output keeps the same content again.
    let (wb2, rep2) = read_xlsx(out).unwrap();
    assert!(!rep2.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep2.warnings);
    let a = wb.sheet(0).unwrap().preserved.as_deref().unwrap();
    let b = wb2.sheet(0).unwrap().preserved.as_deref().unwrap();
    let mut da: Vec<&[u8]> = a.parts.iter().map(|p| &*p.data).collect();
    let mut db: Vec<&[u8]> = b.parts.iter().map(|p| &*p.data).collect();
    da.sort();
    db.sort();
    assert_eq!(da, db);
    assert_eq!(a.elements.len(), b.elements.len());
    assert_eq!(wb.preserved.as_deref().unwrap().parts.len(), wb2.preserved.as_deref().unwrap().parts.len());
}

#[test]
fn edited_workbooks_keep_consistent_relationships() {
    let (mut wb, _) = read_xlsx(&rich_package()).unwrap();
    // Insert a sheet before, rename the sheet with controls, drop its note, edit a cell.
    wb.sheets.insert(0, Arc::new(Sheet::new("New")));
    let s = wb.sheet_mut(1).unwrap();
    s.name = "Renamed".into();
    s.comments.clear();
    s.set_value(gridcraft_core::CellRef::new(5, 5), gridcraft_core::Value::Number(3.0));
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    let sheet = sheet_part(&u, "Renamed");
    assert_eq!(sheet, "xl/worksheets/sheet2.xml");
    let sx = u.text(&sheet);
    assert_eq!(u.parts.get(&u.target(&sheet, &attr_of(&sx, "pageSetup", "r:id")).1).unwrap(), PRINTER);
    assert_eq!(u.parts.get(&u.target(&sheet, &attr_of(&sx, "control", "r:id")).1).unwrap(), CTRL_PROP.as_bytes());
    // Without notes the kept VML is written on its own, still without the old note.
    let vml = u.text(&u.target(&sheet, &attr_of(&sx, "legacyDrawing", "r:id")).1);
    assert!(vml.contains("_x0000_s1026") && !vml.contains("ObjectType=\"Note\""));
    assert!(!u.text("xl/worksheets/sheet1.xml").contains("pageSetup orientation=\"landscape\" r:id"));

    // Deleting the sheet drops its content; workbook-level content stays.
    wb.sheets.remove(1);
    wb.names_mut().clear();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    for d in [PRINTER, OLE, EMF, QUERY_TABLE.as_bytes(), CTRL_PROP.as_bytes()] {
        assert!(u.find(d).is_empty());
    }
    for d in [CUSTOM_XML.as_bytes(), EXTERNAL_LINK.as_bytes(), CONNECTIONS.as_bytes(), CUSTOM_PROPS.as_bytes()] {
        assert_eq!(u.find(d).len(), 1);
    }
}

/// #324: an openpyxl-style workbook whose sheet carries printer settings.
#[test]
fn printer_settings_and_page_setup_id_survive_save() {
    let ct = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="bin" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.printerSettings"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/></Types>"#;
    let bin: Vec<u8> = (0..=255u8).cycle().take(1024).collect();
    let pkg = super::minimal(
        r#"<sheetData><row r="1"><c r="A1"><v>42.1</v></c></row></sheetData><pageMargins left="0.75" right="0.75" top="1" bottom="1" header="0.5" footer="0.5"/><pageSetup orientation="landscape" r:id="rIdPs1"/>"#,
        &[("xl/worksheets/_rels/sheet1.xml.rels", &rels(&[("rIdPs1", "printerSettings", "../printerSettings/printerSettings1.bin")]))],
        "",
        "",
    );
    // Swap in content types that know `.bin`, and add the binary part.
    let mut u = Unpacked::new(&pkg);
    u.parts.insert("[Content_Types].xml".into(), ct.as_bytes().to_vec());
    u.parts.insert("xl/printerSettings/printerSettings1.bin".into(), bin.clone());
    let list: Vec<(&str, &[u8])> = u.parts.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
    let (wb, rep) = read_xlsx(&make_zip(&list)).unwrap();
    assert!(rep.warnings.iter().all(|w| !w.contains("printer")), "{:?}", rep.warnings);
    let out = Unpacked::new(&write_xlsx(&wb).unwrap());
    out.assert_valid();
    let sx = out.text("xl/worksheets/sheet1.xml");
    assert!(sx.contains("orientation=\"landscape\""));
    let (ty, target) = out.target("xl/worksheets/sheet1.xml", &attr_of(&sx, "pageSetup", "r:id"));
    assert!(ty.ends_with("/printerSettings"));
    assert_eq!(target, "xl/printerSettings/printerSettings1.bin");
    assert_eq!(out.parts.get(&target).unwrap(), &bin);
}

#[test]
fn damaged_kept_content_is_dropped_without_failing_the_read() {
    let ct = CONTENT_TYPES.replace("</Types>", r#"<Override PartName="/customXml/item2.xml" ContentType="application/xml"/></Types>"#);
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets><externalReferences><externalReference r:id="rId3"/><externalReference r:id="rId99"/></externalReferences></workbook>"#
    );
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheetData/><pageSetup r:id="rId1"/><controls><control shapeId="1" r:id="rId404" name="Broken"/></controls></worksheet>"#
    );
    let wb_rels = rels(&[
        ("rId1", "worksheet", "worksheets/sheet1.xml"),
        ("rId3", "externalLink", "externalLinks/externalLink1.xml"),
        // A missing part.
        ("rId4", "customXml", "../customXml/missing.xml"),
        // A cycle: item1 → itemProps1 → item1.
        ("rId5", "customXml", "../customXml/item1.xml"),
        // Kept content that points into a part GridCraft rewrites.
        ("rId6", "customXml", "../customXml/item2.xml"),
        // Damaged rels behind a kept part.
        ("rId7", "connections", "connections.xml"),
    ]);
    let cyclic = rels(&[("rId1", "customXmlProps", "itemProps1.xml")]);
    let back = rels(&[("rId1", "customXml", "item1.xml")]);
    let into_sheet = rels(&[("rId1", "worksheet", "../xl/worksheets/sheet1.xml")]);
    let sheet_rels = rels(&[("rId1", "printerSettings", "../printerSettings/missing.bin")]);
    let bytes = make_zip(&[
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", super::ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/externalLinks/externalLink1.xml", EXTERNAL_LINK.as_bytes()),
        ("customXml/item1.xml", CUSTOM_XML.as_bytes()),
        ("customXml/_rels/item1.xml.rels", cyclic.as_bytes()),
        ("customXml/itemProps1.xml", b"<p/>"),
        ("customXml/_rels/itemProps1.xml.rels", back.as_bytes()),
        ("customXml/item2.xml", b"<q/>"),
        ("customXml/_rels/item2.xml.rels", into_sheet.as_bytes()),
        ("xl/connections.xml", CONNECTIONS.as_bytes()),
        ("xl/_rels/connections.xml.rels", b"<Relationships"),
    ]);
    let (wb, rep) = read_xlsx(&bytes).unwrap();
    let w = rep.warnings.join("\n");
    assert!(w.contains("customXml/missing.xml is missing"), "{w}");
    assert!(w.contains("refers to worksheet"), "{w}");
    assert!(w.contains("links to external workbooks were dropped"), "a link without a part drops all links: {w}");
    assert!(w.contains("printer settings were dropped"), "{w}");
    assert!(w.contains("dropped: the sheet has no VML drawing"), "{w}");
    let p = wb.preserved.as_deref().unwrap();
    // Only the cyclic custom XML pair is consistent enough to keep.
    let mut names: Vec<&str> = p.parts.iter().map(|q| q.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["customXml/item1.xml", "customXml/itemProps1.xml"]);
    assert!(p.elements.is_empty());
    assert!(wb.sheet(0).unwrap().preserved.is_none());
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    assert!(!u.text("xl/workbook.xml").contains("externalReferences"));
}

#[test]
fn oversized_kept_parts_are_dropped() {
    let big = vec![0u8; crate::passthrough::MAX_KEPT_PART as usize + 1];
    let ct = CONTENT_TYPES;
    let wb_rels = rels(&[("rId1", "worksheet", "worksheets/sheet1.xml"), ("rId2", "customXml", "../customXml/item1.xml")]);
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="A" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let sheet = format!(r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}"><sheetData/></worksheet>"#);
    let bytes = make_zip(&[
        ("[Content_Types].xml", ct.as_bytes()),
        ("_rels/.rels", super::ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("customXml/item1.xml", &big),
    ]);
    drop(big);
    let (wb, rep) = read_xlsx(&bytes).unwrap();
    assert!(wb.preserved.is_none());
    assert!(rep.warnings.iter().any(|w| w.contains("customXml") && w.contains("dropped")), "{:?}", rep.warnings);
}

#[test]
fn kept_content_types_are_escaped_on_save() {
    // A content type holding `"` and `<` (legal once unescaped by the XML reader) must not break
    // out of the attribute in the saved [Content_Types].xml.
    let hostile = r#"application/x-test&quot; PartName=&quot;/x&quot;/&gt;&lt;Default Extension=&quot;evil"#;
    let ct = CONTENT_TYPES.replace("application/vnd.openxmlformats-officedocument.customXmlProperties+xml", hostile);
    let (wb, rep) = read_xlsx(&rich_package_with(&ct, false)).unwrap();
    assert!(wb.preserved.is_some(), "{:?}", rep.warnings);
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    let types = xml::parse(u.text("[Content_Types].xml").as_bytes()).unwrap();
    assert!(!types.kids("Default").any(|d| d.attr("Extension") == Some("evil")));
    let item = types.kids("Override").find(|o| o.attr("PartName") == Some("/customXml/itemProps1.xml")).unwrap();
    assert_eq!(item.attr("ContentType"), Some(r#"application/x-test" PartName="/x"/><Default Extension="evil"#));
    // And the saved file reads back.
    read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
}

#[test]
fn kept_vml_drawings_are_charged_to_the_kept_total() {
    // How much one sheet's kept content costs, with the default allowance.
    let one = {
        let (wb, rep) = read_xlsx(&rich_package()).unwrap();
        assert!(!rep.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep.warnings);
        wb.preserved.as_ref().map_or(0, |p| p.byte_len()) + wb.sheets.iter().filter_map(|s| s.preserved.as_ref()).map(|p| p.byte_len()).sum::<usize>()
    };
    // Two sheets share one VML drawing: each would keep its own copy. With room for one sheet's
    // content only, the second sheet's VML (and the controls drawn from it) is dropped.
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(one + VML.len() / 2));
    let read = read_xlsx(&rich_package_with(CONTENT_TYPES, true));
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(crate::passthrough::MAX_KEPT_TOTAL));
    let (wb, rep) = read.unwrap();
    let kept = wb.preserved.as_ref().map_or(0, |p| p.byte_len())
        + wb.sheets.iter().filter_map(|s| s.preserved.as_ref()).map(|p| p.byte_len()).sum::<usize>();
    assert!(kept <= one + VML.len() / 2, "kept {kept} bytes");
    assert!(wb.sheet(0).unwrap().preserved.as_ref().is_some_and(|p| p.vml.is_some()));
    assert!(wb.sheet(1).unwrap().preserved.as_ref().is_none_or(|p| p.vml.is_none()));
    assert!(rep.warnings.iter().any(|w| w.contains("\"Other\"") && w.contains("too large")), "{:?}", rep.warnings);
    // Both sheets keep their drawings when there is room.
    let (wb, _) = read_xlsx(&rich_package_with(CONTENT_TYPES, true)).unwrap();
    assert!(wb.sheets.iter().all(|s| s.preserved.as_ref().is_some_and(|p| p.vml.is_some())));
}

const XML_MAPS: &str = r#"<?xml version="1.0"?><MapInfo xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" SelectionNamespaces=""><Schema ID="Schema1"><xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema"><xsd:element name="DataList"><xsd:complexType><xsd:sequence><xsd:element name="ItemList"><xsd:complexType><xsd:sequence><xsd:element name="TableID" type="xsd:integer"/><xsd:element name="Item" maxOccurs="unbounded"><xsd:complexType><xsd:sequence><xsd:element name="No" type="xsd:string"/><xsd:element name="Blocked" type="xsd:boolean"/></xsd:sequence></xsd:complexType></xsd:element></xsd:sequence></xsd:complexType></xsd:element></xsd:sequence></xsd:complexType></xsd:element></xsd:schema></Schema><Map ID="1" Name="DataList_Map" RootElement="DataList" SchemaID="Schema1" ShowImportExportValidationErrors="0" AutoFit="1" Append="0" PreserveSortAFLayout="1" PreserveFormat="1"><DataBinding FileBinding="1" ConnectionID="1" DataBindingLoadMode="1"/></Map></MapInfo>"#;
const SINGLE_CELLS: &str = r#"<?xml version="1.0"?><singleXmlCells xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><singleXmlCell id="3" r="C1" connectionId="1"><xmlCellPr id="1" uniqueName="TableID"><xmlPr mapId="1" xpath="/DataList/ItemList/TableID" xmlDataType="integer"/></xmlCellPr></singleXmlCell></singleXmlCells>"#;
const XML_CONNECTION: &str = r#"<?xml version="1.0"?><connections xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><connection id="1" name="DataList" type="4" refreshedVersion="0" background="1"><webPr xml="1" sourceData="1" url="C:\temp\datalist.xml" htmlTables="1"/></connection></connections>"#;

/// A workbook bound to an XML map, shaped like a Business Central configuration package: the map,
/// an XML table whose columns carry XPaths, a single mapped cell and the XML connection.
fn xml_map_package() -> Vec<u8> {
    let types = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/xmlMaps.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.xmlMaps+xml"/><Override PartName="/xl/connections.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml"/><Override PartName="/xl/tables/table1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml"/><Override PartName="/xl/tables/tableSingleCells1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.tableSingleCells+xml"/></Types>"#;
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Item" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheetData><row r="1"><c r="C1"><v>27</v></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>No.</t></is></c><c r="B3" t="inlineStr"><is><t>Blocked</t></is></c></row><row r="4"><c r="A4" t="inlineStr"><is><t>1000</t></is></c><c r="B4" t="b"><v>0</v></c></row></sheetData><tableParts count="1"><tablePart r:id="rId2"/></tableParts></worksheet>"#
    );
    let table = format!(
        r#"<?xml version="1.0"?><table xmlns="{NS_MAIN}" id="1" name="Table1" displayName="Table1" ref="A3:B4" tableType="xml" connectionId="1" totalsRowShown="0"><autoFilter ref="A3:B4"/><tableColumns count="2"><tableColumn id="1" uniqueName="No" name="No."><xmlColumnPr mapId="1" xpath="/DataList/ItemList/Item/No" xmlDataType="string"/></tableColumn><tableColumn id="2" uniqueName="Blocked" name="Blocked"><xmlColumnPr mapId="1" xpath="/DataList/ItemList/Item/Blocked" xmlDataType="boolean"/></tableColumn></tableColumns><tableStyleInfo name="TableStyleMedium2" showRowStripes="1"/></table>"#
    );
    let root_rels = rels(&[("rId1", "officeDocument", "xl/workbook.xml")]);
    let wb_rels =
        rels(&[("rId1", "worksheet", "worksheets/sheet1.xml"), ("rId2", "xmlMaps", "xmlMaps.xml"), ("rId3", "connections", "connections.xml")]);
    let sheet_rels = rels(&[("rId1", "tableSingleCells", "../tables/tableSingleCells1.xml"), ("rId2", "table", "../tables/table1.xml")]);
    make_zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/tables/table1.xml", table.as_bytes()),
        ("xl/tables/tableSingleCells1.xml", SINGLE_CELLS.as_bytes()),
        ("xl/connections.xml", XML_CONNECTION.as_bytes()),
        ("xl/xmlMaps.xml", XML_MAPS.as_bytes()),
    ])
}

#[test]
fn xml_maps_and_their_bindings_survive_a_round_trip() {
    let (wb, rep) = read_xlsx(&xml_map_package()).unwrap();
    assert!(!rep.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep.warnings);
    let out = write_xlsx(&wb).unwrap();
    let u = Unpacked::new(&out);
    u.assert_valid();
    // The map keeps its name (its ids are what the bindings point at) and its relationship.
    assert_eq!(u.parts.get("xl/xmlMaps.xml").map(|b| String::from_utf8_lossy(b)).as_deref(), Some(XML_MAPS));
    assert!(u.rels("xl/workbook.xml").iter().any(|r| r.1.ends_with("/xmlMaps") && r.2 == "xl/xmlMaps.xml"));
    let types = u.text("[Content_Types].xml");
    assert!(
        types.contains(r#"PartName="/xl/xmlMaps.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.xmlMaps+xml""#),
        "{types}"
    );
    // The single mapped cell hangs off the sheet.
    let sheet = sheet_part(&u, "Item");
    assert!(u.rels(&sheet).iter().any(|r| r.1.ends_with("/tableSingleCells") && u.parts.get(&r.2).is_some_and(|b| b == SINGLE_CELLS.as_bytes())));
    // The table stays an XML table, its columns keep their XPaths.
    let (_, table) = u.rels(&sheet).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let t = xml::parse(u.text(&table).as_bytes()).unwrap();
    assert_eq!((t.attr("tableType"), t.attr("connectionId")), (Some("xml"), Some("1")));
    let cols: Vec<_> = t.child("tableColumns").unwrap().kids("tableColumn").collect();
    let mapped: Vec<_> = cols
        .iter()
        .map(|c| {
            let x = c.child("xmlColumnPr").unwrap();
            (c.attr("uniqueName"), x.attr("mapId"), x.attr("xpath"), x.attr("xmlDataType"))
        })
        .collect();
    assert_eq!(
        mapped,
        [
            (Some("No"), Some("1"), Some("/DataList/ItemList/Item/No"), Some("string")),
            (Some("Blocked"), Some("1"), Some("/DataList/ItemList/Item/Blocked"), Some("boolean")),
        ]
    );
}

/// A table backed by a query table carries no `uniqueName` or `xmlColumnPr` of its own: its binding
/// is `tableType="queryTable"` plus the `connectionId`. Both have to survive the read, or
/// `Table::is_external` would call it plain and Unlink would refuse a table Excel calls external.
#[test]
fn a_query_table_keeps_its_type_and_connection() {
    let types = QUERY_TABLE_TYPES;
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Item</t></is></c><c r="B1" t="inlineStr"><is><t>Qty</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>widget</t></is></c><c r="B2"><v>2</v></c></row></sheetData><tableParts count="1"><tablePart r:id="rId2"/></tableParts></worksheet>"#
    );
    let table = format!(
        r#"<?xml version="1.0"?><table xmlns="{NS_MAIN}" id="1" name="Table1" displayName="Table1" ref="A1:B2" tableType="queryTable" connectionId="1" totalsRowShown="0"><autoFilter ref="A1:B2"/><tableColumns count="2"><tableColumn id="1" name="Item"/><tableColumn id="2" name="Qty"/></tableColumns><tableStyleInfo name="TableStyleMedium2" showRowStripes="1"/></table>"#
    );
    let root_rels = rels(&[("rId1", "officeDocument", "xl/workbook.xml")]);
    let wb_rels = rels(&[("rId1", "worksheet", "worksheets/sheet1.xml"), ("rId2", "connections", "connections.xml")]);
    let sheet_rels = rels(&[("rId2", "table", "../tables/table1.xml")]);
    let table_rels = rels(&[("rId1", "queryTable", "../queryTables/queryTable1.xml")]);
    let package = make_zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/tables/table1.xml", table.as_bytes()),
        ("xl/tables/_rels/table1.xml.rels", table_rels.as_bytes()),
        ("xl/queryTables/queryTable1.xml", QUERY_TABLE.as_bytes()),
        ("xl/connections.xml", CONNECTIONS.as_bytes()),
    ]);
    let (wb, rep) = read_xlsx(&package).unwrap();
    assert!(!rep.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep.warnings);
    let t = &wb.sheet(0).unwrap().tables[0];
    assert_eq!((t.table_type.as_deref(), t.connection_id), (Some("queryTable"), Some(1)), "the binding survives the read");
    assert!(t.is_external(), "a query-table-backed table is external data");
    let kept = t.preserved.as_deref().expect("the table part's query table is kept with it");
    assert_eq!((kept.rels.len(), kept.parts.len()), (1, 1), "one query table relationship and part");

    let out = write_xlsx(&wb).unwrap();
    let u = Unpacked::new(&out);
    u.assert_valid();
    let out_sheet = sheet_part(&u, "Data");
    let (_, table_part) = u.rels(&out_sheet).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    assert!(u.rels(&table_part).iter().any(|r| r.1.ends_with("/queryTable") && u.parts.get(&r.2).is_some_and(|b| b == QUERY_TABLE.as_bytes())));
    let written = xml::parse(u.text(&table_part).as_bytes()).unwrap();
    assert_eq!((written.attr("tableType"), written.attr("connectionId")), (Some("queryTable"), Some("1")), "the binding is written back");
}

/// A kept query table part can be written in UTF-16, name its columns with character references
/// and quote its attributes with single quotes: the part is decoded before it is read, a reference
/// written as `&#53;` is the number it stands for, and the values are escaped again on the way
/// out, so the saved part is well-formed.
#[test]
fn a_query_table_part_is_decoded_and_escaped_on_save() {
    /// The same XML in UTF-16 with a byte-order mark, as a file may hold it.
    fn utf16_le(xml: &str) -> Vec<u8> {
        let mut out = vec![0xFF, 0xFE];
        for unit in xml.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let cells = r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Item</t></is></c><c r="B1" t="inlineStr"><is><t>Qty</t></is></c></row><row r="2"><c r="A2"><v>1</v></c><c r="B2"><v>2</v></c></row></sheetData>"#;
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}">{cells}<tableParts count="1"><tablePart r:id="rId2"/></tableParts></worksheet>"#
    );
    let table = format!(
        r#"<?xml version="1.0"?><table xmlns="{NS_MAIN}" id="1" name="Table1" displayName="Table1" ref="A1:B2" tableType="queryTable" connectionId="1" totalsRowShown="0"><tableColumns count="2"><tableColumn id="5" name="Item"/><tableColumn id="9" name="Qty"/></tableColumns><tableStyleInfo name="TableStyleMedium2" showRowStripes="1"/></table>"#
    );
    // The part is written in UTF-16, names its column with a character reference and quotes an
    // attribute with single quotes around a value that holds a double quote.
    let query = r#"<?xml version="1.0" encoding="UTF-16" standalone="yes"?><queryTable xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:ext="urn:gridcraft:test" name="ExternalData_1" connectionId="1"><queryTableRefresh nextId="3"><queryTableFields count="2"><queryTableField id="1" tableColumnId="&#53;" name='Note"x'/><queryTableField id="2" tableColumnId="9" name="Qty"/></queryTableFields><ext:note ext:tableColumnId="7"/></queryTableRefresh></queryTable>"#;
    let root_rels = rels(&[("rId1", "officeDocument", "xl/workbook.xml")]);
    let wb_rels = rels(&[("rId1", "worksheet", "worksheets/sheet1.xml"), ("rId2", "connections", "connections.xml")]);
    let sheet_rels = rels(&[("rId2", "table", "../tables/table1.xml")]);
    let table_rels = rels(&[("rId1", "queryTable", "../queryTables/queryTable1.xml")]);
    let package = make_zip(&[
        ("[Content_Types].xml", QUERY_TABLE_TYPES.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/tables/table1.xml", table.as_bytes()),
        ("xl/tables/_rels/table1.xml.rels", table_rels.as_bytes()),
        ("xl/queryTables/queryTable1.xml", utf16_le(query).as_slice()),
        ("xl/connections.xml", CONNECTIONS.as_bytes()),
    ]);
    /// (field name, `tableColumnId`) of a query table part.
    fn fields(data: &[u8]) -> Vec<(String, u32)> {
        let x = xml::parse(data).unwrap();
        let refs = x.path(&["queryTableRefresh", "queryTableFields"]).expect("queryTableFields");
        refs.kids("queryTableField").map(|q| (q.attr("name").unwrap_or("").to_string(), q.attr_u32("tableColumnId").unwrap_or(0))).collect()
    }

    let (wb, rep) = read_xlsx(&package).unwrap();
    assert!(!rep.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep.warnings);
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    let (_, table_part) = u.rels(&sheet_part(&u, "Data")).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let (_, query_part) = u.rels(&table_part).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/queryTable")).unwrap();
    assert!(
        u.text(&query_part).starts_with(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#),
        "the remapped part declares the UTF-8 it was written as: {}",
        u.text(&query_part)
    );
    assert_eq!(
        fields(u.text(&query_part).as_bytes()),
        [("Note\"x".to_string(), 1), ("Qty".to_string(), 2)],
        "the character reference names the column it belongs to and the name keeps its quote"
    );
    assert!(
        u.text(&query_part).contains("tableColumnId=\"7\""),
        "an extension attribute with the same local name keeps its value: {}",
        u.text(&query_part)
    );
}

/// A file that numbered only some of a table's columns still gets the references to those columns
/// reconciled: the table is written with its columns numbered 1..n, so a query field that kept
/// the file's number would name the column that took it.
#[test]
fn a_query_table_follows_the_columns_a_partly_numbered_file_named() {
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let cells = r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Item</t></is></c><c r="B1" t="inlineStr"><is><t>Qty</t></is></c></row><row r="2"><c r="A2"><v>1</v></c><c r="B2"><v>2</v></c></row></sheetData>"#;
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}">{cells}<tableParts count="1"><tablePart r:id="rId2"/></tableParts></worksheet>"#
    );
    // The first column carries the file's id, the second has none.
    let table = format!(
        r#"<?xml version="1.0"?><table xmlns="{NS_MAIN}" id="1" name="Table1" displayName="Table1" ref="A1:B2" tableType="queryTable" connectionId="1" totalsRowShown="0"><tableColumns count="2"><tableColumn id="2" name="Item"/><tableColumn name="Qty"/></tableColumns><tableStyleInfo name="TableStyleMedium2" showRowStripes="1"/></table>"#
    );
    let query = format!(
        r#"<?xml version="1.0"?><queryTable xmlns="{NS_MAIN}" name="ExternalData_1" connectionId="1"><queryTableRefresh nextId="2"><queryTableFields count="1"><queryTableField id="1" tableColumnId="2" name="Item"/></queryTableFields></queryTableRefresh></queryTable>"#
    );
    let root_rels = rels(&[("rId1", "officeDocument", "xl/workbook.xml")]);
    let wb_rels = rels(&[("rId1", "worksheet", "worksheets/sheet1.xml"), ("rId2", "connections", "connections.xml")]);
    let sheet_rels = rels(&[("rId2", "table", "../tables/table1.xml")]);
    let table_rels = rels(&[("rId1", "queryTable", "../queryTables/queryTable1.xml")]);
    let package = make_zip(&[
        ("[Content_Types].xml", QUERY_TABLE_TYPES.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/tables/table1.xml", table.as_bytes()),
        ("xl/tables/_rels/table1.xml.rels", table_rels.as_bytes()),
        ("xl/queryTables/queryTable1.xml", query.as_bytes()),
        ("xl/connections.xml", CONNECTIONS.as_bytes()),
    ]);
    /// (field name, `tableColumnId`) of a query table part.
    fn fields(data: &[u8]) -> Vec<(String, u32)> {
        let x = xml::parse(data).unwrap();
        let refs = x.path(&["queryTableRefresh", "queryTableFields"]).expect("queryTableFields");
        refs.kids("queryTableField").map(|q| (q.attr("name").unwrap_or("").to_string(), q.attr_u32("tableColumnId").unwrap_or(0))).collect()
    }

    let (wb, rep) = read_xlsx(&package).unwrap();
    assert!(!rep.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep.warnings);
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    let (_, table_part) = u.rels(&sheet_part(&u, "Data")).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let (_, query_part) = u.rels(&table_part).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/queryTable")).unwrap();
    assert_eq!(fields(u.text(&query_part).as_bytes()), [("Item".to_string(), 1)], "the field names the column it belongs to");
}

/// GridCraft writes a table's columns with ids 1..n, so the kept query table's
/// `queryTableField/@tableColumnId` values are rewritten through the id each column carried: a file
/// whose column ids are not 1..n (Excel leaves gaps when a column is deleted in it) would otherwise
/// save fields that name the wrong columns, and inserting or deleting a column afterwards moves the
/// references the way it moves the columns.
#[test]
fn a_query_table_follows_the_written_column_ids() {
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let cells = r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Item</t></is></c><c r="B1" t="inlineStr"><is><t>Qty</t></is></c><c r="C1" t="inlineStr"><is><t>Note</t></is></c></row><row r="2"><c r="A2"><v>1</v></c><c r="B2"><v>2</v></c><c r="C2"><v>3</v></c></row></sheetData>"#;
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}">{cells}<tableParts count="1"><tablePart r:id="rId2"/></tableParts></worksheet>"#
    );
    let table = format!(
        r#"<?xml version="1.0"?><table xmlns="{NS_MAIN}" id="1" name="Table1" displayName="Table1" ref="A1:C2" tableType="queryTable" connectionId="1" totalsRowShown="0"><tableColumns count="3"><tableColumn id="5" name="Item"/><tableColumn id="2" name="Qty"/><tableColumn id="9" name="Note"/></tableColumns><tableStyleInfo name="TableStyleMedium2" showRowStripes="1"/></table>"#
    );
    let query = format!(
        r#"<?xml version="1.0"?><queryTable xmlns="{NS_MAIN}" name="ExternalData_1" connectionId="1"><queryTableRefresh nextId="5"><queryTableFields count="4"><queryTableField id="1" tableColumnId="9" name="Note"/><queryTableField id="2" tableColumnId="5" name="Item"/><queryTableField id="3" tableColumnId="2" name="Qty"/><queryTableField id="4" tableColumnId="7" name="Dropped"/></queryTableFields></queryTableRefresh></queryTable>"#
    );
    let root_rels = rels(&[("rId1", "officeDocument", "xl/workbook.xml")]);
    let wb_rels = rels(&[("rId1", "worksheet", "worksheets/sheet1.xml"), ("rId2", "connections", "connections.xml")]);
    let sheet_rels = rels(&[("rId2", "table", "../tables/table1.xml")]);
    let table_rels = rels(&[("rId1", "queryTable", "../queryTables/queryTable1.xml")]);
    let package = make_zip(&[
        ("[Content_Types].xml", QUERY_TABLE_TYPES.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/tables/table1.xml", table.as_bytes()),
        ("xl/tables/_rels/table1.xml.rels", table_rels.as_bytes()),
        ("xl/queryTables/queryTable1.xml", query.as_bytes()),
        ("xl/connections.xml", CONNECTIONS.as_bytes()),
    ]);
    /// (field name, `tableColumnId`) of a query table part.
    fn fields(data: &[u8]) -> Vec<(String, u32)> {
        let x = xml::parse(data).unwrap();
        let refs = x.path(&["queryTableRefresh", "queryTableFields"]).expect("queryTableFields");
        refs.kids("queryTableField").map(|q| (q.attr("name").unwrap_or("").to_string(), q.attr_u32("tableColumnId").unwrap_or(0))).collect()
    }

    let (mut wb, rep) = read_xlsx(&package).unwrap();
    assert!(!rep.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep.warnings);
    let table = &wb.sheet(0).unwrap().tables[0];
    let kept = table.preserved.as_deref().expect("the query table is kept with the table");
    assert_eq!((kept.rels.len(), kept.parts.len()), (1, 1));
    // The part is passed through as the file had it; the columns carry the ids to rewrite it by.
    assert_eq!(fields(&kept.parts[0].data), [("Note".to_string(), 9), ("Item".to_string(), 5), ("Qty".to_string(), 2), ("Dropped".to_string(), 7)]);
    assert_eq!(table.columns.iter().map(|c| c.file_id).collect::<Vec<_>>(), [Some(5), Some(2), Some(9)]);

    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    let (_, table_part) = u.rels(&sheet_part(&u, "Data")).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let written = xml::parse(u.text(&table_part).as_bytes()).unwrap();
    let ids: Vec<(String, u32)> = written
        .child("tableColumns")
        .unwrap()
        .kids("tableColumn")
        .map(|c| (c.attr("name").unwrap_or("").to_string(), c.attr_u32("id").unwrap_or(0)))
        .collect();
    assert_eq!(ids, [("Item".to_string(), 1), ("Qty".to_string(), 2), ("Note".to_string(), 3)], "the table columns are written 1..n");
    let (_, query_part) = u.rels(&table_part).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/queryTable")).unwrap();
    assert_eq!(
        fields(u.text(&query_part).as_bytes()),
        [("Note".to_string(), 3), ("Item".to_string(), 1), ("Qty".to_string(), 2)],
        "each field names the column it belongs to, and one with no column is dropped"
    );

    // Deleting Qty moves Note to the second written column; Qty's own field goes with its column.
    // The engine's column delete narrows the table range with it; the model stays consistent.
    {
        let sh = std::sync::Arc::make_mut(&mut wb.sheets[0]);
        sh.tables[0].columns.remove(1);
        sh.tables[0].range.end.col -= 1;
    }
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    let (_, table_part) = u.rels(&sheet_part(&u, "Data")).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let written = xml::parse(u.text(&table_part).as_bytes()).unwrap();
    let ids: Vec<(String, u32)> = written
        .child("tableColumns")
        .unwrap()
        .kids("tableColumn")
        .map(|c| (c.attr("name").unwrap_or("").to_string(), c.attr_u32("id").unwrap_or(0)))
        .collect();
    assert_eq!(ids, [("Item".to_string(), 1), ("Note".to_string(), 2)], "the deleted column is gone from the table");
    let (_, query_part) = u.rels(&table_part).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/queryTable")).unwrap();
    assert_eq!(
        fields(u.text(&query_part).as_bytes()),
        [("Note".to_string(), 2), ("Item".to_string(), 1)],
        "the surviving fields follow their columns"
    );

    // Inserting a column gives it a written id of its own, and the fields shift to keep naming
    // their columns.
    let (mut wb, _) = read_xlsx(&package).unwrap();
    {
        let sh = std::sync::Arc::make_mut(&mut wb.sheets[0]);
        sh.tables[0].columns.insert(
            1,
            gridcraft_model::TableColumn {
                name: "Extra".into(),
                totals: gridcraft_model::TotalsFn::None,
                totals_label: None,
                formula: None,
                unique_name: None,
                query_field_id: None,
                xml: None,
                file_id: None,
            },
        );
        sh.tables[0].range.end.col += 1;
    }
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    let (_, table_part) = u.rels(&sheet_part(&u, "Data")).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let written = xml::parse(u.text(&table_part).as_bytes()).unwrap();
    let ids: Vec<(String, u32)> = written
        .child("tableColumns")
        .unwrap()
        .kids("tableColumn")
        .map(|c| (c.attr("name").unwrap_or("").to_string(), c.attr_u32("id").unwrap_or(0)))
        .collect();
    assert_eq!(
        ids,
        [("Item".to_string(), 1), ("Extra".to_string(), 2), ("Qty".to_string(), 3), ("Note".to_string(), 4)],
        "the inserted column is written too"
    );
    let (_, query_part) = u.rels(&table_part).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/queryTable")).unwrap();
    assert_eq!(
        fields(u.text(&query_part).as_bytes()),
        [("Note".to_string(), 4), ("Item".to_string(), 1), ("Qty".to_string(), 3)],
        "the fields follow their columns across the insert"
    );
}

/// A file whose table columns have no nonzero `id` but carry `queryTableFieldId` still maps its
/// query fields through those identities when a column moves: the save cannot fall back to the
/// original column numbering.
#[test]
fn a_query_table_without_column_ids_follows_query_field_ids() {
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let cells = r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Item</t></is></c><c r="B1" t="inlineStr"><is><t>Qty</t></is></c></row><row r="2"><c r="A2"><v>1</v></c><c r="B2"><v>2</v></c></row></sheetData>"#;
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}">{cells}<tableParts count="1"><tablePart r:id="rId2"/></tableParts></worksheet>"#
    );
    let table = format!(
        r#"<?xml version="1.0"?><table xmlns="{NS_MAIN}" id="1" name="Table1" displayName="Table1" ref="A1:B2" tableType="queryTable" connectionId="1" totalsRowShown="0"><tableColumns count="2"><tableColumn name="Item" queryTableFieldId="1"/><tableColumn name="Qty" queryTableFieldId="2"/></tableColumns><tableStyleInfo name="TableStyleMedium2" showRowStripes="1"/></table>"#
    );
    let query = format!(
        r#"<?xml version="1.0"?><queryTable xmlns="{NS_MAIN}" name="ExternalData_1" connectionId="1"><queryTableRefresh nextId="3"><queryTableFields count="3"><queryTableField id="1" name="Item" tableColumnId="1"/><queryTableField id="2" name="Qty" tableColumnId="2"/><queryTableField id="3" name="Unbound" tableColumnId="0"/></queryTableFields></queryTableRefresh></queryTable>"#
    );
    let root_rels = rels(&[("rId1", "officeDocument", "xl/workbook.xml")]);
    let wb_rels = rels(&[("rId1", "worksheet", "worksheets/sheet1.xml"), ("rId2", "connections", "connections.xml")]);
    let sheet_rels = rels(&[("rId2", "table", "../tables/table1.xml")]);
    let table_rels = rels(&[("rId1", "queryTable", "../queryTables/queryTable1.xml")]);
    let package = make_zip(&[
        ("[Content_Types].xml", QUERY_TABLE_TYPES.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/tables/table1.xml", table.as_bytes()),
        ("xl/tables/_rels/table1.xml.rels", table_rels.as_bytes()),
        ("xl/queryTables/queryTable1.xml", query.as_bytes()),
        ("xl/connections.xml", CONNECTIONS.as_bytes()),
    ]);
    let (mut wb, rep) = read_xlsx(&package).unwrap();
    assert!(!rep.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep.warnings);
    assert!(wb.sheets[0].tables[0].columns.iter().all(|c| c.file_id.is_none()));
    Arc::make_mut(&mut wb.sheets[0]).tables[0].columns.swap(0, 1);
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    let (_, table_part) = u.rels(&sheet_part(&u, "Data")).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let (_, query_part) = u.rels(&table_part).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/queryTable")).unwrap();
    let text = u.text(&query_part);
    assert!(text.contains(r#"<queryTableField id="1" name="Item" tableColumnId="2"/>"#), "{text}");
    assert!(text.contains(r#"<queryTableField id="2" name="Qty" tableColumnId="1"/>"#), "{text}");
    assert!(text.contains(r#"<queryTableField id="3" name="Unbound" tableColumnId="0"/>"#), "{text}");

    Arc::make_mut(&mut wb.sheets[0]).tables[0].columns.pop();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    let (_, table_part) = u.rels(&sheet_part(&u, "Data")).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let (_, query_part) = u.rels(&table_part).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/queryTable")).unwrap();
    let text = u.text(&query_part);
    assert!(text.contains(r#"<queryTableFields count="2">"#), "{text}");
    assert!(text.contains(r#"<queryTableField id="2" name="Qty" tableColumnId="1"/>"#), "{text}");
    assert!(text.contains(r#"<queryTableField id="3" name="Unbound" tableColumnId="0"/>"#), "{text}");
    assert!(!text.contains("Item"), "{text}");
}

/// A query-table-backed table whose data connections could not be kept is written as a plain
/// table: a `queryTable` binding without its `connections.xml` part is not a consistent file.
#[test]
fn a_query_table_without_its_connections_is_kept_plain() {
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let cells = r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Item</t></is></c></row><row r="2"><c r="A2"><v>1</v></c></row></sheetData>"#;
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}">{cells}<tableParts count="1"><tablePart r:id="rId2"/></tableParts></worksheet>"#
    );
    let table = format!(
        r#"<?xml version="1.0"?><table xmlns="{NS_MAIN}" id="1" name="Table1" displayName="Table1" ref="A1:A2" tableType="queryTable" totalsRowShown="0"><tableColumns count="1"><tableColumn id="1" uniqueName="ItemField" queryTableFieldId="1" name="Item"/></tableColumns><tableStyleInfo name="TableStyleMedium2" showRowStripes="1"/></table>"#
    );
    let query = format!(r#"<?xml version="1.0"?><queryTable xmlns="{NS_MAIN}" name="ExternalData_1" connectionId="1"/>"#);
    // The query part's own connectionId still names a connection that is not kept.
    let root_rels = rels(&[("rId1", "officeDocument", "xl/workbook.xml")]);
    let wb_rels = rels(&[("rId1", "worksheet", "worksheets/sheet1.xml")]);
    let sheet_rels = rels(&[("rId2", "table", "../tables/table1.xml")]);
    let table_rels = rels(&[("rId1", "queryTable", "../queryTables/queryTable1.xml")]);
    let types = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/queryTables/queryTable1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.queryTable+xml"/><Override PartName="/xl/tables/table1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml"/></Types>"#;
    let package = make_zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/tables/table1.xml", table.as_bytes()),
        ("xl/tables/_rels/table1.xml.rels", table_rels.as_bytes()),
        ("xl/queryTables/queryTable1.xml", query.as_bytes()),
    ]);
    let (wb, rep) = read_xlsx(&package).unwrap();
    assert!(rep.warnings.iter().any(|w| w.contains("connections")), "{:?}", rep.warnings);
    assert!(wb.sheet(0).unwrap().tables[0].columns.iter().all(|c| c.unique_name.is_none()));
    let t = &wb.sheet(0).unwrap().tables[0];
    assert_eq!((t.table_type.as_deref(), t.connection_id, t.preserved.is_some()), (None, None, false));
    assert!(t.query_table.is_none());
    assert!(!t.is_external());
    assert!(t.columns.iter().all(|c| c.unique_name.is_none() && c.xml.is_none() && c.query_field_id.is_none()));
    assert_eq!(t.columns[0].name, "Item");
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    let (_, table_part) = u.rels(&sheet_part(&u, "Data")).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let written = xml::parse(u.text(&table_part).as_bytes()).unwrap();
    assert_eq!((written.attr("tableType"), written.attr("connectionId")), (None, None));
    assert!(!u.rels(&table_part).iter().any(|r| r.1.ends_with("/queryTable")));
}

/// A `queryTable` relationship on the sheet is an independent worksheet query: Excel hangs a
/// table's query table off the table part, so a sheet-level one has no table to go with and stays
/// sheet content across a save.
#[test]
fn a_sheet_level_query_table_is_kept() {
    let types = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/queryTables/queryTable1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.queryTable+xml"/></Types>"#;
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let sheet =
        format!(r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}"><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData></worksheet>"#);
    let root_rels = rels(&[("rId1", "officeDocument", "xl/workbook.xml")]);
    let wb_rels = rels(&[("rId1", "worksheet", "worksheets/sheet1.xml")]);
    let sheet_rels = rels(&[("rId1", "queryTable", "../queryTables/queryTable1.xml")]);
    let package = make_zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/queryTables/queryTable1.xml", QUERY_TABLE.as_bytes()),
    ]);
    let (wb, rep) = read_xlsx(&package).unwrap();
    assert!(!rep.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep.warnings);
    let kept = wb.sheet(0).unwrap().preserved.as_deref().expect("the sheet query table is kept");
    assert_eq!((kept.rels.len(), kept.parts.len()), (1, 1));

    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    let out_sheet = sheet_part(&u, "Data");
    assert!(u.rels(&out_sheet).iter().any(|r| r.1.ends_with("/queryTable") && u.parts.get(&r.2).is_some_and(|b| b == QUERY_TABLE.as_bytes())));
}

/// A workbook with a table that is the result range of a query on a data connection.
fn query_table_package() -> Vec<u8> {
    let types = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/tables/table1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml"/><Override PartName="/xl/connections.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.connections+xml"/><Override PartName="/xl/queryTables/queryTable1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.queryTable+xml"/></Types>"#;
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Id</t></is></c><c r="B1" t="inlineStr"><is><t>Name</t></is></c></row><row r="2"><c r="A2"><v>1</v></c><c r="B2" t="inlineStr"><is><t>x</t></is></c></row></sheetData><tableParts count="1"><tablePart r:id="rId1"/></tableParts></worksheet>"#
    );
    let table = format!(
        r#"<?xml version="1.0"?><table xmlns="{NS_MAIN}" id="1" name="Table_Query" displayName="Table_Query" ref="A1:B2" tableType="queryTable" connectionId="1" totalsRowShown="0"><tableColumns count="2"><tableColumn id="1" uniqueName="Id" name="Id" queryTableFieldId="1"/><tableColumn id="2" uniqueName="Name" name="Name" queryTableFieldId="2"/></tableColumns><tableStyleInfo name="TableStyleMedium2" showFirstColumn="0" showLastColumn="0" showRowStripes="1" showColumnStripes="0"/></table>"#
    );
    let query = format!(
        r#"<?xml version="1.0"?><queryTable xmlns="{NS_MAIN}" name="ExternalData_1" connectionId="1" autoFormatId="16" applyNumberFormats="0"><queryTableRefresh nextId="3"><queryTableFields count="2"><queryTableField id="1" name="Id" tableColumnId="1"/><queryTableField id="2" name="Name" tableColumnId="2"/></queryTableFields></queryTableRefresh></queryTable>"#
    );
    let root_rels = rels(&[("rId1", "officeDocument", "xl/workbook.xml")]);
    let wb_rels = rels(&[("rId1", "worksheet", "worksheets/sheet1.xml"), ("rId2", "connections", "connections.xml")]);
    let sheet_rels = rels(&[("rId1", "table", "../tables/table1.xml")]);
    let table_rels = rels(&[("rId1", "queryTable", "../queryTables/queryTable1.xml")]);
    make_zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/tables/table1.xml", table.as_bytes()),
        ("xl/tables/_rels/table1.xml.rels", table_rels.as_bytes()),
        ("xl/queryTables/queryTable1.xml", query.as_bytes()),
        ("xl/connections.xml", CONNECTIONS.as_bytes()),
    ])
}

#[test]
fn a_table_keeps_its_query_table_on_save() {
    let (wb, rep) = read_xlsx(&query_table_package()).unwrap();
    assert!(!rep.warnings.iter().any(|w| w.contains("query table")), "{:?}", rep.warnings);
    let out = write_xlsx(&wb).unwrap();
    let u = Unpacked::new(&out);
    u.assert_valid();
    let sheet = sheet_part(&u, "Data");
    let (_, table) = u.rels(&sheet).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let t = xml::parse(u.text(&table).as_bytes()).unwrap();
    assert_eq!((t.attr("tableType"), t.attr("connectionId")), (Some("queryTable"), Some("1")));
    let fields: Vec<_> = t.child("tableColumns").unwrap().kids("tableColumn").map(|c| c.attr("queryTableFieldId")).collect();
    assert_eq!(fields, [Some("1"), Some("2")]);
    // The table points at its query table, byte for byte, with the content type it needs.
    let (_, query) = u.rels(&table).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/queryTable")).unwrap();
    assert!(u.text(&query).contains("<queryTableField id=\"2\" name=\"Name\" tableColumnId=\"2\"/>"));
    let types = u.text("[Content_Types].xml");
    assert!(
        types.contains(&format!("PartName=\"/{query}\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.queryTable+xml\"")),
        "{types}"
    );
    // The connection it queries is kept too.
    assert!(u.parts.contains_key("xl/connections.xml"));
    // And it reads back the same.
    let (again, _) = read_xlsx(&out).unwrap();
    assert_eq!(again.sheets[0].tables[0].query_table, wb.sheets[0].tables[0].query_table);
}

#[test]
fn a_query_table_that_cannot_be_kept_leaves_a_plain_table() {
    let mut zip = Unpacked::new(&query_table_package()).parts;
    zip.insert("xl/queryTables/queryTable1.xml".to_string(), b"<queryTable".to_vec());
    let items: Vec<(&str, &[u8])> = zip.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
    let (wb, rep) = read_xlsx(&make_zip(&items)).unwrap();
    assert!(rep.warnings.iter().any(|w| w.contains("query table")), "{:?}", rep.warnings);
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    let sheet = sheet_part(&u, "Data");
    let (_, table) = u.rels(&sheet).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let t = xml::parse(u.text(&table).as_bytes()).unwrap();
    assert_eq!(t.attr("tableType"), None);
    assert!(t.child("tableColumns").unwrap().kids("tableColumn").all(|c| c.attr("queryTableFieldId").is_none()));
}

#[test]
fn a_query_table_with_a_prefixed_root_and_a_formatted_prolog_is_kept() {
    let mut zip = Unpacked::new(&query_table_package()).parts;
    let query = format!("<?xml version=\"1.0\"?>\n<q:queryTable xmlns:q=\"{NS_MAIN}\" name=\"ExternalData_1\" connectionId=\"1\"/>");
    zip.insert("xl/queryTables/queryTable1.xml".to_string(), query.into_bytes());
    let items: Vec<(&str, &[u8])> = zip.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
    let (wb, rep) = read_xlsx(&make_zip(&items)).unwrap();
    assert!(!rep.warnings.iter().any(|w| w.contains("query table")), "{:?}", rep.warnings);
    assert!(wb.sheets[0].tables[0].query_table.is_some());
}

#[test]
fn a_query_table_root_outside_the_spreadsheet_namespace_leaves_a_plain_table() {
    let mut zip = Unpacked::new(&query_table_package()).parts;
    zip.insert("xl/queryTables/queryTable1.xml".to_string(), br#"<?xml version="1.0"?><queryTable name="ExternalData_1"/>"#.to_vec());
    let items: Vec<(&str, &[u8])> = zip.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
    let (wb, rep) = read_xlsx(&make_zip(&items)).unwrap();
    assert!(rep.warnings.iter().any(|w| w.contains("query table")), "{:?}", rep.warnings);
    assert_eq!(wb.sheets[0].tables[0].table_type, None);
}

#[test]
fn a_query_table_keeps_its_field_links_when_columns_move() {
    let (mut wb, _) = read_xlsx(&query_table_package()).unwrap();
    Arc::make_mut(&mut wb.sheets[0]).tables[0].columns.swap(0, 1);
    let out = write_xlsx(&wb).unwrap();
    let u = Unpacked::new(&out);
    u.assert_valid();
    let sheet = sheet_part(&u, "Data");
    let (_, table) = u.rels(&sheet).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let (_, query) = u.rels(&table).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/queryTable")).unwrap();
    // Id is now the second column, Name the first: each field follows its column to the new id.
    let text = u.text(&query);
    assert!(text.contains("<queryTableField id=\"1\" name=\"Id\" tableColumnId=\"2\"/>"), "{text}");
    assert!(text.contains("<queryTableField id=\"2\" name=\"Name\" tableColumnId=\"1\"/>"), "{text}");
}

#[test]
fn a_prefixed_query_table_keeps_its_field_links_when_columns_move() {
    let mut zip = Unpacked::new(&query_table_package()).parts;
    let query = format!(
        "<?xml version=\"1.0\"?>\n<q:queryTable xmlns:q=\"{NS_MAIN}\" name=\"ExternalData_1\" connectionId=\"1\"><q:queryTableRefresh nextId=\"3\"><q:queryTableFields count=\"2\"><q:queryTableField id=\"1\" name=\"Id\" tableColumnId=\"1\"/><q:queryTableField id=\"2\" name=\"Name\" tableColumnId=\"2\"/></q:queryTableFields></q:queryTableRefresh></q:queryTable>"
    );
    zip.insert("xl/queryTables/queryTable1.xml".to_string(), query.into_bytes());
    let items: Vec<(&str, &[u8])> = zip.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
    let (mut wb, _) = read_xlsx(&make_zip(&items)).unwrap();
    Arc::make_mut(&mut wb.sheets[0]).tables[0].columns.swap(0, 1);
    let out = write_xlsx(&wb).unwrap();
    let u = Unpacked::new(&out);
    let sheet = sheet_part(&u, "Data");
    let (_, table) = u.rels(&sheet).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let (_, query) = u.rels(&table).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/queryTable")).unwrap();
    let text = u.text(&query);
    assert!(text.contains("<q:queryTableField id=\"1\" name=\"Id\" tableColumnId=\"2\"/>"), "{text}");
    assert!(text.contains("<q:queryTableField id=\"2\" name=\"Name\" tableColumnId=\"1\"/>"), "{text}");
}

#[test]
fn query_table_field_remapping_leaves_extensions_untouched() {
    let mut zip = Unpacked::new(&query_table_package()).parts;
    let query = format!(
        r#"<q:queryTable xmlns:q="{NS_MAIN}" xmlns:x="urn:example"><q:queryTableRefresh><q:queryTableFields count="2"><q:queryTableField id="1" tableColumnId="1"/><q:queryTableField id="2" tableColumnId="2"/><x:queryTableField id="77" tableColumnId="99"/><q:extLst><q:queryTableField id="88" tableColumnId="98"/></q:extLst></q:queryTableFields></q:queryTableRefresh><q:extLst><x:queryTableFields count="42"><x:queryTableField id="99" tableColumnId="97"/></x:queryTableFields><q:queryTableRefresh><q:queryTableFields count="41"><q:queryTableField id="98" tableColumnId="96"/></q:queryTableFields></q:queryTableRefresh></q:extLst></q:queryTable>"#
    );
    zip.insert("xl/queryTables/queryTable1.xml".to_string(), query.into_bytes());
    let items: Vec<(&str, &[u8])> = zip.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
    let (mut wb, _) = read_xlsx(&make_zip(&items)).unwrap();
    Arc::make_mut(&mut wb.sheets[0]).tables[0].columns.pop();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    let sheet = sheet_part(&u, "Data");
    let (_, table) = u.rels(&sheet).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let (_, query) = u.rels(&table).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/queryTable")).unwrap();
    let text = u.text(&query);
    assert!(text.contains(r#"<q:queryTableFields count="1">"#), "{text}");
    assert!(!text.contains(r#"id="2" tableColumnId="2""#), "{text}");
    for retained in [
        r#"<x:queryTableField id="77" tableColumnId="99"/>"#,
        r#"<q:queryTableField id="88" tableColumnId="98"/>"#,
        r#"<x:queryTableFields count="42"><x:queryTableField id="99" tableColumnId="97"/></x:queryTableFields>"#,
        r#"<q:queryTableFields count="41"><q:queryTableField id="98" tableColumnId="96"/></q:queryTableFields>"#,
    ] {
        assert!(text.contains(retained), "missing {retained}: {text}");
    }
}

#[test]
fn a_query_field_whose_column_is_gone_is_dropped_on_save() {
    let (mut wb, _) = read_xlsx(&query_table_package()).unwrap();
    Arc::make_mut(&mut wb.sheets[0]).tables[0].columns.pop();
    let out = write_xlsx(&wb).unwrap();
    let u = Unpacked::new(&out);
    u.assert_valid();
    let sheet = sheet_part(&u, "Data");
    let (_, table) = u.rels(&sheet).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let (_, query) = u.rels(&table).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/queryTable")).unwrap();
    let text = u.text(&query);
    assert!(text.contains("<queryTableField id=\"1\" name=\"Id\" tableColumnId=\"1\"/>"), "{text}");
    assert!(!text.contains("name=\"Name\""), "{text}");
    assert!(text.contains("<queryTableFields count=\"1\">"), "{text}");
}

#[test]
fn a_query_field_with_single_quoted_attributes_follows_its_column() {
    let mut zip = Unpacked::new(&query_table_package()).parts;
    let query = String::from_utf8(zip["xl/queryTables/queryTable1.xml"].clone()).unwrap().replace('"', "'");
    zip.insert("xl/queryTables/queryTable1.xml".to_string(), query.into_bytes());
    let items: Vec<(&str, &[u8])> = zip.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
    let (mut wb, _) = read_xlsx(&make_zip(&items)).unwrap();
    Arc::make_mut(&mut wb.sheets[0]).tables[0].columns.swap(0, 1);
    let out = write_xlsx(&wb).unwrap();
    let u = Unpacked::new(&out);
    u.assert_valid();
    let sheet = sheet_part(&u, "Data");
    let (_, table) = u.rels(&sheet).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/table")).unwrap();
    let (_, query) = u.rels(&table).into_iter().map(|r| (r.1, r.2)).find(|(ty, _)| ty.ends_with("/queryTable")).unwrap();
    let text = u.text(&query);
    assert!(text.contains("<queryTableField id=\"1\" name=\"Id\" tableColumnId=\"2\"/>"), "{text}");
    assert!(text.contains("<queryTableField id=\"2\" name=\"Name\" tableColumnId=\"1\"/>"), "{text}");
}

/// Where a link with `target`, in a workbook read from `from`, points once saved into `to`.
#[cfg(unix)]
fn rebased(target: &str, from: &str, to: &str) -> String {
    let link = |rel_type: &str| gridcraft_model::PreservedRel {
        id: "rId1".into(),
        rel_type: format!("{NS_R}/{rel_type}"),
        target: target.into(),
        external: true,
    };
    let part = gridcraft_model::PreservedPart {
        name: "xl/externalLinks/externalLink1.xml".into(),
        content_type: String::new(),
        data: Arc::from(&b""[..]),
        rels: vec![link("externalLinkPath"), link("hyperlink")],
        ..Default::default()
    };
    let mut wb = gridcraft_model::Workbook::new();
    wb.preserved = Some(Arc::new(gridcraft_model::Preserved { parts: vec![part], ..Default::default() }));
    wb.source_dir = Some(from.into());
    let Some(out) = crate::rebase_links(&wb, std::path::Path::new(to)) else { return target.into() };
    let rels = &out.preserved.as_ref().unwrap().parts[0].rels;
    assert_eq!(rels[1].target, target, "only paths of linked workbooks change");
    rels[0].target.clone()
}

#[test]
#[cfg(unix)]
fn saving_into_another_folder_rebases_relative_links_to_workbooks() {
    assert_eq!(rebased("Source.xlsx", "/links", "/links/move2"), "../Source.xlsx");
    assert_eq!(rebased("Source.xlsx", "/links", "/other/deeper"), "../../links/Source.xlsx");
    assert_eq!(rebased("../Source.xlsx", "/links/move2", "/links"), "Source.xlsx");
    assert_eq!(rebased("sub\\Source.xlsx", "/links", "/links/sub"), "Source.xlsx");
    assert_eq!(rebased("./sub/../Source.xlsx", "/links", "/links/sub/"), "../Source.xlsx");
    // Folder names from the file system are written as a URI path; the target's own spelling stays.
    assert_eq!(rebased("My%20Book.xlsx", "/links/q2 data", "/links"), "q2%20data/My%20Book.xlsx");
    assert_eq!(rebased("Résumé.xlsx", "/a/Été", "/a"), "Été/Résumé.xlsx");
    // The same folder, absolute paths, URLs and paths above the root are kept as they are.
    assert_eq!(rebased("Source.xlsx", "/links/", "/links/x/.."), "Source.xlsx");
    for target in ["/links/Source.xlsx", "file:///C:/links/Source.xlsx", "C:\\links\\Source.xlsx", "https://example.com/Source.xlsx", "../../x.xlsx"]
    {
        assert_eq!(rebased(target, "/links", "/links/move2"), target);
    }
    // Without the folder it was read from, nothing to rebase.
    let (mut wb, _) = read_xlsx(&rich_package()).unwrap();
    assert!(crate::rebase_links(&wb, std::path::Path::new("/elsewhere")).is_none());
    wb.source_dir = Some("relative/dir".into());
    assert!(crate::rebase_links(&wb, std::path::Path::new("/elsewhere")).is_none());
}

// ------------------------------------------------------------------ chart sheets (#727)

const NS_C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const CT_PREFIX: &str = "application/vnd.openxmlformats-officedocument";

fn chart_xml(formula: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><c:chartSpace xmlns:c="{NS_C}"><c:chart><c:plotArea><c:barChart><c:ser><c:val><c:numRef><c:f>{formula}</c:f></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#
    )
}

fn chartsheet_xml(note: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><chartsheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheetViews><sheetView workbookViewId="0"/></sheetViews><pageSetup r:id="rId2"/><drawing r:id="rId1"/><!-- {note} --></chartsheet>"#
    )
}

fn drawing_xml(note: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"><!-- {note} --></xdr:wsDr>"#
    )
}

fn worksheet_xml(value: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>{value}</t></is></c></row></sheetData></worksheet>"#
    )
}

/// Sheets in file order: Data, Chart1 (a chart sheet on Data), More, Spare, Last (a hidden chart
/// sheet on More, last in the list). "More" has a print area; the active tab is "More".
fn chartsheet_package() -> Vec<u8> {
    chartsheet_package_with_active(2)
}

fn chartsheet_package_with_active(active: usize) -> Vec<u8> {
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><bookViews><workbookView activeTab="{active}"/></bookViews><sheets><sheet name="Data" sheetId="1" r:id="rId1"/><sheet name="Chart1" sheetId="2" r:id="rId2"/><sheet name="More" sheetId="3" r:id="rId3"/><sheet name="Spare" sheetId="4" r:id="rId4"/><sheet name="Last" sheetId="9" state="hidden" r:id="rId5"/></sheets><definedNames><definedName name="_xlnm.Print_Area" localSheetId="2">More!$A$1:$B$2</definedName></definedNames></workbook>"#
    );
    let content_types = format!(
        r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="bin" ContentType="{CT_PREFIX}.spreadsheetml.printerSettings"/><Override PartName="/xl/workbook.xml" ContentType="{CT_PREFIX}.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="{CT_PREFIX}.spreadsheetml.worksheet+xml"/><Override PartName="/xl/worksheets/sheet2.xml" ContentType="{CT_PREFIX}.spreadsheetml.worksheet+xml"/><Override PartName="/xl/worksheets/sheet3.xml" ContentType="{CT_PREFIX}.spreadsheetml.worksheet+xml"/><Override PartName="/xl/chartsheets/sheet1.xml" ContentType="{CT_PREFIX}.spreadsheetml.chartsheet+xml"/><Override PartName="/xl/chartsheets/sheet2.xml" ContentType="{CT_PREFIX}.spreadsheetml.chartsheet+xml"/><Override PartName="/xl/drawings/drawing1.xml" ContentType="{CT_PREFIX}.drawing+xml"/><Override PartName="/xl/drawings/drawing2.xml" ContentType="{CT_PREFIX}.drawing+xml"/><Override PartName="/xl/charts/chart1.xml" ContentType="{CT_PREFIX}.drawingml.chart+xml"/><Override PartName="/xl/charts/chart2.xml" ContentType="{CT_PREFIX}.drawingml.chart+xml"/></Types>"#
    );
    let (cs1, cs2) = (chartsheet_xml("first"), chartsheet_xml("last"));
    let (d1, d2) = (drawing_xml("first"), drawing_xml("last"));
    let (c1, c2) = (chart_xml("Data!$A$1:$A$3"), chart_xml("'More'!$A$1"));
    let (s1, s2, s3) = (worksheet_xml("data"), worksheet_xml("more"), worksheet_xml("spare"));
    make_zip(&[
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", rels(&[("rId1", "officeDocument", "xl/workbook.xml")]).as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[
                ("rId1", "worksheet", "worksheets/sheet1.xml"),
                ("rId2", "chartsheet", "chartsheets/sheet1.xml"),
                ("rId3", "worksheet", "worksheets/sheet2.xml"),
                ("rId4", "worksheet", "worksheets/sheet3.xml"),
                ("rId5", "chartsheet", "chartsheets/sheet2.xml"),
            ])
            .as_bytes(),
        ),
        ("xl/worksheets/sheet1.xml", s1.as_bytes()),
        ("xl/worksheets/sheet2.xml", s2.as_bytes()),
        ("xl/worksheets/sheet3.xml", s3.as_bytes()),
        ("xl/chartsheets/sheet1.xml", cs1.as_bytes()),
        ("xl/chartsheets/sheet2.xml", cs2.as_bytes()),
        (
            "xl/chartsheets/_rels/sheet1.xml.rels",
            rels(&[("rId1", "drawing", "../drawings/drawing1.xml"), ("rId2", "printerSettings", "../printerSettings/printerSettings1.bin")])
                .as_bytes(),
        ),
        ("xl/chartsheets/_rels/sheet2.xml.rels", rels(&[("rId1", "drawing", "../drawings/drawing2.xml")]).as_bytes()),
        ("xl/printerSettings/printerSettings1.bin", PRINTER),
        ("xl/drawings/drawing1.xml", d1.as_bytes()),
        ("xl/drawings/drawing2.xml", d2.as_bytes()),
        ("xl/drawings/_rels/drawing1.xml.rels", rels(&[("rId1", "chart", "../charts/chart1.xml")]).as_bytes()),
        ("xl/drawings/_rels/drawing2.xml.rels", rels(&[("rId1", "chart", "../charts/chart2.xml")]).as_bytes()),
        ("xl/charts/chart1.xml", c1.as_bytes()),
        ("xl/charts/chart2.xml", c2.as_bytes()),
    ])
}

/// Thousands of chart-sheet entries naming one chart sheet's relationship: its graph is walked
/// and its charts parsed once when saving, not once per entry.
#[test]
fn chart_sheet_entries_sharing_a_graph_are_checked_once() {
    let bytes = chartsheet_package();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut data = Vec::new();
        f.read_to_end(&mut data).unwrap();
        parts.push((f.name().unwrap().to_string(), data));
    }
    let extra: String = (0..3_000).map(|i| format!(r#"<sheet name="Copy{i}" sheetId="{}" r:id="rId2"/>"#, 100 + i)).collect();
    for (name, data) in &mut parts {
        if name == "xl/workbook.xml" {
            *data = String::from_utf8(data.clone()).unwrap().replace("</sheets>", &format!("{extra}</sheets>")).into_bytes();
        }
    }
    let refs: Vec<(&str, &[u8])> = parts.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    let (wb, _) = read_xlsx(&make_zip(&refs)).unwrap();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    assert!(written_sheets(&u).iter().any(|(n, _)| n == "Chart1"));
}

/// The sheets of a written workbook: (name, state) in file order.
fn written_sheets(u: &Unpacked) -> Vec<(String, String)> {
    let wb = xml::parse(u.parts.get("xl/workbook.xml").unwrap()).unwrap();
    wb.child("sheets").unwrap().kids("sheet").map(|s| (s.attr("name").unwrap().to_string(), s.attr("state").unwrap_or("").to_string())).collect()
}

/// The part a written chart sheet is in, found through the workbook relationship; its drawing and
/// that drawing's chart, followed through relationships.
fn chart_sheet_chain(u: &Unpacked, name: &str) -> (String, String, String) {
    let wb = xml::parse(u.parts.get("xl/workbook.xml").unwrap()).unwrap();
    let id = wb.child("sheets").unwrap().kids("sheet").find(|s| s.attr("name") == Some(name)).unwrap().attr("id").unwrap().to_string();
    let (ty, part) = u.target("xl/workbook.xml", &id);
    assert!(ty.ends_with("/chartsheet"), "{ty}");
    let drawing = u.rels(&part).into_iter().find(|r| r.1.ends_with("/drawing")).unwrap().2;
    let chart = u.rels(&drawing).into_iter().find(|r| r.1.ends_with("/chart")).unwrap().2;
    (part, drawing, chart)
}

#[test]
fn chart_sheets_survive_a_round_trip_in_place() {
    let (wb, rep) = read_xlsx(&chartsheet_package()).unwrap();
    assert!(!rep.warnings.iter().any(|w| w.contains("skipped") || w.contains("dropped")), "{:?}", rep.warnings);
    let names: Vec<&str> = wb.sheets.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Data", "More", "Spare"], "chart sheets are not worksheets");

    let out = write_xlsx(&wb).unwrap();
    let u = Unpacked::new(&out);
    u.assert_valid();
    // Same order, same visibility, the way Excel shows the tabs.
    assert_eq!(
        written_sheets(&u),
        [("Data", ""), ("Chart1", ""), ("More", ""), ("Spare", ""), ("Last", "hidden")].map(|(a, b)| (a.to_string(), b.to_string())),
    );
    // Sheet ids are unique.
    let wbx = u.text("xl/workbook.xml");
    let mut ids: Vec<String> = wbx.match_indices("<sheet ").map(|(i, _)| attr_of(&wbx[i..], "sheet", "sheetId")).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 5, "{wbx}");
    // Positions in the file, not in the model, for the active tab and the print area.
    assert_eq!(attr_of(&wbx, "workbookView", "activeTab"), "2", "More is the third tab");
    assert_eq!(attr_of(&wbx, "definedName", "localSheetId"), "2", "{wbx}");

    // Every part of both chart sheets is in the output, byte for byte, behind the same chain.
    for (name, cs, drawing, chart) in [("Chart1", "first", "first", "Data!$A$1:$A$3"), ("Last", "last", "last", "'More'!$A$1")] {
        let (cs_part, d_part, c_part) = chart_sheet_chain(&u, name);
        assert_eq!(u.text(&cs_part), chartsheet_xml(cs), "{name}");
        assert_eq!(u.text(&d_part), drawing_xml(drawing), "{name}");
        assert_eq!(u.text(&c_part), chart_xml(chart), "{name}");
    }
    // The first chart sheet's printer settings follow its `<pageSetup r:id>`.
    let (cs_part, _, _) = chart_sheet_chain(&u, "Chart1");
    let ps = u.target(&cs_part, &attr_of(&u.text(&cs_part), "pageSetup", "r:id"));
    assert!(ps.0.ends_with("/printerSettings"));
    assert_eq!(u.parts.get(&ps.1).unwrap(), PRINTER);

    // Reading the output again finds the same two chart sheets, and a second save is stable.
    let (wb2, rep2) = read_xlsx(&out).unwrap();
    assert!(!rep2.warnings.iter().any(|w| w.contains("skipped") || w.contains("dropped")), "{:?}", rep2.warnings);
    let again = Unpacked::new(&write_xlsx(&wb2).unwrap());
    again.assert_valid();
    assert_eq!(written_sheets(&again), written_sheets(&u));
}

/// The native codec used by both .json and .scjson must retain chart-sheet graphs.
/// Original generated package/inputs; inspection follows the written package relationships.
#[test]
fn chart_sheets_survive_the_native_json_and_scjson_workbook_format() {
    use gridcraft_core::{CellRef, Value};
    use gridcraft_model::Workbook;

    for active in [2, 1] {
        let (mut wb, _) = read_xlsx(&chartsheet_package_with_active(active)).unwrap();
        // Both charts' series refer to actual numeric cells, independently of the opaque parts.
        for (row, number) in [1.0, 2.0, 3.0].into_iter().enumerate() {
            wb.sheet_mut(0).unwrap().set_value(CellRef::new(row as u32, 0), Value::Number(number));
        }
        wb.sheet_mut(1).unwrap().set_value(CellRef::new(0, 0), Value::Number(9.0));
        wb.source_dir = Some("/original-folder".into());
        wb.source_path = Some("/original-folder/book.xlsx".into());

        let direct_bytes = write_xlsx(&wb).unwrap();
        let direct = Unpacked::new(&direct_bytes);
        direct.assert_valid();
        let (direct_book, _) = read_xlsx(&direct_bytes).unwrap();
        let native = craft_gridcraft_format::write(&wb).unwrap();
        let native_text = std::str::from_utf8(&native).unwrap();
        assert!(!native_text.contains("original-folder"), "runtime source paths stay out of the native file");
        let back: Workbook = craft_gridcraft_format::read(&native).unwrap();
        let bytes = write_xlsx(&back).unwrap();
        let output = Unpacked::new(&bytes);
        output.assert_valid();
        assert_eq!(written_sheets(&output), written_sheets(&direct), "source activeTab {active}");
        let saved_active = attr_of(&output.text("xl/workbook.xml"), "workbookView", "activeTab");
        let direct_active = attr_of(&direct.text("xl/workbook.xml"), "workbookView", "activeTab");
        // The native format stores the modeled worksheet index, while XLSX also preserves
        // the imported chart-tab view until a worksheet is selected.
        assert_eq!(direct_active, if active == 1 { "1" } else { "2" });
        assert_eq!(saved_active, if active == 1 { "0" } else { "2" });
        assert_eq!(back.active_sheet(), direct_book.active_sheet());
        // More remains active as the ordinary worksheet selection; a chart-active source uses
        // worksheet zero after native JSON serialization without losing either chart sheet.
        assert_eq!(back.active_sheet(), if active == 2 { 1 } else { 0 });
        for name in ["Chart1", "Last"] {
            let original = chart_sheet_chain(&direct, name);
            let saved = chart_sheet_chain(&output, name);
            for (a, b) in [(&original.0, &saved.0), (&original.1, &saved.1), (&original.2, &saved.2)] {
                assert_eq!(output.parts.get(b), direct.parts.get(a), "{name}");
            }
        }
        let (reopened, _) = read_xlsx(&bytes).unwrap();
        for (si, cell) in [(0, "A1"), (0, "A2"), (0, "A3"), (1, "A1")] {
            let cell = CellRef::parse(cell).unwrap();
            assert_eq!(reopened.sheet(si).unwrap().value(cell), direct_book.sheet(si).unwrap().value(cell));
        }
        let (part, _, _) = chart_sheet_chain(&output, "Chart1");
        let printer = output.target(&part, &attr_of(&output.text(&part), "pageSetup", "r:id"));
        assert_eq!(output.parts.get(&printer.1).unwrap(), PRINTER);
        // Older native JSON has no chart-sheet field and remains readable as worksheets only.
        let mut older = serde_json::to_value(&wb).unwrap();
        older.as_object_mut().unwrap().remove("chart_sheets");
        let old: Workbook = craft_gridcraft_format::read(&serde_json::to_vec(&older).unwrap()).unwrap();
        assert!(old.preserved.is_none());
        let output = Unpacked::new(&write_xlsx(&old).unwrap());
        assert_eq!(written_sheets(&output).iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["Data", "More", "Spare"]);
    }
}

#[test]
fn a_passive_save_keeps_the_active_chart_tab_until_a_worksheet_is_selected() {
    let mut source = Unpacked::new(&chartsheet_package());
    let chart = source.text("xl/chartsheets/sheet1.xml").replace("workbookViewId=\"0\"", "workbookViewId=\"0\" tabSelected=\"1\"");
    let book = source.text("xl/workbook.xml").replace("activeTab=\"2\"", "activeTab=\"1\"");
    source.parts.insert("xl/workbook.xml".into(), book.into_bytes());
    source.parts.insert("xl/chartsheets/sheet1.xml".into(), chart.as_bytes().to_vec());
    let package = make_zip(&source.parts.iter().map(|(name, data)| (name.as_str(), data.as_slice())).collect::<Vec<_>>());
    let (wb, _) = read_xlsx(&package).unwrap();
    assert_eq!(wb.active_sheet(), 0, "GridCraft still opens a modelled worksheet");
    let saved = write_xlsx(&wb.clone()).unwrap();
    let out = Unpacked::new(&saved);
    out.assert_valid();
    assert_eq!(written_sheets(&out), written_sheets(&source));
    assert_eq!(attr_of(&out.text("xl/workbook.xml"), "workbookView", "activeTab"), "1");
    assert!(!out.text("xl/worksheets/sheet1.xml").contains("tabSelected=\"1\""));
    let (chart_part, drawing, plot) = chart_sheet_chain(&out, "Chart1");
    assert_eq!(out.text(&chart_part), chart);
    assert_eq!(out.text(&drawing), drawing_xml("first"));
    assert_eq!(out.text(&plot), chart_xml("Data!$A$1:$A$3"));

    let (reopened, _) = read_xlsx(&saved).unwrap();
    assert_eq!(attr_of(&Unpacked::new(&write_xlsx(&reopened).unwrap()).text("xl/workbook.xml"), "workbookView", "activeTab"), "1");
    for (sheet, tab) in [(1, "2"), (0, "0")] {
        reopened.set_active_sheet(sheet);
        let out = Unpacked::new(&write_xlsx(&reopened).unwrap());
        assert_eq!(attr_of(&out.text("xl/workbook.xml"), "workbookView", "activeTab"), tab);
        assert!(out.text(&format!("xl/worksheets/sheet{}.xml", sheet + 1)).contains("tabSelected=\"1\""));
    }

    let (mut stale, _) = read_xlsx(&package).unwrap();
    stale.sheet_mut(0).unwrap().name = "Renamed".into();
    let dropped = Unpacked::new(&write_xlsx(&stale).unwrap());
    assert!(!written_sheets(&dropped).iter().any(|(name, _)| name == "Chart1"));
    assert_eq!(attr_of(&dropped.text("xl/workbook.xml"), "workbookView", "activeTab"), "0");
}

#[test]
fn a_chart_sheet_whose_data_sheet_was_renamed_is_dropped_with_its_parts() {
    let (mut wb, _) = read_xlsx(&chartsheet_package()).unwrap();
    wb.sheet_mut(0).unwrap().name = "Renamed".into();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    // "Chart1" plots Data, which is gone under that name; "Last" plots More, which is not.
    assert_eq!(written_sheets(&u).iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["Renamed", "More", "Spare", "Last"]);
    assert!(u.find(chart_xml("Data!$A$1:$A$3").as_bytes()).is_empty());
    assert!(u.find(drawing_xml("first").as_bytes()).is_empty());
    assert!(u.find(PRINTER).is_empty());
    chart_sheet_chain(&u, "Last");
    let wbx = u.text("xl/workbook.xml");
    assert_eq!(attr_of(&wbx, "workbookView", "activeTab"), "1");
    assert_eq!(attr_of(&wbx, "definedName", "localSheetId"), "1");
}

#[test]
fn a_chart_sheet_whose_name_a_worksheet_took_is_dropped() {
    let (mut wb, _) = read_xlsx(&chartsheet_package()).unwrap();
    wb.sheet_mut(2).unwrap().name = "LAST".into();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    assert_eq!(written_sheets(&u).iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["Data", "Chart1", "More", "LAST"]);
    assert!(u.find(chart_xml("'More'!$A$1").as_bytes()).is_empty());
    chart_sheet_chain(&u, "Chart1");
}

#[test]
fn formulas_name_the_sheets_a_chart_plots() {
    use crate::passthrough::sheet_names_in;
    assert_eq!(sheet_names_in("Data!$A$1:$A$3"), ["Data"]);
    assert_eq!(sheet_names_in("'My ''Sheet'!$A$1,Data!$B$1"), ["My 'Sheet", "Data"]);
    assert_eq!(sheet_names_in("SUM(Data!A1:A3,'Other sheet'!B2)"), ["Data", "Other sheet"]);
    assert!(sheet_names_in("[1]Ext!A1").is_empty() && sheet_names_in("[1]Ext!A1:A3").is_empty());
    assert!(sheet_names_in("Name").is_empty() && sheet_names_in("").is_empty());
}

#[test]
fn file_version_and_calc_features_survive_a_save() {
    // Excel trusts the saved cell values only when workbook.xml carries both <fileVersion> and the
    // calcFeatures extension; without them it recalculates everything on open (#799).
    let calc_features = r#"<ext uri="{B58B0392-4F1F-4190-BB64-5DF3571DCE5F}" xmlns:xcalcf="http://schemas.microsoft.com/office/spreadsheetml/2018/calcfeatures"><xcalcf:calcFeatures><xcalcf:feature name="microsoft.com:RD"/><xcalcf:feature name="microsoft.com:Single"/><xcalcf:feature name="microsoft.com:FV"/><xcalcf:feature name="microsoft.com:CNMTM"/><xcalcf:feature name="microsoft.com:LET_WF"/><xcalcf:feature name="microsoft.com:ARRAYTEXT_WF"/></xcalcf:calcFeatures></ext>"#;
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><fileVersion appName="xl" lastEdited="7" lowestEdited="7" rupBuild="11008"/><workbookPr/><sheets><sheet name="A" sheetId="1" r:id="rId1"/></sheets><calcPr calcId="191029"/><extLst><ext uri="{{140A7094-0E35-4892-8432-C4D2E57EDEB5}}" xmlns:x15="http://schemas.microsoft.com/office/spreadsheetml/2010/11/main"><x15:workbookPr chartTrackingRefBase="1"/></ext>{calc_features}</extLst></workbook>"#
    );
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}"><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="B1"><f>A1*2</f><v>2</v></c></row></sheetData></worksheet>"#
    );
    let bytes = make_zip(&[
        ("[Content_Types].xml", super::CT.as_bytes()),
        ("_rels/.rels", super::ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels(&[("rId1", "worksheet", "worksheets/sheet1.xml")]).as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ]);
    let (wb, _) = read_xlsx(&bytes).unwrap();
    // Twice: what was kept on the first save is read back and kept again.
    let (again, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    for saved in [write_xlsx(&wb).unwrap(), write_xlsx(&again).unwrap()] {
        let u = Unpacked::new(&saved);
        u.assert_valid();
        let text = u.text("xl/workbook.xml");
        let root = xml::parse(text.as_bytes()).unwrap();
        // Schema order: fileVersion is the first child of <workbook>, extLst the last.
        assert_eq!(root.children.first().map(|e| e.name.as_str()), Some("fileVersion"), "{text}");
        assert_eq!(root.children.last().map(|e| e.name.as_str()), Some("extLst"), "{text}");
        assert!(text.contains(r#"<fileVersion appName="xl" lastEdited="7" lowestEdited="7" rupBuild="11008"/>"#), "{text}");
        // The x15 workbook properties are kept too, in source order (see tests::extlist).
        let x15 = r#"<ext uri="{140A7094-0E35-4892-8432-C4D2E57EDEB5}" xmlns:x15="http://schemas.microsoft.com/office/spreadsheetml/2010/11/main"><x15:workbookPr chartTrackingRefBase="1"/></ext>"#;
        assert!(text.contains(&format!("<extLst>{x15}{calc_features}</extLst>")), "{text}");
    }

    // A workbook that had neither gets a <fileVersion> naming GridCraft (#1699), kept on the next
    // save, and no calcFeatures: Excel recalculates it on open.
    let new = write_xlsx(&gridcraft_model::Workbook::new()).unwrap();
    let (reread, _) = read_xlsx(&new).unwrap();
    for saved in [new, write_xlsx(&reread).unwrap()] {
        let u = Unpacked::new(&saved);
        u.assert_valid();
        let plain = u.text("xl/workbook.xml");
        let root = xml::parse(plain.as_bytes()).unwrap();
        assert_eq!(root.children.first().map(|e| e.name.as_str()), Some("fileVersion"), "{plain}");
        assert!(plain.contains(r#"<fileVersion appName="gridcraft"/>"#) && !plain.contains("extLst"), "{plain}");
    }
}

const LOGO: &[u8] = b"\x89PNG\r\n\x1a\n letterhead logo";
const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n footer signature";
const HF_VML: &str = r##"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:x="urn:schemas-microsoft-com:office:excel"><o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data="1"/></o:shapelayout><v:shapetype id="_x0000_t75" coordsize="21600,21600" o:spt="75" o:preferrelative="t" path="m@4@5l@4@11@9@11@9@5xe" filled="f" stroked="f"/><v:shape id="LH" o:spid="_x0000_s1025" type="#_x0000_t75" style="position:absolute;margin-left:0;margin-top:0;width:120pt;height:40pt;z-index:1"><v:imagedata o:relid="rId1" o:title="logo"/><o:lock v:ext="edit" rotation="t"/></v:shape><v:shape id="CF" o:spid="_x0000_s1026" type="#_x0000_t75" style="position:absolute;margin-left:0;margin-top:0;width:80pt;height:20pt;z-index:2"><v:imagedata o:relid="rId2" o:title="signature"/><o:lock v:ext="edit" rotation="t"/></v:shape></xml>"##;

/// The VML drawing of one note and nothing else. [`VML`] also holds a check box that only the
/// drawing lists, which is kept with the drawing (and its source shape block).
const NOTE_VML: &str = r##"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:x="urn:schemas-microsoft-com:office:excel"><o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data="1"/></o:shapelayout><v:shape id="_x0000_s1027" type="#_x0000_t202" style="position:absolute"><v:textbox><div>old note<br></div></v:textbox><x:ClientData ObjectType="Note"><x:Row>0</x:Row><x:Column>0</x:Column></x:ClientData></v:shape></xml>"##;

/// #1257: a letterhead in the header and a picture in the footer (`&G`), drawn from a VML part
/// that `<legacyDrawingHF>` names, next to a note whose VML drawing GridCraft rewrites.
fn header_picture_package() -> Vec<u8> {
    let types = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="vml" ContentType="application/vnd.openxmlformats-officedocument.vmlDrawing"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/comments1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml"/></Types>"#;
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Invoice" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let sheet = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/><headerFooter><oddHeader>&amp;L&amp;G&amp;CInvoice</oddHeader><oddFooter>&amp;C&amp;G</oddFooter></headerFooter><legacyDrawing r:id="rId2"/><legacyDrawingHF r:id="rId3"/></worksheet>"#
    );
    let root_rels = rels(&[("rId1", "officeDocument", "xl/workbook.xml")]);
    let wb_rels = rels(&[("rId1", "worksheet", "worksheets/sheet1.xml")]);
    let sheet_rels = rels(&[
        ("rId1", "comments", "../comments1.xml"),
        ("rId2", "vmlDrawing", "../drawings/vmlDrawing1.vml"),
        ("rId3", "vmlDrawing", "../drawings/vmlDrawing2.vml"),
    ]);
    let hf_rels = rels(&[("rId1", "image", "../media/image1.png"), ("rId2", "image", "../media/image2.png")]);
    make_zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels.as_bytes()),
        ("xl/comments1.xml", COMMENTS.as_bytes()),
        ("xl/drawings/vmlDrawing1.vml", NOTE_VML.as_bytes()),
        ("xl/drawings/vmlDrawing2.vml", HF_VML.as_bytes()),
        ("xl/drawings/_rels/vmlDrawing2.vml.rels", hf_rels.as_bytes()),
        ("xl/media/image1.png", LOGO),
        ("xl/media/image2.png", SIGNATURE),
    ])
}

#[test]
fn header_and_footer_pictures_survive_a_save() {
    let (wb, rep) = read_xlsx(&header_picture_package()).unwrap();
    assert!(!rep.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep.warnings);
    assert_eq!(wb.sheet(0).unwrap().comments.len(), 1, "the note is modelled");
    // Twice: what was kept on the first save is read back and kept again.
    let (again, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    for saved in [write_xlsx(&wb).unwrap(), write_xlsx(&again).unwrap()] {
        let u = Unpacked::new(&saved);
        u.assert_valid();
        let sheet = sheet_part(&u, "Invoice");
        let sx = u.text(&sheet);
        assert!(sx.contains("<oddHeader>&amp;L&amp;G&amp;CInvoice</oddHeader>"), "{sx}");
        let (ty, vml) = u.target(&sheet, &attr_of(&sx, "legacyDrawingHF", "r:id"));
        assert!(ty.ends_with("/vmlDrawing"), "{ty}");
        assert_eq!(u.text(&vml), HF_VML);
        let pictures: Vec<(String, Vec<u8>)> = u.rels(&vml).into_iter().map(|r| (r.0, u.parts.get(&r.2).unwrap().clone())).collect();
        assert_eq!(pictures, [("rId1".to_string(), LOGO.to_vec()), ("rId2".to_string(), SIGNATURE.to_vec())]);
        // The notes keep their own drawing; CT_Worksheet puts legacyDrawingHF right after it.
        let notes = u.target(&sheet, &attr_of(&sx, "legacyDrawing", "r:id")).1;
        assert_ne!(notes, vml);
        assert!(u.text(&notes).contains("ObjectType=\"Note\""));
        assert!(sx.find("<headerFooter").unwrap() < sx.find("<legacyDrawing ").unwrap());
        assert!(sx.find("<legacyDrawing ").unwrap() < sx.find("<legacyDrawingHF ").unwrap());
    }
}

/// The shape blocks a VML drawing claims (`<o:idmap data>`) and the blocks of its shape ids
/// (`_x0000_s1025` is in block 1).
fn vml_blocks(vml: &str) -> (Vec<u64>, Vec<u64>) {
    let i = vml.find("<o:idmap").unwrap_or_else(|| panic!("no idmap in {vml}"));
    let data = attr_of(&vml[i..], "o:idmap", "data");
    let idmap = data.split(',').map(|b| b.trim().parse().unwrap()).collect();
    let spids = vml
        .match_indices("_x0000_s")
        .map(|(j, m)| vml[j + m.len()..].chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u64>().unwrap() / 1024)
        .collect();
    (idmap, spids)
}

#[test]
fn notes_take_shape_blocks_the_header_pictures_dont_use() {
    let (wb, _) = read_xlsx(&header_picture_package()).unwrap();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    let sheet = sheet_part(&u, "Invoice");
    let sx = u.text(&sheet);
    let (hf_map, hf_ids) = vml_blocks(&u.text(&u.target(&sheet, &attr_of(&sx, "legacyDrawingHF", "r:id")).1));
    let (notes_map, notes_ids) = vml_blocks(&u.text(&u.target(&sheet, &attr_of(&sx, "legacyDrawing", "r:id")).1));
    assert_eq!((hf_map.as_slice(), hf_ids.as_slice()), ([1].as_slice(), [1, 1].as_slice()), "the header drawing is kept as it was");
    assert!(!notes_ids.is_empty());
    for b in notes_map.iter().chain(&notes_ids) {
        assert!(!hf_map.contains(b) && !hf_ids.contains(b), "notes reuse shape block {b}: {notes_map:?} {notes_ids:?}");
    }
    assert!(notes_ids.iter().all(|b| notes_map.contains(b)), "note ids outside their drawing's blocks");
}

// ---------------------------------------------------------------- PivotTables on another workbook

const EXT_CACHE_RANGE: &str = r#"<worksheetSource ref="A1:B2" sheet="Src" r:id="rId2"/>"#;
const EXT_CACHE_NAME: &str = r#"<worksheetSource name="SrcData" r:id="rId2"/>"#;
const EXT_LINK_TARGET: &str = "file:///C:/data/source.xlsx";
const EXT_RECORDS: &str = r#"<?xml version="1.0"?><pivotCacheRecords xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="1"><r><x v="0"/><n v="5"/></r></pivotCacheRecords>"#;
/// Source styles: custom number format 170 and two differential formats (the second blue).
const EXT_STYLES: &str = r#"<?xml version="1.0"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="1"><numFmt numFmtId="170" formatCode="0.0%"/></numFmts><fonts count="1"><font/></fonts><fills count="1"><fill/></fills><borders count="1"><border/></borders><cellXfs count="1"><xf/></cellXfs><dxfs count="2"><dxf><font><b/></font></dxf><dxf><font><color rgb="FF0000FF"/></font></dxf></dxfs></styleSheet>"#;

fn ext_cache(source: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="{NS_MAIN}" xmlns:r="{NS_R}" r:id="rId1" recordCount="1"><cacheSource type="worksheet">{source}</cacheSource><cacheFields count="2"><cacheField name="K" numFmtId="0"><sharedItems count="1"><s v="x"/></sharedItems></cacheField><cacheField name="V" numFmtId="0"><sharedItems containsNumber="1"/></cacheField></cacheFields></pivotCacheDefinition>"#
    )
}

fn ext_table(name: &str, cache_id: u32) -> String {
    format!(
        r#"<?xml version="1.0"?><pivotTableDefinition xmlns="{NS_MAIN}" name="{name}" cacheId="{cache_id}" dataCaption="Values"><location ref="A3:B5" firstHeaderRow="1" firstDataRow="1" firstDataCol="1"/><pivotFields count="2"><pivotField axis="axisRow" showAll="0"><items count="2"><item x="0"/><item t="default"/></items></pivotField><pivotField dataField="1" showAll="0"/></pivotFields><rowFields count="1"><field x="0"/></rowFields><dataFields count="1"><dataField name="Sum of V" fld="1" baseField="0" baseItem="0" numFmtId="170"/></dataFields><formats count="1"><format dxfId="1"><pivotArea grandRow="1" outline="0" fieldPosition="0"/></format></formats></pivotTableDefinition>"#
    )
}

/// Sheets "Report" and "More", each with a PivotTable on cache 1, whose source (a range, or a
/// name with `by_name`) is in another workbook; with `shared` both use one cache, otherwise only
/// "Report" has a PivotTable. `link_kind` is the type of the cache's relationship to the source.
fn ext_pivot_package(by_name: bool, shared: bool, link_kind: &str) -> Vec<u8> {
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Report" sheetId="1" r:id="rId1"/><sheet name="More" sheetId="2" r:id="rId2"/></sheets><pivotCaches><pivotCache cacheId="1" r:id="rId3"/></pivotCaches></workbook>"#
    );
    let ct = |part: &str, ty: &str| format!(r#"<Override PartName="/{part}" ContentType="{CT_PREFIX}.spreadsheetml.{ty}+xml"/>"#);
    let content_types = format!(
        r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>{}{}{}{}{}{}{}{}</Types>"#,
        ct("xl/workbook.xml", "sheet.main"),
        ct("xl/worksheets/sheet1.xml", "worksheet"),
        ct("xl/worksheets/sheet2.xml", "worksheet"),
        ct("xl/styles.xml", "styles"),
        ct("xl/pivotTables/pivotTable1.xml", "pivotTable"),
        ct("xl/pivotTables/pivotTable2.xml", "pivotTable"),
        ct("xl/pivotCache/pivotCacheDefinition1.xml", "pivotCacheDefinition"),
        ct("xl/pivotCache/pivotCacheRecords1.xml", "pivotCacheRecords"),
    );
    let sheet = |v: &str| {
        format!(
            r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}"><sheetData><row r="4"><c r="A4" t="inlineStr"><is><t>x</t></is></c><c r="B4"><v>{v}</v></c></row></sheetData></worksheet>"#
        )
    };
    let (s1, s2) = (sheet("5"), sheet("6"));
    let cache = ext_cache(if by_name { EXT_CACHE_NAME } else { EXT_CACHE_RANGE });
    let (t1, t2) = (ext_table("Ext1", 1), ext_table("Ext2", 1));
    let link = if link_kind.starts_with("http") { link_kind.to_string() } else { format!("{NS_R}/{link_kind}") };
    let cache_rels = rels(&[("rId1", "pivotCacheRecords", "pivotCacheRecords1.xml"), ("rId2", &link, EXT_LINK_TARGET)]);
    let table_rels = rels(&[("rId1", "pivotCacheDefinition", "../pivotCache/pivotCacheDefinition1.xml")]);
    let wb_rels = rels(&[
        ("rId1", "worksheet", "worksheets/sheet1.xml"),
        ("rId2", "worksheet", "worksheets/sheet2.xml"),
        ("rId3", "pivotCacheDefinition", "pivotCache/pivotCacheDefinition1.xml"),
        ("rId4", "styles", "styles.xml"),
    ]);
    let s1_rels = rels(&[("rId1", "pivotTable", "../pivotTables/pivotTable1.xml")]);
    let s2_rels = rels(&[("rId1", "pivotTable", "../pivotTables/pivotTable2.xml")]);
    let mut parts: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", super::ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/styles.xml", EXT_STYLES.as_bytes()),
        ("xl/worksheets/sheet1.xml", s1.as_bytes()),
        ("xl/worksheets/sheet2.xml", s2.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", s1_rels.as_bytes()),
        ("xl/pivotTables/pivotTable1.xml", t1.as_bytes()),
        ("xl/pivotTables/_rels/pivotTable1.xml.rels", table_rels.as_bytes()),
        ("xl/pivotCache/pivotCacheDefinition1.xml", cache.as_bytes()),
        ("xl/pivotCache/_rels/pivotCacheDefinition1.xml.rels", cache_rels.as_bytes()),
        ("xl/pivotCache/pivotCacheRecords1.xml", EXT_RECORDS.as_bytes()),
    ];
    if shared {
        parts.push(("xl/worksheets/_rels/sheet2.xml.rels", s2_rels.as_bytes()));
        parts.push(("xl/pivotTables/pivotTable2.xml", t2.as_bytes()));
        parts.push(("xl/pivotTables/_rels/pivotTable2.xml.rels", table_rels.as_bytes()));
    }
    make_zip(&parts)
}

/// The written PivotTable parts of a sheet, through its relationships.
fn written_pivot_tables(u: &Unpacked, sheet: &str) -> Vec<String> {
    u.rels(&sheet_part(u, sheet)).into_iter().filter(|r| r.1.ends_with("/pivotTable")).map(|r| r.2).collect()
}

/// `<pivotCache>` entries of a written workbook: (cacheId, cache part).
fn written_pivot_caches(u: &Unpacked) -> Vec<(String, String)> {
    let wb = xml::parse(u.parts.get("xl/workbook.xml").unwrap()).unwrap();
    wb.child("pivotCaches")
        .map(|c| {
            c.kids("pivotCache").map(|e| (e.attr("cacheId").unwrap().to_string(), u.target("xl/workbook.xml", e.attr("id").unwrap()).1)).collect()
        })
        .unwrap_or_default()
}

/// The font colour of `<dxf>` number `dxf` and the code of number format `fmt` in written styles.
fn written_style(u: &Unpacked, dxf: &str, fmt: &str) -> (String, String) {
    let st = xml::parse(u.parts.get("xl/styles.xml").unwrap()).unwrap();
    let d = st.child("dxfs").unwrap().kids("dxf").nth(dxf.parse().unwrap()).unwrap();
    let color = d.child("font").and_then(|f| f.child("color")).and_then(|c| c.attr("rgb")).unwrap_or("").to_string();
    let code = st.child("numFmts").unwrap().kids("numFmt").find(|n| n.attr("numFmtId") == Some(fmt)).unwrap().attr("formatCode").unwrap().to_string();
    (color, code)
}

#[test]
fn pivot_tables_on_another_workbook_survive_a_save() {
    for by_name in [false, true] {
        let src = ext_pivot_package(by_name, false, "externalLinkPath");
        let (wb, rep) = read_xlsx(&src).unwrap();
        // Not modelled (GridCraft can't refresh it), but said so.
        assert!(wb.sheets.iter().all(|s| s.pivots.is_empty()));
        assert!(rep.warnings.iter().any(|w| w.contains("Ext1") && w.contains("another workbook")), "{:?}", rep.warnings);
        assert!(!rep.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep.warnings);
        let cache_src = ext_cache(if by_name { EXT_CACHE_NAME } else { EXT_CACHE_RANGE });
        // Twice: what the first save kept is read back and kept again.
        let first = write_xlsx(&wb).unwrap();
        let (again, _) = read_xlsx(&first).unwrap();
        for saved in [first, write_xlsx(&again).unwrap()] {
            let u = Unpacked::new(&saved);
            u.assert_valid();
            let caches = written_pivot_caches(&u);
            assert_eq!(caches.len(), 1, "{caches:?}");
            let (id, cache_part) = &caches[0];
            assert_eq!(id, "1", "the kept table refers to its cache by this id");
            assert_eq!(u.text(cache_part), cache_src);
            let cache_rels = u.rels(cache_part);
            let records = cache_rels.iter().find(|r| r.1.ends_with("/pivotCacheRecords")).unwrap();
            assert_eq!(u.text(&records.2), EXT_RECORDS);
            assert!(
                cache_rels.iter().any(|r| r.0 == "rId2" && r.1.ends_with("/externalLinkPath") && r.2 == EXT_LINK_TARGET && r.3),
                "{cache_rels:?}"
            );
            let tables = written_pivot_tables(&u, "Report");
            assert_eq!(tables.len(), 1);
            assert!(written_pivot_tables(&u, "More").is_empty());
            let t = u.text(&tables[0]);
            assert_eq!(u.rels(&tables[0]).iter().find(|r| r.1.ends_with("/pivotCacheDefinition")).unwrap().2, *cache_part);
            // Style ids follow the rewritten styles part.
            let (color, code) = written_style(&u, &attr_of(&t, "format", "dxfId"), &attr_of(&t, "dataField", "numFmtId"));
            assert_eq!((color.as_str(), code.as_str()), ("FF0000FF", "0.0%"), "{t}");
            assert!(t.contains(r#"name="Ext1" cacheId="1""#), "{t}");
            // The report cells are plain cells and stay.
            assert!(u.text(&sheet_part(&u, "Report")).contains("<v>5</v>"));
        }
    }
}

#[test]
fn pivot_tables_sharing_a_cache_on_another_workbook_keep_one_cache() {
    let (wb, _) = read_xlsx(&ext_pivot_package(false, true, "externalLinkPath")).unwrap();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    let caches = written_pivot_caches(&u);
    assert_eq!(caches.len(), 1, "{caches:?}");
    assert_eq!(u.find(ext_cache(EXT_CACHE_RANGE).as_bytes()).len(), 1, "the cache is written once");
    for sheet in ["Report", "More"] {
        let t = written_pivot_tables(&u, sheet);
        assert_eq!(t.len(), 1, "{sheet}");
        assert_eq!(u.rels(&t[0])[0].2, caches[0].1, "{sheet}");
    }

    // Deleting one sheet keeps the cache for the other; when no kept table is left, it goes.
    let mut one = wb.clone();
    one.sheets.remove(1);
    let u = Unpacked::new(&write_xlsx(&one).unwrap());
    u.assert_valid();
    assert_eq!(written_pivot_caches(&u).len(), 1);
    let mut none = wb.clone();
    none.sheets.iter_mut().for_each(|s| Arc::make_mut(s).preserved = None);
    let u = Unpacked::new(&write_xlsx(&none).unwrap());
    u.assert_valid();
    assert!(written_pivot_caches(&u).is_empty());
    assert!(u.find(ext_cache(EXT_CACHE_RANGE).as_bytes()).is_empty() && u.find(EXT_RECORDS.as_bytes()).is_empty());
    assert!(!u.text("xl/workbook.xml").contains("pivotCaches"));
}

#[test]
fn written_pivot_caches_do_not_reuse_kept_cache_ids() {
    use gridcraft_core::{CellRef, Value};
    use gridcraft_model::{Cell, PivotField, PivotTable, PivotValue};
    let (mut wb, _) = read_xlsx(&ext_pivot_package(false, false, "externalLinkPath")).unwrap();
    // A PivotTable GridCraft models, on a list on "More".
    {
        let more = wb.sheet_mut(1).unwrap();
        for (a, v) in [("D1", Value::text("K")), ("E1", Value::text("V")), ("D2", Value::text("a")), ("E2", Value::number(2.0))] {
            more.cells.set(CellRef::parse(a).unwrap(), Cell::value(v));
        }
        more.pivots.push(PivotTable {
            name: "Ours".into(),
            source: "More!$D$1:$E$2".into(),
            anchor: CellRef::parse("H3").unwrap(),
            rows: vec![PivotField { source_col: "K".into(), ..Default::default() }],
            values: vec![PivotValue { source_col: "V".into(), name: "Sum of V".into(), ..Default::default() }],
            ..Default::default()
        });
    }
    let saved = write_xlsx(&wb).unwrap();
    let u = Unpacked::new(&saved);
    u.assert_valid();
    let caches = written_pivot_caches(&u);
    assert_eq!(caches.len(), 2, "{caches:?}");
    assert_ne!(caches[0].0, caches[1].0, "{caches:?}");
    let ours = written_pivot_tables(&u, "More");
    assert_eq!(ours.len(), 1);
    let id = attr_of(&u.text(&ours[0]), "pivotTableDefinition", "cacheId");
    assert_ne!(id, "1");
    assert!(caches.iter().any(|(i, part)| *i == id && *part == u.rels(&ours[0])[0].2), "{caches:?}");
    let (back, _) = read_xlsx(&saved).unwrap();
    assert_eq!(back.sheet(1).unwrap().pivots.len(), 1);
    assert_eq!(written_pivot_tables(&Unpacked::new(&write_xlsx(&back).unwrap()), "Report").len(), 1);
}

#[test]
fn a_pivot_cache_naming_no_linked_workbook_is_not_kept() {
    // The source `r:id` resolves to something other than a link to a workbook's path.
    for kind in ["hyperlink", "http://example.com/unknown"] {
        let (wb, rep) = read_xlsx(&ext_pivot_package(false, false, kind)).unwrap();
        assert!(wb.sheets.iter().all(|s| s.pivots.is_empty()));
        assert!(rep.warnings.iter().any(|w| w.contains("another workbook") && w.contains("plain cells")), "{:?}", rep.warnings);
        let u = Unpacked::new(&write_xlsx(&wb).unwrap());
        u.assert_valid();
        assert!(written_pivot_caches(&u).is_empty() && written_pivot_tables(&u, "Report").is_empty());
    }
}

#[test]
fn a_kept_pivot_table_whose_cache_is_not_listed_is_dropped() {
    // The workbook doesn't list the cache: the table can't be written back without it.
    let src = ext_pivot_package(false, false, "externalLinkPath");
    let mut parts = Unpacked::new(&src).parts;
    let wbx = String::from_utf8(parts.remove("xl/workbook.xml").unwrap()).unwrap().replace(r#"<pivotCache cacheId="1" r:id="rId3"/>"#, "");
    parts.insert("xl/workbook.xml".into(), wbx.into_bytes());
    let list: Vec<(&str, &[u8])> = parts.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    let (wb, rep) = read_xlsx(&make_zip(&list)).unwrap();
    assert!(rep.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep.warnings);
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    assert!(written_pivot_tables(&u, "Report").is_empty());
    assert!(written_pivot_caches(&u).is_empty());
}

#[test]
fn a_kept_pivot_table_with_an_unlisted_cache_id_is_dropped_even_with_a_cache_relationship() {
    let src = ext_pivot_package(false, false, "externalLinkPath");
    let mut parts = Unpacked::new(&src).parts;
    let table = String::from_utf8(parts.remove("xl/pivotTables/pivotTable1.xml").unwrap()).unwrap().replace(r#"cacheId="1""#, r#"cacheId="99""#);
    parts.insert("xl/pivotTables/pivotTable1.xml".into(), table.into_bytes());
    let list: Vec<(&str, &[u8])> = parts.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    let (wb, _) = read_xlsx(&make_zip(&list)).unwrap();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    assert!(written_pivot_tables(&u, "Report").is_empty());
}

// ---------------------------------------------------------------- PivotTables on a data connection or the Data Model

/// Bytes standing in for the Data Model (Excel's `xl/model/item.data`).
const MODEL_DATA: &[u8] = b"\x00\x01model bytes, not really a model\xFE\xFF";
/// A larger stand-in, for running out of room to keep it.
static BIG_MODEL: [u8; 64 * 1024] = [7; 64 * 1024];
const CT_MODEL: &str = "application/vnd.openxmlformats-officedocument.model+data";
/// The model connection (id 1, as Excel writes it), a plain OLE DB connection (id 2) and a
/// worksheet connection loading a range into the model (id 3).
const MODEL_CONNECTIONS: &str = r#"<?xml version="1.0"?><connections xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><connection id="1" keepAlive="1" name="ThisWorkbookDataModel" description="Data Model" type="5" refreshedVersion="8" minRefreshableVersion="5"><dbPr connection="Data Model Connection" command="Model" commandType="1"/><olapPr sendLocale="1" rowDrillCount="1000"/><extLst><ext uri="{DE250136-89BD-433C-8126-D09CA5730AF9}" xmlns:x15="http://schemas.microsoft.com/office/spreadsheetml/2010/11/main"><x15:connection id="" model="1"/></ext></extLst></connection><connection id="2" name="Source" type="5" refreshedVersion="8"><dbPr connection="Provider=Example;Data Source=source.xlsx" command="Data$" commandType="3"/></connection><connection id="3" name="WorksheetConnection_T" type="102" refreshedVersion="8" minRefreshableVersion="5"><extLst><ext uri="{DE250136-89BD-433C-8126-D09CA5730AF9}" xmlns:x15="http://schemas.microsoft.com/office/spreadsheetml/2010/11/main"><x15:connection id="T"><x15:rangePr sourceName="_xlcn.WorksheetConnection_T"/></x15:connection></ext></extLst></connection></connections>"#;
const CONN_RECORDS: &str = r#"<?xml version="1.0"?><pivotCacheRecords xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="1"><r><x v="0"/><n v="6"/></r></pivotCacheRecords>"#;

/// An OLAP cache on the Data Model (no records: `saveData="0"`), on connection `id`.
fn model_cache(id: u32) -> String {
    format!(
        r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="{NS_MAIN}" xmlns:r="{NS_R}" saveData="0" createdVersion="6" refreshedVersion="8" minRefreshableVersion="3" recordCount="0"><cacheSource type="external" connectionId="{id}"/><cacheFields count="2"><cacheField name="[T].[K].[K]" caption="K" numFmtId="0" level="1"><sharedItems count="1"><s v="x"/></sharedItems></cacheField><cacheField name="[Measures].[Sum of V]" caption="Sum of V" numFmtId="0" hierarchy="1" level="32767"/></cacheFields><cacheHierarchies count="2"><cacheHierarchy uniqueName="[T].[K]" caption="K" attribute="1" defaultMemberUniqueName="[T].[K].[All]" allUniqueName="[T].[K].[All]" dimensionUniqueName="[T]" displayFolder="" count="2" memberValueDatatype="130" unbalanced="0"><fieldsUsage count="2"><fieldUsage x="-1"/><fieldUsage x="0"/></fieldsUsage></cacheHierarchy><cacheHierarchy uniqueName="[Measures].[Sum of V]" caption="Sum of V" measure="1" displayFolder="" measureGroup="T" count="0" oneField="1" hidden="1"><fieldsUsage count="1"><fieldUsage x="1"/></fieldsUsage></cacheHierarchy></cacheHierarchies><kpis count="0"/><dimensions count="2"><dimension measure="1" name="Measures" uniqueName="[Measures]" caption="Measures"/><dimension name="T" uniqueName="[T]" caption="T"/></dimensions><measureGroups count="1"><measureGroup name="T" caption="T"/></measureGroups><maps count="1"><map measureGroup="0" dimension="1"/></maps></pivotCacheDefinition>"#
    )
}

/// A relational cache on connection `id`, with records.
fn conn_cache(id: u32) -> String {
    format!(
        r#"<?xml version="1.0"?><pivotCacheDefinition xmlns="{NS_MAIN}" xmlns:r="{NS_R}" r:id="rId1" refreshedVersion="8" recordCount="1"><cacheSource type="external" connectionId="{id}"/><cacheFields count="2"><cacheField name="K" numFmtId="0"><sharedItems count="1"><s v="x"/></sharedItems></cacheField><cacheField name="V" numFmtId="0"><sharedItems containsNumber="1"/></cacheField></cacheFields></pivotCacheDefinition>"#
    )
}

/// What a data-connection test package holds.
#[derive(Clone, Copy)]
struct ConnPkg {
    /// The Data Model part and its workbook relationship.
    model_part: bool,
    /// The larger model stand-in.
    big_model: bool,
    /// `xl/connections.xml` and its workbook relationship.
    connections: bool,
    /// The connections part has a relationship to content GridCraft rewrites (so it can't be kept).
    connections_blocked: bool,
    /// The connection the Data Model cache names.
    model_connection: u32,
    /// The PivotTables have relationships to their caches (otherwise they name them by `cacheId`).
    table_rels: bool,
    /// The Data Model part is `xl/model/custom.data` instead of `xl/model/item.data`.
    custom_model: bool,
}

const CONN_PKG: ConnPkg = ConnPkg {
    model_part: true,
    big_model: false,
    connections: true,
    connections_blocked: false,
    model_connection: 1,
    table_rels: true,
    custom_model: false,
};

/// Sheet "Report" with a PivotTable on the Data Model (cache 3) and sheet "More" with one on the
/// plain connection (cache 4, with records), plus the hidden name a worksheet connection uses.
fn conn_pivot_package(o: ConnPkg) -> Vec<u8> {
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Report" sheetId="1" r:id="rId1"/><sheet name="More" sheetId="2" r:id="rId2"/></sheets><definedNames><definedName name="_xlcn.WorksheetConnection_T" hidden="1">More!$D$1:$E$2</definedName></definedNames><pivotCaches><pivotCache cacheId="3" r:id="rId3"/><pivotCache cacheId="4" r:id="rId7"/></pivotCaches></workbook>"#
    );
    let ct = |part: &str, ty: &str| format!(r#"<Override PartName="/{part}" ContentType="{CT_PREFIX}.spreadsheetml.{ty}+xml"/>"#);
    let content_types = format!(
        r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="data" ContentType="{CT_MODEL}"/>{}{}{}{}{}{}{}{}{}{}</Types>"#,
        ct("xl/workbook.xml", "sheet.main"),
        ct("xl/worksheets/sheet1.xml", "worksheet"),
        ct("xl/worksheets/sheet2.xml", "worksheet"),
        ct("xl/styles.xml", "styles"),
        ct("xl/connections.xml", "connections"),
        ct("xl/pivotTables/pivotTable1.xml", "pivotTable"),
        ct("xl/pivotTables/pivotTable2.xml", "pivotTable"),
        ct("xl/pivotCache/pivotCacheDefinition1.xml", "pivotCacheDefinition"),
        ct("xl/pivotCache/pivotCacheDefinition2.xml", "pivotCacheDefinition"),
        ct("xl/pivotCache/pivotCacheRecords2.xml", "pivotCacheRecords"),
    );
    let sheet = |v: &str| {
        format!(
            r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}"><sheetData><row r="4"><c r="A4" t="inlineStr"><is><t>x</t></is></c><c r="B4"><v>{v}</v></c></row></sheetData></worksheet>"#
        )
    };
    let (s1, s2) = (sheet("5"), sheet("6"));
    let (c1, c2) = (model_cache(o.model_connection), conn_cache(2));
    let (t1, t2) = (ext_table("OnModel", 3), ext_table("OnConnection", 4));
    let mut wb_rels = vec![
        ("rId1", "worksheet", "worksheets/sheet1.xml"),
        ("rId2", "worksheet", "worksheets/sheet2.xml"),
        ("rId3", "pivotCacheDefinition", "pivotCache/pivotCacheDefinition1.xml"),
        ("rId4", "styles", "styles.xml"),
        ("rId7", "pivotCacheDefinition", "pivotCache/pivotCacheDefinition2.xml"),
    ];
    if o.connections {
        wb_rels.push(("rId5", "connections", "connections.xml"));
    }
    if o.model_part {
        let target = if o.custom_model { "model/custom.data" } else { "model/item.data" };
        wb_rels.push(("rId6", "powerPivotData", target));
    }
    let wb_rels = rels(&wb_rels);
    let t1_rels = rels(&[("rId1", "pivotCacheDefinition", "../pivotCache/pivotCacheDefinition1.xml")]);
    let t2_rels = rels(&[("rId1", "pivotCacheDefinition", "../pivotCache/pivotCacheDefinition2.xml")]);
    let c2_rels = rels(&[("rId1", "pivotCacheRecords", "pivotCacheRecords2.xml")]);
    let s1_rels = rels(&[("rId1", "pivotTable", "../pivotTables/pivotTable1.xml")]);
    let s2_rels = rels(&[("rId1", "pivotTable", "../pivotTables/pivotTable2.xml")]);
    let conn_rels = rels(&[("rId1", "worksheet", "worksheets/sheet1.xml")]);
    let mut parts: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", super::ROOT_RELS.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/styles.xml", EXT_STYLES.as_bytes()),
        ("xl/worksheets/sheet1.xml", s1.as_bytes()),
        ("xl/worksheets/sheet2.xml", s2.as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", s1_rels.as_bytes()),
        ("xl/worksheets/_rels/sheet2.xml.rels", s2_rels.as_bytes()),
        ("xl/pivotTables/pivotTable1.xml", t1.as_bytes()),
        ("xl/pivotTables/_rels/pivotTable1.xml.rels", t1_rels.as_bytes()),
        ("xl/pivotTables/pivotTable2.xml", t2.as_bytes()),
        ("xl/pivotTables/_rels/pivotTable2.xml.rels", t2_rels.as_bytes()),
        ("xl/pivotCache/pivotCacheDefinition1.xml", c1.as_bytes()),
        ("xl/pivotCache/pivotCacheDefinition2.xml", c2.as_bytes()),
        ("xl/pivotCache/_rels/pivotCacheDefinition2.xml.rels", c2_rels.as_bytes()),
        ("xl/pivotCache/pivotCacheRecords2.xml", CONN_RECORDS.as_bytes()),
    ];
    if !o.table_rels {
        parts.retain(|(name, _)| !name.starts_with("xl/pivotTables/_rels/"));
    }
    if o.connections {
        parts.push(("xl/connections.xml", MODEL_CONNECTIONS.as_bytes()));
    }
    if o.connections_blocked {
        parts.push(("xl/_rels/connections.xml.rels", conn_rels.as_bytes()));
    }
    if o.model_part {
        let name = if o.custom_model { "xl/model/custom.data" } else { "xl/model/item.data" };
        parts.push((name, if o.big_model { &BIG_MODEL[..] } else { MODEL_DATA }));
    }
    make_zip(&parts)
}

/// The content type a written package gives a part.
fn content_type_of(u: &Unpacked, part: &str) -> String {
    let types = xml::parse(u.parts.get("[Content_Types].xml").unwrap()).unwrap();
    if let Some(o) = types.kids("Override").find(|o| normalize(o.attr("PartName").unwrap()) == normalize(part)) {
        return o.attr("ContentType").unwrap().to_string();
    }
    let ext = part.rsplit('.').next().unwrap().to_ascii_lowercase();
    types.kids("Default").find(|d| d.attr("Extension").unwrap().eq_ignore_ascii_case(&ext)).unwrap().attr("ContentType").unwrap().to_string()
}

/// Bytes kept by a read workbook.
fn kept_bytes(wb: &gridcraft_model::Workbook) -> usize {
    wb.preserved.as_ref().map_or(0, |p| p.byte_len()) + wb.sheets.iter().filter_map(|s| s.preserved.as_ref()).map(|p| p.byte_len()).sum::<usize>()
}

#[test]
fn pivot_tables_on_the_data_model_and_a_connection_survive_a_save() {
    let (wb, rep) = read_xlsx(&conn_pivot_package(CONN_PKG)).unwrap();
    assert!(wb.sheets.iter().all(|s| s.pivots.is_empty()), "not modelled: GridCraft can't refresh them");
    assert!(rep.warnings.iter().any(|w| w.contains("OnModel") && w.contains("Data Model")), "{:?}", rep.warnings);
    assert!(rep.warnings.iter().any(|w| w.contains("OnConnection") && w.contains("a data connection")), "{:?}", rep.warnings);
    assert!(rep.warnings.iter().any(|w| w.contains("Data Model is kept")), "{:?}", rep.warnings);
    assert!(!rep.warnings.iter().any(|w| w.contains("dropped") || w.contains("plain cells")), "{:?}", rep.warnings);
    // Twice: what the first save kept is read back and kept again.
    let first = write_xlsx(&wb).unwrap();
    let (again, rep2) = read_xlsx(&first).unwrap();
    assert!(!rep2.warnings.iter().any(|w| w.contains("dropped") || w.contains("plain cells")), "{:?}", rep2.warnings);
    for saved in [first, write_xlsx(&again).unwrap()] {
        let u = Unpacked::new(&saved);
        u.assert_valid();
        // The Data Model: same bytes, name and content type, related from the workbook.
        assert_eq!(u.parts.get("xl/model/item.data").map(Vec::as_slice), Some(MODEL_DATA));
        assert_eq!(content_type_of(&u, "xl/model/item.data"), CT_MODEL);
        let wb_rels = u.rels("xl/workbook.xml");
        assert!(wb_rels.iter().any(|r| r.1.ends_with("/powerPivotData") && r.2 == "xl/model/item.data"), "{wb_rels:?}");
        // The connections the caches name by id, and the hidden name a worksheet connection uses.
        let conn = wb_rels.iter().find(|r| r.1.ends_with("/connections")).unwrap();
        assert_eq!(u.text(&conn.2), MODEL_CONNECTIONS);
        assert!(u.text("xl/workbook.xml").contains("_xlcn.WorksheetConnection_T"));
        let caches = written_pivot_caches(&u);
        assert_eq!(caches.len(), 2, "{caches:?}");
        let cache = |id: &str| caches.iter().find(|c| c.0 == id).unwrap_or_else(|| panic!("{caches:?}")).1.clone();
        assert_eq!(u.text(&cache("3")), model_cache(1));
        assert!(u.rels(&cache("3")).is_empty());
        assert_eq!(u.text(&cache("4")), conn_cache(2));
        let records = u.rels(&cache("4")).into_iter().find(|r| r.1.ends_with("/pivotCacheRecords")).unwrap();
        assert_eq!(u.text(&records.2), CONN_RECORDS);
        for (sheet, name, id) in [("Report", "OnModel", "3"), ("More", "OnConnection", "4")] {
            let t = written_pivot_tables(&u, sheet);
            assert_eq!(t.len(), 1, "{sheet}");
            assert_eq!(u.rels(&t[0])[0].2, cache(id), "{sheet}");
            let x = u.text(&t[0]);
            assert!(x.contains(&format!(r#"name="{name}" cacheId="{id}""#)), "{x}");
            let (color, code) = written_style(&u, &attr_of(&x, "format", "dxfId"), &attr_of(&x, "dataField", "numFmtId"));
            assert_eq!((color.as_str(), code.as_str()), ("FF0000FF", "0.0%"), "{x}");
        }
    }
}

#[test]
fn the_data_model_is_kept_without_pivot_tables() {
    let (mut wb, _) = read_xlsx(&conn_pivot_package(CONN_PKG)).unwrap();
    wb.sheets.iter_mut().for_each(|s| Arc::make_mut(s).preserved = None);
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    assert_eq!(u.parts.get("xl/model/item.data").map(Vec::as_slice), Some(MODEL_DATA));
    // No kept table uses the caches any more: they go.
    assert!(written_pivot_caches(&u).is_empty());
    assert!(u.find(model_cache(1).as_bytes()).is_empty() && u.find(CONN_RECORDS.as_bytes()).is_empty());
}

#[test]
fn data_model_pivot_tables_without_their_model_keep_their_report_cells() {
    // No model part in the package at all: nothing was lost, so the PivotTable and its cache are
    // kept (Excel shows the report cells; the pivot can't refresh). A model the keep budget refused
    // is different: it is recorded as dropped, so saving refuses rather than write the workbook
    // without its data model.
    let src = conn_pivot_package(ConnPkg { model_part: false, ..CONN_PKG });
    let (wb, rep) = read_xlsx(&src).unwrap();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    assert!(!u.parts.contains_key("xl/model/item.data"));
    assert_eq!(written_pivot_tables(&u, "Report").len(), 1, "{:?}", rep.warnings);
    assert!(u.text(&sheet_part(&u, "Report")).contains("<v>5</v>"), "the report cells stay");
    let caches = written_pivot_caches(&u);
    assert_eq!(caches.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["3", "4"], "{caches:?}");
    assert!(u.text(&caches[0].1).contains("connectionId=\"1\""), "{caches:?}");
    assert_eq!(written_pivot_tables(&u, "More").len(), 1);

    // Room for everything but the model: the Data Model cache goes with it and the save refuses.
    let src = conn_pivot_package(ConnPkg { model_part: true, big_model: true, ..CONN_PKG });
    let all = kept_bytes(&read_xlsx(&src).unwrap().0);
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(all - BIG_MODEL.len()));
    let read = read_xlsx(&src);
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(crate::passthrough::MAX_KEPT_TOTAL));
    let (wb, rep) = read.unwrap();
    assert!(
        rep.warnings.iter().any(|w| w.contains("1 PivotTable cache(s) on the workbook's Data Model were dropped") && w.contains("plain cells")),
        "{:?}",
        rep.warnings
    );
    let err = write_xlsx(&wb).expect_err("a model the budget dropped must refuse the save");
    assert!(matches!(&err, crate::IoError::DroppedPart { part, .. } if part == "xl/model/item.data"), "{err:?}");
}

#[test]
fn a_dropped_model_under_another_name_takes_its_cache_with_it() {
    // The keep budget refuses `xl/model/custom.data`. The cache guard looked for
    // `xl/model/item.data` only, so the model cache stayed and the reader exposed a pivot whose
    // model is gone: the recorded drop must decide, whatever the part is called.
    let src = conn_pivot_package(ConnPkg { custom_model: true, big_model: true, ..CONN_PKG });
    let all = kept_bytes(&read_xlsx(&src).unwrap().0);
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(all - BIG_MODEL.len()));
    let read = read_xlsx(&src);
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(crate::passthrough::MAX_KEPT_TOTAL));
    let (wb, rep) = read.unwrap();
    assert!(
        rep.warnings.iter().any(|w| w.contains("1 PivotTable cache(s) on the workbook's Data Model were dropped") && w.contains("plain cells")),
        "{:?}",
        rep.warnings
    );
    let (kept, kept_rep) = crate::read_kept_model_pivots(&wb).unwrap();
    assert!(!kept.iter().any(|p| p.spec.name == "OnModel"), "the pivot of a dropped model is not exposed: {:?}", kept_rep.warnings);
    assert!(kept.iter().any(|p| p.spec.name == "OnConnection"), "{:?}", kept_rep.warnings);
    let err = write_xlsx(&wb).expect_err("a model the budget dropped must refuse the save");
    assert!(matches!(&err, crate::IoError::DroppedPart { part, .. } if part == "xl/model/custom.data"), "{err:?}");
}

#[test]
fn pivot_tables_naming_their_cache_by_id_go_with_a_dropped_cache() {
    // No connections part: both caches are dropped, and the tables that name them only by
    // `cacheId` must not stay behind with an id the workbook no longer lists.
    let (wb, _) = read_xlsx(&conn_pivot_package(ConnPkg { connections: false, table_rels: false, ..CONN_PKG })).unwrap();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    for sheet in ["Report", "More"] {
        assert!(written_pivot_tables(&u, sheet).is_empty(), "{sheet}");
    }
    assert!(written_pivot_caches(&u).is_empty());
}

#[test]
fn pivot_tables_naming_their_cache_by_id_keep_it() {
    let (wb, _) = read_xlsx(&conn_pivot_package(ConnPkg { table_rels: false, ..CONN_PKG })).unwrap();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    for sheet in ["Report", "More"] {
        assert_eq!(written_pivot_tables(&u, sheet).len(), 1, "{sheet}");
    }
    let caches = written_pivot_caches(&u);
    assert_eq!(caches.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["3", "4"], "{caches:?}");
}

#[test]
fn connection_pivot_tables_need_their_connections() {
    // No connections part: the caches name connections that aren't there.
    let (none, rep) = read_xlsx(&conn_pivot_package(ConnPkg { connections: false, ..CONN_PKG })).unwrap();
    assert!(rep.warnings.iter().any(|w| w.contains("data connection is not in the workbook")), "{:?}", rep.warnings);
    // A cache naming a connection id the part doesn't have; the other cache is unaffected.
    let (missing, rep) = read_xlsx(&conn_pivot_package(ConnPkg { model_connection: 9, ..CONN_PKG })).unwrap();
    assert!(rep.warnings.iter().any(|w| w.contains("data connection is not in the workbook")), "{:?}", rep.warnings);
    // A connections part that can't be kept: every connection cache goes with it, but the model
    // part itself is still kept byte for byte, so its warning must not claim it was dropped.
    let (blocked, rep) = read_xlsx(&conn_pivot_package(ConnPkg { connections_blocked: true, ..CONN_PKG })).unwrap();
    assert!(rep.warnings.iter().any(|w| w.contains("Data Model is kept")), "{:?}", rep.warnings);
    assert!(!rep.warnings.iter().any(|w| w.contains("Data Model was dropped")), "{:?}", rep.warnings);
    assert!(rep.warnings.iter().any(|w| w.contains("2 PivotTable cache(s)") && w.contains("connections were not kept")), "{:?}", rep.warnings);
    for (wb, all_gone) in [(none, true), (blocked, true), (missing, false)] {
        let u = Unpacked::new(&write_xlsx(&wb).unwrap());
        u.assert_valid();
        assert!(written_pivot_tables(&u, "Report").is_empty());
        assert!(u.text(&sheet_part(&u, "Report")).contains("<v>5</v>"));
        if all_gone {
            assert!(written_pivot_tables(&u, "More").is_empty());
            assert!(written_pivot_caches(&u).is_empty());
            // The model part itself is kept nevertheless: it is carried through as it is, so a save
            // never loses it, even when the connections its caches name are gone.
            assert!(u.parts.contains_key("xl/model/item.data"));
        } else {
            assert_eq!(written_pivot_tables(&u, "More").len(), 1);
        }
    }
}
#[test]
fn modelled_form_controls_join_kept_ones_in_one_controls_element() {
    use gridcraft_model::{Anchor, ControlKind, FormControl};
    let (mut wb, _) = read_xlsx(&rich_package()).unwrap();
    assert!(wb.sheet(0).unwrap().controls.is_empty(), "a check box stays with pass-through");
    let anchor = Anchor { cell: gridcraft_core::CellRef::new(8, 1), width: 120.0, height: 20.0, ..Default::default() };
    let slider = FormControl { id: 900, kind: ControlKind::Slider, anchor, link: Some("$B$9".into()), value: 40, ..Default::default() };
    if let Some(sh) = wb.sheet_mut(0) {
        sh.controls.push(slider);
    }
    let out = write_xlsx(&wb).unwrap();
    let u = Unpacked::new(&out);
    u.assert_valid();
    let sheet = sheet_part(&u, "Data");
    let sx = u.text(&sheet);
    assert_eq!(sx.matches("<controls").count(), 1, "{sx}");
    // The kept check box and the slider, each with its own properties part.
    let ids: Vec<&str> = sx.split("<control shapeId=\"").skip(1).filter_map(|r| r.split('"').next()).collect();
    assert!(ids.contains(&"1026"), "{ids:?}");
    let ours = ids.iter().find(|i| **i != "1026").copied().unwrap_or_default();
    assert_eq!(u.find(CTRL_PROP.as_bytes()).len(), 1, "the kept properties part is written once");
    // One VML drawing holds the kept shapes, the note and the slider, in fresh blocks.
    let vml = u.text(&u.target(&sheet, &attr_of(&sx, "legacyDrawing", "r:id")).1);
    assert!(vml.contains("_x0000_s1025") && vml.contains("_x0000_s1026"), "{vml}");
    assert!(vml.contains(&format!("id=\"_x0000_s{ours}\"")) && vml.contains("ObjectType=\"Scroll\""), "{vml}");
    assert!(vml.contains("id=\"_x0000_t201\""), "the form control shape type is defined");
    assert_eq!(ours, "2050", "the note is 2049, the slider follows it");

    // Read back: the slider is modelled again and the check box is kept, once.
    let (wb2, rep) = read_xlsx(&out).unwrap();
    assert!(!rep.warnings.iter().any(|w| w.contains("dropped")), "{:?}", rep.warnings);
    let data = wb2.sheet(0).unwrap();
    assert_eq!(data.controls.len(), 1);
    assert_eq!((data.controls[0].kind, data.controls[0].value, data.controls[0].link.as_deref()), (ControlKind::Slider, 40, Some("$B$9")));
    let kept = data.preserved.as_deref().unwrap();
    let controls = kept.elements.iter().find(|e| e.slot == "controls").map(|e| e.xml.clone()).unwrap_or_default();
    assert!(controls.contains("Check Box 1") && !controls.contains(&format!("shapeId=\"{ours}\"")), "{controls}");
    let kept_vml = String::from_utf8_lossy(&kept.vml.as_ref().unwrap().data).into_owned();
    assert!(!kept_vml.contains("ObjectType=\"Scroll\""), "the modelled slider's shape is not kept");
    // A second save writes the same controls again, without duplicates.
    let again = Unpacked::new(&write_xlsx(&wb2).unwrap());
    let sx2 = again.text(&sheet_part(&again, "Data"));
    assert_eq!(sx2.matches("<control shapeId=").count(), sx.matches("<control shapeId=").count(), "{sx2}");
    again.assert_valid();
}

#[test]
fn a_sheet_of_modelled_controls_keeps_nothing_for_them() {
    use gridcraft_model::{ControlKind, FormControl};
    let mut wb = gridcraft_model::Workbook::default();
    if let Some(sh) = wb.sheet_mut(0) {
        sh.controls.push(FormControl { id: 1, kind: ControlKind::Button, text: "Go".into(), ..Default::default() });
        sh.controls.push(FormControl { id: 2, kind: ControlKind::Spin, ..Default::default() });
    }
    let (back, rep) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert!(rep.warnings.is_empty(), "{:?}", rep.warnings);
    let sh = back.sheet(0).unwrap();
    assert_eq!(sh.controls.len(), 2);
    assert!(sh.preserved.is_none(), "{:?}", sh.preserved);
}

// ------------------------------------------------------------------ embedded charts (#1668)

const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const CHART_STYLE: &str = r#"<?xml version="1.0"?><cs:chartStyle xmlns:cs="http://schemas.microsoft.com/office/drawing/2012/chartStyle" id="201"><!-- kept style --></cs:chartStyle>"#;
const CHART_COLORS: &str = r#"<?xml version="1.0"?><cs:colorStyle xmlns:cs="http://schemas.microsoft.com/office/drawing/2012/chartStyle" meth="cycle" id="10"><!-- kept colours --></cs:colorStyle>"#;
const CHART_SHAPES: &str =
    r#"<?xml version="1.0"?><c:userShapes xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><!-- kept text box --></c:userShapes>"#;
/// The chart's relationships to its style, colour and user-shape parts.
const CHART_RELS: &[(&str, &str, &str)] = &[
    ("rId1", crate::chartex::REL_STYLE, "style1.xml"),
    ("rId2", crate::chartex::REL_COLORS, "colors1.xml"),
    ("rId3", "chartUserShapes", "../drawings/drawing2.xml"),
];

/// A column chart with what GridCraft's chart model doesn't hold: a title taken from a cell on
/// another sheet, a title and a chart-wide font size, a series line dash, one point's colour, gap
/// width and overlap, axis bounds and an axis number format.
fn formatted_chart_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<c:chartSpace xmlns:c="{NS_C}" xmlns:a="{NS_A}" xmlns:r="{NS_R}"><c:roundedCorners val="0"/><c:chart><c:title><c:tx><c:strRef><c:f>Notes!$A$1</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>Quarterly</c:v></c:pt></c:strCache></c:strRef></c:tx><c:overlay val="0"/><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="1800" b="1"/></a:pPr><a:endParaRPr lang="en-US"/></a:p></c:txPr></c:title><c:autoTitleDeleted val="0"/><c:plotArea><c:layout/><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/><c:ser><c:idx val="0"/><c:order val="0"/><c:tx><c:strRef><c:f>Data!$B$1</c:f></c:strRef></c:tx><c:spPr><a:solidFill><a:srgbClr val="4472C4"/></a:solidFill><a:ln w="19050"><a:solidFill><a:srgbClr val="203864"/></a:solidFill><a:prstDash val="dash"/></a:ln></c:spPr><c:invertIfNegative val="0"/><c:dPt><c:idx val="1"/><c:invertIfNegative val="0"/><c:bubble3D val="0"/><c:spPr><a:solidFill><a:srgbClr val="C00000"/></a:solidFill></c:spPr></c:dPt><c:cat><c:strRef><c:f>Data!$A$2:$A$4</c:f></c:strRef></c:cat><c:val><c:numRef><c:f>Data!$B$2:$B$4</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="3"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt><c:pt idx="2"><c:v>30</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser><c:gapWidth val="40"/><c:overlap val="-20"/><c:axId val="111"/><c:axId val="222"/></c:barChart><c:catAx><c:axId val="111"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="222"/></c:catAx><c:valAx><c:axId val="222"/><c:scaling><c:orientation val="minMax"/><c:max val="50"/><c:min val="0"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:majorGridlines/><c:numFmt formatCode="0.0" sourceLinked="0"/><c:crossAx val="111"/></c:valAx></c:plotArea><c:legend><c:legendPos val="r"/><c:overlay val="0"/></c:legend><c:plotVisOnly val="1"/></c:chart><c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz="1400"/></a:pPr><a:endParaRPr lang="en-US"/></a:p></c:txPr><c:userShapes r:id="rId3"/></c:chartSpace>"#
    )
}

/// Original generated chart fixture, also as a PivotChart whose cached values match its cells.
fn chart_preservation_cases() -> [String; 2] {
    let chart = formatted_chart_xml();
    let pivot =
        chart.replacen("<c:chart>", r#"<c:pivotSource><c:name>[Book.xlsx]Data!PivotTable1</c:name><c:fmtId val="0"/></c:pivotSource><c:chart>"#, 1);
    [chart, pivot]
}

/// Sheets "Data" (with the chart in its drawing) and "Notes" (the cell the chart's title shows).
/// `chart_rels` are the chart part's relationships.
fn embedded_chart_package(chart: &str, chart_rels: &[(&str, &str, &str)]) -> Vec<u8> {
    let workbook = format!(
        r#"<?xml version="1.0"?><workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/><sheet name="Notes" sheetId="2" r:id="rId2"/></sheets></workbook>"#
    );
    let content_types = format!(
        r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="{CT_PREFIX}.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="{CT_PREFIX}.spreadsheetml.worksheet+xml"/><Override PartName="/xl/worksheets/sheet2.xml" ContentType="{CT_PREFIX}.spreadsheetml.worksheet+xml"/><Override PartName="/xl/drawings/drawing1.xml" ContentType="{CT_PREFIX}.drawing+xml"/><Override PartName="/xl/drawings/drawing2.xml" ContentType="{CT_PREFIX}.drawingml.chartshapes+xml"/><Override PartName="/xl/charts/chart1.xml" ContentType="{CT_PREFIX}.drawingml.chart+xml"/><Override PartName="/xl/charts/style1.xml" ContentType="{}"/><Override PartName="/xl/charts/colors1.xml" ContentType="{}"/></Types>"#,
        crate::chartex::CT_STYLE,
        crate::chartex::CT_COLORS
    );
    let data = format!(
        r#"<?xml version="1.0"?><worksheet xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheetData><row r="1"><c r="B1" t="inlineStr"><is><t>Sales</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Q1</t></is></c><c r="B2"><v>10</v></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>Q2</t></is></c><c r="B3"><v>20</v></c></row><row r="4"><c r="A4" t="inlineStr"><is><t>Q3</t></is></c><c r="B4"><v>30</v></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#
    );
    let drawing = format!(
        r#"<?xml version="1.0"?><xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="{NS_A}" xmlns:r="{NS_R}" xmlns:c="{NS_C}"><xdr:twoCellAnchor><xdr:from><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>9</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>15</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Chart 1"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="{NS_C}"><c:chart r:id="rId1"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#
    );
    make_zip(&[
        ("[Content_Types].xml", content_types.as_bytes()),
        ("_rels/.rels", rels(&[("rId1", "officeDocument", "xl/workbook.xml")]).as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[("rId1", "worksheet", "worksheets/sheet1.xml"), ("rId2", "worksheet", "worksheets/sheet2.xml")]).as_bytes(),
        ),
        ("xl/worksheets/sheet1.xml", data.as_bytes()),
        ("xl/worksheets/sheet2.xml", worksheet_xml("Quarterly").as_bytes()),
        ("xl/worksheets/_rels/sheet1.xml.rels", rels(&[("rId1", "drawing", "../drawings/drawing1.xml")]).as_bytes()),
        ("xl/drawings/drawing1.xml", drawing.as_bytes()),
        ("xl/drawings/_rels/drawing1.xml.rels", rels(&[("rId1", "chart", "../charts/chart1.xml")]).as_bytes()),
        ("xl/charts/chart1.xml", chart.as_bytes()),
        ("xl/charts/_rels/chart1.xml.rels", rels(chart_rels).as_bytes()),
        ("xl/charts/style1.xml", CHART_STYLE.as_bytes()),
        ("xl/charts/colors1.xml", CHART_COLORS.as_bytes()),
        ("xl/drawings/drawing2.xml", CHART_SHAPES.as_bytes()),
    ])
}

/// The chart part the first written sheet shows, found through the sheet's drawing.
fn written_chart(u: &Unpacked) -> String {
    let (_, sheet) = u.target("xl/workbook.xml", &attr_of(&u.text("xl/workbook.xml"), "sheet", "r:id"));
    let drawing = u.rels(&sheet).into_iter().find(|r| r.1.ends_with("/drawing")).unwrap().2;
    let charts: Vec<String> = u.rels(&drawing).into_iter().filter(|r| r.1.ends_with("/chart")).map(|r| r.2).collect();
    assert_eq!(charts.len(), 1, "{charts:?}");
    charts.into_iter().next().unwrap()
}

/// Two charts are the same apart from their id and position.
fn same_chart(a: &gridcraft_model::Chart, b: &gridcraft_model::Chart) -> bool {
    gridcraft_model::Chart { id: b.id, anchor: b.anchor, ..a.clone() } == *b
}

#[test]
fn an_unedited_embedded_chart_keeps_its_xml_and_parts_on_save() {
    for chart in chart_preservation_cases() {
        let (wb, rep) = read_xlsx(&embedded_chart_package(&chart, CHART_RELS)).unwrap();
        assert!(!rep.warnings.iter().any(|w| w.contains("chart") || w.contains("dropped")), "{:?}", rep.warnings);
        assert_eq!(wb.sheet(0).unwrap().charts.len(), 1);
        let ch = &wb.sheet(0).unwrap().charts[0];
        assert_eq!(ch.pivot.is_some(), chart.contains("<c:pivotSource>"));
        assert_eq!(ch.series[0].values, "Data!$B$2:$B$4", "matching caches leave the series live");
        let values = [10.0, 20.0, 30.0].map(gridcraft_core::Value::Number).to_vec();
        assert_eq!(crate::chart::ref_values(&wb, 0, &ch.series[0].values), Some(values));

        let out = write_xlsx(&wb).unwrap();
        let u = Unpacked::new(&out);
        u.assert_valid();
        // The chart part, byte for byte, and its style, colour and user-shape parts behind the same
        // relationship ids.
        let part = written_chart(&u);
        assert_eq!(u.text(&part), chart);
        let crels = u.rels(&part);
        for (id, body) in [("rId1", CHART_STYLE), ("rId2", CHART_COLORS), ("rId3", CHART_SHAPES)] {
            let r = crels.iter().find(|r| r.0 == id).unwrap_or_else(|| panic!("no {id} in {crels:?}"));
            assert_eq!(u.text(&r.2), body, "{id}");
        }
        // Reading the output gives the same chart, and a second save keeps it again.
        let (wb2, rep2) = read_xlsx(&out).unwrap();
        assert!(!rep2.warnings.iter().any(|w| w.contains("chart") || w.contains("dropped")), "{:?}", rep2.warnings);
        assert!(same_chart(&wb2.sheet(0).unwrap().charts[0], &wb.sheet(0).unwrap().charts[0]));
        let again = Unpacked::new(&write_xlsx(&wb2).unwrap());
        again.assert_valid();
        assert_eq!(again.text(&written_chart(&again)), chart);
    }
}

#[test]
fn a_moved_and_resized_kept_chart_keeps_its_xml() {
    for chart in chart_preservation_cases() {
        let (mut wb, _) = read_xlsx(&embedded_chart_package(&chart, CHART_RELS)).unwrap();
        let ch = &wb.sheet(0).unwrap().charts[0];
        assert_eq!(ch.pivot.is_some(), chart.contains("<c:pivotSource>"));
        assert_eq!(ch.series[0].values, "Data!$B$2:$B$4", "matching caches leave the series live");
        let values = [10.0, 20.0, 30.0].map(gridcraft_core::Value::Number).to_vec();
        assert_eq!(crate::chart::ref_values(&wb, 0, &ch.series[0].values), Some(values));
        let ch = &mut wb.sheet_mut(0).unwrap().charts[0];
        ch.anchor.cell = gridcraft_core::CellRef::new(20, 6);
        ch.anchor.width += 120.0;
        ch.anchor.height /= 2.0;
        let moved = ch.anchor;
        let out = write_xlsx(&wb).unwrap();
        let u = Unpacked::new(&out);
        u.assert_valid();
        assert_eq!(u.text(&written_chart(&u)), chart);
        // The drawing, which GridCraft writes, has the new position.
        let (wb2, _) = read_xlsx(&out).unwrap();
        let a = wb2.sheet(0).unwrap().charts[0].anchor;
        assert_eq!(a.cell, moved.cell);
        assert!((a.width - moved.width).abs() < 1.0 && (a.height - moved.height).abs() < 1.0, "{a:?} vs {moved:?}");
    }
}

#[test]
fn an_edited_kept_chart_is_written_from_the_model() {
    use gridcraft_model::{Chart, ChartKind};
    type Edit = fn(&mut Chart);
    let chart = formatted_chart_xml();
    let edits: [(&str, Edit); 4] = [
        ("title", |c| c.title = Some("Renamed".into())),
        ("series range", |c| c.series[0].values = "Data!$B$2:$B$3".into()),
        ("kind", |c| c.kind = ChartKind::Line),
        ("legend", |c| c.legend = gridcraft_model::LegendPos::Bottom),
    ];
    for (what, edit) in edits {
        let (mut wb, _) = read_xlsx(&embedded_chart_package(&chart, CHART_RELS)).unwrap();
        edit(&mut wb.sheet_mut(0).unwrap().charts[0]);
        let edited = wb.sheet(0).unwrap().charts[0].clone();
        let out = write_xlsx(&wb).unwrap();
        let u = Unpacked::new(&out);
        u.assert_valid();
        let written = u.text(&written_chart(&u));
        assert!(!written.contains("prstDash") && !written.contains("Notes!"), "{what}: {written}");
        assert!(u.find(CHART_STYLE.as_bytes()).is_empty() && u.find(CHART_SHAPES.as_bytes()).is_empty(), "{what}");
        let (wb2, _) = read_xlsx(&out).unwrap();
        let back = &wb2.sheet(0).unwrap().charts[0];
        assert_eq!(
            (&back.title, &back.series[0].values, back.kind, back.legend),
            (&edited.title, &edited.series[0].values, edited.kind, edited.legend),
            "{what}"
        );
    }
    // A deleted chart takes its kept parts with it.
    let (mut wb, _) = read_xlsx(&embedded_chart_package(&chart, CHART_RELS)).unwrap();
    wb.sheet_mut(0).unwrap().charts.clear();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    assert!(u.find(chart.as_bytes()).is_empty() && u.find(CHART_STYLE.as_bytes()).is_empty());
}

#[test]
fn a_kept_chart_naming_a_renamed_or_deleted_sheet_is_written_from_the_model() {
    let chart = formatted_chart_xml();
    // "Data" renamed: the kept series still say Data!…, so the model writes the chart.
    let (mut wb, _) = read_xlsx(&embedded_chart_package(&chart, CHART_RELS)).unwrap();
    wb.sheet_mut(0).unwrap().name = "Renamed".into();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    assert_ne!(u.text(&written_chart(&u)), chart);
    assert!(u.find(CHART_STYLE.as_bytes()).is_empty());
    // "Notes" deleted: only the title, a reference the model doesn't hold, named it.
    let (mut wb, _) = read_xlsx(&embedded_chart_package(&chart, CHART_RELS)).unwrap();
    wb.sheets.remove(1);
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    u.assert_valid();
    assert!(!u.text(&written_chart(&u)).contains("Notes!"));
    // A rename undone before saving keeps it.
    let (mut wb, _) = read_xlsx(&embedded_chart_package(&chart, CHART_RELS)).unwrap();
    wb.sheet_mut(1).unwrap().name = "Other".into();
    wb.sheet_mut(1).unwrap().name = "NOTES".into();
    let u = Unpacked::new(&write_xlsx(&wb).unwrap());
    assert_eq!(u.text(&written_chart(&u)), chart, "sheet names compare as Excel does, ignoring case");
}

#[test]
fn damaged_or_oversized_kept_charts_fall_back_to_the_model() {
    let chart = formatted_chart_xml();
    let check = |wb: &gridcraft_model::Workbook, what: &str| {
        let u = Unpacked::new(&write_xlsx(wb).unwrap());
        u.assert_valid();
        let written = u.text(&written_chart(&u));
        assert!(!written.contains("prstDash"), "{what}: {written}");
        assert!(u.find(CHART_STYLE.as_bytes()).is_empty(), "{what}");
    };
    let kept = |wb: &gridcraft_model::Workbook| wb.sheet(0).unwrap().preserved.as_ref().is_some_and(|p| !p.charts.is_empty());
    // A missing style part, and a graph that reaches a worksheet: read as before, nothing kept.
    let missing: Vec<(&str, &str, &str)> = vec![("rId1", crate::chartex::REL_STYLE, "style9.xml")];
    let worksheet: Vec<(&str, &str, &str)> = vec![("rId1", "worksheet", "../worksheets/sheet2.xml")];
    for (what, chart_rels) in [("missing part", missing), ("reaches a worksheet", worksheet)] {
        let (wb, _) = read_xlsx(&embedded_chart_package(&chart, &chart_rels)).unwrap();
        assert_eq!(wb.sheet(0).unwrap().charts.len(), 1, "{what}");
        assert!(!kept(&wb), "{what}");
        check(&wb, what);
    }
    // Over the kept-bytes allowance.
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(chart.len() / 2));
    let read = read_xlsx(&embedded_chart_package(&chart, CHART_RELS));
    crate::passthrough::KEPT_TOTAL_FOR_TEST.with(|c| c.set(crate::passthrough::MAX_KEPT_TOTAL));
    let (wb, _) = read.unwrap();
    assert!(!kept(&wb));
    check(&wb, "too large");
    // Kept XML that no longer parses, or a kept chart without its chart part: the model writes it.
    type Damage = fn(&mut gridcraft_model::PreservedChart);
    let damages: [(&str, Damage); 2] = [
        ("damaged XML", |k| {
            let part = k.part.clone();
            if let Some(q) = k.parts.iter_mut().find(|q| q.name == part) {
                q.data = Arc::from("<c:chart>".repeat(crate::xml::MAX_DEPTH + 1).into_bytes());
            }
        }),
        ("no chart part", |k| {
            let part = k.part.clone();
            k.parts.retain(|q| q.name != part);
        }),
    ];
    for (what, damage) in damages {
        let (mut wb, _) = read_xlsx(&embedded_chart_package(&chart, CHART_RELS)).unwrap();
        assert!(kept(&wb));
        let sheet = wb.sheet_mut(0).unwrap();
        let mut p = sheet.preserved.as_deref().cloned().unwrap();
        damage(&mut p.charts[0]);
        sheet.preserved = Some(Arc::new(p));
        check(&wb, what);
    }
}

// Values and their XML are authored independently of the application writer. The vector and
// extension value are deliberately not a list of scalar types the model knows how to parse.
const VALUED_CUSTOM_PROPS: &str = r#"<?xml version="1.0" encoding="UTF-8"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes" xmlns:future="urn:example:future-property"><property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="ReviewStage"><vt:lpwstr>Draft → Review</vt:lpwstr></property><property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="7" name="Owners"><vt:vector size="2" baseType="lpwstr"><vt:lpwstr>A &amp; B</vt:lpwstr><vt:lpwstr>C</vt:lpwstr></vt:vector></property><property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="9" name="Future"><future:record key="x">opaque</future:record></property></Properties>"#;

fn document_properties_package(shape: &str) -> Vec<u8> {
    let mut root = vec![
        ("rId1", "officeDocument", "xl/workbook.xml"),
        ("rId2", "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties", "docProps/core.xml"),
        ("rId3", "extended-properties", "docProps/app.xml"),
    ];
    let absent = matches!(shape, "absent" | "strict-absent" | "incomplete-metadata-absent" | "metadata-limit-absent" | "metadata-limit-typed-root");
    if !absent && shape != "incomplete-metadata-manifest" {
        let ty = if shape == "alias" { "https://example.invalid/Custom-Properties" } else { "custom-properties" };
        root.push(("rId4", ty, "docProps/custom.xml"));
    }
    if matches!(shape, "multiple" | "missing-second") {
        root.push(("rId5", "custom-properties", "docProps/second.xml"));
    }
    if shape == "duplicate-id" {
        root.push(("rId4", "extensibility", "docProps/extra.xml"));
    }
    let mut root = rels(&root);
    if matches!(shape, "strict" | "strict-absent") {
        root = root.replace(NS_R, "http://purl.oclc.org/ooxml/officeDocument/relationships");
    }
    let extra = match shape {
        "missing-id" => format!(r#"<Relationship Type="{NS_R}/custom-properties" Target="docProps/custom.xml"/>"#),
        "missing-target" => format!(r#"<Relationship Id="rId5" Type="{NS_R}/custom-properties"/>"#),
        "metadata-limit" | "metadata-limit-absent" | "metadata-limit-typed-root" => {
            let mut extra = (0..10_001)
                .map(|i| format!(r#"<Relationship Id="extra{i}" Type="https://example.invalid/ignored" Target="https://example.invalid/{i}" TargetMode="External"/>"#))
                .collect::<String>();
            if shape == "metadata-limit-typed-root" {
                extra.push_str(&format!(r#"<Relationship Id="rId4" Type="{NS_R}/custom-properties" Target="docProps/custom.xml"/>"#));
            }
            extra
        }
        _ => String::new(),
    };
    root = root.replace("</Relationships>", &format!("{extra}</Relationships>"));
    if matches!(shape, "incomplete-metadata" | "incomplete-metadata-absent" | "incomplete-metadata-manifest") {
        root = root.replace("</Relationships>", "</wrong>");
    }
    let wb = format!(r#"<workbook xmlns="{NS_MAIN}" xmlns:r="{NS_R}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#);
    let wb_rels = rels(&[("rId1", "worksheet", "worksheets/sheet1.xml")]);
    let sheet = format!(r#"<worksheet xmlns="{NS_MAIN}"><sheetData><row r="1"><c r="A1"><v>44</v></c></row></sheetData></worksheet>"#);
    let types = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>"#;
    let custom_type =
        r#"<Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/>"#;
    let second_type =
        r#"<Override PartName="/docProps/second.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/>"#;
    let types = format!("{types}{}{}</Types>", if absent { "" } else { custom_type }, if shape == "multiple" { second_type } else { "" });
    let core =
        br#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Built-in title</dc:title></cp:coreProperties>"#;
    let app =
        br#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Company>Example Company</Company></Properties>"#;
    let empty_rels = rels(&[]);
    let own_rels = match shape {
        "outgoing-missing-id" => empty_rels
            .replace("</Relationships>", r#"<Relationship Type="https://example.invalid/property-data" Target="extra.xml"/></Relationships>"#),
        "outgoing-missing-target" => {
            empty_rels.replace("</Relationships>", r#"<Relationship Id="rId1" Type="https://example.invalid/property-data"/></Relationships>"#)
        }
        "outgoing-incomplete" => empty_rels.replace("</Relationships>", ""),
        "outgoing-unreadable" => "<Relationships".into(),
        "empty-outgoing" => empty_rels,
        _ => rels(&[("rId1", "https://example.invalid/property-data", "extra.xml")]),
    };
    let mut files = vec![
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", root.as_bytes()),
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ("docProps/core.xml", core.as_slice()),
        ("docProps/app.xml", app.as_slice()),
    ];
    if !absent {
        files.push(("docProps/custom.xml", VALUED_CUSTOM_PROPS.as_bytes()));
    }
    if shape == "multiple" {
        files.push(("docProps/second.xml", CUSTOM_PROPS.as_bytes()));
    }
    if shape == "duplicate-id" {
        files.push(("docProps/extra.xml", b"<customUI/>"));
    }
    if matches!(
        shape,
        "relationships"
            | "missing-dependency"
            | "outgoing-missing-id"
            | "outgoing-missing-target"
            | "outgoing-incomplete"
            | "outgoing-unreadable"
            | "empty-outgoing"
    ) {
        files.push(("docProps/_rels/custom.xml.rels", own_rels.as_bytes()));
        if matches!(shape, "relationships" | "outgoing-missing-id") {
            files.push(("docProps/extra.xml", b"<extra/>"));
        }
    }
    make_zip(&files)
}

fn assert_document_property_controls(wb: &gridcraft_model::Workbook) {
    assert_eq!(wb.props.title, "Built-in title");
    assert_eq!(wb.props.company, "Example Company");
    assert_eq!(wb.sheet(0).unwrap().value(gridcraft_core::CellRef::new(0, 0)), gridcraft_core::Value::Number(44.0));
}

fn assert_custom_property_package(bytes: &[u8]) {
    let u = Unpacked::new(bytes);
    u.assert_valid();
    let roots: Vec<_> = u.rels("").into_iter().filter(|r| r.1.ends_with("/custom-properties")).collect();
    assert_eq!(roots.len(), 1, "custom properties root missing or duplicated");
    assert!(!roots[0].3);
    assert_eq!(u.parts.get(&roots[0].2).unwrap(), VALUED_CUSTOM_PROPS.as_bytes());
    assert_eq!(u.find(VALUED_CUSTOM_PROPS.as_bytes()).len(), 1);
    let types = xml::parse(u.parts.get("[Content_Types].xml").unwrap()).unwrap();
    let overrides: Vec<_> = types
        .kids("Override")
        .filter(|e| e.attr("ContentType") == Some("application/vnd.openxmlformats-officedocument.custom-properties+xml"))
        .collect();
    assert_eq!(overrides.len(), 1);
    assert_eq!(normalize(overrides[0].attr("PartName").unwrap()), normalize(&roots[0].2));
    let (back, _) = read_xlsx(bytes).unwrap();
    assert_document_property_controls(&back);
}

#[test]
fn custom_document_properties_survive_native_round_trips() {
    let (wb, _) = read_xlsx(&document_properties_package("leaf")).unwrap();
    assert_document_property_controls(&wb);
    assert_custom_property_package(&write_xlsx(&wb).unwrap());
    // JSON and its older SCJSON extension share the same public native codec. Exercise both
    // ordinary serialization and the value-mediated path used when newer macro entries are kept.
    for extension in craft_gridcraft_format::EXTENSIONS {
        let bytes = if extension == "json" {
            craft_gridcraft_format::write(&wb).unwrap()
        } else {
            craft_gridcraft_format::write_with_kept(&wb, "future_entries", &[serde_json::json!({"opaque": true})]).unwrap()
        };
        let native: gridcraft_model::Workbook = craft_gridcraft_format::read(&bytes).unwrap();
        assert!(native.preserved.is_none(), "this proof must not borrow runtime XLSX preservation");
        assert_document_property_controls(&native);
        assert_custom_property_package(&write_xlsx(&native).unwrap());
    }
    let (absent, _) = read_xlsx(&document_properties_package("absent")).unwrap();
    let bytes = craft_gridcraft_format::write(&absent).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("custom_properties"), "old native shape stays unchanged");
    let old: gridcraft_model::Workbook = craft_gridcraft_format::read(&bytes).unwrap();
    assert!(old.props.custom_properties.is_none());
    let out = Unpacked::new(&write_xlsx(&old).unwrap());
    out.assert_valid();
    assert!(!out.rels("").iter().any(|r| r.1.ends_with("/custom-properties")));
    assert_document_property_controls(&old);
    let mut invalid: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    for (shape, xml) in [
        ("wrong root", "<worksheet/>".to_string()),
        ("no namespace", "<Properties/>".to_string()),
        ("wrong namespace", r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"/>"#.to_string()),
        ("mismatched end", VALUED_CUSTOM_PROPS.replace("</Properties>", "</wrong>")),
        ("unclosed root", VALUED_CUSTOM_PROPS.strip_suffix("</Properties>").unwrap().to_string()),
        ("second root", format!("{VALUED_CUSTOM_PROPS}<extra/>")),
        ("trailing text", format!("{VALUED_CUSTOM_PROPS}trailing")),
        ("doctype", VALUED_CUSTOM_PROPS.replacen("<Properties", "<!DOCTYPE Properties><Properties", 1)),
        ("doctype with empty subset", VALUED_CUSTOM_PROPS.replacen("<Properties", "<!DOCTYPE Properties []><Properties", 1)),
    ] {
        invalid["props"]["custom_properties"] = serde_json::json!(gridcraft_model::b64::encode(xml.as_bytes()));
        let native: gridcraft_model::Workbook = craft_gridcraft_format::read(&serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert!(write_xlsx(&native).unwrap_err().to_string().contains("not a Properties XML part"), "{shape}");
    }
    assert_custom_property_encoding_controls();
}

fn assert_custom_property_encoding_controls() {
    let src = VALUED_CUSTOM_PROPS.replace("encoding=\"UTF-8\"", "encoding=\"UTF-16\"").replace("Draft", "Draft \u{1f680}");
    let units: Vec<_> = src.encode_utf16().collect();
    let doctype: Vec<_> = src.replacen("<Properties", "<!DOCTYPE Properties><Properties", 1).encode_utf16().collect();
    let at = src[..src.find("Draft").unwrap()].encode_utf16().count();
    for little_endian in [true, false] {
        for bom in [true, false] {
            let encode = |words: &[u16]| {
                let mut bytes = if bom { if little_endian { vec![0xFF, 0xFE] } else { vec![0xFE, 0xFF] } } else { vec![] };
                bytes.extend(words.iter().flat_map(|word| if little_endian { word.to_le_bytes() } else { word.to_be_bytes() }));
                bytes
            };
            let payload = encode(&units);
            assert_custom_property_encoded_round_trip(&payload);
            let mut odd = payload.clone();
            odd.push(0x20);
            let mut high = units.clone();
            high[at] = 0xD800;
            let mut low = units.clone();
            low[at] = 0xDC00;
            for invalid in [odd, encode(&high), encode(&low), encode(&doctype)] {
                let mut wb = gridcraft_model::Workbook::default();
                wb.props.custom_properties = Some(gridcraft_model::CustomProperties::Xml(Arc::from(invalid)));
                assert!(write_xlsx(&wb).unwrap_err().to_string().contains("not a Properties XML part"));
            }
        }
    }
    let prefixed = VALUED_CUSTOM_PROPS
        .replace(
            "<Properties ",
            r#"<!-- <!DOCTYPE Properties> --><p:Properties xmlns:p="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" "#,
        )
        .replace("</Properties>", "</p:Properties>");
    assert_custom_property_encoded_round_trip(prefixed.as_bytes());
}

fn assert_custom_property_encoded_round_trip(payload: &[u8]) {
    let mut package = Unpacked::new(&document_properties_package("leaf"));
    package.parts.insert("docProps/custom.xml".into(), payload.to_vec());
    let files: Vec<_> = package.parts.iter().map(|(name, data)| (name.as_str(), data.as_slice())).collect();
    let (wb, _) = read_xlsx(&make_zip(&files)).unwrap();
    assert!(matches!(&wb.props.custom_properties, Some(gridcraft_model::CustomProperties::Xml(data)) if data.as_ref() == payload));
    let native: gridcraft_model::Workbook = craft_gridcraft_format::read(&craft_gridcraft_format::write(&wb).unwrap()).unwrap();
    let out = Unpacked::new(&write_xlsx(&native).unwrap());
    out.assert_valid();
    assert_eq!(out.find(payload).len(), 1, "property XML changed or was dropped");
}

fn assert_nonstandard_custom_properties_shape(shape: &str) {
    let (wb, report) = read_xlsx(&document_properties_package(shape)).unwrap();
    assert_document_property_controls(&wb);
    if shape == "missing-second" {
        assert!(report.warnings.iter().any(|w| w.contains("docProps/second.xml is missing")));
        assert_eq!(wb.preserved.as_deref().unwrap().package_rels.len(), 1, "only one source root could be retained");
    }
    assert_eq!(wb.props.custom_properties, Some(gridcraft_model::CustomProperties::XlsxOnly));
    assert!(craft_gridcraft_format::write(&wb).unwrap_err().to_string().contains("keep the original file"));
    let direct = write_xlsx(&wb).unwrap();
    let u = Unpacked::new(&direct);
    u.assert_valid();
    if shape == "strict" {
        assert!(report.warnings.iter().any(|w| w.contains("Strict Open XML")));
    }
    if matches!(
        shape,
        "missing-dependency" | "metadata-limit" | "metadata-limit-typed-root" | "incomplete-metadata-manifest" | "outgoing-unreadable" | "strict"
    ) {
        assert!(wb.preserved.as_deref().is_none_or(|p| p.package_rels.is_empty()), "{shape}");
        assert!(!u.rels("").iter().any(|r| r.1.ends_with("/custom-properties")), "missing graph cannot be restored");
        let (repaired, _) = read_xlsx(&direct).unwrap();
        assert!(repaired.props.custom_properties.is_none());
        assert!(craft_gridcraft_format::write(&repaired).is_ok(), "explicit repaired file has no custom properties");
        return;
    }
    let roots: Vec<_> = u.rels("").into_iter().filter(|r| r.1.to_ascii_lowercase().ends_with("/custom-properties")).collect();
    assert_eq!(roots.len(), if shape == "multiple" { 2 } else { 1 });
    assert_eq!(u.find(VALUED_CUSTOM_PROPS.as_bytes()).len(), 1);
    if shape == "relationships" {
        let own = u.rels(&roots[0].2);
        assert_eq!(own.len(), 1);
        assert_eq!(u.parts.get(&own[0].2).unwrap(), b"<extra/>");
    }
    let (again, _) = read_xlsx(&direct).unwrap();
    if matches!(
        shape,
        "duplicate-id"
            | "missing-second"
            | "missing-id"
            | "missing-target"
            | "incomplete-metadata"
            | "outgoing-missing-id"
            | "outgoing-missing-target"
            | "outgoing-incomplete"
    ) {
        // Direct XLSX writing repairs relationship IDs and drops missing parts. Re-importing
        // that now-supported package may promote it; the original property XML survives.
        assert!(matches!(again.props.custom_properties.as_ref(), Some(gridcraft_model::CustomProperties::Xml(_))));
        let bytes = craft_gridcraft_format::write(&again).unwrap();
        let native: gridcraft_model::Workbook = craft_gridcraft_format::read(&bytes).unwrap();
        assert_custom_property_package(&write_xlsx(&native).unwrap());
    } else {
        assert!(craft_gridcraft_format::write(&again).unwrap_err().to_string().contains("keep the original file"));
    }
    // Workbook clones/undo and native write_with_kept must retain the refusal too, even if
    // another caller clears runtime-only pass-through. The marker is modeled document data.
    let mut copied = wb.clone();
    copied.preserved = None;
    assert!(craft_gridcraft_format::write_with_kept(&copied, "future_entries", &[serde_json::json!({})]).is_err());
    if shape == "alias" {
        let mut duplicate = wb.clone();
        duplicate.props.custom_properties = Some(gridcraft_model::CustomProperties::Xml(Arc::from(VALUED_CUSTOM_PROPS.as_bytes())));
        assert!(write_xlsx(&duplicate).unwrap_err().to_string().contains("two write owners"));
    }
}

#[test]
fn incomplete_root_metadata_without_custom_property_evidence_allows_native_export() {
    for shape in ["incomplete-metadata-absent", "metadata-limit-absent"] {
        let (wb, _) = read_xlsx(&document_properties_package(shape)).unwrap();
        assert!(wb.props.custom_properties.is_none(), "{shape}");
        let native: gridcraft_model::Workbook = craft_gridcraft_format::read(&craft_gridcraft_format::write(&wb).unwrap()).unwrap();
        assert_document_property_controls(&native);
    }
}

#[test]
fn nonstandard_custom_properties_remain_xlsx_only() {
    let (absent, report) = read_xlsx(&document_properties_package("strict-absent")).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("Strict Open XML")));
    assert!(absent.props.custom_properties.is_none());
    assert!(craft_gridcraft_format::write(&absent).is_ok());
    // An existing, well-formed but empty relationships part is as eligible as no .rels part.
    let (empty, _) = read_xlsx(&document_properties_package("empty-outgoing")).unwrap();
    assert!(matches!(&empty.props.custom_properties, Some(gridcraft_model::CustomProperties::Xml(_))));
    let native: gridcraft_model::Workbook = craft_gridcraft_format::read(&craft_gridcraft_format::write(&empty).unwrap()).unwrap();
    assert_custom_property_package(&write_xlsx(&native).unwrap());
    for shape in [
        "strict",
        "multiple",
        "relationships",
        "alias",
        "duplicate-id",
        "missing-second",
        "missing-id",
        "missing-target",
        "missing-dependency",
        "incomplete-metadata",
        "incomplete-metadata-manifest",
        "metadata-limit",
        "metadata-limit-typed-root",
        "outgoing-missing-id",
        "outgoing-missing-target",
        "outgoing-incomplete",
        "outgoing-unreadable",
    ] {
        assert_nonstandard_custom_properties_shape(shape);
    }
    // If the relationship reader fails outright, the complete typed record in its
    // readable prefix still counts even without a matching part or content-type entry.
    let mut package = Unpacked::new(&document_properties_package("absent"));
    let root = std::str::from_utf8(&package.parts["_rels/.rels"])
        .unwrap()
        .replace("</Relationships>", &format!(r#"<Relationship Id="rId4" Type="{NS_R}/custom-properties" Target="docProps/custom.xml"/><!--"#));
    package.parts.insert("_rels/.rels".into(), root.into_bytes());
    let files: Vec<_> = package.parts.iter().map(|(name, data)| (name.as_str(), data.as_slice())).collect();
    let (wb, _) = read_xlsx(&make_zip(&files)).unwrap();
    assert_eq!(wb.sheet(0).unwrap().value(gridcraft_core::CellRef::new(0, 0)), gridcraft_core::Value::Number(44.0));
    assert_eq!(wb.props.custom_properties, Some(gridcraft_model::CustomProperties::XlsxOnly));
    assert!(craft_gridcraft_format::write(&wb).unwrap_err().to_string().contains("keep the original file"));

    // A custom leaf can also be owned by an imported raw chart or VML part. Recreate the
    // pre-promotion handoff with those real imported owners and one additional shared edge.
    for owner in ["chart", "vml"] {
        let bytes = if owner == "chart" { embedded_chart_package(&formatted_chart_xml(), CHART_RELS) } else { rich_package() };
        let (mut wb, _) = read_xlsx(&bytes).unwrap();
        wb.props.custom_properties = None;
        let root = gridcraft_model::PreservedRel {
            id: "customProps".into(),
            rel_type: format!("{NS_R}/custom-properties"),
            target: "docProps/custom.xml".into(),
            external: false,
        };
        let kept = Arc::make_mut(wb.preserved.get_or_insert_with(|| Arc::new(gridcraft_model::Preserved::default())));
        kept.package_rels.push(root.clone());
        kept.parts.push(gridcraft_model::PreservedPart {
            name: root.target.clone(),
            content_type: "application/vnd.openxmlformats-officedocument.custom-properties+xml".into(),
            data: Arc::from(VALUED_CUSTOM_PROPS.as_bytes()),
            ..Default::default()
        });
        let sheet = wb.sheet_mut(0).unwrap();
        let kept = Arc::make_mut(sheet.preserved.as_mut().unwrap());
        let shared = gridcraft_model::PreservedRel { id: "shared".into(), rel_type: "https://example.invalid/shared".into(), ..root };
        if owner == "chart" {
            assert!(!kept.charts.is_empty());
            kept.charts[0].parts[0].rels.push(shared);
        } else {
            kept.vml.as_mut().unwrap().rels.push(shared);
        }
        crate::document_properties::promote(
            &mut wb,
            crate::document_properties::SourceProperties { roots: crate::document_properties::PropertyRoots::Complete(1), leaf: true },
        );
        assert_eq!(wb.props.custom_properties, Some(gridcraft_model::CustomProperties::XlsxOnly), "{owner}");
        assert!(wb.preserved.as_deref().unwrap().parts.iter().any(|p| p.name == "docProps/custom.xml"));
        assert!(craft_gridcraft_format::write(&wb).is_err());
    }
}
