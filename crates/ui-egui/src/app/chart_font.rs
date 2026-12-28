//! Route Home font commands to the selected chart text role.

use super::{Json, SheetApp, json};

/// Sets the properties `text` defines over `style`, the same merge the renderer applies when it
/// overlays a label formatting block on the role.
fn overlay_text(style: &mut gridcraft_engine::model::ChartTextFormat, text: &gridcraft_engine::model::ChartTextFormat) {
    style.name = text.name.clone().or_else(|| style.name.clone());
    style.size = text.size.or(style.size);
    style.color = text.color.or(style.color);
    if text.gradient.is_some() {
        style.gradient = text.gradient.clone();
    }
    if text.pattern.is_some() {
        style.pattern = text.pattern.clone();
    }
    if text.picture.is_some() {
        style.picture = text.picture.clone();
    }
    style.bold = text.bold.or(style.bold);
    style.italic = text.italic.or(style.italic);
    style.caps = text.caps.or(style.caps);
    if !text.effects.is_default() {
        style.effects = text.effects.clone();
    }
}

/// The text style Home's font controls read for `role`: the role's inherited style, with the
/// chart-wide data-label block overlaid for `data_labels` (the renderer paints that block over
/// the role, so its size, colour and weight are what the user sees).
fn chart_font_style(format: &gridcraft_engine::model::ChartFormat, role: &str) -> gridcraft_engine::model::ChartTextFormat {
    let mut style = format.text_style(role);
    if role == "data_labels"
        && let Some(options) = format.data_label_options.as_ref()
    {
        overlay_text(&mut style, &options.text);
    }
    style
}

impl SheetApp {
    fn chart_font_target(&self) -> Option<(u32, &'static str)> {
        use crate::chartview::ChartElement;
        let id = self.selected_chart()?;
        self.session.active()?.wb.active()?.charts.iter().find(|c| c.id == id)?;
        let element = self.chart_context.as_ref().map(|ctx| crate::chartview::selected_element(ctx, id)).unwrap_or_default();
        Some((
            id,
            match element {
                ChartElement::Title => "title",
                ChartElement::XAxis => "x_axis",
                ChartElement::YAxis => "y_axis",
                ChartElement::XAxisTitle => "x_axis_title",
                ChartElement::YAxisTitle => "y_axis_title",
                ChartElement::Legend => "legend",
                ChartElement::Series(_) | ChartElement::DataLabels => "data_labels",
                ChartElement::TrendlineText => "trendline",
                _ => "chart",
            },
        ))
    }

    /// The rendered default size for a chart text role, shared with Home's size controls.
    fn chart_font_default_size(role: &str) -> f32 {
        match role {
            "title" => 14.0,
            "x_axis_title" | "y_axis_title" => 10.0,
            _ => 9.0,
        }
    }

    pub(crate) fn selected_chart_font(&self) -> Option<gridcraft_engine::model::ChartTextFormat> {
        let (id, role) = self.chart_font_target()?;
        let doc = self.session.active()?;
        let chart = doc.wb.active()?.charts.iter().find(|c| c.id == id)?;
        let mut style = chart_font_style(&chart.format, role);
        style.size.get_or_insert(Self::chart_font_default_size(role));
        style.name.get_or_insert(doc.wb.theme.minor_font.clone());
        Some(style)
    }

