//! Chart tools facade: shared selection snapshot and stable crate-level entry points.
use crate::SheetApp;
use crate::chartview::ChartElement;
use gridcraft_engine::model::{Chart, ChartFormat, ChartKind, ChartTextFill, LegendPos};

mod menus;

pub(crate) use menus::{context_menu, element_menu, open_submenu_rect};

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
        ChartElement::XAxis => {
            format.x_axis = Default::default();
            format.text.remove("x_axis");
        }
        ChartElement::YAxis => {
            format.y_axis = Default::default();
            format.text.remove("y_axis");
        }
        ChartElement::Gridlines => {
            format.horizontal_gridline = Default::default();
            format.vertical_gridline = Default::default();
        }
        ChartElement::DataLabels => {
            // Pane-set label fonts, colours and fills live outside the text role: clear the
            // appearance overrides of the chart-wide options and every point, keeping the label
            // content settings (what is shown, position, format, delete) intact. Imported
            // series-local label blocks are applied after the chart-wide style, so their
            // appearance is cleared as well (their content and per-point settings stay).
            format.text.remove("data_labels");
            if let Some(options) = format.data_label_options.as_mut() {
                options.text = Default::default();
                options.fill = Default::default();
                for point in options.points.values_mut() {
                    point.text = Default::default();
                    point.fill = Default::default();
                }
            }
            for style in format.series.values_mut() {
                if let Some(labels) = style.data_labels.as_mut() {
                    labels.text = Default::default();
                    labels.fill = Default::default();
                    for point in labels.points.values_mut() {
                        point.text = Default::default();
                        point.fill = Default::default();
                    }
                }
            }
        }
        _ => {
            if element == ChartElement::Legend {
                format.legend = Default::default();
            }
            if let Some(role) = text_role(element) {
                format.text.remove(role);
            }
        }
    }
}

/// Whether the element's fill is represented in `ChartFormat`.
pub(crate) fn fill_is_modelled(element: ChartElement) -> bool {
    matches!(element, ChartElement::ChartArea | ChartElement::PlotArea | ChartElement::Series(_) | ChartElement::Legend | ChartElement::DataLabels)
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
            | ChartElement::Legend
            | ChartElement::DataLabels
    )
}

/// The modelled surface of an element that owns one beyond `<element>_surface` naming:
/// the legend box and the chart-wide data-label surface.
fn element_surface(format: &mut ChartFormat, element: ChartElement) -> Option<&mut gridcraft_engine::model::ChartSurface> {
    match element {
        ChartElement::Legend => Some(&mut format.legend),
        ChartElement::DataLabels => Some(&mut format.data_label_options.get_or_insert_default().fill),
        _ => None,
    }
}

/// Sets the selected element's fill; returns whether the element has a modelled fill.
pub(crate) fn set_fill(format: &mut ChartFormat, element: ChartElement, color: [u8; 4]) -> bool {
    match element {
        ChartElement::ChartArea => {
            format.chart_area.fill = Some(color);
            format.chart_area.gradient = None;
            format.chart_area.pattern = None;
            format.chart_area.picture = None;
        }
        ChartElement::PlotArea => {
            format.plot_area.fill = Some(color);
            format.plot_area.gradient = None;
            format.plot_area.pattern = None;
            format.plot_area.picture = None;
        }
        ChartElement::Series(i) => {
            let series = format.series.entry(i).or_default();
            series.fill_color = Some(color);
            series.gradient = None;
            series.pattern = None;
            series.picture = None;
        }
        ChartElement::Legend | ChartElement::DataLabels => {
            let Some(surface) = element_surface(format, element) else { return false };
            surface.fill = Some(color);
            surface.gradient = None;
            surface.pattern = None;
            surface.picture = None;
        }
        _ => return false,
    }
    true
}

