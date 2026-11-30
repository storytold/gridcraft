//! The Format contextual tab for a selected chart: Current Selection, Insert Shapes, Shape Styles,
//! WordArt Styles, Accessibility, Arrange and Size.
use egui::{ComboBox, Ui};
use gridcraft_engine::model::Chart;
use serde_json::json;

use crate::SheetApp;
use crate::chartview::{ChartElement, select_element, selected_element};
use crate::icons::Icon;
use crate::widgets::{big_button, big_split_button, color_palette, small_toggle_button, tr};

use super::controls::{act, sep, theme_colors};

pub(super) fn format_tab(app: &mut SheetApp, ui: &mut Ui) {
    let Some(id) = app.selected_chart() else { return };
    let Some(chart) = app.selected_chart_snapshot() else { return };
    let element = current_selection(app, ui, id, &chart);
    sep(ui);
    insert_shapes(app, ui, &chart);
    sep(ui);
    shape_styles(app, ui, id, &chart, element);
    sep(ui);
    wordart_styles(app, ui, id, &chart, element);
    sep(ui);
    accessibility(app, ui);
    sep(ui);
    arrange(app, ui, id);
    sep(ui);
    size(app, ui, id, &chart);
}

/// The element combo plus Format Selection and Reset to Match Style; returns the chosen element.
fn current_selection(app: &mut SheetApp, ui: &mut Ui, id: u32, chart: &Chart) -> ChartElement {
    let names = crate::chart_tools::series_names(app, chart);
    let lang = app.ui.language;
    let choices = crate::chart_tools::element_choices(chart, &names, |label| lang.tr(label).to_owned());
    let mut element = selected_element(ui.ctx(), id);
    let shown = choices.iter().find(|(choice, _)| *choice == element).map(|(_, label)| label.clone()).unwrap_or_else(|| lang.tr(element.label()).to_owned());
    ComboBox::new(("ribbon_chart_element", id), tr(ui, "Current Selection")).selected_text(shown).show_ui(ui, |ui| {
        for (choice, label) in &choices {
            ui.selectable_value(&mut element, *choice, label.clone());
        }
    });
    select_element(ui.ctx(), id, element);
    if big_button(ui, Icon::Format, "Format\nSelection", "Format Selection", false).clicked() {
        app.grid.pane = Some("formatChart".into());
    }
    if big_button(ui, Icon::Eraser, "Reset to\nMatch Style", "Reset to Match Style", false).clicked() {
        let mut format = chart.format.clone();
        crate::chart_tools::reset_element_format(&mut format, element);
        act(app, "chart.set", json!({"chart": id, "format": format}));
    }
    element
}

/// A shape gallery; a chosen shape is inserted on the sheet at the chart's anchor cell.
fn insert_shapes(app: &mut SheetApp, ui: &mut Ui, chart: &Chart) {
    let at = chart.anchor.cell.a1();
    let gallery = big_button(ui, Icon::Shapes, "Insert\nShapes", "Insert Shapes", true);
    egui::Popup::menu(&gallery).show(|ui| {
        for (label, kind) in [
            ("Rectangle", "rectangle"),
            ("Rounded Rectangle", "roundedRectangle"),
            ("Ellipse", "ellipse"),
            ("Triangle", "triangle"),
            ("Line", "line"),
            ("Arrow", "arrow"),
            ("Text Box", "textBox"),
        ] {
            if ui.button(tr(ui, label)).clicked() {
                act(app, "insert.shape", json!({"kind": kind, "at": &at}));
                ui.close();
            }
        }
    });
}

