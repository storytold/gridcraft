//! DrawingML spreadsheet drawings (`xl/drawings/drawingN.xml`): anchors, pictures, shapes,
//! equations and chart frames.
//!
//! An equation is written as `mc:AlternateContent`: the `a14` choice is a text box holding the
//! equation as Office Math (`a14:m`), the fallback the same text box holding the LaTeX as plain
//! text. Both carry the source in `descr="gridcraft:latex:…"`, which wins on reading; without it,
//! Office Math in the subset `omml` reads is converted back to LaTeX.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use craft_xlsx::{Anchor as CraftAnchor, Drawing as CraftDrawing, Item as CraftItem, Marker as CraftMarker, Placement as CraftPlacement};

use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS};
use gridcraft_model::{
    Anchor, AnchorMode, Color, DrawingGroup, DrawingRef, GroupFile, GroupFileMember, Image, MAX_GROUP_DEPTH, ObjectRect, Shape, ShapeFormat,
    ShapeKind, ShapeTextAlign, ShapeTextAnchor, Sheet, Theme, rotates,
};

use crate::IoError;
use crate::package::Rel;
use crate::read::Ctx;
use crate::tables::EMU_PER_PX;
use crate::xml::{El, esc, esc_attr};

mod ink;

// ---------------------------------------------------------------- reading

fn emu_px(v: Option<i64>) -> f32 {
    v.map(|e| (e as f64 / EMU_PER_PX).clamp(-1e7, 1e7) as f32).unwrap_or(0.0)
}

pub(crate) fn marker(e: &El) -> (CellRef, f32, f32) {
    let num = |n: &str| e.child(n).and_then(|c| c.text.trim().parse::<i64>().ok());
    let col = num("col").unwrap_or(0).clamp(0, MAX_COLS as i64 - 1) as u32;
    let row = num("row").unwrap_or(0).clamp(0, MAX_ROWS as i64 - 1) as u32;
    (CellRef::new(row, col), emu_px(num("colOff")).max(0.0), emu_px(num("rowOff")).max(0.0))
}

fn emu_to_px(v: i64) -> f32 {
    (v as f64 / EMU_PER_PX).clamp(-1e7, 1e7) as f32
}

fn craft_marker(m: CraftMarker) -> (CellRef, f32, f32) {
    let col = m.col.min(MAX_COLS - 1);
    let row = m.row.min(MAX_ROWS - 1);
    (CellRef::new(row, col), emu_to_px(m.col_off).max(0.0), emu_to_px(m.row_off).max(0.0))
}

fn placement_to_anchor(p: &CraftPlacement, sheet: &Sheet) -> Anchor {
    match p {
        CraftPlacement::TwoCell { from, to, edit_as } => {
            let (cell, dx, dy) = craft_marker(*from);
            let (to, tdx, tdy) = craft_marker(*to);
            let x1 = sheet.col_left(cell.col) + dx as f64;
            let y1 = sheet.row_top(cell.row) + dy as f64;
            let x2 = sheet.col_left(to.col) + tdx as f64;
            let y2 = sheet.row_top(to.row) + tdy as f64;
            let mode = match edit_as.as_deref() {
                Some("absolute") => AnchorMode::Absolute,
                Some("oneCell") => AnchorMode::MoveOnly,
                _ => AnchorMode::MoveAndSize,
            };
            Anchor { cell, dx, dy, width: (x2 - x1).max(0.0) as f32, height: (y2 - y1).max(0.0) as f32, mode }
        }
        CraftPlacement::OneCell { from, cx, cy } => {
            let (cell, dx, dy) = craft_marker(*from);
            Anchor { cell, dx, dy, width: emu_to_px(*cx).max(0.0), height: emu_to_px(*cy).max(0.0), mode: AnchorMode::MoveOnly }
        }
        CraftPlacement::Absolute { x, y, cx, cy } => {
            let x = emu_to_px(*x).max(0.0) as f64;
            let y = emu_to_px(*y).max(0.0) as f64;
            let col = sheet.col_at(x);
            let row = sheet.row_at(y);
            Anchor {
                cell: CellRef::new(row, col),
                dx: (x - sheet.col_left(col)).max(0.0) as f32,
                dy: (y - sheet.row_top(row)).max(0.0) as f32,
                width: emu_to_px(*cx).max(0.0),
                height: emu_to_px(*cy).max(0.0),
                mode: AnchorMode::Absolute,
            }
        }
    }
}

fn from_craft_el(e: &craft_xml::El) -> El {
    let name = e.name.split_once(':').map_or(e.name.as_str(), |(_, local)| local).to_string();
    let attrs = e.attrs.iter().map(|(k, v)| (k.split_once(':').map_or(k.as_str(), |(_, local)| local).to_string(), v.clone())).collect();
    let mut children = Vec::new();
    let mut text = String::new();
    for node in &e.children {
        match node {
            craft_xml::Node::El(c) => children.push(from_craft_el(c)),
            craft_xml::Node::Text(t) | craft_xml::Node::CData(t) => text.push_str(t),
            craft_xml::Node::Pi { .. } | craft_xml::Node::Comment(_) => {}
        }
    }
    El { name, attrs, children, text, ..El::default() }
}

/// Colour of a DrawingML colour choice inside `e` (e.g. a `solidFill`).
pub fn dml_color(e: &El) -> Option<Color> {
    if let Some(c) = e.child("srgbClr").and_then(|c| c.attr("val")) {
        return Color::from_hex(c);
    }
    if let Some(c) = e.child("sysClr").and_then(|c| c.attr("lastClr")) {
        return Color::from_hex(c);
    }
    if let Some(c) = e.child("schemeClr").and_then(|c| c.attr("val")) {
        let i = match c {
            "bg1" | "lt1" => 0,
            "tx1" | "dk1" => 1,
            "bg2" | "lt2" => 2,
            "tx2" | "dk2" => 3,
            "accent1" => 4,
            "accent2" => 5,
            "accent3" => 6,
            "accent4" => 7,
            "accent5" => 8,
            "accent6" => 9,
            "hlink" => 10,
            "folHlink" => 11,
            _ => return None,
        };
        return Some(Color::Theme(i, 0));
    }
    None
}

fn mime_for(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jpe" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "svg" => "image/svg+xml",
        "emf" => "image/x-emf",
        "wmf" => "image/x-wmf",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    }
}

/// Where a drawing object goes: the model anchor pictures, charts and shapes take, the pixel box
/// a group lays its children out in, and the enclosing space's scale (pixels per EMU) and flips.
#[derive(Clone, Copy)]
struct Place {
    anchor: Anchor,
    rect: ObjectRect,
    scale: (f64, f64),
    flip: (bool, bool),
}

/// An object's own transform (`a:xfrm`) inside a group: frames carry it directly, groups in
/// `grpSpPr`, pictures and shapes in `spPr`.
fn obj_xfrm(obj: &El) -> Option<&El> {
    match obj.name.as_str() {
        "graphicFrame" => obj.child("xfrm"),
        "grpSp" => obj.path(&["grpSpPr", "xfrm"]),
        _ => obj.path(&["spPr", "xfrm"]),
    }
}

/// A point (`off`/`chOff`, attributes `x`/`y`) or size (`ext`/`chExt`, `cx`/`cy`) of an `a:xfrm`,
/// in EMUs.
fn xfrm_pair(xf: Option<&El>, name: &str, a: &str, b: &str) -> Option<(f64, f64)> {
    let e = xf?.child(name)?;
    Some((e.attr_i64(a).unwrap_or(0) as f64, e.attr_i64(b).unwrap_or(0) as f64))
}

/// The flips (`flipH`, `flipV`) of an `a:xfrm`.
fn xfrm_flip(xf: Option<&El>) -> (bool, bool) {
    xf.map_or((false, false), |x| (x.flag("flipH", false), x.flag("flipV", false)))
}

/// The rotation (`rot`, 60000ths of a degree) of an `a:xfrm`.
fn xfrm_rot(xf: Option<&El>) -> i64 {
    xf.and_then(|x| x.attr_i64("rot")).unwrap_or(0)
}

/// Whether a rotation turns an object about a quarter (45° up to 135°, or 225° up to 315°):
/// Excel then measures it, when sizing its group, by its box swapped about its centre.
fn quarter_turn(rot: i64) -> bool {
    let r = rot.rem_euclid(21_600_000);
    (2_700_000..8_100_000).contains(&r) || (13_500_000..18_900_000).contains(&r)
}

