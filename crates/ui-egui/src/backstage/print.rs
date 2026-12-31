use crate::controls::EditorUi as _;
use gridcraft_engine::cf::CfCache;

use super::{
    Align2, Backstage, Icon, Json, Language, Outcome, PageRange, PreviewKey, PrintScope, Rect, Sense, SheetApp, Stroke, StrokeKind, Tokens, Ui, dim,
    json, pos2, square_button, theme, vec2,
};

/// Builds the print scope, page range and fit-to-page parameters, caches `file.printPreview` per document revision/options, and draws page thumbnails with navigation plus the print settings and Print action.
pub(super) fn print(app: &mut SheetApp, ui: &mut Ui, bs: &mut Backstage, out: &mut Outcome) {
    let t = Tokens::get(ui.ctx());
    let lang = app.ui.language;
    let Some((uid, revision, sheet)) = app.session.active().map(|d| (d.uid, d.revision, d.wb.active_sheet())) else {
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
    // Cache the unfiltered job while typing a list. The provider can then check each
    // keystroke against the real count without paginating the workbook again.
    let bounds = if app.print_pages.list.is_some() { PageRange::default() } else { app.print_pages.clone() };
    bounds.apply(&mut params);
    let key = PreviewKey { document: uid, revision, sheet, scope: bs.print_scope, selection, fit_to_page: bs.fit_to_page, pages: bounds };
    if bs.preview.as_ref().is_none_or(|(k, _)| *k != key) {
        bs.preview_page = 0;
        // A range that starts after the last page is an error: nothing to print.
        let preview = app.session.run("file.printPreview", params.clone()).unwrap_or(Json::Null);
        bs.preview = Some((key, preview));
    }
    // Automation can change the page list without changing the cached job or its page count.
    if bs.preview_list != app.print_pages.list {
        bs.preview_list.clone_from(&app.print_pages.list);
        bs.preview_page = 0;
    }
    let preview = bs.preview.as_ref().map(|(_, p)| p);
    let mut pages: Vec<Json> = preview.and_then(|p| p.get("pageList")).and_then(Json::as_array).cloned().unwrap_or_default();
    // The whole job's page count: a page range previews only its pages, under their numbers in the job.
    let total = preview.and_then(|p| p.get("total")).and_then(Json::as_u64).unwrap_or(pages.len() as u64);
    let field = ui.make_persistent_id("backstage_print_pages");
    let mut error = None;
    if let Some(text) = &app.print_pages.list {
        match page_list(text, total as usize, lang) {
            Ok(numbers) => pages.retain(|p| p["page"].as_u64().is_some_and(|n| numbers.binary_search(&(n as usize)).is_ok())),
            Err(message) => {
                error = Some(message);
                pages.clear();
            }
        }
        app.print_pages.apply(&mut params);
    }
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(340.0);
            if let Some(discover) = &app.services.printers {
                crate::printing::show(&mut app.printing, ui, discover, |label| lang.tr(label).to_owned());
            }
            let can_print = (app.services.print_native.is_none() || app.printing.ready()) && !pages.is_empty();
            if ui.add_enabled_ui(can_print, |ui| square_button(ui, Icon::Print, lang.tr("Print"))).inner.clicked()
                && app.commit_edit(0, 0, false, false)
            {
                app.print_now(params.clone());
                out.close = app.services.print_native.is_none();
            }
            ui.add_space(16.0);
            crate::controls::Picker::new("backstage_print_scope")
                .width(230.0)
                .selected_text(lang.tr(bs.print_scope.label()))
                .show_ui(ui, |ui| {
                    for scope in PrintScope::ALL {
                        if ui.choice(bs.print_scope == scope, lang.tr(scope.label())).clicked() {
                            bs.print_scope = scope;
                            bs.preview_page = 0;
                        }
                    }
                })
                .response
                .accessible_name(lang.tr("Print What"));
            ui.add_space(8.0);
            ui.add_enabled_ui(!app.printing.busy(), |ui| {
                ui.horizontal(|ui| {
                    if let Some(range) = page_range_fields(ui, lang, field, &mut bs.print_drafts, &app.print_pages) {
                        if let Err(message) = range.edit(app) {
                            app.message = Some(("GridCraft".into(), crate::clean_error(&message)));
                        }
                        ui.ctx().request_repaint();
                    }
                });
            });
            if app.print_pages.list.is_some() {
                list_feedback(ui, lang, field, error.as_deref());
            }
            ui.add_space(8.0);
            if ui.check(&mut bs.fit_to_page, lang.tr("Fit Sheet on One Page")).changed() {
                bs.preview_page = 0;
            }
            ui.add_space(8.0);
            if ui.link_action(lang.tr("Page Setup…")).clicked() {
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
                if ui.add_enabled(bs.preview_page > 0, crate::controls::Action::new("◀")).on_hover_text(lang.tr("Previous page")).clicked() {
                    bs.preview_page = bs.preview_page.saturating_sub(1);
                }
                // The page's own number in the job, as its header and footer print it.
                let number = page.get("page").and_then(Json::as_u64).unwrap_or(bs.preview_page as u64 + 1);
                let text = lang.tr("Page {page} of {pages}").replace("{page}", &number.to_string()).replace("{pages}", &total.to_string());
                ui.caption(text);
                if ui.add_enabled(bs.preview_page < last, crate::controls::Action::new("▶")).on_hover_text(lang.tr("Next page")).clicked() {
                    bs.preview_page = (bs.preview_page + 1).min(last);
                }
            });
        });
    });
}

