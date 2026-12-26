use std::collections::{BTreeMap, BTreeSet};

use craft_xlsx::{Error, Limits, Package};
use craft_xml::El;

use super::{Diffs, quote_sheet};

// MS-ODRAWXML DrawingML compatibility extension for a legacy VML shape.
const COMPAT_EXT: &str = "{63B3BB69-23CF-44E3-9099-C40C66FF867C}";

/// Compare the relationship between a worksheet control and its hidden DrawingML shape before
/// the workbook model can discard that distinction. File names and relationship IDs may change.
pub(super) fn compare(before: &[u8], after: &[u8], report: &mut Diffs) {
    if let Err((side, e)) = compare_twins(before, after, report) {
        report.incomplete(side, || format!("could not check hidden form-control drawings: {e}"));
    }
}

fn compare_twins(before: &[u8], after: &[u8], report: &mut Diffs) -> Result<(), (&'static str, Error)> {
    let before = hidden_twins(before).map_err(|err| ("source", err))?;
    if before.is_empty() {
        return Ok(());
    }
    let after = hidden_twins(after).map_err(|err| ("saved", err))?;
    for ((sheet, control), count) in before {
        if after.get(&(sheet.clone(), control)).copied().unwrap_or(0) < count {
            report.push(|| format!("{}: lost hidden DrawingML link for form control {control}", quote_sheet(&sheet)));
        }
    }
    Ok(())
}

fn hidden_twins(bytes: &[u8]) -> Result<BTreeMap<(String, u32), usize>, Error> {
    let mut limits = Limits::default();
    limits.package.max_part = super::package::MAX_XML_PART;
    limits.package.max_total = super::package::RELATIONSHIP_BUDGET;
    limits.package.max_work = super::package::RELATIONSHIP_BUDGET;
    limits.xml.max_input = super::package::MAX_XML_PART as usize;
    let mut pkg = Package::open(bytes, &limits)?;
    let mut links = BTreeMap::new();
    if pkg.is_binary() {
        return Ok(links);
    }

    for entry in pkg.workbook()?.sheets {
        let Some(part) = entry.part else { continue };
        let rels = pkg.rels(&part)?;
        if ["drawing", "vmlDrawing", "ctrlProp"].into_iter().any(|kind| !rels.all(kind).any(|rel| !rel.external)) {
            continue;
        }
        let options = pkg.xml_options();
        let Some(xml) = pkg.opc().read(&part)? else { continue };
        // Skip row subtrees so a large sheet doesn't need its cell values again for this check.
        let sheet = options.parse_streaming::<craft_xml::Error>(&xml, &["row"], |_| Ok(()))?;
        if sheet.name != "worksheet" {
            continue;
        }
        let target =
            |element: &El, kind| rels.by_id(element.attr("r:id")?).filter(|rel| !rel.external && rel.kind() == kind).map(|rel| rel.target.as_str());
        let (mut drawing, mut vml) = (None, None);
        visit_compatible_children(&sheet, "x14", &mut |element| match element.name.as_str() {
            "drawing" if drawing.is_none() => drawing = target(element, "drawing"),
            "legacyDrawing" if vml.is_none() => vml = target(element, "vmlDrawing"),
            _ => {}
        });
        let (Some(drawing), Some(vml)) = (drawing, vml) else { continue };
        let mut controls = BTreeSet::new();
        visit(&sheet, "x14", &mut |element| {
            if element.name == "control"
                && let Some(id) = element.attr_u32("shapeId")
                && target(element, "ctrlProp").is_some_and(|part| pkg.opc().has(part))
            {
                controls.insert(id);
            }
        });
        if controls.is_empty() {
            continue;
        }
        let Some(vml) = pkg.read_xml(vml)? else { continue };
        let mut live_controls = BTreeSet::new();
        for shape in vml.find_all("v:shape") {
            if shape.child("x:ClientData").is_some_and(|data| data.attr("ObjectType").is_some_and(|kind| kind != "Note")) {
                live_controls.extend(["o:spid", "id"].into_iter().filter_map(|attr| legacy_id(shape.attr(attr)?)).filter(|id| controls.contains(id)));
            }
        }
        if live_controls.is_empty() {
            continue;
        }
        let Some(drawing) = pkg.read_xml(drawing)? else { continue };
        visit(&drawing, "a14", &mut |element| {
            if element.name != "xdr:cNvPr" || !element.flag("hidden", false) {
                return;
            }
            let Some(extensions) = element.child("a:extLst") else { return };
            let id = extensions.children("a:ext").find_map(|ext| {
                if !ext.attr("uri")?.eq_ignore_ascii_case(COMPAT_EXT) {
                    return None;
                }
                legacy_id(ext.child_attr("a14:compatExt", "spid")?).filter(|id| live_controls.contains(id))
            });
            if let Some(id) = id {
                *links.entry((entry.name.clone(), id)).or_default() += 1;
            }
        });
    }
    Ok(links)
}

