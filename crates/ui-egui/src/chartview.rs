//! Floating objects on the sheet: charts (rendered by `gridcraft-chart` into primitives that
//! we paint with egui), pictures, shapes, equations, slicers and form controls (`form_controls.rs`).

use std::sync::Arc;

use egui::epaint::{PathShape, PathStroke};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, StrokeKind, pos2, vec2};
use gridcraft_chart::{ChartLabels, HAlign, Prim, VAlign};
use gridcraft_engine::model::{Anchor, Color, ObjKind, ObjRef, Rotation3d, ShapeKind, Sheet, Workbook};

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

    fn pixels_per_unit(&self) -> f32 {
        self.z * self.painter.ctx().pixels_per_point()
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

/// The text layout a shape's label uses: the same job, font and position [`paint_shape_text`]
/// draws, so the 3-D extrusion lines up with the letters letter-for-letter.
struct ShapeText {
    galley: std::sync::Arc<egui::Galley>,
    pos: Pos2,
    font: FontId,
    color: Color32,
}

fn shape_text_layout(p: &Painter, wb: &Workbook, sp: &gridcraft_engine::model::Shape, r: Rect, z: f32) -> ShapeText {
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
    let width = if f.no_wrap { f32::INFINITY } else { (r.width() - 2.0 * inset).max(1.0) };
    let font = FontId::new(size, family);
    let mut job = egui::text::LayoutJob::simple(sp.text.clone(), font.clone(), color, width);
    job.halign = match align {
        ShapeTextAlign::Left => egui::Align::LEFT,
        ShapeTextAlign::Center => egui::Align::Center,
        ShapeTextAlign::Right => egui::Align::RIGHT,
    };
    let galley = p.layout_job(job);
    let x = match align {
        ShapeTextAlign::Left => r.left() + inset,
        ShapeTextAlign::Center => r.center().x,
        ShapeTextAlign::Right => r.right() - inset,
    };
    let y = match anchor {
        ShapeTextAnchor::Top => r.top() + inset,
        ShapeTextAnchor::Middle => r.center().y - galley.size().y / 2.0,
        ShapeTextAnchor::Bottom => r.bottom() - inset - galley.size().y,
    };
    ShapeText { galley, pos: pos2(x, y), font, color }
}

/// Paints a shape's 3-D solid. A shape with a real fill gets its card extruded through the
/// shared renderer (sides, bevel rim, front, material/light/camera); a fill-less WordArt gets
/// its glyph outlines extruded instead, so no gray card appears where Excel shows only letters.
/// Returns the glyph-path bevel rim strokes to paint after the text pass — the rim sits on the
/// letter faces, which that pass draws.
fn effective_rotation(rot: &Rotation3d) -> bool {
    [rot.x, rot.y, rot.z].into_iter().any(|v| v.is_finite() && v.rem_euclid(360.0) != 0.0)
}

/// The nonzero camera rotation a WordArt/TextBox paints its card and text with, if any.
fn camera_rotation(sp: &gridcraft_engine::model::Shape) -> Option<&Rotation3d> {
    if !matches!(sp.kind, ShapeKind::WordArt | ShapeKind::TextBox) {
        return None;
    }
    sp.format.three_d.as_ref()?.scene.as_ref()?.camera.rotation.as_ref().filter(|rot| effective_rotation(rot))
}

/// The shared extruder's shape and scene configuration for a shape's 3-D format.
fn card_3d_model(
    sp: &gridcraft_engine::model::Shape,
    z: f32,
) -> Option<(craft_drawingml::chart3d::Shape3D, Option<craft_drawingml::chart3d::Scene3D>)> {
    let td = sp.format.three_d.as_ref()?;
    let bevel = |b: &gridcraft_engine::model::Bevel3d| craft_drawingml::chart3d::Bevel {
        width: f64::from(b.width) * 96.0 / 72.0 * f64::from(z),
        height: f64::from(b.height) * 96.0 / 72.0 * f64::from(z),
        preset: b.preset.xml().to_string(),
    };
    let shape = craft_drawingml::chart3d::Shape3D {
        bevel_top: td.format.bevel_top.as_ref().map(bevel),
        bevel_bottom: td.format.bevel_bottom.as_ref().map(bevel),
        material: td.format.material.clone(),
        extrusion_height: td.format.extrusion_height.map(f64::from),
        contour_width: td.format.contour_width.map(f64::from),
        z: td.format.z.map(f64::from),
    };
    let scene = td.scene.as_ref().map(|scene| craft_drawingml::chart3d::Scene3D {
        camera: craft_drawingml::chart3d::Camera3D {
            preset: scene.camera.preset.clone(),
            fov: scene.camera.fov.map(f64::from),
            zoom: scene.camera.zoom.map(f64::from),
            rotation: scene.camera.rotation.as_ref().map(|r| craft_drawingml::chart3d::Rotation3D {
                x: f64::from(r.x),
                y: f64::from(r.y),
                z: f64::from(r.z),
            }),
        },
        light: craft_drawingml::chart3d::LightRig {
            rig: scene.light.rig.clone(),
            direction: scene.light.direction.clone(),
            rotation: scene.light.rotation.as_ref().map(|r| craft_drawingml::chart3d::Rotation3D {
                x: f64::from(r.x),
                y: f64::from(r.y),
                z: f64::from(r.z),
            }),
        },
        backdrop: scene.backdrop.clone(),
    });
    Some((shape, scene))
}

/// The card front colour the shared extruder paints, used for hollow letter interiors too.
fn shaded_card_front(sp: &gridcraft_engine::model::Shape, base: Color32, z: f32) -> Color32 {
    let Some((shape, scene)) = card_3d_model(sp, z) else { return base };
    let c = craft_drawingml::chart3d::render::Shading::new(Some(&shape), scene.as_ref())
        .color([base.r(), base.g(), base.b(), 255], craft_drawingml::chart3d::render::FaceKind::Front);
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], base.a())
}

