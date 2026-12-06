use egui::Shape;
use gridcraft_engine::cmd::print::PreviewPage;
use gridcraft_engine::pdf::{Font as PdfFont, Mark, Rect as PdfRect, TextDirection as PdfDirection};

use super::{
    Arc, Backstage, Color32, Icon, Json, Outcome, PrintScope, Rect, Sense, SheetApp, Stroke, StrokeKind, Tokens, Ui, dim, json, pos2, square_button,
    theme, vec2,
};

/// Builds the print scope and fit-to-page parameters, caches `file.printPreview` per document revision/options, and draws page thumbnails with navigation plus the print settings and Print action.
pub(super) fn print(app: &mut SheetApp, ui: &mut Ui, bs: &mut Backstage, out: &mut Outcome) {
    let t = Tokens::get(ui.ctx());
    let lang = app.ui.language;
    let Some((uid, revision)) = app.session.active().map(|d| (d.uid, d.revision)) else {
        dim(ui, lang.tr("No workbook is open."));
        return;
    };
    let mut params = json!({"sheets": if bs.print_scope == PrintScope::EntireWorkbook { "all" } else { "active" }});
    // The selection is not part of the document revision, so it goes in the preview's key.
    let mut selection = String::new();
    if bs.print_scope == PrintScope::Selection
        && let Some(d) = app.session.active()
    {
        selection = d.selection.a1();
        params["range"] = json!(selection);
    }
    if bs.fit_to_page {
        params["fitToPage"] = json!(true);
    }
    let key = (uid, revision, bs.print_scope, selection, bs.fit_to_page);
    if bs.preview.as_ref().is_none_or(|(k, _)| *k != key) {
        let preview = app.session.run("file.printPreview", params.clone()).unwrap_or(Json::Null);
        bs.preview = Some((key.clone(), preview));
    }
    let pages: Vec<Json> = bs.preview.as_ref().and_then(|(_, p)| p.get("pageList")).and_then(Json::as_array).cloned().unwrap_or_default();
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(340.0);
            if let Some(discover) = &app.services.printers {
                crate::printing::show(&mut app.printing, ui, discover, |label| lang.tr(label).to_owned());
            }
            let can_print = app.services.print_native.is_none() || app.printing.ready();
            if ui.add_enabled_ui(can_print, |ui| square_button(ui, Icon::Print, lang.tr("Print"))).inner.clicked()
                && app.commit_edit(0, 0, false, false)
            {
                app.print_now(params.clone());
                out.close = app.services.print_native.is_none();
            }
            ui.add_space(16.0);
            egui::ComboBox::from_id_salt("backstage_print_scope")
                .width(230.0)
                .selected_text(lang.tr(bs.print_scope.label()))
                .show_ui(ui, |ui| {
                    for scope in PrintScope::ALL {
                        if ui.selectable_label(bs.print_scope == scope, lang.tr(scope.label())).clicked() {
                            bs.print_scope = scope;
                            bs.preview_page = 0;
                        }
                    }
                })
                .response
                .accessible_name(lang.tr("Print What"));
            ui.add_space(8.0);
            if ui.checkbox(&mut bs.fit_to_page, lang.tr("Fit Sheet on One Page")).changed() {
                bs.preview_page = 0;
            }
            ui.add_space(8.0);
            if ui.link(lang.tr("Page Setup…")).clicked() {
                app.open_dialog("pageSetup", json!({}));
            }
        });
        ui.add_space(24.0);
        ui.vertical(|ui| {
            if pages.is_empty() {
                dim(ui, lang.tr("Nothing to print."));
                return;
            }
            let last = pages.len().saturating_sub(1);
            bs.preview_page = bs.preview_page.min(last);
            let Some(page) = pages.get(bs.preview_page) else { return };
            // The page's drawing comes from the code that prints it, for this preview and page.
            if bs.page_view.as_ref().is_none_or(|(k, i, _)| *k != key || *i != bs.preview_page) {
                let view = gridcraft_engine::cmd::print::preview(&app.session, &params, bs.preview_page).ok().flatten();
                bs.page_view = Some((key.clone(), bs.preview_page, view.map(|page| Arc::new(PageView::new(ui.ctx(), page)))));
            }
            // Paper proportions from the preview (points); hostile sizes fall back to Letter.
            let w = page.get("width").and_then(Json::as_f64).filter(|w| w.is_finite() && *w > 1.0).unwrap_or(612.0) as f32;
            let h = page.get("height").and_then(Json::as_f64).filter(|h| h.is_finite() && *h > 1.0).unwrap_or(792.0) as f32;
            let scale = (520.0 / h).min(440.0 / w);
            let (rect, _) = ui.allocate_exact_size(vec2(w * scale, h * scale), Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect.translate(vec2(2.0, 3.0)), 2.0, t.shadow);
            p.rect_filled(rect, 2.0, t.grid_bg);
            p.rect_stroke(rect, 2.0, Stroke::new(1.0, t.ribbon_border), StrokeKind::Inside);
            if let Some((_, _, Some(view))) = &bs.page_view {
                paint_page(p, rect, view);
            }
            let sheet = page.get("sheet").and_then(Json::as_str).unwrap_or("");
            let range = page.get("range").and_then(Json::as_str).unwrap_or("");
            ui.add_space(4.0);
            dim(ui, &format!("{sheet} · {range}"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(bs.preview_page > 0, egui::Button::new("◀")).on_hover_text(lang.tr("Previous page")).clicked() {
                    bs.preview_page = bs.preview_page.saturating_sub(1);
                }
                let text = lang
                    .tr("Page {page} of {pages}")
                    .replace("{page}", &(bs.preview_page + 1).to_string())
                    .replace("{pages}", &pages.len().to_string());
                ui.label(text);
                if ui.add_enabled(bs.preview_page < last, egui::Button::new("▶")).on_hover_text(lang.tr("Next page")).clicked() {
                    bs.preview_page = (bs.preview_page + 1).min(last);
                }
            });
        });
    });
}

