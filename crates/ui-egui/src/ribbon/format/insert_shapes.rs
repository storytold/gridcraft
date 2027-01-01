//! Insert Shapes: an icon gallery of every preset Excel shows, a Recent section fed by the last
//! picks of this app session, and the Change Shape control Excel disables while a chart is
//! selected.
//!
//! Each tile paints the preset's own [`gridcraft_shapes::geometry`] — the same paths the sheet and
//! PDF output use — filled with a translucent accent and stroked with the accent. The grid carries
//! no text labels; the preset's English label is its accessible name and hover text.
use egui::{Color32, Layout, Rect, Response, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use gridcraft_engine::model::{Chart, ObjKind, ObjRef};
use gridcraft_shapes::{Category, ShapePreset, geometry};
use serde_json::json;

use crate::SheetApp;
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::widgets::tr;

use super::disabled_big;

/// The five previews in the ribbon group, in Excel's order for the first gallery row.
const PREVIEW: [ShapePreset; 5] = [ShapePreset::Rect, ShapePreset::Ellipse, ShapePreset::Triangle, ShapePreset::Line, ShapePreset::RightArrow];

/// The gallery's fixed sections, in Excel's order. `Recent` is drawn separately, from the session's
/// last picks, and has no presets of its own.
const SECTIONS: [(Category, &str); 8] = [
    (Category::Lines, "Lines"),
    (Category::BasicShapes, "Basic Shapes"),
    (Category::BlockArrows, "Block Arrows"),
    (Category::Rectangles, "Rectangles"),
    (Category::EquationShapes, "Equation Shapes"),
    (Category::Flowchart, "Flowchart"),
    (Category::StarsAndBanners, "Stars and Banners"),
    (Category::Callouts, "Callouts"),
];

/// Excel's Insert > Shapes Recent row holds the last twenty shapes; the group's previews and the
/// popup both read this in-memory list, which starts empty in every app session.
const RECENT_MAX: usize = 18;

/// Gallery tiles are 30 px squares, ten to a row, with the preset drawn inside the 3 px inset.
const GALLERY_TILE: f32 = 30.0;
const GALLERY_COLUMNS: usize = 10;
const GALLERY_WIDTH: f32 = GALLERY_TILE * GALLERY_COLUMNS as f32 + 2.0 * (GALLERY_COLUMNS as f32 - 1.0);

const RECENT_KEY: &str = "gridcraft_insert_shapes_recent";

/// Gap in points between the chart's right edge and a shape inserted from its toolbar.
const SHAPE_GAP: f32 = 8.0;

pub(super) fn draw(app: &mut SheetApp, ui: &mut Ui, chart: &Chart) {
    let at = chart.anchor.cell.a1();
    // Place the new shape clear of the chart's right edge in the same anchor cell: an opaque
    // chart paints over shapes, so zero offsets would hide the insertion completely.
    let offset = (chart.anchor.dx + chart.anchor.width + SHAPE_GAP, chart.anchor.dy);
    ui.add_space(10.0);
    let mut clicked = None;
    let more = ui
        .allocate_ui_with_layout(vec2(128.0, 77.0), Layout::top_down(egui::Align::Min), |ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
            let mut more = None;
            for row in 0..2 {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (index, preset) in PREVIEW.iter().enumerate() {
                        if index / 3 != row {
                            continue;
                        }
                        if preset_tile(ui, *preset, 34.0).clicked() {
                            clicked = Some(*preset);
                        }
                    }
                    if row == 1 {
                        more = Some(more_tile(ui));
                    }
                });
            }
            more
        })
        .inner;
    if let Some(preset) = clicked {
        insert(app, ui, preset, &at, offset);
    }
    if let Some(anchor) = more {
        egui::Popup::menu(&anchor).show(|ui| gallery(app, ui, &at, offset));
    }
    ui.allocate_ui_with_layout(vec2(60.0, 77.0), Layout::left_to_right(egui::Align::Min), |ui| {
        disabled_big(ui, Icon::Shapes, "Change\nShape", "Change Shape", "Change Shape is not available for a chart");
    });
}

/// The full gallery: the session's recent picks, then Excel's eight preset sections in order.
fn gallery(app: &mut SheetApp, ui: &mut Ui, at: &str, offset: (f32, f32)) {
    let recent = recent(ui.ctx());
    let mut picked = None;
    ui.set_min_width(GALLERY_WIDTH + 16.0);
    ui.set_max_width(GALLERY_WIDTH + 16.0);
    ScrollArea::vertical().max_height(430.0).auto_shrink([false, true]).show(ui, |ui| {
        if !recent.is_empty() {
            section(ui, "Recent", &recent, &mut picked);
        }
        for (category, label) in SECTIONS {
            let presets: Vec<ShapePreset> =
                ShapePreset::ALL.iter().copied().filter(|preset| preset.excel_visible() && preset.category() == category).collect();
            section(ui, label, &presets, &mut picked);
        }
    });
    if let Some(preset) = picked {
        insert(app, ui, preset, at, offset);
        ui.close();
    }
}

/// One labelled section of the gallery: its heading and the preset tiles, ten per row.
fn section(ui: &mut Ui, label: &str, presets: &[ShapePreset], picked: &mut Option<ShapePreset>) {
    ui.add_space(3.0);
    ui.label(RichText::new(tr(ui, label)).strong().size(12.0));
    ui.add_space(1.0);
    for row in presets.chunks(GALLERY_COLUMNS) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
            for preset in row {
                if preset_tile(ui, *preset, GALLERY_TILE).clicked() {
                    *picked = Some(*preset);
                }
            }
        });
    }
}