fn paint_wordart_extrusion(
    p: &Painter,
    wb: &Workbook,
    sp: &gridcraft_engine::model::Shape,
    r: Rect,
    z: f32,
    fill: Color32,
    paint_glyphs: bool,
) -> Vec<egui::Shape> {
    use craft_drawingml::chart3d::render;
    let Some(td) = &sp.format.three_d else { return Vec::new() };
    let Some((shape, scene)) = card_3d_model(sp, z) else { return Vec::new() };
    // The depth the file says and the renderers draw: the 6 pt default when none is stored.
    let depth = f64::from(td.format.extrusion_height.unwrap_or(6.0)) * 96.0 / 72.0 * f64::from(z);
    let rotation = camera_rotation(sp);
    // The same effective-frame rule as export: an absent txBox is true for text shapes, so a
    // save/reopen cannot switch a card to glyph extrusion. Only Some(false) forces a frame.
    let text_box_frame = sp.format.text_box_frame(sp.kind);
    if fill != Color32::TRANSPARENT || !text_box_frame {
        // Artwork drawn on the sheet keeps its light values whatever the UI theme.
        let base = if fill == Color32::TRANSPARENT { Tokens::light().wordart_card } else { fill };
        let rgba = [base.r(), base.g(), base.b(), base.a()];
        let mut outline = vec![
            [f64::from(r.left()), f64::from(r.top())],
            [f64::from(r.right()), f64::from(r.top())],
            [f64::from(r.right()), f64::from(r.bottom())],
            [f64::from(r.left()), f64::from(r.bottom())],
        ];
        if let Some(rot) = rotation {
            for q in &mut outline {
                *q = crate::wordart_glyphs::project(*q, [f64::from(r.center().x), f64::from(r.center().y)], (rot.x, rot.y, rot.z));
            }
        }
        // Sides and front first, the bevel rim last: the extruder emits the rim inset inside the
        // front polygon, so a front painted after it would hide the bevel completely.
        let faces = render::extrude_outline(&outline, depth, Some(&shape), scene.as_ref(), rgba).faces;
        let mut rim = Vec::new();
        for face in &faces {
            if let render::Face::Polygon { points, fill, depth: d, .. } = face {
                if *d > 0.0 && *d < 1.0 {
                    rim.push((points, fill));
                    continue;
                }
                let pts: Vec<Pos2> = points.iter().map(|q| pos2(q[0] as f32, q[1] as f32)).collect();
                if pts.len() >= 3 {
                    p.add(PathShape::convex_polygon(pts, Color32::from_rgba_unmultiplied(fill[0], fill[1], fill[2], fill[3]), Stroke::NONE));
                }
            }
        }
        for (points, fill) in rim {
            let pts: Vec<Pos2> = points.iter().map(|q| pos2(q[0] as f32, q[1] as f32)).collect();
            if pts.len() >= 3 {
                p.add(PathShape::convex_polygon(pts, Color32::from_rgba_unmultiplied(fill[0], fill[1], fill[2], fill[3]), Stroke::NONE));
            }
        }
        return Vec::new();
    }
    // Fill-less WordArt: extrude the letters' contours, then the text pass paints their fronts.
    if !paint_glyphs {
        return Vec::new();
    }
    let text = shape_text_layout(p, wb, sp, r, z);
    let mut glyphs = Vec::new();
    for row in &text.galley.rows {
        for glyph in &row.glyphs {
            let origin = pos2(text.pos.x + row.pos.x + glyph.pos.x, text.pos.y + row.pos.y + glyph.pos.y);
            glyphs.push(crate::wordart_glyphs::Glyph { ch: glyph.chr, origin, size: text.font.size });
        }
    }
    let definitions = p.ctx().fonts(|fonts| fonts.definitions().clone());
    let mut shapes = crate::wordart_glyphs::outlines(&definitions, &text.font.family, &glyphs);
    if let Some(rot) = rotation {
        crate::wordart_glyphs::rotate(&mut shapes, r.center(), (rot.x, rot.y, rot.z));
    }
    let rgba = {
        // Artwork drawn on the sheet keeps its light values whatever the UI theme.
        let c = Tokens::light().wordart_extrusion;
        [c.r(), c.g(), c.b(), 255]
    };
    let rim_width = td.format.bevel_top.as_ref().map_or(0.0, |b| (b.width.min(b.height) * z / 3.0).clamp(0.5, 6.0));
    let mut rim = Vec::new();
    let mut extrude = |contour: &[[f32; 2]], hole: bool| {
        let outline: Vec<[f64; 2]> = contour.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect();
        for face in render::extrude_outline(&outline, depth, Some(&shape), scene.as_ref(), rgba).faces {
            let render::Face::Polygon { points, fill, depth: d, .. } = face else { continue };
            let pts: Vec<Pos2> = points.iter().map(|q| pos2(q[0] as f32, q[1] as f32)).collect();
            if pts.len() < 3 {
                continue;
            }
            let fill = Color32::from_rgba_unmultiplied(fill[0], fill[1], fill[2], fill[3]);
            if d >= 1.0 {
                p.add(PathShape::convex_polygon(pts, fill, Stroke::NONE));
            } else if d > 0.0 && !hole && rim_width > 0.0 {
                rim.push(PathShape::closed_line(pts, PathStroke::new(rim_width, fill)));
            }
        }
    };
    for glyph in &shapes {
        for (i, contour) in glyph.contours.iter().enumerate() {
            let hole = glyph.hole.get(i).copied().unwrap_or(false);
            if rotation.is_none() && sp.rotation == 0.0 {
                // The unprojected front text is clipped to the local frame; clip the extruded
                // contours too, so glyphs below/outside the frame leave no side faces. The depth
                // extrusion itself still extends outward from the clipped contour.
                let clipped = clip_polygon_rect(contour, r);
                if clipped.len() >= 3 {
                    extrude(&clipped, hole);
                }
            } else {
                extrude(contour, hole);
            }
        }
    }
    // The fronts arrive with the text pass below; the rim draws over them, so it waits.
    rim.into_iter().map(egui::Shape::Path).collect()
}

