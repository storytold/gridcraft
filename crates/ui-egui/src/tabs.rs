//! Sheet tabs and the status bar.

use crate::controls::EditorUi as _;
use std::sync::Arc;

use egui::{Align2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use gridcraft_engine::model::{Sheet, Visibility};
use serde_json::json;

use crate::SheetApp;
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};

/// The rename field asks for focus only while it has not got it yet. Asking again on the frame it lost focus (Enter or a click elsewhere)
/// would keep the field focused after it is closed, so the keyboard stayed stuck in the sheet name.
fn rename_needs_focus(has_focus: bool, lost_focus: bool) -> bool {
    !has_focus && !lost_focus
}

/// Rows of the All Sheets navigator as `(workbook index, name)`. Hidden sheets stay out, like on the tab strip:
/// Unhide is the way to reach them.
fn navigator_items(sheets: &[Arc<Sheet>]) -> Vec<(String, String)> {
    sheets.iter().enumerate().filter(|(_, s)| s.visibility == Visibility::Visible).map(|(i, s)| (i.to_string(), s.name.clone())).collect()
}

/// Workbook index of the first (or, with `last`, the last) visible sheet: where Ctrl-clicking a tab arrow lands.
fn edge_sheet(sheets: &[Arc<Sheet>], last: bool) -> Option<usize> {
    let mut visible = sheets.iter().enumerate().filter(|(_, s)| s.visibility == Visibility::Visible).map(|(i, _)| i);
    if last { visible.next_back() } else { visible.next() }
}

/// Switch to sheet `i` from the tab strip or the navigator. In point mode the formula being typed keeps going on the
/// other sheet; otherwise the edit is committed first.
fn activate_sheet(app: &mut SheetApp, i: usize) {
    if app.editor.is_some() && app.function_arguments_open() {
        return;
    }
    if app.editor.as_ref().is_some_and(|e| e.can_point()) {
        let _ = app.session.run("sheet.activate", json!({"sheet": i}));
    } else {
        if app.editor.is_some() && !app.commit_edit(0, 0, false, false) {
            return;
        }
        app.run_or_alert("sheet.activate", json!({"sheet": i}));
    }
}

/// A tab released with Ctrl held (Cmd on macOS, as for the fill handle) drops a copy of the sheet. Excel for Mac uses
/// Option for this, so Option copies there too.
fn drop_copies_sheet(m: egui::Modifiers, mac: bool) -> bool {
    m.command || (mac && m.alt)
}

/// `sheet.move` params for tab `i` dropped `steps` tabs away, or `None` when it lands where it started.
fn tab_drop(i: usize, steps: i64, copy: bool) -> Option<serde_json::Value> {
    if steps == 0 {
        return None;
    }
    let to = (i as i64 + steps).max(0) as usize;
    if copy {
        // A move indexes the list without the sheet, a copy the list with it: to the right, the copy goes one further.
        let to = if steps > 0 { to + 1 } else { to };
        return Some(json!({"sheet": i, "to": to, "copy": true}));
    }
    Some(json!({"sheet": i, "to": to}))
}

/// Where a request to scroll the active tab into view is kept until the tabs are drawn.
fn reveal_request_id(scope: egui::Id) -> egui::Id {
    scope.with("worksheet_tabs_reveal_request")
}

/// Asks the tab strip to bring the active tab into view in this frame, even when the active sheet
/// did not change (a Ctrl-click on an arrow whose edge sheet is already active).
fn request_reveal(ui: &Ui) {
    let id = reveal_request_id(ui.scope_id());
    ui.ctx().data_mut(|data| data.insert_temp(id, true));
}

/// The New sheet (+) button and the gap before it.
const NEW_SHEET_WIDTH: f32 = 32.0;
/// The handle between the tabs and the horizontal scrollbar.
const SPLIT_WIDTH: f32 = 8.0;
/// The narrowest the scrollbar track gets when the handle is dragged to the right.
const MIN_TRACK: f32 = 100.0;

/// The share of the tab bar (`bar`: its left edge and width) the tabs and New sheet take with
/// the handle dragged to `x`: New sheet stays shown, and the track ending at `right` keeps
/// [`MIN_TRACK`].
fn dragged_share(x: f32, bar: (f32, f32), right: f32) -> f32 {
    let (left, width) = bar;
    if !width.is_finite() || width <= 0.0 || !x.is_finite() {
        return 0.6;
    }
    let min = NEW_SHEET_WIDTH / width;
    let max = ((right - SPLIT_WIDTH - MIN_TRACK - left) / width).max(min);
    ((x - left) / width).clamp(min, max)
}

/// The last rendered splitter's inputs, associated with the workbook it was drawn for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TabStripLayout {
    document: u64,
    bar: (f32, f32),
}

#[derive(Clone, Copy)]
pub(crate) struct TabStripRatioRequest {
    window: u64,
    document: u64,
    activation: u64,
    ratio: f32,
}

fn active_tab_strip_layout(app: &SheetApp) -> Option<TabStripLayout> {
    let layout = app.grid.tab_strip_layout?;
    let doc = app.session.active()?;
    (layout.document == doc.uid && doc.wb.view.show_sheet_tabs && doc.wb.view.show_horizontal_scroll && app.backstage.is_none()).then_some(layout)
}

pub(crate) fn tab_strip_ratio(app: &SheetApp) -> Option<f32> {
    let layout = active_tab_strip_layout(app)?;
    let split = app.grid.tab_split?;
    let (left, width) = layout.bar;
    Some(((split.left() - left) / width).clamp(0.0, 1.0))
}

pub(crate) fn set_tab_strip_ratio(app: &mut SheetApp, ratio: f64) -> Result<(), &'static str> {
    let layout = active_tab_strip_layout(app).ok_or("the active workbook has no rendered tab strip splitter")?;
    let window = app.session.active_window().ok_or("there is no active window")?;
    app.tab_strip_ratio_request = Some(TabStripRatioRequest {
        window,
        document: layout.document,
        activation: app.session.window_activation_stamp(),
        ratio: ratio.clamp(0.0, 1.0) as f32,
    });
    Ok(())
}