/// The map from a group's child coordinate space (EMUs) onto its on-sheet box: the child box
/// `chOff`/`chExt` of the group's `a:xfrm` fills `rect`, each axis on its own. An axis without a
/// usable child extent takes its scale from the group's `ext`, and failing that (a group of
/// horizontal or vertical lines) from the enclosing space. Children are mirrored about `rect` on
/// the axes the group or an enclosing group flips (ECMA-376 §20.1.7.5).
struct GroupMap {
    rect: ObjectRect,
    origin: (f64, f64),
    scale: (f64, f64),
    flip: (bool, bool),
}

impl GroupMap {
    fn new(xf: Option<&El>, place: Place) -> GroupMap {
        let rect = place.rect;
        let ext = xfrm_pair(xf, "ext", "cx", "cy");
        let ch_ext = xfrm_pair(xf, "chExt", "cx", "cy");
        let origin = xfrm_pair(xf, "chOff", "x", "y").or_else(|| xfrm_pair(xf, "off", "x", "y")).unwrap_or((0.0, 0.0));
        let axis = |len: f64, ch: Option<f64>, ext: Option<f64>, parent: f64| match (ch, ext) {
            (Some(c), _) if c > 0.0 && len > 0.0 => len / c,
            (_, Some(e)) if e > 0.0 => len / e,
            _ => parent,
        };
        let scale =
            (axis(rect.w, ch_ext.map(|s| s.0), ext.map(|s| s.0), place.scale.0), axis(rect.h, ch_ext.map(|s| s.1), ext.map(|s| s.1), place.scale.1));
        let own = xfrm_flip(xf);
        GroupMap { rect, origin, scale, flip: (place.flip.0 != own.0, place.flip.1 != own.1) }
    }

    /// The on-sheet box of a child with transform `xf`; a child without one fills the group. A
    /// child turned a quarter (`turned`) is placed at its turned box: its box swapped about its
    /// centre in the child space, as Excel sizes groups by it.
    fn child(&self, xf: Option<&El>, turned: bool) -> ObjectRect {
        let (Some(mut off), Some(mut ext)) = (xfrm_pair(xf, "off", "x", "y"), xfrm_pair(xf, "ext", "cx", "cy")) else { return self.rect };
        if turned {
            off = (off.0 + (ext.0 - ext.1) / 2.0, off.1 + (ext.1 - ext.0) / 2.0);
            ext = (ext.1, ext.0);
        }
        let mut r = ObjectRect {
            x: self.rect.x + (off.0 - self.origin.0) * self.scale.0,
            y: self.rect.y + (off.1 - self.origin.1) * self.scale.1,
            w: ext.0.max(0.0) * self.scale.0,
            h: ext.1.max(0.0) * self.scale.1,
        };
        if self.flip.0 {
            r.x = 2.0 * self.rect.x + self.rect.w - r.x - r.w;
        }
        if self.flip.1 {
            r.y = 2.0 * self.rect.y + self.rect.h - r.y - r.h;
        }
        r
    }

    /// The child box (offset and extent, EMUs) that the group's on-sheet box maps onto.
    fn child_box(&self) -> ((i64, i64), (i64, i64)) {
        let emu = |v: f64| if v.is_finite() { v.round().clamp(-1e15, 1e15) as i64 } else { 0 };
        ((emu(self.origin.0), emu(self.origin.1)), (emu(self.rect.w / self.scale.0), emu(self.rect.h / self.scale.1)))
    }
}

/// The objects among `children`, resolving markup compatibility to supported chart or equation
/// choices, or to the fallback.
fn drawing_objects(children: &[El]) -> impl Iterator<Item = &El> {
    children.iter().flat_map(|o| match o.name.as_str() {
        "AlternateContent" => o
            .child("Choice")
            .filter(|c| {
                // Office Math is taken only when the box holds one equation that
                // converts: otherwise the fallback (a picture or text from the writer)
                // keeps everything visible.
                c.child("graphicFrame").is_some() || c.child("sp").and_then(|sp| sp.child("txBody")).and_then(crate::omml::equation_source).is_some()
            })
            .or_else(|| o.child("Fallback"))
            .map_or(&[][..], |c| c.children.as_slice()),
        _ => std::slice::from_ref(o),
    })
}

pub fn read_drawing(cx: &mut Ctx<'_>, part: &str, sheet: &mut Sheet) -> Result<(), IoError> {
    let Some(bytes) = cx.pkg.read(part)? else {
        cx.warn(format!("missing part {part}"));
        return Ok(());
    };
    let opts = craft_xml::Options::canonical(&craft_xlsx::ns::CANONICAL).with_limits(craft_xml::Limits {
        max_input: crate::package::MAX_PART as usize,
        max_depth: crate::xml::MAX_DEPTH,
        max_nodes: crate::xml::MAX_XML_NODES,
        ..craft_xml::Limits::DEFAULT
    });
    let root = match opts.parse(&bytes) {
        Ok(r) => r,
        Err(e) if e.is_limit() => return Err(IoError::TooLarge(format!("{part}: {e}"))),
        Err(e) => {
            cx.warn(format!("skipped {part}: {e}"));
            return Ok(());
        }
    };
    let dr = CraftDrawing::read(&root);
    let rels = cx.pkg.rels(part)?;
    let mut anchors: Vec<&CraftAnchor> = Vec::new();
    let mut alt_anchors: Vec<CraftAnchor> = Vec::new();
    for item in &dr.items {
        match item {
            CraftItem::Anchor(a) => anchors.push(a),
            CraftItem::Other(e) if e.name == "mc:AlternateContent" => {
                alt_anchors.extend(CraftDrawing::alternate_anchors(e));
            }
            CraftItem::Other(_) => {}
        }
    }
    for (n, craft_a) in anchors.into_iter().chain(alt_anchors.iter()).enumerate() {
        let anchor = placement_to_anchor(&craft_a.placement, sheet);
        let n = n + 1;
        let px = 1.0 / EMU_PER_PX;
        let place = Place { anchor, rect: sheet.anchor_rect(&anchor), scale: (px, px), flip: (false, false) };
        let obj_el = from_craft_el(&craft_a.object);
        for obj in drawing_objects(std::slice::from_ref(&obj_el)) {
            read_object(cx, (part, n), &rels, sheet, obj, place, 0)?;
        }
    }
    Ok(())
}

