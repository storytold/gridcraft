//! The Format contextual tab for a selected chart: Current Selection, Insert Shapes, Shape Styles,
//! WordArt Styles, Accessibility, Arrange and Size. Each group is laid out in Excel's compact
//! ribbon rows; the group itself supplies the bottom label and separator.
mod accessibility;
mod arrange;
mod current_selection;
mod gallery;
mod insert_shapes;
mod shape_styles;
mod size;
mod wordart;

use egui::Ui;

use crate::SheetApp;
use crate::chartview::ChartElement;
use crate::icons::Icon;
use crate::widgets::big_button;

use super::controls::{group, wide_button_h, wide_split_button_h};

/// Excel's measured group widths at 1920 px, including the separator to the next group.
const GROUP_WIDTHS: [f32; 7] = [328.0, 210.0, 446.0, 330.0, 95.0, 295.0, 140.0];

pub(super) fn format_tab(app: &mut SheetApp, ui: &mut Ui) {
    let Some(id) = app.selected_chart() else { return };
    let Some(chart) = app.selected_chart_snapshot() else { return };
    // The groups own their separators, so no gap is added between them.
    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
    let mut element = ChartElement::ChartArea;
    group(ui, "Current Selection", GROUP_WIDTHS[0], |ui| element = current_selection::draw(app, ui, id, &chart));
    group(ui, "Insert Shapes", GROUP_WIDTHS[1], |ui| insert_shapes::draw(app, ui, &chart));
    group(ui, "Shape Styles", GROUP_WIDTHS[2], |ui| shape_styles::draw(app, ui, id, &chart, element));
    group(ui, "Text Effects", GROUP_WIDTHS[3], |ui| wordart::draw(app, ui, id, &chart, element));
    group(ui, "Accessibility", GROUP_WIDTHS[4], |ui| accessibility::draw(app, ui));
    group(ui, "Arrange", GROUP_WIDTHS[5], |ui| arrange::draw(app, ui, id));
    group(ui, "Size", GROUP_WIDTHS[6], |ui| size::draw(app, ui, id, &chart));
}

/// Disabled-button reason shown on hover, in the frame's interface language.
fn reason_text(ui: &Ui, reason: &str) -> String {
    crate::i18n::current(ui.ctx()).tr(reason).to_string()
}

/// A large button that is visibly disabled, with the reason on hover instead of a silent no-op.
fn disabled_big(ui: &mut Ui, icon: Icon, label: &str, tip: &str, reason: &str) {
    let response = ui.add_enabled_ui(false, |ui| big_button(ui, icon, label, tip, false)).inner;
    let _ = response.on_disabled_hover_text(reason_text(ui, reason));
}

/// A compact (23 px) disabled button stretched to Excel's measured width, with the reason on hover.
fn disabled_wide(ui: &mut Ui, icon: Icon, label: &str, tip: &str, reason: &str, dropdown: bool, width: f32) {
    disabled_wide_h(ui, icon, label, tip, reason, dropdown, egui::vec2(width, 23.0));
}

/// A disabled button stretched to Excel's measured `size`, with the reason on hover.
fn disabled_wide_h(ui: &mut Ui, icon: Icon, label: &str, tip: &str, reason: &str, dropdown: bool, size: egui::Vec2) {
    let response = ui.add_enabled_ui(false, |ui| wide_button_h(ui, icon, label, tip, dropdown, size.x, size.y)).inner;
    let _ = response.on_disabled_hover_text(reason_text(ui, reason));
}

/// A disabled split button stretched to Excel's measured width and `height`, with the reason on
/// both halves.
fn disabled_wide_split(ui: &mut Ui, icon: Icon, label: &str, tip: &str, reason: &str, width: f32, height: f32) {
    let (main, arrow) = ui.add_enabled_ui(false, |ui| wide_split_button_h(ui, icon, label, tip, width, height)).inner;
    let text = reason_text(ui, reason);
    let _ = main.on_disabled_hover_text(text.clone());
    let _ = arrow.on_disabled_hover_text(text);
}

/// An explicit palette colour; `None` for an unparseable value.
fn hex_color(hex: &str) -> Option<[u8; 4]> {
    gridcraft_engine::model::Color::from_hex(hex)
        .and_then(|color| color.resolve(&Default::default()))
        .map(|color| [color[0], color[1], color[2], 255])
}
