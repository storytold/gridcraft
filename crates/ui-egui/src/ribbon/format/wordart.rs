//! WordArt Styles: the "A" theme-style strip, Text Fill, and the text-effect controls Excel
//! disables while the effects are not modelled.
use egui::{Color32, Layout, Ui};
use gridcraft_engine::model::Chart;
use serde_json::json;

use crate::SheetApp;
use crate::chartview::ChartElement;
use crate::icons::Icon;
use crate::widgets::{small_split_button, tr};

use super::super::controls::{act, theme_colors};
use super::gallery::{self, Tile};
use super::{disabled_small, disabled_small_split, hex_color};

/// The four inline WordArt presets: glyph colour, then the name Excel shows for each style.
fn style_tiles() -> [Tile; 4] {
    [
        (Color32::BLACK, "Fill: Black, Text 1; Shadow"),
        (Color32::from_rgb(0x44, 0x72, 0xC4), "Fill: Blue, Accent 1; Shadow"),
        (Color32::from_rgb(0xC0, 0x00, 0x00), "Fill: Red, Accent 2; Outline: Red, Accent 2"),
        (Color32::from_rgb(0x70, 0x30, 0xA0), "Fill: Purple, Accent 4; Soft Bevel"),
    ]
    .map(|(text, tip)| Tile { glyph: "A", text, fill: Color32::WHITE, border: Color32::from_gray(190), tip })
}

/// The text colours behind [`style_tiles`], for applying a pick.
fn style_colours() -> [[u8; 4]; 4] {
    [[0, 0, 0, 255], [0x44, 0x72, 0xC4, 255], [0xC0, 0x00, 0x00, 255], [0x70, 0x30, 0xA0, 255]]
}

pub(super) fn draw(app: &mut SheetApp, ui: &mut Ui, id: u32, chart: &Chart, element: ChartElement) {
    let colors = theme_colors(app);
    let text_ok = crate::chart_tools::text_role(element).is_some();
    let tiles = style_tiles();
    let mut pick = None;
    ui.add_space(10.0);
    let picked = ui
        .allocate_ui_with_layout(egui::vec2(240.0, 77.0), Layout::left_to_right(egui::Align::Min), |ui| {
            gallery::strip(ui, &tiles, 50.0, 26.0, text_ok, "Text is not modelled for this element yet")
        })
        .inner;
    if text_ok {
        pick = picked.tile;
        if let Some(more) = &picked.more {
            egui::Popup::menu(more).show(|ui| {
                for (index, tile) in tiles.iter().enumerate() {
                    if ui.button(tr(ui, tile.tip)).clicked() {
                        pick = Some(index);
                        ui.close();
                    }
                }
            });
        }
    }
    if let Some(index) = pick {
        let mut format = chart.format.clone();
        if crate::chart_tools::set_text_color(&mut format, element, style_colours()[index]) {
            act(app, "chart.set", json!({"chart": id, "format": format}));
        }
    }
    ui.add_space(6.0);
    ui.vertical(|ui| {
        if text_ok {
            let (fill, fill_menu) = small_split_button(ui, Icon::FontColor, "", "Text Fill");
            for anchor in [&fill, &fill_menu] {
                egui::Popup::menu(anchor).show(|ui| {
                    let Some(hex) = crate::widgets::color_palette(ui, &colors, tr(ui, "No Fill")) else { return };
                    let color = if hex == "none" { Some([0, 0, 0, 0]) } else { hex_color(&hex) };
                    if let Some(color) = color {
                        let mut format = chart.format.clone();
                        if crate::chart_tools::set_text_color(&mut format, element, color) {
                            act(app, "chart.set", json!({"chart": id, "format": format}));
                        }
                    }
                    ui.close();
                });
            }
        } else {
            disabled_small_split(ui, Icon::FontColor, "", "Text Fill", "Text is not modelled for this element yet");
        }
        disabled_small_split(ui, Icon::Borders, "", "Text Outline", "Text outline effects are not modelled yet");
        disabled_small(ui, Icon::WordArt, "", "Text Effects", "Text effects are not modelled yet", true);
    });
    let launcher = (ui.available_width() - 24.0).max(0.0);
    ui.add_space(launcher);
    ui.allocate_ui_with_layout(egui::vec2(24.0, 77.0), Layout::bottom_up(egui::Align::Center), |ui| {
        disabled_small(ui, Icon::TextBox, "", "Format Text Effects", "Text effects are not modelled yet", false);
    });
}