/// Shape Fill, Shape Outline, Shape Effects and Format Object.
fn shape_styles(app: &mut SheetApp, ui: &mut Ui, id: u32, chart: &Chart, element: ChartElement) {
    let colors = theme_colors(app);
    if crate::chart_tools::fill_is_modelled(element) {
        let (fill, fill_menu) = big_split_button(ui, Icon::Fill, "Shape\nFill", "Shape Fill");
        for anchor in [&fill, &fill_menu] {
            egui::Popup::menu(anchor).show(|ui| {
                let Some(hex) = color_palette(ui, &colors, tr(ui, "No Fill")) else { return };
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
        disabled_big(ui, Icon::Fill, "Shape\nFill", "Shape Fill", "Fill is not modelled for this element yet");
    }
    if crate::chart_tools::line_is_modelled(element) {
        let (outline, outline_menu) = big_split_button(ui, Icon::Borders, "Shape\nOutline", "Shape Outline");
        for anchor in [&outline, &outline_menu] {
            egui::Popup::menu(anchor).show(|ui| {
                let Some(hex) = color_palette(ui, &colors, tr(ui, "No Outline")) else { return };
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
        disabled_big(ui, Icon::Borders, "Shape\nOutline", "Shape Outline", "Outline is not modelled for this element yet");
    }
    disabled_big(ui, Icon::WordArt, "Shape\nEffects", "Shape Effects", "Effects are not modelled yet");
    if big_button(ui, Icon::Settings, "Format\nObject", "Format Object", false).clicked() {
        app.grid.pane = Some("formatChart".into());
    }
}

/// Text Fill, Text Outline, Text Effects and Format Text.
fn wordart_styles(app: &mut SheetApp, ui: &mut Ui, id: u32, chart: &Chart, element: ChartElement) {
    let colors = theme_colors(app);
    if crate::chart_tools::text_role(element).is_some() {
        let (fill, fill_menu) = big_split_button(ui, Icon::FontColor, "Text\nFill", "Text Fill");
        for anchor in [&fill, &fill_menu] {
            egui::Popup::menu(anchor).show(|ui| {
                let Some(hex) = color_palette(ui, &colors, tr(ui, "No Fill")) else { return };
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
        disabled_big(ui, Icon::FontColor, "Text\nFill", "Text Fill", "Text is not modelled for this element yet");
    }
    disabled_big(ui, Icon::Borders, "Text\nOutline", "Text Outline", "Effects are not modelled yet");
    disabled_big(ui, Icon::WordArt, "Text\nEffects", "Text Effects", "Effects are not modelled yet");
    if big_button(ui, Icon::TextBox, "Format\nText", "Format Text", false).clicked() {
        app.grid.pane = Some("formatChart".into());
    }
}

/// Alt Text toggles the pane; the pane slice supplies its content.
fn accessibility(app: &mut SheetApp, ui: &mut Ui) {
    let on = app.grid.pane.as_deref() == Some("altText");
    if small_toggle_button(ui, Icon::Note, "Alt Text", "Alt Text", on).clicked() {
        app.grid.pane = if on { None } else { Some("altText".into()) };
    }
}

/// Bring Forward, Send Backward, Selection Pane, Align, and the controls Excel disables for a chart.
fn arrange(app: &mut SheetApp, ui: &mut Ui, id: u32) {
    if big_button(ui, Icon::SortAsc, "Bring\nForward", "Bring Forward", false).clicked() {
        act(app, "arrange.bringForward", json!({"kind": "chart", "id": id}));
    }
    if big_button(ui, Icon::SortDesc, "Send\nBackward", "Send Backward", false).clicked() {
        act(app, "arrange.sendBackward", json!({"kind": "chart", "id": id}));
    }
    if big_button(ui, Icon::SheetList, "Selection\nPane", "Selection Pane", false).clicked() {
        act(app, "ui.selectionPane", json!({}));
    }
    let align = big_button(ui, Icon::AlignLeft, "Align", "Align", true);
    egui::Popup::menu(&align).show(|ui| {
        for (label, value) in [
            ("Align Left", "left"),
            ("Align Center", "center"),
            ("Align Right", "right"),
            ("Align Top", "top"),
            ("Align Middle", "middle"),
            ("Align Bottom", "bottom"),
        ] {
            if ui.button(tr(ui, label)).clicked() {
                act(app, "arrange.align", json!({"kind": "chart", "ids": [id], "align": value}));
                ui.close();
            }
        }
    });
    disabled_big(ui, Icon::Group, "Group", "Group", "Group is not available for a chart");
    disabled_big(ui, Icon::Orientation, "Rotate", "Rotate", "Rotate is not available for a chart");
}

/// The chart object's height and width, plus the Size and Properties pane.
fn size(app: &mut SheetApp, ui: &mut Ui, id: u32, chart: &Chart) {
    let draft = ui.scope_id().with(("ribbon_chart_size", id));
    let current = (chart.anchor.width, chart.anchor.height);
    let (mut width, mut height) = ui.data_mut(|d| d.get_temp::<(f32, f32)>(draft)).unwrap_or(current);
    let range = |value: f32| 40.0..=value.max(4000.0);
    let height_response = ui
        .vertical(|ui| {
            ui.label(egui::RichText::new(tr(ui, "Height")).small());
            ui.add(egui::DragValue::new(&mut height).speed(1.0).range(range(current.1)))
        })
        .inner;
    let width_response = ui
        .vertical(|ui| {
            ui.label(egui::RichText::new(tr(ui, "Width")).small());
            ui.add(egui::DragValue::new(&mut width).speed(1.0).range(range(current.0)))
        })
        .inner;
    let commit = height_response.drag_stopped() || height_response.lost_focus() || width_response.drag_stopped() || width_response.lost_focus();
    if commit {
        ui.data_mut(|d| d.remove::<(f32, f32)>(draft));
        act(app, "chart.set", json!({"chart": id, "width": width, "height": height}));
    } else if height_response.dragged() || height_response.has_focus() || width_response.dragged() || width_response.has_focus() {
        ui.data_mut(|d| d.insert_temp(draft, (width, height)));
    } else {
        ui.data_mut(|d| d.remove::<(f32, f32)>(draft));
    }
    if big_button(ui, Icon::Format, "Size and\nProperties", "Size and Properties", false).clicked() {
        app.grid.pane = Some("formatChart".into());
    }
}

/// A large button that is visibly disabled, with the reason on hover instead of a silent no-op.
fn disabled_big(ui: &mut Ui, icon: Icon, label: &str, tip: &str, reason: &str) {
    let response = ui.add_enabled_ui(false, |ui| big_button(ui, icon, label, tip, false)).inner;
    let _ = response.on_disabled_hover_text(reason);
}

/// An explicit palette colour; `None` for an unparseable value.
fn hex_color(hex: &str) -> Option<[u8; 4]> {
    gridcraft_engine::model::Color::from_hex(hex)
        .and_then(|color| color.resolve(&Default::default()))
        .map(|color| [color[0], color[1], color[2], 255])
}