/// Imports one drawing object at `place`, returning what it became. A group's children are laid
/// out through the group's child coordinate space (nested groups compose), keep the outer
/// anchor's mode and are listed, back to front, in a [`DrawingGroup`]; children that aren't
/// supported are dropped with their own warning.
fn read_object(
    cx: &mut Ctx<'_>,
    (part, n): (&str, usize),
    rels: &[Rel],
    sheet: &mut Sheet,
    obj: &El,
    place: Place,
    depth: usize,
) -> Result<Option<DrawingRef>, IoError> {
    let anchor = place.anchor;
    match obj.name.as_str() {
        "pic" => {
            let Some(rid) = obj.path(&["blipFill", "blip"]).and_then(|b| b.attr("embed")) else { return Ok(None) };
            let Some(rel) = rels.iter().find(|r| r.id == rid && !r.external) else {
                cx.warn("a linked (not embedded) picture was skipped");
                return Ok(None);
            };
            let target = rel.target.clone();
            let Some(data) = cx.pkg.read(&target)? else {
                cx.warn(format!("missing picture {target}"));
                return Ok(None);
            };
            let alt = obj.path(&["nvPicPr", "cNvPr"]).and_then(|c| c.attr("descr")).unwrap_or("").to_string();
            let id = cx.next_object_id();
            sheet.images.push(Image { id, anchor, data: data.into(), mime: mime_for(&target).to_string(), alt });
            Ok(Some(DrawingRef::Image(id)))
        }
        "graphicFrame" => {
            let Some(gd) = obj.path(&["graphic", "graphicData"]) else { return Ok(None) };
            let uri = gd.attr("uri").unwrap_or("");
            if let Some(rid) = gd.child("chart").and_then(|c| c.attr("id")) {
                let Some(rel) = rels.iter().find(|r| r.id == rid) else {
                    cx.warn(format!("a chart without its chart part was skipped ({part}, object {n})"));
                    return Ok(None);
                };
                let target = rel.target.clone();
                if let Some(cx_xml) = cx.optional_xml(&target)? {
                    let chartex = uri.contains("chartex");
                    let was_exceeded = cx.chart_budget.exceeded;
                    let read = if chartex {
                        crate::chartex::read_chartex(&cx_xml).map(|c| (c, Vec::new()))
                    } else {
                        crate::chart::read_chart_with_budget(&cx_xml, &mut cx.chart_budget)
                    };
                    match read {
                        Some((mut ch, caches)) => {
                            let id = cx.next_object_id();
                            ch.id = id;
                            ch.anchor = anchor;
                            if !was_exceeded && cx.chart_budget.exceeded {
                                cx.warn("cached chart points were dropped after the workbook's chart import budget was exceeded");
                            }
                            if !caches.is_empty() {
                                cx.pivot_charts.push((id, caches));
                            }
                            if !chartex {
                                cx.chart_parts.push((id, target));
                            }
                            sheet.charts.push(ch);
                            return Ok(Some(DrawingRef::Chart(id)));
                        }
                        None => cx.warn(format!("chart {target} has no supported plot and was skipped")),
                    }
                } else {
                    cx.warn(format!("chart {target} is missing from the package and was skipped ({part}, object {n})"));
                }
            } else if uri.contains("chartex") || uri.contains("chartEx") {
                cx.warn(format!("a histogram, waterfall, treemap… chart without its chart part was skipped ({part}, object {n})"));
            } else {
                cx.warn(format!("an embedded object (SmartArt, OLE…) was skipped ({part}, object {n})"));
            }
            Ok(None)
        }
        "sp" | "cxnSp" => {
            let Some(s) = read_shape(obj, anchor, depth > 0) else { return Ok(None) };
            let id = cx.next_object_id();
            sheet.shapes.push(Shape { id, ..s });
            Ok(Some(DrawingRef::Shape(id)))
        }
        "grpSp" => {
            if depth >= MAX_GROUP_DEPTH {
                cx.warn(format!("deeply nested grouped shapes were skipped ({part}, object {n})"));
                return Ok(None);
            }
            let id = cx.next_object_id();
            let xf = obj_xfrm(obj);
            let map = GroupMap::new(xf, place);
            let to_i64 = |p: Option<(f64, f64)>| p.map(|(x, y)| (x.round() as i64, y.round() as i64));
            let file_off = to_i64(xfrm_pair(xf, "off", "x", "y")).unwrap_or((0, 0));
            let file_ext = to_i64(xfrm_pair(xf, "ext", "cx", "cy")).unwrap_or((0, 0));
            let file_child_offset = to_i64(xfrm_pair(xf, "chOff", "x", "y"));
            let file_child_extent = to_i64(xfrm_pair(xf, "chExt", "cx", "cy"));
            let mut file_members = Vec::new();
            let mut file_complete = file_child_offset.is_some() && file_child_extent.is_some();
            let mut member_rotations = Vec::new();
            let mut members = Vec::new();
            for child in drawing_objects(&obj.children) {
                if !matches!(child.name.as_str(), "pic" | "graphicFrame" | "sp" | "cxnSp" | "grpSp" | "AlternateContent") {
                    continue;
                }
                let cxf = obj_xfrm(child);
                // A nested group's own rotation is kept on the group; its box isn't swapped.
                let rot = if child.name == "grpSp" { 0 } else { xfrm_rot(cxf) };
                let rect = map.child(cxf, quarter_turn(rot));
                let place = Place { anchor: sheet.rect_anchor(rect, anchor.mode), rect, scale: map.scale, flip: map.flip };
                let Some(m) = read_object(cx, (part, n), rels, sheet, child, place, depth + 1)? else {
                    file_complete = false;
                    continue;
                };
                if rot != 0 {
                    member_rotations.push((m, rot));
                }
                if let (Some(off), Some(ext)) = (to_i64(xfrm_pair(cxf, "off", "x", "y")), to_i64(xfrm_pair(cxf, "ext", "cx", "cy"))) {
                    file_members.push(GroupFileMember { reference: m, anchor: place.anchor, off, ext });
                } else {
                    file_complete = false;
                }
                members.push(m);
            }
            if members.is_empty() {
                return Ok(None);
            }
            let name = obj.path(&["nvGrpSpPr", "cNvPr"]).and_then(|c| c.attr("name")).unwrap_or("").to_string();
            let (child_offset, child_extent) = map.child_box();
            let flip = xfrm_flip(xf);
            let rotation = xfrm_rot(xf);
            if rotates(rotation) {
                cx.warn("a rotated group was laid out without its rotation");
            }
            if member_rotations.iter().any(|&(_, r)| rotates(r)) {
                cx.warn("a rotated picture or shape in a group is drawn without its rotation");
            }
            if flip.0 || flip.1 {
                cx.warn("a flipped group was laid out mirrored, but its pictures and shapes aren't drawn mirrored");
            }
            let file = GroupFile {
                anchor,
                off: file_off,
                ext: file_ext,
                child_offset: file_child_offset.unwrap_or(child_offset),
                child_extent: file_child_extent.unwrap_or(child_extent),
                complete: file_complete,
                flip,
                rotation,
                member_rotations: member_rotations.clone(),
                members: file_members,
            };
            sheet.groups.push(DrawingGroup {
                id,
                name,
                anchor,
                child_offset,
                child_extent,
                flip,
                rotation,
                member_rotations,
                members,
                file: Some(file),
            });
            Ok(Some(DrawingRef::Group(id)))
        }
        _ => Ok(None),
    }
}

/// A shape at `anchor`; `grouped` when it sits in a group, at its group's child-space transform.
fn read_shape(obj: &El, anchor: Anchor, grouped: bool) -> Option<Shape> {
    let sp = obj.child("spPr")?;
    if let Some(shape) = ink::read(obj, anchor, grouped) {
        return Some(shape);
    }
    let prst = sp.child("prstGeom").and_then(|g| g.attr("prst")).unwrap_or("rect");
    let tx_box = obj.path(&["nvSpPr", "cNvSpPr"]).is_some_and(|c| c.flag("txBox", false));
    let ln = sp.child("ln");
    let arrow = ln.is_some_and(|l| l.child("tailEnd").or_else(|| l.child("headEnd")).is_some_and(|t| t.attr("type").is_some_and(|v| v != "none")));
    // WordArt: our marker, a text body with the non-warping text warp `textNoShape`, on a rectangle
    // that is a text box (as the writer saves it) or has no fill and no outline of its own (as
    // WordArt usually comes). `textNoShape` is the standard "no warp" value, so on an ordinary
    // shape (an ellipse, a filled rectangle) it, like any other warp, leaves the shape what its
    // geometry says.
    let word_art = prst == "rect"
        && (tx_box || (sp.child("noFill").is_some() && ln.is_none_or(|l| l.child("solidFill").is_none())))
        && obj.path(&["txBody", "bodyPr", "prstTxWarp"]).is_some_and(|w| w.attr("prst") == Some("textNoShape"));
    let kind = match prst {
        _ if word_art => ShapeKind::WordArt,
        _ if tx_box => ShapeKind::TextBox,
        "roundRect" => ShapeKind::RoundedRectangle,
        "ellipse" => ShapeKind::Ellipse,
        "triangle" => ShapeKind::Triangle,
        "line" | "straightConnector1" if arrow => ShapeKind::Arrow,
        "line" | "straightConnector1" => ShapeKind::Line,
        "rightArrow" => ShapeKind::Arrow,
        _ => ShapeKind::Rectangle,
    };
    // An equation: GridCraft's own source while the marker in the description still matches the
    // body (another application that edits the Office Math, or the text of a box without Office
    // Math, leaves the description alone, as Excel does), else the Office Math converted back to
    // LaTeX. A box without Office Math whose text was edited is a text box with the edited text,
    // not the stale source, which the next save would write over the edit; as the marker joins
    // run text across paragraphs, such a box must also hold the paragraphs the writer wrote.
    let descr = obj.path(&["nvSpPr", "cNvPr"]).and_then(|c| c.attr("descr")).unwrap_or("");
    let tb = obj.child("txBody");
    let has_math = tb.is_some_and(|tb| crate::omml::find_math(tb, 0).is_some());
    // The description's source is GridCraft's own only while its marker matches; the saved frame
    // ink belongs to that body alone, not to Office Math another application rewrote.
    let mut own = false;
    let source = match (has_math, described_source(descr)) {
        (_, Some((marker, src))) if tb.is_some_and(|tb| crate::omml::body_marker(tb) == marker && (has_math || holds_written_text(tb, src))) => {
            own = true;
            Some(src.to_string())
        }
        (true, _) => tb.and_then(crate::omml::equation_source),
        (false, _) => None,
    };
    if let Some(text) = source {
        let ink = equation_ink(tb, &text, own, has_math);
        return Some(Shape {
            id: 0,
            kind: ShapeKind::Equation,
            anchor,
            fill: Color::Auto,
            line: ink,
            text,
            format: Default::default(),
            rotation: 0.0,
            math: Default::default(),
        });
    }
    let fill = sp.child("solidFill").and_then(dml_color).unwrap_or_default();
    let line = ln.and_then(|l| l.child("solidFill")).and_then(dml_color).unwrap_or_default();
    let text = tb.map(|tb| if has_math { math_body_text(tb) } else { body_text(tb) }).unwrap_or_default();
    let mut format = read_text_format(obj.child("txBody"));
    format.no_line = ln.is_some_and(|l| l.child("noFill").is_some());
    // The group puts a quarter-turned member at its turned box and keeps the original
    // rotation for export. Rotating that box again would distort the on-screen result.
    let rotation = if grouped {
        0.0
    } else {
        sp.child("xfrm")
            .and_then(|x| x.attr("rot"))
            .and_then(|r| r.parse::<f64>().ok())
            .filter(|r| r.is_finite())
            .map_or(0.0, |r| ((r / 60000.0).rem_euclid(360.0)) as f32)
    };
    Some(Shape { id: 0, kind, anchor, fill, line, text, format, rotation, math: Default::default() })
}

