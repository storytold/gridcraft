//! Floating objects on the sheet: charts (rendered by `gridcraft-chart` into primitives that
//! we paint with egui), pictures, shapes, equations, slicers and form controls (`form_controls.rs`).

use std::sync::Arc;

use egui::epaint::{PathShape, PathStroke};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, StrokeKind, pos2, vec2};
use gridcraft_chart::{ChartLabels, HAlign, Prim, VAlign};
use gridcraft_engine::model::{Anchor, ObjKind, ObjRef, ShapeKind, Sheet, Workbook};

use crate::SheetApp;
use crate::grid::Geo;
use crate::theme::{self, Tokens};

fn rgba(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

struct EguiMeasure<'a> {
    painter: &'a Painter,
    z: f32,
}

impl gridcraft_chart::Measure for EguiMeasure<'_> {
    fn text_width(&self, text: &str, size: f32, bold: bool) -> f32 {
        let font = if bold { theme::ui_bold(size * self.z) } else { theme::ui_font(size * self.z) };
        self.painter.layout_no_wrap(text.to_string(), font, Color32::BLACK).size().x / self.z.max(0.01)
    }
}

/// Paints `chart` (not necessarily on the sheet: the Recommended Charts preview) scaled to fit
/// `rect`.
pub fn paint_chart(p: &Painter, rect: Rect, wb: &Workbook, sheet: usize, chart: &gridcraft_engine::model::Chart) {
    let (w, h) = (chart.anchor.width.max(1.0), chart.anchor.height.max(1.0));
    let z = (rect.width() / w).min(rect.height() / h);
    if !(z.is_finite() && z > 0.0) {
        return;
    }
    let origin = rect.center() - vec2(w * z, h * z) / 2.0;
    let data = gridcraft_chart::resolve(wb, sheet, chart);
    let m = EguiMeasure { painter: p, z };
    let labels = ChartLabels { cumulative: crate::i18n::current(p.ctx()).tr("Cumulative %") };
    let prims = gridcraft_chart::render_with_labels(chart, &data, w, h, &m, &labels);
    paint_prims(&p.with_clip_rect(rect.intersect(p.clip_rect())), origin, &prims, z);
}

/// Paints chart primitives at `origin`, scaled by `z`.
pub fn paint_prims(p: &Painter, origin: Pos2, prims: &[Prim], z: f32) {
    let pt = |x: f32, y: f32| pos2(origin.x + x * z, origin.y + y * z);
    for prim in prims {
        match prim {
            Prim::Rect { x, y, w, h, fill, stroke, radius } => {
                let r = Rect::from_min_size(pt(*x, *y), vec2(w * z, h * z));
                if let Some(f) = fill {
                    p.rect_filled(r, radius * z, rgba(*f));
                }
                if let Some((c, wd)) = stroke {
                    p.rect_stroke(r, radius * z, Stroke::new(wd * z.max(0.5), rgba(*c)), StrokeKind::Inside);
                }
            }
            Prim::Line { pts, color, width, dash } => {
                let v: Vec<Pos2> = pts.iter().map(|q| pt(q[0], q[1])).collect();
                if v.len() < 2 {
                    continue;
                }
                if *dash {
                    p.extend(egui::Shape::dashed_line(&v, Stroke::new(width * z.max(0.5), rgba(*color)), 4.0 * z, 3.0 * z));
                } else {
                    p.add(PathShape::line(v, PathStroke::new(width * z.max(0.5), rgba(*color))));
                }
            }
            Prim::Polygon { pts, fill, stroke } => {
                let v: Vec<Pos2> = pts.iter().map(|q| pt(q[0], q[1])).collect();
                if v.len() < 3 {
                    continue;
                }
                // Polygons may be concave (areas): triangulate as a fan from the first point
                // when convex, else draw through a mesh of the closed path.
                let shape = PathShape { points: v.clone(), closed: true, fill: rgba(*fill), stroke: PathStroke::NONE };
                if is_convex(&v) {
                    p.add(shape);
                } else {
                    p.add(egui::Shape::mesh(area_mesh(&v, rgba(*fill))));
                }
                if let Some((c, w)) = stroke {
                    p.add(PathShape::closed_line(v, PathStroke::new(w * z.max(0.5), rgba(*c))));
                }
            }
            Prim::Wedge { cx, cy, r_outer, r_inner, a0, a1, fill, stroke } => {
                let c = pt(*cx, *cy);
                let steps = (((a1 - a0).abs() / 0.05).ceil() as usize).clamp(2, 400);
                let at = |a: f32, r: f32| pos2(c.x + r * z * a.sin(), c.y - r * z * a.cos());
                let mut mesh = egui::Mesh::default();
                let col = rgba(*fill);
                for i in 0..=steps {
                    let a = a0 + (a1 - a0) * i as f32 / steps as f32;
                    mesh.colored_vertex(at(a, *r_outer), col);
                    mesh.colored_vertex(if *r_inner > 0.0 { at(a, *r_inner) } else { c }, col);
                }
                for i in 0..steps as u32 {
                    let b = i * 2;
                    mesh.add_triangle(b, b + 1, b + 2);
                    mesh.add_triangle(b + 1, b + 3, b + 2);
                }
                p.add(egui::Shape::mesh(mesh));
                if let Some((sc, w)) = stroke {
                    let mut outline: Vec<Pos2> = (0..=steps).map(|i| at(a0 + (a1 - a0) * i as f32 / steps as f32, *r_outer)).collect();
                    if *r_inner > 0.0 {
                        outline.extend((0..=steps).rev().map(|i| at(a0 + (a1 - a0) * i as f32 / steps as f32, *r_inner)));
                    } else {
                        outline.push(c);
                    }
                    p.add(PathShape::closed_line(outline, PathStroke::new(w * z.max(0.5), rgba(*sc))));
                }
            }
            Prim::Circle { cx, cy, r, fill, stroke } => {
                if let Some(f) = fill {
                    p.circle_filled(pt(*cx, *cy), r * z, rgba(*f));
                }
                if let Some((c, w)) = stroke {
                    p.circle_stroke(pt(*cx, *cy), r * z, Stroke::new(w * z.max(0.5), rgba(*c)));
                }
            }
            Prim::Text { x, y, text, size, color, bold, align, valign, rotation } => {
                let font: FontId = if *bold { theme::ui_bold(size * z) } else { theme::ui_font(size * z) };
                let galley = p.layout_no_wrap(text.clone(), font, rgba(*color));
                let sz = galley.size();
                let ax = match align {
                    HAlign::Left => 0.0,
                    HAlign::Center => 0.5,
                    HAlign::Right => 1.0,
                };
                let ay = match valign {
                    VAlign::Top => 0.0,
                    VAlign::Middle => 0.5,
                    VAlign::Bottom => 1.0,
                };
                let anchor = pt(*x, *y);
                if *rotation == 0.0 {
                    p.galley(pos2(anchor.x - sz.x * ax, anchor.y - sz.y * ay), galley, rgba(*color));
                } else {
                    // Rotate about the anchor: offset the galley origin by the rotated alignment.
                    let (s, c) = rotation.sin_cos();
                    let off = vec2(-sz.x * ax, -sz.y * ay);
                    let rot = vec2(off.x * c - off.y * s, off.x * s + off.y * c);
                    let mut shape = egui::epaint::TextShape::new(anchor + rot, galley, rgba(*color));
                    shape.angle = *rotation;
                    p.add(shape);
                }
            }
        }
    }
}

fn is_convex(v: &[Pos2]) -> bool {
    let n = v.len();
    let mut sign = 0.0f32;
    for i in 0..n {
        let a = v[i];
        let b = v[(i + 1) % n];
        let c = v[(i + 2) % n];
        let cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
        if cross.abs() > 1e-3 {
            if sign == 0.0 {
                sign = cross.signum();
            } else if cross.signum() != sign {
                return false;
            }
        }
    }
    true
}

/// Area charts produce "mountain" polygons whose bottom edge is a straight baseline: fill them
/// as vertical strips (exact for such shapes, acceptable for others).
fn area_mesh(v: &[Pos2], col: Color32) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    let n = v.len();
    if n < 3 {
        return mesh;
    }
    let half = n / 2;
    for i in 0..half.saturating_sub(1) {
        let a = v[i];
        let b = v[i + 1];
        let c = v[n - 2 - i];
        let d = v[n - 1 - i];
        let base = mesh.vertices.len() as u32;
        for q in [a, b, c, d] {
            mesh.colored_vertex(q, col);
        }
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base, base + 2, base + 3);
    }
    mesh
}

