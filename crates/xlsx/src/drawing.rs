//! DrawingML spreadsheet drawings (`xl/drawings/drawingN.xml`): anchors, pictures, shapes,
//! equations and chart frames.
//!
//! An equation is written as `mc:AlternateContent`: the `a14` choice is a text box holding the
//! equation as Office Math (`a14:m`), the fallback the same text box holding the LaTeX as plain
//! text. Both carry the source in `descr="gridcraft:latex:…"`, which wins on reading; without it,
//! Office Math in the subset `omml` reads is converted back to LaTeX.

use std::fmt::Write as _;

use craft_xlsx::{Anchor as CraftAnchor, Drawing as CraftDrawing, Item as CraftItem, Marker as CraftMarker, Placement as CraftPlacement};
use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS};
use gridcraft_model::{Anchor, AnchorMode, Color, Image, Shape, ShapeFormat, ShapeKind, ShapeTextAlign, ShapeTextAnchor, Sheet, Theme};

use crate::IoError;
use crate::read::Ctx;
use crate::tables::EMU_PER_PX;
use crate::xml::{El, esc, esc_attr};
use gridcraft_model::{Bevel3d, BevelPreset, Camera3d, LightRig3d, Rotation3d, Scene3d, Shape3d, Sp3d};

mod ink;
mod outline;

pub(crate) use outline::OutlineTheme;

// ---------------------------------------------------------------- reading

fn emu_px(v: Option<i64>) -> f32 {
    v.map(|e| (e as f64 / EMU_PER_PX).clamp(-1e7, 1e7) as f32).unwrap_or(0.0)
}

fn emu_to_px(v: i64) -> f32 {
    (v as f64 / EMU_PER_PX).clamp(-1e7, 1e7) as f32
}