/// One printed page's drawing and the textures of its pictures, for the preview.
pub(super) struct PageView {
    page: PreviewPage,
    /// One texture per [`Mark::Image`] of `page`, in order; a picture drawn again shares its texture.
    textures: Vec<egui::TextureHandle>,
}

impl std::fmt::Debug for PageView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageView").field("marks", &self.page.marks.len()).field("textures", &self.textures.len()).finish()
    }
}

impl PageView {
    fn new(ctx: &egui::Context, page: PreviewPage) -> PageView {
        // The page shares one pixel buffer between draws of the same picture: one texture each.
        let mut shared: std::collections::HashMap<(usize, [u32; 2]), egui::TextureHandle> = std::collections::HashMap::new();
        let textures = page
            .marks
            .iter()
            .filter_map(|mark| match mark {
                Mark::Image { rgba, size, .. } => {
                    let next = shared.len();
                    let texture = shared.entry((rgba.as_ptr() as usize, *size)).or_insert_with(|| {
                        let image = egui::ColorImage::from_rgba_unmultiplied([size[0] as usize, size[1] as usize], rgba);
                        ctx.load_texture(format!("print-preview-{next}"), image, egui::TextureOptions::LINEAR)
                    });
                    Some(texture.clone())
                }
                _ => None,
            })
            .collect();
        PageView { page, textures }
    }
}

/// Most drawing operations one preview page replays each frame (a dense page fit on one sheet
/// of paper holds far more than can be told apart at preview size).
const PREVIEW_MARKS: usize = 200_000;

