//! Slicer interface: the field picker shown on insert, the settings form's values, how slicers are
//! drawn and clicked on the sheet, and the contextual Slicer tab.

use std::collections::HashMap;

use egui::{Align2, Color32, Painter, Pos2, Rect, Stroke, StrokeKind, pos2, vec2};
use gridcraft_engine::model::{Color, ObjKind, ObjRef, Sheet, Slicer, Workbook};
use serde_json::{Value as Json, json};

use crate::SheetApp;
use crate::chartview::anchor_rect;
use crate::dialogs::{Dialog, Field};
use crate::grid::Geo;
use crate::icons::Icon;
use crate::ribbon::menu_items;
use crate::theme;
use crate::widgets::small_button;

/// Scroll offsets of slicers whose buttons don't all fit, in sheet pixels, by slicer id.
pub(crate) type Scrolls = HashMap<u32, f32>;

const PAD: f32 = 6.0;
const GAP: f32 = 3.0;
const HEADER: f32 = 26.0;
const PX_PER_CM: f32 = 96.0 / 2.54;

/// Geometry of a slicer's parts within its screen rect.
pub struct SlicerLayout {
    pub header: Rect,
    /// Clear-filter button in the header (or in the top corner when the header is hidden).
    pub clear: Rect,
    /// The area the buttons scroll within.
    pub body: Rect,
    /// One rect per value tile, in order; those scrolled out of `body` are not shown.
    pub tiles: Vec<Rect>,
    /// The furthest the buttons can scroll, in sheet pixels.
    pub max_scroll: f32,
}

pub(crate) struct View {
    pub columns: u32,
    pub button_height: f32,
    pub header: bool,
    pub scroll: f32,
}

impl View {
    fn of(sl: &Slicer, scrolls: &Scrolls) -> View {
        View { columns: sl.columns, button_height: sl.button_height, header: sl.show_header, scroll: scrolls.get(&sl.id).copied().unwrap_or(0.0) }
    }
}

pub(crate) fn layout(rect: Rect, z: f32, n: usize, v: &View) -> SlicerLayout {
    let header_h = if v.header { HEADER * z } else { 0.0 };
    let (pad, gap) = (PAD * z, GAP * z);
    let tile_h = v.button_height.max(1.0) * z;
    let header = Rect::from_min_size(rect.min, vec2(rect.width(), header_h));
    let cb = 16.0 * z;
    let clear = Rect::from_min_size(pos2(rect.right() - pad - cb, rect.top() + (HEADER * z - cb) / 2.0), vec2(cb, cb));
    let body = Rect::from_min_max(pos2(rect.left(), header.bottom()), rect.max);
    let cols = v.columns.clamp(1, 20) as usize;
    // Without a header the clear button sits in the top corner, so the buttons leave room for it.
    let reserve = if v.header { 0.0 } else { cb + gap };
    let inner_w = (rect.width() - 2.0 * pad - reserve).max(1.0);
    let tile_w = ((inner_w - (cols as f32 - 1.0) * gap) / cols as f32).max(1.0);
    let rows = n.div_ceil(cols);
    let content = rows as f32 * (tile_h + gap) - gap.min(rows as f32 * gap) + 2.0 * pad;
    let max_scroll = ((content - body.height()) / z.max(0.01)).max(0.0);
    let offset = v.scroll.clamp(0.0, max_scroll) * z;
    let tiles = (0..n)
        .map(|i| {
            let x = rect.left() + pad + (i % cols) as f32 * (tile_w + gap);
            let y = body.top() + pad + (i / cols) as f32 * (tile_h + gap) - offset;
            Rect::from_min_size(pos2(x, y), vec2(tile_w, tile_h))
        })
        .collect();
    SlicerLayout { header, clear, body, tiles, max_scroll }
}

/// The layout of a slicer with the default button height and a header, not scrolled.
pub fn slicer_layout(rect: Rect, z: f32, n: usize, columns: u32) -> SlicerLayout {
    layout(rect, z, n, &View { columns, button_height: Slicer::BUTTON_HEIGHT, header: true, scroll: 0.0 })
}