pub(crate) fn marker(e: &El) -> (CellRef, f32, f32) {
    let num = |n: &str| e.child(n).and_then(|c| c.text.trim().parse::<i64>().ok());
    let col = num("col").unwrap_or(0).clamp(0, MAX_COLS as i64 - 1) as u32;
    let row = num("row").unwrap_or(0).clamp(0, MAX_ROWS as i64 - 1) as u32;
    (CellRef::new(row, col), emu_px(num("colOff")).max(0.0), emu_px(num("rowOff")).max(0.0))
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
        let obj_el = from_craft_el(&craft_a.object);
        let objs: Vec<&El> = match obj_el.name.as_str() {
            "AlternateContent" => obj_el
                .child("Choice")
                .filter(|c| {
                    c.child("graphicFrame").is_some()
                        || c.child("sp").and_then(|sp| sp.child("txBody")).and_then(crate::omml::equation_source).is_some()
                })
                .or_else(|| obj_el.child("Fallback"))
                .map(|c| c.children.iter().collect())
                .unwrap_or_default(),
            _ => vec![&obj_el],
        };
        for obj in objs {
            match obj.name.as_str() {
                "pic" => {
                    let Some(rid) = obj.path(&["blipFill", "blip"]).and_then(|b| b.attr("embed")) else { continue };
                    let Some(rel) = rels.iter().find(|r| r.id == rid && !r.external) else {
                        cx.warn("a linked (not embedded) picture was skipped");
                        continue;
                    };
                    let target = rel.target.clone();
                    let Some(data) = cx.pkg.read(&target)? else {
                        cx.warn(format!("missing picture {target}"));
                        continue;
                    };
                    let alt = obj.path(&["nvPicPr", "cNvPr"]).and_then(|c| c.attr("descr")).unwrap_or("").to_string();
                    let id = cx.next_object_id();
                    sheet.images.push(Image { id, anchor, data: data.into(), mime: mime_for(&target).to_string(), alt });
                }
                "graphicFrame" => {
                    let Some(gd) = obj.path(&["graphic", "graphicData"]) else { continue };
                    let uri = gd.attr("uri").unwrap_or("");
                    if let Some(rid) = gd.child("chart").and_then(|c| c.attr("id")) {
                        let Some(rel) = rels.iter().find(|r| r.id == rid) else {
                            cx.warn(format!("a chart without its chart part was skipped ({part}, object {n})"));
                            continue;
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
                                    ch.id = cx.next_object_id();
                                    ch.anchor = anchor;
                                    if !was_exceeded && cx.chart_budget.exceeded {
                                        cx.warn("cached chart points were dropped after the workbook's chart import budget was exceeded");
                                    }
                                    if !caches.is_empty() {
                                        cx.pivot_charts.push((ch.id, caches));
                                    }
                                    if !chartex {
                                        cx.chart_parts.push((ch.id, target.clone()));
                                    }
                                    sheet.charts.push(ch);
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
                }
                "sp" | "cxnSp" => {
                    if let Some(s) = read_shape(obj, anchor, cx.shape_outline_theme.as_ref()) {
                        let id = cx.next_object_id();
                        sheet.shapes.push(Shape { id, ..s });
                    }
                }
                "grpSp" => cx.warn(format!("grouped shapes are not supported and were skipped ({part}, object {n})")),
                _ => {}
            }
        }
    }
    Ok(())
}

fn read_shape(obj: &El, anchor: Anchor, theme: Option<&OutlineTheme>) -> Option<Shape> {
    let sp = obj.child("spPr")?;
    if let Some(shape) = ink::read(obj, anchor) {
        return Some(shape);
    }
    let prst = sp.child("prstGeom").and_then(|g| g.attr("prst")).unwrap_or("rect");
    let tx_box_attr = obj.path(&["nvSpPr", "cNvSpPr"]).and_then(|c| c.attr_bool("txBox"));
    let tx_box = tx_box_attr.unwrap_or(false);
    let ln = sp.child("ln");
    let arrow = ln.is_some_and(|l| l.child("tailEnd").or_else(|| l.child("headEnd")).is_some_and(|t| t.attr("type").is_some_and(|v| v != "none")));
    // WordArt: our marker, a text body with the non-warping text warp `textNoShape`, on a rectangle
    // that is a text box (as the writer saves it) or has no fill and no outline of its own (as
    // WordArt usually comes). `textNoShape` is the standard "no warp" value, so on an ordinary
    // shape (an ellipse, a filled rectangle) it, like any other warp, leaves the shape what its
    // geometry says.
    let none_fill = sp.child("noFill").is_some() && ln.is_none_or(|l| l.child("solidFill").is_none());
    // Excel's own WordArt (`AddTextEffect`) carries the 3-D format but no text warp; a 3-D text
    // shape with no fill of its own is the same object, so it reads back as WordArt too — but
    // only with text-effect evidence, a run outline or a transparent run fill, which Excel
    // writes for text effects and never for a plain box: a text box with a transparent shape
    // fill and a 3-D format is still a text box.
    let text_effect = obj.path(&["txBody"]).is_some_and(|tb| {
        tb.kids("p").any(|p| p.kids("r").any(|r| r.child("rPr").is_some_and(|rpr| rpr.child("ln").is_some() || rpr.child("noFill").is_some())))
    });
    // An empty WordArt has no run to carry the text-effect evidence; its display name is the
    // distinct marker this writer sets, which an ordinary rectangle does not claim.
    let named_wordart = obj.path(&["nvSpPr", "cNvPr"]).and_then(|c| c.attr("name")).is_some_and(|n| n.starts_with("WordArt"));
    // Our WordArt marker is the `textNoShape` warp on a rectangle; a filled WordArt whose
    // `txBox` the writer omitted stays WordArt only with text-effect evidence (`a:rPr` outline or
    // no fill), which Excel writes for text effects and never for a plain box. A plain rectangle
    // with a no-warp warp and 3-D format stays a rectangle.
    let no_warp = prst == "rect" && obj.path(&["txBody", "bodyPr", "prstTxWarp"]).is_some_and(|w| w.attr("prst") == Some("textNoShape"));
    // A run outline alone is not WordArt evidence: an ordinary filled rectangle with `textNoShape`,
    // `a:sp3d` and an authored run outline stays a rectangle. Excel's text effects have no shape
    // fill and this writer names every WordArt, so `none_fill` and `named_wordart` cover both
    // supported producers.
    let word_art = prst == "rect"
        && ((no_warp && (tx_box_attr == Some(true) || none_fill || named_wordart))
            // Excel's warp-less text effects: a run outline alone cannot tell a text box from
            // WordArt; Excel names the object, and this writer does too, so the display name is
            // the evidence. An ordinary outlined text box keeps its TextBox kind.
            || (none_fill && sp.child("sp3d").is_some() && text_effect && named_wordart));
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
    // The outline colour, no-line flag and width, resolving `style/lnRef` against the theme when
    // the shape has no explicit line paint.
    let outline = outline::read(ln, obj.path(&["style", "lnRef"]), theme);
    let text = tb.map(|tb| if has_math { math_body_text(tb) } else { body_text(tb) }).unwrap_or_default();
    let mut format = read_text_format(obj.child("txBody"));
    format.no_fill = sp.child("noFill").is_some();
    format.no_line = outline.no_line;
    format.line_width_pt = outline.width_pt;
    format.three_d = read_shape_3d(sp);
    format.tx_box = obj.path(&["nvSpPr", "cNvSpPr"]).and_then(|c| c.attr_bool("txBox"));
    if kind == ShapeKind::WordArt && format.three_d.is_some() && format.text_outline.is_none() {
        // A 3-D WordArt saved without a run outline had `outline: false`: the writer always emits
        // the generated one otherwise.
        format.outline_removed = true;
    }
    let rotation = sp
        .child("xfrm")
        .and_then(|x| x.attr("rot"))
        .and_then(|r| r.parse::<f64>().ok())
        .filter(|r| r.is_finite())
        .map_or(0.0, |r| ((r / 60000.0).rem_euclid(360.0)) as f32);
    Some(Shape { id: 0, kind, anchor, fill, line: outline.color, text, format, rotation, math: Default::default() })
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
    f.no_wrap = body.child("bodyPr").is_some_and(|b| b.attr("wrap") == Some("none"));
    let has_text_runs = body.kids("p").flat_map(|p| p.kids("r")).any(|r| r.kids("t").any(|t| !t.text.is_empty()));
    let text_run_rpr = body.kids("p").flat_map(|p| p.kids("r")).find(|r| r.kids("t").any(|t| !t.text.is_empty())).and_then(|r| r.child("rPr"));
    let any_run_rpr = body.kids("p").flat_map(|p| p.kids("r")).find_map(|r| r.child("rPr"));
    let end_rpr = body.kids("p").find_map(|p| p.child("endParaRPr"));
    // A text-bearing run (even whitespace) supplies the run formatting; an empty paragraph takes
    // the paragraph-end formatting, with the run's as the fallback.
    let rpr = if has_text_runs { text_run_rpr } else { end_rpr.or(any_run_rpr) };
    let marker = |r: &El, uri: &str| r.child("extLst").is_some_and(|e| e.kids("ext").any(|x| x.attr("uri") == Some(uri)));
    // Generated-outline provenance belongs to the formatting element that supplied the selected
    // outline: a later run's marker must not relabel an authored outline as generated.
    f.generated_outline = rpr.is_some_and(|r| marker(r, GENERATED_OUTLINE_URI));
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
    // The removal marker lives on whatever formatting element carried it; read it independently
    // from the selected run formatting so a whitespace run without `rPr` cannot discard an
    // `outline_removed` marker stored on the paragraph-end mark.
    for r in end_rpr.into_iter().chain(body.kids("p").flat_map(|p| p.kids("r")).filter_map(|r| r.child("rPr"))) {
        f.outline_removed |= marker(r, OUTLINE_REMOVED_URI);
    }
    f
}

/// The EMU in a point, as XLSX stores 3-D lengths (bevel size, extrusion and contour width).
const EMU_PER_PT: f64 = 12_700.0;

/// Extension URI marking a run's navy outline as generated for 3-D WordArt by this writer.
const GENERATED_OUTLINE_URI: &str = "{6E4C1B0A-5A7D-4D2E-9E6B-3F1C2A8D7E10}";
/// Extension URI marking an explicit WordArt outline removal (`wordArt.set outline:false`),
/// serialized even while 3-D is disabled so save/reopen does not re-enable the generated outline.
const OUTLINE_REMOVED_URI: &str = "{7B1D4E62-2C9A-4F83-A6D0-91E5C3B78F22}";

/// A shape's 3-D format from its `xdr:spPr` (`a:scene3d`/`a:sp3d`), or `None` when it has none.
fn read_shape_3d(sp: &El) -> Option<Shape3d> {
    let scene = sp.child("scene3d");
    let sp3d = sp.child("sp3d");
    if scene.is_none() && sp3d.is_none() {
        return None;
    }
    let mut format = sp3d.map(read_sp3d).unwrap_or_default();
    // An absent extrusionH is DrawingML's zero depth on import. Keeping `None` would make the
    // writer substitute its 6 pt default and add extrusion an unchanged save never had.
    if format.extrusion_height.is_none() {
        format.extrusion_height = Some(0.0);
    }
    Some(Shape3d { format, scene: scene.map(read_scene3d) })
}

fn read_rotation(e: &El) -> Rotation3d {
    let deg = |name: &str| e.attr(name).and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite()).map_or(0.0, |v| v / 60_000.0);
    Rotation3d { x: deg("lat"), y: deg("lon"), z: deg("rev") }
}

