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

/// The printable body rectangle and printed-block origin in preview pixels, taken from the
/// engine page's effective margins and block origin (points) so the miniature matches the PDF's
/// margin adjustment, heading/title space and centering (CR4-06/07). Falls back to the sheet's
/// own margins/body corner only for a page payload without them.
fn preview_page_geometry(page: &Json, sh: &gridcraft_engine::model::Sheet, rect: Rect, per_pt: f32) -> Option<(Rect, egui::Pos2)> {
    let margins: [f32; 4] = page
        .get("margins")
        .and_then(Json::as_array)
        .filter(|a| a.len() >= 4)
        .and_then(|a| {
            let mut out = [0.0f32; 4];
            for (i, slot) in out.iter_mut().enumerate() {
                *slot = a[i].as_f64()? as f32;
                if !slot.is_finite() {
                    return None;
                }
            }
            Some(out)
        })
        .unwrap_or_else(|| {
            let raw = |i: usize, default: f32| sh.print.margins.get(i).copied().filter(|m| m.is_finite()).unwrap_or(default).clamp(0.0, 20.0) * 72.0;
            [raw(0, 0.7), raw(1, 0.7), raw(2, 0.75), raw(3, 0.75)]
        });
    let body = Rect::from_min_max(
        pos2(rect.left() + margins[0] * per_pt, rect.top() + margins[2] * per_pt),
        pos2(rect.right() - margins[1] * per_pt, rect.bottom() - margins[3] * per_pt),
    );
    if !body.is_positive() {
        return None;
    }
    let origin = page
        .get("origin")
        .and_then(Json::as_array)
        .and_then(|a| {
            let x = a.first()?.as_f64()? as f32;
            let y = a.get(1)?.as_f64()? as f32;
            (x.is_finite() && y.is_finite()).then_some(pos2(rect.left() + x * per_pt, rect.top() + y * per_pt))
        })
        .unwrap_or(body.min);
    Some((body, origin))
}

/// Most rows and columns one preview page draws (a page holds far fewer at any readable scale).
const PREVIEW_ROWS: u32 = 200;

const PREVIEW_COLS: u32 = 60;

/// Shared preview geometry (CR-028/029/030, GC-EMF-012 B1/B2): the printed
/// block's origin inside the margins including centerH/centerV offsets, the
/// printed range rectangle, and RTL mirroring across the page (the engine's
/// `Block::text_x` rule applied to positions only). Extents always come
/// from the *full* print band via the axis indexes — the cell-painting cap
/// must never shrink the geometry (B1) — and clipping uses the mirrored
/// body on RTL sheets (B2), while iteration keeps the original bounds.
struct PreviewLayout {
    origin: egui::Pos2,
    range_rect: Rect,
    /// Printable body after RTL mirroring (== body on LTR sheets).
    body_clip: Rect,
    rtl: bool,
    page_rect: Rect,
}

impl PreviewLayout {
    fn mirror_x(&self, x: f32, w: f32) -> f32 {
        if self.rtl { self.page_rect.left() + self.page_rect.right() - x - w } else { x }
    }

    /// Left edge of a text-overflow span starting at a (mirrored) cell:
    /// on RTL sheets the span flows from the cell's mirrored right edge
    /// into the following logical neighbours, i.e. leftwards (CR2 B3).
    fn span_x(&self, cell_x: f32, w: f32, span: f32) -> f32 {
        if self.rtl { cell_x - (span - w) } else { cell_x }
    }
}

struct PreviewFrame {
    body: Rect,
    page_rect: Rect,
    origin: egui::Pos2,
}