/// Tessellates `shape` and projects every vertex through the camera map
/// ([`crate::wordart_glyphs::project`]) about `center`, so the front letters share the card's
/// silhouette instead of staying full-size and axis-aligned behind it.
fn text_mesh(p: &Painter, shape: &egui::epaint::TextShape, center: Pos2, rot: (f32, f32, f32)) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    let mut tess = egui::epaint::Tessellator::new(
        p.ctx().pixels_per_point(),
        egui::epaint::TessellationOptions::default(),
        p.ctx().fonts(|f| f.font_image_size()),
        Vec::new(),
    );
    tess.tessellate_text(shape, &mut mesh);
    let center = [f64::from(center.x), f64::from(center.y)];
    for v in &mut mesh.vertices {
        let [x, y] = crate::wordart_glyphs::project([f64::from(v.pos.x), f64::from(v.pos.y)], center, rot);
        v.pos = pos2(x as f32, y as f32);
    }
    mesh
}

/// A shape's text with its formatting: size, bold/italic, typeface, colour, outline, horizontal
/// alignment and vertical anchor. Shapes other than text boxes default to white text centred in
/// the shape; text boxes to black text at the top left. With a 3-D camera rotation the text is
/// drawn as a projected mesh — through the same projection as the card and glyph outlines — so
/// the front letters rotate and foreshorten with the solid behind them.
fn paint_shape_text(p: &Painter, wb: &Workbook, sp: &gridcraft_engine::model::Shape, r: Rect, z: f32) {
    let f = &sp.format;
    let text = shape_text_layout(p, wb, sp, r, z);
    let (g, color, size) = (text.galley, text.color, text.font.size);
    // Only WordArt and text boxes paint a projected card; other kinds keep a flat label.
    let rot = camera_rotation(sp).map(|r| (r.x, r.y, r.z));
    let local_clip = p.with_clip_rect(r.intersect(p.clip_rect()));
    let sheet_clip = p.with_clip_rect(p.clip_rect());
    let draw = |pos: Pos2, g: std::sync::Arc<egui::Galley>, color: Color32| {
        // The galley carries the layout's own colour; the tessellator only honours an override.
        let shape = egui::epaint::TextShape::new(pos, g, color).with_override_text_color(color);
        match rot {
            // A projected front can extend far beyond the original short rectangle, so it is
            // clipped to the sheet instead of the unprojected frame.
            None => local_clip.add(shape),
            Some(rot) => sheet_clip.add(text_mesh(p, &shape, r.center(), rot)),
        }
    };
    if let Some(sc) = f.text_shadow.and_then(|c| c.resolve(&wb.theme)).map(theme::color32) {
        let d = (size * 0.05).clamp(1.0, 24.0);
        draw(text.pos + vec2(d, d), g.clone(), sc);
    }
    // The configured outline colour, when it resolves: the copies below and the hollow front
    // styling both depend on those copies actually drawing.
    // A 3-D WordArt always saves with a text outline (Excel needs it to extrude the letters), so
    // the renderers use the same effective outline instead of showing solid text until a save.
    let outline = f
        .text_outline
        .or_else(|| (sp.kind == ShapeKind::WordArt && f.three_d.is_some() && !f.outline_removed).then_some((Color::Rgb(0x1F3864), 1.5)))
        .and_then(|(c, w)| c.resolve(&wb.theme).map(theme::color32).map(|c| (c, w)));
    // A 3-D WordArt's letters are hollow only while the outline draws them. With a card the
    // outline is eight filled copies under a card-coloured front; with no card the interior must
    // stay transparent, so the glyph contours themselves are stroked instead.
    let hollow = (sp.kind == ShapeKind::WordArt && f.three_d.is_some() && outline.is_some()).then(|| {
        // The same effective-frame rule as the extrusion above: an absent txBox is Excel's text
        // frame, so only Some(false) or a fill makes a card behind the hollow letters.
        let text_box_frame = f.text_box_frame(sp.kind);
        !text_box_frame || sp.fill.resolve(&wb.theme).is_some()
    });
    if let Some((oc, w)) = outline {
        if hollow == Some(false) {
            let glyphs: Vec<crate::wordart_glyphs::Glyph> = g
                .rows
                .iter()
                .flat_map(|row| {
                    row.glyphs.iter().map(move |glyph| crate::wordart_glyphs::Glyph {
                        ch: glyph.chr,
                        origin: pos2(text.pos.x + row.pos.x + glyph.pos.x, text.pos.y + row.pos.y + glyph.pos.y),
                        size,
                    })
                })
                .collect();
            let definitions = p.ctx().fonts(|fonts| fonts.definitions().clone());
            let extracted = crate::wordart_glyphs::outlines_hollow(&definitions, &text.font.family, &glyphs);
            let mut paths = extracted.shapes;
            if let Some(rot) = rot {
                crate::wordart_glyphs::rotate(&mut paths, r.center(), rot);
            }
            let width = (w * 96.0 / 72.0 * z).clamp(0.5, 20.0);
            let mut placeholder_count = 0usize;
            // Unprojected contours stay inside the frame, as the outline copies did.
            let target = if rot.is_some() { &sheet_clip } else { &local_clip };
            for glyph in &paths {
                for contour in &glyph.contours {
                    let pts: Vec<Pos2> = contour.iter().map(|q| pos2(q[0], q[1])).collect();
                    target.add(PathShape::closed_line(pts, PathStroke::new(width, oc)));
                }
            }
            for idx in extracted.omitted {
                if placeholder_count >= MAX_OMITTED_PLACEHOLDERS {
                    break;
                }
                let Some(glyph) = glyphs.get(idx) else { continue };
                if !glyph_needs_placeholder(glyph.ch) {
                    continue;
                }
                let top = glyph.origin.y - glyph.size * 0.8;
                let corners = [
                    pos2(glyph.origin.x, top),
                    pos2(glyph.origin.x + glyph.size * 0.55, top),
                    pos2(glyph.origin.x + glyph.size * 0.55, top + glyph.size),
                    pos2(glyph.origin.x, top + glyph.size),
                ];
                let center = [f64::from(r.center().x), f64::from(r.center().y)];
                let pts: Vec<Pos2> = corners
                    .iter()
                    .map(|p| {
                        let [x, y] = if let Some(rot) = rot {
                            crate::wordart_glyphs::project([f64::from(p.x), f64::from(p.y)], center, rot)
                        } else {
                            [f64::from(p.x), f64::from(p.y)]
                        };
                        pos2(x as f32, y as f32)
                    })
                    .collect();
                let (mut lo, mut hi) = (pts[0], pts[0]);
                for p in &pts {
                    lo.x = lo.x.min(p.x);
                    lo.y = lo.y.min(p.y);
                    hi.x = hi.x.max(p.x);
                    hi.y = hi.y.max(p.y);
                }
                if !Rect::from_min_max(lo, hi).intersects(target.clip_rect()) {
                    continue;
                }
                target.add(PathShape::closed_line(pts, PathStroke::new(width, oc)));
                placeholder_count += 1;
            }
        } else {
            let d = (w * 96.0 / 72.0 * z / 2.0).clamp(0.5, 20.0);
            for (dx, dy) in [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (0.0, 1.0), (1.0, 1.0)] {
                draw(text.pos + vec2(dx * d, dy * d), g.clone(), oc);
            }
        }
    }
    // With no card the interior stays unpainted (the stroked outline above is the whole mark);
    // otherwise the card colour fills the hollow letters, as Excel paints a:noFill run text.
    let fill = match hollow {
        Some(true) => {
            // Artwork drawn on the sheet keeps its light values whatever the UI theme.
            let base = sp.fill.resolve(&wb.theme).map(theme::color32).unwrap_or(Tokens::light().wordart_card);
            if sp.format.three_d.is_some() { shaded_card_front(sp, base, z) } else { base }
        }
        Some(false) => Color32::TRANSPARENT,
        None => color,
    };
    if fill != Color32::TRANSPARENT {
        draw(text.pos, g, fill);
    }
}

