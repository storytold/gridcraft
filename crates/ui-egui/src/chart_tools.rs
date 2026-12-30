//! Chart tools facade: shared selection snapshot and stable crate-level entry points.
use crate::SheetApp;
use crate::chartview::ChartElement;
use gridcraft_engine::model::{Chart, ChartFormat, ChartKind, ChartPointLabels, ChartSeriesFormat, ChartSurface, ChartTextFormat, LegendPos};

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
    app.session.active().map(|d| gridcraft_chart::series_names(&d.wb, d.wb.active_sheet(), chart)).unwrap_or_default()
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

/// Clears only the series-local surface properties whose chart-wide value changed.
fn clear_changed_surface(old: &ChartSurface, new: &ChartSurface, local: &mut ChartSurface) {
    // The fill family is one choice: changing any member must clear the whole local family.
    if old.fill != new.fill || old.gradient != new.gradient || old.pattern != new.pattern || old.picture != new.picture {
        local.fill = None;
        local.gradient = None;
        local.pattern = None;
        local.picture = None;
    }
    if old.border != new.border {
        local.border = None;
    }
    if old.border_width != new.border_width {
        local.border_width = None;
    }
    // A point-level explicit "No Effects" is a complete choice; clear any inherited local
    // effects that would mask it, while an unrelated chart-wide edit still only clears fields.
    if (old.effects != new.effects || old.effects_explicit != new.effects_explicit) && new.effects_explicit && new.effects.is_default() {
        local.effects = Default::default();
        local.effects_explicit = true;
    } else if local.effects_explicit {
        // A chart-wide effect edit cannot be merged into an explicit local list; drop the local
        // choice so the new group effect reaches the point.
        if old.effects != new.effects && !new.effects.is_default() {
            local.effects = Default::default();
            local.effects_explicit = false;
        }
    } else {
        if old.effects.blur != new.effects.blur {
            local.effects.blur = None;
        }
        if old.effects.outer_shadow != new.effects.outer_shadow {
            local.effects.outer_shadow = None;
        }
        if old.effects.inner_shadow != new.effects.inner_shadow {
            local.effects.inner_shadow = None;
        }
        if old.effects.glow != new.effects.glow {
            local.effects.glow = None;
        }
        if old.effects.soft_edge != new.effects.soft_edge {
            local.effects.soft_edge = None;
        }
        if old.effects.reflection != new.effects.reflection {
            local.effects.reflection = None;
        }
    }
}