fn preview_layout(
    sh: &gridcraft_engine::model::Sheet,
    frame: PreviewFrame,
    per_px: f32,
    range: &gridcraft_engine::core::RangeRef,
    col_index: &gridcraft_engine::model::LineIndex,
    row_index: &gridcraft_engine::model::LineIndex,
) -> PreviewLayout {
    let PreviewFrame { body, page_rect, origin } = frame;
    // Full print band extent from sheet coordinates (B1): two O(log n)
    // index lookups per axis, independent of the painted-cell cap and of
    // how many cells the band contains. The origin itself comes from the
    // engine's page layout (CR4-06/07).
    let range_w = (col_index.start(range.end.col.saturating_add(1)) - col_index.start(range.start.col)) as f32 * per_px;
    let range_h = (row_index.start(range.end.row.saturating_add(1)) - row_index.start(range.start.row)) as f32 * per_px;
    let rtl = sh.right_to_left;
    let mut layout = PreviewLayout { origin, range_rect: Rect::from_min_size(origin, vec2(range_w, range_h)), body_clip: body, rtl, page_rect };
    layout.range_rect = Rect::from_min_size(pos2(layout.mirror_x(origin.x, range_w), origin.y), vec2(range_w, range_h));
    layout.body_clip = Rect::from_min_size(pos2(layout.mirror_x(body.left(), body.width()), body.top()), body.size());
    layout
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
    let Some((body, origin)) = preview_page_geometry(page, sh, rect, per_pt) else { return };
    let font = theme::ui_font((11.0 * per_pt * print_scale).clamp(3.0, 14.0));
    let last_row = range.end.row.min(range.start.row.saturating_add(PREVIEW_ROWS));
    let last_col = range.end.col.min(range.start.col.saturating_add(PREVIEW_COLS));
    // CR-028/029/030 shared preview origin (see PreviewLayout): cells and
    // floating pictures share it so the miniature cannot disagree with
    // itself; text alignment inside RTL cells remains the preview's
    // existing approximation.
    // CR2 B4: one index build per axis per page replaces per-picture
    // override rescans (1000 pictures × 100k row overrides → one sweep).
    let col_index = gridcraft_engine::model::LineIndex::new(&sh.cols, sh.default_col_width, gridcraft_engine::core::MAX_COLS);
    let row_index = gridcraft_engine::model::LineIndex::new(&sh.rows, sh.default_row_height, gridcraft_engine::core::MAX_ROWS);
    let layout = preview_layout(sh, PreviewFrame { body, page_rect: rect, origin }, per_px, &range, &col_index, &row_index);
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
                crate::grid::paint_checkbox(&p.with_clip_rect(cell_rect.intersect(layout.body_clip)), cell_rect, size, on);
            } else if !text.is_empty() {
                let numeric = value.as_f64().is_some();
                // Text runs on over empty neighbours, as on the sheet; numbers stay in their cell.
                let mut span = w;
                if !numeric {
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
                // CR2 B3: span computed over logical neighbours before
                // mirroring; on RTL it flows leftwards from the mirrored
                // cell and the label anchors at its right (leading) edge.
                let span_x = layout.span_x(cell_x, w, span);
                let clip = Rect::from_min_size(pos2(span_x, y), vec2(span, h)).intersect(layout.body_clip).intersect(range_rect);
                let (anchor, at) = if numeric || rtl {
                    (Align2::RIGHT_CENTER, pos2(cell_x + w - 1.0, y + h / 2.0))
                } else {
                    (Align2::LEFT_CENTER, pos2(span_x + 1.0, y + h / 2.0))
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
    let sheet_origin_x = col_index.start(range.start.col);
    let sheet_origin_y = row_index.start(range.start.row);
    for im in &sh.images {
        let (sx, sy) = (
            col_index.start(im.anchor.cell.col) + im.anchor.dx as f64 - sheet_origin_x,
            row_index.start(im.anchor.cell.row) + im.anchor.dy as f64 - sheet_origin_y,
        );
        let pw = im.anchor.width.max(0.0) * per_px;
        let ph = im.anchor.height.max(0.0) * per_px;
        let ltr_x = origin_x + sx as f32 * per_px;
        let r = Rect::from_min_size(pos2(mirror_x(ltr_x, pw), origin_y + sy as f32 * per_px), vec2(pw, ph));
        if r.width() <= 0.0 || r.height() <= 0.0 || !r.intersects(layout.body_clip) || !r.intersects(range_rect) {
            continue;
        }
        // CR-030: clip to the printed range as well as the printable body;
        // the PDF excludes pictures outside the printed block.
        let clip = p.with_clip_rect(r.intersect(layout.body_clip).intersect(range_rect));
        match crate::floating_pictures::texture(p.ctx(), doc, im, r) {
            crate::floating_pictures::PictureTexture::Ready(tex) => {
                clip.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
            }
            status => crate::floating_pictures::paint_placeholder(&clip, r, status.failure()),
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

    fn layout_at(sh: &gridcraft_engine::model::Sheet, range: &gridcraft_engine::core::RangeRef, origin: egui::Pos2) -> PreviewLayout {
        // Asymmetric horizontal margins on the 400-wide page: mirroring the
        // printable body must move it (x=40..320 -> x=80..360), not leave it
        // unchanged as equal margins would.
        let body = Rect::from_min_max(pos2(40.0, 30.0), pos2(320.0, 270.0));
        let page = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0));
        let col_index = gridcraft_engine::model::LineIndex::new(&sh.cols, sh.default_col_width, gridcraft_engine::core::MAX_COLS);
        let row_index = gridcraft_engine::model::LineIndex::new(&sh.rows, sh.default_row_height, gridcraft_engine::core::MAX_ROWS);
        preview_layout(sh, PreviewFrame { body, page_rect: page, origin }, 1.0, range, &col_index, &row_index)
    }

    fn layout_of(sh: &gridcraft_engine::model::Sheet, range: &gridcraft_engine::core::RangeRef) -> PreviewLayout {
        layout_at(sh, range, pos2(40.0, 30.0))
    }

    /// CR-028/029/030 + GC-EMF-012 B1/B2/B3 + CR4-06/07: the layout uses the
    /// engine-provided block origin (already including margins, heading/title
    /// offsets and centering), RTL mirrors positions and the printable clip
    /// across the page, the range rect uses the full print band, and an RTL
    /// overflow span flows leftwards from the mirrored cell.
    #[test]
    fn preview_layout_uses_engine_origin_and_mirrors_and_bounds_the_range() {
        let range = gridcraft_engine::core::RangeRef::parse("A1:B2").unwrap();
        let body = Rect::from_min_max(pos2(40.0, 30.0), pos2(320.0, 270.0));

        let plain_sheet = sheet_with(false, false);
        let plain = layout_of(&plain_sheet, &range);
        assert_eq!(plain.origin, pos2(40.0, 30.0), "origin is the engine block origin");
        assert_eq!(plain.mirror_x(40.0, 10.0), 40.0, "LTR positions pass through");
        assert_eq!(plain.body_clip, body, "LTR clip stays at x=40..320");
        let w = (0..=1).map(|c| plain_sheet.col_width(c)).sum::<f32>();
        assert!((plain.range_rect.width() - w).abs() <= 0.01, "range rect spans the printed cols");
        assert_eq!(plain.span_x(100.0, 20.0, 50.0), 100.0, "LTR span starts at the cell");

        // A centered/headed block origin supplied by the engine is used as-is.
        let centered_origin = pos2(body.left() + 25.0, body.top() + 12.0);
        let centered = layout_at(&plain_sheet, &range, centered_origin);
        assert_eq!(centered.origin, centered_origin, "engine origin passes through unchanged");
        assert_eq!(centered.range_rect.min, centered_origin, "range starts at the engine origin");

        let rtl = layout_of(&sheet_with(false, true), &range);
        assert_eq!(rtl.mirror_x(40.0, 10.0), 400.0 - 40.0 - 10.0, "RTL mirrors across the page width");
        assert_eq!(rtl.range_rect.right(), 400.0 - 40.0, "mirrored range ends where the LTR range began");
        assert_eq!(rtl.range_rect.left(), 400.0 - (40.0 + w), "mirrored range rect position");
        // B2 asymmetric margins (body 40..320 on a 400 page): mirrored clip
        // shifts to x=80..360 while the LTR clip stays at x=40..320.
        assert_eq!(rtl.body_clip.left(), 400.0 - 40.0 - 280.0, "mirrored body clip starts at x=80");
        assert_eq!(rtl.body_clip.right(), 400.0 - 40.0, "mirrored body clip ends at x=360");
        assert_eq!(rtl.body_clip.left(), 80.0);
        assert_eq!(rtl.body_clip.right(), 360.0);
        // B3: overflow span flows left of the mirrored cell.
        assert_eq!(rtl.span_x(340.0, 20.0, 50.0), 340.0 - 30.0, "RTL span extends into logical neighbours");

        // B1: the full band A1:BJ1 (62 cols) drives the geometry, not the
        // 60-cell painting sample ending at BI.
        let wide = gridcraft_engine::core::RangeRef::parse("A1:BJ1").unwrap();
        let wide_layout = layout_of(&plain_sheet, &wide);
        let full_w = plain_sheet.col_left(62) as f32 - plain_sheet.col_left(0) as f32;
        assert!(
            (wide_layout.range_rect.width() - full_w).abs() <= 0.01,
            "range rect covers the full band: {} vs {full_w}",
            wide_layout.range_rect.width()
        );
        assert!(wide_layout.range_rect.width() > 61.0 * plain_sheet.col_width(0), "band extends past the painting cap");
    }

    /// CR4-06/07: the preview takes the engine's effective margins and block origin without an
    /// independent 3-inch clamp, at any thumbnail scale.
    #[test]
    fn preview_page_uses_engine_effective_margins_and_origin() {
        use super::preview_page_geometry;
        let mut wb = gridcraft_engine::model::Workbook::new();
        let sh = wb.sheet_mut(0).expect("sheet");
        let page = json!({
            "margins": [288.0, 50.4, 54.0, 50.4, 36.0, 36.0],
            "origin": [305.0, 74.0],
        });
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(612.0, 792.0));
        let (body, origin) = preview_page_geometry(&page, sh, rect, 1.0).expect("geometry");
        assert!((body.left() - 288.0).abs() < 0.01, "4-inch left margin is not clamped: {:?}", body);
        assert!((body.right() - (612.0 - 50.4)).abs() < 0.01, "right effective margin: {:?}", body);
        assert!((body.top() - 54.0).abs() < 0.01 && (body.bottom() - (792.0 - 50.4)).abs() < 0.01, "{:?}", body);
        assert!((origin.x - 305.0).abs() < 0.01 && (origin.y - 74.0).abs() < 0.01, "engine origin with headings: {origin:?}");

        let half = Rect::from_min_max(pos2(0.0, 0.0), pos2(306.0, 396.0));
        let (body, origin) = preview_page_geometry(&page, sh, half, 0.5).expect("scaled geometry");
        assert!((body.left() - 144.0).abs() < 0.01 && (body.top() - 27.0).abs() < 0.01, "points scale with the miniature: {body:?}");
        assert!((origin.x - 152.5).abs() < 0.01 && (origin.y - 37.0).abs() < 0.01, "origin scales with the miniature: {origin:?}");
    }
}