/// A shape's text with its formatting: size, bold/italic, typeface, colour, outline, horizontal
/// alignment and vertical anchor. Shapes other than text boxes default to white text centred in
/// the shape; text boxes to black text at the top left.
fn paint_shape_text(p: &Painter, wb: &Workbook, sp: &gridcraft_engine::model::Shape, r: Rect, z: f32) {
    use gridcraft_engine::model::{ShapeTextAlign, ShapeTextAnchor};
    let f = &sp.format;
    let word_art = sp.kind == ShapeKind::WordArt;
    let text_box = sp.kind == ShapeKind::TextBox;
    let align = f.align.unwrap_or(if text_box { ShapeTextAlign::Left } else { ShapeTextAlign::Center });
    let anchor = f.anchor.unwrap_or(if text_box { ShapeTextAnchor::Top } else { ShapeTextAnchor::Middle });
    let default_color = if text_box || word_art { Color32::BLACK } else { Color32::WHITE };
    let color = f.text_color.and_then(|c| c.resolve(&wb.theme)).map(theme::color32).unwrap_or(default_color);
    // Default 14 px (as before); a set size is in points.
    let size = f.font_size.map_or(14.0, |pt| pt * 96.0 / 72.0).clamp(1.0, 2000.0) * z;
    let family = theme::cell_family(f.font.as_deref().unwrap_or(""), f.bold, f.italic);
    let inset = 4.0;
    let width = (r.width() - 2.0 * inset).max(1.0);
    let mut job = egui::text::LayoutJob::simple(sp.text.clone(), FontId::new(size, family), color, width);
    job.halign = match align {
        ShapeTextAlign::Left => egui::Align::LEFT,
        ShapeTextAlign::Center => egui::Align::Center,
        ShapeTextAlign::Right => egui::Align::RIGHT,
    };
    let g = p.layout_job(job);
    let x = match align {
        ShapeTextAlign::Left => r.left() + inset,
        ShapeTextAlign::Center => r.center().x,
        ShapeTextAlign::Right => r.right() - inset,
    };
    let y = match anchor {
        ShapeTextAnchor::Top => r.top() + inset,
        ShapeTextAnchor::Middle => r.center().y - g.size().y / 2.0,
        ShapeTextAnchor::Bottom => r.bottom() - inset - g.size().y,
    };
    let pos = pos2(x, y);
    let clip = p.with_clip_rect(r.intersect(p.clip_rect()));
    // WordArt's drop shadow: the text again, offset down and right, under everything else.
    if let Some(sc) = f.text_shadow.and_then(|c| c.resolve(&wb.theme)).map(theme::color32) {
        let d = (size * 0.05).clamp(1.0, 24.0);
        clip.galley_with_override_text_color(pos + vec2(d, d), g.clone(), sc);
    }
    // egui has no stroked text: the outline is the text drawn in the outline colour, offset in
    // eight directions by the outline width, under the filled text.
    if let Some((c, w)) = f.text_outline
        && let Some(oc) = c.resolve(&wb.theme).map(theme::color32)
    {
        let d = (w * 96.0 / 72.0 * z / 2.0).clamp(0.5, 20.0);
        for (dx, dy) in [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (0.0, 1.0), (1.0, 1.0)] {
            clip.galley_with_override_text_color(pos + vec2(dx * d, dy * d), g.clone(), oc);
        }
    }
    clip.galley(pos, g, color);
}

/// Resolves and renders `ch` (chart `ci` of sheet `si`), at zoom `z`.
fn render_chart(p: &Painter, z: f32, wb: &Workbook, si: usize, ch: &gridcraft_engine::model::Chart) -> Vec<Prim> {
    #[cfg(test)]
    tests::RENDERS.with(|c| c.set(c.get() + 1));
    let data = gridcraft_chart::resolve(wb, si, ch);
    let m = EguiMeasure { painter: p, z };
    let labels = ChartLabels { cumulative: crate::i18n::current(p.ctx()).tr("Cumulative %") };
    gridcraft_chart::render_with_labels(ch, &data, ch.anchor.width, ch.anchor.height, &m, &labels)
}

/// The primitives of chart `ci` of sheet `si`: from the frame cache when the workbook, zoom and
/// screen scale are those it was rendered for, else rendered now (see [`crate::chartcache`]).
fn chart_prims(app: &SheetApp, p: &Painter, z: f32, wb: &Arc<Workbook>, si: usize, ci: usize, ch: &gridcraft_engine::model::Chart) -> Arc<[Prim]> {
    // Only the active document's own workbook is cached: anything else cannot be tied to a uid.
    let Some(d) = app.session.active().filter(|d| Arc::ptr_eq(&d.wb, wb)) else {
        return render_chart(p, z, wb, si, ch).into();
    };
    // A series that calls NOW or RAND, directly or through a defined name, must be evaluated
    // again on every paint.
    if gridcraft_chart::has_volatile_series(wb, si, ch) {
        return render_chart(p, z, wb, si, ch).into();
    }
    let mut cache = app.chart_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    cache.get(d.uid, wb, si, ci, (z, p.ctx().pixels_per_point()), || render_chart(p, z, wb, si, ch))
}

pub(crate) fn anchor_rect(geo: &Geo, sh: &Sheet, a: &Anchor) -> Rect {
    let x = geo.x(sh, a.cell.col) + a.dx * geo.z;
    let y = geo.y(sh, a.cell.row) + a.dy * geo.z;
    Rect::from_min_size(pos2(x, y), vec2(a.width * geo.z, a.height.max(1.0) * geo.z))
}

/// The shapes one floating object painted (indices into the painter's layer) and its logical
/// rectangle, so a right-to-left sheet can move it as a whole instead of mirroring it.
pub(crate) struct PaintedObject {
    pub shapes: std::ops::Range<usize>,
    pub rect: Rect,
}

/// Ctrl+6 (Options › Advanced › "For objects, show: Nothing"): objects are neither drawn nor
/// clickable. Placeholders, which Excel no longer offers, show the objects.
pub(crate) fn objects_hidden(wb: &Workbook) -> bool {
    wb.show_objects == gridcraft_engine::model::ShowObjects::None
}

pub(crate) fn paint_objects(app: &SheetApp, p: &Painter, geo: &Geo, wb: &Arc<Workbook>, si: usize, sh: &Sheet) -> Vec<PaintedObject> {
    let mut painted = Vec::new();
    if objects_hidden(wb) {
        return painted;
    }
    // Source outlines stay in cell space beneath every floating object.
    if let Some((_, data)) = selected_chart_data(app, geo, wb, si, sh, p.clip_rect()) {
        paint_chart_data(p, geo, sh, &data);
    } else if let Some(ch) = sh.charts.iter().find(|ch| app.selected_chart() == Some(ch.id))
        && anchor_rect(geo, sh, &ch.anchor).intersects(p.clip_rect())
    {
        // Series that are not one block of cells: each series' values on this sheet.
        for s in &ch.series {
            if let Ok(gridcraft_engine::formula::Expr::Ref(rf)) = gridcraft_engine::formula::parse(&s.values)
                && rf.sheet_name().is_none_or(|n| n.eq_ignore_ascii_case(&sh.name))
            {
                let rr = geo.range_rect(sh, rf.range());
                let color = Tokens::get(p.ctx()).ref_color(0, true);
                for pane in geo.range_panes(rf.range()) {
                    let pp = p.with_clip_rect(pane.intersect(p.clip_rect()));
                    pp.rect_stroke(rr, 0.0, Stroke::new(1.5, color), StrokeKind::Inside);
                }
            }
        }
    }
    let mut done = |start: egui::layers::ShapeIdx, rect: Rect| painted.push(PaintedObject { shapes: start.0..p.add(egui::Shape::Noop).0, rect });
    // The grid paints the active workbook: its pictures are cached under it.
    let doc = app.session.active().map_or(0, |d| d.uid);
    for sp in &sh.shapes {
        let r = anchor_rect(geo, sh, &sp.anchor);
        if !r.intersects(p.clip_rect()) {
            continue;
        }
        let start = p.add(egui::Shape::Noop);
        let mut label = true;
        let fill = sp.fill.resolve(&wb.theme).map(theme::color32).unwrap_or(Color32::TRANSPARENT);
        let line =
            if sp.format.no_line { Color32::TRANSPARENT } else { sp.line.resolve(&wb.theme).map(theme::color32).unwrap_or(Color32::DARK_GRAY) };
        match sp.kind {
            // WordArt is only its text (no fill or outline of its own).
            ShapeKind::WordArt => {}
            ShapeKind::Rectangle | ShapeKind::TextBox => {
                p.rect_filled(r, 0.0, fill);
                p.rect_stroke(r, 0.0, Stroke::new(1.0, line), StrokeKind::Inside);
            }
            ShapeKind::RoundedRectangle => {
                p.rect_filled(r, 10.0 * geo.z, fill);
                p.rect_stroke(r, 10.0 * geo.z, Stroke::new(1.0, line), StrokeKind::Inside);
            }
            ShapeKind::Ellipse => {
                let pts: Vec<Pos2> = (0..64)
                    .map(|i| {
                        let a = i as f32 / 64.0 * std::f32::consts::TAU;
                        pos2(r.center().x + r.width() / 2.0 * a.cos(), r.center().y + r.height() / 2.0 * a.sin())
                    })
                    .collect();
                p.add(PathShape::convex_polygon(pts, fill, Stroke::new(1.0, line)));
            }
            ShapeKind::Triangle => {
                p.add(PathShape::convex_polygon(vec![pos2(r.center().x, r.top()), r.right_bottom(), r.left_bottom()], fill, Stroke::new(1.0, line)));
            }
            ShapeKind::Ink => {
                let pts: Vec<Pos2> =
                    gridcraft_engine::cmd::draw::ink_points(sp).iter().map(|q| pos2(r.left() + q[0] * geo.z, r.top() + q[1] * geo.z)).collect();
                if pts.len() >= 2 {
                    if let Some(ink) = &sp.ink {
                        // An imported texture wins over Excel's built-in effect: the image
                        // repeats along the stroke, tinted by the brush colour, with the
                        // brush's alpha rules.
                        // Only look in the store when the stroke names a texture: an untextured
                        // stroke must not search for an empty id every frame.
                        let imported = ink.texture.as_deref().and_then(|id| wb.ink_texture(id)).and_then(|texture| {
                            let handle = crate::ink_textures::texture(p.ctx(), texture)?;
                            let aspect = texture.height.max(1) as f32 / texture.width.max(1) as f32;
                            Some((handle, aspect, gridcraft_engine::cmd::draw::texture_scale(f64::from(ink.texture_scale))))
                        });
                        match imported {
                            Some((handle, aspect, scale)) => {
                                use gridcraft_engine::model::InkTool;
                                // A Highlighter and a Pencil paint wider than their pen width:
                                // the preview measures them through the same helper.
                                let pt = gridcraft_engine::cmd::draw::ink_across(sp);
                                let w = pt * geo.z;
                                let tint = match ink.tool {
                                    InkTool::Highlighter => Color32::from_rgba_unmultiplied(line.r(), line.g(), line.b(), 115),
                                    InkTool::Pencil => line.gamma_multiply(0.85),
                                    _ => line,
                                };
                                // A Fountain or Brush Pen is pressure-tapered: the mesh takes one
                                // width per point, so the texture does not flatten the brush. The
                                // points go through the paint bound like every other ink path.
                                let mesh = textured_mesh(
                                    &pts,
                                    TexturedStroke {
                                        tool: ink.tool,
                                        width: w,
                                        pressure: &ink.pressure,
                                        tint,
                                        texture: handle.id(),
                                        aspect,
                                        tile: w * scale,
                                    },
                                );
                                p.add(egui::Shape::mesh(mesh));
                            }
                            None => {
                                // A stroke whose imported texture no longer resolves falls back to
                                // a plain stroke, not to a retained built-in effect.
                                let plain;
                                let ink = if ink.texture.is_some() {
                                    plain = gridcraft_engine::model::InkStyle { effect: None, ..ink.clone() };
                                    &plain
                                } else {
                                    ink
                                };
                                paint_ink(p, &pts, sp, ink, line, geo.z);
                            }
                        }
                    } else {
                        let pt = gridcraft_engine::cmd::draw::ink_width(sp);
                        let w = pt * geo.z;
                        let col = ink_color(line, pt);
                        p.add(PathShape::line(pts, PathStroke::new(w, col)));
                    }
                }
                label = false;
            }
            ShapeKind::Icon => {
                if let Some(icon) = crate::icons::from_name(&sp.text) {
                    let t = Tokens::get(p.ctx());
                    crate::icons::paint_on_sheet(p, r, icon, if fill == Color32::TRANSPARENT { t.cell_text } else { fill });
                }
                label = false;
            }
            ShapeKind::Equation => {
                crate::equation::paint_shape(p, r, sp, wb, geo.z);
                label = false;
            }
            ShapeKind::Line | ShapeKind::Arrow => {
                p.line_segment([r.left_top(), r.right_bottom()], Stroke::new(2.0, line));
                if sp.kind == ShapeKind::Arrow {
                    let d = (r.right_bottom() - r.left_top()).normalized();
                    let n = vec2(-d.y, d.x);
                    let tip = r.right_bottom();
                    p.add(PathShape::convex_polygon(vec![tip, tip - d * 10.0 + n * 5.0, tip - d * 10.0 - n * 5.0], line, Stroke::NONE));
                }
            }
        }
        if label && !sp.text.is_empty() && !app.editing_text_box(sp.id) {
            paint_shape_text(p, wb, sp, r, geo.z);
        }
        if sp.rotation != 0.0 {
            turn_painted(p, start, r.center(), sp.rotation);
        }
        done(start, r);
    }
    for im in &sh.images {
        let r = anchor_rect(geo, sh, &im.anchor);
        if !r.intersects(p.clip_rect()) {
            continue;
        }
        let start = p.add(egui::Shape::Noop);
        if let Some(tex) = crate::floating_pictures::texture(p.ctx(), doc, im, r) {
            p.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        } else {
            p.rect_filled(r, 0.0, Tokens::get(p.ctx()).sheet_track);
        }
        done(start, r);
    }
    for (ci, ch) in sh.charts.iter().enumerate() {
        let r = anchor_rect(geo, sh, &ch.anchor);
        if !r.intersects(p.clip_rect()) {
            continue;
        }
        let start = p.add(egui::Shape::Noop);
        // Soft shadow + white card.
        p.rect_filled(r.translate(vec2(0.0, 1.5)), 2.0, Color32::from_black_alpha(18));
        p.rect_filled(r, 0.0, Tokens::get(p.ctx()).grid_bg);
        let prims = chart_prims(app, p, geo.z, wb, si, ci, ch);
        paint_prims(&p.with_clip_rect(r.intersect(p.clip_rect())), r.min, &prims, geo.z);
        done(start, r);
    }
    paint_slicers(p, geo, wb, si, sh);
    // Form controls sit above every other object.
    let hover = p.ctx().input(|i| i.pointer.hover_pos()).map(|h| geo.mirror_pos(h)).filter(|h| geo.in_cells(*h));
    for c in &sh.controls {
        let r = anchor_rect(geo, sh, &c.anchor);
        // A slider's value shows beside it while it is dragged.
        if !r.expand(24.0).intersects(p.clip_rect()) {
            continue;
        }
        let start = p.add(egui::Shape::Noop);
        crate::form_controls::paint(p, r, c, geo.z, crate::form_controls::look(app, geo, c, r, hover));
        done(start, r);
    }
    // The selected object's frame and handles go over every object, and move with it on a
    // right-to-left sheet.
    if let Some(o) = app.selected_object
        && let Some(r) = object_rect(geo, sh, o)
        && r.intersects(p.clip_rect())
    {
        let start = p.add(egui::Shape::Noop);
        let (deg, rotates, resizes) = frame_of(sh, o);
        crate::frame::paint(p, r, deg, rotates, resizes);
        done(start, r);
    }
    painted
}