/// A square tile that paints `preset`'s geometry; its name is the accessible label and hover text.
fn preset_tile(ui: &mut Ui, preset: ShapePreset, size: f32) -> Response {
    let t = Tokens::get(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 3.0, t.hover);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(rect.shrink(1.0), 3.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
    }
    paint_preset(ui, rect, preset, t.accent);
    let enabled = ui.is_enabled();
    let name = tr(ui, preset.label());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    response.on_hover_text(name)
}

/// Paints the preset's polylines inside `rect`, inset by 3 px, filled at 35% accent with an accent
/// stroke. The geometry contract is the same one the sheet renderer consumes, holes included.
fn paint_preset(ui: &Ui, rect: Rect, preset: ShapePreset, accent: Color32) {
    let width = (rect.width() - 6.0).max(1.0);
    let height = (rect.height() - 6.0).max(1.0);
    let origin = rect.min + vec2(3.0, 3.0);
    let fill = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 89);
    let stroke = Stroke::new(1.0, accent);
    let paths = geometry(preset, width, height);
    for (i, path) in paths.iter().enumerate() {
        let points: Vec<egui::Pos2> = path.points.iter().map(|point| origin + vec2(point[0], point[1])).collect();
        if points.len() < 2 {
            continue;
        }
        if !path.closed {
            ui.painter().add(egui::Shape::line(points, stroke));
            continue;
        }
        let outline = egui::epaint::PathShape { points, closed: true, fill: Color32::TRANSPARENT, stroke: stroke.into() };
        let tint = if path.shade < 1.0 { shaded(fill, path.shade) } else { fill };
        let holes = gridcraft_shapes::holes(&paths, i);
        // A borderless callout's body has fill without a border; its pointer/accent contours keep
        // their stroke, matching the painted shape on the sheet.
        let body_unstroked = (i == 0 && gridcraft_shapes::borderless_callout(preset)) || !path.stroke;
        if path.hole {
            // Already cut out of the contour before it: only its boundary shows.
            ui.painter().add(egui::Shape::Path(outline));
        } else if holes.is_empty() {
            // A closed concave preset must be ear-clipped, not handed to epaint's convex path fill.
            let contours: Vec<&[[f32; 2]]> = vec![path.points.as_slice()];
            crate::chartview::fill_preset(ui.painter(), &contours, |point| origin + vec2(point[0], point[1]), tint);
            if !body_unstroked {
                ui.painter().add(egui::Shape::Path(outline));
            }
        } else {
            let mut contours: Vec<&[[f32; 2]]> = vec![path.points.as_slice()];
            contours.extend(holes.iter().map(|&j| paths[j].points.as_slice()));
            crate::chartview::fill_preset(ui.painter(), &contours, |point| origin + vec2(point[0], point[1]), tint);
            if !body_unstroked {
                ui.painter().add(egui::Shape::Path(outline));
            }
        }
    }
}

fn shaded(color: egui::Color32, shade: f32) -> egui::Color32 {
    let f = |c: u8| (f32::from(c) * shade).round().clamp(0.0, 255.0) as u8;
    egui::Color32::from_rgba_premultiplied(f(color.r()), f(color.g()), f(color.b()), color.a())
}

/// The More arrow under the preview tiles; it opens the full preset gallery.
fn more_tile(ui: &mut Ui) -> Response {
    let t = Tokens::get(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 3.0, t.hover);
    }
    let c = rect.center();
    let stroke = Stroke::new(1.3, t.text_dim);
    ui.painter().line_segment([pos2(c.x - 7.0, c.y - 3.0), pos2(c.x, c.y + 4.0)], stroke);
    ui.painter().line_segment([pos2(c.x, c.y + 4.0), pos2(c.x + 7.0, c.y - 3.0)], stroke);
    let enabled = ui.is_enabled();
    let name = tr(ui, "More Shapes");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    response.on_hover_text(name)
}

/// Runs the insertion and, when it succeeded, moves the preset to the front of the Recent list.
fn insert(app: &mut SheetApp, ui: &Ui, preset: ShapePreset, at: &str, offset: (f32, f32)) {
    let params = json!({"preset": preset.xml_name(), "at": at, "dx": offset.0, "dy": offset.1});
    match app.run("insert.shape", params) {
        Ok(out) => {
            remember_recent(ui.ctx(), preset);
            if let Some(id) = out["shape"].as_u64() {
                app.selected_object = Some(ObjRef::new(ObjKind::Shape, id as u32));
            }
        }
        Err(error) => app.alert(error),
    }
}

/// The last picks of this app session. egui's temp data lives with the context (one app session)
/// and is never saved with the workbook or the UI preferences.
fn recent(ctx: &egui::Context) -> Vec<ShapePreset> {
    ctx.data(|data| data.get_temp::<Vec<ShapePreset>>(egui::Id::unique(RECENT_KEY)).unwrap_or_default())
}

fn remember_recent(ctx: &egui::Context, preset: ShapePreset) {
    ctx.data_mut(|data| {
        let mut list = data.get_temp::<Vec<ShapePreset>>(egui::Id::unique(RECENT_KEY)).unwrap_or_default();
        list.retain(|seen| *seen != preset);
        list.insert(0, preset);
        list.truncate(RECENT_MAX);
        data.insert_temp(egui::Id::unique(RECENT_KEY), list);
    });
}