/// The tabs are drawn before the grid. Only after both have laid out do they describe the same frame.
pub(crate) fn apply_tab_strip_ratio(app: &mut SheetApp, ctx: &egui::Context) {
    let Some(request) = app.tab_strip_ratio_request else { return };
    if request.activation != app.session.window_activation_stamp()
        || !app.session.window(request.window).is_some_and(|w| w.doc_uid == request.document && !w.hidden)
    {
        app.tab_strip_ratio_request = None;
        return;
    }
    // Native viewports temporarily enter each window as they draw. Wait for the target's pass.
    if app.session.active_window() != Some(request.window) {
        return;
    }
    let Some(layout) = active_tab_strip_layout(app).filter(|layout| layout.document == request.document) else { return };
    let Some(grid) = app.grid.rect else { return };
    app.tab_strip_ratio_request = None;
    let (left, width) = layout.bar;
    let right = grid.right().min(left + width);
    let share = dragged_share(left + width * request.ratio, layout.bar, right);
    app.grid.tab_shares.insert(layout.document, share);
    ctx.request_repaint();
}

/// The handle at the left edge of the horizontal scrollbar: dragging it gives the sheet tabs more
/// or less of the bar, as in Excel, for the workbook `uid`.
fn tab_split_handle(app: &mut SheetApp, ui: &mut Ui, split: Rect, bar: (f32, f32), right: f32, uid: u64, t: &Tokens) {
    app.grid.tab_split = Some(split);
    app.grid.tab_strip_layout = (bar.1.is_finite() && bar.1 > 0.0).then_some(TabStripLayout { document: uid, bar });
    let resp = ui.interact(split, ui.scope_id().with("tab_split"), Sense::drag());
    let name = app.ui.language.tr("Split tabs");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if resp.dragged()
        && let Some(p) = resp.interact_pointer_pos()
    {
        app.grid.tab_shares.insert(uid, dragged_share(p.x - SPLIT_WIDTH / 2.0, bar, right));
        ui.ctx().request_repaint();
    }
    let color = if resp.hovered() || resp.dragged() { t.text_dim } else { t.text_disabled };
    for dy in [-4.0, 0.0, 4.0] {
        ui.painter().circle_filled(pos2(split.center().x, split.center().y + dy), 1.0, color);
    }
}