/// A shape's text formatting: vertical anchor (`a:bodyPr anchor`), the first paragraph's
/// alignment and direction (`a:pPr algn`, `rtl`) and the first run's properties (`a:rPr`: size,
/// bold, italic, fill, outline, `a:latin` typeface).
fn read_text_format(body: Option<&El>) -> ShapeFormat {
    let mut f = ShapeFormat::default();
    let Some(body) = body else { return f };
    f.anchor = body.child("bodyPr").and_then(|b| b.attr("anchor")).map(|a| match a {
        "ctr" => ShapeTextAnchor::Middle,
        "b" => ShapeTextAnchor::Bottom,
        _ => ShapeTextAnchor::Top,
    });
    let ppr = body.kids("p").next().and_then(|p| p.child("pPr"));
    f.align = ppr.and_then(|p| p.attr("algn")).map(|a| match a {
        "ctr" => ShapeTextAlign::Center,
        "r" => ShapeTextAlign::Right,
        _ => ShapeTextAlign::Left,
    });
    f.rtl = ppr.is_some_and(|p| p.flag("rtl", false));
    let rpr = body.kids("p").flat_map(|p| p.kids("r")).find_map(|r| r.child("rPr"));
    if let Some(r) = rpr {
        // `sz` is in hundredths of a point (100..=400000 in the schema).
        f.font_size = r.attr_f64("sz").filter(|v| v.is_finite()).map(|v| (v / 100.0).clamp(1.0, 4000.0) as f32);
        f.bold = r.flag("b", false);
        f.italic = r.flag("i", false);
        f.font = r.child("latin").and_then(|l| l.attr("typeface")).filter(|t| !t.is_empty() && !t.starts_with('+')).map(str::to_string);
        f.text_color = r.child("solidFill").and_then(dml_color);
        f.text_shadow = r.child("effectLst").and_then(|e| e.child("outerShdw")).and_then(dml_color);
        f.text_outline = r.child("ln").and_then(|l| {
            let c = l.child("solidFill").and_then(dml_color)?;
            // Width in EMU (12700 per point); Excel's default hairline is 0.75 pt.
            let w = l.attr_f64("w").filter(|w| w.is_finite()).map_or(0.75, |w| (w / 12700.0).clamp(0.0, 100.0)) as f32;
            Some((c, w))
        });
    }
    f
}

/// The `descr` prefix that carries an equation's LaTeX source, as
/// `gridcraft:latex:<marker>:<source>`: the marker is [`crate::omml::body_marker`] of the text
/// body written beside it, 16 hex digits.
const LATEX_DESCR: &str = "gridcraft:latex:";

/// The marker and source of a `gridcraft:latex:<marker>:<source>` description; `None` for any
/// other description, a malformed marker or a blank source.
fn described_source(descr: &str) -> Option<(&str, &str)> {
    let rest = descr.strip_prefix(LATEX_DESCR)?;
    let (marker, src) = (rest.get(..16)?, rest.get(17..)?);
    (rest.as_bytes().get(16) == Some(&b':') && marker.bytes().all(|b| b.is_ascii_hexdigit()) && !src.trim().is_empty()).then_some((marker, src))
}

/// The colour an equation's frame carries (its "ink": the colour of everything the source does
/// not colour itself). GridCraft saves it on its own Office Math paragraph's `a:endParaRPr`;
/// another writer's paragraph-end formatting is not that convention, so its first run's colour
/// stands in, as do the runs of a body without Office Math (one colour throughout: the plain-text
/// box of an equation outside the subset). The runs of GridCraft's own Office Math cannot stand
/// in when the source colours some of them (`{\color{green}a}+d` would read back green), so such
/// a source with no saved ink reads as Automatic, unless every run carries the same colour: that
/// is how earlier versions saved an explicit ink (on each run, with no paragraph-end fill).
fn equation_ink(tb: Option<&El>, source: &str, own: bool, has_math: bool) -> Color {
    let Some(tb) = tb else { return Color::default() };
    if own && has_math {
        if let Some(c) = tb.kids("p").find_map(|p| p.child("endParaRPr")).and_then(|e| e.child("solidFill")).and_then(dml_color) {
            return c;
        }
        if source.contains("\\color") || source.contains("\\textcolor") {
            return uniform_run_color(tb).unwrap_or_default();
        }
    }
    first_run_color(tb, 0).unwrap_or_default()
}

/// The colour every run under `e` carries, or `None` when there is no run, a run has no fill or
/// the runs differ.
fn uniform_run_color(e: &El) -> Option<Color> {
    let mut found: Option<Color> = None;
    let mut mixed = false;
    collect_run_colors(e, 0, &mut found, &mut mixed);
    if mixed { None } else { found }
}

fn collect_run_colors(e: &El, depth: usize, found: &mut Option<Color>, mixed: &mut bool) {
    if depth > 12 || *mixed {
        return;
    }
    if e.name == "rPr" {
        // Office Math's own run style (`m:rPr`: bold, plain, script) sits beside the DrawingML one
        // that carries the fill, and the parser drops the prefix that tells them apart
        if is_math_run_style(e) {
            return;
        }
        match (e.child("solidFill").and_then(dml_color), *found) {
            (None, _) => *mixed = true,
            (Some(c), None) => *found = Some(c),
            (Some(c), Some(f)) if c != f => *mixed = true,
            _ => {}
        }
        return;
    }
    for c in &e.children {
        collect_run_colors(c, depth + 1, found, mixed);
    }
}

/// Whether `e` is an Office Math `m:rPr` (only style children such as `m:sty`), not the DrawingML
/// `a:rPr` of the run, which holds the fill and the font.
fn is_math_run_style(e: &El) -> bool {
    const MATH_STYLE: [&str; 6] = ["nor", "sty", "scr", "lit", "aln", "brk"];
    !e.children.is_empty() && e.children.iter().all(|c| MATH_STYLE.contains(&c.name.as_str()))
}

/// The colour of the first run (DrawingML `rPr` with a fill) under `e`.
fn first_run_color(e: &El, depth: usize) -> Option<Color> {
    if depth > 12 {
        return None;
    }
    if e.name == "rPr"
        && let Some(c) = e.child("solidFill").and_then(dml_color)
    {
        return Some(c);
    }
    e.children.iter().find_map(|c| first_run_color(c, depth + 1))
}

// ---------------------------------------------------------------- writing

/// The size, in points, of the plain-text box that stands in for an equation.
const PLAIN_TEXT_PT: f32 = 11.0;