    pub(super) fn format_chart_font(&mut self, command: &str, p: &Json) -> Option<Result<Json, String>> {
        if !matches!(
            command,
            "home.fontName"
                | "home.fontSize"
                | "home.fontColor"
                | "home.bold"
                | "home.italic"
                | "home.underline"
                | "home.strikethrough"
                | "home.increaseFontSize"
                | "home.decreaseFontSize"
        ) {
            return None;
        }
        if ["range", "cell", "sheet"].iter().any(|key| p.get(*key).is_some_and(|value| !value.is_null())) {
            return None;
        }
        let (id, role) = self.chart_font_target()?;
        let theme = self.session.active()?.wb.theme.clone();
        let chart = self.session.active()?.wb.active()?.charts.iter().find(|c| c.id == id)?;
        let mut format = chart.format.clone();
        // The effective style: for data labels the renderer overlays `data_label_options.text`
        // on the role, so toggling bold or stepping the size must start from that value.
        let current = chart_font_style(&format, role);
        let style = format.text.entry(role.into()).or_default();
        match command {
            "home.fontName" => style.name = p["name"].as_str().map(str::to_string),
            "home.fontSize" => {
                let Some(n) = p["size"].as_f64() else {
                    return Some(Err("Missing chart font size".into()));
                };
                if !n.is_finite() || n <= 0.0 {
                    return Some(Err("Chart font size must be a finite positive number".into()));
                }
                style.size = Some(n.clamp(1.0, 144.0) as f32);
            }
            "home.fontColor" => {
                use gridcraft_engine::model::Color;
                let resolved = match p.get("color") {
                    None | Some(Json::Null) => Some(None),
                    Some(Json::String(s))
                        if s.eq_ignore_ascii_case("auto") || s.eq_ignore_ascii_case("automatic") || s.eq_ignore_ascii_case("none") =>
                    {
                        Some(None)
                    }
                    Some(Json::String(s)) => Color::from_hex(s).and_then(|c| c.resolve(&theme)).map(|rgb| Some([rgb[0], rgb[1], rgb[2], 255])),
                    Some(Json::Object(o)) => o.get("theme").and_then(Json::as_u64).map(|theme_index| {
                        let tint = o.get("tint").and_then(Json::as_f64).unwrap_or(0.0);
                        Color::Theme(theme_index.min(11) as u8, (tint.clamp(-1.0, 1.0) * 1000.0) as i16)
                            .resolve(&theme)
                            .map(|rgb| Some([rgb[0], rgb[1], rgb[2], 255]))
                    })?,
                    _ => None,
                };
                let Some(color) = resolved else {
                    return Some(Err("Invalid chart font color".into()));
                };
                style.color = color;
                // An explicit colour is a local Solid fill: it suppresses an inherited
                // chart-wide picture as well as a previous No Fill; Automatic restores
                // inheritance.
                match color {
                    Some(_) => {
                        style.fill_choice = Some(gridcraft_engine::model::ChartTextFill::Solid);
                        style.gradient = None;
                        style.pattern = None;
                        style.picture = None;
                    }
                    None => {
                        style.fill_choice = None;
                        style.gradient = None;
                        style.pattern = None;
                        style.picture = None;
                    }
                }
            }
            "home.bold" => style.bold = Some(p["on"].as_bool().unwrap_or(!current.bold.unwrap_or(false))),
            "home.italic" => style.italic = Some(p["on"].as_bool().unwrap_or(!current.italic.unwrap_or(false))),
            "home.increaseFontSize" | "home.decreaseFontSize" => {
                style.size = Some(
                    (current.size.unwrap_or(Self::chart_font_default_size(role)) + if command == "home.increaseFontSize" { 1.0 } else { -1.0 })
                        .clamp(1.0, 144.0),
                )
            }
            _ => return Some(Err("This text decoration is not supported for charts yet.".into())),
        }
        // The renderer overlays `data_label_options.text` on the role: update the option that
        // owns the property, or the visible labels would keep the old value.
        if role == "data_labels"
            && let Some(options) = format.data_label_options.as_mut()
        {
            match command {
                "home.fontName" => options.text.name = style.name.clone(),
                "home.fontSize" | "home.increaseFontSize" | "home.decreaseFontSize" => options.text.size = style.size,
                "home.fontColor" => {
                    options.text.color = style.color;
                    options.text.fill_choice = style.fill_choice;
                    // Automatic clears label-owned competing fills too, or the renderer would
                    // reapply the label block's picture over the role.
                    options.text.gradient = None;
                    options.text.pattern = None;
                    options.text.picture = None;
                }
                "home.bold" => options.text.bold = style.bold,
                "home.italic" => options.text.italic = style.italic,
                _ => {}
            }
        }
        Some(self.run_command("chart.set", json!({"chart":id,"format":format})))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_engine::model::{ChartDataLabels, ChartFormat, ChartTextFormat};

    #[test]
    fn the_data_label_font_reads_the_label_block_over_the_role() {
        let mut format = ChartFormat::default();
        format.text.insert("data_labels".into(), ChartTextFormat { size: Some(12.0), ..Default::default() });
        format.data_label_options =
            Some(ChartDataLabels { text: ChartTextFormat { size: Some(20.0), bold: Some(true), ..Default::default() }, ..Default::default() });
        let style = chart_font_style(&format, "data_labels");
        assert_eq!(style.size, Some(20.0), "the label-owned size is what Home shows and steps from");
        assert_eq!(style.bold, Some(true));
        assert_eq!(chart_font_style(&format, "title").size, None, "other roles keep the chart inheritance");
    }
}
