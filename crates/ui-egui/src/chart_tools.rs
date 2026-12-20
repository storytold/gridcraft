//! Chart tools facade: shared selection snapshot and stable crate-level entry points.
use crate::SheetApp;
use crate::chartview::ChartElement;
use gridcraft_engine::model::{Chart, ChartFormat, ChartKind, ChartPointLabels, ChartSeriesFormat, LegendPos};

mod menus;

pub(crate) use menus::{context_menu, element_menu};

impl SheetApp {
    pub(crate) fn selected_chart_snapshot(&self) -> Option<Chart> {
        let id = self.selected_chart()?;
        self.session.active()?.wb.active()?.charts.iter().find(|c| c.id == id).cloned()
    }
}

/// The series names shown by the Current Selection combo, resolved from the chart's source range.
pub(crate) fn series_names(app: &SheetApp, chart: &Chart) -> Vec<String> {
    app.session
        .active()
        .map(|d| gridcraft_chart::resolve(&d.wb, d.wb.active_sheet(), chart).series.into_iter().map(|s| s.name).collect())
        .unwrap_or_default()
}

/// The chart-format text role of an element, when the element carries editable text.
pub(crate) fn text_role(element: ChartElement) -> Option<&'static str> {
    match element {
        ChartElement::ChartArea => Some("chart"),
        ChartElement::Title => Some("title"),
        ChartElement::XAxis => Some("x_axis"),
        ChartElement::YAxis => Some("y_axis"),
        ChartElement::XAxisTitle => Some("x_axis_title"),
        ChartElement::YAxisTitle => Some("y_axis_title"),
        ChartElement::Legend => Some("legend"),
        ChartElement::DataLabels => Some("data_labels"),
        ChartElement::TrendlineText => Some("trendline"),
        ChartElement::PlotArea | ChartElement::Gridlines | ChartElement::Series(_) => None,
    }
}

/// Clears one point label's style while keeping its content switches and delete decision.
fn reset_point_label_style(label: &mut ChartPointLabels) {
    label.position = None;
    label.number_format = None;
    label.number_format_linked = false;
    label.fill = Default::default();
    label.text = Default::default();
}

/// Clears the formatting of data labels (chart-wide, per-point and series-local overrides) while
/// preserving content settings: the show switches and each point's delete decision.
pub(crate) fn reset_data_labels(format: &mut ChartFormat) {
    format.text.remove("data_labels");
    if let Some(options) = format.data_label_options.as_mut() {
        options.fill = Default::default();
        options.text = Default::default();
        options.position = None;
        options.number_format = None;
        options.points.retain(|_, label| {
            reset_point_label_style(label);
            *label != ChartPointLabels::default()
        });
        if options.is_default() {
            format.data_label_options = None;
        }
    }
    format.series.retain(|_, style| {
        style.label_points.retain(|_, label| {
            reset_point_label_style(label);
            *label != ChartPointLabels::default()
        });
        *style != ChartSeriesFormat::default()
    });
}

/// Clears the series-local point overrides whose chart-wide value the user changed, so a
/// chart-wide edit takes effect while untouched series-local fields stay isolated.
pub(crate) fn sync_series_point_labels(before: &ChartFormat, after: &mut ChartFormat) {
    let before_points = before.data_label_options.as_ref().map(|options| &options.points);
    let Some(options) = after.data_label_options.as_ref() else { return };
    for (index, point) in &options.points {
        let previous = before_points.and_then(|points| points.get(index));
        if previous == Some(point) {
            continue;
        }
        let old = previous.cloned().unwrap_or_default();
        for style in after.series.values_mut() {
            let Some(local) = style.label_points.get_mut(index) else { continue };
            if old.delete != point.delete {
                local.delete = None;
            }
            if old.show_value != point.show_value {
                local.show_value = None;
            }
            if old.show_series_name != point.show_series_name {
                local.show_series_name = None;
            }
            if old.show_category_name != point.show_category_name {
                local.show_category_name = None;
            }
            if old.show_percentage != point.show_percentage {
                local.show_percentage = None;
            }
            if old.show_legend_key != point.show_legend_key {
                local.show_legend_key = None;
            }
            if old.position != point.position {
                local.position = None;
            }
            if old.number_format != point.number_format || old.number_format_linked != point.number_format_linked {
                local.number_format = None;
                local.number_format_linked = false;
            }
            if old.fill != point.fill {
                local.fill = Default::default();
            }
            if old.text != point.text {
                local.text = Default::default();
            }
            style.label_points.retain(|_, label| *label != ChartPointLabels::default());
        }
    }
    after.series.retain(|_, style| *style != ChartSeriesFormat::default());
}

