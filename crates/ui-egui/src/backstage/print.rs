use gridcraft_engine::cf::CfCache;

use super::{
    Align2, Backstage, Icon, Json, Outcome, PrintScope, Rect, Sense, SheetApp, Stroke, StrokeKind, Tokens, Ui, dim, json, pos2, square_button, theme,
    vec2,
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
        bs.preview = Some((key, preview));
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
            // Paper proportions from the preview (points); hostile sizes fall back to Letter.
            let w = page.get("width").and_then(Json::as_f64).filter(|w| w.is_finite() && *w > 1.0).unwrap_or(612.0) as f32;
            let h = page.get("height").and_then(Json::as_f64).filter(|h| h.is_finite() && *h > 1.0).unwrap_or(792.0) as f32;
            let scale = (520.0 / h).min(440.0 / w);
            let (rect, _) = ui.allocate_exact_size(vec2(w * scale, h * scale), Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect.translate(vec2(2.0, 3.0)), 2.0, t.shadow);
            p.rect_filled(rect, 2.0, t.grid_bg);
            p.rect_stroke(rect, 2.0, Stroke::new(1.0, t.ribbon_border), StrokeKind::Inside);
            if let Some(d) = app.session.active() {
                paint_page(p, rect, w, page, &d.wb, d.uid, &t);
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

/// Most rows and columns one preview page draws (a page holds far fewer at any readable scale).
const PREVIEW_ROWS: u32 = 200;

const PREVIEW_COLS: u32 = 60;

/// Shared preview geometry (CR-028/029/030): the printed block's origin
/// inside the margins including centerH/centerV offsets, the printed
/// range rectangle, and RTL mirroring across the page (the engine's
/// `Block::text_x` rule applied to positions only).
struct PreviewLayout {
    origin: egui::Pos2,
    range_rect: Rect,
    rtl: bool,
    page_rect: Rect,
}

impl PreviewLayout {
    fn mirror_x(&self, x: f32, w: f32) -> f32 {
        if self.rtl { self.page_rect.left() + self.page_rect.right() - x - w } else { x }
    }
}

fn preview_layout(
    sh: &gridcraft_engine::model::Sheet,
    body: Rect,
    page_rect: Rect,
    per_px: f32,
    range: &gridcraft_engine::core::RangeRef,
    last_row: u32,
    last_col: u32,
) -> PreviewLayout {
    let range_w: f32 = (range.start.col..=last_col).map(|c| sh.col_width(c) * per_px).sum();
    let range_h: f32 = (range.start.row..=last_row).map(|r| sh.row_height(r) * per_px).sum();
    let off_x = if sh.print.center_h { ((body.width() - range_w) / 2.0).max(0.0) } else { 0.0 };
    let off_y = if sh.print.center_v { ((body.height() - range_h) / 2.0).max(0.0) } else { 0.0 };
    let origin = pos2(body.left() + off_x, body.top() + off_y);
    let rtl = sh.right_to_left;
    let layout = PreviewLayout { origin, range_rect: Rect::from_min_size(origin, vec2(range_w, range_h)), rtl, page_rect };
    let range_rect = Rect::from_min_size(pos2(layout.mirror_x(origin.x, range_w), origin.y), vec2(range_w, range_h));
    PreviewLayout { range_rect, ..layout }
}

/// Draws one printed page in miniature: the cells' displayed text at the page's print scale,
/// inside the sheet's margins. `paper_w` is the page width in points.
fn paint_page(p: &egui::Painter, rect: Rect, paper_w: f32, page: &Json, wb: &gridcraft_engine::model::Workbook, doc: u64, t: &Tokens) {
    let Some(range) = page.get("range").and_then(Json::as_str).and_then(gridcraft_engine::core::RangeRef::parse) else { return };
    let Some(sheet_index) = page.get("sheet").and_then(Json::as_str).and_then(|name| wb.sheet_index(name)) else { return };
    let Some(sh) = wb.sheet(sheet_index) else { return };
    let mut cf = CfCache::new();
    // Preview pixels per point, and per sheet pixel (sheet geometry is 96 dpi: 0.75 pt per pixel).
    let per_pt = rect.width() / paper_w;
    let print_scale =
        page.get("scale").and_then(Json::as_f64).filter(|s| s.is_finite() && *s > 0.0).map_or(1.0, |s| (s / 100.0) as f32).clamp(0.1, 4.0);
    let per_px = per_pt * 0.75 * print_scale;
    let margin =
        |i: usize, default: f32| sh.print.margins.get(i).copied().filter(|m| m.is_finite()).unwrap_or(default).clamp(0.0, 3.0) * 72.0 * per_pt;
    let body = Rect::from_min_max(
        pos2(rect.left() + margin(0, 0.7), rect.top() + margin(2, 0.75)),
        pos2(rect.right() - margin(1, 0.7), rect.bottom() - margin(3, 0.75)),
    );
    if !body.is_positive() {
        return;
    }
    let font = theme::ui_font((11.0 * per_pt * print_scale).clamp(3.0, 14.0));
    let last_row = range.end.row.min(range.start.row.saturating_add(PREVIEW_ROWS));
    let last_col = range.end.col.min(range.start.col.saturating_add(PREVIEW_COLS));
    // CR-028/029/030 shared preview origin (see PreviewLayout): cells and
    // floating pictures share it so the miniature cannot disagree with
    // itself; text alignment inside RTL cells remains the preview's
    // existing approximation.
    let layout = preview_layout(sh, body, rect, per_px, &range, last_row, last_col);
    let origin_x = layout.origin.x;
    let origin_y = layout.origin.y;
    let rtl = layout.rtl;
    let mirror_x = |x: f32, w: f32| layout.mirror_x(x, w);
    let range_rect = layout.range_rect;
    let mut y = origin_y;
    for row in range.start.row..=last_row {
        let h = sh.row_height(row) * per_px;
        if h <= 0.0 {
            continue;
        }
        if y >= body.bottom() {
            break;
        }
        let mut x = origin_x;
        for col in range.start.col..=last_col {
            let w = sh.col_width(col) * per_px;
            if w <= 0.0 {
                continue;
            }
            if x >= body.right() {
                break;
            }
            let cell = gridcraft_engine::core::CellRef::new(row, col);
            let cell_x = mirror_x(x, w);
            let text = gridcraft_engine::display::cell_text(wb, sh, cell);
            let value = sh.value(cell);
            let checkbox = match &value {
                gridcraft_engine::core::Value::Bool(on) => Some(*on),
                gridcraft_engine::core::Value::Empty => Some(false),
                _ => None,
            };
            if let Some(on) = checkbox
                && !text.starts_with('=')
                && crate::grid::has_checkbox_format(wb, sheet_index, sh, cell, &mut cf)
            {
                let cell_rect = Rect::from_min_size(pos2(cell_x, y), vec2(w, h));
                let size = (13.2 * per_px).min(w).min(h);
                crate::grid::paint_checkbox(&p.with_clip_rect(cell_rect.intersect(body)), cell_rect, size, on);
            } else if !text.is_empty() {
                let numeric = value.as_f64().is_some();
                // Text runs on over empty neighbours, as on the sheet; numbers stay in their cell.
                let mut span = w;
                if !numeric && !rtl {
                    let mut next = col.saturating_add(1);
                    while next <= last_col && x + span < body.right() {
                        let neighbour = gridcraft_engine::core::CellRef::new(row, next);
                        let next_width = sh.col_width(next);
                        if !sh.value(neighbour).is_empty()
                            || (next_width > 0.0 && crate::grid::has_checkbox_format(wb, sheet_index, sh, neighbour, &mut cf))
                        {
                            break;
                        }
                        span += next_width * per_px;
                        next = next.saturating_add(1);
                    }
                }
                let clip = Rect::from_min_size(pos2(cell_x, y), vec2(span, h)).intersect(body);
                let (anchor, at) = if numeric {
                    (Align2::RIGHT_CENTER, pos2(cell_x + w - 1.0, y + h / 2.0))
                } else {
                    (Align2::LEFT_CENTER, pos2(cell_x + 1.0, y + h / 2.0))
                };
                p.with_clip_rect(clip).text(at, anchor, text, font.clone(), t.cell_text);
            }
            x += w;
        }
        y += h;
    }
    // Floating pictures at their printed places, through the same screen texture
    // path as the sheet (the preview is a screen miniature; only the PDF export
    // re-rasterizes at print resolution, GC-EMF-006 §9).
    let sheet_origin_x = sh.col_left(range.start.col);
    let sheet_origin_y = sh.row_top(range.start.row);
    for im in &sh.images {
        let (sx, sy) = (
            sh.col_left(im.anchor.cell.col) + im.anchor.dx as f64 - sheet_origin_x,
            sh.row_top(im.anchor.cell.row) + im.anchor.dy as f64 - sheet_origin_y,
        );
        let pw = im.anchor.width.max(0.0) * per_px;
        let ph = im.anchor.height.max(0.0) * per_px;
        let ltr_x = origin_x + sx as f32 * per_px;
        let r = Rect::from_min_size(pos2(mirror_x(ltr_x, pw), origin_y + sy as f32 * per_px), vec2(pw, ph));
        if r.width() <= 0.0 || r.height() <= 0.0 || !r.intersects(body) || !r.intersects(range_rect) {
            continue;
        }
        // CR-030: clip to the printed range as well as the printable body;
        // the PDF excludes pictures outside the printed block.
        let clip = p.with_clip_rect(r.intersect(body).intersect(range_rect));
        match crate::floating_pictures::texture(p.ctx(), doc, im, r) {
            Some(tex) => {
                clip.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
            }
            None => {
                clip.rect_filled(r, 0.0, t.sheet_track);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet_with(center: bool, rtl: bool) -> gridcraft_engine::model::Sheet {
        let mut wb = gridcraft_engine::model::Workbook::new();
        let sh = wb.sheet_mut(0).expect("sheet");
        sh.print.center_h = center;
        sh.print.center_v = center;
        sh.right_to_left = rtl;
        sh.clone()
    }

    /// CR-028/029/030: centering offsets the origin inside the body, RTL
    /// mirrors positions across the page, and the range rect is the
    /// printed block both pictures and cells must stay inside.
    #[test]
    fn preview_layout_centers_mirrors_and_bounds_the_range() {
        let page = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0));
        let body = Rect::from_min_max(pos2(40.0, 30.0), pos2(360.0, 270.0));
        let range = gridcraft_engine::core::RangeRef::parse("A1:B2").unwrap();

        let plain = preview_layout(&sheet_with(false, false), body, page, 1.0, &range, 1, 1);
        assert_eq!(plain.origin, pos2(40.0, 30.0), "no centering: origin at the body corner");
        assert_eq!(plain.mirror_x(40.0, 10.0), 40.0, "LTR positions pass through");
        let w = (0..=1).map(|c| sheet_with(false, false).col_width(c)).sum::<f32>();
        assert!((plain.range_rect.width() - w).abs() <= 0.01, "range rect spans the printed cols");

        let centered = preview_layout(&sheet_with(true, false), body, page, 1.0, &range, 1, 1);
        assert!(centered.origin.x > body.left(), "centerH moves the origin right of the margin: {:?}", centered.origin);
        assert!(centered.origin.y > body.top(), "centerV moves the origin down: {:?}", centered.origin);
        let expect_x = body.left() + ((body.width() - w) / 2.0).max(0.0);
        assert!((centered.origin.x - expect_x).abs() <= 0.01, "centered origin {} vs {expect_x}", centered.origin.x);

        let rtl = preview_layout(&sheet_with(false, true), body, page, 1.0, &range, 1, 1);
        assert_eq!(rtl.mirror_x(40.0, 10.0), 400.0 - 40.0 - 10.0, "RTL mirrors across the page width");
        assert_eq!(rtl.range_rect.right(), 400.0 - 40.0, "mirrored range ends where the LTR range began");
        assert_eq!(rtl.range_rect.left(), 400.0 - (40.0 + w), "mirrored range rect position");
    }
}