/// Geometry of a slicer's parts within its screen rect.
pub struct SlicerLayout {
    pub header: Rect,
    /// Clear-filter button in the header.
    pub clear: Rect,
    /// One rect per value tile, in order.
    pub tiles: Vec<Rect>,
}

pub fn slicer_layout(rect: Rect, z: f32, n: usize, columns: u32) -> SlicerLayout {
    let header_h = 26.0 * z;
    let pad = 6.0 * z;
    let gap = 3.0 * z;
    let tile_h = 22.0 * z;
    let header = Rect::from_min_size(rect.min, vec2(rect.width(), header_h));
    let cb = 16.0 * z;
    let clear = Rect::from_min_size(pos2(header.right() - pad - cb, header.top() + (header_h - cb) / 2.0), vec2(cb, cb));
    let cols = columns.max(1) as f32;
    let inner_left = rect.left() + pad;
    let inner_top = header.bottom() + pad;
    let inner_w = (rect.width() - 2.0 * pad).max(1.0);
    let tile_w = ((inner_w - (cols - 1.0) * gap) / cols).max(1.0);
    let mut tiles = Vec::with_capacity(n);
    for i in 0..n {
        let col = (i as f32) % cols;
        let row = (i as f32 / cols).floor();
        let x = inner_left + col * (tile_w + gap);
        let y = inner_top + row * (tile_h + gap);
        tiles.push(Rect::from_min_size(pos2(x, y), vec2(tile_w, tile_h)));
    }
    SlicerLayout { header, clear, tiles }
}

fn paint_slicers(p: &Painter, geo: &Geo, wb: &Workbook, si: usize, sh: &Sheet) {
    let tk = theme::Tokens::get(p.ctx());
    for sl in &sh.slicers {
        let r = anchor_rect(geo, sh, &sl.anchor);
        if !r.intersects(p.clip_rect()) {
            continue;
        }
        let items = gridcraft_engine::cmd::slicer::slicer_items(wb, si, sl);
        let lay = slicer_layout(r, geo.z, items.len(), sl.columns);
        let radius = 4.0 * geo.z;
        // Card + soft shadow.
        p.rect_filled(r.translate(vec2(0.0, 1.5)), radius, Color32::from_black_alpha(18));
        p.rect_filled(r, radius, tk.window);
        p.rect_stroke(r, radius, Stroke::new(1.0, tk.separator), StrokeKind::Inside);
        // Header.
        p.rect_filled(lay.header, radius, tk.accent_soft);
        p.rect_filled(Rect::from_min_max(pos2(lay.header.left(), lay.header.bottom() - radius), lay.header.max), 0.0, tk.accent_soft);
        let cap = if sl.caption.is_empty() { sl.column.clone() } else { sl.caption.clone() };
        p.text(lay.header.left_center() + vec2(8.0 * geo.z, 0.0), Align2::LEFT_CENTER, cap, theme::ui_bold(12.5 * geo.z), tk.accent_dark);
        // Clear-filter button (tinted when a filter is active).
        let filtered = sl.selected.is_some();
        if let Some(icon) = crate::icons::from_name("filter") {
            crate::icons::paint(p, lay.clear, icon, if filtered { tk.accent } else { tk.text_dim });
        }
        // Value tiles.
        for ((val, on), tr) in items.iter().zip(&lay.tiles) {
            if !r.contains(tr.left_top()) {
                continue; // overflowed the card; skip (no scroll yet)
            }
            let (fill, fg) = if *on { (tk.accent, tk.on_accent) } else { (tk.hover, tk.text_dim) };
            p.rect_filled(*tr, 3.0 * geo.z, fill);
            let cp = p.with_clip_rect(tr.intersect(p.clip_rect()));
            cp.text(tr.left_center() + vec2(6.0 * geo.z, 0.0), Align2::LEFT_CENTER, val, theme::ui_font(12.0 * geo.z), fg);
        }
    }
}

/// What a click inside a slicer hit.
pub enum SlicerAction {
    Toggle(String),
    Clear,
}

/// A click on a slicer's value tile or clear button, if any. A click elsewhere in a slicer returns
/// `None` so the caller can treat it as a select/drag on the object.
pub fn slicer_click(geo: &Geo, sh: &Sheet, wb: &Workbook, si: usize, p: Pos2) -> Option<(u32, SlicerAction)> {
    if !geo.cells.contains(p) || objects_hidden(wb) {
        return None;
    }
    for sl in sh.slicers.iter().rev() {
        let r = anchor_rect(geo, sh, &sl.anchor);
        if !r.contains(p) {
            continue;
        }
        let items = gridcraft_engine::cmd::slicer::slicer_items(wb, si, sl);
        let lay = slicer_layout(r, geo.z, items.len(), sl.columns);
        if lay.clear.contains(p) {
            return Some((sl.id, SlicerAction::Clear));
        }
        for ((val, _on), tr) in items.iter().zip(&lay.tiles) {
            if r.contains(tr.left_top()) && tr.contains(p) {
                return Some((sl.id, SlicerAction::Toggle(val.clone())));
            }
        }
        return None; // inside this (topmost) slicer, but on its header/background → select/drag
    }
    None
}