/// Discards the selected element's explicit formatting, leaving every other element untouched.
pub(crate) fn reset_element_format(format: &mut ChartFormat, element: ChartElement) {
    match element {
        ChartElement::ChartArea => {
            format.chart_area = Default::default();
            format.text.remove("chart");
        }
        ChartElement::PlotArea => format.plot_area = Default::default(),
        ChartElement::Legend => {
            format.legend = Default::default();
            format.text.remove("legend");
        }
        ChartElement::Series(i) => {
            format.series.remove(&i);
        }
        ChartElement::DataLabels => reset_data_labels(format),
        ChartElement::XAxis => {
            format.x_axis.line = Default::default();
            format.x_axis.tick_line = Default::default();
        }
        ChartElement::YAxis => {
            format.y_axis.line = Default::default();
            format.y_axis.tick_line = Default::default();
        }
        ChartElement::Gridlines => {
            format.horizontal_gridline = Default::default();
            format.vertical_gridline = Default::default();
        }
        _ => {
            if let Some(role) = text_role(element) {
                format.text.remove(role);
            }
        }
    }
}

/// Whether the element's fill is represented in `ChartFormat`.
pub(crate) fn fill_is_modelled(element: ChartElement) -> bool {
    matches!(element, ChartElement::ChartArea | ChartElement::PlotArea | ChartElement::Series(_))
}

/// Whether the element's outline is represented in `ChartFormat`.
pub(crate) fn line_is_modelled(element: ChartElement) -> bool {
    matches!(
        element,
        ChartElement::ChartArea
            | ChartElement::PlotArea
            | ChartElement::Series(_)
            | ChartElement::XAxis
            | ChartElement::YAxis
            | ChartElement::Gridlines
    )
}

/// Sets the selected element's fill; returns whether the element has a modelled fill.
pub(crate) fn set_fill(format: &mut ChartFormat, element: ChartElement, color: [u8; 4]) -> bool {
    match element {
        ChartElement::ChartArea => format.chart_area.fill = Some(color),
        ChartElement::PlotArea => format.plot_area.fill = Some(color),
        ChartElement::Series(i) if i < 256 => format.series.entry(i).or_default().fill_color = Some(color),
        _ => return false,
    }
    true
}

/// Sets the selected element's outline colour; returns whether the element has a modelled outline.
pub(crate) fn set_line(format: &mut ChartFormat, element: ChartElement, color: [u8; 4]) -> bool {
    match element {
        ChartElement::ChartArea => {
            format.chart_area.border = Some(color);
            format.chart_area.border_width.get_or_insert(1.0);
        }
        ChartElement::PlotArea => {
            format.plot_area.border = Some(color);
            format.plot_area.border_width.get_or_insert(1.0);
        }
        ChartElement::Series(i) if i < 256 => {
            let series = format.series.entry(i).or_default();
            series.line_color = Some(color);
            series.line_width.get_or_insert(2.25);
            series.no_line = false;
        }
        ChartElement::XAxis => {
            format.x_axis.line.color = Some(color);
            format.x_axis.line.width.get_or_insert(1.0);
        }
        ChartElement::YAxis => {
            format.y_axis.line.color = Some(color);
            format.y_axis.line.width.get_or_insert(1.0);
        }
        ChartElement::Gridlines => {
            format.horizontal_gridline.color = Some(color);
            format.horizontal_gridline.width.get_or_insert(1.0);
            format.vertical_gridline.color = Some(color);
            format.vertical_gridline.width.get_or_insert(1.0);
        }
        _ => return false,
    }
    true
}