/// Count against the current scope, giving an unfinished token and an unavailable page
/// different feedback. Use the same parser as the commands that produce the PDF.
pub(super) fn page_list(text: &str, total: usize, lang: Language) -> Result<Vec<usize>, String> {
    use gridcraft_engine::cmd::print::{PageRangeError, parse_output_pages};
    parse_output_pages(text, total).map_err(|err| match err {
        PageRangeError::OutOfRange { page, count } if page > 0 => {
            let template = "Page {page} is unavailable. Number of pages: {count}.";
            lang.tr_fill(template, &[("page", &page.to_string()), ("count", &count.to_string())])
        }
        PageRangeError::NotAPage(token) if !token.trim().is_empty() => {
            let short: String = token.trim().chars().take(30).collect();
            lang.tr_fill("Invalid page number: {token}.", &[("token", &short)])
        }
        PageRangeError::TooLong => lang.tr("The page list is too long.").to_owned(),
        _ => lang.tr("Enter positive page numbers or complete ranges.").to_owned(),
    })
}

pub(super) fn list_feedback(ui: &mut Ui, lang: Language, field: egui::Id, error: Option<&str>) {
    let example = format!("{}: 1; 3–5, 8", lang.tr("Pages"));
    ui.label(example.as_str());
    let description = if let Some(message) = error {
        let warning = ui.label(message);
        ui.ctx().accesskit_node_builder(warning.id, |node| node.set_live(egui::accesskit::Live::Polite));
        format!("{message} {example}")
    } else {
        example
    };
    ui.ctx().accesskit_node_builder(field, |node| node.set_description(description));
}

/// Both Print and Create PDF retain their own text as typed, including incomplete lists.
/// Leaving Custom returns to the interval fields with both bounds clear (every page).
pub(super) fn page_range_fields(ui: &mut Ui, lang: Language, id: egui::Id, drafts: &mut [String; 2], range: &PageRange) -> Option<PageRange> {
    let mut next = range.clone();
    let mut custom = next.list.is_some();
    if ui.checkbox(&mut custom, lang.tr("Custom")).changed() {
        next = PageRange { list: custom.then(String::new), ..Default::default() };
    }
    if let Some(text) = &mut next.list {
        let label = ui.label(lang.tr("Pages"));
        let edit = egui::TextEdit::singleline(text).id(id).desired_width(140.0);
        ui.add(edit).labelled_by(label.id);
        if ui.small_button(lang.tr("All pages")).clicked() {
            next = PageRange::default();
        }
        return (&next != range).then_some(next);
    }
    for (i, (label, bound)) in [("Pages", &mut next.from), ("Print pages|to", &mut next.to)].into_iter().enumerate() {
        let Some(draft) = drafts.get_mut(i) else { continue };
        let label = ui.caption(lang.tr(label));
        let field = ui.make_persistent_id((id, i));
        if !ui.ctx().memory(|m| m.has_focus(field)) {
            *draft = bound.map(|page| page.to_string()).unwrap_or_default();
        }
        let edit = egui::TextEdit::singleline(draft).id(field).desired_width(44.0).char_limit(5);
        if ui.add(edit).labelled_by(label.id).changed() {
            draft.retain(|c| c.is_ascii_digit());
            // 0 is no page: like an empty field, it prints from the first or to the last page.
            *bound = draft.parse::<u32>().ok().filter(|page| *page >= 1);
        }
    }
    (&next != range).then_some(next)
}

/// Most rows and columns one preview page draws (a page holds far fewer at any readable scale).
const PREVIEW_ROWS: u32 = 200;

const PREVIEW_COLS: u32 = 60;

/// Draws one printed page in miniature: the cells' displayed text at the page's print scale,
/// inside the sheet's margins. `paper_w` is the page width in points.
fn paint_page(p: &egui::Painter, rect: Rect, paper_w: f32, page: &Json, wb: &gridcraft_engine::model::Workbook, t: &Tokens) {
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
            let value = sh.value(cell);
            let text = gridcraft_engine::cmd::print::cell_print_text_override(wb, sh, cell, &value)
                .unwrap_or_else(|| gridcraft_engine::display::cell_text(wb, sh, cell));
            let checkbox = match &value {
                gridcraft_engine::core::Value::Bool(on) => Some(*on),
                gridcraft_engine::core::Value::Empty => Some(false),
                _ => None,
            };
            if let Some(on) = checkbox
                && !text.starts_with('=')
                && crate::grid::has_checkbox_format(wb, sheet_index, sh, cell, &mut cf)
            {
                let cell_rect = Rect::from_min_size(pos2(x, y), vec2(w, h));
                let size = (13.2 * per_px).min(w).min(h);
                crate::grid::paint_checkbox(&p.with_clip_rect(cell_rect.intersect(body)), cell_rect, size, on);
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