/// The selected object's turn in degrees, and whether its frame shows a rotation handle and
/// resize handles (an ink stroke shows neither).
pub fn frame_of(sh: &Sheet, o: ObjRef) -> (f32, bool, bool) {
    match sh.shapes.iter().find(|s| o.kind == ObjKind::Shape && s.id == o.id) {
        Some(s) => (s.rotation, s.kind != ShapeKind::Ink, s.kind != ShapeKind::Ink),
        None => (0.0, false, true),
    }
}

/// How far from a corner of a selected chart's values outline a press still grabs it.
const DATA_HANDLE_REACH: f32 = 6.0;
/// The corners of a values outline, which drag it (#4389).
const DATA_HANDLES: [crate::objects::Handle; 4] =
    [crate::objects::Handle::TopLeft, crate::objects::Handle::TopRight, crate::objects::Handle::BottomLeft, crate::objects::Handle::BottomRight];

/// The selected chart and its data as blocks on sheet `si` (`sh`), while the chart lies on screen
/// within `clip`: the blocks a drag of its values outline previews, else where they are. `None`
/// when no chart is selected, its data is on another sheet or its series are not one block.
pub(crate) fn selected_chart_data(
    app: &SheetApp,
    geo: &Geo,
    wb: &Workbook,
    si: usize,
    sh: &Sheet,
    clip: Rect,
) -> Option<(u32, gridcraft_engine::chart_data::ChartData)> {
    if objects_hidden(wb) {
        return None;
    }
    let id = app.selected_chart()?;
    let ch = sh.charts.iter().find(|ch| ch.id == id)?;
    let dragged = match app.grid.drag {
        crate::grid::Drag::ChartData { chart, to, .. } if chart == id => Some(to),
        _ => None,
    };
    // A drag that scrolls the chart away keeps its preview: the block is still being dragged.
    if dragged.is_none() && !anchor_rect(geo, sh, &ch.anchor).intersects(clip) {
        return None;
    }
    let data = gridcraft_engine::chart_data::chart_data(wb, si, ch).filter(|d| d.sheet == si)?;
    Some((id, dragged.flatten().map_or(data, |to| data.moved(to))))
}

/// Where the handle on corner `h` of the values outline `rr` is painted.
fn data_handle_rect(h: crate::objects::Handle, rr: Rect) -> Rect {
    Rect::from_center_size(h.pos(rr), vec2(7.0, 7.0))
}

/// Outlines a chart's data as Excel does: series names in red, category labels in purple and
/// values in blue (#4390), with a handle on each corner of the values (#4389). Each pane clips
/// its own part, so frozen panes show the block once.
fn paint_chart_data(p: &Painter, geo: &Geo, sh: &Sheet, data: &gridcraft_engine::chart_data::ChartData) {
    let t = Tokens::get(p.ctx());
    let blocks = [(data.names, 1, false), (data.categories, 2, false), (Some(data.values), 0, true)];
    for (range, color, handles) in blocks.into_iter().filter_map(|(r, c, h)| r.map(|r| (r, t.ref_color(c, true), h))) {
        let rr = geo.range_rect(sh, range);
        for pane in geo.range_panes(range) {
            let pp = p.with_clip_rect(pane.intersect(p.clip_rect()));
            pp.rect_stroke(rr, 0.0, Stroke::new(1.5, color), StrokeKind::Inside);
            if handles {
                for h in DATA_HANDLES {
                    pp.rect_filled(data_handle_rect(h, rr), 0.0, Color32::WHITE);
                    pp.rect_filled(data_handle_rect(h, rr).shrink(1.0), 0.0, color);
                }
            }
        }
    }
}

/// The corner of the selected chart's values outline under `p`, with the chart and its values
/// block. Like [`hit`], only over the cell area and while objects show; the caller asks
/// [`hit`] first, since objects paint over the outline.
pub fn chart_data_handle(app: &SheetApp, geo: &Geo, sh: &Sheet, p: Pos2) -> Option<(u32, gridcraft_engine::core::RangeRef, crate::objects::Handle)> {
    if !geo.cells.contains(p) {
        return None;
    }
    let wb = &app.session.active()?.wb;
    let (id, data) = selected_chart_data(app, geo, wb, wb.active_sheet(), sh, geo.cells)?;
    let rr = geo.range_rect(sh, data.values);
    // Only a corner some pane paints: with frozen panes, a corner scrolled under the frozen band
    // is hidden, and the frozen cells it lies under keep the press.
    let panes = geo.range_panes(data.values);
    DATA_HANDLES
        .into_iter()
        .filter(|h| panes.iter().any(|pane| pane.intersects(data_handle_rect(*h, rr))))
        .map(|h| (h, h.pos(rr).distance(p)))
        .filter(|(_, d)| *d <= DATA_HANDLE_REACH)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(h, _)| (id, data.values, h))
}

/// Where object `o` sits on the sheet (logical coordinates), when it exists on `sh`.
pub fn object_rect(geo: &Geo, sh: &Sheet, o: ObjRef) -> Option<Rect> {
    sh.object_anchor(o).map(|a| anchor_rect(geo, sh, &a))
}

/// The resize handle of the selected object under `p`, with the object and its rect. Handles
/// reach a little outside their object, so they win over [`hit`], but like it only over the cell
/// area: a handle that lies under the headers, the formula bar or a scroll bar leaves the press
/// to them. Nothing while objects are hidden.
pub fn selected_handle(app: &SheetApp, geo: &Geo, sh: &Sheet, p: Pos2) -> Option<(ObjRef, Rect, crate::objects::Handle)> {
    if !geo.cells.contains(p) || app.session.active().is_some_and(|d| objects_hidden(&d.wb)) {
        return None;
    }
    let o = app.selected_object?;
    let r = object_rect(geo, sh, o)?;
    let (deg, _, resizes) = frame_of(sh, o);
    if !resizes {
        return None;
    }
    crate::objects::handle_at(r, crate::frame::turn(p, r.center(), -deg)).map(|h| (o, r, h))
}

/// The selected object and its rect when `p` is on its rotation handle.
pub fn selected_rotate(app: &SheetApp, geo: &Geo, sh: &Sheet, p: Pos2) -> Option<(ObjRef, Rect)> {
    if !geo.cells.contains(p) || app.session.active().is_some_and(|d| objects_hidden(&d.wb)) {
        return None;
    }
    let o = app.selected_object?;
    let r = object_rect(geo, sh, o)?;
    let (deg, rotates, _) = frame_of(sh, o);
    (rotates && matches!(crate::frame::grab_at(r, deg, true, p), Some(crate::frame::Grab::Rotate))).then_some((o, r))
}

/// The topmost object under `p` and its rect: form controls paint on top, so they are hit first,
/// then slicers, charts, pictures and shapes (equations included), each from the top of its stack.
/// Nothing is hit outside the cell area or while objects are hidden.
pub fn hit(app: &SheetApp, geo: &Geo, sh: &Sheet, p: Pos2) -> Option<(ObjRef, Rect)> {
    if !geo.cells.contains(p) || app.session.active().is_some_and(|d| objects_hidden(&d.wb)) {
        return None;
    }
    for c in sh.controls.iter().rev() {
        let r = anchor_rect(geo, sh, &c.anchor);
        if r.contains(p) {
            return Some((ObjRef::new(ObjKind::Control, c.id), r));
        }
    }
    for sl in sh.slicers.iter().rev() {
        let r = anchor_rect(geo, sh, &sl.anchor);
        if r.contains(p) {
            return Some((ObjRef::new(ObjKind::Slicer, sl.id), r));
        }
    }
    for ch in sh.charts.iter().rev() {
        let r = anchor_rect(geo, sh, &ch.anchor);
        if r.expand(4.0).contains(p) {
            return Some((ObjRef::new(ObjKind::Chart, ch.id), r));
        }
    }
    for im in sh.images.iter().rev() {
        let r = anchor_rect(geo, sh, &im.anchor);
        if r.contains(p) {
            return Some((ObjRef::new(ObjKind::Image, im.id), r));
        }
    }
    for s in sh.shapes.iter().rev() {
        let r = anchor_rect(geo, sh, &s.anchor);
        if r.expand(3.0).contains(crate::frame::turn(p, r.center(), -s.rotation)) {
            let kind = if s.kind == ShapeKind::Equation { ObjKind::Equation } else { ObjKind::Shape };
            return Some((ObjRef::new(kind, s.id), r));
        }
    }
    None
}

/// The colour ink is painted in: a highlighter (a stroke over 8 pt wide) is translucent, by its
/// width in points, so the live pen stroke and the committed ink agree at every zoom.
pub(crate) fn ink_color(line: Color32, width_pt: f32) -> Color32 {
    if width_pt > 8.0 { line.gamma_multiply(0.45) } else { line }
}

/// The most points one stroke is painted with: recorded points are decimated to this before a
/// frame paints it, so a 20,000-point stroke costs a bounded number of shapes rather than one per
/// point pair.
const MAX_PAINT_POINTS: usize = 256;

/// The most a painted point may deviate from the simplified path, in sheet points: below this
/// the difference is not visible on screen.
const PAINT_TOLERANCE: f32 = 0.1;