/// The accent a style name picks from the workbook's theme, and whether it is a dark style.
fn style_colors(wb: &Workbook, style: &str) -> (Color32, bool) {
    let number = |prefix: &str| style.strip_prefix(prefix).and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=6).contains(n));
    let (n, dark) = match (number("SlicerStyleDark"), number("SlicerStyleLight")) {
        (Some(n), _) => (Some(n), true),
        (None, Some(n)) => (Some(n), false),
        // The default is Light 1; the two "Other" styles are neutral.
        (None, None) if style.is_empty() => (Some(1), false),
        (None, None) => (None, false),
    };
    let rgb = n.and_then(|n| Color::Theme(3 + n, 0).resolve(&wb.theme)).unwrap_or([0x80, 0x80, 0x80]);
    (Color32::from_rgb(rgb[0], rgb[1], rgb[2]), dark)
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Black or white, whichever reads better on `fill`.
fn text_on(fill: Color32) -> Color32 {
    let lin = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let l = 0.2126 * lin(fill.r()) + 0.7152 * lin(fill.g()) + 0.0722 * lin(fill.b());
    if l > 0.179 { Color32::BLACK } else { Color32::WHITE }
}

/// Selected and unselected button fills of a style.
fn button_colors(wb: &Workbook, style: &str, surface: Color32) -> (Color32, Color32) {
    let (accent, dark) = style_colors(wb, style);
    let on = if dark { accent } else { mix(accent, Color32::WHITE, 0.55) };
    (on, mix(surface, Color32::from_gray(0x80), 0.14))
}

pub(crate) fn paint(app: &SheetApp, p: &Painter, geo: &Geo, wb: &Workbook, si: usize, sh: &Sheet) {
    let tk = theme::Tokens::get(p.ctx());
    for sl in &sh.slicers {
        let r = anchor_rect(geo, sh, &sl.anchor);
        if !r.intersects(p.clip_rect()) {
            continue;
        }
        let items = gridcraft_engine::cmd::slicer::items(wb, si, sl);
        let lay = layout(r, geo.z, items.len(), &View::of(sl, &app.grid.slicer_scroll));
        let radius = 4.0 * geo.z;
        let (accent, dark) = style_colors(wb, &sl.style);
        let (on_fill, off_fill) = button_colors(wb, &sl.style, tk.window);
        let card = p.with_clip_rect(r.intersect(p.clip_rect()));
        p.rect_filled(r.translate(vec2(0.0, 1.5)), radius, Color32::from_black_alpha(18));
        p.rect_filled(r, radius, tk.window);
        p.rect_stroke(r, radius, Stroke::new(1.0, if dark { accent } else { tk.separator }), StrokeKind::Inside);
        if sl.show_header {
            let caption = if sl.caption.is_empty() { &sl.column } else { &sl.caption };
            let header =
                card.with_clip_rect(Rect::from_min_max(lay.header.min, pos2(lay.clear.left(), lay.header.bottom())).intersect(card.clip_rect()));
            header.text(lay.header.left_center() + vec2(8.0 * geo.z, 0.0), Align2::LEFT_CENTER, caption, theme::ui_bold(12.5 * geo.z), tk.text);
            let y = lay.header.bottom() - 1.0;
            card.line_segment([pos2(r.left() + PAD * geo.z, y), pos2(r.right() - PAD * geo.z, y)], Stroke::new(1.5, accent));
        }
        // Clear-filter button (tinted when a filter is active).
        let filtered = gridcraft_engine::cmd::slicer::selection(wb, si, sl).is_some();
        if let Some(icon) = crate::icons::from_name("filter") {
            crate::icons::paint(&card, lay.clear, icon, if filtered { tk.accent } else { tk.text_dim });
        }
        let body = p.with_clip_rect(lay.body.intersect(p.clip_rect()));
        for (item, tr) in items.iter().zip(&lay.tiles) {
            if !tr.intersects(lay.body) {
                continue;
            }
            let fill = if item.selected { on_fill } else { off_fill };
            // A value the other filters leave without rows is faded and outlined, not filled.
            let (fill, fg) = if item.has_data { (fill, text_on(fill)) } else { (mix(tk.window, fill, 0.3), tk.text_dim) };
            body.rect_filled(*tr, 3.0 * geo.z, fill);
            if item.selected {
                body.rect_stroke(*tr, 3.0 * geo.z, Stroke::new(1.0, accent), StrokeKind::Inside);
            }
            let text = body.with_clip_rect(tr.intersect(body.clip_rect()));
            text.text(tr.left_center() + vec2(6.0 * geo.z, 0.0), Align2::LEFT_CENTER, &item.value, theme::ui_font(12.0 * geo.z), fg);
        }
        if lay.max_scroll > 0.0 {
            let track = lay.body.height() - 4.0;
            let thumb = (track * track / (track + lay.max_scroll * geo.z)).max(16.0 * geo.z).min(track);
            let at = app.grid.slicer_scroll.get(&sl.id).copied().unwrap_or(0.0).clamp(0.0, lay.max_scroll) / lay.max_scroll;
            let bar = Rect::from_min_size(pos2(r.right() - 4.0, lay.body.top() + 2.0 + at * (track - thumb)), vec2(3.0, thumb));
            body.rect_filled(bar, 1.5, tk.text_dim);
        }
    }
}