fn read_bevel(e: &El) -> Bevel3d {
    let pt = |name: &str| {
        // CT_Bevel's omitted w/h default is 76200 EMU (6 pt).
        e.attr(name).and_then(|v| v.trim().parse::<f64>().ok()).map(|v| (v / EMU_PER_PT) as f32).filter(|v| v.is_finite()).unwrap_or(6.0)
    };
    Bevel3d { width: pt("w"), height: pt("h"), preset: e.attr("prst").and_then(BevelPreset::from_xml).unwrap_or_default() }
}

fn read_sp3d(e: &El) -> Sp3d {
    // A non-finite coordinate (an overflowing extrusion height) would make print bounds infinite.
    let pt = |name: &str| e.attr(name).and_then(|v| v.trim().parse::<f64>().ok()).map(|v| (v / EMU_PER_PT) as f32).filter(|v| v.is_finite());
    Sp3d {
        bevel_top: e.child("bevelT").map(read_bevel),
        bevel_bottom: e.child("bevelB").map(read_bevel),
        material: e.attr("prstMaterial").map(str::trim).filter(|m| !m.is_empty()).map(str::to_string),
        extrusion_height: pt("extrusionH"),
        contour_width: pt("contourW"),
        z: pt("z"),
    }
}

fn read_camera(e: &El) -> Camera3d {
    Camera3d {
        preset: e.attr("prst").unwrap_or("orthographicFront").to_string(),
        // `fov` is an ST_FOVAngle (60000ths of a degree), `zoom` an ST_PositivePercentage
        // (100000 = 100%): the model holds degrees and a ratio, filtered finite like `read_sp3d`
        // and clamped to the command's accepted ranges.
        fov: e.attr("fov").and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite()).map(|v| (v / 60_000.0).clamp(0.0, 180.0)),
        zoom: e
            .attr("zoom")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| (v / 100_000.0).clamp(1e-5, 1000.0)),
        rotation: e.child("rot").map(read_rotation),
    }
}