/// Removes the selected element's outline, when the element has a modelled one.
pub(crate) fn clear_line(format: &mut ChartFormat, element: ChartElement) -> bool {
    match element {
        ChartElement::ChartArea => {
            format.chart_area.border = None;
            format.chart_area.border_width = Some(0.0);
        }
        ChartElement::PlotArea => {
            format.plot_area.border = None;
            format.plot_area.border_width = Some(0.0);
        }
        ChartElement::Series(i) if i < 256 => {
            let series = format.series.entry(i).or_default();
            series.no_line = true;
            series.line_color = None;
        }
        ChartElement::XAxis => {
            format.x_axis.line.color = None;
            format.x_axis.line.width = Some(0.0);
        }
        ChartElement::YAxis => {
            format.y_axis.line.color = None;
            format.y_axis.line.width = Some(0.0);
        }
        ChartElement::Gridlines => {
            for stroke in [&mut format.horizontal_gridline, &mut format.vertical_gridline] {
                stroke.color = None;
                stroke.width = Some(0.0);
            }
        }
        _ => return false,
    }
    true
}

/// Sets the selected element's text colour; returns whether the element has modelled text.
pub(crate) fn set_text_color(format: &mut ChartFormat, element: ChartElement, color: [u8; 4]) -> bool {
    let Some(role) = text_role(element) else { return false };
    format.text.entry(role.into()).or_default().color = Some(color);
    true
}

/// Chart elements offered by Current Selection, in the keyboard-navigation order.
pub(crate) fn element_choices(chart: &Chart, names: &[String], translate: impl Fn(&str) -> String) -> Vec<(ChartElement, String)> {
    let mut choices = vec![
        (ChartElement::ChartArea, translate(ChartElement::ChartArea.label())),
        (ChartElement::PlotArea, translate(ChartElement::PlotArea.label())),
    ];
    if chart.title.is_some() {
        choices.push((ChartElement::Title, translate(ChartElement::Title.label())));
    }
    let has_axes = !matches!(chart.kind, ChartKind::Pie | ChartKind::Doughnut | ChartKind::Funnel | ChartKind::Treemap | ChartKind::Sunburst);
    if has_axes {
        choices.push((ChartElement::XAxis, translate(ChartElement::XAxis.label())));
        choices.push((ChartElement::YAxis, translate(ChartElement::YAxis.label())));
        if chart.x_title.is_some() {
            choices.push((ChartElement::XAxisTitle, translate(ChartElement::XAxisTitle.label())));
        }
        if chart.y_title.is_some() {
            choices.push((ChartElement::YAxisTitle, translate(ChartElement::YAxisTitle.label())));
        }
        if chart.gridlines || chart.format.vertical_gridlines {
            choices.push((ChartElement::Gridlines, translate(ChartElement::Gridlines.label())));
        }
    }
    if chart.legend != LegendPos::None {
        choices.push((ChartElement::Legend, translate(ChartElement::Legend.label())));
    }
    if chart.data_labels {
        choices.push((ChartElement::DataLabels, translate(ChartElement::DataLabels.label())));
    }
    if chart.series.iter().any(|series| series.trendlines.iter().any(|trend| trend.display_equation || trend.display_r_squared)) {
        choices.push((ChartElement::TrendlineText, translate(ChartElement::TrendlineText.label())));
    }
    for (i, series) in chart.series.iter().enumerate() {
        let name = names.get(i).filter(|name| !name.is_empty()).cloned().unwrap_or_else(|| series.name.clone().unwrap_or_default());
        let label = if name.is_empty() {
            format!("{} {}", translate("Chart|Series"), i + 1)
        } else {
            format!("{} {} — {}", translate("Chart|Series"), i + 1, name)
        };
        choices.push((ChartElement::Series(i), label));
    }
    choices
}