/// The indices sampling keeps: at most `max`, both ends included, preserving points whose
/// distance from the simplified path exceeds [`PAINT_TOLERANCE`]. When `taper` gives the pressure
/// and painted width, a width change is part of the deviation, so a long stroke keeps its taper
/// as well as its bends. When `travel` gives the full path's cumulative distance at each point,
/// the distance a straight simplified span would interpolate is part of the deviation too, so a
/// retrace or a texture-phase boundary stays a retained point instead of collapsing into one
/// segment whose UVs compress the repeats. The same indices sample the pressure, so each kept
/// point keeps its own pressure.
fn sample_indices(pts: &[Pos2], taper: Option<(&[u16], f32)>, travel: Option<&[f64]>, max: usize) -> Vec<usize> {
    let len = pts.len();
    if len <= max || max < 2 {
        return (0..len).collect();
    }
    let widths: Vec<f32> = match taper {
        Some((pressure, width)) => (0..len).map(|i| ink_pressure(pressure, i, len) * width).collect(),
        None => Vec::new(),
    };
    let deviation = |a: usize, b: usize| -> (usize, f32) {
        let (pa, pb) = (pts[a], pts[b]);
        let ab = pb - pa;
        let ab2 = ab.length_sq();
        let (wa, wb) = (widths.get(a).copied(), widths.get(b).copied());
        let sa = travel.and_then(|t| t.get(a).copied()).unwrap_or(0.0);
        let sb = travel.and_then(|t| t.get(b).copied()).unwrap_or(sa);
        let mut worst = (a, 0.0f32);
        for i in a + 1..b {
            let p = pts[i];
            let t = if ab2 > 0.0 { ((p - pa).dot(ab) / ab2).clamp(0.0, 1.0) } else { 0.0 };
            let mut dev = (p - (pa + ab * t)).length();
            if let (Some(wa), Some(wb)) = (wa, wb) {
                dev = dev.max((widths[i] - (wa + (wb - wa) * t)).abs());
            }
            if let Some(travel) = travel {
                let si = travel.get(i).copied().unwrap_or(sa);
                dev = dev.max((si - (sa + (sb - sa) * f64::from(t))).abs() as f32);
            }
            if dev > worst.1 {
                worst = (i, dev);
            }
        }
        worst
    };
    let mut kept = vec![0, len - 1];
    let mut spans = vec![(0usize, len - 1, deviation(0, len - 1))];
    while kept.len() < max {
        let mut best: Option<(usize, f32)> = None;
        for (i, (_, _, (_, dev))) in spans.iter().enumerate() {
            if *dev > PAINT_TOLERANCE && best.is_none_or(|(_, bd)| *dev > bd) {
                best = Some((i, *dev));
            }
        }
        let Some((best, _)) = best else { break };
        let (a, b, (k, _)) = spans.swap_remove(best);
        if k <= a || k >= b {
            continue;
        }
        kept.push(k);
        if k > a + 1 {
            spans.push((a, k, deviation(a, k)));
        }
        if b > k + 1 {
            spans.push((k, b, deviation(k, b)));
        }
    }
    kept.sort_unstable();
    kept
}

/// Paints an [`InkStyle`] stroke: a wide translucent band for a Highlighter, a slightly
/// translucent flat line for a Pencil and a pressure-tapered stroke for the Fountain and Brush
/// pens (recorded pressure when there is any, a smooth taper otherwise). A built-in effect paints
/// the body in its own bands, so it replaces the base rather than compositing a second translucent
/// layer over it; an imported texture wins over the effect entirely.
fn paint_ink(p: &Painter, pts: &[Pos2], sp: &gridcraft_engine::model::Shape, ink: &gridcraft_engine::model::InkStyle, line: Color32, z: f32) {
    // A Highlighter paints at its height and a Pencil at 0.8 of its width; the same measure the
    // live preview and a textured stroke use.
    paint_brush(
        p,
        pts,
        BrushPaint {
            tool: ink.tool,
            effect: ink.effect,
            pressure: &ink.pressure,
            color: line,
            width: gridcraft_engine::cmd::draw::ink_width(sp) * z,
            across: gridcraft_engine::cmd::draw::ink_across(sp) * z,
            anchor: ink.anchor,
            z,
        },
    );
}

/// The brush a stroke paints with: the taper, the brush's own opacity and a built-in effect's
/// bands. The committed stroke and the live preview share it, so the preview shows the brush
/// the stroke will commit with and not a flat line. `color` is the brush's own colour, opaque:
/// the brush's opacity is applied here, as the committed ink applies it. `width` is the width
/// along the stroke, `across` the width across it (a Pencil and a Highlighter are broader than
/// they are wide).
pub(crate) struct BrushPaint<'a> {
    pub tool: gridcraft_engine::model::InkTool,
    pub effect: Option<gridcraft_engine::model::InkEffect>,
    pub pressure: &'a [u16],
    pub color: Color32,
    pub width: f32,
    pub across: f32,
    pub anchor: [f32; 2],
    pub z: f32,
}

pub(crate) fn paint_brush(p: &Painter, pts: &[Pos2], brush: BrushPaint<'_>) {
    let BrushPaint { tool, effect, pressure, color, width, across, anchor, z } = brush;
    use gridcraft_engine::model::InkTool;
    let translucent = |c: Color32, a: u8| Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a);
    if effect.is_none() {
        match tool {
            InkTool::Highlighter => {
                p.add(PathShape::line(pts.to_vec(), PathStroke::new(across.max(2.0), translucent(color, 115))));
            }
            InkTool::Pencil => {
                // Flat and a touch translucent, like graphite. One path, not one shape per segment:
                // a long stroke would otherwise cost thousands of draw calls a frame.
                p.add(PathShape::line(pts.to_vec(), PathStroke::new(across.max(1.0), translucent(color, 215))));
            }
            InkTool::FountainPen | InkTool::BrushPen => paint_tapered(p, pts, width, pressure, color),
            InkTool::Pen => {
                p.add(PathShape::line(pts.to_vec(), PathStroke::new(width.max(1.0), color)));
            }
        }
    }
    if let Some(effect) = effect {
        // The bands follow the base's shape: a full-width overlay would hide a taper and spill
        // past a Pencil body.
        match tool {
            InkTool::FountainPen | InkTool::BrushPen => paint_tapered_texture(p, pts, width, pressure, effect, anchor, z),
            InkTool::Highlighter => paint_ink_texture(p, pts, across, effect, anchor, z, 115),
            InkTool::Pencil => paint_ink_texture(p, pts, across, effect, anchor, z, 215),
            InkTool::Pen => paint_ink_texture(p, pts, width, effect, anchor, z, 255),
        }
    }
}

/// A point's pressure as a fraction of the brush width: recorded when the stroke has it, else
/// the smooth swell a stroke without pressure gets. `point` indexes the recorded pressure and
/// original stroke, so a decimated sample keeps the original point's swell shape too.
fn ink_pressure(pressure: &[u16], point: usize, original_len: usize) -> f32 {
    match pressure.get(point) {
        Some(v) => (*v as f32 / 32767.0).clamp(0.05, 1.0),
        None => {
            let t = point as f32 / original_len.saturating_sub(1).max(1) as f32;
            0.35 + 0.65 * (std::f32::consts::PI * t).sin()
        }
    }
}

/// One width per point for a pressure-tapered mesh: the same recorded pressure (or fallback
/// swell) `paint_tapered` uses, with the one-pixel floor a painted segment has. `point_at(k)` maps
/// painted point `k` to the recorded point whose pressure it takes, and `original_len` is the
/// stroke's recorded point count, so fallback pressure keeps its original position.
fn pressure_widths(count: usize, width: f32, point_at: impl Fn(usize) -> usize, original_len: usize, pressure: &[u16]) -> Vec<f32> {
    (0..count).map(|k| (width * ink_pressure(pressure, point_at(k), original_len)).max(1.0)).collect()
}

/// [`pressure_widths`] over every recorded point of a stroke painted at full detail.
pub(crate) fn ink_pressure_widths(count: usize, width: f32, pressure: &[u16]) -> Vec<f32> {
    pressure_widths(count, width, |k| k, count, pressure)
}

/// [`pressure_widths`] over the points a decimated stroke kept: `idx[k]` is the recorded point
/// whose pressure paints point `k`, and `original_len` is the stroke's recorded point count, so a
/// stroke that loses points to the paint bound keeps each surviving point's own pressure and
/// fallback swell.
pub(crate) fn ink_pressure_widths_at(idx: &[usize], original_len: usize, width: f32, pressure: &[u16]) -> Vec<f32> {
    pressure_widths(idx.len(), width, |k| idx[k], original_len, pressure)
}

/// The brush and texture geometry a stroke painted with an imported texture is drawn with.
pub(crate) struct TexturedStroke<'a> {
    pub tool: gridcraft_engine::model::InkTool,
    pub width: f32,
    pub pressure: &'a [u16],
    pub tint: Color32,
    pub texture: egui::TextureId,
    pub aspect: f32,
    pub tile: f32,
}

/// The distance travelled along the recorded path at each point, in sheet points. The texture
/// tiles by these distances rather than by the simplified path's own segments, so retraced or
/// densely sampled stretches keep the pattern's phase; a retained-point budget spent partway
/// through still uses the original travel for every point it kept.
fn cumulative_travel(pts: &[Pos2]) -> Vec<f64> {
    let mut travel = Vec::with_capacity(pts.len());
    let mut along = 0.0f64;
    for (i, p) in pts.iter().enumerate() {
        if i > 0 {
            let len = f64::from((*p - pts[i - 1]).length());
            if len.is_finite() {
                along += len;
            }
        }
        travel.push(along);
    }
    travel
}