/// An equation shape (inside the anchor): Office Math with a plain-text fallback when the source
/// is in the subset OMML covers, else the plain-text box alone. Both carry the source.
fn write_equation(s: &mut String, sh: &Shape, id: usize, theme: &Theme, off: (i64, i64), ext: (i64, i64), rot: i64) {
    // The font size the equation is drawn at (it scales with its frame), in points.
    let size_pt = sh
        .math
        .get(&sh.text)
        .and_then(Result::ok)
        .map(|l| {
            let (w, h) = (l.width.max(0.01), l.total_height().max(0.01));
            ((sh.anchor.width - 8.0) / w).min((sh.anchor.height - 8.0) / h) * 72.0 / 96.0
        })
        .filter(|v| v.is_finite() && *v >= 1.0)
        .unwrap_or(11.0)
        .min(409.0);
    let fill = srgb(&sh.line, theme).map(|c| format!("<a:solidFill>{c}</a:solidFill>")).unwrap_or_default();
    let sz = (size_pt * 100.0).round() as u32;
    // Each box carries the marker of its own body beside the source in its description, the
    // Office Math box and the plain-text fallback alike; the reader takes the source only while
    // the body it reads still matches its marker.
    let tx = |body: &str| {
        format!(
            "<xdr:txBody><a:bodyPr wrap=\"none\" lIns=\"0\" tIns=\"0\" rIns=\"0\" bIns=\"0\" rtlCol=\"0\" anchor=\"ctr\" anchorCtr=\"1\"/><a:lstStyle/>{body}</xdr:txBody>"
        )
    };
    let marker = |tx: &str| crate::xml::parse(tx.as_bytes()).map(|e| crate::omml::body_marker(&e)).unwrap_or_else(|_| "0".repeat(16));
    let sp = |tx: &str, marker: &str| {
        format!(
            "<xdr:sp macro=\"\" textlink=\"\"><xdr:nvSpPr><xdr:cNvPr id=\"{id}\" name=\"Equation {}\" descr=\"{}\"/><xdr:cNvSpPr txBox=\"1\"/></xdr:nvSpPr><xdr:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/></xdr:spPr>{tx}</xdr:sp>",
            id - 1,
            esc_attr(&format!("{LATEX_DESCR}{marker}:{}", sh.text)),
            xfrm("a:xfrm", off, ext, rot)
        )
    };
    // The plain text is the LaTeX source, much wider than the typeset equation: at the equation's
    // size it would overflow the frame in Excel, so it uses a normal text size (11 pt, Excel's
    // default for a text box), smaller only when the frame itself is.
    let plain_sz = (size_pt.min(PLAIN_TEXT_PT) * 100.0).round() as u32;
    let plain = plain_paragraphs(&sh.text, &format!("<a:rPr lang=\"en-US\" sz=\"{plain_sz}\">{fill}</a:rPr>"));
    match gridcraft_math::to_omml(&sh.text, size_pt, sh.line.resolve(theme)) {
        Ok(omml) => {
            let math = format!(
                "<a:p><a:pPr algn=\"ctr\"/><a14:m><m:oMathPara xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\"><m:oMathParaPr><m:jc m:val=\"centerGroup\"/></m:oMathParaPr>{omml}</m:oMathPara></a14:m><a:endParaRPr lang=\"en-US\" sz=\"{sz}\">{fill}</a:endParaRPr></a:p>"
            );
            let _ = write!(
                s,
                "<mc:AlternateContent xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"><mc:Choice xmlns:a14=\"http://schemas.microsoft.com/office/drawing/2010/main\" Requires=\"a14\">{}</mc:Choice><mc:Fallback>{}</mc:Fallback></mc:AlternateContent>",
                sp(&tx(&math), &marker(&tx(&math))),
                sp(&tx(&plain), &marker(&tx(&plain)))
            );
        }
        Err(_) => s.push_str(&sp(&tx(&plain), &marker(&tx(&plain)))),
    }
}

/// The paragraphs of an equation's plain text, one per line of `text`, each a run with `rpr` as
/// its properties: the fallback body, and the body of an equation outside the Office Math subset.
fn plain_paragraphs(text: &str, rpr: &str) -> String {
    text.split('\n').map(|line| format!("<a:p><a:pPr algn=\"ctr\"/><a:r>{rpr}<a:t>{}</a:t></a:r></a:p>", esc(line))).collect()
}

