//! Shape Styles: the theme-style strip, Shape Fill, Shape Outline, Shape Effects and Format Object.
use egui::{Color32, Layout, Ui};
use gridcraft_engine::model::Chart;
use serde_json::json;

use crate::SheetApp;
use crate::chartview::ChartElement;
use crate::icons::Icon;
use crate::widgets::{small_button, small_split_button, tr};

use super::super::controls::{act, theme_colors};
use super::gallery::{self, Tile};
use super::{disabled_small, disabled_small_split, hex_color};

/// The modelled half of each theme style: its outline colour. Excel's first row, in order.
fn style_tiles(colors: &[u32; 12]) -> [Tile; 3] {
    let accent = |index: usize| {
        let base = colors[index];
        [(base >> 16) as u8, (base >> 8) as u8, base as u8, 255]
    };
    let black = [0, 0, 0, 255];
    [
        Tile {
            glyph: "ABC",
            text: Color32::BLACK,
            fill: Color32::WHITE,
            border: Color32::from_rgb(black[0], black[1], black[2]),
            tip: "Colored Outline - Black, Dark 1",
        },
        Tile {
            glyph: "ABC",
            text: Color32::BLACK,
            fill: Color32::WHITE,
            border: Color32::from_rgb(accent(4)[0], accent(4)[1], accent(4)[2]),
            tip: "Colored Outline - Blue, Accent 1",
        },
        Tile {
            glyph: "ABC",
            text: Color32::BLACK,
            fill: Color32::WHITE,
            border: Color32::from_rgb(accent(5)[0], accent(5)[1], accent(5)[2]),
            tip: "Colored Outline - Red, Accent 2",
        },
    ]
}

/// The preset outline colours behind [`style_tiles`], for applying a pick.
fn style_colours(colors: &[u32; 12]) -> [[u8; 4]; 3] {
    let accent = |index: usize| {
        let base = colors[index];
        [(base >> 16) as u8, (base >> 8) as u8, base as u8, 255]
    };
    [[0, 0, 0, 255], accent(4), accent(5)]
}

pub(super) fn draw(app: &mut SheetApp, ui: &mut Ui, id: u32, chart: &Chart, element: ChartElement) {
    let colors = theme_colors(app);
    let tiles = style_tiles(&colors);
    let line_ok = crate::chart_tools::line_is_modelled(element);
    let mut pick = None;
    ui.add_space(10.0);
    let picked = ui
        .allocate_ui_with_layout(egui::vec2(248.0, 77.0), Layout::left_to_right(egui::Align::Min), |ui| {
            gallery::strip(ui, &tiles, 72.0, 16.0, line_ok, "Outline is not modelled for this element yet")
        })
        .inner;
    if line_ok {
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
        if crate::chart_tools::set_line(&mut format, element, style_colours(&colors)[index]) {
            act(app, "chart.set", json!({"chart": id, "format": format}));
        }
    }
    ui.vertical(|ui| {
        if crate::chart_tools::fill_is_modelled(element) {
            let (fill, fill_menu) = small_split_button(ui, Icon::Fill, "Shape Fill", "Shape Fill");
            for anchor in [&fill, &fill_menu] {
                egui::Popup::menu(anchor).show(|ui| {
                    let Some(hex) = crate::widgets::color_palette(ui, &colors, tr(ui, "No Fill")) else { return };
                    let color = if hex == "none" { Some([0, 0, 0, 0]) } else { hex_color(&hex) };
                    if let Some(color) = color {
                        let mut format = chart.format.clone();
                        crate::chart_tools::set_fill(&mut format, element, color);
                        act(app, "chart.set", json!({"chart": id, "format": format}));
                    }
                    ui.close();
                });
            }
        } else {
            disabled_small_split(ui, Icon::Fill, "Shape Fill", "Shape Fill", "Fill is not modelled for this element yet");
        }
        if line_ok {
            let (outline, outline_menu) = small_split_button(ui, Icon::Borders, "Shape Outline", "Shape Outline");
            for anchor in [&outline, &outline_menu] {
                egui::Popup::menu(anchor).show(|ui| {
                    let Some(hex) = crate::widgets::color_palette(ui, &colors, tr(ui, "No Outline")) else { return };
                    let mut format = chart.format.clone();
                    let applied = if hex == "none" {
                        crate::chart_tools::clear_line(&mut format, element)
                    } else {
                        hex_color(&hex).is_some_and(|color| crate::chart_tools::set_line(&mut format, element, color))
                    };
                    if applied {
                        act(app, "chart.set", json!({"chart": id, "format": format}));
                    }
                    ui.close();
                });
            }
        } else {
            disabled_small_split(ui, Icon::Borders, "Shape Outline", "Shape Outline", "Outline is not modelled for this element yet");
        }
        disabled_small(ui, Icon::WordArt, "Shape Effects", "Shape Effects", "Effects are not modelled yet", true);
    });
    // The dialog launcher sits in Excel's fourth, 20 px row at the group's right edge.
    let launcher = (ui.available_width() - 24.0).max(0.0);
    ui.add_space(launcher);
    ui.allocate_ui_with_layout(egui::vec2(24.0, 77.0), Layout::bottom_up(egui::Align::Center), |ui| {
        if small_button(ui, Icon::Settings, "", "Format Object", false).clicked() {
            app.grid.pane = Some("formatChart".into());
        }
    });
}
