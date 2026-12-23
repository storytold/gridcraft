//! Grouped shapes are not shown, but a save writes them back as they were, with the pictures and
//! charts in them. Packages are built in code.

use std::collections::HashSet;

use super::make_zip;
use crate::package::Package;
use crate::passthrough::{KEPT_PARTS_FOR_TEST, KEPT_TOTAL_FOR_TEST, MAX_KEPT_PARTS, MAX_KEPT_TOTAL};
use crate::xml::El;
use crate::{read_xlsx, write_xlsx};

const NS_XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const NS_C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
/// A namespace no reader knows, as a later drawing feature has.
const NS_LATER: &str = "urn:example:later-drawing";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n a logo";
const CHART: &str = r#"<?xml version="1.0"?><c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:ser><c:idx val="0"/><c:order val="0"/><c:val><c:numRef><c:f>Data!$A$1:$A$2</c:f></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
const LOGO: (&str, &str, &str) = ("rId7", "image", "../media/image1.png");
const PLOT: (&str, &str, &str) = ("rId3", "chart", "../charts/chart1.xml");
const KEPT: &str = "kept for saving as XLSX";
const SKIPPED: &str = "grouped shapes are not supported and were skipped";

fn relationships(items: &[(&str, &str, &str)]) -> String {
    let mut s = String::from(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#);
    for (id, kind, target) in items {
        let ty = if kind.starts_with("http") { kind.to_string() } else { format!("{NS_R}/{kind}") };
        let mode = if target.contains("://") { r#" TargetMode="External""# } else { "" };
        s.push_str(&format!(r#"<Relationship Id="{id}" Type="{ty}" Target="{target}"{mode}/>"#));
    }
    s + "</Relationships>"
}

/// A workbook whose sheet "Data" has the drawing part `drawing` with the relationships `rels`.
fn package(root_rel: &str, drawing: &str, rels: &[(&str, &str, &str)]) -> Vec<u8> {
    package_with(root_rel, drawing, rels, 1, PNG)
}

/// [`package`] with `sheets` sheets that each have such a drawing of their own, and `picture` as
/// the one picture they all can show.
fn package_with(root_rel: &str, drawing: &str, rels: &[(&str, &str, &str)], sheets: usize, picture: &[u8]) -> Vec<u8> {
    let ct = "application/vnd.openxmlformats-officedocument";
    let types = format!(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/xl/charts/chart1.xml" ContentType="{ct}.drawingml.chart+xml"/><Override PartName="/xl/drawings/drawing1.xml" ContentType="{ct}.drawing+xml"/></Types>"#
    );
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let entry = |i: usize| format!(r#"<sheet name="Data{}" sheetId="{i}" r:id="rId{i}"/>"#, if i == 1 { String::new() } else { i.to_string() });
    let entries: String = (1..=sheets).map(entry).collect();
    let workbook = format!(r#"<workbook xmlns="{ns}" xmlns:r="{NS_R}"><sheets>{entries}</sheets></workbook>"#);
    let sheet = format!(
        r#"<worksheet xmlns="{ns}" xmlns:r="{NS_R}"><sheetData><row r="1"><c r="A1"><v>4</v></c></row><row r="2"><c r="A2"><v>9</v></c></row></sheetData><drawing r:id="rId1"/></worksheet>"#
    );
    let targets: Vec<_> = (1..=sheets).map(|i| (format!("rId{i}"), format!("worksheets/sheet{i}.xml"))).collect();
    let targets: Vec<_> = targets.iter().map(|(id, target)| (id.as_str(), "worksheet", target.as_str())).collect();
    let mut parts = vec![
        ("[Content_Types].xml".to_string(), types.into_bytes()),
        ("_rels/.rels".into(), relationships(&[("rId1", root_rel, "xl/workbook.xml")]).into_bytes()),
        ("xl/workbook.xml".into(), workbook.into_bytes()),
        ("xl/_rels/workbook.xml.rels".into(), relationships(&targets).into_bytes()),
        ("xl/media/image1.png".into(), picture.to_vec()),
        ("xl/charts/chart1.xml".into(), CHART.into()),
    ];
    for i in 1..=sheets {
        let own = relationships(&[("rId1", "drawing", &format!("../drawings/drawing{i}.xml"))]);
        parts.extend([
            (format!("xl/worksheets/sheet{i}.xml"), sheet.clone().into_bytes()),
            (format!("xl/worksheets/_rels/sheet{i}.xml.rels"), own.into_bytes()),
            (format!("xl/drawings/drawing{i}.xml"), drawing.into()),
            (format!("xl/drawings/_rels/drawing{i}.xml.rels"), relationships(rels).into_bytes()),
        ]);
    }
    make_zip(&parts.iter().map(|(name, data)| (name.as_str(), data.as_slice())).collect::<Vec<_>>())
}

/// The package `bytes` with the parts `more`, each instead of one with its name.
fn with_parts(bytes: &[u8], more: &[(&str, String)]) -> Vec<u8> {
    let mut p = Package::open(bytes).unwrap();
    let names = p.names().into_iter().filter(|n| more.iter().all(|(name, _)| name != n));
    let mut parts: Vec<_> = names.map(|n| (p.read(&n).unwrap().unwrap(), n)).collect();
    parts.extend(more.iter().map(|(name, text)| (text.clone().into_bytes(), name.to_string())));
    make_zip(&parts.iter().map(|(data, name)| (name.as_str(), data.as_slice())).collect::<Vec<_>>())
}

/// Opens `bytes` with room for `total` bytes in `parts` parts of kept content.
fn read_with_room(bytes: &[u8], total: usize, parts: usize) -> (gridcraft_model::Workbook, Vec<String>) {
    KEPT_TOTAL_FOR_TEST.with(|c| c.set(total));
    KEPT_PARTS_FOR_TEST.with(|c| c.set(parts));
    let read = read_xlsx(bytes);
    KEPT_TOTAL_FOR_TEST.with(|c| c.set(MAX_KEPT_TOTAL));
    KEPT_PARTS_FOR_TEST.with(|c| c.set(MAX_KEPT_PARTS));
    let (wb, report) = read.unwrap();
    (wb, report.warnings)
}

/// A drawing part: `body` in a root with the usual declarations and the attributes `more`.
fn drawing(more: &str, body: &str) -> String {
    format!(r#"<?xml version="1.0"?><xdr:wsDr xmlns:xdr="{NS_XDR}" xmlns:a="{NS_A}" {more}>{body}</xdr:wsDr>"#)
}

fn anchor(row: u32, object: &str) -> String {
    let at = |name: &str, row: u32| {
        format!("<xdr:{name}><xdr:col>1</xdr:col><xdr:colOff>9525</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:{name}>")
    };
    format!(
        r#"<xdr:twoCellAnchor editAs="oneCell">{}{}{object}<xdr:clientData fLocksWithSheet="0"/></xdr:twoCellAnchor>"#,
        at("from", row),
        at("to", row + 5)
    )
}

fn shape(id: u32, text: &str) -> String {
    format!(
        r#"<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{id}" name="Box {id}"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr><xdr:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></xdr:txBody></xdr:sp>"#
    )
}

fn picture(id: u32, rel: &str) -> String {
    format!(
        r#"<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="{id}" name="Logo {id}"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip xmlns:r="{NS_R}" r:embed="{rel}"/></xdr:blipFill><xdr:spPr/></xdr:pic>"#
    )
}

fn frame(id: u32) -> String {
    format!(
        r#"<xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="{id}" name="Plot {id}"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm/><a:graphic><a:graphicData uri="{NS_C}"><c:chart xmlns:c="{NS_C}" xmlns:r="{NS_R}" r:id="rId3"/></a:graphicData></a:graphic></xdr:graphicFrame>"#
    )
}

fn group(id: u32, content: &str) -> String {
    format!(
        r#"<xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="{id}" name="Group {id}"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr><xdr:grpSpPr/>{content}</xdr:grpSp>"#
    )
}

/// A group with two boxes, a connector from one to the other, a picture in a group of its own and
/// a chart (ids 2 to 8).
fn cover() -> String {
    let connector = r#"<xdr:cxnSp macro=""><xdr:nvCxnSpPr><xdr:cNvPr id="5" name='The "main" line'/><xdr:cNvCxnSpPr><a:stCxn id="3" idx="2"/><a:endCxn id="4" idx="0"/></xdr:cNvCxnSpPr></xdr:nvCxnSpPr><xdr:spPr/></xdr:cxnSp>"#;
    let content = [shape(3, "R &amp; D &lt;2026&gt; "), shape(4, "Plan"), connector.into(), group(6, &picture(7, "rId7")), frame(8)].concat();
    anchor(2, &group(2, &content))
}

/// The drawing part of the only sheet of a saved workbook: its tree and its text.
fn saved_drawing(bytes: &[u8]) -> (El, String) {
    let mut p = Package::open(bytes).unwrap();
    let rel = p.rels("xl/worksheets/sheet1.xml").unwrap().into_iter().find(|r| r.kind == "drawing").expect("the sheet has a drawing");
    let text = String::from_utf8(p.read(&rel.target).unwrap().unwrap()).unwrap();
    (crate::xml::parse(text.as_bytes()).unwrap(), text)
}

/// The bytes the drawing's relationship `id` leads to.
fn behind(bytes: &[u8], id: &str) -> Vec<u8> {
    let mut p = Package::open(bytes).unwrap();
    let rel = p.rels("xl/drawings/drawing1.xml").unwrap().into_iter().find(|r| r.id == id).unwrap_or_else(|| panic!("no relationship {id}"));
    p.read(&rel.target).unwrap().unwrap_or_else(|| panic!("no part {}", rel.target))
}

fn all<'a>(e: &'a El, name: &str, out: &mut Vec<&'a El>) {
    if e.name == name {
        out.push(e);
    }
    e.children.iter().for_each(|c| all(c, name, out));
}

fn attrs(e: &El, element: &str, attr: &str) -> Vec<String> {
    let mut found = vec![];
    all(e, element, &mut found);
    found.iter().filter_map(|e| e.attr(attr)).map(str::to_string).collect()
}

/// `e` without what a save may change: relationship ids.
fn without_rel_ids(e: &El) -> El {
    let rel = |k: &str| k == "embed" || (k == "id" && matches!(e.name.as_str(), "chart" | "hlinkClick"));
    El {
        attrs: e.attrs.iter().filter(|(k, _)| !rel(k) && k != "Ignorable").cloned().collect(),
        children: e.children.iter().map(without_rel_ids).collect(),
        ..e.clone()
    }
}

/// Saves `bytes` after opening it; the messages of opening it come along.
fn resaved(bytes: &[u8]) -> (Vec<u8>, Vec<String>) {
    let (wb, report) = read_xlsx(bytes).unwrap();
    (write_xlsx(&wb).unwrap(), report.warnings)
}

fn part_names(bytes: &[u8]) -> Vec<String> {
    let mut names = Package::open(bytes).unwrap().names();
    names.sort();
    names
}

#[test]
fn a_group_is_written_back_with_its_picture_and_chart() {
    let source = drawing("", &cover());
    let (saved, warnings) = resaved(&package("officeDocument", &source, &[LOGO, PLOT]));
    assert!(warnings.iter().any(|w| w.contains(KEPT)) && !warnings.iter().any(|w| w.contains(SKIPPED)), "{warnings:?}");

    let (tree, _) = saved_drawing(&saved);
    let before = crate::xml::parse(source.as_bytes()).unwrap();
    assert_eq!(without_rel_ids(&tree).children, without_rel_ids(&before).children);
    assert_eq!(behind(&saved, &attrs(&tree, "blip", "embed")[0]), PNG);
    assert_eq!(behind(&saved, &attrs(&tree, "chart", "id")[0]), CHART.as_bytes());

    // A second save has the same parts and the same drawing: nothing is lost and nothing piles up.
    let (again, warnings) = resaved(&saved);
    assert!(warnings.iter().any(|w| w.contains(KEPT)), "{warnings:?}");
    assert_eq!(saved_drawing(&again).1, saved_drawing(&saved).1);
    assert_eq!(part_names(&again), part_names(&saved));
}

#[test]
fn objects_beside_a_group_get_ids_the_group_does_not_use() {
    // XML has more than one way to write the id 2.
    let cover = cover().replacen(r#"id="2""#, r#"id="&#50;""#, 1);
    let objects = [cover, anchor(10, &picture(9, "rId7")), anchor(20, &frame(10)), anchor(30, &shape(11, "Note"))].concat();
    let source = package("officeDocument", &drawing("", &objects), &[LOGO, PLOT]);
    let (wb, _) = read_xlsx(&source).unwrap();
    let sheet = wb.sheet(0).unwrap();
    assert_eq!((sheet.images.len(), sheet.charts.len(), sheet.shapes.len()), (1, 1, 1));

    let saved = write_xlsx(&wb).unwrap();
    let (tree, text) = saved_drawing(&saved);
    let ids = attrs(&tree, "cNvPr", "id");
    assert_eq!(ids.len(), 10, "{ids:?}");
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len(), "{ids:?}");
    // The connector still joins the two boxes it joined.
    let mut boxes = vec![];
    all(&tree, "nvSpPr", &mut boxes);
    let name_of = |id: &str| boxes.iter().find_map(|b| b.child("cNvPr").filter(|p| p.attr("id") == Some(id))?.attr("name")).unwrap();
    assert_eq!((name_of(&attrs(&tree, "stCxn", "id")[0]), name_of(&attrs(&tree, "endCxn", "id")[0])), ("Box 3", "Box 4"));
    // The group is behind the objects that are shown.
    assert!(tree.children[0].child("grpSp").is_some());

    // The declarations the objects need on the drawing's root don't pile up on the group.
    let (again, _) = resaved(&saved);
    assert_eq!(saved_drawing(&again).1, text);
}

/// A connector of a group can join objects beside it. They get new ids, and no other object gets
/// their old ones, as the connector would then join that one.
#[test]
fn no_object_gets_an_id_that_a_connector_of_a_group_names() {
    let connector = r#"<xdr:cxnSp macro=""><xdr:nvCxnSpPr><xdr:cNvPr id="3" name="Line"/><xdr:cNvCxnSpPr><a:stCxn id="5" idx="2"/><a:endCxn id="6" idx="0"/></xdr:cNvCxnSpPr></xdr:nvCxnSpPr><xdr:spPr/></xdr:cxnSp>"#;
    let objects = [group(2, connector), picture(7, "rId7"), shape(5, "Note"), shape(6, "Plan")];
    let anchors: String = objects.iter().zip([2, 10, 20, 30]).map(|(object, row)| anchor(row, object)).collect();
    let (saved, _) = resaved(&package("officeDocument", &drawing("", &anchors), &[LOGO]));
    assert_eq!(attrs(&saved_drawing(&saved).0, "cNvPr", "id"), ["2", "3", "4", "7", "8"]);
}

#[test]
fn a_group_that_cannot_be_kept_whole_is_skipped() {
    let strict = "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument";
    let normal = "officeDocument";
    let own = |content: &str| anchor(2, &group(2, content));
    let slicer =
        r#"<xdr:graphicFrame><a:graphic><a:graphicData uri="s"><s:slicer xmlns:s="s" name="Region"/></a:graphicData></a:graphic></xdr:graphicFrame>"#;
    let mixed = format!(
        r#"<mc:AlternateContent xmlns:mc="{NS_MC}"><mc:Choice Requires="xdr">{}{}</mc:Choice></mc:AlternateContent>"#,
        own(&shape(3, "a")),
        anchor(12, &picture(4, "rId7"))
    );
    let instead = format!(
        r#"<mc:AlternateContent xmlns:mc="{NS_MC}"><mc:Choice Requires="xdr">{}</mc:Choice><mc:Fallback>{}</mc:Fallback></mc:AlternateContent>"#,
        group(2, &shape(3, "a")),
        picture(4, "rId7")
    );
    let entity = drawing("", &own(&shape(3, "a"))).replacen("<xdr:wsDr", "<!DOCTYPE x><xdr:wsDr", 1);
    for (case, root, source, rels, budget) in [
        ("a missing part", normal, drawing("", &own(&picture(3, "rId8"))), vec![LOGO, ("rId8", "image", "../media/none.png")], MAX_KEPT_TOTAL),
        ("a missing relationship", normal, drawing("", &own(&picture(3, "rId9"))), vec![LOGO], MAX_KEPT_TOTAL),
        ("content that is rewritten", normal, drawing("", &own(slicer)), vec![LOGO], MAX_KEPT_TOTAL),
        ("an undeclared prefix", normal, drawing("", &own("<none:sp/>")), vec![LOGO], MAX_KEPT_TOTAL),
        ("a document type", normal, entity, vec![LOGO], MAX_KEPT_TOTAL),
        ("no budget left", normal, drawing("", &own(&shape(3, "a"))), vec![LOGO], 10),
        ("a Strict file", strict, drawing("", &own(&shape(3, "a"))), vec![LOGO], MAX_KEPT_TOTAL),
        ("an object read from the same alternative", normal, drawing("", &mixed), vec![LOGO], MAX_KEPT_TOTAL),
        ("an object read instead of it", normal, drawing("", &anchor(2, &instead)), vec![LOGO], MAX_KEPT_TOTAL),
    ] {
        // Besides the group, a picture that is read as before.
        let source = source.replace("</xdr:wsDr>", &format!("{}</xdr:wsDr>", anchor(10, &picture(20, "rId7"))));
        let (wb, warnings) = read_with_room(&package(root, &source, &rels), budget, MAX_KEPT_PARTS);
        let messages = |what: &str| warnings.iter().filter(|w| w.contains(what)).count();
        assert_eq!((messages(SKIPPED), messages(KEPT)), (1, 0), "{case}: {warnings:?}");
        let pictures = 1 + usize::from(case.starts_with("an object"));
        assert_eq!(wb.sheet(0).unwrap().images.len(), pictures, "{case}");
        let (tree, _) = saved_drawing(&write_xlsx(&wb).unwrap());
        assert_eq!(tree.children.len(), pictures, "{case}");
        assert!(attrs(&tree, "cNvPr", "name").iter().all(|n| n.starts_with("Picture")), "{case}");
    }
}

#[test]
fn a_group_in_alternate_content_is_kept_with_its_alternatives() {
    let boxes = group(2, &shape(3, "a"));
    let empty = format!(r#"<mc:Choice Requires="later">{boxes}</mc:Choice><mc:Fallback/>"#);
    let whole = format!(
        r#"<mc:AlternateContent><mc:Choice Requires="later">{}</mc:Choice><mc:Fallback>{}</mc:Fallback></mc:AlternateContent>"#,
        anchor(2, &boxes),
        anchor(2, &shape(4, "instead"))
    );
    for body in [whole, anchor(2, &format!("<mc:AlternateContent>{empty}</mc:AlternateContent>"))] {
        let source = drawing(&format!(r#"xmlns:mc="{NS_MC}" xmlns:later="{NS_LATER}" mc:Ignorable="later""#), &body);
        let (saved, warnings) = resaved(&package("officeDocument", &source, &[]));
        assert!(warnings.iter().any(|w| w.contains(KEPT)), "{warnings:?}");
        let (tree, text) = saved_drawing(&saved);
        assert_eq!(without_rel_ids(&tree).children, without_rel_ids(&crate::xml::parse(source.as_bytes()).unwrap()).children);
        // What the root said about the alternatives still holds for them.
        assert_eq!(tree.children[0].attr("Ignorable"), Some("later"));
        assert!(text.contains(&format!(r#"xmlns:later="{NS_LATER}""#)), "{text}");
        assert_eq!(saved_drawing(&resaved(&saved).0).1, text);
    }
}

#[test]
fn a_group_keeps_the_default_namespace_of_its_drawing() {
    let source = drawing("", &anchor(2, &group(2, &shape(3, "a")))).replace("xdr:", "").replace("xmlns:xdr", "xmlns");
    assert!(source.contains(&format!(r#"<wsDr xmlns="{NS_XDR}""#)), "{source}");
    let (saved, _) = resaved(&package("officeDocument", &source, &[]));
    // The reader goes by namespaces, so it finds the group again only when they are the same.
    let (again, warnings) = resaved(&saved);
    assert!(warnings.iter().any(|w| w.contains(KEPT)), "{warnings:?}");
    assert_eq!(attrs(&saved_drawing(&again).0, "cNvPr", "name"), ["Group 2", "Box 3"]);
}

#[test]
fn links_in_a_group_keep_their_targets() {
    let link = |id: u32, rel: &str| {
        // The prefix means something else where a later element declares it anew.
        let props = format!(
            r#"<xdr:cNvPr id="{id}" name="Box {id}"><a:hlinkClick xmlns:r="{NS_R}" r:id="{rel}"/><a:extLst><a:ext uri="later"><r:mark xmlns:r="{NS_LATER}" r:value="on"/></a:ext></a:extLst></xdr:cNvPr>"#
        );
        shape(id, "go").replace(&format!(r#"<xdr:cNvPr id="{id}" name="Box {id}"/>"#), &props)
    };
    let body = anchor(2, &group(2, &[link(3, "rId1"), link(4, "rId&#50;"), link(5, ""), frame(6)].concat()));
    let cell = ("rId1", "hyperlink", "#Data!A1");
    let rels = [cell, ("rId2", "hyperlink", "https://example.com/plan"), PLOT];
    let in_chart = [("xl/charts/_rels/chart1.xml.rels", relationships(&[cell]))];
    let (saved, warnings) = resaved(&with_parts(&package("officeDocument", &drawing("", &body), &rels), &in_chart));
    assert!(warnings.iter().any(|w| w.contains(KEPT)), "{warnings:?}");
    let mut p = Package::open(&saved).unwrap();
    let written = p.read_xml("xl/drawings/_rels/drawing1.xml.rels").unwrap().unwrap();
    let links: Vec<_> = attrs(&saved_drawing(&saved).0, "hlinkClick", "id")
        .iter()
        .map(|id| written.kids("Relationship").find(|r| r.attr("Id") == Some(id)).map(|r| (r.attr("Target").unwrap(), r.attr("TargetMode"))))
        .collect();
    assert_eq!(links, [Some(("#Data!A1", None)), Some(("https://example.com/plan", Some("External"))), None]);
    assert_eq!(attrs(&saved_drawing(&saved).0, "mark", "value"), ["on"; 3]);
    let of_chart = p.names().into_iter().find(|n| n.starts_with("xl/charts/_rels/")).expect("the chart has relationships");
    assert_eq!(attrs(&p.read_xml(&of_chart).unwrap().unwrap(), "Relationship", "Target"), ["#Data!A1"]);
}

#[test]
fn a_group_gets_the_room_that_other_kept_content_leaves() {
    let body = [anchor(2, &group(2, &frame(3))), anchor(20, &frame(4))].concat();
    let of_workbook = relationships(&[("rId1", "worksheet", "worksheets/sheet1.xml"), ("rId2", "customXml", "../customXml/item1.xml")]);
    let plan = "<plan/>";
    let more = [("xl/_rels/workbook.xml.rels", of_workbook), ("customXml/item1.xml", plan.into())];
    let source = with_parts(&package("officeDocument", &drawing("", &body), &[PLOT]), &more);
    let kept = |total: usize| {
        let (wb, _) = read_with_room(&source, total, MAX_KEPT_PARTS);
        let p = wb.sheet(0).unwrap().preserved.clone().unwrap();
        let group = p.drawing.as_ref().map(|d| d.byte_len() + d.elements[0].xml.len());
        (group, p.charts.len(), wb.preserved.as_ref().map_or(0, |p| p.parts.len()))
    };
    let (group, ..) = kept(MAX_KEPT_TOTAL);
    let all = group.unwrap() + CHART.len() + plan.len();
    assert_eq!(kept(all), (group, 1, 1));
    assert_eq!(kept(all - 1), (None, 1, 1));
}

#[test]
fn a_skipped_group_uses_up_no_room() {
    // The first group has a picture that is missing after the one that both have.
    let skipped = group(2, &[picture(3, "rId7"), picture(4, "rId8")].concat());
    let second = group(5, &[picture(6, "rId7"), shape(7, &"long ".repeat(200))].concat());
    let body = [anchor(2, &skipped), anchor(12, &second)].concat();
    let source = package("officeDocument", &drawing("", &body), &[LOGO, ("rId8", "image", "../media/none.png")]);
    let kept = |total: usize, parts: usize| {
        let (wb, _) = read_with_room(&source, total, parts);
        wb.sheet(0).unwrap().preserved.as_ref().and_then(|p| p.drawing.clone())
    };
    let group = kept(MAX_KEPT_TOTAL, MAX_KEPT_PARTS).unwrap();
    assert_eq!((group.elements.len(), group.parts.len()), (1, 1));
    // What the second group needs, to the byte: a slot for itself and one for the picture.
    let size = group.elements[0].xml.len() + PNG.len();
    assert_eq!(kept(size, 2), Some(group));
    assert_eq!(kept(size - 1, 2), None);
    assert_eq!(kept(size, 1), None);
}

#[test]
fn a_picture_grouped_on_several_sheets_is_read_and_written_once() {
    let source = package_with("officeDocument", &drawing("", &cover()), &[LOGO, PLOT], 3, PNG);
    // Room for the three groups with one picture and three charts, not for a second picture.
    let group = {
        let (wb, _) = read_xlsx(&source).unwrap();
        wb.sheet(0).unwrap().preserved.as_ref().unwrap().drawing.as_ref().unwrap().elements[0].xml.len()
    };
    let (wb, warnings) = read_with_room(&source, PNG.len() + 3 * (CHART.len() + group), MAX_KEPT_PARTS);
    assert_eq!(warnings.iter().filter(|w| w.contains(KEPT)).count(), 3, "{warnings:?}");

    let saved = write_xlsx(&wb).unwrap();
    let mut p = Package::open(&saved).unwrap();
    let pictures: Vec<_> = p.names().into_iter().filter(|n| n.starts_with("xl/media/")).collect();
    assert_eq!(pictures.len(), 1, "{pictures:?}");
    for i in 1..=3 {
        let rels = p.rels(&format!("xl/drawings/drawing{i}.xml")).unwrap();
        assert_eq!(rels.iter().find(|r| r.kind == "image").map(|r| &r.target), Some(&pictures[0]), "drawing {i}");
    }
    assert_eq!(p.read(&pictures[0]).unwrap().unwrap(), PNG);
}

#[test]
fn a_damaged_picture_in_a_group_does_not_keep_the_workbook_from_opening() {
    // Bytes that don't get fewer when they are packed.
    let noise: Vec<u8> = (0..4000u32).map(|i| (i.wrapping_mul(i).wrapping_mul(2_654_435_761) >> 19) as u8).collect();
    // More sheets than parts of the largest size fit into a package.
    let body = cover() + &anchor(30, &group(20, &frame(21)));
    let mut source = package_with("officeDocument", &drawing("", &body), &[LOGO, PLOT], 20, &noise);
    let start = source.windows(19).position(|w| w == b"xl/media/image1.png").unwrap() + 19;
    source[start + 1000..start + 1040].fill(0xff);
    let (wb, report) = read_xlsx(&source).expect("the sheets are fine");
    assert_eq!(wb.sheets.len(), 20);
    // The group without the picture is kept on each of them.
    assert_eq!([SKIPPED, KEPT].map(|what| report.warnings.iter().filter(|w| w.contains(what)).count()), [20, 20], "{:?}", report.warnings);
}