/// Clears only the series-local text properties whose chart-wide value changed.
fn clear_changed_text(old: &ChartTextFormat, new: &ChartTextFormat, local: &mut ChartTextFormat) {
    if old.name != new.name {
        local.name = None;
    }
    if old.size != new.size {
        local.size = None;
    }
    // The text fill family is one choice: changing any member clears the whole local family.
    if old.color != new.color || old.gradient != new.gradient || old.pattern != new.pattern || old.picture != new.picture {
        local.color = None;
        local.gradient = None;
        local.pattern = None;
        local.picture = None;
    }
    if old.bold != new.bold {
        local.bold = None;
    }
    if old.italic != new.italic {
        local.italic = None;
    }
    if old.caps != new.caps {
        local.caps = None;
    }
    // A point-level explicit "No Effects" wins over an inherited local effect list.
    if (old.effects != new.effects || old.effects_explicit != new.effects_explicit) && new.effects_explicit && new.effects.is_default() {
        local.effects = Default::default();
        local.effects_explicit = true;
    } else if local.effects_explicit {
        // A chart-wide effect edit cannot be merged into an explicit local list; drop the local
        // choice so the new group effect reaches the point.
        if old.effects != new.effects && !new.effects.is_default() {
            local.effects = Default::default();
            local.effects_explicit = false;
        }
    } else {
        if old.effects.blur != new.effects.blur {
            local.effects.blur = None;
        }
        if old.effects.outer_shadow != new.effects.outer_shadow {
            local.effects.outer_shadow = None;
        }
        if old.effects.inner_shadow != new.effects.inner_shadow {
            local.effects.inner_shadow = None;
        }
        if old.effects.glow != new.effects.glow {
            local.effects.glow = None;
        }
        if old.effects.soft_edge != new.effects.soft_edge {
            local.effects.soft_edge = None;
        }
        if old.effects.reflection != new.effects.reflection {
            local.effects.reflection = None;
        }
    }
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
                clear_changed_surface(&old.fill, &point.fill, &mut local.fill);
            }
            if old.text != point.text {
                clear_changed_text(&old.text, &point.text, &mut local.text);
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
            format.border_width = None;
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
            format.text.remove("x_axis");
        }
        ChartElement::YAxis => {
            format.y_axis.line = Default::default();
            format.y_axis.tick_line = Default::default();
            format.text.remove("y_axis");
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

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_engine::model::{ChartEffects, ChartPointLabels, ChartShadow};

    #[test]
    fn data_label_text_colour_targets_the_effective_label_slot() {
        let mut format = ChartFormat { data_label_options: Some(Default::default()), ..Default::default() };
        assert!(set_text_color(&mut format, ChartElement::DataLabels, [4, 5, 6, 255]));
        assert_eq!(format.text.get("data_labels").and_then(|t| t.color), Some([4, 5, 6, 255]));
        assert_eq!(format.data_label_options.as_ref().and_then(|o| o.text.color), Some([4, 5, 6, 255]));
    }

    #[test]
    fn shape_outline_clears_and_restores_column_borders_without_touching_line_markers() {
        let element = ChartElement::Series(0);
        let mut format = ChartFormat::default();
        format.series.entry(0).or_default().border_width = Some(2.0);
        assert!(clear_line(&mut format, element, ChartKind::ColumnClustered));
        assert_eq!(format.series[&0].border_width, Some(0.0), "a column series border is cleared through its width");
        assert!(set_line(&mut format, element, [1, 2, 3, 255], ChartKind::ColumnClustered));
        assert!(format.series[&0].border_width.is_some_and(|width| width > 0.0), "outline colour restores a positive border width");
        format.series.get_mut(&0).unwrap().border_width = Some(0.0);
        assert!(set_line(&mut format, element, [4, 5, 6, 255], ChartKind::ColumnClustered));
        assert!(format.series[&0].border_width.is_some_and(|width| width > 0.0), "an explicitly zero border is restored");

        let mut line = ChartFormat::default();
        assert!(set_line(&mut line, element, [7, 8, 9, 255], ChartKind::LineMarkers));
        assert!(line.series[&0].border_width.is_none(), "a line series keeps its unset marker-border fallback");
        assert!(clear_line(&mut line, element, ChartKind::LineMarkers));
        assert!(line.series[&0].border_width.is_none(), "clearing a line outline leaves its marker-border fallback unset");
    }

    #[test]
    fn text_colour_clears_competing_text_fills() {
        let mut format = ChartFormat::default();
        let text = format.text.entry("title".to_owned()).or_default();
        text.gradient = Some(gridcraft_engine::model::ChartGradient { stops: Vec::new(), angle: Some(0.0), path: None });
        text.pattern = Some(gridcraft_engine::model::ChartPattern::default());
        assert!(set_text_color(&mut format, ChartElement::Title, [1, 2, 3, 255]));
        let text = &format.text["title"];
        assert_eq!(text.color, Some([1, 2, 3, 255]));
        assert!(text.gradient.is_none() && text.pattern.is_none() && text.picture.is_none());
    }

    #[test]
    fn choosing_no_effects_on_default_group_effects_clears_local_effects() {
        use gridcraft_engine::model::{ChartDataLabels, ChartGlow};
        // The group point already has default effects; choosing No Effects only flips the
        // explicit flag. A series-local glow must still be cleared so it cannot merge through.
        let before = ChartFormat {
            data_label_options: Some(ChartDataLabels {
                points: [(1, ChartPointLabels { text: ChartTextFormat::default(), ..Default::default() })].into_iter().collect(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut after = before.clone();
        let point = after.data_label_options.as_mut().unwrap().points.get_mut(&1).unwrap();
        point.text.effects_explicit = true;
        let glow = ChartGlow { color: Some([255, 0, 0, 255]), alpha: Some(100), radius: Some(3.0) };
        let local = after.series.entry(0).or_default();
        local.label_points.insert(
            1,
            ChartPointLabels {
                text: ChartTextFormat { effects: ChartEffects { glow: Some(glow), ..Default::default() }, ..Default::default() },
                ..Default::default()
            },
        );
        sync_series_point_labels(&before, &mut after);
        let label = after.series.get(&0).and_then(|style| style.label_points.get(&1)).expect("the local label entry survives");
        assert!(label.text.effects.is_default(), "the explicit No Effects choice clears the local glow");
        assert!(label.text.effects_explicit, "the cleared local choice stays explicit");
    }

    #[test]
    fn point_label_sync_keeps_unrelated_series_local_properties() {
        let mut before = ChartFormat::default();
        let shadow = ChartShadow { color: Some([0, 0, 0, 128]), blur: Some(2.0), ..Default::default() };
        before.data_label_options = Some(gridcraft_engine::model::ChartDataLabels {
            points: [(
                1,
                ChartPointLabels {
                    text: ChartTextFormat {
                        effects: ChartEffects { outer_shadow: Some(shadow.clone()), ..Default::default() },
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        });
        let mut after = before.clone();
        let group = &mut after.data_label_options.as_mut().unwrap().points.get_mut(&1).unwrap();
        group.text.effects.outer_shadow = Some(ChartShadow { color: Some([0, 0, 0, 255]), ..Default::default() });
        let local = after.series.entry(0).or_default();
        local.label_points.insert(
            1,
            ChartPointLabels {
                fill: ChartSurface {
                    fill: Some([255, 0, 0, 255]),
                    border: Some([0, 0, 0, 255]),
                    effects: ChartEffects { inner_shadow: Some(shadow.clone()), ..Default::default() },
                    ..Default::default()
                },
                text: ChartTextFormat { size: Some(14.0), bold: Some(true), ..Default::default() },
                ..Default::default()
            },
        );
        sync_series_point_labels(&before, &mut after);
        let local = after.series.get(&0).expect("the local label keeps its untouched properties");
        let label = local.label_points.get(&1).expect("the local label survives");
        assert_eq!(label.fill.fill, Some([255, 0, 0, 255]), "the local fill survives an effect edit");
        assert_eq!(label.fill.border, Some([0, 0, 0, 255]), "the local border survives an effect edit");
        assert!(label.fill.effects.inner_shadow.is_some(), "an unrelated local effect survives");
        assert_eq!(label.text.size, Some(14.0), "the local font size survives an effect edit");
        assert_eq!(label.text.bold, Some(true), "the local bold setting survives an effect edit");
    }
}

/// Whether the element's fill is represented in `ChartFormat`.
#[allow(clippy::items_after_test_module)]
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
        ChartElement::Series(i) if i < 256 => {
            let series = format.series.entry(i).or_default();
            series.fill_color = Some(color);
            series.gradient = None;
            series.pattern = None;
            series.picture = None;
        }
        _ => return false,
    }
    true
}

/// Restores a visible stroke width after No Outline (`0.0`) or an unset width.
fn positive_width(width: &mut Option<f32>, default: f32) {
    if width.is_none_or(|value| value <= 0.0) {
        *width = Some(default);
    }
}
/// Whether a series of `kind` draws its outline through `border_width` (bars, areas, slices)
/// rather than using it only as the fallback for line-series marker borders.
fn series_outline_uses_border_width(kind: ChartKind) -> bool {
    !matches!(
        kind,
        ChartKind::Line
            | ChartKind::LineMarkers
            | ChartKind::LineStacked
            | ChartKind::LineStacked100
            | ChartKind::LineStacked100Markers
            | ChartKind::Scatter
            | ChartKind::ScatterLines
            | ChartKind::Bubble
            | ChartKind::Radar
            | ChartKind::Stock
    )
}

/// Sets the selected element's outline colour; returns whether the element has a modelled outline.
pub(crate) fn set_line(format: &mut ChartFormat, element: ChartElement, color: [u8; 4], kind: ChartKind) -> bool {
    match element {
        ChartElement::ChartArea => {
            format.chart_area.border = Some(color);
            positive_width(&mut format.chart_area.border_width, 1.0);
        }
        ChartElement::PlotArea => {
            format.plot_area.border = Some(color);
            positive_width(&mut format.plot_area.border_width, 1.0);
        }
        ChartElement::Series(i) if i < 256 => {
            let series = format.series.entry(i).or_default();
            series.line_color = Some(color);
            positive_width(&mut series.line_width, 2.25);
            series.no_line = false;
            if series_outline_uses_border_width(kind) {
                positive_width(&mut series.border_width, 1.0);
            }
        }
        ChartElement::XAxis => {
            format.x_axis.line.color = Some(color);
            positive_width(&mut format.x_axis.line.width, 1.0);
        }
        ChartElement::YAxis => {
            format.y_axis.line.color = Some(color);
            positive_width(&mut format.y_axis.line.width, 1.0);
        }
        ChartElement::Gridlines => {
            format.horizontal_gridline.color = Some(color);
            positive_width(&mut format.horizontal_gridline.width, 1.0);
            format.vertical_gridline.color = Some(color);
            positive_width(&mut format.vertical_gridline.width, 1.0);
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
        ChartElement::Series(i) if i < 256 => {
            let series = format.series.entry(i).or_default();
            series.no_line = true;
            series.line_color = None;
            if series_outline_uses_border_width(kind) {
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
        _ => return false,
    }
    true
}

/// Sets the selected element's text colour; returns whether the element has modelled text.
pub(crate) fn set_text_color(format: &mut ChartFormat, element: ChartElement, color: [u8; 4]) -> bool {
    let Some(role) = text_role(element) else { return false };
    let text = format.text.entry(role.into()).or_default();
    text.color = Some(color);
    // A solid colour replaces any gradient, pattern or picture fill that would override it.
    text.gradient = None;
    text.pattern = None;
    text.picture = None;
    if element == ChartElement::DataLabels
        && let Some(options) = &mut format.data_label_options
    {
        // The chart-wide label options override the `data_labels` role, so colour the effective
        // slot too; point overrides stay untouched.
        options.text.color = Some(color);
        options.text.gradient = None;
        options.text.pattern = None;
        options.text.picture = None;
    }
    true
}

/// Chart elements offered by Current Selection, in the keyboard-navigation order.
pub(crate) fn element_choices(chart: &Chart, names: &[String], translate: impl Fn(&str) -> String) -> Vec<(ChartElement, String)> {
    let mut choices = vec![
        (ChartElement::ChartArea, translate(ChartElement::ChartArea.label())),
        (ChartElement::PlotArea, translate(ChartElement::PlotArea.label())),
    ];
    let explicit_title = chart.title.as_deref().is_some_and(|title| !title.is_empty());
    let derived_title = chart.title.is_none() && chart.series.len() == 1 && names.first().is_some_and(|name| !name.is_empty());
    if explicit_title || derived_title {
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
