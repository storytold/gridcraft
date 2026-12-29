//! Shape Styles: the theme-style strip, Shape Fill, Shape Outline, Shape Effects and Format Object.
use egui::{Align, Color32, Layout, Ui, vec2};
use gridcraft_engine::model::Chart;
use serde_json::json;

use crate::SheetApp;
use crate::chartview::ChartElement;
use crate::icons::Icon;
use crate::widgets::tr;

use super::super::controls::{act, theme_colors, wide_button_h, wide_split_button_h};
use super::gallery::{self, Tile};
use super::{disabled_wide_h, disabled_wide_split, hex_color};

/// The kind `set_line`/`clear_line` must see for `element`: a combo chart's column series draws
/// its outline from `border_width`, which those helpers only manage for a bar-like kind, so a
/// series uses its own kind and the chart elements keep the chart's.
fn outline_kind(chart: &Chart, element: ChartElement) -> gridcraft_engine::model::ChartKind {
    match element {
        ChartElement::Series(i) => chart.series_kind(i),
        _ => chart.kind,
    }
}

/// Excel's 30 px control rows.
const ROW_H: f32 = 30.0;
/// The gallery control starts 2 px below the body top and the tiles 12 px further down.
const TILE_TOP: f32 = 14.0;
/// The style strip plus More fills Excel's 248 px gallery control.
const GALLERY_W: f32 = 248.0;
/// Width of the button column; the widest row (Shape Outline) is 176 px.
const COL_W: f32 = 176.0;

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
    let body_h = ui.available_height();
    let mut pick = None;
    ui.add_space(10.0);
    let picked = ui
        .allocate_ui_with_layout(vec2(GALLERY_W, body_h), Layout::top_down(Align::Min), |ui| {
            ui.add_space(TILE_TOP);
            gallery::strip(ui, &tiles, 18.0, line_ok, "Outline is not modelled for this element yet")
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
    // A combo chart's column series draws its outline from `border_width`, which `set_line` only
    // manages for a bar-like kind: pass the selected series' own kind, not the chart's.
    let line_kind = outline_kind(chart, element);
    if let Some(index) = pick {
        let mut format = chart.format.clone();
        if crate::chart_tools::set_line(&mut format, element, style_colours(&colors)[index], line_kind) {
            act(app, "chart.set", json!({"chart": id, "format": format}));
        }
    }
    ui.allocate_ui_with_layout(vec2(COL_W, body_h), Layout::top_down(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(2.0);
        ui.allocate_ui_with_layout(vec2(164.0, ROW_H), Layout::left_to_right(Align::Center), |ui| {
            if crate::chart_tools::fill_is_modelled(element) {
                let (fill, fill_menu) = wide_split_button_h(ui, Icon::Fill, "Shape Fill", "Shape Fill", 164.0, ROW_H);
                for anchor in [&fill, &fill_menu] {
                    egui::Popup::menu(anchor).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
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
                disabled_wide_split(ui, Icon::Fill, "Shape Fill", "Shape Fill", "Fill is not modelled for this element yet", 164.0, ROW_H);
            }
        });
        ui.add_space(2.0);
        ui.allocate_ui_with_layout(vec2(176.0, ROW_H), Layout::left_to_right(Align::Center), |ui| {
            if line_ok {
                let (outline, outline_menu) = wide_split_button_h(ui, Icon::Borders, "Shape Outline", "Shape Outline", 176.0, ROW_H);
                for anchor in [&outline, &outline_menu] {
                    egui::Popup::menu(anchor).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                        let Some(hex) = crate::widgets::color_palette(ui, &colors, tr(ui, "No Outline")) else { return };
                        let mut format = chart.format.clone();
                        let applied = if hex == "none" {
                            crate::chart_tools::clear_line(&mut format, element, line_kind)
                        } else {
                            hex_color(&hex).is_some_and(|color| crate::chart_tools::set_line(&mut format, element, color, line_kind))
                        };
                        if applied {
                            act(app, "chart.set", json!({"chart": id, "format": format}));
                        }
                        ui.close();
                    });
                }
            } else {
                disabled_wide_split(
                    ui,
                    Icon::Borders,
                    "Shape Outline",
                    "Shape Outline",
                    "Outline is not modelled for this element yet",
                    176.0,
                    ROW_H,
                );
            }
        });
        ui.add_space(2.0);
        ui.allocate_ui_with_layout(vec2(167.0, ROW_H), Layout::left_to_right(Align::Center), |ui| {
            disabled_wide_h(ui, Icon::WordArt, "Shape Effects", "Shape Effects", "Effects are not modelled yet", true, vec2(167.0, ROW_H));
        });
        ui.add_space(4.0);
        // The dialog launcher sits in Excel's fourth, 20 px row at the group's right edge.
        ui.allocate_ui_with_layout(vec2(COL_W, 20.0), Layout::right_to_left(Align::Center), |ui| {
            if wide_button_h(ui, Icon::Settings, "", "Format Object", false, 20.0, 20.0).clicked() {
                app.grid.pane = Some("formatChart".into());
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_engine::model::{ChartKind, ChartSeriesFormat, Series};

    #[test]
    fn a_combo_series_passes_its_own_kind_so_the_outline_width_is_restored() {
        let mut chart = Chart { kind: ChartKind::Combo, ..Default::default() };
        chart.series.push(Series { kind: Some(ChartKind::ColumnClustered), ..Default::default() });
        chart.series.push(Series { kind: Some(ChartKind::Line), ..Default::default() });
        assert_eq!(outline_kind(&chart, ChartElement::Series(0)), ChartKind::ColumnClustered);
        assert_eq!(outline_kind(&chart, ChartElement::Series(1)), ChartKind::Line);
        assert_eq!(outline_kind(&chart, ChartElement::ChartArea), ChartKind::Combo);

        // The combo column series had a hidden outline: choosing a preset restores a visible width.
        let mut format = gridcraft_engine::model::ChartFormat::default();
        format.series.insert(0, ChartSeriesFormat { border_width: Some(0.0), ..Default::default() });
        assert!(crate::chart_tools::set_line(&mut format, ChartElement::Series(0), [1, 2, 3, 255], outline_kind(&chart, ChartElement::Series(0))));
        assert!(format.series[&0].border_width.unwrap() > 0.0, "a combo column series gets a visible outline");
    }
}