/// A zero width hides a stroke even when its colour is set. Restore the default in that case.
fn visible_width(current: Option<f32>, default: f32) -> Option<f32> {
    Some(current.filter(|width| *width > 0.0).unwrap_or(default))
}

/// Filled marks — columns, bars, areas, pie/doughnut slices and bubbles — paint their outline from
/// `border_width` (`points::fill` / `points::point_fill` read it); connecting lines use
/// `line_width`. Both widths are managed for the kinds that consume them, or "No Outline" would
/// leave a pie or doughnut slice's border visible.
fn has_fill_outline(kind: ChartKind) -> bool {
    matches!(
        kind,
        ChartKind::ColumnClustered
            | ChartKind::ColumnStacked
            | ChartKind::ColumnStacked100
            | ChartKind::BarClustered
            | ChartKind::BarStacked
            | ChartKind::BarStacked100
            | ChartKind::Waterfall
            | ChartKind::Funnel
            | ChartKind::Area
            | ChartKind::AreaStacked
            | ChartKind::AreaStacked100
            | ChartKind::Pie
            | ChartKind::Doughnut
            | ChartKind::Bubble
    )
}

pub(crate) fn set_line(format: &mut ChartFormat, element: ChartElement, color: [u8; 4], kind: ChartKind) -> bool {
    match element {
        ChartElement::ChartArea => {
            format.chart_area.border = Some(color);
            format.chart_area.border_width = visible_width(format.chart_area.border_width, 1.0);
        }
        ChartElement::PlotArea => {
            format.plot_area.border = Some(color);
            format.plot_area.border_width = visible_width(format.plot_area.border_width, 1.0);
        }
        ChartElement::Series(i) => {
            let series = format.series.entry(i).or_default();
            series.line_color = Some(color);
            series.line_width = visible_width(series.line_width, 2.25);
            if has_fill_outline(kind) {
                series.border_width = visible_width(series.border_width, 1.0);
            }
            series.no_line = false;
        }
        ChartElement::XAxis => {
            format.x_axis.line.color = Some(color);
            format.x_axis.line.width = visible_width(format.x_axis.line.width, 1.0);
        }
        ChartElement::YAxis => {
            format.y_axis.line.color = Some(color);
            format.y_axis.line.width = visible_width(format.y_axis.line.width, 1.0);
        }
        ChartElement::Gridlines => {
            for stroke in [&mut format.horizontal_gridline, &mut format.vertical_gridline] {
                stroke.color = Some(color);
                stroke.width = visible_width(stroke.width, 1.0);
            }
        }
        ChartElement::Legend | ChartElement::DataLabels => {
            let Some(surface) = element_surface(format, element) else { return false };
            surface.border = Some(color);
            surface.border_width = visible_width(surface.border_width, 1.0);
        }
        _ => return false,
    }
    true
}

/// Removes the selected element's outline, when the element has a modelled one.
pub(crate) fn clear_line(format: &mut ChartFormat, element: ChartElement, kind: ChartKind) -> bool {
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
            if has_fill_outline(kind) {
                series.border_width = Some(0.0);
            }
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
        ChartElement::Legend | ChartElement::DataLabels => {
            let Some(surface) = element_surface(format, element) else { return false };
            surface.border = None;
            surface.border_width = Some(0.0);
        }
        _ => return false,
    }
    true
}

/// Sets the selected element's text colour; returns whether the element has modelled text.
pub(crate) fn set_text_color(format: &mut ChartFormat, element: ChartElement, color: [u8; 4]) -> bool {
    let Some(role) = text_role(element) else { return false };
    // An explicit Text Fill colour is a local Solid choice: it suppresses an inherited
    // chart-wide picture/gradient/pattern and clears competing local fills.
    let fill_choice = if color[3] == 0 { ChartTextFill::None } else { ChartTextFill::Solid };
    let style = format.text.entry(role.into()).or_default();
    style.color = Some(color);
    style.gradient = None;
    style.pattern = None;
    style.picture = None;
    style.fill_choice = Some(fill_choice);
    // The renderer overlays `data_label_options.text` on the `data_labels` role: when the pane
    // has set a label-owned colour there, a WordArt preset or palette pick must update it too
    // or the visible labels keep the old colour.
    if role == "data_labels"
        && let Some(options) = format.data_label_options.as_mut()
    {
        options.text.color = Some(color);
        options.text.gradient = None;
        options.text.pattern = None;
        options.text.picture = None;
        options.text.fill_choice = Some(fill_choice);
    }
    true
}