/// Draws the worksheet tab strip: navigation, scroll/reveal, rename/drag/move with optional copy, context menu, new-sheet button, split handle and grid scrollbar.
pub fn sheet_tabs(app: &mut SheetApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    // Only the controls drawn this frame have a rectangle: a hidden one keeps no stale geometry.
    app.grid.hscroll = None;
    app.grid.tab_split = None;
    app.grid.tab_strip_layout = None;
    // File › Options › Advanced › Display options for this workbook (#3101): with neither the
    // sheet tabs nor the horizontal scroll bar, the bar isn't there at all.
    let view = app.session.active().map(|d| d.wb.view).unwrap_or_default();
    if !view.show_sheet_tabs && !view.show_horizontal_scroll {
        return;
    }
    egui::Panel::bottom("sheet_tabs").exact_size(32.0).frame(egui::Frame::NONE.fill(t.tab_bar)).show(ui, |ui| {
        let rect = ui.max_rect();
        ui.painter().line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0, t.ribbon_border));
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(8.0);
            if view.show_sheet_tabs {
                if crate::widgets::icon_button(ui, Icon::Left, t.text_dim, app.ui.language.tr("Previous sheet"), vec2(24.0, 24.0)).clicked() {
                    // Ctrl-click jumps to the first visible sheet, like Excel's tab scroll buttons.
                    let edge =
                        if ui.input(|i| i.modifiers.command) { app.session.active().and_then(|d| edge_sheet(&d.wb.sheets, false)) } else { None };
                    match edge {
                        Some(i) => {
                            activate_sheet(app, i);
                            request_reveal(ui);
                        }
                        None => app.run_or_alert("sheet.previous", json!({})),
                    }
                }
                if crate::widgets::icon_button(ui, Icon::Right, t.text_dim, app.ui.language.tr("Next sheet"), vec2(24.0, 24.0)).clicked() {
                    // Ctrl-click jumps to the last visible sheet.
                    let edge =
                        if ui.input(|i| i.modifiers.command) { app.session.active().and_then(|d| edge_sheet(&d.wb.sheets, true)) } else { None };
                    match edge {
                        Some(i) => {
                            activate_sheet(app, i);
                            request_reveal(ui);
                        }
                        None => app.run_or_alert("sheet.next", json!({})),
                    }
                }
                let all = crate::widgets::icon_button(ui, Icon::SheetList, t.text_dim, app.ui.language.tr("All sheets"), vec2(24.0, 24.0));
                all.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, app.ui.language.tr("All sheets")));
                let items = app.session.active().map(|d| navigator_items(&d.wb.sheets)).unwrap_or_default();
                let active = app.session.active().map(|d| d.wb.active_sheet().to_string()).unwrap_or_default();
                let rows: Vec<(&str, String)> = items.iter().map(|(i, name)| (i.as_str(), name.clone())).collect();
                if let crate::ribbon::ComboResult::Picked(i) = crate::ribbon::editable_combo(ui, &all, "sheet_navigator", &active, &rows, false)
                    && let Ok(i) = i.parse::<usize>()
                {
                    activate_sheet(app, i);
                }
                ui.add_space(8.0);
            }
            let Some(d) = app.session.active() else { return };
            let (bar_left, bar_width) = (ui.cursor().left(), ui.available_width());
            let uid = d.uid;
            // The track ends where the grid does, so it stops under the vertical scrollbar. A share
            // dragged in a wider window is held to the same limits as a drag at this width.
            let bar_right = app.grid.rect.map_or(bar_left + bar_width, |r| r.right()).min(bar_left + bar_width);
            let share = app.grid.tab_shares.get(&uid).map(|&share| dragged_share(bar_left + bar_width * share, (bar_left, bar_width), bar_right));
            let sheets: Vec<(usize, String, Option<[u8; 3]>, bool)> =
                d.wb.sheets
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.visibility == Visibility::Visible)
                    .map(|(i, s)| (i, s.name.clone(), s.tab_color.and_then(|c| c.resolve(&d.wb.theme)), i == d.wb.active_sheet()))
                    .collect();
            // Keep worksheet tabs in their own horizontally scrollable viewport. As in Excel, the
            // tabs get up to 60% of the bar and the grid's horizontal scrollbar the rest; a strip
            // that needs less shrinks to its tabs, so New sheet (+) sits right after the last one.
            // After the handle at the scrollbar's left edge is dragged, the tabs and New sheet
            // take the share it was dragged to.
            let tabs_width = match share {
                // Without the scroll bar the tabs have the whole bar.
                _ if !view.show_horizontal_scroll => (bar_width - NEW_SHEET_WIDTH).max(0.0),
                Some(share) => (bar_width * share - NEW_SHEET_WIDTH).max(0.0),
                None => (bar_width * 0.6).max(100.0),
            };
            // Reveal the selected sheet after navigation or layout changes, but
            // allow browsing other tabs without snapping back on every frame.
            let reveal_key = egui::Id::unique((d.uid, d.wb.active_sheet(), &sheets, tabs_width.to_bits()));
            let reveal_id = ui.scope_id().with("worksheet_tabs_reveal");
            let request_id = reveal_request_id(ui.scope_id());
            let reveal_active = ui.ctx().data_mut(|data| {
                let changed = data.get_temp::<egui::Id>(reveal_id) != Some(reveal_key);
                data.insert_temp(reveal_id, reveal_key);
                // A Ctrl-click on an arrow whose edge sheet is already active changes nothing above,
                // yet asks to bring that tab into view.
                changed | data.remove_temp::<bool>(request_id).unwrap_or(false)
            });
            if view.show_sheet_tabs {
                ui.allocate_ui_with_layout(vec2(tabs_width, 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    // Translate vertical wheel movement into horizontal
                    // worksheet-tab scrolling.
                    let wheel_scroll = if ui.rect_contains_pointer(ui.max_rect()) {
                        ui.input(|i| {
                            let d = i.smooth_scroll_delta;
                            if d.x.abs() > d.y.abs() { d.x } else { d.y }
                        })
                    } else {
                        0.0
                    };

                    egui::ScrollArea::horizontal()
                        .id_salt("worksheet_tabs_horizontal")
                        .auto_shrink([true, false])
                        .min_scrolled_width(0.0)
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| {
                            if wheel_scroll.abs() > 0.0 {
                                ui.scroll_with_delta(vec2(wheel_scroll, 0.0));
                            }
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                for (i, name, color, active) in sheets {
                                    let renaming = app.grid.renaming_tab == Some(i);
                                    let font = if active { theme::ui_bold(13.0) } else { theme::ui_font(13.0) };
                                    let tw = ui.painter().layout_no_wrap(name.clone(), font.clone(), t.text).size().x;
                                    let w = (tw + 32.0).max(72.0);
                                    let (r, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click_and_drag());
                                    if active && reveal_active {
                                        resp.scroll_to_me(None);
                                    }
                                    let r = r.shrink2(vec2(0.0, 1.0));
                                    if active {
                                        ui.painter().rect_filled(Rect::from_min_max(pos2(r.left(), r.top() - 2.0), r.max), 4.0, t.tab_active);
                                        ui.painter().rect_stroke(
                                            Rect::from_min_max(pos2(r.left(), r.top() - 2.0), r.max),
                                            4.0,
                                            Stroke::new(1.0, t.ribbon_border),
                                            StrokeKind::Inside,
                                        );
                                    } else if resp.hovered() {
                                        ui.painter().rect_filled(r, 4.0, t.hover);
                                    }
                                    if let Some(c) = color {
                                        let band = Rect::from_min_size(pos2(r.left() + 6.0, r.bottom() - 4.0), vec2(r.width() - 12.0, 3.0));
                                        ui.painter().rect_filled(band, 1.0, theme::color32(c));
                                    } else if active {
                                        let band = Rect::from_center_size(pos2(r.center().x, r.bottom() - 3.0), vec2(tw.min(48.0), 2.5));
                                        ui.painter().rect_filled(band, 1.0, t.accent);
                                    }
                                    if renaming {
                                        let mut text = app.grid.rename_text.clone();
                                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(6.0, 5.0))));
                                        let ed = child
                                            .add(egui::TextEdit::singleline(&mut text).font(theme::ui_font(13.0)).desired_width(r.width() - 12.0))
                                            .accessible_name(app.ui.language.tr("Sheet Name"));
                                        app.grid.rename_text = text.clone();
                                        if rename_needs_focus(ed.has_focus(), ed.lost_focus()) {
                                            ed.request_focus();
                                        }
                                        if ed.lost_focus() {
                                            if !crate::framework::escape_pressed(ui.ctx()) && text != name {
                                                app.run_or_alert("sheet.rename", json!({"sheet": i, "name": text}));
                                            }
                                            app.grid.renaming_tab = None;
                                        }
                                    } else {
                                        ui.painter().text(r.center(), Align2::CENTER_CENTER, &name, font, if active { t.accent } else { t.text });
                                    }
                                    // A right-click activates the tab too, as in Excel, so the menu's sheet commands (Protect
                                    // Sheet, Select All Sheets) act on the sheet that was clicked rather than the one that was active.
                                    if resp.clicked() || (resp.secondary_clicked() && !active) {
                                        activate_sheet(app, i);
                                    }
                                    if resp.double_clicked() {
                                        app.grid.renaming_tab = Some(i);
                                        app.grid.rename_text = name.clone();
                                    }
                                    // Drag to reorder; with the copy modifier held, drop a copy instead.
                                    let copy = drop_copies_sheet(ui.input(|inp| inp.modifiers), ui.ctx().os() == egui::os::OperatingSystem::Mac);
                                    if resp.dragged() && copy {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::Copy);
                                    }
                                    if resp.drag_stopped()
                                        && let Some(p) = ui.input(|inp| inp.pointer.interact_pos())
                                    {
                                        let dx = p.x - r.center().x;
                                        let steps = (dx / w).round() as i64;
                                        if let Some(params) = tab_drop(i, steps, copy) {
                                            app.run_or_alert("sheet.move", params);
                                        }
                                    }
                                    resp.context_menu(|ui| {
                                        ui.set_min_width(180.0);
                                        if ui.action(app.ui.language.tr("Insert Sheet")).clicked() {
                                            app.run_or_alert("home.insertSheet", json!({"before": i}));
                                        }
                                        if ui.action(app.ui.language.tr("Delete")).clicked() {
                                            app.run_or_alert("home.deleteSheet", json!({"sheet": i}));
                                        }
                                        if ui.action(app.ui.language.tr("Rename")).clicked() {
                                            app.grid.renaming_tab = Some(i);
                                            app.grid.rename_text = name.clone();
                                        }
                                        if ui.action(app.ui.language.tr("Move or Copy…")).clicked() {
                                            app.open_dialog("moveSheet", json!({"sheet": i}));
                                        }
                                        if ui.action(app.ui.language.tr("Duplicate")).clicked() {
                                            app.run_or_alert("sheet.move", json!({"sheet": i, "to": i + 1, "copy": true}));
                                        }
                                        ui.menu_button(app.ui.language.tr("Tab Color"), |ui| {
                                            let colors = app.session.active().map(|d| d.wb.theme.colors).unwrap_or_default();
                                            if let Some(c) = crate::widgets::color_palette_fixed(ui, &colors, app.ui.language.tr("No Color")) {
                                                app.run_or_alert("sheet.tabColor", json!({"sheet": i, "color": c}));
                                                ui.close();
                                            }
                                        });
                                        ui.rule();
                                        if ui.action(app.ui.language.tr("Hide")).clicked() {
                                            app.run_or_alert("sheet.hide", json!({"sheet": i}));
                                        }
                                        if ui.action(app.ui.language.tr("Unhide…")).clicked() {
                                            app.run_or_alert("sheet.unhide", json!({}));
                                        }
                                        ui.rule();
                                        let protected = app.active_sheet_protected();
                                        if ui
                                            .action(if protected {
                                                app.ui.language.tr("Unprotect Sheet…")
                                            } else {
                                                app.ui.language.tr("Protect Sheet…")
                                            })
                                            .clicked()
                                        {
                                            app.open_dialog("protectSheet", json!({}));
                                        }
                                        if ui.action(app.ui.language.tr("Select All Sheets")).clicked() {
                                            ui.close();
                                        }
                                    });
                                }
                            });
                        });
                });
                ui.add_space(6.0);
                if crate::widgets::icon_button(ui, Icon::Plus, t.text_dim, app.ui.language.tr("New sheet (⇧F11)"), vec2(26.0, 26.0)).clicked() {
                    app.run_or_alert("home.insertSheet", json!({}));
                }
            }
            if !view.show_horizontal_scroll {
                return;
            }
            // The track ends where the grid does, so it stops under the vertical scrollbar.
            let avail = ui.available_rect_before_wrap();
            let right = app.grid.rect.map_or(avail.right(), |r| r.right()).min(avail.right());
            // The handle sits at the track's left edge. With a dragged share, the room the tabs
            // don't fill stays empty before it.
            let split_left =
                share.map_or(avail.left(), |share| (bar_left + bar_width * share).min(right - SPLIT_WIDTH - MIN_TRACK).max(avail.left()));
            let split = Rect::from_min_max(pos2(split_left, avail.top()), pos2(split_left + SPLIT_WIDTH, avail.bottom()));
            // Without sheet tabs there is nothing to split: the scroll bar takes the bar.
            let track_left = if view.show_sheet_tabs {
                tab_split_handle(app, ui, split, (bar_left, bar_width), right, uid, &t);
                split.right()
            } else {
                avail.left()
            };
            let track = Rect::from_min_max(pos2(track_left, avail.center().y - 7.0), pos2(right, avail.center().y + 7.0));
            crate::grid::horizontal_scrollbar(app, ui, track, &t);
        });
    });
}