/// The text of a text body: the runs of each paragraph, paragraphs joined with newlines.
fn body_text(tb: &El) -> String {
    tb.kids("p").map(|p| p.kids("r").filter_map(|r| r.child("t")).map(|t| t.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n")
}

/// A rejected Office Math box still needs its visible run text. Do not reinterpret
/// that text as LaTeX. Keep traversal and output bounded independently of conversion.
fn math_body_text(tb: &El) -> String {
    const MAX_BYTES: usize = 1 << 20;
    fn append(text: &str, out: &mut String) {
        let mut end = text.len().min(MAX_BYTES.saturating_sub(out.len()));
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        out.push_str(&text[..end]);
    }
    fn visit(e: &El, depth: usize, left: &mut usize, out: &mut String) {
        if depth > 64 || *left == 0 || out.len() >= MAX_BYTES {
            return;
        }
        *left -= 1;
        if e.name.ends_with("Pr") {
            return;
        }
        if e.name == "t" {
            append(&e.text, out);
        } else if e.name == "AlternateContent" {
            // Choice and fallback describe the same content, not two text runs.
            if let Some(c) = e.child("Fallback").or_else(|| e.child("Choice")) {
                visit(c, depth + 1, left, out);
            }
        } else {
            for child in &e.children {
                visit(child, depth + 1, left, out);
                if *left == 0 || out.len() >= MAX_BYTES {
                    break;
                }
            }
        }
    }
    let mut out = String::new();
    let mut left = 100_000;
    for (i, p) in tb.kids("p").enumerate() {
        if left == 0 || out.len() >= MAX_BYTES {
            break;
        }
        if i > 0 {
            append("\n", &mut out);
        }
        visit(p, 0, &mut left, &mut out);
    }
    out
}

/// Whether a body without Office Math still holds the text the writer wrote for `src`: the same
/// paragraphs, read back through the same parser. The marker joins run text across paragraphs,
/// so a paragraph split that changes no character passes it; the text does not.
fn holds_written_text(tb: &El, src: &str) -> bool {
    let written = format!("<xdr:txBody xmlns:xdr=\"x\" xmlns:a=\"a\">{}</xdr:txBody>", plain_paragraphs(src, ""));
    crate::xml::parse(written.as_bytes()).is_ok_and(|w| body_text(&w) == body_text(tb))
}

fn to_placement(sheet: &Sheet, a: &Anchor) -> CraftPlacement {
    let px = |v: f64| ((v.max(0.0)) * EMU_PER_PX).round() as i64;
    let x1 = sheet.col_left(a.cell.col) + a.dx as f64;
    let y1 = sheet.row_top(a.cell.row) + a.dy as f64;
    let x2 = x1 + a.width.max(0.0) as f64;
    let y2 = y1 + a.height.max(0.0) as f64;
    let tc = sheet.col_at(x2);
    let tr = sheet.row_at(y2);
    let tdx = x2 - sheet.col_left(tc);
    let tdy = y2 - sheet.row_top(tr);
    let edit_as = match a.mode {
        AnchorMode::MoveAndSize => None,
        AnchorMode::MoveOnly => Some("oneCell".to_string()),
        AnchorMode::Absolute => Some("absolute".to_string()),
    };
    CraftPlacement::TwoCell {
        from: CraftMarker { col: a.cell.col, col_off: px(a.dx as f64), row: a.cell.row, row_off: px(a.dy as f64) },
        to: CraftMarker { col: tc, col_off: px(tdx), row: tr, row_off: px(tdy) },
        edit_as,
    }
}

fn parse_craft_fragment(xml: &str) -> Option<craft_xml::El> {
    let opts = craft_xml::Options::default().with_limits(craft_xml::Limits {
        max_input: crate::package::MAX_PART as usize,
        max_depth: crate::xml::MAX_DEPTH,
        max_nodes: crate::xml::MAX_XML_NODES,
        ..craft_xml::Limits::DEFAULT
    });
    opts.parse(xml.as_bytes()).ok()
}

/// EMUs for a length or position in pixels.
fn emu(v: f64) -> i64 {
    if v.is_finite() { (v * EMU_PER_PX).round().clamp(-1e15, 1e15) as i64 } else { 0 }
}

/// An `a:xfrm`/`xdr:xfrm` with an offset and extent in EMUs and a rotation (omitted when 0).
fn xfrm(tag: &str, off: (i64, i64), ext: (i64, i64), rot: i64) -> String {
    let rot = if rot == 0 { String::new() } else { format!(" rot=\"{rot}\"") };
    format!("<{tag}{rot}><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></{tag}>", off.0, off.1, ext.0.max(0), ext.1.max(0))
}

pub fn srgb(c: &Color, theme: &Theme) -> Option<String> {
    let [r, g, b] = c.resolve(theme)?;
    Some(format!("<a:srgbClr val=\"{r:02X}{g:02X}{b:02X}\"/>"))
}

/// One drawing object to write.
pub enum Obj<'a> {
    Image(&'a Image, String),
    Chart(&'a gridcraft_model::Chart, String),
    Shape(&'a Shape),
}

impl Obj<'_> {
    fn anchor(&self) -> &Anchor {
        match self {
            Obj::Image(o, _) => &o.anchor,
            Obj::Chart(o, _) => &o.anchor,
            Obj::Shape(o) => &o.anchor,
        }
    }

    fn drawing_ref(&self) -> DrawingRef {
        match self {
            Obj::Image(o, _) => DrawingRef::Image(o.id),
            Obj::Chart(o, _) => DrawingRef::Chart(o.id),
            Obj::Shape(o) => DrawingRef::Shape(o.id),
        }
    }
}

/// How a group's members are written: mirrored about the group's box `b` on the flipped axes,
/// then the linear map from sheet pixels into the group's child coordinate space (EMUs).
struct ChildSpace {
    b: ObjectRect,
    flip: (bool, bool),
    origin_px: (f64, f64),
    origin_emu: (f64, f64),
    /// EMUs per pixel on each axis.
    factor: (f64, f64),
}

impl ChildSpace {
    /// The child space of group `g`, now spanning `b` and written at `off` in its parent's space,
    /// with members mirrored on the axes in `flip` (the group's and its parents' flips). The
    /// space the group was opened (or last moved) with is kept: its anchor box maps onto its
    /// child box. An axis without extent gets the group's own offset at 1:1.
    fn new(sheet: &Sheet, g: &DrawingGroup, b: ObjectRect, off: (i64, i64), flip: (bool, bool)) -> ChildSpace {
        let r0 = sheet.anchor_rect(&g.anchor);
        // Per axis: (sheet origin, child origin, EMUs per pixel).
        let axis = |start: f64, len: f64, start0: f64, len0: f64, ch_off: i64, span: i64, off: i64| {
            if len > 0.0 && len0 > 0.0 && span > 0 { (start0, ch_off as f64, span as f64 / len0) } else { (start, off as f64, EMU_PER_PX) }
        };
        let (x0, ex, fx) = axis(b.x, b.w, r0.x, r0.w, g.child_offset.0, g.child_extent.0, off.0);
        let (y0, ey, fy) = axis(b.y, b.h, r0.y, r0.h, g.child_offset.1, g.child_extent.1, off.1);
        ChildSpace { b, flip, origin_px: (x0, y0), origin_emu: (ex, ey), factor: (fx, fy) }
    }

    /// The offset and extent (EMUs) of a member with sheet box `r`. A member turned a quarter
    /// (`turned`) is placed at its turned box: its own box is that box swapped about its centre.
    fn place(&self, mut r: ObjectRect, turned: bool) -> ((i64, i64), (i64, i64)) {
        if self.flip.0 {
            r.x = 2.0 * self.b.x + self.b.w - r.x - r.w;
        }
        if self.flip.1 {
            r.y = 2.0 * self.b.y + self.b.h - r.y - r.h;
        }
        let (mut x, mut y) =
            (self.origin_emu.0 + (r.x - self.origin_px.0) * self.factor.0, self.origin_emu.1 + (r.y - self.origin_px.1) * self.factor.1);
        let (mut w, mut h) = (r.w * self.factor.0, r.h * self.factor.1);
        if turned {
            (x, y) = (x + (w - h) / 2.0, y + (h - w) / 2.0);
            (w, h) = (h, w);
        }
        let e = |v: f64| if v.is_finite() { v.round().clamp(-1e15, 1e15) as i64 } else { 0 };
        ((e(x), e(y)), (e(w), e(h)))
    }
}

/// A drawing part being written.
struct DrawingOut<'a> {
    sheet: &'a Sheet,
    theme: &'a Theme,
    objs: &'a [Obj<'a>],
    /// Where each object is in `objs` (the first, should ids repeat).
    index: HashMap<DrawingRef, usize>,
    /// The direct parent of each member, built once for the drawing write.
    member_parent: HashMap<DrawingRef, u32>,
    /// Objects already written, by index in `objs`, and groups already written: each goes out
    /// once.
    done: Vec<bool>,
    groups_done: HashSet<u32>,
    next_id: usize,
}

impl DrawingOut<'_> {
    fn outer_group(&self, r: DrawingRef) -> Option<u32> {
        let mut cur = *self.member_parent.get(&r)?;
        for _ in 0..MAX_GROUP_DEPTH {
            match self.member_parent.get(&DrawingRef::Group(cur)).copied() {
                Some(p) if p != cur => cur = p,
                _ => break,
            }
        }
        Some(cur)
    }

    fn take_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// A member's box; a group's is the box around its members that are written, except that a
    /// rotated group keeps its own box (it turns about the box's centre, so a box measured from
    /// fewer members, or from turned ones, would move them).
    fn rect(&self, r: DrawingRef) -> Option<ObjectRect> {
        let members =
            self.sheet.drawing_rect_with(r, &|o| self.index.get(&o).and_then(|&i| self.objs.get(i)).map(|o| self.sheet.anchor_rect(o.anchor())));
        match r {
            DrawingRef::Group(id) => match self.sheet.drawing_group(id) {
                Some(g) if g.rotated() => members.map(|_| self.sheet.anchor_rect(&g.anchor)),
                _ => members,
            },
            _ => members,
        }
    }
    fn member_anchor(&self, r: DrawingRef) -> Option<Anchor> {
        match r {
            DrawingRef::Group(id) => self.sheet.drawing_group(id).map(|g| g.anchor),
            _ => self.sheet.drawing_anchor(r),
        }
    }

    /// The transform group `g` was read with, while nothing it depends on has been edited.
    fn source<'g>(&self, g: &'g DrawingGroup) -> Option<&'g GroupFile> {
        let f = g.file.as_ref()?;
        if !f.complete
            || f.anchor != g.anchor
            || f.child_offset != g.child_offset
            || f.child_extent != g.child_extent
            || f.flip != g.flip
            || f.rotation != g.rotation
            || f.member_rotations != g.member_rotations
            || f.members.len() != g.members.len()
        {
            return None;
        }
        if f.members.iter().zip(&g.members).any(|(m, r)| m.reference != *r || self.member_anchor(*r) != Some(m.anchor)) {
            return None;
        }
        Some(f)
    }

    /// A `grpSp` for group `id` spanning `b`, at `off`/`ext` in its parent's space, with its
    /// members back to front in its own child space. `flip` is the axes enclosing groups flip.
    fn group(&mut self, id: u32, b: ObjectRect, off: (i64, i64), ext: (i64, i64), flip: (bool, bool), depth: usize) -> Option<craft_xml::El> {
        let sheet = self.sheet;
        let g = sheet.drawing_group(id)?;
        if depth >= MAX_GROUP_DEPTH || !self.groups_done.insert(id) {
            return None;
        }
        let flip = (flip.0 != g.flip.0, flip.1 != g.flip.1);
        let source = self.source(g);
        let source_b = source.map_or(b, |f| sheet.anchor_rect(&f.anchor));
        let space = ChildSpace::new(sheet, g, source_b, off, flip);
        let (group_off, group_ext, ch_off, ch_ext) = source.map_or_else(
            || {
                let (ch_off, ch_ext) = space.place(b, false);
                // An edited top-level group from a file keeps the file's scale from its child
                // space to the sheet: `ext` from the sheet's own pixel metrics can disagree with
                // the child space by the file's column widths, and Excel scales members by
                // `ext`/`chExt`. A pure move then writes the file's `ext` again.
                let scale =
                    |e: i64, ce: i64, ch: i64, fallback: i64| if ce > 0 { (ch as f64 * e as f64 / ce as f64).round() as i64 } else { fallback };
                let ext = match &g.file {
                    Some(f) if depth == 0 && f.child_extent == g.child_extent => {
                        (scale(f.ext.0, f.child_extent.0, ch_ext.0, ext.0), scale(f.ext.1, f.child_extent.1, ch_ext.1, ext.1))
                    }
                    _ => ext,
                };
                (off, ext, ch_off, ch_ext)
            },
            // A nested group is placed where its parent put it: from the source too when the
            // parent is unedited, or in the parent's recomputed child space when it isn't.
            |f| if depth == 0 { (f.off, f.ext, f.child_offset, f.child_extent) } else { (off, ext, f.child_offset, f.child_extent) },
        );
        let cid = self.take_id();
        let name =
            if g.name.is_empty() { std::borrow::Cow::Owned(format!("Group {}", cid - 1)) } else { std::borrow::Cow::Borrowed(g.name.as_str()) };
        use craft_xml::El;
        let point = |tag, (x, y)| El::new(tag).with_attr("x", x).with_attr("y", y);
        let size = |tag, (cx, cy): (i64, i64)| El::new(tag).with_attr("cx", cx.max(0)).with_attr("cy", cy.max(0));
        let mut xf = El::new("a:xfrm")
            .with_child(point("a:off", group_off))
            .with_child(size("a:ext", group_ext))
            .with_child(point("a:chOff", ch_off))
            .with_child(size("a:chExt", ch_ext));
        if g.rotation != 0 {
            xf.set_attr("rot", g.rotation);
        }
        if g.flip.0 {
            xf.set_attr("flipH", 1);
        }
        if g.flip.1 {
            xf.set_attr("flipV", 1);
        }
        let mut group = El::new("xdr:grpSp")
            .with_child(
                El::new("xdr:nvGrpSpPr")
                    .with_child(El::new("xdr:cNvPr").with_attr("id", cid).with_attr("name", name.as_ref()))
                    .with_child(El::new("xdr:cNvGrpSpPr")),
            )
            .with_child(El::new("xdr:grpSpPr").with_child(xf));
        for m in &g.members {
            let Some(r) = self.rect(*m) else { continue };
            let rot = g.member_rotations.iter().find(|(o, _)| o == m).map_or(0, |&(_, rot)| rot);
            // An edited nested group cannot retain its file box: its child box is recomputed
            // from its remaining members, so place it in the enclosing child space instead.
            let nested_unedited = match m {
                DrawingRef::Group(n) => sheet.drawing_group(*n).is_some_and(|ng| self.source(ng).is_some()),
                _ => true,
            };
            let (moff, mext) = source
                .filter(|_| nested_unedited)
                .and_then(|f| f.members.iter().find(|fm| fm.reference == *m).map(|fm| (fm.off, fm.ext)))
                .unwrap_or_else(|| {
                    // An unedited nested group keeps its own child space, which spans its source
                    // box rather than its members' box: place that box.
                    let r = match m {
                        DrawingRef::Group(n) => sheet.drawing_group(*n).and_then(|ng| self.source(ng)).map_or(r, |f| sheet.anchor_rect(&f.anchor)),
                        _ => r,
                    };
                    space.place(r, quarter_turn(rot))
                });
            let object = match m {
                DrawingRef::Group(n) => self.group(*n, r, moff, mext, flip, depth + 1),
                leaf => {
                    let Some(&i) = self.index.get(leaf) else { continue };
                    let (Some(o), Some(false)) = (self.objs.get(i), self.done.get(i).copied()) else { continue };
                    if let Some(d) = self.done.get_mut(i) {
                        *d = true;
                    }
                    let oid = self.take_id();
                    write_obj(self.theme, o, oid, moff, mext, rot)
                }
            };
            if let Some(object) = object {
                group.push(object);
            }
        }
        Some(group)
    }
}

