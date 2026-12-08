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
    // A stored element from an older selection (or another workbook) may have no control in this
    // chart; fall back to the one group every chart has rather than formatting a phantom element.
    if !choices.iter().any(|(choice, _)| *choice == element) {
        element = ChartElement::ChartArea;
        select_element(ui.ctx(), id, element);
    }
    let shown =
        choices.iter().find(|(choice, _)| *choice == element).map(|(_, label)| label.clone()).unwrap_or_else(|| lang.tr(element.label()).to_owned());
    ui.add_space(10.0);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        // Excel's combo spans the group; the label lives under the group, not beside the control.
        let name = tr(ui, "Current Selection");
        let combo = ComboBox::from_id_salt(("ribbon_chart_element", id)).width(308.0).selected_text(shown).show_ui(ui, |ui| {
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
            let mut format = chart.format.clone();
            crate::chart_tools::reset_element_format(&mut format, element);
            act(app, "chart.set", json!({"chart": id, "format": format}));
        }
    });
    element
}

fn effective_element(ctx: &egui::Context, id: u32, choices: &[(ChartElement, String)]) -> ChartElement {
    let mut element = selected_element(ctx, id);
    // A stored element from an older selection (or another workbook) may have no control in this
    // chart; fall back to the one group every chart has rather than formatting a phantom element.
    if !choices.iter().any(|(choice, _)| *choice == element) {
        element = ChartElement::ChartArea;
        select_element(ctx, id, element);
    }
    element
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stale_element_falls_back_to_chart_area() {
        let ctx = egui::Context::default();
        let choices = vec![(ChartElement::ChartArea, "Chart Area".into()), (ChartElement::Series(0), "Series 1".into())];
        select_element(&ctx, 7, ChartElement::Series(3));
        assert_eq!(effective_element(&ctx, 7, &choices), ChartElement::ChartArea);
        assert_eq!(selected_element(&ctx, 7), ChartElement::ChartArea, "the pane now shows what it formats");
    }

    #[test]
    fn a_valid_element_is_kept() {
        let ctx = egui::Context::default();
        let choices = vec![(ChartElement::ChartArea, "Chart Area".into()), (ChartElement::Series(0), "Series 1".into())];
        select_element(&ctx, 7, ChartElement::Series(0));
        assert_eq!(effective_element(&ctx, 7, &choices), ChartElement::Series(0));
    }
}