fn read_light_rig(e: &El) -> LightRig3d {
    LightRig3d {
        rig: e.attr("rig").unwrap_or("threePt").to_string(),
        direction: e.attr("dir").unwrap_or("t").to_string(),
        rotation: e.child("rot").map(read_rotation),
    }
}

fn read_scene3d(e: &El) -> Scene3d {
    Scene3d {
        camera: e.child("camera").map(read_camera).unwrap_or_default(),
        light: e.child("lightRig").map(read_light_rig).unwrap_or_default(),
        // Keep only a complete, schema-valid backdrop: a partial/empty fragment would be
        // rejected by `shape.set3D` when the pane sends it back.
        backdrop: e.child("backdrop").and_then(backdrop_el_xml),
    }
}

/// Validates the parsed `a:backdrop` element itself (before canonical normalization drops or
/// reorders children) and returns its saved child fragment.
fn backdrop_el_xml(b: &El) -> Option<String> {
    if b.children.iter().any(|c| !matches!(c.name.as_str(), "anchor" | "norm" | "up" | "extLst")) {
        return None;
    }
    for (name, attrs) in [("anchor", ["x", "y", "z"]), ("norm", ["dx", "dy", "dz"]), ("up", ["dx", "dy", "dz"])] {
        if b.kids(name).count() != 1 {
            return None;
        }
        let child = b.child(name)?;
        if !child.children.is_empty() || child.attrs.len() != 3 {
            return None;
        }
        for attr in attrs {
            let coord = child.attr(attr)?.trim().parse::<i64>().ok()?;
            if !(-27_273_042_329_600..=27_273_042_316_900).contains(&coord) {
                return None;
            }
        }
        let mut seen = std::collections::HashSet::new();
        if !child.attrs.iter().all(|(k, _)| seen.insert(k.as_str())) {
            return None;
        }
    }
    Some(backdrop_xml(b))
}

/// A backdrop's children re-emitted for saving: the schema allows only `a:anchor`, `a:norm` and
/// `a:up` — the position and orientation an import carried — so that is what is kept. The parse
/// tree holds local names only, and anything else written unprefixed would not be valid
/// DrawingML, so it is dropped rather than mangled.
fn backdrop_xml(b: &El) -> String {
    let mut s = String::new();
    // CT_Backdrop requires anchor, norm, up in that order whichever order the input used.
    for name in ["anchor", "norm", "up"] {
        let Some(c) = b.child(name) else { continue };
        let attrs: String = c.attrs.iter().map(|(k, v)| format!(" {k}=\"{}\"", esc_attr(v))).collect();
        let _ = write!(s, "<a:{name}{attrs}/>");
    }
    s
}

/// Validates and normalizes the inner `a:backdrop` child XML (`a:anchor`, `a:norm`, `a:up`) that
/// the XLSX writer persists. Returns `None` for anything the writer would drop on save.
pub fn backdrop_fragment_xml(inner: &str) -> Option<String> {
    sanitize_backdrop(inner)
}

/// The backdrop XML a save may emit: re-parsed first, so only structure the parser accepts is
/// written back — a string a script put in the model is text, never markup.
fn sanitize_backdrop(inner: &str) -> Option<String> {
    let wrapped = format!("<a:scene3d><a:backdrop>{inner}</a:backdrop></a:scene3d>");
    // The lenient part parser drops duplicate attributes, so writing them back would emit
    // malformed DrawingML. Reject the string instead of silently repairing it.
    if crate::xml::has_duplicate_attributes(wrapped.as_bytes()) {
        return None;
    }
    let el = crate::xml::parse(wrapped.as_bytes()).ok()?;
    let backdrop = el.child("backdrop")?;
    // The schema needs anchor, norm and up as leaf elements: a partial backdrop, or one whose
    // required child would be dropped by the leaf filter, is invalid.
    for (name, attrs) in [("anchor", ["x", "y", "z"]), ("norm", ["dx", "dy", "dz"]), ("up", ["dx", "dy", "dz"])] {
        // A backdrop holds exactly one of each: writing a repeat back would be schema-invalid.
        if backdrop.kids(name).count() != 1 {
            return None;
        }
        let child = backdrop.child(name)?;
        if !child.children.is_empty() || child.attrs.len() != 3 {
            return None;
        }
        for attr in attrs {
            let value = child.attr(attr)?;
            let coord = value.trim().parse::<i64>().ok()?;
            if !(-27_273_042_329_600..=27_273_042_316_900).contains(&coord) {
                return None;
            }
        }
    }
    // The parser keeps local names only, so `x` and `q:x` become duplicate `x` attributes on
    // emission; validate the normalized names, not just the raw text.
    for c in &backdrop.children {
        let mut seen = std::collections::HashSet::new();
        if !c.attrs.iter().all(|(k, _)| seen.insert(k.as_str())) {
            return None;
        }
    }
    Some(backdrop_xml(backdrop))
}

