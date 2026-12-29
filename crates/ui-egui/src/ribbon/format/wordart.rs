//! WordArt Styles: the "A" theme-style strip, Text Fill, and the text-effect controls Excel
//! disables while the effects are not modelled.
use egui::{Align, Color32, Layout, Ui, vec2};
use gridcraft_engine::model::Chart;
use serde_json::json;

use crate::SheetApp;
use crate::chartview::ChartElement;
use crate::icons::Icon;
use crate::widgets::tr;

use super::super::controls::{act, theme_colors, wide_split_button_h};
use super::gallery::{self, Tile};
use super::{disabled_wide_h, disabled_wide_split, hex_color};

/// Excel's 30 px control rows.
const ROW_H: f32 = 30.0;
/// The gallery control starts 2 px below the body top and the tiles 12 px further down.
const TILE_TOP: f32 = 14.0;
/// Three 70 px tiles plus More fill Excel's 248 px gallery control.
const GALLERY_W: f32 = 248.0;
/// Width of the button column; the widest row (Text Fill) is 60 px.
const COL_W: f32 = 60.0;

/// The workbook theme's accent colour at `index` (4 = Accent 1 … 9 = Accent 6) as `0xRRGGBB`.
fn accent_rgb(colors: &[u32; 12], index: usize) -> u32 {
    colors.get(index).copied().unwrap_or(0)
}

/// The inline WordArt presets: glyph colour, then the name Excel shows for each style. Excel shows
/// the first three in the strip; all four are offered by the More menu. The accent entries come
/// from the workbook's theme, so the preview matches what the pick applies.
fn style_tiles(colors: &[u32; 12]) -> [Tile; 4] {
    let color = |rgb: u32| Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
    [
        (Color32::BLACK, "Fill: Black, Text 1"),
        (color(accent_rgb(colors, 4)), "Fill: Blue, Accent 1"),
        (color(accent_rgb(colors, 5)), "Fill: Red, Accent 2"),
        (color(accent_rgb(colors, 7)), "Fill: Purple, Accent 4"),
    ]
    .map(|(text, tip)| Tile { glyph: "A", text, fill: Color32::WHITE, border: Color32::from_gray(190), tip })
}

/// The text colours behind [`style_tiles`], for applying a pick (same theme entries as the
/// previews).
fn style_colours(colors: &[u32; 12]) -> [[u8; 4]; 4] {
    let accent = |index: usize| {
        let rgb = accent_rgb(colors, index);
        [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255]
    };
    [[0, 0, 0, 255], accent(4), accent(5), accent(7)]
}

pub(super) fn draw(app: &mut SheetApp, ui: &mut Ui, id: u32, chart: &Chart, element: ChartElement) {
    let colors = theme_colors(app);
    let text_ok = crate::chart_tools::text_role(element).is_some();
    let tiles = style_tiles(&colors);
    let body_h = ui.available_height();
    let mut pick = None;
    ui.add_space(10.0);
    let picked = ui
        .allocate_ui_with_layout(vec2(GALLERY_W, body_h), Layout::top_down(Align::Min), |ui| {
            ui.add_space(TILE_TOP);
            gallery::strip(ui, &tiles[..3], 30.0, text_ok, "Text is not modelled for this element yet")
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
        if crate::chart_tools::set_text_color(&mut format, element, style_colours(&colors)[index]) {
            act(app, "chart.set", json!({"chart": id, "format": format}));
        }
    }
    ui.allocate_ui_with_layout(vec2(COL_W, body_h), Layout::top_down(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(2.0);
        ui.allocate_ui_with_layout(vec2(60.0, ROW_H), Layout::left_to_right(Align::Center), |ui| {
            if text_ok {
                let (fill, fill_menu) = wide_split_button_h(ui, Icon::FontColor, "", "Text Fill", 60.0, ROW_H);
                for anchor in [&fill, &fill_menu] {
                    egui::Popup::menu(anchor).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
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
                disabled_wide_split(ui, Icon::FontColor, "", "Text Fill", "Text is not modelled for this element yet", 60.0, ROW_H);
            }
        });
        ui.add_space(2.0);
        ui.allocate_ui_with_layout(vec2(60.0, ROW_H), Layout::left_to_right(Align::Center), |ui| {
            disabled_wide_split(ui, Icon::Borders, "", "Text Outline", "Text outline effects are not modelled yet", 60.0, ROW_H);
        });
        ui.add_space(2.0);
        ui.allocate_ui_with_layout(vec2(50.0, ROW_H), Layout::left_to_right(Align::Center), |ui| {
            disabled_wide_h(ui, Icon::WordArt, "", "Text Effects", "Text effects are not modelled yet", true, vec2(50.0, ROW_H));
        });
        ui.add_space(4.0);
        // The dialog launcher sits in Excel's fourth, 20 px row at the group's right edge.
        ui.allocate_ui_with_layout(vec2(COL_W, 20.0), Layout::right_to_left(Align::Center), |ui| {
            disabled_wide_h(ui, Icon::TextBox, "", "Format Text Effects", "Text effects are not modelled yet", false, vec2(20.0, 20.0));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wordart_accents_come_from_the_workbook_theme() {
        let mut colors = gridcraft_engine::model::Theme::default().colors;
        colors[4] = 0x11_22_33;
        colors[7] = 0x44_55_66;
        let tiles = style_tiles(&colors);
        assert_eq!((tiles[1].text.r(), tiles[1].text.g(), tiles[1].text.b()), (0x11, 0x22, 0x33), "Accent 1 preview uses the theme");
        assert_eq!(style_colours(&colors)[1], [0x11, 0x22, 0x33, 255], "the applied colour matches the preview");
        assert_eq!(style_colours(&colors)[3], [0x44, 0x55, 0x66, 255], "Accent 4 uses theme entry 7");
    }
}