/// What a click inside a slicer hit.
pub enum SlicerAction {
    Toggle(String),
    Clear,
}

/// [`slicer_click`] on slicers scrolled as `scrolls` says.
pub(crate) fn click(geo: &Geo, sh: &Sheet, wb: &Workbook, si: usize, p: Pos2, scrolls: &Scrolls) -> Option<(u32, SlicerAction)> {
    if !geo.cells.contains(p) || crate::chartview::objects_hidden(wb) {
        return None;
    }
    for sl in sh.slicers.iter().rev() {
        let r = anchor_rect(geo, sh, &sl.anchor);
        if !r.contains(p) {
            continue;
        }
        let items = gridcraft_engine::cmd::slicer::items(wb, si, sl);
        let lay = layout(r, geo.z, items.len(), &View::of(sl, scrolls));
        if lay.clear.contains(p) {
            return Some((sl.id, SlicerAction::Clear));
        }
        if lay.body.contains(p) {
            for (item, tr) in items.iter().zip(&lay.tiles) {
                if tr.contains(p) {
                    return Some((sl.id, SlicerAction::Toggle(item.value.clone())));
                }
            }
        }
        return None; // inside this (topmost) slicer, but on its header/background → select/drag
    }
    None
}

/// A click on a slicer's value tile or clear button, if any. A click elsewhere in a slicer returns
/// `None` so the caller can treat it as a select/drag on the object.
pub fn slicer_click(geo: &Geo, sh: &Sheet, wb: &Workbook, si: usize, p: Pos2) -> Option<(u32, SlicerAction)> {
    click(geo, sh, wb, si, p, &Scrolls::new())
}

/// Turns a wheel movement of `delta` screen points over a slicer that has more buttons than fit into
/// scrolling it. True when a slicer took the movement, so the sheet stays where it is.
pub(crate) fn wheel(geo: &Geo, sh: &Sheet, wb: &Workbook, si: usize, p: Pos2, delta: f32, scrolls: &mut Scrolls) -> bool {
    if !geo.cells.contains(p) || crate::chartview::objects_hidden(wb) {
        return false;
    }
    let Some(sl) = sh.slicers.iter().rev().find(|sl| anchor_rect(geo, sh, &sl.anchor).contains(p)) else { return false };
    let n = gridcraft_engine::cmd::slicer::items(wb, si, sl).len();
    let max = layout(anchor_rect(geo, sh, &sl.anchor), geo.z, n, &View::of(sl, scrolls)).max_scroll;
    if max <= 0.0 {
        return false;
    }
    let at = scrolls.entry(sl.id).or_insert(0.0);
    *at = (*at - delta / geo.z.max(0.01)).clamp(0.0, max);
    true
}