/// Draws one printed page in miniature into `rect` from the drawing the PDF holds for it: fills,
/// borders, gridlines, text in its colours and fonts, pictures, charts, shapes, headers and footers.
fn paint_page(p: &egui::Painter, rect: Rect, view: &PageView) {
    let per_pt = rect.width() / view.page.width.max(1.0);
    let at = |x: f32, y: f32| pos2(rect.left() + x * per_pt, rect.top() + y * per_pt);
    let area = |r: &PdfRect| Rect::from_min_size(at(r.x, r.y), vec2(r.width * per_pt, r.height * per_pt));
    let colour = |c: &[u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
    // The PDF's thinnest lines stay visible at preview size.
    let stroke = |width: f32, c: &[u8; 3]| Stroke::new((width * per_pt).max(0.5), colour(c));
    let mut clip = p.clip_rect().intersect(rect);
    let mut saved = Vec::new();
    let mut textures = view.textures.iter();
    for mark in view.page.marks.iter().take(PREVIEW_MARKS) {
        let painter = p.with_clip_rect(clip);
        match mark {
            Mark::Save => saved.push(clip),
            Mark::Restore => clip = saved.pop().unwrap_or(clip),
            Mark::Clip(r) => clip = clip.intersect(area(r)),
            Mark::Fill { rect, color } => {
                painter.rect_filled(area(rect), 0.0, colour(color));
            }
            Mark::Frame { rect, width, color } => {
                painter.rect_stroke(area(rect), 0.0, stroke(*width, color), StrokeKind::Middle);
            }
            Mark::Line { points, width, color, dash } => {
                let points: Vec<_> = points.iter().map(|q| at(q[0], q[1])).collect();
                let line = stroke(*width, color);
                // An odd dash array repeats, as in PDF; each length keeps a floor so a line
                // can't split into more pieces than pixels.
                let repeat: &[f32] = if dash.len() % 2 == 1 { dash } else { &[] };
                let lengths: Vec<f32> = dash.iter().chain(repeat).map(|d| (d * per_pt).max(0.5)).collect();
                if lengths.is_empty() {
                    painter.add(Shape::line(points, line));
                } else {
                    let on: Vec<f32> = lengths.iter().step_by(2).copied().collect();
                    let off: Vec<f32> = lengths.iter().skip(1).step_by(2).copied().collect();
                    painter.extend(Shape::dashed_line_with_offset(&points, line, &on, &off, 0.0));
                }
            }
            Mark::Polygon { points, fill, stroke: edge } => {
                let points = points.iter().map(|q| at(q[0], q[1])).collect();
                let edge = edge.map_or(Stroke::NONE, |(c, width)| stroke(width, &c));
                painter.extend(polygon(points, fill.as_ref().map_or(Color32::TRANSPARENT, colour), edge));
            }
            Mark::Circle { center, radius, fill, stroke: edge } => {
                let edge = edge.map_or(Stroke::NONE, |(c, width)| stroke(width, &c));
                painter.add(egui::epaint::CircleShape {
                    center: at(center.x, center.y),
                    radius: radius * per_pt,
                    fill: fill.as_ref().map_or(Color32::TRANSPARENT, colour),
                    stroke: edge,
                });
            }
            Mark::Text { baseline, size, font, color, text, direction } => {
                let id = egui::FontId::new((size * per_pt).max(0.5), family(*font));
                // The PDF ordered the text by this direction; the screen orders it the same way.
                let mut job = egui::text::LayoutJob::simple_singleline(text.clone(), id, colour(color));
                job.direction = match direction {
                    PdfDirection::LeftToRight => egui::epaint::text::TextDirection::LeftToRight,
                    PdfDirection::RightToLeft => egui::epaint::text::TextDirection::RightToLeft,
                    _ => egui::epaint::text::TextDirection::Auto,
                };
                let galley = painter.layout_job(job);
                // The PDF places the baseline; the galley is placed by its top-left corner, the
                // baseline's height above it along the rotated text.
                let rise = galley.rows.first().and_then(|row| row.glyphs.first().map(|g| row.pos.y + g.pos.y)).unwrap_or(0.0);
                let (sin, cos) = baseline.angle.sin_cos();
                let origin = at(baseline.origin.x, baseline.origin.y) + vec2(rise * sin, -rise * cos);
                painter.add(egui::epaint::TextShape::new(origin, galley, colour(color)).with_angle(baseline.angle));
            }
            Mark::Image { rect, .. } => {
                if let Some(texture) = textures.next() {
                    painter.image(texture.id(), area(rect), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
            }
            _ => {}
        }
    }
}

/// Most corners of a concave polygon cut into triangles; a larger one is filled as convex.
const MAX_EAR_CORNERS: usize = 1024;

/// A closed polygon filled and outlined as the PDF fills it: a convex one as is, a concave one
/// (a doughnut chart's ring wedge, an arrow) in triangles, so its fill stays inside its outline.
fn polygon(points: Vec<egui::Pos2>, fill: Color32, edge: Stroke) -> Vec<Shape> {
    if fill == Color32::TRANSPARENT || is_convex(&points) {
        return vec![Shape::convex_polygon(points, fill, edge)];
    }
    let mut shapes = Vec::with_capacity(2);
    match triangulate(&points) {
        Some(triangles) => {
            let mut mesh = egui::Mesh::default();
            for p in &points {
                mesh.colored_vertex(*p, fill);
            }
            for t in triangles {
                mesh.add_triangle(t[0], t[1], t[2]);
            }
            shapes.push(Shape::mesh(mesh));
        }
        None => shapes.push(Shape::convex_polygon(points.clone(), fill, Stroke::NONE)),
    }
    if edge.width > 0.0 {
        shapes.push(Shape::closed_line(points, edge));
    }
    shapes
}

/// The turn at corner `b` between `a` and `c` (positive one way round, negative the other).
fn turn(a: egui::Pos2, b: egui::Pos2, c: egui::Pos2) -> f32 {
    (b - a).x * (c - b).y - (b - a).y * (c - b).x
}

/// Whether every corner of the polygon turns the same way (straight corners ignored).
fn is_convex(points: &[egui::Pos2]) -> bool {
    let n = points.len();
    let mut sign = 0.0_f32;
    for i in 0..n {
        let t = turn(points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
        if t.abs() > f32::EPSILON {
            if sign != 0.0 && t.signum() != sign {
                return false;
            }
            sign = t.signum();
        }
    }
    true
}

/// Cuts a simple polygon into triangles by ear clipping, as indexes into `points`; `None` for one
/// too large, degenerate or self-crossing.
fn triangulate(points: &[egui::Pos2]) -> Option<Vec<[u32; 3]>> {
    let n = points.len();
    if !(3..=MAX_EAR_CORNERS).contains(&n) {
        return None;
    }
    let area: f32 = (0..n).map(|i| points[i].x * points[(i + 1) % n].y - points[(i + 1) % n].x * points[i].y).sum();
    if area.abs() <= f32::EPSILON {
        return None;
    }
    let way = area.signum();
    let inside = |p: egui::Pos2, a: egui::Pos2, b: egui::Pos2, c: egui::Pos2| {
        turn(a, b, p) * way >= 0.0 && turn(b, c, p) * way >= 0.0 && turn(c, a, p) * way >= 0.0
    };
    let mut left: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n - 2);
    while left.len() > 3 {
        let m = left.len();
        let ear = (0..m).find(|&i| {
            let (a, b, c) = (left[(i + m - 1) % m], left[i], left[(i + 1) % m]);
            turn(points[a], points[b], points[c]) * way > f32::EPSILON
                && !left.iter().any(|&k| ![a, b, c].iter().any(|&v| points[v] == points[k]) && inside(points[k], points[a], points[b], points[c]))
        })?;
        let (a, b, c) = (left[(ear + m - 1) % m], left[ear], left[(ear + 1) % m]);
        out.push([a as u32, b as u32, c as u32]);
        left.remove(ear);
    }
    out.push([left[0] as u32, left[1] as u32, left[2] as u32]);
    Some(out)
}

/// The screen face for one of the PDF's standard fonts: its family, weight and slant.
fn family(font: PdfFont) -> egui::FontFamily {
    let name = match font {
        PdfFont::TimesRoman | PdfFont::TimesBold | PdfFont::TimesItalic | PdfFont::TimesBoldItalic => theme::SERIF,
        PdfFont::Courier | PdfFont::CourierBold | PdfFont::CourierOblique | PdfFont::CourierBoldOblique => theme::MONO,
        PdfFont::HelveticaBold => theme::CELL_BOLD,
        PdfFont::HelveticaOblique => theme::CELL_ITALIC,
        PdfFont::HelveticaBoldOblique => theme::CELL_BOLD_ITALIC,
        _ => theme::CELL,
    };
    egui::FontFamily::Name(name.into())
}

#[cfg(test)]
mod tests {
    use super::{Color32, Stroke, polygon};
    use egui::{Pos2, Shape, pos2, vec2};

    /// Twice the signed area of a triangle or closed outline.
    fn area(points: &[Pos2]) -> f32 {
        let n = points.len();
        (0..n).map(|i| points[i].x * points[(i + 1) % n].y - points[(i + 1) % n].x * points[i].y).sum::<f32>().abs()
    }

    #[test]
    fn a_ring_wedge_fills_only_between_its_radii() {
        // A doughnut chart's quarter ring, recorded as one closed outline: the outer arc, then the
        // inner arc back.
        let (c, outer, inner) = (pos2(100.0, 100.0), 80.0_f32, 40.0_f32);
        let at = |r: f32, i: usize| {
            let a = i as f32 / 16.0 * std::f32::consts::FRAC_PI_2;
            c + vec2(a.cos(), a.sin()) * r
        };
        let points: Vec<Pos2> = (0..=16).map(|i| at(outer, i)).chain((0..=16).rev().map(|i| at(inner, i))).collect();
        let outline = area(&points);
        let shapes = polygon(points, Color32::RED, Stroke::NONE);
        let Some(Shape::Mesh(mesh)) = shapes.first() else { panic!("a concave outline is filled as triangles: {shapes:?}") };
        let mut covered = 0.0;
        for t in mesh.indices.chunks(3) {
            let corners: Vec<Pos2> = t.iter().map(|&i| mesh.vertices[i as usize].pos).collect();
            let centre = corners.iter().fold(vec2(0.0, 0.0), |sum, p| sum + p.to_vec2()) / 3.0;
            let r = (centre - c.to_vec2()).length();
            assert!(r > inner - 0.5 && r < outer + 0.5, "a triangle centred at radius {r} lies outside the ring");
            covered += area(&corners);
        }
        assert!((covered - outline).abs() < outline * 0.001, "the triangles cover the outline once: {covered} vs {outline}");
    }
}