/// Keeps one original-path point on each side of every retained reversal, within `max` points.
/// A reversal's averaged normal is zero, so a simplified segment leaving it would otherwise taper
/// from zero to full width across the whole leg; the shoulder makes that pinch local as it is in
/// the full recorded path. Non-essential points are dropped only if the added shoulders would
/// pass the paint budget.
fn with_reversal_shoulders(pts: &[Pos2], kept: Vec<usize>, max: usize, taper: Option<(&[u16], f32)>) -> Vec<usize> {
    let len = pts.len();
    if kept.len() >= len || max < 3 {
        return kept;
    }
    let unit = |v: egui::Vec2| -> Option<egui::Vec2> {
        let l = v.length();
        (l.is_finite() && l > 1e-6).then(|| v / l)
    };
    let mut shoulders = Vec::new();
    let mut centers = Vec::new();
    for q in 1..kept.len().saturating_sub(1) {
        let (prev, mid, next) = (pts[kept[q - 1]], pts[kept[q]], pts[kept[q + 1]]);
        let (Some(a), Some(b)) = (unit(mid - prev), unit(next - mid)) else { continue };
        // Any visible corner — a reversal or an ordinary turn — gets its immediate neighbours
        // back so the ribbon's join normal changes locally rather than across the whole leg.
        if a.dot(b) < 0.996 {
            let at = kept[q];
            centers.push(at);
            shoulders.push(at);
            if at > 0 {
                shoulders.push(at - 1);
            }
            if at + 1 < len {
                shoulders.push(at + 1);
            }
        }
    }
    if shoulders.is_empty() {
        return kept;
    }
    let mut essential = vec![0, len - 1];
    essential.extend(shoulders.iter().copied());
    essential.sort_unstable();
    essential.dedup();
    if essential.len() > max {
        // Preserve sampler bends and pressure extrema; make room for shoulders by dropping the
        // least significant kept samples that are neither a corner nor a pressure deviation.
        let mut out = kept;
        for at in shoulders.iter().copied() {
            if out.contains(&at) {
                continue;
            }
            if out.len() >= max {
                let mut drop_at: Option<(usize, usize)> = None;
                for pos in 1..out.len().saturating_sub(1) {
                    let idx = out[pos];
                    if essential.contains(&idx) || centers.contains(&idx) || pressure_essential(pts, taper, &out, pos) {
                        continue;
                    }
                    let span = out[pos + 1].saturating_sub(out[pos - 1]);
                    if drop_at.is_none_or(|(_, s)| span < s) {
                        drop_at = Some((pos, span));
                    }
                }
                let Some((pos, _)) = drop_at else { continue };
                out.remove(pos);
            }
            out.push(at);
        }
        out.sort_unstable();
        out.dedup();
        return out;
    }
    let mut out = kept;
    out.extend(essential.iter().copied());
    out.sort_unstable();
    out.dedup();
    while out.len() > max {
        let mut drop_at: Option<(usize, usize)> = None;
        for pos in 1..out.len() - 1 {
            if essential.contains(&out[pos]) || pressure_essential(pts, taper, &out, pos) {
                continue;
            }
            let span = out[pos + 1].saturating_sub(out[pos - 1]);
            if drop_at.is_none_or(|(_, s)| span < s) {
                drop_at = Some((pos, span));
            }
        }
        let Some((pos, _)) = drop_at else { break };
        out.remove(pos);
    }
    out
}

/// Samples an effect stroke's points and cumulative travel together, keeping the reversals and
/// phase boundaries the textured mesh keeps so bands follow the full recorded path.
fn effect_samples(pts: &[Pos2], taper: Option<(&[u16], f32)>) -> (Vec<usize>, Vec<Pos2>, Vec<f64>) {
    let travel = cumulative_travel(pts);
    let idx = with_reversal_shoulders(pts, sample_indices(pts, taper, Some(&travel), MAX_PAINT_POINTS), MAX_PAINT_POINTS, taper);
    let kept_travel: Vec<f64> = idx.iter().map(|i| travel[*i]).collect();
    let kept_pts: Vec<Pos2> = idx.iter().map(|i| pts[*i]).collect();
    (idx, kept_pts, kept_travel)
}

/// The mesh a stroke painted with an imported texture is drawn with. Every other paint path runs
/// its recorded points through [`MAX_PAINT_POINTS`] first, so a 20,000-point stroke costs a
/// bounded number of shapes a frame; without it this branch allocates four vertices per point per
/// frame for every long textured stroke. The taper samples the recorded pressure at the points
/// that survive, so decimating does not flatten the brush. The travelled distance comes from the
/// full recorded path, so the texture tiles over all of a retraced stroke's travel, and shoulders
/// keep a retained reversal's zero normal from tapering the following leg.
pub(crate) fn textured_mesh(pts: &[Pos2], stroke: TexturedStroke<'_>) -> egui::Mesh {
    let TexturedStroke { tool, width, pressure, tint, texture, aspect, tile } = stroke;
    let taper =
        matches!(tool, gridcraft_engine::model::InkTool::FountainPen | gridcraft_engine::model::InkTool::BrushPen).then_some((pressure, width));
    let total = pts.len();
    let travel = cumulative_travel(pts);
    let idx = with_reversal_shoulders(pts, sample_indices(pts, taper, Some(&travel), MAX_PAINT_POINTS), MAX_PAINT_POINTS, taper);
    let kept_travel: Vec<f32> = idx.iter().map(|i| travel[*i] as f32).collect();
    let pts: Vec<Pos2> = idx.iter().map(|i| pts[*i]).collect();
    let texture = crate::ink_textures::MeshTexture { id: texture, aspect, tile };
    match tool {
        gridcraft_engine::model::InkTool::FountainPen | gridcraft_engine::model::InkTool::BrushPen => {
            let widths = ink_pressure_widths_at(&idx, total, width, pressure);
            crate::ink_textures::tapered_stroke_mesh_travelled(&pts, &kept_travel, width, &widths, tint, texture)
        }
        _ => crate::ink_textures::stroke_mesh_travelled(&pts, &kept_travel, width, tint, texture),
    }
}

/// A pressure-tapered line: each point's pressure sets the segment's width, and a stroke without
/// recorded pressure gets a smooth swell instead.
fn paint_tapered(p: &Painter, pts: &[Pos2], width: f32, pressure: &[u16], color: Color32) {
    let total = pts.len();
    if total < 2 {
        return;
    }
    let idx = sample_indices(pts, Some((pressure, width)), None, MAX_PAINT_POINTS);
    let pts: Vec<Pos2> = idx.iter().map(|i| pts[*i]).collect();
    let press = |k: usize| ink_pressure(pressure, idx[k], total);
    for (i, pair) in pts.windows(2).enumerate() {
        let (w0, w1) = (width * press(i), width * press(i + 1));
        let steps = 4usize;
        for k in 0..steps {
            let (t0, t1) = (k as f32 / steps as f32, (k + 1) as f32 / steps as f32);
            let (a, b) = (pair[0] + (pair[1] - pair[0]) * t0, pair[0] + (pair[1] - pair[0]) * t1);
            let (wa, wb) = ((w0 + (w1 - w0) * t0).max(1.0), (w0 + (w1 - w0) * t1).max(1.0));
            p.line_segment([a, b], Stroke::new((wa + wb) * 0.5, color));
        }
    }
}
/// Whether the sample at `out[pos]` carries a painted-width deviation from its neighbours that the
/// sampler kept; shoulder eviction may not discard it.
fn pressure_essential(pts: &[Pos2], taper: Option<(&[u16], f32)>, out: &[usize], pos: usize) -> bool {
    let Some((pressure, width)) = taper else { return false };
    let total = pts.len();
    let w0 = (ink_pressure(pressure, out[pos - 1], total) * width).max(1.0);
    let w1 = (ink_pressure(pressure, out[pos], total) * width).max(1.0);
    let w2 = (ink_pressure(pressure, out[pos + 1], total) * width).max(1.0);
    let (p0, p1, p2) = (pts[out[pos - 1]], pts[out[pos]], pts[out[pos + 1]]);
    let ab = p2 - p0;
    let ab2 = ab.length_sq();
    let t = if ab2 > 0.0 { ((p1 - p0).dot(ab) / ab2).clamp(0.0, 1.0) } else { 0.0 };
    (w1 - (w0 + (w2 - w0) * t)).abs() > PAINT_TOLERANCE
}

/// The phase follows the stroke's InkML anchor, normalized modulo the palette cycle in f64 so a
/// huge finite anchor cannot stall segment walking.
fn effect_phase(anchor: [f32; 2], z: f32, period: f64, bands: usize) -> f64 {
    let cycle = period * bands as f64;
    let phase = (f64::from(anchor[0]) + f64::from(anchor[1])) * 0.05 * f64::from(z);
    if cycle.is_finite() && cycle > 0.0 && phase.is_finite() { phase.rem_euclid(cycle) } else { 0.0 }
}

/// The length along the stroke of one effect band.
fn effect_period(width: f32) -> f32 {
    (width.max(2.0) * 1.7).max(3.0)
}

/// The effect band at a distance along the stroke.
fn effect_band(travelled: f64, period: f64, bands: usize) -> usize {
    ((travelled / period).floor() as i64).rem_euclid(bands as i64) as usize
}

/// The most band pieces one effect stroke is split into per frame: a segment crossing hundreds of
/// bands is split at every boundary up to this cap, so a very long stroke still costs bounded work.
const MAX_EFFECT_SEGMENTS: usize = 1024;

/// Visits the pieces of one stroke segment, split at every effect-band boundary. `travelled` is
/// the distance at the segment's start and `len` its length; each piece gets its start and end as
/// fractions of the segment and its band. `budget` bounds how many boundaries one paint pass may
/// split on: once it is spent the rest of the segment is one piece, so an extremely long stroke
/// stays bounded. Pressure at the split points is interpolated by the caller.
fn walk_effect_segment(travelled: f64, len: f64, period: f64, bands: usize, budget: &mut usize, mut piece: impl FnMut(f32, f32, usize)) {
    let end = travelled + len;
    let mut d = travelled;
    // Advance the boundary index instead of deriving it from the rounded distance: at a large
    // `d`, `(d / period).floor() + 1` times `period` can round back onto `d`, which used to stop
    // splitting and paint the rest of the segment as one band. If even the next index cannot
    // advance past `d` (the period is below f32 resolution there), the rest is one piece.
    let mut boundary = (travelled / period).floor() + 1.0;
    while d < end {
        let mut next = boundary * period;
        if next <= d {
            boundary += 1.0;
            next = boundary * period;
        }
        let mid = if *budget > 0 && next > d && next < end {
            *budget -= 1;
            next
        } else {
            end
        };
        let band = effect_band((d + mid) * 0.5, period, bands);
        piece(((d - travelled) / len) as f32, ((mid - travelled) / len) as f32, band);
        d = mid;
        boundary += 1.0;
    }
}