/// The table an insert would use: the one named, else the one around the active cell.
pub(crate) fn target_table(app: &SheetApp, params: &Json) -> Option<(String, Vec<String>)> {
    let doc = app.session.active()?;
    let table = match params.get("table").and_then(Json::as_str) {
        Some(name) => doc.wb.table(name).and_then(|(si, ti)| doc.wb.sheet(si)?.tables.get(ti)),
        None => doc.wb.active()?.table_at(doc.selection.active),
    }?;
    Some((table.name.clone(), table.columns.iter().map(|c| c.name.clone()).collect()))
}

/// The Insert Slicers and Slicer Settings dialogs.
pub(crate) fn dialog(app: &SheetApp, name: &str, params: &Json) -> Option<Dialog> {
    if name == "insertSlicer" {
        let (table, columns) = target_table(app, params)?;
        let mut d = Dialog::custom("insertSlicer", "Insert Slicers", json!({"table": table, "options": columns, "fields": []}));
        d.command = Some("insert.slicer");
        return Some(d);
    }
    let sl = selected(app).filter(|_| name == "slicerSettings")?;
    Some(Dialog::form(
        "slicerSettings",
        "Slicer Settings",
        "slicer.set",
        vec![
            Field::Text { key: "caption", label: "Caption:" },
            Field::Check { key: "showHeader", label: "Display header" },
            Field::Check { key: "descending", label: "Sort Z to A" },
        ],
        json!({"slicer": sl.id, "caption": sl.caption, "showHeader": sl.show_header, "descending": sl.descending}),
    ))
}

/// The body of the Insert Slicers dialog: one check box per column of the table.
pub(crate) fn field_picker(ui: &mut egui::Ui, d: &mut Dialog) {
    let columns: Vec<String> = d
        .values
        .get("options")
        .and_then(Json::as_array)
        .map(|a| a.iter().filter_map(|c| c.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let mut chosen: Vec<String> = d
        .values
        .get("fields")
        .and_then(Json::as_array)
        .map(|a| a.iter().filter_map(|c| c.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let mut changed = false;
    egui::ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
        for column in &columns {
            let mut on = chosen.contains(column);
            if ui.checkbox(&mut on, column).changed() {
                changed = true;
                if on {
                    chosen.push(column.clone());
                } else {
                    chosen.retain(|c| c != column);
                }
            }
        }
    });
    if changed {
        // The slicers are created in the table's column order, whatever order they were ticked in.
        let ordered: Vec<&String> = columns.iter().filter(|c| chosen.contains(c)).collect();
        d.values.insert("fields".into(), json!(ordered));
    }
}

/// The selected slicers of the active sheet, the selected object first. Empty when no slicer is
/// selected.
pub(crate) fn selected_ids(app: &SheetApp) -> Vec<u32> {
    let Some(sl) = selected(app) else { return Vec::new() };
    let mut ids = vec![sl.id];
    // A group left over from an earlier selection doesn't hold the selected slicer, so is ignored.
    if app.grid.slicer_group.contains(&sl.id)
        && let Some(sh) = app.session.active().and_then(|d| d.wb.active())
    {
        ids.extend(app.grid.slicer_group.iter().copied().filter(|id| *id != sl.id && sh.slicers.iter().any(|s| s.id == *id)));
    }
    ids
}

/// Ctrl/Cmd+click on a slicer: adds it to the selected ones, or takes it out.
pub(crate) fn toggle_in_group(app: &mut SheetApp, id: u32) {
    let mut ids = selected_ids(app);
    if ids.contains(&id) {
        ids.retain(|x| *x != id);
    } else {
        ids.insert(0, id);
    }
    app.selected_object = ids.first().map(|id| ObjRef::new(ObjKind::Slicer, *id));
    app.grid.slicer_group = ids;
}

/// Width of one button of a slicer, in sheet pixels.
fn button_width(sl: &Slicer) -> f32 {
    let columns = sl.columns.clamp(1, 20) as f32;
    let reserve = if sl.show_header { 0.0 } else { 16.0 + GAP };
    ((sl.anchor.width - 2.0 * PAD - reserve - (columns - 1.0) * GAP) / columns).max(1.0)
}

/// The slicer width that makes its buttons `button` pixels wide.
fn width_for_buttons(sl: &Slicer, button: f32) -> f32 {
    let columns = sl.columns.clamp(1, 20) as f32;
    let reserve = if sl.show_header { 0.0 } else { 16.0 + GAP };
    button * columns + (columns - 1.0) * GAP + 2.0 * PAD + reserve
}

/// The up and down arrows of a spin box: `Some(1.0)` or `Some(-1.0)` when one was clicked.
fn spin_arrows(app: &SheetApp, ui: &mut egui::Ui, label: &str) -> Option<f32> {
    let lang = app.ui.language;
    let tk = theme::Tokens::get(ui.ctx());
    let mut step = None;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (icon, direction, verb) in [(Icon::ChevronUp, 1.0, "Increase"), (Icon::Chevron, -1.0, "Decrease")] {
            let (r, resp) = ui.allocate_exact_size(vec2(16.0, 11.0), egui::Sense::click());
            let fill = if resp.is_pointer_button_down_on() {
                tk.pressed
            } else if resp.hovered() {
                tk.hover
            } else {
                tk.window
            };
            ui.painter().rect_filled(r, 2.0, fill);
            let border = if resp.has_focus() { Stroke::new(1.5, tk.accent) } else { Stroke::new(1.0, tk.separator) };
            ui.painter().rect_stroke(r, 2.0, border, StrokeKind::Inside);
            crate::icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(9.0, 9.0)), icon, tk.text);
            let name = format!("{} {}", lang.tr(verb), lang.tr(label).trim_end_matches(':'));
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
            if resp.on_hover_text(name).clicked() {
                step = Some(direction);
            }
        }
    });
    step
}