/// A rectangle or text box's flat paint.
#[derive(Clone, Copy)]
struct BoxPaint {
    fill: Color32,
    line: Color32,
    stroke_w: f32,
    editing: bool,
}

/// A rectangle or text box: its flat fill/border, replaced by the projected card when a camera
/// rotation draws one, plus a text box's 3-D letters (their rim returns for the text pass).
fn paint_box_shape(p: &Painter, wb: &Workbook, sp: &gridcraft_engine::model::Shape, r: Rect, z: f32, paint: BoxPaint) -> Vec<egui::Shape> {
    let BoxPaint { fill, line, stroke_w, .. } = paint;
    // A rotated 3-D TextBox's front is painted by the projected card; painting the original
    // rectangle too leaves its flat fill and border beside the solid.
    let projected_card = sp.kind == ShapeKind::TextBox && camera_rotation(sp).is_some();
    let fill_less_frame =
        sp.kind == ShapeKind::TextBox && sp.format.three_d.is_some() && fill == Color32::TRANSPARENT && sp.format.text_box_frame(sp.kind);
    if !projected_card {
        p.rect_filled(r, 0.0, fill);
        if !fill_less_frame {
            p.rect_stroke(r, 0.0, Stroke::new(stroke_w, line), StrokeKind::Inside);
        }
    }
    if sp.kind == ShapeKind::TextBox && sp.format.three_d.is_some() { paint_textbox_3d(p, wb, sp, r, z, paint) } else { Vec::new() }
}

/// A text box's 3-D form: the extruded card/letters plus, for a camera rotation, the projected
/// frame (the card faces themselves have no stroke).
fn paint_textbox_3d(p: &Painter, wb: &Workbook, sp: &gridcraft_engine::model::Shape, r: Rect, z: f32, paint: BoxPaint) -> Vec<egui::Shape> {
    let mut rim = paint_wordart_extrusion(p, wb, sp, r, z, paint.fill, !paint.editing);
    // The card covers the flat border: queue the frame after it, projected when the camera turns
    // (an unrotated frame keeps the border on the card's edge).
    let rot = sp.format.three_d.as_ref().and_then(|td| td.scene.as_ref()).and_then(|s| s.camera.rotation.as_ref());
    let rot = rot.map_or((0.0, 0.0, 0.0), |rot| (rot.x, rot.y, rot.z));
    rim.push(projected_frame(r, rot, Stroke::new(paint.stroke_w, paint.line)));
    rim
}

/// A WordArt card with an explicit frame line paints its border above the card faces; glyph-only
/// WordArt (transparent fill with a text frame) and Auto/no_line shapes add no frame.
fn wordart_card_frame(sp: &gridcraft_engine::model::Shape, r: Rect, fill: Color32, line: Color32, stroke_w: f32) -> Option<egui::Shape> {
    let card = fill != Color32::TRANSPARENT || !sp.format.text_box_frame(sp.kind);
    if !card || sp.format.no_line || matches!(sp.line, gridcraft_engine::model::Color::Auto) {
        return None;
    }
    let rot = crate::chartview::camera_rotation(sp).map_or((0.0, 0.0, 0.0), |rot| (rot.x, rot.y, rot.z));
    Some(projected_frame(r, rot, Stroke::new(stroke_w, line)))
}