/// The drawing part for a sheet's objects (relationship ids already assigned). A grouped object
/// goes out with its outermost group: one anchor holding the `grpSp`, written where the group's
/// first object comes in `objs`.
pub fn write_drawing(sheet: &Sheet, theme: &Theme, objs: &[Obj<'_>]) -> String {
    let mut member_parent = HashMap::new();
    for g in &sheet.groups {
        for member in &g.members {
            member_parent.entry(*member).or_insert(g.id);
        }
    }
    let mut index = HashMap::new();
    if !member_parent.is_empty() {
        for (i, o) in objs.iter().enumerate() {
            index.entry(o.drawing_ref()).or_insert(i);
        }
    }
    let done = if member_parent.is_empty() { Vec::new() } else { vec![false; objs.len()] };
    let mut out = DrawingOut { sheet, theme, objs, index, member_parent, done, groups_done: HashSet::new(), next_id: 2 };
    let mut items = Vec::with_capacity(objs.len());
    for (i, o) in objs.iter().enumerate() {
        if let Some(gid) = out.outer_group(o.drawing_ref())
            && !out.groups_done.contains(&gid)
            && let (Some(g), Some(b)) = (sheet.drawing_group(gid), out.rect(DrawingRef::Group(gid)))
        {
            let anchor = out.source(g).map_or_else(|| sheet.rect_anchor(b, g.anchor.mode), |f| f.anchor);
            if let Some(object) = out.group(gid, b, (emu(b.x), emu(b.y)), (emu(b.w), emu(b.h)), (false, false), 0) {
                items.push(CraftItem::Anchor(CraftAnchor { placement: to_placement(sheet, &anchor), object, client_data: None }));
            }
        }
        if out.done.get(i).copied().unwrap_or(false) {
            continue;
        }
        if let Some(d) = out.done.get_mut(i) {
            *d = true;
        }
        let a = o.anchor();
        let id = out.take_id();
        let rot = match o {
            Obj::Shape(sh) if !matches!(sh.kind, ShapeKind::Equation | ShapeKind::Ink) => {
                (f64::from(sh.rotation.rem_euclid(360.0)) * 60000.0).round() as i64
            }
            _ => 0,
        };
        let extent = |v: f32| (v.max(0.0) as f64 * EMU_PER_PX).round() as i64;
        if let Some(object) = write_obj(theme, o, id, (0, 0), (extent(a.width), extent(a.height)), rot) {
            items.push(CraftItem::Anchor(CraftAnchor { placement: to_placement(sheet, a), object, client_data: None }));
        }
    }
    let drawing = CraftDrawing { items, attrs: Vec::new() };
    String::from_utf8_lossy(&drawing.to_xml()).into_owned()
}

/// One object's element, with `cNvPr` id `id` and its transform at `off`/`ext` (EMUs), rotated
/// by `rot`.
fn write_obj(theme: &Theme, o: &Obj<'_>, id: usize, off: (i64, i64), ext: (i64, i64), rot: i64) -> Option<craft_xml::El> {
    // The shared picture/chart constructors return a whole anchor; here we use only the object
    // payload, which can be placed either in an anchor or in a group's child coordinate space.
    let placement = || CraftPlacement::OneCell { from: CraftMarker::default(), cx: ext.0, cy: ext.1 };
    let (mut object, xf) = match o {
        Obj::Image(img, rid) => {
            (CraftAnchor::picture(placement(), id as u32, &format!("Picture {}", id - 1), &img.alt, rid).object, &["xdr:spPr", "a:xfrm"][..])
        }
        Obj::Chart(ch, rid) if crate::chartex::is_chartex(ch.kind) => {
            // Chartex frames come with a fallback for readers that don't know them.
            let (prefix, ns) = crate::chartex::requires(ch.kind);
            return parse_craft_fragment(&format!(
                "<mc:AlternateContent xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"><mc:Choice xmlns:{prefix}=\"{ns}\" Requires=\"{prefix}\"><xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"{id}\" name=\"Chart {}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr>{}<a:graphic><a:graphicData uri=\"http://schemas.microsoft.com/office/drawing/2014/chartex\"><cx:chart xmlns:cx=\"http://schemas.microsoft.com/office/drawing/2014/chartex\" r:id=\"{rid}\"/></a:graphicData></a:graphic></xdr:graphicFrame></mc:Choice><mc:Fallback><xdr:sp macro=\"\" textlink=\"\"><xdr:nvSpPr><xdr:cNvPr id=\"0\" name=\"\"/><xdr:cNvSpPr><a:spLocks noTextEdit=\"1\"/></xdr:cNvSpPr></xdr:nvSpPr><xdr:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></xdr:spPr><xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"en-US\"/><a:t>This chart type can't be shown by this application.</a:t></a:r></a:p></xdr:txBody></xdr:sp></mc:Fallback></mc:AlternateContent>",
                id - 1,
                xfrm("xdr:xfrm", off, ext, rot),
                xfrm("a:xfrm", off, ext, rot)
            ));
        }
        Obj::Chart(_, rid) => (CraftAnchor::chart(placement(), id as u32, &format!("Chart {}", id - 1), rid).object, &["xdr:xfrm"][..]),
        Obj::Shape(sh) => {
            let mut xml = String::new();
            if sh.kind == ShapeKind::Equation {
                write_equation(&mut xml, sh, id, theme, off, ext, rot);
            } else if let Some(ink) = ink::write(sh, theme, id, off, ext, rot) {
                return parse_craft_fragment(&ink);
            } else {
                write_plain_shape(&mut xml, sh, id, theme, off, ext, rot);
            }
            return parse_craft_fragment(&xml);
        }
    };
    let xfrm = xf.iter().copied().try_fold(&mut object, |el, tag| el.child_mut(tag))?;
    if rot != 0 {
        xfrm.set_attr("rot", rot);
    }
    if let Some(o) = xfrm.child_mut("a:off") {
        o.set_attr("x", off.0);
        o.set_attr("y", off.1);
    }
    if let Some(e) = xfrm.child_mut("a:ext") {
        e.set_attr("cx", ext.0.max(0));
        e.set_attr("cy", ext.1.max(0));
    }
    Some(object)
}

fn write_plain_shape(s: &mut String, sh: &Shape, id: usize, theme: &Theme, off: (i64, i64), ext: (i64, i64), rot: i64) {
    let (prst, tx) = match sh.kind {
        ShapeKind::Rectangle => ("rect", false),
        ShapeKind::RoundedRectangle => ("roundRect", false),
        ShapeKind::Ellipse => ("ellipse", false),
        ShapeKind::Triangle => ("triangle", false),
        ShapeKind::Line | ShapeKind::Arrow => ("line", false),
        // Equations are written by `write_equation`; this arm keeps the match whole.
        ShapeKind::TextBox | ShapeKind::WordArt | ShapeKind::Equation => ("rect", true),
        ShapeKind::Icon | ShapeKind::Ink => ("rect", false),
    };
    let _ = write!(
        s,
        "<xdr:sp macro=\"\" textlink=\"\"><xdr:nvSpPr><xdr:cNvPr id=\"{id}\" name=\"Shape {}\"/><xdr:cNvSpPr{}/></xdr:nvSpPr><xdr:spPr>{}<a:prstGeom prst=\"{prst}\"><a:avLst/></a:prstGeom>",
        id - 1,
        if tx { " txBox=\"1\"" } else { "" },
        xfrm("a:xfrm", off, ext, rot)
    );
    if let Some(c) = srgb(&sh.fill, theme) {
        let _ = write!(s, "<a:solidFill>{c}</a:solidFill>");
    }
    let line_c = srgb(&sh.line, theme);
    if sh.format.no_line {
        s.push_str("<a:ln><a:noFill/></a:ln>");
    } else if line_c.is_some() || sh.kind == ShapeKind::Arrow {
        s.push_str("<a:ln w=\"9525\">");
        match line_c {
            Some(c) => {
                let _ = write!(s, "<a:solidFill>{c}</a:solidFill>");
            }
            None => s.push_str("<a:solidFill><a:srgbClr val=\"000000\"/></a:solidFill>"),
        }
        if sh.kind == ShapeKind::Arrow {
            s.push_str("<a:tailEnd type=\"triangle\"/>");
        }
        s.push_str("</a:ln>");
    }
    s.push_str("</xdr:spPr>");
    // A WordArt with no text still writes its body, which carries the WordArt marker.
    if !sh.text.is_empty() || sh.kind == ShapeKind::WordArt {
        let f = &sh.format;
        let anchor = match f.anchor {
            Some(ShapeTextAnchor::Top) => " anchor=\"t\"",
            Some(ShapeTextAnchor::Middle) => " anchor=\"ctr\"",
            Some(ShapeTextAnchor::Bottom) => " anchor=\"b\"",
            None if sh.kind == ShapeKind::TextBox => " anchor=\"t\"",
            None => "",
        };
        if sh.kind == ShapeKind::WordArt {
            // Our WordArt marker: a (non-warping) text warp, which the reader maps back to WordArt.
            let _ = write!(
                s,
                "<xdr:txBody><a:bodyPr wrap=\"square\" rtlCol=\"0\"{anchor}><a:prstTxWarp prst=\"textNoShape\"><a:avLst/></a:prstTxWarp></a:bodyPr><a:lstStyle/>"
            );
        } else {
            let _ = write!(s, "<xdr:txBody><a:bodyPr wrap=\"square\" rtlCol=\"0\"{anchor}/><a:lstStyle/>");
        }
        let algn = match f.align {
            None => "",
            Some(ShapeTextAlign::Left) => " algn=\"l\"",
            Some(ShapeTextAlign::Center) => " algn=\"ctr\"",
            Some(ShapeTextAlign::Right) => " algn=\"r\"",
        };
        let rtl = if f.rtl { " rtl=\"1\"" } else { "" };
        let ppr = if algn.is_empty() && rtl.is_empty() { String::new() } else { format!("<a:pPr{algn}{rtl}/>") };
        let (rpr_attrs, rpr_body) = run_props(f, theme);
        for line in sh.text.split('\n') {
            if line.is_empty() {
                let _ = write!(s, "<a:p>{ppr}<a:endParaRPr lang=\"en-US\"{rpr_attrs}/></a:p>");
            } else if rpr_body.is_empty() {
                let _ = write!(s, "<a:p>{ppr}<a:r><a:rPr lang=\"en-US\"{rpr_attrs}/><a:t>{}</a:t></a:r></a:p>", esc(line));
            } else {
                let _ = write!(s, "<a:p>{ppr}<a:r><a:rPr lang=\"en-US\"{rpr_attrs}>{rpr_body}</a:rPr><a:t>{}</a:t></a:r></a:p>", esc(line));
            }
        }
        s.push_str("</xdr:txBody>");
    }
    s.push_str("</xdr:sp>");
}

/// A text run's `a:rPr` attributes (size, bold, italic) and children in schema order (outline,
/// fill, typeface).
fn run_props(f: &ShapeFormat, theme: &Theme) -> (String, String) {
    let mut attrs = String::new();
    if let Some(sz) = f.font_size.filter(|v| v.is_finite()) {
        let _ = write!(attrs, " sz=\"{}\"", (sz.clamp(1.0, 4000.0) * 100.0).round() as u32);
    }
    if f.bold {
        attrs.push_str(" b=\"1\"");
    }
    if f.italic {
        attrs.push_str(" i=\"1\"");
    }
    let mut body = String::new();
    if let Some((c, w)) = &f.text_outline
        && let Some(c) = srgb(c, theme)
    {
        let emu = (w.clamp(0.0, 100.0) * 12700.0).round() as u32;
        let _ = write!(body, "<a:ln w=\"{emu}\"><a:solidFill>{c}</a:solidFill></a:ln>");
    }
    if let Some(c) = f.text_color.as_ref().and_then(|c| srgb(c, theme)) {
        let _ = write!(body, "<a:solidFill>{c}</a:solidFill>");
    }
    if let Some(c) = f.text_shadow.as_ref().and_then(|c| srgb(c, theme)) {
        let _ = write!(
            body,
            "<a:effectLst><a:outerShdw blurRad=\"38100\" dist=\"38100\" dir=\"2700000\" algn=\"tl\" rotWithShape=\"0\">{c}</a:outerShdw></a:effectLst>"
        );
    }
    if let Some(font) = &f.font {
        let _ = write!(body, "<a:latin typeface=\"{}\"/>", esc_attr(font));
    }
    (attrs, body)
}

/// File extension for an image MIME type.
pub fn image_ext(mime: &str, data: &[u8]) -> &'static str {
    match mime.to_ascii_lowercase().as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpeg",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        "image/svg+xml" => "svg",
        "image/x-emf" => "emf",
        "image/x-wmf" => "wmf",
        "image/webp" => "webp",
        _ => {
            if data.starts_with(b"\x89PNG") {
                "png"
            } else if data.starts_with(&[0xFF, 0xD8]) {
                "jpeg"
            } else if data.starts_with(b"GIF8") {
                "gif"
            } else {
                "png"
            }
        }
    }
}

