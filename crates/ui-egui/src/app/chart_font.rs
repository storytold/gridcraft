//! Route Home font commands to the selected chart text role.

use super::{Json, SheetApp, json};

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
        let mut style = chart.format.text_style(role);
        // The renderer overlays `data_label_options.text` on the `data_labels` role, so the
        // ribbon must show that overlay rather than the role alone.
        if role == "data_labels"
            && let Some(options) = chart.format.data_label_options.as_ref()
        {
            style.name = options.text.name.clone().or(style.name);
            style.size = options.text.size.or(style.size);
            style.bold = options.text.bold.or(style.bold);
            style.italic = options.text.italic.or(style.italic);
            style.color = options.text.color.or(style.color);
        }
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
        let chart = self.session.active()?.wb.active()?.charts.iter().find(|c| c.id == id)?;
        let mut format = chart.format.clone();
        let mut current = format.text_style(role);
        // The renderer overlays `data_label_options.text` on the role, so the displayed size,
        // weight and family of a Home step come from the overlay when it sets them.
        if role == "data_labels"
            && let Some(options) = format.data_label_options.as_ref()
        {
            current.name = options.text.name.clone().or(current.name);
            current.size = options.text.size.or(current.size);
            current.bold = options.text.bold.or(current.bold);
            current.italic = options.text.italic.or(current.italic);
            current.color = options.text.color.or(current.color);
        }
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
                // Accept the same colour forms the engine's `home.fontColor` parses: hex, the
                // "auto"/"none" sentinel, or a {theme, tint} object resolved in this workbook.
                let parsed = match p.get("color") {
                    None | Some(Json::Null) => Some(gridcraft_engine::model::Color::Auto),
                    Some(Json::String(s))
                        if s.eq_ignore_ascii_case("auto") || s.eq_ignore_ascii_case("automatic") || s.eq_ignore_ascii_case("none") =>
                    {
                        Some(gridcraft_engine::model::Color::Auto)
                    }
                    Some(Json::String(s)) => gridcraft_engine::model::Color::from_hex(s),
                    Some(Json::Object(o)) => {
                        let theme = o.get("theme").and_then(Json::as_u64).map(|theme| theme.min(11) as u8);
                        let tint = o.get("tint").and_then(Json::as_f64).unwrap_or(0.0);
                        theme.map(|theme| gridcraft_engine::model::Color::Theme(theme.min(11), (tint.clamp(-1.0, 1.0) * 1000.0) as i16))
                    }
                    _ => None,
                };
                let Some(color) = parsed else {
                    return Some(Err("Invalid chart font color".into()));
                };
                let theme = self.session.active()?.wb.theme.clone();
                let resolved = color.resolve(&theme).map(|rgb| [rgb[0], rgb[1], rgb[2], 255]);
                if resolved.is_some() {
                    // The fill is one property: an explicit colour must show, so the role's own
                    // gradient/pattern/picture (which all outrank `color`) are dropped. "auto"
                    // only clears the colour and leaves a decorative fill alone.
                    style.gradient = None;
                    style.pattern = None;
                    style.picture = None;
                }
                style.color = resolved;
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
        // The renderer overlays `data_label_options.text` on the `data_labels` role, so a Home
        // edit made while that block exists must land in the block as well.
        if role == "data_labels"
            && let Some(role_style) = format.text.get("data_labels").cloned()
            && let Some(options) = format.data_label_options.as_mut()
        {
            match command {
                "home.fontName" => options.text.name = role_style.name,
                "home.fontSize" | "home.increaseFontSize" | "home.decreaseFontSize" => options.text.size = role_style.size,
                "home.fontColor" => {
                    options.text.color = role_style.color;
                    if role_style.color.is_some() {
                        options.text.gradient = None;
                        options.text.pattern = None;
                        options.text.picture = None;
                    }
                }
                "home.bold" => options.text.bold = role_style.bold,
                "home.italic" => options.text.italic = role_style.italic,
                _ => {}
            }
        }
        Some(self.run_command("chart.set", json!({"chart":id,"format":format})))
    }
}
