//! Insert Shapes: a five-tile shape gallery, a More menu with the remaining shapes, and the
//! Change Shape control Excel disables while a chart is selected.
use egui::{Layout, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use gridcraft_engine::model::Chart;
use serde_json::json;

use crate::SheetApp;
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::widgets::tr;

use super::super::controls::act;
use super::disabled_big;

/// Shapes shown as tiles; the More menu adds the rest.
const TILES: [(&str, &str, Glyph); 5] = [
    ("Rectangle", "rectangle", Glyph::Rect),
    ("Ellipse", "ellipse", Glyph::Ellipse),
    ("Triangle", "triangle", Glyph::Triangle),
    ("Line", "line", Glyph::Line),
    ("Arrow", "arrow", Glyph::Arrow),
];

/// The seven shapes the old gallery listed, in its order.
const MENU: [(&str, &str); 7] = [
    ("Rectangle", "rectangle"),
    ("Rounded Rectangle", "roundedRectangle"),
    ("Ellipse", "ellipse"),
    ("Triangle", "triangle"),
    ("Line", "line"),
    ("Arrow", "arrow"),
    ("Text Box", "textBox"),
];

#[derive(Clone, Copy)]
enum Glyph {
    Rect,
    Ellipse,
    Triangle,
    Line,
    Arrow,
}

pub(super) fn draw(app: &mut SheetApp, ui: &mut Ui, chart: &Chart) {
    let at = chart.anchor.cell.a1();
    ui.add_space(10.0);
    ui.allocate_ui_with_layout(egui::vec2(128.0, 77.0), Layout::top_down(egui::Align::Min), |ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
        let mut clicked = None;
        let mut more = None;
        for row in 0..2 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (index, (label, kind, glyph)) in TILES.iter().enumerate() {
                    if index / 3 != row {
                        continue;
                    }
                    if shape_tile(ui, *glyph, label).clicked() {
                        clicked = Some(*kind);
                    }
                }
                if row == 1 {
                    more = Some(more_tile(ui));
                }
            });
        }
        if let Some(kind) = clicked {
            act(app, "insert.shape", json!({"kind": kind, "at": &at}));
        }
        if let Some(anchor) = &more {
            egui::Popup::menu(anchor).show(|ui| {
                for (label, kind) in MENU {
                    if ui.button(tr(ui, label)).clicked() {
                        act(app, "insert.shape", json!({"kind": kind, "at": &at}));
                        ui.close();
                    }
                }
            });
        }
    });
    ui.allocate_ui_with_layout(egui::vec2(60.0, 77.0), Layout::left_to_right(egui::Align::Min), |ui| {
        disabled_big(ui, Icon::Shapes, "Change\nShape", "Change Shape", "Change Shape is not available for a chart");
    });
}

/// A 34 px shape tile with its name as the accessible label and hover text.
fn shape_tile(ui: &mut Ui, glyph: Glyph, label: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 3.0, t.hover);
    }
    let c = rect.center();
    let stroke = Stroke::new(1.3, t.text);
    match glyph {
        Glyph::Rect => {
            ui.painter().rect_stroke(Rect::from_center_size(c, vec2(20.0, 15.0)), 0.0, stroke, StrokeKind::Inside);
        }
        Glyph::Ellipse => {
            ui.painter().circle_stroke(c, 9.0, stroke);
        }
        Glyph::Triangle => {
            let points = vec![pos2(c.x, c.y - 10.0), pos2(c.x - 10.0, c.y + 8.0), pos2(c.x + 10.0, c.y + 8.0)];
            ui.painter().add(egui::Shape::closed_line(points, stroke));
        }
        Glyph::Line => {
            ui.painter().line_segment([pos2(c.x - 10.0, c.y + 8.0), pos2(c.x + 10.0, c.y - 8.0)], stroke);
        }
        Glyph::Arrow => {
            ui.painter().line_segment([pos2(c.x - 10.0, c.y + 8.0), pos2(c.x + 9.0, c.y - 7.0)], stroke);
            ui.painter().line_segment([pos2(c.x + 9.0, c.y - 7.0), pos2(c.x + 2.0, c.y - 7.0)], stroke);
            ui.painter().line_segment([pos2(c.x + 9.0, c.y - 7.0), pos2(c.x + 9.0, c.y)], stroke);
        }
    }
    let enabled = ui.is_enabled();
    let name = tr(ui, label);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    response.on_hover_text(name)
}

/// The More arrow under the shape tiles; it opens the same gallery the old single button did.
fn more_tile(ui: &mut Ui) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 3.0, t.hover);
    }
    let c = rect.center();
    let stroke = Stroke::new(1.3, t.text_dim);
    ui.painter().line_segment([pos2(c.x - 7.0, c.y - 3.0), pos2(c.x, c.y + 4.0)], stroke);
    ui.painter().line_segment([pos2(c.x, c.y + 4.0), pos2(c.x + 7.0, c.y - 3.0)], stroke);
    response.on_hover_text(tr(ui, "More Shapes"))
}
