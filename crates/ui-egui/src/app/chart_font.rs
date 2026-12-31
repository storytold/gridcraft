//! Route Home font commands to the selected chart text role.

use super::{Json, SheetApp, json};

impl SheetApp {
    /// The target's chart id, text role, and whether it edits chart-wide data labels. Data labels
    /// edit `data_label_options.text` (the slot the renderer applies over the role). An
    /// invalidated series selection is an error so a font command cannot silently retarget the
    /// surviving series or fall through to the cells.
    fn chart_font_target(&self) -> std::result::Result<Option<(u32, &'static str, bool)>, String> {
        use crate::chartview::ChartElement;
        let Some(id) = self.selected_chart() else { return Ok(None) };
        let Some(chart) = self.session.active().and_then(|d| d.wb.active()).and_then(|sh| sh.charts.iter().find(|c| c.id == id)) else {
            return Ok(None);
        };
        let element = self.chart_context.as_ref().map(|ctx| crate::chartview::selected_element(ctx, id)).unwrap_or_default();
        let (role, data_labels) = match element {
            ChartElement::Title => ("title", false),
            ChartElement::XAxis => ("x_axis", false),
            ChartElement::YAxis => ("y_axis", false),
            ChartElement::XAxisTitle => ("x_axis_title", false),
            ChartElement::YAxisTitle => ("y_axis_title", false),
            ChartElement::Legend => ("legend", false),
            ChartElement::DataLabels => ("data_labels", true),
            ChartElement::Series(i) if i < chart.series.len() => ("data_labels", true),
            ChartElement::Series(_) => return Err("The selected chart series is no longer available".into()),
            ChartElement::TrendlineText => ("trendline", false),
            _ => ("chart", false),
        };
        Ok(Some((id, role, data_labels)))
    }

    /// The rendered default size for a chart text role, shared with Home's size controls.
    fn chart_font_default_size(role: &str, height: f32) -> f32 {
        match role {
            "title" => 14.0f32.min(height * 0.12).max(4.0),
            "x_axis_title" | "y_axis_title" => 10.0,
            _ => 9.0,
        }
    }

    pub(crate) fn selected_chart_font(&self) -> Option<gridcraft_engine::model::ChartTextFormat> {
        let (id, role, data_labels) = self.chart_font_target().ok().flatten()?;
        let doc = self.session.active()?;
        let chart = doc.wb.active()?.charts.iter().find(|c| c.id == id)?;
        let mut style = if data_labels { chart.format.data_label_style() } else { chart.format.text_style(role) };
        style.size.get_or_insert(Self::chart_font_default_size(role, chart.anchor.height));
        style.name.get_or_insert_with(|| gridcraft_engine::model::DEFAULT_FONT.to_string());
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
        let (id, role, data_labels) = match self.chart_font_target() {
            Ok(Some(target)) => target,
            Ok(None) => return None,
            Err(error) => return Some(Err(error)),
        };
        let doc = self.session.active()?;
        let theme = doc.wb.theme.clone();
        let chart = doc.wb.active()?.charts.iter().find(|c| c.id == id)?;
        let mut format = chart.format.clone();
        let current = if data_labels { format.data_label_style() } else { format.text_style(role) };
        let style =
            if data_labels { &mut format.data_label_options.get_or_insert_default().text } else { format.text.entry(role.into()).or_default() };
        let mut clear_label_role_color = false;
        match command {
            "home.fontName" => {
                let Some(name) = p["name"].as_str() else { return Some(Err("Chart font name must be a string".into())) };
                style.name = Some(name.to_string());
            }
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
                let parsed = match p.get("color")? {
                    Json::String(s) if s.eq_ignore_ascii_case("auto") || s.eq_ignore_ascii_case("automatic") || s.eq_ignore_ascii_case("none") => {
                        Some(None)
                    }
                    Json::String(s) => Color::from_hex(s).map(Some),
                    Json::Object(o) => {
                        let theme_index = o.get("theme")?.as_u64()? as u8;
                        let tint = o.get("tint").and_then(Json::as_f64).unwrap_or(0.0);
                        Some(Some(Color::Theme(theme_index.min(11), (tint.clamp(-1.0, 1.0) * 1000.0) as i16)))
                    }
                    _ => None,
                };
                let Some(color) = parsed else { return Some(Err("Invalid chart font color".into())) };
                style.color = if let Some(color) = color {
                    let Some(rgb) = color.resolve(&theme) else { return Some(Err("Invalid chart font color".into())) };
                    style.gradient = None;
                    style.pattern = None;
                    style.picture = None;
                    Some([rgb[0], rgb[1], rgb[2], 255])
                } else {
                    clear_label_role_color = data_labels;
                    None
                };
            }
            "home.bold" => style.bold = Some(p["on"].as_bool().unwrap_or(!current.bold.unwrap_or(false))),
            "home.italic" => style.italic = Some(p["on"].as_bool().unwrap_or(!current.italic.unwrap_or(false))),
            "home.increaseFontSize" | "home.decreaseFontSize" => {
                style.size = Some(
                    (current.size.unwrap_or(Self::chart_font_default_size(role, chart.anchor.height))
                        + if command == "home.increaseFontSize" { 1.0 } else { -1.0 })
                    .clamp(1.0, 144.0),
                )
            }
            _ => return Some(Err("This text decoration is not supported for charts yet.".into())),
        }
        // Automatic clears the explicit chart-wide data-label colour in both slots: the renderer
        // merges the options over the role, so a role colour would override Automatic. Point
        // overrides live elsewhere and are preserved.
        if clear_label_role_color && let Some(role_style) = format.text.get_mut("data_labels") {
            role_style.color = None;
        }
        Some(self.run_command("chart.set", json!({"chart":id,"format":format})))
    }
}
