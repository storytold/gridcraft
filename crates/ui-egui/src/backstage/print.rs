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
                paint_page(p, rect, w, page, &d.wb, &t);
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

/// Draws one printed page in miniature: the cells' displayed text at the page's print scale,
/// inside the sheet's margins. `paper_w` is the page width in points.
fn paint_page(p: &egui::Painter, rect: Rect, paper_w: f32, page: &Json, wb: &gridcraft_engine::model::Workbook, t: &Tokens) {
    let Some(range) = page.get("range").and_then(Json::as_str).and_then(gridcraft_engine::core::RangeRef::parse) else { return };
    let Some(sh) = page.get("sheet").and_then(Json::as_str).and_then(|n| wb.sheet_index(n)).and_then(|i| wb.sheets.get(i)) else { return };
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
    let mut y = body.top();
    for row in range.start.row..=last_row {
        let h = sh.row_height(row) * per_px;
        if h <= 0.0 {
            continue;
        }
        if y >= body.bottom() {
            break;
        }
        let mut x = body.left();
        for col in range.start.col..=last_col {
            let w = sh.col_width(col) * per_px;
            if w <= 0.0 {
                continue;
            }
            if x >= body.right() {
                break;
            }
            let cell = gridcraft_engine::core::CellRef::new(row, col);
            let style = wb.styles.get(sh.style_id(cell));
            let merge = sh.merges.iter().find(|m| m.contains(cell)).copied();
            // The first visible column of a merge (its start column may be hidden).
            let first_col = |m: gridcraft_engine::core::RangeRef| (m.start.col..=m.end.col).find(|c| sh.col_width(*c) > 0.0).unwrap_or(m.start.col);
            // Cell borders, as the printed page draws them (hairline for thin, heavier otherwise).
            {
                use gridcraft_engine::model::BorderStyle as B;
                let pen = |b: &gridcraft_engine::model::BorderLine| match b.style {
                    B::None => None,
                    B::Medium | B::MediumDashed | B::MediumDashDot | B::MediumDashDotDot | B::SlantDashDot => Some(1.2),
                    B::Thick | B::Double => Some(1.8),
                    _ => Some(0.6),
                };
                let bd = &style.borders;
                let (x1, y1) = (x + w, y + h);
                let clipped = p.with_clip_rect(body);
                // Inside a merged block only its outline is drawn.
                let edge = |top: bool, bottom: bool, left: bool, right: bool| match merge {
                    None => [top, bottom, left, right],
                    Some(m) => [top && row == m.start.row, bottom && row == m.end.row, left && col == first_col(m), right && col == m.end.col],
                };
                let show = edge(true, true, true, true);
                for (i, (line, a, b2)) in [
                    (&bd.top, pos2(x, y), pos2(x1, y)),
                    (&bd.bottom, pos2(x, y1), pos2(x1, y1)),
                    (&bd.left, pos2(x, y), pos2(x, y1)),
                    (&bd.right, pos2(x1, y), pos2(x1, y1)),
                ]
                .into_iter()
                .enumerate()
                {
                    if !show.get(i).copied().unwrap_or(true) {
                        continue;
                    }
                    if let Some(width) = pen(line) {
                        clipped.line_segment([a, b2], Stroke::new(width, t.cell_text));
                    }
                }
            }
            // A merged block shows its start cell's text once, from its first visible cell.
            if merge.is_some_and(|m| row != m.start.row || col != first_col(m)) {
                x += w;
                continue;
            }
            let (mw, mh) = merge.map_or((w, h), |m| {
                let mw: f32 = (m.start.col..=m.end.col).map(|c| sh.col_width(c) * per_px).sum();
                let mh: f32 = (m.start.row..=m.end.row).map(|r| sh.row_height(r) * per_px).sum();
                (mw, mh)
            });
            let src = merge.map_or(cell, |m| m.start);
            let style = wb.styles.get(sh.style_id(src));
            let text = gridcraft_engine::display::cell_text(wb, sh, src);
            if !text.is_empty() && (merge.is_some() || !matches!(style.align.h, gridcraft_engine::model::HAlign::General | gridcraft_engine::model::HAlign::Left)) {
                use gridcraft_engine::model::HAlign;
                let clip = Rect::from_min_size(pos2(x, y), vec2(mw, mh)).intersect(body);
                let mid = y + mh / 2.0;
                let numeric = sh.value(src).as_f64().is_some();
                let (halign, ax) = match style.align.h {
                    HAlign::Center | HAlign::CenterAcross => (egui::Align::Center, x + mw / 2.0),
                    HAlign::Right => (egui::Align::Max, x + mw - 1.0),
                    HAlign::General if numeric => (egui::Align::Max, x + mw - 1.0),
                    _ => (egui::Align::Min, x + 1.0),
                };
                // Wrapped text breaks at the block width, as on paper.
                let mut job = egui::text::LayoutJob::simple(text, font.clone(), t.cell_text, if style.align.wrap { mw.max(1.0) } else { f32::INFINITY });
                job.halign = halign;
                let galley = p.layout_job(job);
                let at = pos2(ax, mid - galley.size().y / 2.0);
                p.with_clip_rect(clip).galley(at, galley, t.cell_text);
            } else if !text.is_empty() {
                let numeric = sh.value(cell).as_f64().is_some();
                // Text runs on over empty neighbours, as on the sheet; numbers stay in their cell.
                let mut span = w;
                if !numeric {
                    let mut next = col.saturating_add(1);
                    while next <= last_col && x + span < body.right() && sh.value(gridcraft_engine::core::CellRef::new(row, next)).is_empty() {
                        span += sh.col_width(next) * per_px;
                        next = next.saturating_add(1);
                    }
                }
                let clip = Rect::from_min_size(pos2(x, y), vec2(span, h)).intersect(body);
                let (anchor, at) =
                    if numeric { (Align2::RIGHT_CENTER, pos2(x + w - 1.0, y + h / 2.0)) } else { (Align2::LEFT_CENTER, pos2(x + 1.0, y + h / 2.0)) };
                p.with_clip_rect(clip).text(at, anchor, text, font.clone(), t.cell_text);
            }
            x += w;
        }
        y += h;
    }
}