/// How many statistics, given their widths left to right, fit when drawn from the right end of
/// `room` points with `gap` points of space after each. The leftmost (lowest-priority) labels are
/// the ones left out; a label wider than the whole room leaves none.
fn fitting_statistics(widths: &[f32], room: f32, gap: f32) -> usize {
    let mut used = 0.0;
    let mut kept = 0;
    for w in widths.iter().rev() {
        let need = w + gap;
        if used + need > room {
            break;
        }
        used += need;
        kept += 1;
    }
    kept
}

fn status_bar_context_key_pressed(ctx: &egui::Context) -> bool {
    let in_egui = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Menu) || i.consume_key(egui::Modifiers::SHIFT, egui::Key::F10));
    if in_egui {
        return true;
    }
    craft_ui::runtime::keys::pass_events(ctx).iter().any(|(_, ev)| {
        matches!(ev, egui::Event::Key { key: egui::Key::Menu, pressed: true, repeat: false, modifiers, .. } if modifiers.is_none())
            || matches!(ev, egui::Event::Key { key: egui::Key::F10, pressed: true, repeat: false, modifiers, .. } if modifiers.shift_only())
    })
}

/// Draws status mode/messages, zoom controls/view-mode buttons and selection statistics.
pub fn status_bar(app: &mut SheetApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let menu_id = egui::Id::unique("gridcraft.status_bar.menu");
    let menu_anchor_key = menu_id.with("anchor");
    let zoom_id = menu_id.with("zoom");
    let mut open_menu_at: Option<Rect> = None;
    let mut focused_rect: Option<Rect> = None;
    let mut bar_layer = ui.layer_id();
    let mut bar_rect = Rect::NOTHING;
    egui::Panel::bottom("status_bar").exact_size(26.0).frame(egui::Frame::NONE.fill(t.status_bar).inner_margin(egui::Margin::symmetric(12, 0))).show(
        ui,
        |ui| {
            bar_layer = ui.layer_id();
            bar_rect = ui.max_rect();
            // A right-click anywhere on the status bar (or context-menu key / Shift+F10 on a
            // focused status-bar control) opens the statistics menu, the text included, so its
            // labels are not selectable.
            let background = ui.interact(ui.max_rect(), egui::Id::unique("gridcraft.status_bar"), Sense::click());
            if background.secondary_clicked() {
                let pos = ui.ctx().pointer_interact_pos().unwrap_or_else(|| background.rect.center());
                open_menu_at = Some(Rect::from_min_size(pos, vec2(0.0, 0.0)));
            }
            if background.has_focus() {
                focused_rect = Some(background.rect);
            }
            let text = |ui: &mut Ui, rich: egui::RichText| {
                ui.add(crate::controls::Caption::new(rich));
            };
            ui.horizontal_centered(|ui| {
                let mode = match app.session.mode {
                    gridcraft_engine::Mode::Ready => "Ready",
                    gridcraft_engine::Mode::Enter => "Enter",
                    gridcraft_engine::Mode::Edit => "Edit",
                    gridcraft_engine::Mode::Point => "Point",
                };
                text(ui, egui::RichText::new(app.ui.language.tr(mode)).font(theme::ui_font(12.5)).color(t.text_dim));
                // F8 / Shift+F8 selection mode.
                if let Some(label) = app.grid.selection_mode.status_text() {
                    ui.add_space(12.0);
                    text(ui, egui::RichText::new(app.ui.language.tr(label)).font(theme::ui_font(12.5)).color(t.text_dim));
                }
                crate::macro_ui::status(app, ui);
                if let Some(d) = app.session.active() {
                    if d.wb.vba_project.is_some() {
                        ui.add_space(12.0);
                        text(ui, egui::RichText::new("Macros preserved (not executed)").font(theme::ui_font(12.5)).color(t.danger));
                    }
                    if d.wb.calc.mode == gridcraft_engine::model::CalcMode::Manual {
                        ui.add_space(12.0);
                        text(ui, egui::RichText::new(app.ui.language.tr("Calculate")).font(theme::ui_font(12.5)).color(t.text_dim));
                    }
                    if !d.calc.circular.is_empty() {
                        ui.add_space(12.0);
                        // Only a loop on the active sheet is named, so the address needs no sheet.
                        let label = match d.calc.circular.iter().find(|(si, _)| *si == d.wb.active_sheet()) {
                            Some((_, c)) => app.ui.language.tr_fill("Circular References: {cell}", &[("cell", &c.a1())]),
                            None => app.ui.language.tr("Circular References").to_owned(),
                        };
                        text(ui, egui::RichText::new(label).font(theme::ui_font(12.5)).color(t.danger));
                    }
                    if app.session.clipboard.is_some() && app.editor.is_none() {
                        ui.add_space(12.0);
                        text(
                            ui,
                            egui::RichText::new(app.ui.language.tr("Select destination and press Enter or choose Paste"))
                                .font(theme::ui_font(12.5))
                                .color(t.text_dim),
                        );
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Zoom percentage and slider.
                    let zoom = app.session.active().and_then(|d| d.wb.active().map(|s| s.zoom)).unwrap_or(100);
                    let visible = format!("{zoom}%");
                    let zoom_name = format!("{visible}, {}", app.ui.language.tr("Zoom"));
                    let zoom_btn = crate::controls::status_bar_button(ui, zoom_id, &zoom_name, &visible);
                    if zoom_btn.has_focus() {
                        focused_rect = Some(zoom_btn.rect);
                    }
                    if zoom_btn.clicked() {
                        app.open_dialog("zoom", json!({}));
                    }
                    if zoom_btn.interact(Sense::click()).secondary_clicked() {
                        let pos = ui.ctx().pointer_interact_pos().unwrap_or_else(|| zoom_btn.rect.center());
                        open_menu_at = Some(Rect::from_min_size(pos, vec2(0.0, 0.0)));
                    }
                    ui.add_space(4.0);
                    let zoom_in = crate::widgets::icon_button(ui, Icon::Plus, t.text_dim, "Zoom In", vec2(18.0, 18.0));
                    if zoom_in.has_focus() {
                        focused_rect = Some(zoom_in.rect);
                    }
                    if zoom_in.clicked() {
                        let z = ((zoom as f32 / 10.0).floor() * 10.0 + 10.0).min(400.0);
                        app.run_or_alert("view.zoom", json!({"percent": z}));
                    }
                    let mut z = zoom as f32;
                    let slider = ui.add(egui::Slider::new(&mut z, 10.0..=400.0).show_value(false).logarithmic(true));
                    ui.ctx().accesskit_node_builder(slider.id, |node| node.set_label(app.ui.language.tr("Zoom")));
                    if slider.has_focus() {
                        focused_rect = Some(slider.rect);
                    }
                    if slider.changed() {
                        let from = crate::grid::Trace::key(app);
                        let _ = app.session.run("view.zoom", json!({"percent": z.round()}));
                        crate::grid::Trace::keep_through_zoom(app, from);
                    }
                    let zoom_out = crate::widgets::icon_button(ui, Icon::Minus, t.text_dim, "Zoom Out", vec2(18.0, 18.0));
                    if zoom_out.has_focus() {
                        focused_rect = Some(zoom_out.rect);
                    }
                    if zoom_out.clicked() {
                        let z = ((zoom as f32 / 10.0).ceil() * 10.0 - 10.0).max(10.0);
                        app.run_or_alert("view.zoom", json!({"percent": z}));
                    }
                    ui.add_space(10.0);
                    for (icon, tip, mode, cmd) in [
                        (Icon::PageBreak, "Page Break Preview", "pageBreakPreview", "view.pageBreakPreview"),
                        (Icon::PageLayout, "Page Layout", "pageLayout", "view.pageLayout"),
                        (Icon::Normal, "Normal", "normal", "view.normal"),
                    ] {
                        let (r, resp) = ui.allocate_exact_size(vec2(26.0, 20.0), Sense::click());
                        let cur = app.session.active().and_then(|d| d.wb.active().map(|s| s.view.as_str())).unwrap_or("normal");
                        let selected = cur == mode;
                        if selected {
                            ui.painter().rect_filled(r, 3.0, t.pressed);
                            ui.painter().rect_stroke(r, 3.0, egui::Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(r, 3.0, t.hover);
                        }
                        if resp.has_focus() {
                            ui.painter().rect_stroke(r.shrink(1.0), 3.0, egui::Stroke::new(1.5, t.accent), egui::StrokeKind::Inside);
                            focused_rect = Some(r);
                        }
                        icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(14.0, 14.0)), icon, t.text_dim);
                        let label = app.ui.language.tr(tip);
                        let enabled = ui.is_enabled();
                        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, label));
                        ui.ctx().accesskit_node_builder(resp.id, |node| {
                            node.set_label(label);
                            node.set_toggled(if selected { egui::accesskit::Toggled::True } else { egui::accesskit::Toggled::False });
                        });
                        if resp.secondary_clicked() {
                            let pos = ui.ctx().pointer_interact_pos().unwrap_or_else(|| r.center());
                            open_menu_at = Some(Rect::from_min_size(pos, vec2(0.0, 0.0)));
                        }
                        if resp.on_hover_text(label).clicked() {
                            app.run_or_alert(cmd, json!({}));
                        }
                    }
                    ui.add_space(16.0);
                    // The layout runs right to left, so the last statistic is drawn first.
                    // Clicking a statistic copies its value (without the label) to the clipboard.
                    // Only the rightmost statistics that fit are drawn: on a narrow window the rest
                    // would paint over the mode text such as "Ready" at the left end (#4187).
                    let stats = selection_statistics(app);
                    let copy_word = app.ui.language.tr("Copy");
                    let widths: Vec<f32> = stats.iter().map(|(_, p)| crate::controls::status_bar_button_width(ui, p)).collect();
                    // Each button is followed by egui's automatic item spacing as well as the
                    // explicit 10 points of `add_space` below.
                    let gap = 10.0 + ui.spacing().item_spacing.x;
                    let keep = fitting_statistics(&widths, ui.available_width(), gap);
                    let span = stats.len();
                    for (key, p) in stats.into_iter().skip(span - keep).rev() {
                        let value = p.split_once(": ").map_or(p.as_str(), |(_, v)| v).to_owned();
                        let name = format!("{p}, {copy_word}");
                        let resp = crate::controls::status_bar_button(ui, menu_id.with(key), &name, &p)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(app.ui.language.tr("Click to copy"));
                        if resp.has_focus() {
                            focused_rect = Some(resp.rect);
                        }
                        if resp.clicked() {
                            ui.ctx().copy_text(value);
                        }
                        // The button senses clicks, so it also has to open the statistics menu on right-click.
                        if resp.interact(Sense::click()).secondary_clicked() {
                            let pos = ui.ctx().pointer_interact_pos().unwrap_or_else(|| resp.rect.center());
                            open_menu_at = Some(Rect::from_min_size(pos, vec2(0.0, 0.0)));
                        }
                        ui.add_space(10.0);
                    }
                });
            });
        },
    );
    let keyboard_key = menu_id.with("keyboard_opener");
    let mut keyboard = ui.data_mut(|d| d.remove_temp::<Option<(egui::Id, bool)>>(keyboard_key)).flatten();
    if open_menu_at.is_some() {
        keyboard = None;
    } else if let Some(rect) = focused_rect
        && status_bar_context_key_pressed(ui.ctx())
    {
        open_menu_at = Some(rect);
        keyboard = ui.memory(|m| m.focused()).map(|id| (id, true));
    }
    let open_cmd = open_menu_at.map(|rect| {
        ui.ctx().data_mut(|d| d.insert_temp(menu_anchor_key, rect));
        egui::SetOpenCommand::Bool(true)
    });
    if open_cmd.is_some() || egui::Popup::is_id_open(ui.ctx(), menu_id) {
        let anchor = ui.ctx().data(|d| d.get_temp::<Rect>(menu_anchor_key)).unwrap_or(bar_rect);
        let escape = open_cmd.is_none() && keyboard.is_some() && crate::framework::consume_escape(ui.ctx());
        egui::Popup::new(menu_id, ui.ctx().clone(), anchor, bar_layer)
            .kind(egui::PopupKind::Menu)
            .align(egui::RectAlign::TOP_START)
            .align_alternatives(&[egui::RectAlign::TOP_END, egui::RectAlign::BOTTOM_START, egui::RectAlign::BOTTOM_END])
            .style(egui::containers::menu::menu_style)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .open_memory(if escape { Some(egui::SetOpenCommand::Bool(false)) } else { open_cmd })
            .show(|ui| {
                let first = keyboard.as_mut().is_some_and(|(_, pending)| {
                    if *pending && ui.is_sizing_pass() {
                        ui.ctx().request_repaint();
                        false
                    } else {
                        std::mem::take(pending)
                    }
                });
                status_bar_menu(app, ui, first);
            });
        if let Some((opener, pending)) = keyboard {
            if escape {
                let target = if ui.ctx().viewport(|v| v.this_pass.widgets.get(opener).is_some()) { opener } else { zoom_id };
                ui.memory_mut(|m| m.request_focus(target));
                craft_ui::runtime::focus::request(ui.ctx(), craft_ui::runtime::focus::FocusTarget::Id(target));
                ui.ctx().request_repaint();
            } else if egui::Popup::is_id_open(ui.ctx(), menu_id) {
                ui.data_mut(|d| d.insert_temp(keyboard_key, Some((opener, pending))));
            }
        }
    }
}

