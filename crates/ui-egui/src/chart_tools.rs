//! Chart tools facade: shared selection snapshot and stable crate-level entry points.
use crate::SheetApp;
use crate::chartview::ChartElement;
use gridcraft_engine::model::{Chart, ChartFormat, ChartKind, LegendPos};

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

/// Discards the selected element's explicit formatting, leaving every other element untouched.
pub(crate) fn reset_element_format(format: &mut ChartFormat, element: ChartElement) {
    match element {
        ChartElement::ChartArea => {
            format.chart_area = Default::default();
            format.text.remove("chart");
        }
        ChartElement::PlotArea => format.plot_area = Default::default(),
        ChartElement::Series(i) => {
            format.series.remove(&i);
        }
        ChartElement::XAxis => format.x_axis.line = Default::default(),
        ChartElement::YAxis => format.y_axis.line = Default::default(),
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
        ChartElement::Series(i) => format.series.entry(i).or_default().fill_color = Some(color),
        _ => return false,
    }
    true
}

/// Whether the chart writer draws this kind's series outline from `border_width`.
fn uses_border_width(kind: ChartKind) -> bool {
    matches!(
        kind,
        ChartKind::ColumnClustered
            | ChartKind::ColumnStacked
            | ChartKind::ColumnStacked100
            | ChartKind::BarClustered
            | ChartKind::BarStacked
            | ChartKind::BarStacked100
            | ChartKind::Area
            | ChartKind::AreaStacked
            | ChartKind::AreaStacked100
    )
}

/// Sets the selected element's outline colour; returns whether the element has a modelled outline.
pub(crate) fn set_line(format: &mut ChartFormat, element: ChartElement, kind: ChartKind, color: [u8; 4]) -> bool {
    match element {
        ChartElement::ChartArea => {
            format.chart_area.border = Some(color);
            if format.chart_area.border_width.is_none_or(|w| w <= 0.0) {
                format.chart_area.border_width = Some(1.0);
            }
        }
        ChartElement::PlotArea => {
            format.plot_area.border = Some(color);
            if format.plot_area.border_width.is_none_or(|w| w <= 0.0) {
                format.plot_area.border_width = Some(1.0);
            }
        }
        ChartElement::Series(i) => {
            let series = format.series.entry(i).or_default();
            series.line_color = Some(color);
            if series.line_width.is_none_or(|w| w <= 0.0) {
                series.line_width = Some(2.25);
            }
            // Bar and area writers draw their outline from `border_width`; line and scatter
            // writers use `line_width`, and their markers keep their own border width.
            if uses_border_width(kind) && series.border_width.is_none_or(|w| w <= 0.0) {
                series.border_width = series.line_width;
            }
            series.no_line = false;
        }
        ChartElement::XAxis => {
            format.x_axis.line.color = Some(color);
            if format.x_axis.line.width.is_none_or(|w| w <= 0.0) {
                format.x_axis.line.width = Some(1.0);
            }
        }
        ChartElement::YAxis => {
            format.y_axis.line.color = Some(color);
            if format.y_axis.line.width.is_none_or(|w| w <= 0.0) {
                format.y_axis.line.width = Some(1.0);
            }
        }
        ChartElement::Gridlines => {
            for stroke in [&mut format.horizontal_gridline, &mut format.vertical_gridline] {
                stroke.color = Some(color);
                if stroke.width.is_none_or(|w| w <= 0.0) {
                    stroke.width = Some(1.0);
                }
            }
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
        ChartElement::Series(i) => {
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
        choices.push((ChartElement::XAxis, translate(ChartElement::XAxis.label_in(chart))));
        choices.push((ChartElement::YAxis, translate(ChartElement::YAxis.label_in(chart))));
        if chart.x_title.is_some() {
            choices.push((ChartElement::XAxisTitle, translate(ChartElement::XAxisTitle.label_in(chart))));
        }
        if chart.y_title.is_some() {
            choices.push((ChartElement::YAxisTitle, translate(ChartElement::YAxisTitle.label_in(chart))));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_line_after_clear_line_restores_a_visible_stroke() {
        for element in [
            ChartElement::ChartArea,
            ChartElement::PlotArea,
            ChartElement::Series(0),
            ChartElement::XAxis,
            ChartElement::YAxis,
            ChartElement::Gridlines,
        ] {
            let mut format = ChartFormat::default();
            assert!(clear_line(&mut format, element), "{element:?}");
            assert!(set_line(&mut format, element, ChartKind::ColumnClustered, [255, 0, 0, 255]), "{element:?}");
            let widths = match element {
                ChartElement::ChartArea => vec![format.chart_area.border_width],
                ChartElement::PlotArea => vec![format.plot_area.border_width],
                ChartElement::Series(i) => vec![format.series.get(&i).and_then(|s| s.line_width), format.series.get(&i).and_then(|s| s.border_width)],
                ChartElement::XAxis => vec![format.x_axis.line.width],
                ChartElement::YAxis => vec![format.y_axis.line.width],
                ChartElement::Gridlines => vec![format.horizontal_gridline.width, format.vertical_gridline.width],
                _ => vec![],
            };
            assert!(!widths.is_empty() && widths.iter().all(|w| w.is_some_and(|w| w > 0.0)), "{element:?}: {widths:?}");
        }
    }
}
