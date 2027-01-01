//! Current Selection: the chart element combo, Format Selection and Reset to Match Style.
use egui::{ComboBox, Ui};
use gridcraft_engine::model::Chart;
use serde_json::json;

use crate::SheetApp;
use crate::chartview::{ChartElement, select_element, selected_element};
use crate::icons::Icon;
use crate::widgets::{small_button, tr};

use super::super::controls::act;

/// Draws the group and returns the element the rest of the tab formats.
pub(super) fn draw(app: &mut SheetApp, ui: &mut Ui, id: u32, chart: &Chart) -> ChartElement {
    let names = crate::chart_tools::series_names(app, chart);
    let lang = app.ui.language;
    let choices = crate::chart_tools::element_choices(chart, &names, |label| lang.tr(label).to_owned());
    let mut element = selected_element(ui.ctx(), id);
    let shown =
        choices.iter().find(|(choice, _)| *choice == element).map(|(_, label)| label.clone()).unwrap_or_else(|| lang.tr(element.label()).to_owned());
    ui.add_space(10.0);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.set_max_width(308.0);
        // Excel's combo spans the group; the label lives under the group, not beside the control.
        let name = tr(ui, "Current Selection");
        let combo = ComboBox::from_id_salt(("ribbon_chart_element", id)).width(308.0).truncate().selected_text(shown).show_ui(ui, |ui| {
            for (choice, label) in &choices {
                ui.selectable_value(&mut element, *choice, label.clone());
            }
        });
        combo.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, name));
        select_element(ui.ctx(), id, element);
        if small_button(ui, Icon::Format, "Format Selection", "Format Selection", false).clicked() {
            app.grid.pane = Some("formatChart".into());
        }
        if small_button(ui, Icon::Eraser, "Reset to Match Style", "Reset to Match Style", false).clicked() {
            if let ChartElement::Series(i) = element {
                // Resetting a series clears both its ChartFormat entry and its standalone Series
                // Color in one engine command, so one Undo restores the whole series.
                act(app, "chart.formatSelection", json!({"chart": id, "series": i, "reset": true}));
            } else {
                let mut format = chart.format.clone();
                crate::chart_tools::reset_element_format(&mut format, element);
                act(app, "chart.set", json!({"chart": id, "format": format}));
            }
        }
    });
    element
}
