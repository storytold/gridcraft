//! Inline theme-style gallery shared by the Shape Styles and WordArt Styles groups: a row of
//! preview tiles with a More arrow. The tile's modelled half of a preset (outline or text colour)
//! is applied by the group; the tile itself only reports which one was chosen.
use egui::{Color32, Rect, Sense, Stroke, StrokeKind, Ui, vec2};

use crate::icons::{self, Icon};
use crate::theme::Tokens;
use crate::widgets::tr;

/// One preview tile: its glyph, glyph colour and the tile's fill and border.
pub(super) struct Tile {
    pub glyph: &'static str,
    pub text: Color32,
    pub fill: Color32,
    pub border: Color32,
    /// Preset name, shown on hover and offered by the More menu.
    pub tip: &'static str,
}

/// What the strip reported this frame: a tile index and whether More was clicked.
pub(super) struct Picked {
    pub tile: Option<usize>,
    pub more: Option<egui::Response>,
}

/// Excel's 70 px gallery tile. Three tiles plus [`MORE_W`] fill the 248 px gallery control.
const TILE: f32 = 70.0;
/// Width of the More arrow beside the tiles; the gallery control is 248 px wide.
pub(super) const MORE_W: f32 = 38.0;

/// Draws `tiles` followed by the More arrow. When `enabled` is false the whole strip is disabled
/// and hovers explain `reason`.
pub(super) fn strip(ui: &mut Ui, tiles: &[Tile], glyph_size: f32, enabled: bool, reason: &str) -> Picked {
    let t = Tokens::get(ui.ctx());
    let mut picked = Picked { tile: None, more: None };
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            for (index, tile) in tiles.iter().enumerate() {
                let (rect, response) = ui.allocate_exact_size(vec2(TILE, TILE), Sense::click());
                if response.hovered() && enabled {
                    ui.painter().rect_filled(rect, 4.0, t.hover);
                }
                if response.has_focus() {
                    // Show keyboard focus without a pointer: the active tile must be identifiable.
                    ui.painter().rect_stroke(rect.shrink(1.0), 4.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
                }
                let face = rect.shrink(2.0);
                ui.painter().rect_filled(face, 3.0, tile.fill);
                ui.painter().rect_stroke(face, 3.0, Stroke::new(1.0, tile.border), StrokeKind::Inside);
                let font = crate::theme::ui_font(glyph_size);
                let galley = ui.painter().layout_no_wrap(tile.glyph.to_string(), font, tile.text);
                ui.painter().galley(face.center() - galley.size() / 2.0, galley, tile.text);
                let name = tr(ui, tile.tip);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
                let response = response.on_hover_text(name);
                if enabled && response.clicked() {
                    picked.tile = Some(index);
                }
                let _ = response.on_disabled_hover_text(reason);
            }
            let (rect, response) = ui.allocate_exact_size(vec2(MORE_W, TILE), Sense::click());
            if response.hovered() && enabled {
                ui.painter().rect_filled(rect, 4.0, t.hover);
            }
            if response.has_focus() {
                ui.painter().rect_stroke(rect.shrink(1.0), 4.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
            }
            icons::paint(ui.painter(), Rect::from_center_size(rect.center(), vec2(10.0, 10.0)), Icon::Chevron, t.text_dim);
            let name = tr(ui, "More");
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
            let response = response.on_hover_text(name);
            picked.more = Some(response.on_disabled_hover_text(reason));
        });
    });
    picked
}