/// Whether the renderer draws a title: an explicit non-empty title, or the sole series' name.
pub(crate) fn title_is_rendered(chart: &Chart, names: &[String]) -> bool {
    chart.title.as_deref().is_some_and(|title| !title.trim().is_empty())
        || (chart.title.is_none()
            && chart.series.len() == 1
            && names.first().map_or_else(|| chart.series[0].name.as_deref().is_some_and(|n| !n.trim().is_empty()), |name| !name.trim().is_empty()))
}

/// The renderer dispatches these kinds before `axis_titles`, so they draw no axis titles.
pub(crate) fn axis_titles_rendered(kind: ChartKind) -> bool {
    !matches!(kind, ChartKind::Pie | ChartKind::Doughnut | ChartKind::Funnel | ChartKind::Treemap | ChartKind::Sunburst | ChartKind::Radar)
}

/// Chart kinds that draw category/value axis text at all. Radar draws both (with its own spokes)
/// even though it draws no axis titles, so the two questions are separate.
pub(crate) fn axes_rendered(kind: ChartKind) -> bool {
    !matches!(kind, ChartKind::Pie | ChartKind::Doughnut | ChartKind::Funnel | ChartKind::Treemap | ChartKind::Sunburst)
}

/// The series names a caller without a workbook can show: the renderer names an unnamed series
/// `Series<n>`, so a single-series chart with no title still draws that name as its title.
pub(crate) fn fallback_series_names(chart: &Chart) -> Vec<String> {
    chart
        .series
        .iter()
        .enumerate()
        .map(|(i, series)| series.name.clone().filter(|name| !name.trim().is_empty()).unwrap_or_else(|| format!("Series{}", i + 1)))
        .collect()
}