pub fn image_content_type(ext: &str) -> &'static str {
    match ext {
        "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tiff" => "image/tiff",
        "svg" => "image/svg+xml",
        "emf" => "image/x-emf",
        "wmf" => "image/x-wmf",
        "webp" => "image/webp",
        _ => "image/png",
    }
}

#[cfg(test)]
mod math_fallback_tests {
    use super::*;

    #[test]
    fn fallback_uses_one_alternative_and_ignores_properties() {
        let tb = crate::xml::parse(br#"<txBody><p><rPr><t>hidden</t></rPr><r><t>before </t></r><AlternateContent><Choice><r><t>choice</t></r></Choice><Fallback><r><t>fallback</t></r></Fallback></AlternateContent><r><t> after</t></r></p><p><r><t>next</t></r></p></txBody>"#).unwrap();
        assert_eq!(math_body_text(&tb), "before fallback after\nnext");
    }

    #[test]
    fn fallback_output_cap_keeps_utf8_intact() {
        let xml = format!("<txBody><p><r><t>a{}</t></r></p></txBody>", "λ".repeat(1 << 19));
        let tb = crate::xml::parse(xml.as_bytes()).unwrap();
        let text = math_body_text(&tb);
        assert_eq!(text.len(), (1 << 20) - 1);
        assert!(text.starts_with('a') && text.ends_with('λ'));
    }
}