/// One labelled number of the tab: typed or dragged, or stepped with its arrows.
struct Spin<'a> {
    /// Accessible name of the arrows, and the label.
    name: &'a str,
    label: &'a str,
    value: f32,
    step: f32,
    range: std::ops::RangeInclusive<f32>,
    decimals: usize,
    suffix: &'a str,
}

/// Draws a spin box; the new value once a drag, typing or an arrow click changes it.
fn spin(app: &SheetApp, ui: &mut egui::Ui, id: u32, s: Spin<'_>) -> Option<f32> {
    let lang = app.ui.language;
    let draft = egui::Id::unique(("gridcraft.slicer_spin", id, s.name));
    let mut v = ui.data(|d| d.get_temp::<f32>(draft)).unwrap_or(s.value);
    let mut out = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        ui.spacing_mut().interact_size.y = 22.0;
        let text = ui
            .allocate_ui_with_layout(vec2(84.0, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(lang.tr(s.label)).small())
            })
            .inner;
        let widget = egui::DragValue::new(&mut v).speed(s.step / 5.0).range(s.range.clone()).fixed_decimals(s.decimals).suffix(s.suffix);
        let r = ui.add_sized(vec2(62.0, 22.0), widget).labelled_by(text.id);
        if r.dragged() || r.has_focus() {
            ui.data_mut(|d| d.insert_temp(draft, v));
        } else if r.drag_stopped() || r.lost_focus() || r.changed() {
            ui.data_mut(|d| d.remove::<f32>(draft));
            out = Some(v);
        }
        if let Some(direction) = spin_arrows(app, ui, s.name) {
            ui.data_mut(|d| d.remove::<f32>(draft));
            out = Some((v + direction * s.step).clamp(*s.range.start(), *s.range.end()));
        }
    });
    out.filter(|v| (v - s.value).abs() > 0.001)
}

/// A length spin box in centimetres over a value in sheet pixels; the new value in pixels.
fn length(app: &SheetApp, ui: &mut egui::Ui, id: u32, name: &str, label: &str, pixels: f32) -> Option<f32> {
    let s = Spin { name, label, value: pixels / PX_PER_CM, step: 0.1, range: 0.1..=60.0, decimals: 2, suffix: " cm" };
    spin(app, ui, id, s).map(|cm| cm * PX_PER_CM)
}

/// The selected slicer of the active sheet.
pub(crate) fn selected(app: &SheetApp) -> Option<Slicer> {
    let o = app.selected_object.filter(|o| o.kind == ObjKind::Slicer)?;
    app.session.active()?.wb.active()?.slicers.iter().find(|s| s.id == o.id).cloned()
}