/// A pressure-tapered line in an effect's bands: the taper sets each piece's width and the
/// palette sets its colour, so a textured Fountain or Brush Pen keeps its shape. A long segment
/// is split at the band boundaries and its pressure interpolated at the split points.
fn paint_tapered_texture(
    p: &Painter,
    pts: &[Pos2],
    width: f32,
    pressure: &[u16],
    effect: gridcraft_engine::model::InkEffect,
    anchor: [f32; 2],
    z: f32,
) {
    let bands = crate::pen_icon::effect_colors(gridcraft_engine::cmd::draw::effect_name(effect));
    let total = pts.len();
    if bands.is_empty() || total < 2 {
        return;
    }
    let (idx, pts, travel) = effect_samples(pts, Some((pressure, width)));
    let press = |k: usize| ink_pressure(pressure, idx[k], total);
    let period = f64::from(effect_period(width));
    let phase = effect_phase(anchor, z, period, bands.len());
    let mut budget = MAX_EFFECT_SEGMENTS;
    for (i, pair) in pts.windows(2).enumerate() {
        let delta = pair[1] - pair[0];
        if delta.length() <= 0.0 {
            continue;
        }
        let len = travel.get(i + 1).copied().unwrap_or(0.0) - travel.get(i).copied().unwrap_or(0.0);
        if !len.is_finite() || len <= 0.0 {
            continue;
        }
        let (w0, w1) = (press(i), press(i + 1));
        walk_effect_segment(phase + travel[i], len, period, bands.len(), &mut budget, |u, v, band| {
            let a = pair[0] + delta * u;
            let b = pair[0] + delta * v;
            let wa = w0 + (w1 - w0) * u;
            let wb = w0 + (w1 - w0) * v;
            let color = bands.get(band).copied().unwrap_or(Color32::GRAY);
            p.line_segment([a, b], Stroke::new((width * (wa + wb) * 0.5).max(1.0), color));
        });
    }
}

/// Lays an effect's palette along the stroke in bands: a deterministic texture whose phase comes
/// from the stroke's InkML anchor (so it is a property of the ink, not of the frame). `alpha` is
/// the brush's own opacity, so a Highlighter or Pencil overlay stays translucent over the sheet.
/// A segment crossing band boundaries is split at each boundary, bounded by the paint work limit.
fn paint_ink_texture(p: &Painter, pts: &[Pos2], width: f32, effect: gridcraft_engine::model::InkEffect, anchor: [f32; 2], z: f32, alpha: u8) {
    let name = gridcraft_engine::cmd::draw::effect_name(effect);
    let bands = crate::pen_icon::effect_colors(name);
    if bands.is_empty() || pts.len() < 2 {
        return;
    }
    let band_color = |i: usize| {
        let c = bands.get(i).copied().unwrap_or(Color32::GRAY);
        if alpha < 255 { Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha) } else { c }
    };
    let (_, pts, travel) = effect_samples(pts, None);
    let period = f64::from(effect_period(width));
    let phase = effect_phase(anchor, z, period, bands.len());
    let mut budget = MAX_EFFECT_SEGMENTS;
    // Consecutive pieces of one band are drawn as one path, so a stroke costs one shape per
    // colour run instead of one per piece.
    let mut run: Vec<Pos2> = vec![pts[0]];
    let mut run_band = effect_band(phase + travel[0], period, bands.len());
    for (i, pair) in pts.windows(2).enumerate() {
        let delta = pair[1] - pair[0];
        if delta.length() <= 0.0 {
            continue;
        }
        let len = travel.get(i + 1).copied().unwrap_or(0.0) - travel.get(i).copied().unwrap_or(0.0);
        if !len.is_finite() || len <= 0.0 {
            continue;
        }
        walk_effect_segment(phase + travel[i], len, period, bands.len(), &mut budget, |u, v, band| {
            let a = pair[0] + delta * u;
            let b = pair[0] + delta * v;
            if band == run_band {
                run.push(b);
            } else {
                if run.len() >= 2 {
                    p.add(PathShape::line(std::mem::take(&mut run), PathStroke::new(width.max(1.0), band_color(run_band))));
                } else {
                    run.clear();
                }
                run.push(a);
                run.push(b);
                run_band = band;
            }
        });
    }
    if run.len() >= 2 {
        p.add(PathShape::line(run, PathStroke::new(width.max(1.0), band_color(run_band))));
    }
}

/// Turn everything painted on `p`'s layer since `start` by `deg` clockwise about `c`.
fn turn_painted(p: &Painter, start: egui::layers::ShapeIdx, c: Pos2, deg: f32) {
    let end = p.add(egui::Shape::Noop).0;
    let clip = p.clip_rect();
    p.ctx().graphics_mut(|g| {
        let list = g.entry(p.layer_id());
        for i in start.0..end {
            list.mutate_shape(egui::layers::ShapeIdx(i), |cs| {
                // A turned shape reaches past its own box: clip it to the sheet only.
                cs.clip_rect = clip;
                turn_shape(&mut cs.shape, c, deg);
            });
        }
    });
}

fn turn_shape(shape: &mut egui::Shape, c: Pos2, deg: f32) {
    use egui::Shape;
    let t = |q: &mut Pos2| *q = crate::frame::turn(*q, c, deg);
    match shape {
        Shape::Noop | Shape::Callback(_) | Shape::Band(_) => {}
        Shape::Vec(v) => v.iter_mut().for_each(|s| turn_shape(s, c, deg)),
        Shape::Circle(k) => t(&mut k.center),
        Shape::Ellipse(e) => {
            let pts = (0..64)
                .map(|i| {
                    let a = i as f32 / 64.0 * std::f32::consts::TAU;
                    crate::frame::turn(e.center + vec2(e.radius.x * a.cos(), e.radius.y * a.sin()), c, deg)
                })
                .collect();
            *shape = Shape::Path(PathShape::convex_polygon(pts, e.fill, e.stroke));
        }
        Shape::LineSegment { points, .. } => points.iter_mut().for_each(t),
        Shape::Path(path) => path.points.iter_mut().for_each(t),
        Shape::Rect(r) => {
            let pts = rounded_rect_points(r.rect, f32::from(r.corner_radius.nw)).into_iter().map(|q| crate::frame::turn(q, c, deg)).collect();
            *shape = Shape::Path(PathShape::convex_polygon(pts, r.fill, r.stroke));
        }
        Shape::Text(text) => {
            t(&mut text.pos);
            text.angle += deg.to_radians();
        }
        Shape::Mesh(m) => std::sync::Arc::make_mut(m).vertices.iter_mut().for_each(|v| t(&mut v.pos)),
        Shape::QuadraticBezier(b) => b.points.iter_mut().for_each(t),
        Shape::CubicBezier(b) => b.points.iter_mut().for_each(t),
    }
}

