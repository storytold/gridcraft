//! Size: the chart object's Height and Width fields plus the Size and Properties launcher.
use egui::{Align, Layout, RichText, Ui};
use gridcraft_engine::model::Chart;
use serde_json::json;

use crate::SheetApp;
use crate::icons::Icon;
use crate::theme::{self, Tokens};
use crate::widgets::{small_button, tr};

use super::super::controls::act;

pub(super) fn draw(app: &mut SheetApp, ui: &mut Ui, id: u32, chart: &Chart) {
    let t = Tokens::get(ui.ctx());
    let draft = ui.scope_id().with(("ribbon_chart_size", id));
    let current = (chart.anchor.width, chart.anchor.height);
    let (mut width, mut height) = ui.data_mut(|d| d.get_temp::<(f32, f32)>(draft)).unwrap_or(current);
    let range = |value: f32| 40.0..=value.max(4000.0);
    let field = |ui: &mut Ui, label: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.allocate_ui_with_layout(egui::vec2(34.0, 23.0), Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(tr(ui, label)).font(theme::ui_font(10.5)).color(t.text_dim));
            });
            ui.add_sized([64.0, 23.0], egui::DragValue::new(value).speed(1.0).range(range))
        })
        .inner
    };
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let height_response = field(ui, "Height", &mut height, range(current.1));
        let width_response = field(ui, "Width", &mut width, range(current.0));
        let commit = height_response.drag_stopped() || height_response.lost_focus() || width_response.drag_stopped() || width_response.lost_focus();
        if commit {
            ui.data_mut(|d| d.remove::<(f32, f32)>(draft));
            act(app, "chart.set", json!({"chart": id, "width": width, "height": height}));
        } else if height_response.dragged() || height_response.has_focus() || width_response.dragged() || width_response.has_focus() {
            ui.data_mut(|d| d.insert_temp(draft, (width, height)));
        } else {
            ui.data_mut(|d| d.remove::<(f32, f32)>(draft));
        }
    });
    let launcher = (ui.available_width() - 24.0).max(0.0);
    ui.add_space(launcher);
    ui.allocate_ui_with_layout(egui::vec2(24.0, 77.0), Layout::bottom_up(egui::Align::Center), |ui| {
        if small_button(ui, Icon::Format, "", "Size and Properties", false).clicked() {
            app.grid.pane = Some("formatChart".into());
        }
    });
}