/// Chart elements offered by Current Selection, in the keyboard-navigation order.
pub(crate) fn element_choices(chart: &Chart, names: &[String], translate: impl Fn(&str) -> String) -> Vec<(ChartElement, String)> {
    let mut choices = vec![
        (ChartElement::ChartArea, translate(ChartElement::ChartArea.label())),
        (ChartElement::PlotArea, translate(ChartElement::PlotArea.label())),
    ];
    if title_is_rendered(chart, names) {
        choices.push((ChartElement::Title, translate(ChartElement::Title.label())));
    }
    if axes_rendered(chart.kind) {
        choices.push((ChartElement::XAxis, translate(ChartElement::XAxis.label())));
        choices.push((ChartElement::YAxis, translate(ChartElement::YAxis.label())));
        if axis_titles_rendered(chart.kind) {
            if chart.x_title.as_deref().is_some_and(|title| !title.trim().is_empty()) {
                choices.push((ChartElement::XAxisTitle, translate(ChartElement::XAxisTitle.label())));
            }
            if chart.y_title.as_deref().is_some_and(|title| !title.trim().is_empty()) {
                choices.push((ChartElement::YAxisTitle, translate(ChartElement::YAxisTitle.label())));
            }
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
    if chart.series.iter().any(|series| {
        series.trendlines.iter().any(|trend| {
            (trend.display_equation || trend.display_r_squared) && !matches!(trend.kind, gridcraft_engine::model::TrendlineKind::MovingAverage(_))
        })
    }) {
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
    use gridcraft_engine::model::{ChartGradient, ChartPattern, ChartPictureFill};

    fn non_default_surfaces() -> ChartFormat {
        let mut format = ChartFormat::default();
        let gradient = ChartGradient::two_stop([1, 2, 3, 255], [4, 5, 6, 255]);
        let picture = ChartPictureFill { data: std::sync::Arc::new(vec![0]), ..Default::default() };
        format.chart_area.gradient = Some(gradient.clone());
        format.chart_area.pattern = Some(ChartPattern::default());
        format.chart_area.picture = Some(picture.clone());
        format.plot_area.gradient = Some(gradient);
        format.series.insert(0, gridcraft_engine::model::ChartSeriesFormat { pattern: Some(ChartPattern::default()), ..Default::default() });
        format
    }

    #[test]
    fn a_solid_fill_replaces_an_imported_gradient_pattern_or_picture() {
        let mut format = non_default_surfaces();
        assert!(set_fill(&mut format, ChartElement::ChartArea, [9, 9, 9, 255]));
        assert_eq!(format.chart_area.fill, Some([9, 9, 9, 255]));
        assert!(format.chart_area.gradient.is_none(), "the renderer would paint the gradient instead");
        assert!(format.chart_area.pattern.is_none());
        assert!(format.chart_area.picture.is_none());

        assert!(set_fill(&mut format, ChartElement::PlotArea, [8, 8, 8, 255]));
        assert_eq!(format.plot_area.solid_fill(), Some([8, 8, 8, 255]));

        assert!(set_fill(&mut format, ChartElement::Series(0), [7, 7, 7, 255]));
        let series = format.series.get(&0).expect("series format");
        assert_eq!(series.solid_fill(), Some([7, 7, 7, 255]));
        assert!(series.pattern.is_none(), "the renderer would paint the pattern instead");
    }

    #[test]
    fn resetting_an_axis_clears_its_tick_lines_and_scale_too() {
        let mut format = ChartFormat::default();
        format.x_axis.line.color = Some([1, 2, 3, 255]);
        format.x_axis.tick_line.width = Some(2.0);
        format.x_axis.minimum = Some(5.0);
        format.y_axis.major_tick = Some("out".into());
        reset_element_format(&mut format, ChartElement::XAxis);
        assert_eq!(format.x_axis, Default::default(), "reset discards every axis override");
        reset_element_format(&mut format, ChartElement::YAxis);
        assert_eq!(format.y_axis, Default::default());
    }

    #[test]
    fn resetting_the_legend_clears_its_box_as_well_as_its_text() {
        let mut format = ChartFormat::default();
        format.legend.fill = Some([1, 2, 3, 255]);
        format.legend.border = Some([4, 5, 6, 255]);
        format.text.insert("legend".into(), Default::default());
        reset_element_format(&mut format, ChartElement::Legend);
        assert_eq!(format.legend, Default::default());
        assert!(!format.text.contains_key("legend"));
    }

    #[test]
    fn choosing_an_outline_colour_restores_a_hidden_width() {
        let mut format = ChartFormat::default();
        format.chart_area.border_width = Some(0.0);
        format.plot_area.border_width = Some(0.0);
        format.x_axis.line.width = Some(0.0);
        format.y_axis.line.width = Some(0.0);
        format.horizontal_gridline.width = Some(0.0);
        format.vertical_gridline.width = Some(0.0);
        format.series.entry(0).or_default().line_width = Some(0.0);
        for element in [
            ChartElement::ChartArea,
            ChartElement::PlotArea,
            ChartElement::Series(0),
            ChartElement::XAxis,
            ChartElement::YAxis,
            ChartElement::Gridlines,
        ] {
            assert!(set_line(&mut format, element, [1, 2, 3, 255], ChartKind::ColumnClustered));
        }
        assert_eq!(format.chart_area.border_width, Some(1.0));
        assert_eq!(format.plot_area.border_width, Some(1.0));
        assert_eq!(format.x_axis.line.width, Some(1.0));
        assert_eq!(format.y_axis.line.width, Some(1.0));
        assert_eq!(format.horizontal_gridline.width, Some(1.0));
        assert_eq!(format.vertical_gridline.width, Some(1.0));
        assert_eq!(format.series[&0].line_width, Some(2.25));

        format.chart_area.border_width = Some(2.5);
        assert!(set_line(&mut format, ChartElement::ChartArea, [4, 5, 6, 255], ChartKind::ColumnClustered));
        assert_eq!(format.chart_area.border_width, Some(2.5), "an existing positive width is kept");
    }

    #[test]
    fn a_bar_outline_uses_the_width_the_renderer_reads() {
        let mut format = ChartFormat::default();
        format.series.entry(0).or_default().border_width = Some(0.0);
        assert!(set_line(&mut format, ChartElement::Series(0), [1, 2, 3, 255], ChartKind::ColumnClustered));
        assert_eq!(format.series[&0].border_width, Some(1.0));
        assert!(clear_line(&mut format, ChartElement::Series(0), ChartKind::ColumnClustered));
        assert_eq!(format.series[&0].border_width, Some(0.0));

        let mut line = ChartFormat::default();
        assert!(set_line(&mut line, ChartElement::Series(0), [1, 2, 3, 255], ChartKind::Line));
        assert_eq!(line.series[&0].border_width, None, "a connecting line has no bar outline");
    }

    #[test]
    fn resetting_data_labels_clears_the_pane_set_appearance_but_keeps_content() {
        use gridcraft_engine::model::{ChartDataLabels, ChartPointLabels, ChartTextFormat};
        let mut format = ChartFormat::default();
        format.text.insert("data_labels".into(), ChartTextFormat { color: Some([1, 2, 3, 255]), ..Default::default() });
        let mut options = ChartDataLabels {
            show_category_name: true,
            position: Some("outsideEnd".into()),
            number_format: Some("0.00".into()),
            text: ChartTextFormat { size: Some(20.0), color: Some([9, 9, 9, 255]), ..Default::default() },
            ..Default::default()
        };
        options.fill.fill = Some([4, 5, 6, 255]);
        options.points.insert(
            1,
            ChartPointLabels {
                delete: true,
                text: ChartTextFormat { bold: Some(true), ..Default::default() },
                fill: gridcraft_engine::model::ChartSurface { fill: Some([7, 8, 9, 255]), ..Default::default() },
                ..Default::default()
            },
        );
        format.data_label_options = Some(options);
        reset_element_format(&mut format, ChartElement::DataLabels);
        assert!(!format.text.contains_key("data_labels"));
        let options = format.data_label_options.as_ref().expect("the label block survives");
        assert_eq!(options.text, ChartTextFormat::default(), "the label font/colour overrides are cleared");
        assert!(options.fill.is_default(), "the label fill override is cleared");
        assert!(options.show_category_name && options.position.as_deref() == Some("outsideEnd"), "content settings stay");
        assert_eq!(options.number_format.as_deref(), Some("0.00"));
        let point = &options.points[&1];
        assert_eq!(point.text, ChartTextFormat::default());
        assert!(point.fill.is_default());
        assert!(point.delete, "a point deletion is content and stays");
    }

    #[test]
    fn legend_and_data_label_surfaces_accept_fill_and_outline() {
        let mut format = ChartFormat::default();
        assert!(fill_is_modelled(ChartElement::Legend) && line_is_modelled(ChartElement::Legend));
        assert!(fill_is_modelled(ChartElement::DataLabels) && line_is_modelled(ChartElement::DataLabels));
        assert!(set_fill(&mut format, ChartElement::Legend, [1, 2, 3, 255]));
        assert_eq!(format.legend.fill, Some([1, 2, 3, 255]));
        assert!(set_line(&mut format, ChartElement::Legend, [4, 5, 6, 255], ChartKind::Pie));
        assert_eq!((format.legend.border, format.legend.border_width), (Some([4, 5, 6, 255]), Some(1.0)));
        assert!(clear_line(&mut format, ChartElement::Legend, ChartKind::Pie));
        assert_eq!((format.legend.border, format.legend.border_width), (None, Some(0.0)));

        assert!(set_fill(&mut format, ChartElement::DataLabels, [7, 8, 9, 255]));
        let labels = format.data_label_options.as_ref().expect("label options");
        assert_eq!(labels.fill.fill, Some([7, 8, 9, 255]));
        assert!(set_line(&mut format, ChartElement::DataLabels, [10, 11, 12, 255], ChartKind::Pie));
        let labels = format.data_label_options.as_ref().expect("label options");
        assert_eq!((labels.fill.border, labels.fill.border_width), (Some([10, 11, 12, 255]), Some(1.0)));
        assert!(clear_line(&mut format, ChartElement::DataLabels, ChartKind::Pie));
        let labels = format.data_label_options.as_ref().expect("label options");
        assert_eq!((labels.fill.border, labels.fill.border_width), (None, Some(0.0)));
    }

    #[test]
    fn text_fill_colour_records_an_explicit_choice_and_clears_competing_fills() {
        use gridcraft_engine::model::{ChartDataLabels, ChartGradient, ChartPictureFill};
        let mut format = ChartFormat::default();
        let style = format.text.entry("title".into()).or_default();
        style.gradient = Some(ChartGradient::two_stop([1, 1, 1, 255], [2, 2, 2, 255]));
        style.picture = Some(ChartPictureFill { data: std::sync::Arc::new(vec![1]), mime: "image/png".into(), ..Default::default() });
        format.data_label_options = Some(ChartDataLabels {
            text: gridcraft_engine::model::ChartTextFormat {
                picture: Some(ChartPictureFill { data: std::sync::Arc::new(vec![1]), mime: "image/png".into(), ..Default::default() }),
                ..Default::default()
            },
            ..Default::default()
        });
        assert!(set_text_color(&mut format, ChartElement::Title, [10, 20, 30, 255]));
        let title = &format.text["title"];
        assert_eq!(title.color, Some([10, 20, 30, 255]));
        assert_eq!(title.fill_choice, Some(ChartTextFill::Solid), "a Text Fill colour is a local Solid choice");
        assert!(title.gradient.is_none() && title.picture.is_none(), "competing local fills are cleared");
        assert!(set_text_color(&mut format, ChartElement::DataLabels, [1, 2, 3, 255]));
        let options = format.data_label_options.as_ref().unwrap();
        assert_eq!(options.text.fill_choice, Some(ChartTextFill::Solid));
        assert_eq!(options.text.color, Some([1, 2, 3, 255]));
        assert!(options.text.picture.is_none(), "the label-owned picture is cleared too");
    }

    #[test]
    fn a_data_label_text_colour_reaches_the_label_block() {
        use gridcraft_engine::model::ChartDataLabels;
        let mut format = ChartFormat { data_label_options: Some(ChartDataLabels::default()), ..Default::default() };
        assert!(set_text_color(&mut format, ChartElement::DataLabels, [20, 30, 40, 255]));
        assert_eq!(format.text["data_labels"].color, Some([20, 30, 40, 255]));
        let labels = format.data_label_options.as_ref().expect("label options");
        assert_eq!(labels.text.color, Some([20, 30, 40, 255]), "the renderer paints the label-owned colour over the role");
    }

    #[test]
    fn a_pie_series_border_uses_the_width_the_slices_read() {
        let mut format = ChartFormat::default();
        format.series.entry(0).or_default().border_width = Some(0.0);
        assert!(set_line(&mut format, ChartElement::Series(0), [1, 2, 3, 255], ChartKind::Pie));
        assert_eq!(format.series[&0].border_width, Some(1.0), "choosing an outline restores a hidden slice border");
        assert!(clear_line(&mut format, ChartElement::Series(0), ChartKind::Doughnut));
        assert_eq!(format.series[&0].border_width, Some(0.0), "No Outline hides the slice border the renderer reads");
        assert!(format.series[&0].no_line);
    }

    #[test]
    fn resetting_data_labels_also_clears_series_local_label_appearance() {
        use gridcraft_engine::model::{ChartDataLabels, ChartPointLabels, ChartTextFormat};
        let mut format = ChartFormat::default();
        format.series.entry(0).or_default().data_labels = Some(ChartDataLabels {
            show_category_name: true,
            text: ChartTextFormat { color: Some([9, 9, 9, 255]), ..Default::default() },
            fill: gridcraft_engine::model::ChartSurface { fill: Some([4, 5, 6, 255]), ..Default::default() },
            points: [(
                1,
                ChartPointLabels {
                    delete: true,
                    position: Some("insideEnd".into()),
                    text: ChartTextFormat { bold: Some(true), ..Default::default() },
                    fill: gridcraft_engine::model::ChartSurface { fill: Some([1, 1, 1, 255]), ..Default::default() },
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        });
        reset_element_format(&mut format, ChartElement::DataLabels);
        let labels = format.series[&0].data_labels.as_ref().unwrap();
        assert!(labels.show_category_name, "label content is preserved");
        assert_eq!(labels.text, ChartTextFormat::default());
        assert_eq!(labels.fill, gridcraft_engine::model::ChartSurface::default());
        let point = &labels.points[&1];
        assert!(point.delete && point.position.as_deref() == Some("insideEnd"), "per-point content stays");
        assert_eq!(point.text, ChartTextFormat::default());
        assert_eq!(point.fill, gridcraft_engine::model::ChartSurface::default());
    }

    #[test]
    fn title_choices_follow_the_rendered_title() {
        let mut chart = Chart::default();
        chart.series.push(gridcraft_engine::model::Series { name: Some("Sales".into()), ..Default::default() });
        let names = vec!["Sales".to_string()];
        let choices = element_choices(&chart, &names, |label| label.to_string());
        assert!(choices.iter().any(|(element, _)| *element == ChartElement::Title), "a one-series chart draws its series name");

        chart.title = Some(String::new());
        let choices = element_choices(&chart, &names, |label| label.to_string());
        assert!(!choices.iter().any(|(element, _)| *element == ChartElement::Title), "an empty title hides it");
    }

    #[test]
    fn a_radar_chart_keeps_its_axes_but_not_the_axis_titles() {
        let chart = Chart { kind: ChartKind::Radar, x_title: Some("Categories".into()), gridlines: true, ..Default::default() };
        let choices = element_choices(&chart, &[], |label| label.to_string());
        let has = |element: ChartElement| choices.iter().any(|(choice, _)| *choice == element);
        assert!(has(ChartElement::XAxis) && has(ChartElement::YAxis), "radar draws both axis label sets");
        assert!(has(ChartElement::Gridlines), "radar draws its rings and spokes");
        assert!(!has(ChartElement::XAxisTitle), "radar draws no axis title");
    }

    #[test]
    fn an_unnamed_series_is_named_the_way_the_renderer_names_it() {
        let mut chart = Chart::default();
        chart.series.push(gridcraft_engine::model::Series::default());
        chart.series.push(gridcraft_engine::model::Series { name: Some("Sales".into()), ..Default::default() });
        assert_eq!(fallback_series_names(&chart), vec!["Series1".to_string(), "Sales".to_string()]);
        assert!(!title_is_rendered(&chart, &fallback_series_names(&chart)), "two series without a title draw none");
        chart.series.truncate(1);
        assert!(title_is_rendered(&chart, &fallback_series_names(&chart)), "one unnamed series still draws its generated name");
    }
}