/// A frame stroke for a camera-projected shape: the anchor corners through the same projection
/// as the card, drawn above the card faces.
fn projected_frame(r: Rect, rot: (f32, f32, f32), stroke: Stroke) -> egui::Shape {
    let centre = [f64::from(r.center().x), f64::from(r.center().y)];
    let corners = [[r.left(), r.top()], [r.right(), r.top()], [r.right(), r.bottom()], [r.left(), r.bottom()]];
    let pts: Vec<Pos2> = corners
        .map(|q| {
            let p = crate::wordart_glyphs::project([f64::from(q[0]), f64::from(q[1])], centre, rot);
            pos2(p[0] as f32, p[1] as f32)
        })
        .to_vec();
    PathShape::closed_line(pts, PathStroke::new(stroke.width, stroke.color)).into()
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
    let mut names = || app.name_volatility.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(wb);
    if gridcraft_chart::has_volatile_series_with(wb, si, ch, &mut names) {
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

/// Upper bound on hollow placeholder outlines painted for glyphs the extraction omitted.
const MAX_OMITTED_PLACEHOLDERS: usize = 256;

/// Whether an omitted glyph gets a visible hollow placeholder: whitespace, control characters and
/// invisible Unicode format characters (zero-width space/joiner, bidi controls, BOM, soft hyphen,
/// combining grapheme joiner) do not.
fn glyph_needs_placeholder(ch: char) -> bool {
    !ch.is_whitespace()
        && !ch.is_control()
        && !matches!(
            ch,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

/// Clips a closed polygon to an axis-aligned rectangle (Sutherland-Hodgman).
fn clip_polygon_rect(points: &[[f32; 2]], rect: Rect) -> Vec<[f32; 2]> {
    let mut pts = points.to_vec();
    let planes = [(1.0, 0.0, rect.left()), (-1.0, 0.0, -rect.right()), (0.0, 1.0, rect.top()), (0.0, -1.0, -rect.bottom())];
    for (a, b, c) in planes {
        if pts.is_empty() {
            break;
        }
        let mut out = Vec::with_capacity(pts.len() + 1);
        let n = pts.len();
        for i in 0..n {
            let prev = pts[(i + n - 1) % n];
            let cur = pts[i];
            let prev_in = a * prev[0] + b * prev[1] >= c;
            let cur_in = a * cur[0] + b * cur[1] >= c;
            if prev_in != cur_in {
                let dp = a * prev[0] + b * prev[1] - c;
                let dc = a * cur[0] + b * cur[1] - c;
                let denom = dp - dc;
                if denom.abs() > 1e-9 {
                    let t = dp / denom;
                    out.push([prev[0] + (cur[0] - prev[0]) * t, prev[1] + (cur[1] - prev[1]) * t]);
                }
            }
            if cur_in {
                out.push(cur);
            }
        }
        pts = out;
    }
    pts
}

/// Conservative bounds a shape can paint into: anchor, projected/rotated corners, text overflow and
/// extrusion reach. Used to cull shapes off the viewport without rendering distant rotated ones.
fn shape_cull_rect(sp: &gridcraft_engine::model::Shape, wb: &Workbook, r: Rect, z: f32) -> Rect {
    let camera = camera_rotation(sp);
    let font_px = sp.format.font_size.map_or(14.0, |pt| pt * 96.0 / 72.0).clamp(1.0, 2000.0) * z;
    // Only camera projection or an object rotation lets text paint outside its frame; ordinary
    // unrotated shapes clip their label to the frame, so they need no text-overflow slack.
    let may_overflow = camera.is_some() || sp.rotation != 0.0;
    let slack = if sp.text.is_empty() || !may_overflow { 0.0 } else { (sp.text.chars().count() as f32 * font_px * 1.2).max(font_px) };
    let depth = f64::from(sp.format.three_d.as_ref().and_then(|td| td.format.extrusion_height).unwrap_or(6.0)) * 96.0 / 72.0 * f64::from(z);
    let reach = if sp.format.three_d.is_some() && depth.is_finite() { depth.abs() as f32 * 1.35 } else { 0.0 };
    // The outline/frame stroke is centered on its path and painted after projection.
    let stroke_w = match sp.format.stroke_width_pt() {
        Some(w) => w as f32 * (4.0 / 3.0) * z,
        None => 0.75 * (4.0 / 3.0) * z,
    };
    let stroke_half = stroke_w.max(1.0) * 0.5;
    // Hollow 3-D WordArt strokes its contours (or offsets outline copies) in view space; include
    // the effective outline reach using the same resolution and clamps as the text pass.
    let outline = sp.format.text_outline.or_else(|| {
        (sp.kind == ShapeKind::WordArt && sp.format.three_d.is_some() && !sp.format.outline_removed).then_some((Color::Rgb(0x1F3864), 1.5))
    });
    let outline_w = outline.filter(|(c, _)| c.resolve(&wb.theme).is_some()).map_or(0.0, |(_, w)| w);
    let outline_post = if sp.kind == ShapeKind::WordArt && sp.format.three_d.is_some() && outline_w > 0.0 {
        let text_box_frame = sp.format.text_box_frame(sp.kind);
        let hollow = !text_box_frame || sp.fill.resolve(&wb.theme).is_some();
        let scaled = outline_w * 96.0 / 72.0 * z;
        if hollow { (scaled / 2.0).clamp(0.5, 20.0) } else { scaled.clamp(0.5, 20.0) * 0.5 }
    } else {
        0.0
    };
    let pre = slack + 2.0;
    let center = r.center();
    let (cx, cy) = (f64::from(center.x), f64::from(center.y));
    let (rx0, ry0, rx1, ry1) = (r.min.x - pre, r.min.y - pre, r.max.x + pre, r.max.y + pre);
    let (mut lo_x, mut lo_y, mut hi_x, mut hi_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for [px, py] in [[rx0, ry0], [rx1, ry0], [rx1, ry1], [rx0, ry1]] {
        let [qx, qy] = match camera {
            Some(rot) => crate::wordart_glyphs::project([f64::from(px), f64::from(py)], [cx, cy], (rot.x, rot.y, rot.z)),
            None => [f64::from(px), f64::from(py)],
        };
        let (qx, qy) = (qx as f32, qy as f32);
        lo_x = lo_x.min(qx);
        lo_y = lo_y.min(qy);
        hi_x = hi_x.max(qx);
        hi_y = hi_y.max(qy);
    }
    // Extrusion offsets, the centered frame stroke and a hollow outline stroke are in view space,
    // after projection.
    let post = reach + stroke_half + outline_post;
    let (lo_x, lo_y, hi_x, hi_y) = (lo_x - post, lo_y - post, hi_x + post, hi_y + post);
    let angle = if sp.rotation.is_finite() { sp.rotation.to_radians() } else { 0.0 };
    let (sn, cs) = angle.sin_cos();
    let (mut out_x0, mut out_y0, mut out_x1, mut out_y1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for [qx, qy] in [[lo_x, lo_y], [hi_x, lo_y], [hi_x, hi_y], [lo_x, hi_y]] {
        let dx = (qx - center.x) * cs - (qy - center.y) * sn;
        let dy = (qx - center.x) * sn + (qy - center.y) * cs;
        let (tx, ty) = (center.x + dx, center.y + dy);
        out_x0 = out_x0.min(tx);
        out_y0 = out_y0.min(ty);
        out_x1 = out_x1.max(tx);
        out_y1 = out_y1.max(ty);
    }
    Rect::from_min_max(pos2(out_x0, out_y0), pos2(out_x1, out_y1))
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
        // A rotated camera projects the card and letters outside the anchor; an unrotated
        // card's extrusion also reaches down and right past it.
        let cull = shape_cull_rect(sp, wb, r, geo.z);
        if !cull.intersects(p.clip_rect()) {
            continue;
        }
        let start = p.add(egui::Shape::Noop);
        let editing = app.editing_text_box(sp.id);
        let mut label = true;
        // The glyph-path bevel rim draws over the letter faces, so it waits for the text pass.
        let mut rim: Vec<egui::Shape> = Vec::new();
        let fill = sp.fill.resolve(&wb.theme).map(theme::color32).unwrap_or(Color32::TRANSPARENT);
        let line =
            if sp.format.no_line { Color32::TRANSPARENT } else { sp.line.resolve(&wb.theme).map(theme::color32).unwrap_or(Color32::DARK_GRAY) };
        // The authored width, with DrawingML zero as a device hairline. Absent renders as the
        // exported default (9525 EMU, 0.75 pt), so saving and reopening a shape keeps its outline.
        let stroke_w = match sp.format.stroke_width_pt() {
            Some(0.0) => p.pixels_per_point().recip(),
            Some(w) => w as f32 * (4.0 / 3.0) * geo.z,
            None => 0.75 * (4.0 / 3.0) * geo.z,
        };
        match sp.kind {
            // WordArt is only its text (no fill or outline of its own); a 3-D format
            // extrudes the letters behind it through the shared craft-libs helper.
            ShapeKind::WordArt => {
                if sp.format.three_d.is_some() {
                    rim = paint_wordart_extrusion(p, wb, sp, r, geo.z, fill, !editing);
                    if let Some(frame) = wordart_card_frame(sp, r, fill, line, stroke_w) {
                        rim.push(frame);
                    }
                }
            }
            ShapeKind::Rectangle | ShapeKind::TextBox => {
                rim = paint_box_shape(p, wb, sp, r, geo.z, BoxPaint { fill, line, stroke_w, editing });
            }
            ShapeKind::RoundedRectangle => {
                p.rect_filled(r, 10.0 * geo.z, fill);
                p.rect_stroke(r, 10.0 * geo.z, Stroke::new(stroke_w, line), StrokeKind::Inside);
            }
            ShapeKind::Ellipse => {
                let pts: Vec<Pos2> = (0..64)
                    .map(|i| {
                        let a = i as f32 / 64.0 * std::f32::consts::TAU;
                        pos2(r.center().x + r.width() / 2.0 * a.cos(), r.center().y + r.height() / 2.0 * a.sin())
                    })
                    .collect();
                p.add(PathShape::convex_polygon(pts, fill, Stroke::new(stroke_w, line)));
            }
            ShapeKind::Triangle => {
                p.add(PathShape::convex_polygon(
                    vec![pos2(r.center().x, r.top()), r.right_bottom(), r.left_bottom()],
                    fill,
                    Stroke::new(stroke_w, line),
                ));
            }
            ShapeKind::Ink => {
                let pt = gridcraft_engine::cmd::draw::ink_width(sp);
                let w = pt * geo.z;
                let pts: Vec<Pos2> =
                    gridcraft_engine::cmd::draw::ink_points(sp).iter().map(|q| pos2(r.left() + q[0] * geo.z, r.top() + q[1] * geo.z)).collect();
                if pts.len() >= 2 {
                    let col = ink_color(line, pt);
                    p.add(PathShape::line(pts, PathStroke::new(w, col)));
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
                let lw = match sp.format.stroke_width_pt() {
                    Some(0.0) => p.pixels_per_point().recip(),
                    Some(w) => w as f32 * (4.0 / 3.0) * geo.z,
                    None => 2.0,
                };
                p.line_segment([r.left_top(), r.right_bottom()], Stroke::new(lw, line));
                if sp.kind == ShapeKind::Arrow {
                    let d = (r.right_bottom() - r.left_top()).normalized();
                    let n = vec2(-d.y, d.x);
                    let tip = r.right_bottom();
                    p.add(PathShape::convex_polygon(vec![tip, tip - d * 10.0 + n * 5.0, tip - d * 10.0 - n * 5.0], line, Stroke::NONE));
                }
            }
        }
        if label && !sp.text.is_empty() && !editing {
            paint_shape_text(p, wb, sp, r, geo.z);
        }
        for shape in rim {
            p.add(shape);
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
        Shape::PaintChunk(chunk) => std::sync::Arc::make_mut(chunk).iter_mut().for_each(|clipped| turn_shape(&mut clipped.shape, c, deg)),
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

    /// The front letters share the card's silhouette: with a camera rotation the text draws as a
    /// mesh whose vertices are the plain tessellation put through `project` — the same function
    /// the card outline and the glyph outlines take (#5184 review, "Camera rotation rotates the
    /// extrusion outline but not the front letters").
    #[test]
    fn the_front_text_mesh_projects_with_the_card() {
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::pinned_font_definitions());
        let mut checked = false;
        // Fonts are ready from the second pass on.
        for _ in 0..2 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let p = ui.painter();
                let job =
                    egui::text::LayoutJob::simple("WordArt".into(), egui::FontId::new(24.0, egui::FontFamily::Proportional), Color32::WHITE, 400.0);
                let galley = p.layout_job(job);
                let ts = egui::epaint::TextShape::new(pos2(30.0, 40.0), galley, Color32::WHITE);
                let mut raw = egui::Mesh::default();
                let mut tess = egui::epaint::Tessellator::new(
                    p.ctx().pixels_per_point(),
                    egui::epaint::TessellationOptions::default(),
                    p.ctx().fonts(|f| f.font_image_size()),
                    Vec::new(),
                );
                tess.tessellate_text(&ts, &mut raw);
                assert!(!raw.vertices.is_empty(), "the word laid out");
                let rot = (12.0, 340.0, 0.0);
                let spun = text_mesh(p, &ts, pos2(100.0, 50.0), rot);
                assert_eq!(spun.vertices.len(), raw.vertices.len());
                let per_vertex = raw.vertices.iter().zip(&spun.vertices).all(|(a, b)| {
                    let want = crate::wordart_glyphs::project([f64::from(a.pos.x), f64::from(a.pos.y)], [100.0, 50.0], rot);
                    (f64::from(b.pos.x) - want[0]).abs() < 1e-3 && (f64::from(b.pos.y) - want[1]).abs() < 1e-3
                });
                let moved = raw.vertices.iter().zip(&spun.vertices).any(|(a, b)| (a.pos - b.pos).length() > 0.5);
                checked = per_vertex && moved;
            });
            out.textures_delta.clear();
        }
        assert!(checked, "every vertex moved exactly with the card's projection");
    }

    #[test]
    fn cull_bounds_include_projected_stroke_and_view_space_extrusion() {
        use gridcraft_engine::model::{Anchor, Camera3d, Color, Rotation3d, Scene3d, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};
        let make = |depth: f32| Shape {
            id: 1,
            kind: ShapeKind::TextBox,
            anchor: Anchor::default(),
            fill: Color::Auto,
            line: Color::Rgb(0x112233),
            text: String::new(),
            format: ShapeFormat {
                line_width_pt: Some(30.0),
                three_d: Some(Shape3d {
                    format: Sp3d { extrusion_height: Some(depth), ..Sp3d::default() },
                    scene: Some(Scene3d {
                        camera: Camera3d { rotation: Some(Rotation3d { x: 0.0, y: 0.0, z: 90.0 }), ..Camera3d::default() },
                        ..Scene3d::default()
                    }),
                }),
                ..ShapeFormat::default()
            },
            rotation: 0.0,
            math: Default::default(),
        };
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 40.0));
        let wb = Workbook::new();
        let stroke = shape_cull_rect(&make(0.0), &wb, r, 1.0);
        assert!(stroke.bottom() >= 89.5, "a 30 pt stroke reaches below the projected frame: {stroke:?}");
        let mut hollow = make(0.0);
        hollow.kind = ShapeKind::WordArt;
        hollow.fill = Color::Auto;
        hollow.format.line_width_pt = None;
        hollow.format.text_outline = Some((Color::Rgb(0x112233), 30.0));
        hollow.format.tx_box = Some(true);
        let hollow = shape_cull_rect(&hollow, &wb, r, 1.0);
        assert!(hollow.bottom() >= 80.0, "a hollow outlined WordArt includes the view-space stroke: {hollow:?}");
        let extruded = shape_cull_rect(&make(96.0), &wb, r, 1.0);
        assert!(extruded.bottom() >= 240.0, "projected 3-D extrusion reach is included in view space: {extruded:?}");
    }

    #[test]
    fn editing_text_suppresses_glyph_extrusion() {
        use gridcraft_engine::model::{Anchor, Color, Shape, Shape3d, ShapeFormat, ShapeKind};
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::pinned_font_definitions());
        let wb = Workbook::new();
        let shape = Shape {
            id: 1,
            kind: ShapeKind::TextBox,
            anchor: Anchor::default(),
            fill: Color::Auto,
            line: Color::Auto,
            text: "A".into(),
            format: ShapeFormat { three_d: Some(Shape3d::default()), ..ShapeFormat::default() },
            rotation: 0.0,
            math: Default::default(),
        };
        let paths = |out: &egui::FullOutput| out.shapes.iter().filter(|s| matches!(s.shape, egui::Shape::Path(_))).count();
        let (mut disabled, mut enabled) = (0, 0);
        for _ in 0..2 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                paint_wordart_extrusion(
                    ui.painter(),
                    &wb,
                    &shape,
                    Rect::from_min_size(pos2(0.0, 0.0), vec2(120.0, 60.0)),
                    1.0,
                    Color32::TRANSPARENT,
                    false,
                );
            });
            out.textures_delta.clear();
            disabled = paths(&out);
            let mut out = ctx.run_ui(Default::default(), |ui| {
                paint_wordart_extrusion(
                    ui.painter(),
                    &wb,
                    &shape,
                    Rect::from_min_size(pos2(0.0, 0.0), vec2(120.0, 60.0)),
                    1.0,
                    Color32::TRANSPARENT,
                    true,
                );
            });
            out.textures_delta.clear();
            enabled = paths(&out);
        }
        assert_eq!(disabled, 0, "editing a fill-less text box emits no glyph extrusion geometry");
        assert!(enabled > 0, "the same text emits side faces when not editing");
    }

    #[test]
    fn a_360_degree_camera_rotation_is_effectively_zero() {
        assert!(!effective_rotation(&Rotation3d { x: 0.0, y: 0.0, z: 360.0 }));
        assert!(!effective_rotation(&Rotation3d { x: -360.0, y: 0.0, z: 0.0 }));
        assert!(effective_rotation(&Rotation3d { x: 0.0, y: 0.0, z: 90.0 }));
    }

    #[test]
    fn invisible_format_characters_do_not_get_hollow_placeholders() {
        assert!(!glyph_needs_placeholder('\u{200B}'), "zero-width space is invisible");
        assert!(!glyph_needs_placeholder(' '), "whitespace is invisible");
        assert!(glyph_needs_placeholder('B'), "a visible letter gets a placeholder");
        let defs = crate::theme::pinned_font_definitions();
        let family = egui::FontFamily::Name(crate::theme::CELL.into());
        let make = |text: &str| -> Vec<crate::wordart_glyphs::Glyph> {
            text.chars()
                .enumerate()
                .map(|(i, ch)| crate::wordart_glyphs::Glyph { ch, origin: pos2((i % 64) as f32 * 20.0, (i / 64) as f32 * 30.0), size: 24.0 })
                .collect()
        };
        let plain = "A".repeat(769);
        let with_zwsp = format!("{plain}\u{200B}");
        let a = make(&plain);
        let b = make(&with_zwsp);
        let ra = crate::wordart_glyphs::outlines_hollow(&defs, &family, &a);
        let rb = crate::wordart_glyphs::outlines_hollow(&defs, &family, &b);
        let count = |g: &[crate::wordart_glyphs::Glyph], omitted: &[usize]| omitted.iter().filter(|&&i| glyph_needs_placeholder(g[i].ch)).count();
        assert_eq!(count(&a, &ra.omitted), count(&b, &rb.omitted), "ZWNJ must not add a placeholder");
        assert!(!rb.omitted.iter().any(|&i| b[i].ch == '\u{200B}' && glyph_needs_placeholder(b[i].ch)));
    }

    #[test]
    fn clipped_extrusion_contours_drop_hidden_glyphs() {
        let frame = Rect::from_min_max(pos2(0.0, 0.0), pos2(20.0, 20.0));
        let crossing = [[10.0, 10.0], [30.0, 10.0], [30.0, 30.0], [10.0, 30.0]];
        let clipped = clip_polygon_rect(&crossing, frame);
        assert!(!clipped.is_empty());
        assert!(clipped.iter().all(|p| p[0] >= 0.0 && p[0] <= 20.0 && p[1] >= 0.0 && p[1] <= 20.0), "{clipped:?}");
        let hidden = [[30.0, 30.0], [40.0, 30.0], [40.0, 40.0], [30.0, 40.0]];
        assert!(clip_polygon_rect(&hidden, frame).is_empty(), "a glyph below the frame leaves no extrusion");
    }

    #[test]
    fn distant_rotated_shapes_are_culled_but_nearby_shapes_stay() {
        use gridcraft_engine::model::{Anchor, Color, Shape, ShapeFormat, ShapeKind};
        let shape = Shape {
            id: 1,
            kind: ShapeKind::Rectangle,
            anchor: Anchor::default(),
            fill: Color::Auto,
            line: Color::Auto,
            text: "Label".into(),
            format: ShapeFormat::default(),
            rotation: 45.0,
            math: Default::default(),
        };
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(30.0, 20.0));
        let wb = Workbook::new();
        let cull = shape_cull_rect(&shape, &wb, r, 1.0);
        let far = Rect::from_min_size(pos2(5000.0, 5000.0), vec2(100.0, 100.0));
        assert!(!cull.intersects(far), "a distant rotated shape is culled");
        let near = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0));
        assert!(cull.intersects(near), "a nearby rotated shape stays visible");
    }

    #[test]
    fn unrotated_clipped_text_needs_no_cull_slack() {
        use gridcraft_engine::model::{Anchor, Color, Shape, ShapeFormat, ShapeKind, ShapeTextAlign};
        let mut shape = Shape {
            id: 1,
            kind: ShapeKind::TextBox,
            anchor: Anchor::default(),
            fill: Color::Auto,
            line: Color::Auto,
            text: "x".repeat(32_767),
            format: ShapeFormat { font_size: Some(11.0), align: Some(ShapeTextAlign::Left), ..ShapeFormat::default() },
            rotation: 0.0,
            math: Default::default(),
        };
        let r = Rect::from_min_size(pos2(0.0, 20_000.0), vec2(100.0, 20.0));
        let viewport = Rect::from_min_size(pos2(0.0, 0.0), vec2(1_000.0, 1_000.0));
        let wb = Workbook::new();
        assert!(!shape_cull_rect(&shape, &wb, r, 1.0).intersects(viewport), "an unrotated text box clips its long label to the frame");
        shape.rotation = 90.0;
        assert!(shape_cull_rect(&shape, &wb, r, 1.0).intersects(viewport), "a rotated label can overflow and keeps the slack");
    }

    #[test]
    fn a_removed_3d_wordart_outline_is_not_recreated_in_the_canvas() {
        use gridcraft_engine::core::CellRef;
        use gridcraft_engine::model::{Anchor, Color, Shape, Shape3d, ShapeFormat, ShapeKind, Sp3d};

        let wb = Workbook::new();
        let shape = Shape {
            id: 1,
            kind: ShapeKind::WordArt,
            anchor: Anchor { cell: CellRef::new(0, 0), width: 200.0, height: 60.0, ..Anchor::default() },
            fill: Color::Auto,
            line: Color::Auto,
            text: "A".into(),
            format: ShapeFormat {
                three_d: Some(Shape3d { format: Sp3d::default(), scene: None }),
                text_color: Some(Color::Rgb(0x112233)),
                outline_removed: true,
                ..ShapeFormat::default()
            },
            rotation: 0.0,
            math: Default::default(),
        };
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::pinned_font_definitions());
        let mut painted: Vec<(String, Option<Color32>)> = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let p = ui.painter();
                paint_shape_text(p, &wb, &shape, Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 60.0)), 1.0);
            });
            out.textures_delta.clear();
            painted = out
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.override_text_color)),
                    _ => None,
                })
                .collect();
        }
        assert_eq!(painted.len(), 1, "only the configured text paints, no regenerated outline copies: {painted:?}");
        assert_eq!(painted[0].1, Some(Color32::from_rgb(0x11, 0x22, 0x33)), "the configured text colour stays visible");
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