/// The statistics the status bar shows for a selection of more than one cell, left to right: Average, Count,
/// Numerical Count, Minimum, Maximum, Sum. Each one shows when it is turned on (`view.statusBar`)
/// and the selection has a value for it.
fn selection_statistics(app: &SheetApp) -> Vec<(&'static str, String)> {
    let Some(d) = app.session.active() else { return vec![] };
    let key = (d.uid, d.revision, d.wb.active_sheet(), d.selection.active, d.selection.ranges.clone(), app.session.prefs.status_bar, app.ui.language);
    let mut cache = app.stats_cache.borrow_mut();
    if cache.key.as_ref() != Some(&key) {
        cache.parts = compute_statistics(app);
        cache.key = Some(key);
        cache.computed += 1;
    }
    cache.parts.clone()
}

/// The last statistics shown, with the inputs they were computed from.
#[derive(Default)]
pub(crate) struct StatsCache {
    key: Option<(
        u64,
        u64,
        usize,
        gridcraft_engine::core::CellRef,
        Vec<gridcraft_engine::core::RangeRef>,
        gridcraft_engine::StatusBarStats,
        crate::i18n::Language,
    )>,
    parts: Vec<String>,
    /// How many times the selection was scanned.
    pub(crate) computed: u64,
}

fn compute_statistics(app: &SheetApp) -> Vec<String> {
    let Some(d) = app.session.active() else { return vec![] };
    let Some(sh) = d.wb.active() else { return vec![] };
    if d.selection.is_single_cell() {
        return vec![];
    }
    let on = app.session.prefs.status_bar;
    if !(on.average || on.count || on.numerical_count || on.minimum || on.maximum || on.sum) {
        return vec![];
    }
    let st = gridcraft_engine::display::stats(sh, &d.selection.ranges);
    let fmt = |v: f64| {
        let code = d.wb.styles.get(sh.style_id(d.selection.active)).num_fmt.as_str().to_string();
        let code = if code == "General" { "#,##0.##########".to_string() } else { code };
        gridcraft_engine::display::format(&gridcraft_engine::core::Value::Number(v), &code, &d.wb).text.trim_end_matches('.').to_string()
    };
    // The label the right-click menu shows, then the value: clicking a statistic copies the part
    // after `": "`.
    let lang = app.ui.language;
    let part = |key: &'static str, label: &str, value: String| (key, format!("{}: {value}", lang.tr(label)));
    let mut parts = Vec::new();
    if on.average
        && let Some(a) = st.average
    {
        parts.push(part("average", "Average", fmt(a)));
    }
    if on.count && st.count > 0 {
        parts.push(part("count", "Count", st.count.to_string()));
    }
    if on.numerical_count && st.count > 0 {
        parts.push(part("numericalCount", "Numerical Count", st.numeric.to_string()));
    }
    if on.minimum && st.numeric > 0 {
        parts.push(part("minimum", "Minimum", fmt(st.min)));
    }
    if on.maximum && st.numeric > 0 {
        parts.push(part("maximum", "Maximum", fmt(st.max)));
    }
    if on.sum && st.numeric > 0 {
        parts.push(part("sum", "Sum", fmt(st.sum)));
    }
    parts
}