/// Writes `a:scene3d` then `a:sp3d` in schema order inside a shape's `a:spPr`.
fn write_shape_3d(s: &mut String, td: &Shape3d) {
    if let Some(scene) = &td.scene {
        s.push_str(&scene3d_xml(scene));
    }
    s.push_str(&sp3d_xml(&td.format));
}

fn emu(v: f32) -> i64 {
    // DrawingML's 32-bit signed maximum; the f32 conversion can round past it.
    (f64::from(v) * EMU_PER_PT).round().clamp(0.0, 2_147_483_647.0) as i64
}

/// A signed coordinate (the 3-D `z`): DrawingML's `ST_Coordinate` is a 64-bit integer, so only
/// the `i64` range bounds it, not the 32-bit dimension limits.
fn emu_signed(v: f32) -> i64 {
    // ST_Shape3D z bounds: -27273042329600 ..= 27273042316900 EMU.
    (f64::from(v) * EMU_PER_PT).round().clamp(-27_273_042_329_600.0, 27_273_042_316_900.0) as i64
}

fn rotation_xml(r: &Rotation3d) -> String {
    // ST_SphereCoords: each axis in 60000ths of a degree, at least 0 and below 21_600_000 —
    // a negative or full-turn angle is written as its equivalent in-range value.
    let sphere = |deg: f64| -> i64 {
        let wrapped = if deg.is_finite() { deg.rem_euclid(360.0) } else { 0.0 };
        ((wrapped * 60_000.0).round() as i64).rem_euclid(21_600_000)
    };
    format!("<a:rot lat=\"{}\" lon=\"{}\" rev=\"{}\"/>", sphere(f64::from(r.x)), sphere(f64::from(r.y)), sphere(f64::from(r.z)))
}

fn bevel_xml(tag: &str, b: &Bevel3d) -> String {
    format!("<a:{tag} w=\"{}\" h=\"{}\" prst=\"{}\"/>", emu(b.width), emu(b.height), b.preset.xml())
}

fn sp3d_xml(f: &Sp3d) -> String {
    let mut attrs = String::new();
    if let Some(v) = f.z.filter(|v| v.is_finite()) {
        let _ = write!(attrs, " z=\"{}\"", emu_signed(v));
    }
    // The depth always travels: a 3-D shape renders at the 6 pt default when it holds none, and
    // an absent extrusionH is depth 0 to Excel, so writing the effective value keeps the file
    // saying what the renderers draw. An explicit 0 writes 0 and round-trips as no extrusion.
    let depth = f.extrusion_height.unwrap_or(6.0);
    if depth.is_finite() && depth >= 0.0 {
        let _ = write!(attrs, " extrusionH=\"{}\"", emu(depth));
    }
    if let Some(v) = f.contour_width.filter(|v| v.is_finite() && *v > 0.0) {
        let _ = write!(attrs, " contourW=\"{}\"", emu(v));
    }
    if let Some(m) = f.material.as_deref().filter(|m| !m.is_empty()) {
        let _ = write!(attrs, " prstMaterial=\"{}\"", esc_attr(m));
    }
    let mut s = format!("<a:sp3d{attrs}>");
    if let Some(b) = &f.bevel_top {
        s.push_str(&bevel_xml("bevelT", b));
    }
    if let Some(b) = &f.bevel_bottom {
        s.push_str(&bevel_xml("bevelB", b));
    }
    s.push_str("</a:sp3d>");
    s
}