fn legacy_id(value: &str) -> Option<u32> {
    value.strip_prefix("_x0000_s")?.parse().ok()
}

/// Visit direct children, expanding the first supported choice or its fallback at the same level.
/// The XLSX parser resolves each Requires token against the choice's namespace scope and rewrites it to a canonical prefix.
fn visit_compatible_children(root: &El, supported_prefix: &str, each: &mut impl FnMut(&El)) {
    for child in root.elements() {
        if child.name == "mc:AlternateContent" {
            if let Some(branch) = child
                .children("mc:Choice")
                .find(|e| {
                    e.attr("Requires")
                        .is_some_and(|requires| !requires.trim().is_empty() && requires.split_whitespace().all(|prefix| prefix == supported_prefix))
                })
                .or_else(|| child.child("mc:Fallback"))
            {
                visit_compatible_children(branch, supported_prefix, each);
            }
        } else {
            each(child);
        }
    }
}

fn visit(root: &El, supported_prefix: &str, each: &mut impl FnMut(&El)) {
    each(root);
    visit_compatible_children(root, supported_prefix, &mut |child| visit(child, supported_prefix, each));
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read, Write};

    use super::super::package::{RELATIONSHIP_BUDGET, relationship_kinds};
    use super::*;

    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

    fn relationships(items: &[(&str, &str, &str)]) -> String {
        let mut xml = String::from(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#);
        for (id, kind, target) in items {
            use std::fmt::Write as _;
            write!(xml, r#"<Relationship Id="{id}" Type="{REL}/{kind}" Target="{target}"/>"#).unwrap();
        }
        xml.push_str("</Relationships>");
        xml
    }

    // A synthetic one-sheet package with one checked VML control, a hidden linked text shape
    // under an outer AlternateContent, an ordinary hidden shape and a visible one.
    fn source(control_prefix: Option<&str>) -> Vec<u8> {
        source_with_references(control_prefix, r#"<drawing r:id="rDrawing"/><legacyDrawing r:id="rVml"/>"#)
    }

    fn source_with_references(control_prefix: Option<&str>, drawing_references: &str) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut add = |name, xml: &str| {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(xml.as_bytes()).unwrap();
        };
        add("_rels/.rels", &relationships(&[("rBook", "officeDocument", "xl/workbook.xml")]));
        add("xl/_rels/workbook.xml.rels", &relationships(&[("rSheet", "worksheet", "worksheets/sheet1.xml")]));
        add(
            "xl/workbook.xml",
            &format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Sheet1" sheetId="1" r:id="rSheet"/></sheets></workbook>"#),
        );
        let control = r#"<control shapeId="1025" r:id="rProps"/>"#;
        let controls = if let Some(prefix) = control_prefix {
            format!(
                r#"<mc:AlternateContent><mc:Choice xmlns:{prefix}="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" Requires="{prefix}"><controls><mc:AlternateContent><mc:Choice Requires="{prefix}">{control}</mc:Choice><mc:Fallback>{control}</mc:Fallback></mc:AlternateContent></controls></mc:Choice></mc:AlternateContent>"#,
            )
        } else {
            format!("<controls>{control}</controls>")
        };
        add(
            "xl/worksheets/sheet1.xml",
            &format!(
                r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><sheetData/>{drawing_references}{controls}</worksheet>"#,
            ),
        );
        add(
            "xl/worksheets/_rels/sheet1.xml.rels",
            &relationships(&[
                ("rDrawing", "drawing", "../drawings/drawing1.xml"),
                ("rVml", "vmlDrawing", "../drawings/control.vml"),
                ("rProps", "ctrlProp", "../ctrlProps/control.xml"),
            ]),
        );
        add(
            "xl/ctrlProps/control.xml",
            r#"<formControlPr xmlns="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" objectType="CheckBox" checked="Checked"/>"#,
        );
        add(
            "xl/drawings/control.vml",
            r#"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:x="urn:schemas-microsoft-com:office:excel"><v:shape id="_x0000_s1025"><x:ClientData ObjectType="Checkbox"><x:Checked>1</x:Checked></x:ClientData></v:shape></xml>"#,
        );

        let shape = |id, row, attrs, ext: &str| {
            let marker = |kind, row| {
                format!("<xdr:{kind}><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:{kind}>",)
            };
            format!(
                r#"<xdr:twoCellAnchor>{}{}<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="{id}" {attrs}>{ext}</xdr:cNvPr><xdr:cNvSpPr txBox="1"/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></xdr:spPr></xdr:sp><xdr:clientData/></xdr:twoCellAnchor>"#,
                marker("from", row),
                marker("to", row + 1),
            )
        };
        let compat = format!(r#"<a:extLst><a:ext uri="{COMPAT_EXT}"><a14:compatExt spid="_x0000_s1025"/></a:ext></a:extLst>"#);
        let twin = shape(1025, 0, r#"name="Toggle callout" hidden="1""#, &compat);
        let private = shape(1026, 2, r#"name="Private note" hidden="1""#, "");
        let public = shape(1027, 4, r#"name="Public label""#, "");
        add(
            "xl/drawings/drawing1.xml",
            &format!(
                r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main"><mc:AlternateContent><mc:Choice Requires="a14">{twin}</mc:Choice></mc:AlternateContent>{private}{public}</xdr:wsDr>"#,
            ),
        );
        zip.finish().unwrap().into_inner()
    }

    fn edit_drawing(source: &[u8], edit: impl FnOnce(String) -> String) -> Vec<u8> {
        let mut source = zip::ZipArchive::new(Cursor::new(source)).unwrap();
        let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut edit = Some(edit);
        for i in 0..source.len() {
            let mut file = source.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let renamed = name.replace("drawing1.xml", "renamed.xml");
            output.start_file(renamed, zip::write::SimpleFileOptions::default()).unwrap();
            match name.as_str() {
                "xl/drawings/drawing1.xml" => {
                    let mut drawing = String::new();
                    file.read_to_string(&mut drawing).unwrap();
                    output.write_all(edit.take().unwrap()(drawing).as_bytes()).unwrap();
                }
                "xl/worksheets/_rels/sheet1.xml.rels" => {
                    let mut xml = String::new();
                    file.read_to_string(&mut xml).unwrap();
                    output.write_all(xml.replace("drawing1.xml", "renamed.xml").as_bytes()).unwrap();
                }
                _ => {
                    std::io::copy(&mut file, &mut output).unwrap();
                }
            }
        }
        output.finish().unwrap().into_inner()
    }

    #[test]
    fn worksheet_selects_compatible_drawing_references_at_the_sheet_level() {
        let refs = r#"
            <mc:AlternateContent xmlns:ext="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" xmlns:future="urn:unrelated">
                <mc:Choice Requires="ext future"><drawing r:id="wrong"/></mc:Choice>
                <mc:Choice Requires="ext">
                    <drawing r:id="rDrawing"/>
                    <mc:AlternateContent>
                        <mc:Choice Requires="future"><legacyDrawing r:id="wrong"/></mc:Choice>
                        <mc:Fallback><legacyDrawing r:id="rVml"/></mc:Fallback>
                    </mc:AlternateContent>
                </mc:Choice>
                <mc:Fallback><drawing r:id="wrong"/><legacyDrawing r:id="wrong"/></mc:Fallback>
            </mc:AlternateContent>"#;
        let wrapped = source_with_references(Some("x14"), refs);
        let plain = source(Some("x14"));
        let mut preserved = Diffs::new("package", 4);
        compare(&wrapped, &plain, &mut preserved);
        assert_eq!(preserved.done().diffs, 0);

        let output = edit_drawing(&plain, |xml| xml.replace("<a14:compatExt spid=\"_x0000_s1025\"/>", ""));
        let mut lost = Diffs::new("package", 4);
        compare(&wrapped, &output, &mut lost);
        assert_eq!(lost.done().examples, ["Sheet1: lost hidden DrawingML link for form control 1025"]);

        let nested = source_with_references(Some("x14"), r#"<ignored><drawing r:id="rDrawing"/><legacyDrawing r:id="rVml"/></ignored>"#);
        let mut ignored = Diffs::new("package", 4);
        compare(&nested, &output, &mut ignored);
        assert_eq!(ignored.done().diffs, 0);
    }

    #[test]
    fn package_fidelity_detects_a_missing_hidden_control_link() {
        let plain = source(None);
        let wrapped = source(Some("x14"));
        let aliased = edit_drawing(&source(Some("sheetExt")), |xml| {
            xml.replace("xmlns:a14=", "xmlns:drawingExt=")
                .replace("Requires=\"a14\"", "Requires=\"drawingExt\"")
                .replace("<a14:compatExt", "<drawingExt:compatExt")
        });
        let compare_pair = |before: &[u8], after: &[u8]| {
            let mut report = Diffs::new("package", 4);
            compare(before, after, &mut report);
            report.done()
        };
        assert_eq!(compare_pair(&plain, &wrapped).diffs, 0);
        assert_eq!(compare_pair(&wrapped, &aliased).diffs, 0);

        // Both branches contain the same twin. Only the selected choice may count it.
        let with_fallback = edit_drawing(&wrapped, |xml| {
            let choice = "<mc:Choice Requires=\"a14\">";
            let (before, rest) = xml.split_once(choice).unwrap();
            let (twin, after) = rest.split_once("</mc:Choice>").unwrap();
            format!("{before}{choice}{twin}</mc:Choice><mc:Fallback>{twin}</mc:Fallback>{after}")
        });
        assert_eq!(compare_pair(&with_fallback, &wrapped).diffs, 0);

        let unrelated = edit_drawing(&wrapped, |xml| xml.replace("name=\"Private note\" hidden=\"1\"", "name=\"Private note\""));
        assert_eq!(compare_pair(&wrapped, &unrelated).diffs, 0);

        for output in [
            edit_drawing(&wrapped, |xml| xml.replacen(" hidden=\"1\"", "", 1)),
            edit_drawing(&wrapped, |xml| xml.replace("<a14:compatExt spid=\"_x0000_s1025\"/>", "")),
            edit_drawing(&wrapped, |xml| xml.replace("spid=\"_x0000_s1025\"", "spid=\"_x0000_s1026\"")),
            // All required namespaces must be supported, even though the shape's own
            // DrawingML extension is in the correct namespace.
            edit_drawing(&wrapped, |xml| xml.replace("Requires=\"a14\"", "xmlns:future=\"urn:unrelated\" Requires=\"a14 future\"")),
        ] {
            let report = compare_pair(&wrapped, &output);
            assert_eq!(report.diffs, 1, "{report:?}");
            assert!(report.examples[0].contains("lost hidden DrawingML link for form control 1025"), "{report:?}");
            assert_eq!(relationship_kinds(&wrapped, RELATIONSHIP_BUDGET).unwrap(), relationship_kinds(&output, RELATIONSHIP_BUDGET).unwrap());
        }
    }
}