/// The status bar's context menu: a check item for each statistic, each one running `view.statusBar`.
fn status_bar_menu(app: &mut SheetApp, ui: &mut Ui, focus_first: bool) {
    ui.set_min_width(180.0);
    let st = app.session.prefs.status_bar;
    for (key, label, mut on) in [
        ("average", "Average", st.average),
        ("count", "Count", st.count),
        ("numericalCount", "Numerical Count", st.numerical_count),
        ("minimum", "Minimum", st.minimum),
        ("maximum", "Maximum", st.maximum),
        ("sum", "Sum", st.sum),
    ] {
        let check = ui.check(&mut on, app.ui.language.tr(label));
        if focus_first && key == "average" {
            check.request_focus();
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        if check.changed() {
            app.run_or_alert("view.statusBar", json!({ key: on }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MIN_TRACK, NEW_SHEET_WIDTH, SPLIT_WIDTH, activate_sheet, dragged_share, drop_copies_sheet, edge_sheet, navigator_items, rename_needs_focus,
        tab_drop,
    };
    use crate::SheetApp;
    use egui::Modifiers;
    use gridcraft_engine::model::{Sheet, Visibility};
    use serde_json::json;
    use std::sync::Arc;

    fn workbook_abc() -> SheetApp {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.run("home.insertSheet", json!({})).unwrap();
        app.run("home.insertSheet", json!({})).unwrap();
        for (i, name) in ["A", "B", "C"].into_iter().enumerate() {
            app.run("sheet.rename", json!({"sheet": i, "name": name})).unwrap();
        }
        app
    }

    fn names(app: &SheetApp) -> Vec<String> {
        app.session.active().unwrap().wb.sheets.iter().map(|s| s.name.clone()).collect()
    }

    fn statistic_labels(app: &SheetApp) -> Vec<String> {
        super::selection_statistics(app).into_iter().map(|(_, label)| label).collect()
    }

    #[test]
    fn status_bar_statistics_follow_the_interface_language() {
        use crate::i18n::Language;
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        for (cell, input) in [("A1", "1"), ("A2", "2"), ("A3", "3")] {
            app.run("cell.set", json!({"cell": cell, "input": input})).unwrap();
        }
        app.run("selection.set", json!({"range": "A1:A3"})).unwrap();
        app.run("view.statusBar", json!({"numericalCount": true, "minimum": true, "maximum": true})).unwrap();
        let parts = [("Average", "2"), ("Count", "3"), ("Numerical Count", "3"), ("Minimum", "1"), ("Maximum", "3"), ("Sum", "6")];
        let english: Vec<String> = parts.iter().map(|(label, value)| format!("{label}: {value}")).collect();
        assert_eq!(statistic_labels(&app), english);
        app.ui.language = Language::It;
        let italian: Vec<String> = parts.iter().map(|(label, value)| format!("{}: {value}", Language::It.tr(label))).collect();
        assert_eq!(statistic_labels(&app), italian, "each label as the right-click menu shows it");
        assert!(italian.iter().zip(&english).all(|(it, en)| it != en), "the Italian catalog translates every label: {italian:?}");
    }

    #[test]
    fn statistics_that_do_not_fit_are_left_out() {
        // Widths left to right (Average, Count, Sum), 10 points of gap after each. Only a suffix fits.
        let widths = [60.0, 50.0, 40.0];
        assert_eq!(super::fitting_statistics(&widths, 300.0, 10.0), 3);
        assert_eq!(super::fitting_statistics(&widths, 159.0, 10.0), 2);
        assert_eq!(super::fitting_statistics(&widths, 100.0, 10.0), 1);
        assert_eq!(super::fitting_statistics(&widths, 49.0, 10.0), 0);
    }

    #[test]
    fn status_bar_shows_the_statistics_that_are_turned_on_in_order() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        for (cell, input) in [("A1", "4"), ("A2", "-1"), ("A3", "x"), ("A4", "9")] {
            app.run("cell.set", json!({"cell": cell, "input": input})).unwrap();
        }
        app.run("selection.set", json!({"range": "A1:A5"})).unwrap();
        assert_eq!(statistic_labels(&app), ["Average: 4", "Count: 4", "Sum: 12"]);
        app.run("view.statusBar", json!({"numericalCount": true, "minimum": true, "maximum": true})).unwrap();
        assert_eq!(statistic_labels(&app), ["Average: 4", "Count: 4", "Numerical Count: 3", "Minimum: -1", "Maximum: 9", "Sum: 12"]);
        app.run("view.statusBar", json!({"average": false, "count": false, "sum": false})).unwrap();
        assert_eq!(statistic_labels(&app), ["Numerical Count: 3", "Minimum: -1", "Maximum: 9"]);
        // Text only: Count and Numerical Count, nothing that needs a number.
        app.run("view.statusBar", json!({"average": true, "count": true, "sum": true})).unwrap();
        app.run("cell.set", json!({"cell": "B1", "input": "a"})).unwrap();
        app.run("cell.set", json!({"cell": "B2", "input": "b"})).unwrap();
        app.run("selection.set", json!({"range": "B1:B2"})).unwrap();
        assert_eq!(statistic_labels(&app), ["Count: 2", "Numerical Count: 0"]);
        app.run("selection.set", json!({"range": "A1"})).unwrap();
        assert!(statistic_labels(&app).is_empty(), "one cell shows no statistics");
    }

    #[test]
    fn status_bar_statistics_are_scanned_once_per_selection_and_data_change() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.run("range.setValues", json!({"range": "A1", "values": [[1], [2], [3]]})).unwrap();
        app.run("selection.set", json!({"range": "A1:A3"})).unwrap();
        for _ in 0..5 {
            assert_eq!(super::selection_statistics(&app), ["Average: 2", "Count: 3", "Sum: 6"]);
        }
        assert_eq!(app.stats_cache.borrow().computed, 1, "repeated frames reuse the answer");
        app.run("cell.set", json!({"cell": "A3", "input": "5"})).unwrap();
        assert_eq!(super::selection_statistics(&app), ["Average: 2.6666666667", "Count: 3", "Sum: 8"]);
        assert_eq!(app.stats_cache.borrow().computed, 2, "an edit recomputes");
        app.run("selection.set", json!({"range": "A1:A2"})).unwrap();
        assert_eq!(super::selection_statistics(&app), ["Average: 1.5", "Count: 2", "Sum: 3"]);
        assert_eq!(app.stats_cache.borrow().computed, 3, "a new selection recomputes");
        // Turning every statistic off avoids scanning and clears the labels.
        app.run(
            "view.statusBar",
            json!({"average": false, "count": false, "numericalCount": false, "minimum": false, "maximum": false, "sum": false}),
        )
        .unwrap();
        assert!(super::selection_statistics(&app).is_empty());
        assert_eq!(app.stats_cache.borrow().computed, 4);
    }

    #[test]
    fn status_bar_statistics_follow_a_manual_recalculation() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let mut app = SheetApp::new(session, Default::default());
        app.run("range.setValues", json!({"range": "A1", "values": [[1], [2]]})).unwrap();
        app.run("cell.set", json!({"cell": "B1", "input": "=A1"})).unwrap();
        app.run("cell.set", json!({"cell": "B2", "input": "=A2"})).unwrap();
        app.run("formulas.calculationOptions", json!({"mode": "manual"})).unwrap();
        app.run("selection.set", json!({"range": "B1:B2"})).unwrap();
        assert_eq!(super::selection_statistics(&app), ["Average: 1.5", "Count: 2", "Sum: 3"]);
        app.run("cell.set", json!({"cell": "A1", "input": "11"})).unwrap();
        assert_eq!(super::selection_statistics(&app), ["Average: 1.5", "Count: 2", "Sum: 3"], "stale until recalculated");
        app.run("formulas.calculateNow", json!({})).unwrap();
        assert_eq!(super::selection_statistics(&app), ["Average: 6.5", "Count: 2", "Sum: 13"]);
    }

    #[test]
    fn copy_drop_modifier_is_ctrl_or_cmd_or_option_on_mac() {
        // egui reports Ctrl as `command` too off macOS, and Cmd as `mac_cmd` and `command` on macOS.
        assert!(drop_copies_sheet(Modifiers::CTRL | Modifiers::COMMAND, false));
        assert!(!drop_copies_sheet(Modifiers::ALT, false));
        assert!(drop_copies_sheet(Modifiers::MAC_CMD | Modifiers::COMMAND, true));
        assert!(drop_copies_sheet(Modifiers::ALT, true));
        assert!(!drop_copies_sheet(Modifiers::CTRL, true), "Ctrl+click is the context menu on macOS");
        assert!(!drop_copies_sheet(Modifiers::NONE, false));
    }

    #[test]
    fn tab_dropped_with_the_copy_modifier_leaves_a_copy_where_a_move_would_land() {
        let mut app = workbook_abc();
        app.run("sheet.move", tab_drop(0, 1, true).unwrap()).unwrap();
        assert_eq!(names(&app), ["A", "B", "A (2)", "C"]);

        let mut app = workbook_abc();
        app.run("sheet.move", tab_drop(2, -1, true).unwrap()).unwrap();
        assert_eq!(names(&app), ["A", "C (2)", "B", "C"]);

        let mut app = workbook_abc();
        app.run("sheet.move", tab_drop(0, 1, false).unwrap()).unwrap();
        assert_eq!(names(&app), ["B", "A", "C"]);
        assert!(tab_drop(1, 0, true).is_none());
    }

    #[test]
    fn rename_field_takes_focus_once_and_lets_go_on_commit() {
        assert!(rename_needs_focus(false, false), "first frame: grab focus");
        assert!(!rename_needs_focus(true, false), "already focused: do not ask again");
        assert!(!rename_needs_focus(false, true), "Enter or click-away: must not take focus back");
    }

    #[test]
    fn navigator_lists_visible_sheets_by_workbook_index() {
        let mut hidden = Sheet::new("Hidden");
        hidden.visibility = Visibility::Hidden;
        let mut very_hidden = Sheet::new("VeryHidden");
        very_hidden.visibility = Visibility::VeryHidden;
        let sheets = [Sheet::new("Data"), hidden, very_hidden, Sheet::new("Summary")].map(Arc::new);
        assert_eq!(navigator_items(&sheets), vec![("0".to_string(), "Data".to_string()), ("3".to_string(), "Summary".to_string())]);
    }

    #[test]
    fn ctrl_click_on_the_tab_arrows_lands_on_the_first_and_last_visible_sheet() {
        let mut hidden = Sheet::new("Hidden");
        hidden.visibility = Visibility::Hidden;
        let sheets = [hidden.clone(), Sheet::new("A"), Sheet::new("B"), Sheet::new("C"), hidden].map(Arc::new);
        assert_eq!(edge_sheet(&sheets, false), Some(1));
        assert_eq!(edge_sheet(&sheets, true), Some(3));
        assert_eq!(edge_sheet(&[], true), None);
    }

    #[test]
    fn a_rejected_commit_keeps_the_sheet_and_the_edit() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        session.execute("home.insertSheet", json!({})).unwrap();
        session.execute("sheet.activate", json!({"sheet": 0})).unwrap();
        let rule = json!({"range": "A1", "type": "whole", "operator": "between", "formula1": "1", "formula2": "10"});
        session.execute("data.validation", rule).unwrap();
        let mut app = crate::SheetApp::new(session, Default::default());
        app.begin_edit(Some("99".into()), false);
        activate_sheet(&mut app, 1);
        assert_eq!(app.session.active().unwrap().wb.active_sheet(), 0, "a value the validation stops must not leave its sheet");
        assert!(app.editor.is_some(), "the edit stays open to be corrected");
        app.editor.as_mut().unwrap().text = "7".into();
        activate_sheet(&mut app, 1);
        assert_eq!(app.session.active().unwrap().wb.active_sheet(), 1, "the corrected value commits and the sheet changes");
        let a1 = gridcraft_engine::core::CellRef::parse("A1").unwrap();
        assert!(app.session.active().unwrap().wb.sheet(0).unwrap().cell(a1).is_some(), "the value lands on the first sheet");
    }

    #[test]
    fn a_dragged_share_keeps_new_sheet_and_the_scrollbar_shown() {
        // A 1,000 px bar from x = 100 whose track ends at x = 1,100.
        let bar = (100.0, 1000.0);
        assert_eq!(dragged_share(600.0, bar, 1100.0), 0.5);
        assert_eq!(dragged_share(0.0, bar, 1100.0), NEW_SHEET_WIDTH / 1000.0, "New sheet stays shown");
        assert_eq!(dragged_share(1100.0, bar, 1100.0), (1000.0 - SPLIT_WIDTH - MIN_TRACK) / 1000.0, "the track keeps its minimum");
        assert_eq!(dragged_share(f32::NAN, bar, 1100.0), 0.6);
        assert_eq!(dragged_share(600.0, (100.0, 0.0), 1100.0), 0.6, "an empty bar has the default share");
    }
}