fn scene3d_xml(s: &Scene3d) -> String {
    let mut x = String::from("<a:scene3d><a:camera");
    if !s.camera.preset.is_empty() {
        let _ = write!(x, " prst=\"{}\"", esc_attr(&s.camera.preset));
    }
    if let Some(fov) = s.camera.fov {
        // ST_FOVAngle: 60000ths of a degree, 0..10800000 (0..180°).
        let _ = write!(x, " fov=\"{}\"", (f64::from(fov) * 60_000.0).round().clamp(0.0, 10_800_000.0) as i64);
    }
    if let Some(zoom) = s.camera.zoom {
        // ST_PositivePercentage: 100000 = 100%.
        let _ = write!(x, " zoom=\"{}\"", (f64::from(zoom) * 100_000.0).round().max(1.0) as i64);
    }
    x.push('>');
    if let Some(r) = &s.camera.rotation {
        x.push_str(&rotation_xml(r));
    }
    x.push_str("</a:camera><a:lightRig");
    if !s.light.rig.is_empty() {
        let _ = write!(x, " rig=\"{}\"", esc_attr(&s.light.rig));
    }
    if !s.light.direction.is_empty() {
        let _ = write!(x, " dir=\"{}\"", esc_attr(&s.light.direction));
    }
    x.push('>');
    if let Some(r) = &s.light.rotation {
        x.push_str(&rotation_xml(r));
    }
    x.push_str("</a:lightRig>");
    if let Some(backdrop) = &s.backdrop {
        // The schema requires `anchor`, `norm` and `up` inside a backdrop, so an empty or
        // unsanitizable value is omitted rather than written as `<a:backdrop/>`.
        if let Some(inner) = sanitize_backdrop(backdrop).filter(|inner| !inner.is_empty()) {
            x.push_str("<a:backdrop>");
            x.push_str(&inner);
            x.push_str("</a:backdrop>");
        }
    }
    x.push_str("</a:scene3d>");
    x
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
fn write_equation(s: &mut String, sh: &Shape, id: usize, theme: &Theme) {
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
            xfrm(&sh.anchor, "a:xfrm")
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

fn xfrm(a: &Anchor, tag: &str) -> String {
    xfrm_rot(a, tag, 0.0)
}

/// `deg` is written as `rot`, in 60000ths of a degree.
fn xfrm_rot(a: &Anchor, tag: &str, deg: f32) -> String {
    let e = |v: f32| ((v.max(0.0) as f64) * EMU_PER_PX).round() as i64;
    let rot = (f64::from(deg.rem_euclid(360.0)) * 60000.0).round() as i64;
    let rot = if rot > 0 { format!(" rot=\"{rot}\"") } else { String::new() };
    format!("<{tag}{rot}><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{}\" cy=\"{}\"/></{tag}>", e(a.width), e(a.height))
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

/// The drawing part for a sheet's objects (relationship ids already assigned).
pub fn write_drawing(sheet: &Sheet, theme: &Theme, objs: &[Obj<'_>]) -> String {
    let mut items = Vec::with_capacity(objs.len());
    for (i, o) in objs.iter().enumerate() {
        let id = i + 2;
        match o {
            Obj::Image(img, rid) => {
                let placement = to_placement(sheet, &img.anchor);
                let mut anchor = CraftAnchor::picture(placement, id as u32, &format!("Picture {}", id - 1), &img.alt, rid);
                if let Some(ext) = anchor.object.child_mut("xdr:spPr").and_then(|sp| sp.child_mut("a:xfrm")).and_then(|x| x.child_mut("a:ext")) {
                    let e = |v: f32| ((v.max(0.0) as f64) * EMU_PER_PX).round() as i64;
                    ext.set_attr("cx", e(img.anchor.width));
                    ext.set_attr("cy", e(img.anchor.height));
                }
                items.push(CraftItem::Anchor(anchor));
            }
            Obj::Chart(ch, rid) if crate::chartex::is_chartex(ch.kind) => {
                let placement = to_placement(sheet, &ch.anchor);
                let (prefix, ns) = crate::chartex::requires(ch.kind);
                let xml = format!(
                    "<mc:AlternateContent xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"><mc:Choice xmlns:{prefix}=\"{ns}\" Requires=\"{prefix}\"><xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"{id}\" name=\"Chart {}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr>{}<a:graphic><a:graphicData uri=\"http://schemas.microsoft.com/office/drawing/2014/chartex\"><cx:chart xmlns:cx=\"http://schemas.microsoft.com/office/drawing/2014/chartex\" r:id=\"{rid}\"/></a:graphicData></a:graphic></xdr:graphicFrame></mc:Choice><mc:Fallback><xdr:sp macro=\"\" textlink=\"\"><xdr:nvSpPr><xdr:cNvPr id=\"0\" name=\"\"/><xdr:cNvSpPr><a:spLocks noTextEdit=\"1\"/></xdr:cNvSpPr></xdr:nvSpPr><xdr:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></xdr:spPr><xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang=\"en-US\"/><a:t>This chart type can't be shown by this application.</a:t></a:r></a:p></xdr:txBody></xdr:sp></mc:Fallback></mc:AlternateContent>",
                    id - 1,
                    xfrm(&ch.anchor, "xdr:xfrm"),
                    xfrm(&ch.anchor, "a:xfrm")
                );
                if let Some(object) = parse_craft_fragment(&xml) {
                    items.push(CraftItem::Anchor(CraftAnchor { placement, object, client_data: None }));
                }
            }
            Obj::Chart(ch, rid) => {
                let placement = to_placement(sheet, &ch.anchor);
                let mut anchor = CraftAnchor::chart(placement, id as u32, &format!("Chart {}", id - 1), rid);
                if let Some(ext) = anchor.object.child_mut("xdr:xfrm").and_then(|x| x.child_mut("a:ext")) {
                    let e = |v: f32| ((v.max(0.0) as f64) * EMU_PER_PX).round() as i64;
                    ext.set_attr("cx", e(ch.anchor.width));
                    ext.set_attr("cy", e(ch.anchor.height));
                }
                items.push(CraftItem::Anchor(anchor));
            }
            Obj::Shape(sh) if sh.kind == ShapeKind::Equation => {
                let placement = to_placement(sheet, &sh.anchor);
                let mut xml = String::new();
                write_equation(&mut xml, sh, id, theme);
                if let Some(object) = parse_craft_fragment(&xml) {
                    items.push(CraftItem::Anchor(CraftAnchor { placement, object, client_data: None }));
                }
            }
            Obj::Shape(sh) => {
                let placement = to_placement(sheet, &sh.anchor);
                let xml = if let Some(xml) = ink::write(sh, theme, id) {
                    xml
                } else {
                    let mut s = String::new();
                    write_plain_shape(&mut s, sh, id, theme);
                    s
                };
                if let Some(object) = parse_craft_fragment(&xml) {
                    items.push(CraftItem::Anchor(CraftAnchor { placement, object, client_data: None }));
                }
            }
        }
    }
    let dr = CraftDrawing { items, attrs: Vec::new() };
    String::from_utf8_lossy(&dr.to_xml()).into_owned()
}

fn write_plain_shape(s: &mut String, sh: &Shape, id: usize, theme: &Theme) {
    let prst = match sh.kind {
        ShapeKind::Rectangle => "rect",
        ShapeKind::RoundedRectangle => "roundRect",
        ShapeKind::Ellipse => "ellipse",
        ShapeKind::Triangle => "triangle",
        ShapeKind::Line | ShapeKind::Arrow => "line",
        // Equations are written by `write_equation`; this arm keeps the match whole.
        ShapeKind::TextBox | ShapeKind::WordArt | ShapeKind::Equation | ShapeKind::Icon | ShapeKind::Ink => "rect",
    };
    // An absent value must not turn an unfilled WordArt into a plain rectangle on reload; only
    // an explicit Some(false) selects the frame form. That false is written as `txBox="0"`,
    // because omitting it reopens as `None`, which both renderers read as a text frame.
    // The reader keeps an absent attribute as `None`; writing it back as `Some(true)` would turn
    // an imported WordArt frame into an explicit text box, so absence stays absent.
    let tx_attr = match sh.format.tx_box {
        Some(true) => " txBox=\"1\"",
        Some(false) => " txBox=\"0\"",
        // An unknown frame on a TextBox still names a text box on reopen; only an imported
        // WordArt's absence stays absent.
        None if sh.kind == ShapeKind::TextBox => " txBox=\"1\"",
        None => "",
    };
    // The object name is the WordArt evidence an empty body relies on; ordinary shapes keep the
    // generic name so they never claim it.
    let name = match sh.kind {
        ShapeKind::WordArt => format!("WordArt {}", id - 1),
        _ => format!("Shape {}", id - 1),
    };
    let _ = write!(
        s,
        "<xdr:sp macro=\"\" textlink=\"\"><xdr:nvSpPr><xdr:cNvPr id=\"{id}\" name=\"{name}\"/><xdr:cNvSpPr{}/></xdr:nvSpPr><xdr:spPr>{}<a:prstGeom prst=\"{prst}\"><a:avLst/></a:prstGeom>",
        tx_attr,
        xfrm_rot(&sh.anchor, "a:xfrm", sh.rotation)
    );
    if let Some(c) = srgb(&sh.fill, theme) {
        let _ = write!(s, "<a:solidFill>{c}</a:solidFill>");
    } else if sh.format.no_fill || sh.kind == ShapeKind::WordArt {
        // An explicit noFill keeps Excel from giving a 3-D WordArt a card.
        s.push_str("<a:noFill/>");
    }
    let line_c = srgb(&sh.line, theme);
    if sh.format.no_line {
        s.push_str("<a:ln><a:noFill/></a:ln>");
    } else if line_c.is_some() || sh.kind == ShapeKind::Arrow || sh.format.stroke_width_pt().is_some() {
        // Omitting `w` means zero (a device hairline) per MS-OI29500 20.1.2.2.24(e), so the
        // default outline writes 9525 (0.75 pt) as before; the reader maps it back to `None`.
        let default_emu = if matches!(sh.kind, ShapeKind::Line | ShapeKind::Arrow) { 19050.0 } else { 9525.0 };
        let width = sh.format.line_width_pt.map_or(default_emu, |w| (w.clamp(0.0, 1584.0) * 12700.0).round());
        let _ = write!(s, "<a:ln w=\"{width:.0}\">");
        match line_c {
            Some(c) => {
                let _ = write!(s, "<a:solidFill>{c}</a:solidFill>");
            }
            None if sh.kind == ShapeKind::Arrow => s.push_str("<a:solidFill><a:srgbClr val=\"000000\"/></a:solidFill>"),
            None => {}
        }
        if sh.kind == ShapeKind::Arrow {
            s.push_str("<a:tailEnd type=\"triangle\"/>");
        }
        s.push_str("</a:ln>");
    }
    if let Some(td) = &sh.format.three_d {
        write_shape_3d(s, td);
    }
    s.push_str("</xdr:spPr>");
    // A WordArt with no text still writes its body, which carries the WordArt marker.
    if !sh.text.is_empty() || sh.kind == ShapeKind::WordArt || sh.format.no_wrap {
        let f = &sh.format;
        let wrap = if f.no_wrap { "none" } else { "square" };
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
                "<xdr:txBody><a:bodyPr wrap=\"{wrap}\" rtlCol=\"0\"{anchor}><a:prstTxWarp prst=\"textNoShape\"><a:avLst/></a:prstTxWarp></a:bodyPr><a:lstStyle/>"
            );
        } else {
            let _ = write!(s, "<xdr:txBody><a:bodyPr wrap=\"{wrap}\" rtlCol=\"0\"{anchor}/><a:lstStyle/>");
        }
        let algn = match f.align {
            None => "",
            Some(ShapeTextAlign::Left) => " algn=\"l\"",
            Some(ShapeTextAlign::Center) => " algn=\"ctr\"",
            Some(ShapeTextAlign::Right) => " algn=\"r\"",
        };
        let rtl = if f.rtl { " rtl=\"1\"" } else { "" };
        let ppr = if algn.is_empty() && rtl.is_empty() { String::new() } else { format!("<a:pPr{algn}{rtl}/>") };
        let wordart_3d = sh.kind == ShapeKind::WordArt && f.three_d.is_some();
        let (rpr_attrs, rpr_body) = run_props(f, theme, wordart_3d);
        for line in sh.text.split('\n') {
            if line.is_empty() {
                if rpr_body.is_empty() {
                    let _ = write!(s, "<a:p>{ppr}<a:endParaRPr lang=\"en-US\"{rpr_attrs}/></a:p>");
                } else {
                    let _ = write!(s, "<a:p>{ppr}<a:endParaRPr lang=\"en-US\"{rpr_attrs}>{rpr_body}</a:endParaRPr></a:p>");
                }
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
fn run_props(f: &ShapeFormat, theme: &Theme, wordart_3d: bool) -> (String, String) {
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
    let generating_outline = wordart_3d && f.text_outline.is_none() && !f.outline_removed;
    // The provenance marker travels with an existing generated outline on later saves too.
    let marks_generated = wordart_3d && (generating_outline || f.generated_outline);
    let marks_removed = f.outline_removed;
    let effective_outline = generating_outline || f.text_outline.as_ref().is_some_and(|(c, _)| srgb(c, theme).is_some());
    if generating_outline {
        // Excel draws WordArt's 3-D form from the text outline: without one the shape's
        // `a:sp3d` has no letters to extrude and the text stays flat.
        body.push_str("<a:ln w=\"19050\"><a:solidFill><a:srgbClr val=\"1F3864\"/></a:solidFill></a:ln>");
    }
    if let Some((c, w)) = &f.text_outline
        && let Some(c) = srgb(c, theme)
    {
        let emu = (w.clamp(0.0, 100.0) * 12700.0).round() as u32;
        let _ = write!(body, "<a:ln w=\"{emu}\"><a:solidFill>{c}</a:solidFill></a:ln>");
    }
    if wordart_3d && effective_outline {
        // WordArt's 3-D form is the extruded text outline; an opaque text fill would hide it, so
        // the fill is transparent — alpha 0 rather than noFill when a colour was chosen, because
        // the reader takes the text colour from solidFill and a bare noFill would drop it.
        match f.text_color.as_ref().and_then(|c| srgb(c, theme)).as_deref().and_then(|c| c.strip_suffix("/>")) {
            Some(head) => {
                let _ = write!(body, "<a:solidFill>{head}><a:alpha val=\"0\"/></a:srgbClr></a:solidFill>");
            }
            None => body.push_str("<a:noFill/>"),
        }
    } else if let Some(c) = f.text_color.as_ref().and_then(|c| srgb(c, theme)) {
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
    if marks_generated || marks_removed {
        // Provenance/removal markers in a schema-valid extension slot, so a reopen can tell the
        // generated stroke from an authored outline and keep an explicit removal while flat.
        body.push_str("<a:extLst>");
        if marks_generated {
            let _ = write!(
                body,
                "<a:ext uri=\"{GENERATED_OUTLINE_URI}\"><a14:gcOutline xmlns:a14=\"http://schemas.microsoft.com/office/drawing/2010/main\"/></a:ext>"
            );
        }
        if marks_removed {
            let _ = write!(body, "<a:ext uri=\"{OUTLINE_REMOVED_URI}\"/>");
        }
        body.push_str("</a:extLst>");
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

#[cfg(test)]
mod outline_tests {
    use super::outline;
    use crate::xml::parse;
    use craft_drawingml::color::{ColorScheme, Rgba};
    use craft_drawingml::part::NoSource;

    fn el(s: &str) -> crate::xml::El {
        parse(s.as_bytes()).unwrap()
    }

    #[test]
    fn themed_outline_resolves_when_no_explicit_line_paint() {
        let theme_line = el(r#"<a:ln w="9525"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:ln>"#);
        let lines = vec![craft_drawingml::read::line(&mut NoSource, &crate::chart::to_craft_el(&theme_line))];
        let theme = outline::OutlineTheme { colors: ColorScheme::new("Office", [Rgba::rgb(0, 0, 0); 12]), lines };
        let reference = el(r#"<a:lnRef idx="1"><a:schemeClr val="accent1"/></a:lnRef>"#);
        let got = outline::read(None, Some(&reference), Some(&theme));
        assert_eq!(got.color, gridcraft_model::Color::Rgb(0xFF0000), "the theme line colour is resolved");
        assert!(!got.no_line);
        // An explicit line paint still wins over the reference.
        let explicit = el(r#"<a:ln><a:solidFill><a:srgbClr val="00FF00"/></a:solidFill></a:ln>"#);
        assert_eq!(outline::read(Some(&explicit), Some(&reference), Some(&theme)).color, gridcraft_model::Color::Rgb(0x00FF00));
    }
}