/// Sets `key` on every selected slicer, as one undo step.
fn set_all(app: &mut SheetApp, ids: &[u32], key: &str, value: Json) {
    app.run_or_alert("slicer.set", json!({"slicer": ids.first(), "ids": ids, key: value}));
}

/// Draws the contextual Slicer tab, in the order of Excel's: caption and settings, styles,
/// arrange, button size, slicer size.
pub(crate) fn ribbon_tab(app: &mut SheetApp, ui: &mut egui::Ui) {
    let Some(sl) = selected(app) else { return };
    let ids = selected_ids(app);
    caption_group(app, ui, &sl);
    ui.separator();
    style_group(app, ui, &sl, &ids);
    ui.separator();
    arrange_group(app, ui, &ids);
    ui.separator();
    ui.vertical(|ui| {
        let columns = Spin { name: "Columns:", label: "Columns:", value: sl.columns as f32, step: 1.0, range: 1.0..=20.0, decimals: 0, suffix: "" };
        if let Some(v) = spin(app, ui, sl.id, columns) {
            set_all(app, &ids, "columns", json!(v.round() as u32));
        }
        if let Some(v) = length(app, ui, sl.id, "Button Height:", "Button Height:", sl.button_height) {
            set_all(app, &ids, "buttonHeight", json!(v));
        }
        if let Some(v) = length(app, ui, sl.id, "Button Width:", "Button Width:", button_width(&sl)) {
            set_all(app, &ids, "width", json!(width_for_buttons(&sl, v)));
        }
    });
    ui.separator();
    ui.vertical(|ui| {
        if let Some(v) = length(app, ui, sl.id, "Slicer Height:", "Slicer Height:", sl.anchor.height) {
            set_all(app, &ids, "height", json!(v));
        }
        if let Some(v) = length(app, ui, sl.id, "Slicer Width:", "Slicer Width:", sl.anchor.width) {
            set_all(app, &ids, "width", json!(v));
        }
    });
}

fn caption_group(app: &mut SheetApp, ui: &mut egui::Ui, sl: &Slicer) {
    let id = sl.id;
    let lang = app.ui.language;
    ui.vertical(|ui| {
        let label = ui.label(egui::RichText::new(lang.tr("Slicer Caption:")).small());
        let field = egui::Id::unique(("gridcraft.slicer_caption", id));
        if let Some(caption) = crate::widgets::committed_text_named(ui, field, &sl.caption, Some(130.0), Some(label.id))
            && caption != sl.caption
        {
            app.run_or_alert("slicer.set", json!({"slicer": id, "caption": caption}));
        }
        if ui.button(lang.tr("Slicer Settings…")).clicked() {
            app.open_dialog("slicerSettings", json!({"slicer": id}));
        }
    });
    // Connecting one slicer to several PivotTables is not supported yet.
    ui.add_enabled_ui(false, |ui| {
        crate::widgets::big_button(ui, Icon::Link, "Report\nConnections", "Report Connections", false);
    });
}

fn style_group(app: &mut SheetApp, ui: &mut egui::Ui, sl: &Slicer, ids: &[u32]) {
    let lang = app.ui.language;
    let tk = theme::Tokens::get(ui.ctx());
    let mut pick = None;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
        let Some(doc) = app.session.active() else { return };
        for shade in ["Light", "Dark"] {
            ui.horizontal(|ui| {
                for n in 1..=6 {
                    let style = format!("SlicerStyle{shade}{n}");
                    let (r, resp) = ui.allocate_exact_size(vec2(34.0, 32.0), egui::Sense::click());
                    let (on, off) = button_colors(&doc.wb, &style, tk.window);
                    let (accent, _) = style_colors(&doc.wb, &style);
                    let p = ui.painter();
                    p.rect_filled(r, 2.0, tk.window);
                    p.line_segment([r.left_top() + vec2(4.0, 6.0), r.right_top() + vec2(-4.0, 6.0)], Stroke::new(2.0, accent));
                    for (i, fill) in [on, on, off].into_iter().enumerate() {
                        let top = r.top() + 10.0 + i as f32 * 7.0;
                        p.rect_filled(Rect::from_min_size(pos2(r.left() + 4.0, top), vec2(r.width() - 8.0, 5.0)), 1.0, fill);
                    }
                    let current = sl.style == style || (sl.style.is_empty() && style == "SlicerStyleLight1");
                    let border = if current { Stroke::new(2.0, tk.accent) } else { Stroke::new(1.0, tk.separator) };
                    p.rect_stroke(r, 2.0, border, StrokeKind::Inside);
                    let title = format!("{} {n}", lang.tr(shade));
                    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, current, &title));
                    if resp.on_hover_text(title).clicked() {
                        pick = Some(style);
                    }
                }
            });
        }
    });
    if let Some(style) = pick {
        set_all(app, ids, "style", json!(style));
    }
}

