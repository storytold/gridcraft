use egui::Shape;
use gridcraft_engine::cmd::print::PreviewPage;
use gridcraft_engine::pdf::{Font as PdfFont, Mark, Rect as PdfRect};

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
    /// One texture per [`Mark::Image`] of `page`, in order.
    textures: Vec<egui::TextureHandle>,
}

impl std::fmt::Debug for PageView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageView").field("marks", &self.page.marks.len()).field("textures", &self.textures.len()).finish()
    }
}

impl PageView {
    fn new(ctx: &egui::Context, page: PreviewPage) -> PageView {
        let textures = page
            .marks
            .iter()
            .enumerate()
            .filter_map(|(i, mark)| match mark {
                Mark::Image { rgba, size, .. } => {
                    let image = egui::ColorImage::from_rgba_unmultiplied([size[0] as usize, size[1] as usize], rgba);
                    Some(ctx.load_texture(format!("print-preview-{i}"), image, egui::TextureOptions::LINEAR))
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
                painter.add(Shape::convex_polygon(points, fill.as_ref().map_or(Color32::TRANSPARENT, colour), edge));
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
            Mark::Text { baseline, size, font, color, text } => {
                let id = egui::FontId::new((size * per_pt).max(0.5), family(*font));
                let galley = painter.layout_no_wrap(text.clone(), id, colour(color));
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