/// The outline of `r` with corners rounded by `radius`, clockwise from the top left.
fn rounded_rect_points(r: Rect, radius: f32) -> Vec<Pos2> {
    let rad = radius.min(r.width() / 2.0).min(r.height() / 2.0).max(0.0);
    if rad < 0.5 {
        return vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()];
    }
    let corners = [
        (pos2(r.left() + rad, r.top() + rad), 180.0_f32),
        (pos2(r.right() - rad, r.top() + rad), 270.0),
        (pos2(r.right() - rad, r.bottom() - rad), 0.0),
        (pos2(r.left() + rad, r.bottom() - rad), 90.0),
    ];
    corners
        .into_iter()
        .flat_map(|(o, from)| (0..=8).map(move |i| (from + i as f32 * 90.0 / 8.0).to_radians()).map(move |a| o + vec2(a.cos(), a.sin()) * rad))
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::Cell;

    use gridcraft_chart::Measure;

    use super::*;

    thread_local! {
        /// Charts resolved and rendered on this thread (a test runs on its own thread).
        pub(crate) static RENDERS: Cell<usize> = const { Cell::new(0) };
    }

    /// A textured stroke is painted through the paint bound: a long stroke yields a mesh of at
    /// most MAX_PAINT_POINTS points instead of four vertices per recorded point per frame, and
    /// the ribbon still runs the whole recorded path.
    #[test]
    fn a_long_textured_stroke_paints_a_bounded_mesh() {
        let pts: Vec<Pos2> = (0..5000).map(|i| pos2(i as f32, 0.0)).collect();
        let pressure = vec![16_384u16; pts.len()];
        let mesh = textured_mesh(
            &pts,
            TexturedStroke {
                tool: gridcraft_engine::model::InkTool::BrushPen,
                width: 4.0,
                pressure: &pressure,
                tint: Color32::WHITE,
                texture: egui::TextureId::Managed(1),
                aspect: 1.0,
                tile: 4.0,
            },
        );
        assert!(
            mesh.vertices.len() <= 4 * MAX_PAINT_POINTS,
            "the mesh is bounded per frame: {} vertices for {} recorded points",
            mesh.vertices.len(),
            pts.len()
        );
        let (x0, x1) = mesh.vertices.iter().map(|v| v.pos.x).fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), x| (lo.min(x), hi.max(x)));
        assert!((x0 - 0.0).abs() < 1e-3 && (x1 - 4999.0).abs() < 1e-3, "the decimated ribbon still runs the whole stroke: {x0}..{x1}");
    }

    /// A visible bend between two uniform sample points stays in the committed textured mesh.
    #[test]
    fn a_textured_stroke_keeps_a_bend_between_uniform_samples() {
        let pts: Vec<Pos2> = (0..257).map(|i| pos2(80.0 + i as f32, 80.0 + if i == 128 { 40.0 } else { 0.0 })).collect();
        let pressure = vec![16_384u16; pts.len()];
        let mesh = textured_mesh(
            &pts,
            TexturedStroke {
                tool: gridcraft_engine::model::InkTool::Pen,
                width: 2.0,
                pressure: &pressure,
                tint: Color32::WHITE,
                texture: egui::TextureId::Managed(1),
                aspect: 1.0,
                tile: 2.0,
            },
        );
        let lowest = mesh.vertices.iter().map(|v| v.pos.y).fold(f32::NEG_INFINITY, f32::max);
        assert!(lowest > 100.0, "the bend at index 128 is painted: {lowest}");
    }

    /// A decimated taper keeps the original fallback pressure at each kept point, not the
    /// fallback value of that point's rank in the sampled list.
    #[test]
    fn decimated_fallback_pressure_uses_the_original_index() {
        let idx = [0usize, 100, 101, 999];
        let widths = ink_pressure_widths_at(&idx, 1000, 4.0, &[]);
        for (k, &i) in idx.iter().enumerate() {
            let expected = (4.0 * ink_pressure(&[], i, 1000)).max(1.0);
            assert!((widths[k] - expected).abs() < 1e-4, "index {i} at rank {k}: {} vs {expected}", widths[k]);
        }
        let recorded = ink_pressure_widths_at(&[0, 1, 2, 999], 1000, 4.0, &[32_767, 0, 16_384]);
        assert_eq!(recorded[0], 4.0);
        assert_eq!(recorded[1], 1.0);
        assert!((recorded[2] - 4.0 * 16_384.0 / 32_767.0).abs() < 1e-4);
        assert!((recorded[3] - (4.0 * ink_pressure(&[], 999, 1000)).max(1.0)).abs() < 1e-4);
    }

    /// A retraced textured stroke tiles over its full travelled distance, not over the straight
    /// chord its simplified points span: 40→140→40→140→240 travels 400 units though the
    /// endpoints are 200 apart.
    #[test]
    fn a_retraced_textured_stroke_keeps_its_travelled_distance() {
        let corners = [40.0f32, 140.0, 40.0, 140.0, 240.0];
        let mut pts = Vec::new();
        for w in corners.windows(2) {
            for i in 0..90 {
                let t = i as f32 / 90.0;
                pts.push(pos2(w[0] + (w[1] - w[0]) * t, 0.0));
            }
        }
        pts.push(pos2(corners[4], 0.0));
        assert!(pts.len() > MAX_PAINT_POINTS, "the stroke is longer than the paint bound");
        let mesh = textured_mesh(
            &pts,
            TexturedStroke {
                tool: gridcraft_engine::model::InkTool::Pen,
                width: 2.0,
                pressure: &[],
                tint: Color32::WHITE,
                texture: egui::TextureId::Managed(1),
                aspect: 1.0,
                tile: 100.0,
            },
        );
        let max_u = mesh.vertices.iter().map(|v| v.uv.x).fold(f32::NEG_INFINITY, f32::max);
        assert!((max_u - 4.0).abs() < 1e-3, "four 100-unit legs tile as 4 repeats, not 2: {max_u}");
        // The final unretraced 140→240 leg carries cumulative travel 300→400, so x=190 is at
        // u=3.5 as in the live preview; a chord-wide 0→4 interpolation would put it at 3.0.
        let uv_at_190 = mesh
            .vertices
            .chunks(4)
            .rev()
            .find_map(|seg| {
                let (x0, x1) = (seg[0].pos.x, seg[2].pos.x);
                let (u0, u1) = (seg[0].uv.x, seg[2].uv.x);
                ((x0.min(x1)..=x0.max(x1)).contains(&190.0) && (x1 - x0).abs() > 1e-6).then(|| u0 + (190.0 - x0) / (x1 - x0) * (u1 - u0))
            })
            .expect("a segment covers x=190");
        assert!((uv_at_190 - 3.5).abs() < 1e-3, "x=190 on the final leg keeps u=3.5, not {uv_at_190}");
        // The pinched normal at the x=40 reversal must not taper the final leg: the stroke keeps
        // its full width (2.0) at x=190, as the un-simplified preview paints it.
        let seg = mesh
            .vertices
            .chunks(4)
            .rev()
            .find(|seg| {
                let (x0, x1) = (seg[0].pos.x, seg[2].pos.x);
                (x0.min(x1)..=x0.max(x1)).contains(&190.0) && (x1 - x0).abs() > 1e-6
            })
            .expect("a segment covers x=190");
        let (w0, w1) = ((seg[0].pos - seg[1].pos).length(), (seg[2].pos - seg[3].pos).length());
        let t = (190.0 - seg[0].pos.x) / (seg[2].pos.x - seg[0].pos.x);
        let width = w0 + (w1 - w0) * t;
        assert!((width - 2.0).abs() < 0.05, "full stroke width at x=190, not {width}");
    }

    /// A reversal kept by the sampler stays in the mesh with its shoulders when the point budget
    /// is saturated, instead of being evicted while only its width-localising neighbours remain.
    #[test]
    fn a_budget_saturated_eviction_keeps_the_reversal_and_its_shoulders() {
        let mut pts: Vec<Pos2> = (0..=100).map(|i| pos2(i as f32, 0.0)).collect();
        pts.extend((0..=350).map(|i| pos2(99.0 - i as f32, 0.0)));
        let mut kept = vec![0, 50, 100, 150];
        kept.extend(200..452);
        kept.sort_unstable();
        let out = with_reversal_shoulders(&pts, kept, MAX_PAINT_POINTS, None);
        assert_eq!(out.len(), MAX_PAINT_POINTS);
        for i in [99, 100, 101] {
            assert!(out.contains(&i), "reversal point {i} must stay with its shoulders: {:?}", out.windows(2).min());
        }
        let (min, max) = out.iter().copied().fold((usize::MAX, 0), |(lo, hi), i| (lo.min(i), hi.max(i)));
        assert!(min == 0 && max == 451, "the endpoints also stay: {min}..{max}");
    }

    /// Effect sampling keeps the corners of a retraced path and its full travelled distance, so
    /// built-in bands match the dense preview instead of compressing onto a 200-unit chord.
    #[test]
    fn effect_sampling_keeps_reversals_and_full_travel() {
        let corners = [40.0f32, 140.0, 40.0, 140.0, 240.0];
        let mut pts = Vec::new();
        for w in corners.windows(2) {
            for i in 0..90 {
                let t = i as f32 / 90.0;
                pts.push(pos2(w[0] + (w[1] - w[0]) * t, 0.0));
            }
        }
        pts.push(pos2(corners[4], 0.0));
        let (idx, kept, travel) = effect_samples(&pts, None);
        assert!(kept.len() > 2, "reversal and phase points stay: {} kept", idx.len());
        assert!((travel[0] - 0.0).abs() < 1e-4);
        assert!((travel.last().copied().unwrap_or(0.0) - 400.0).abs() < 1e-2, "full 400-unit travel is kept");
        assert!(kept.iter().any(|p| (p.x - 140.0).abs() < 1.0) && kept.iter().any(|p| (p.x - 40.0).abs() < 1.0));
    }

    /// Unit-length segments after an out-and-back longer than the f32 integer range still add
    /// positive travel, so the effect painters do not skip the stroke's tail.
    #[test]
    fn cumulative_travel_keeps_short_segments_past_f32_rounding() {
        let mut pts = vec![pos2(0.0, 0.0), pos2(8_388_608.0, 0.0), pos2(0.0, 0.0)];
        for i in 1..=100 {
            pts.push(pos2(i as f32, 0.0));
        }
        let travel = cumulative_travel(&pts);
        let last = travel.last().copied().unwrap_or(0.0);
        assert!((last - (16_777_216.0 + 100.0)).abs() < 1e-3, "cumulative travel {last}");
        for pair in travel.windows(2) {
            assert!(pair[1] - pair[0] > 0.0, "every retained segment has positive length");
        }
    }

    /// Even when the retained-point budget runs out, the simplified mesh tiles by the original
    /// path's travelled distance at the points it kept.
    #[test]
    fn a_budget_exhausted_textured_stroke_keeps_its_travelled_distance() {
        let pts: Vec<Pos2> = (0..2000).map(|i| pos2(i as f32 * 0.5, if i % 2 == 0 { 0.0 } else { 10.0 })).collect();
        let total: f32 = pts.windows(2).map(|w| (w[1] - w[0]).length()).sum();
        let mesh = textured_mesh(
            &pts,
            TexturedStroke {
                tool: gridcraft_engine::model::InkTool::Pen,
                width: 2.0,
                pressure: &[],
                tint: Color32::WHITE,
                texture: egui::TextureId::Managed(1),
                aspect: 1.0,
                tile: 100.0,
            },
        );
        assert_eq!(mesh.vertices.len() / 4 + 1, MAX_PAINT_POINTS, "the zigzag uses the whole point budget");
        let max_u = mesh.vertices.iter().map(|v| v.uv.x).fold(f32::NEG_INFINITY, f32::max);
        let expected = total / 100.0;
        assert!((max_u - expected).abs() < 0.05, "the mesh keeps the full travel {expected} after decimation, not {max_u}");
    }

    /// A long tapered stroke keeps its smooth pressure swell when it is decimated.
    #[test]
    fn a_long_tapered_stroke_keeps_its_pressure_swell() {
        let pts: Vec<Pos2> = (0..1000).map(|i| pos2(i as f32, 0.0)).collect();
        let mesh = textured_mesh(
            &pts,
            TexturedStroke {
                tool: gridcraft_engine::model::InkTool::FountainPen,
                width: 4.0,
                pressure: &[],
                tint: Color32::WHITE,
                texture: egui::TextureId::Managed(1),
                aspect: 1.0,
                tile: 4.0,
            },
        );
        let (top, bottom) = mesh.vertices.iter().map(|v| v.pos.y).fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), y| (lo.min(y), hi.max(y)));
        assert!(bottom - top > 3.0, "the swell widens the middle: {top}..{bottom}");
    }

    /// The production measure is not monotone for labels with a line break: egui lays the text out
    /// line by line, so ending a prefix with `\n…` can be narrower than the shorter `iii…`. The
    /// chart's label fitting must not assume otherwise (#1152).
    #[test]
    fn egui_measure_shrinks_when_a_prefix_ends_in_a_line_break() {
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::pinned_font_definitions());
        let mut checked = false;
        // Fonts are ready from the second pass on.
        for _ in 0..2 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let m = EguiMeasure { painter: ui.painter(), z: 1.0 };
                let (short, long) = (m.text_width("iii…", 11.0, false), m.text_width("iiii\n…", 11.0, false));
                checked = long < short;
            });
            out.textures_delta.clear();
        }
        assert!(checked);
    }
}