/// Bring Forward, Send Backward, Selection Pane, Align, Group and Rotate.
fn arrange_group(app: &mut SheetApp, ui: &mut egui::Ui, ids: &[u32]) {
    let Some(&id) = ids.first() else { return };
    let order = |command: &'static str, extreme: &str| (command, json!({"kind": "slicer", "id": id, extreme: true}));
    ui.vertical(|ui| {
        let r = small_button(ui, Icon::ChevronUp, "Bring Forward", "Bring Forward", true);
        egui::Popup::menu(&r).show(|ui| {
            let front = order("arrange.bringForward", "toFront");
            menu_items(
                app,
                ui,
                &[("Bring Forward", "arrange.bringForward", json!({"kind": "slicer", "id": id})), ("Bring to Front", front.0, front.1)],
            );
        });
        let r = small_button(ui, Icon::Chevron, "Send Backward", "Send Backward", true);
        egui::Popup::menu(&r).show(|ui| {
            let back = order("arrange.sendBackward", "toBack");
            menu_items(app, ui, &[("Send Backward", "arrange.sendBackward", json!({"kind": "slicer", "id": id})), ("Send to Back", back.0, back.1)]);
        });
        let open = app.grid.pane.as_deref() == Some("selection");
        if small_button(ui, Icon::Find, "Selection Pane", "Selection Pane", false).clicked() {
            app.grid.pane = (!open).then(|| "selection".to_string());
        }
    });
    ui.vertical(|ui| {
        let r = small_button(ui, Icon::AlignLeft, "Align", "Align", true);
        egui::Popup::menu(&r).show(|ui| align_menu(app, ui, ids));
        // Slicers can't be grouped or turned.
        ui.add_enabled_ui(false, |ui| {
            small_button(ui, Icon::Group, "Group", "Group", true);
            small_button(ui, Icon::Redo, "Rotate", "Rotate", true);
        });
    });
}

fn align_menu(app: &mut SheetApp, ui: &mut egui::Ui, ids: &[u32]) {
    let lang = app.ui.language;
    for (label, how, needs) in [
        ("Align Left", "left", 2),
        ("Align Center", "center", 2),
        ("Align Right", "right", 2),
        ("Align Top", "top", 2),
        ("Align Middle", "middle", 2),
        ("Align Bottom", "bottom", 2),
        ("Distribute Horizontally", "distributeH", 3),
        ("Distribute Vertically", "distributeV", 3),
    ] {
        let enough = ids.len() >= needs;
        let item = egui::Button::new(lang.tr(label)).frame_when_inactive(false).min_size(vec2(220.0, 22.0));
        let r = ui.add_enabled(enough, item).on_disabled_hover_text(lang.tr("Select more slicers with Ctrl+click"));
        if r.clicked() {
            ui.close();
            app.run_or_alert("arrange.align", json!({"kind": "slicer", "ids": ids, "align": how}));
        }
    }
    ui.separator();
    ui.checkbox(&mut app.grid.snap_to_grid, lang.tr("Snap to Grid"));
    ui.checkbox(&mut app.grid.snap_to_shapes, lang.tr("Snap to Shape"));
    let mut lines = app.session.active().and_then(|d| d.wb.active()).is_some_and(|sh| sh.show_gridlines);
    if ui.checkbox(&mut lines, lang.tr("View Gridlines")).changed() {
        app.run_or_alert("view.gridlines", json!({"on": lines}));
    }
}
