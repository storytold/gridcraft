//! Right-hand task panes: Comments, Watch Window, Selection Pane, Format Chart.

use egui::{Color32, ComboBox, Ui, vec2};
use serde_json::{Value as Json, json};

use gridcraft_engine::ChartLifetime;
use gridcraft_engine::model::{
    ChartBlur, ChartEffects, ChartGlow, ChartGradient, ChartGradientPath, ChartGradientStop, ChartPattern, ChartPictureFill, ChartReflection,
    ChartShadow, ChartSoftEdge, ChartTile, ObjKind, ObjRef, PATTERN_PRESETS,
};

use crate::SheetApp;
use crate::theme::{self, Tokens};

/// The most per-point overrides a selector offers: point maps now use `u32` keys and the chart
/// renderer supports up to `MAX_POINTS` points per series.
const MAX_POINT_SELECTOR: usize = 100_000;

/// The number of points a selector may offer, bounded by the `u16` point-override keys.
fn point_selector_count(values: usize) -> usize {
    values.min(MAX_POINT_SELECTOR)
}

/// A bounded point number beside the virtualized point list, so every supported point stays
/// reachable by keyboard even when its row is outside the viewport. Zero means "All".
fn point_number_field(ui: &mut Ui, picked: &mut usize, count: usize) {
    let mut number = *picked as f64;
    let response = ui.add(egui::DragValue::new(&mut number).range(0.0..=count as f64).speed(1.0).min_decimals(0).max_decimals(0));
    if response.changed() {
        *picked = number.round().clamp(0.0, count as f64) as usize;
    }
    response.on_hover_text(crate::widgets::tr(ui, "Point number (0 = All)"));
}

/// Series appearance and trendline controls within the selected element's existing UI scope.
fn chart_series_controls(
    app: &mut SheetApp,
    ui: &mut Ui,
    chart: &gridcraft_engine::model::Chart,
    i: usize,
    page: u8,
    format: &mut gridcraft_engine::model::ChartFormat,
) -> bool {
    use gridcraft_engine::model::ChartKind;
    let id = chart.id;
    let mut changed = false;
    let colors = app.session.active().map(|d| d.wb.theme.colors).unwrap_or_default();
    // The resolved series gives its point count; the selector offers the series itself or one point.
    let point_count = if page == 0 {
        point_selector_count(
            app.session
                .active()
                .map(|d| gridcraft_chart::resolve(&d.wb, d.wb.active_sheet(), chart).series.get(i).map(|series| series.values.len()).unwrap_or(0))
                .unwrap_or(0),
        )
    } else {
        0
    };
    let mut point = 0usize;
    if page == 0 && point_count > 0 {
        // 0 is the series ("All"); n addresses point n. The choice persists between frames.
        let key = ui.scope_id().with(("chart_series_point", id, i));
        let mut picked = ui.ctx().data_mut(|d| d.get_temp::<usize>(key)).unwrap_or(0);
        if picked > point_count {
            picked = 0;
        }
        ui.horizontal(|ui| {
            ui.label(crate::widgets::tr(ui, "Point"));
            ComboBox::from_id_salt(("chart_series_point", id, i))
                .selected_text(if picked == 0 { crate::widgets::tr(ui, "All").to_string() } else { format!("Point {picked}") })
                .show_ui(ui, |ui| {
                    let row_h = ui.spacing().interact_size.y.max(16.0);
                    egui::ScrollArea::vertical().id_salt(("chart_series_point_rows", id, i)).max_height(row_h * 10.0).show_rows(
                        ui,
                        row_h,
                        point_count + 1,
                        |ui, rows| {
                            for row in rows {
                                if row == 0 {
                                    ui.selectable_value(&mut picked, 0, crate::widgets::tr(ui, "All"));
                                } else {
                                    ui.selectable_value(&mut picked, row, format!("Point {row}"));
                                }
                            }
                        },
                    );
                });
            point_number_field(ui, &mut picked, point_count);
        });
        point = picked;
        ui.ctx().data_mut(|d| d.insert_temp(key, picked));
    }
    if page == 0 && (point == 0 || matches!(chart.kind, ChartKind::Radar | ChartKind::Histogram)) {
        ui.menu_button(crate::widgets::tr(ui, "Series Color…"), |ui| {
            if let Some(color) = crate::widgets::color_palette(ui, &colors, crate::widgets::tr(ui, "Automatic")) {
                app.run_or_alert("chart.formatSelection", json!({"chart":id,"series":i,"color":if color=="none" {Json::Null}else{json!(color)}}));
                ui.close();
            }
        });
    }

    // Radar and histogram renderers use the series colour but not the Cartesian fill controls.
    if matches!(chart.kind, ChartKind::Radar | ChartKind::Histogram) {
        return changed;
    }

    // Format the series as the renderer draws it: in a combo chart the column series take fill
    // controls while the line series keep line controls.
    let kind = chart.series_kind(i);
    let lines = matches!(
        kind,
        ChartKind::Scatter
            | ChartKind::ScatterLines
            | ChartKind::Line
            | ChartKind::LineMarkers
            | ChartKind::LineStacked
            | ChartKind::LineStacked100
            | ChartKind::LineStacked100Markers
    );
    if page == 0 && point > 0 {
        changed |= chart_point_controls(ui, format, i, point, lines);
    } else if page == 0 && lines {
        let spec = format.series.entry(i).or_default();
        let marker_id = ui.scope_id().with("line_or_marker");
        let mut marker = ui.ctx().data_mut(|d| d.get_temp::<bool>(marker_id)).unwrap_or(false);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut marker, false, crate::widgets::tr(ui, "Chart|Line"));
            ui.selectable_value(&mut marker, true, crate::widgets::tr(ui, "Marker"));
        });
        ui.ctx().data_mut(|d| d.insert_temp(marker_id, marker));
        if !marker {
            chart_section(ui, "Chart|Line", |ui| {
                let mut visible =
                    !spec.no_line && spec.line_width.is_none_or(|w| w > 0.0) && (kind != ChartKind::Scatter || spec.line_width.is_some());
                if ui.checkbox(&mut visible, crate::widgets::tr(ui, "Show Line")).changed() {
                    spec.no_line = !visible;
                    if visible && spec.line_width.is_none_or(|w| w <= 0.0) {
                        spec.line_width = Some(2.25);
                    }
                    changed = true;
                }
                changed |= chart_number_f32_default(ui, "Line Width (pt)", &mut spec.line_width, 2.25);
                changed |= ui.checkbox(&mut spec.dashed, crate::widgets::tr(ui, "Dashed Line")).changed();
                let mut smooth = spec.smooth.unwrap_or_else(|| chart.series.get(i).is_some_and(|s| s.smooth));
                if ui.checkbox(&mut smooth, crate::widgets::tr(ui, "Smoothed Line")).changed() {
                    spec.smooth = Some(smooth);
                    changed = true;
                }
                changed |= chart_color(ui, "Line Color & Transparency", &mut spec.line_color);
            });
        } else {
            chart_section(ui, "Marker Options", |ui| {
                changed |= chart_marker_picker(ui, "marker_type", &mut spec.marker);
                changed |= chart_number_f32(ui, "Marker Size (2–72 pt)", &mut spec.marker_size);
            });
            chart_section(ui, "Chart Fill|Fill", |ui| {
                changed |= ui.checkbox(&mut spec.marker_no_fill, crate::widgets::tr(ui, "No Fill Marker")).changed();
                changed |= chart_color(ui, "Marker Fill", &mut spec.marker_fill);
            });
            chart_section(ui, "Chart|Border", |ui| {
                changed |= chart_color(ui, "Marker Border Color", &mut spec.marker_border_color);
                changed |= chart_number_f32(ui, "Marker Border Width (pt)", &mut spec.marker_border_width);
            });
        }
    }
    if page == 0 && point == 0 && !lines && kind != ChartKind::Bubble {
        let spec = format.series.entry(i).or_default();
        chart_section(ui, "Chart Fill|Fill", |ui| {
            let mut fields =
                FillFields { solid: &mut spec.fill_color, gradient: &mut spec.gradient, pattern: &mut spec.pattern, picture: &mut spec.picture };
            changed |= chart_fill_gradient(app, ui, &PictureSlot { chart: id, target: PictureTarget::Series(i) }, &mut fields);
        });
        chart_section(ui, "Chart|Border", |ui| {
            changed |= chart_number_f32(ui, "Border Width (pt)", &mut spec.border_width);
        });
    }
    if page == 1 {
        if matches!(
            chart.kind,
            ChartKind::ColumnClustered
                | ChartKind::ColumnStacked
                | ChartKind::ColumnStacked100
                | ChartKind::BarClustered
                | ChartKind::BarStacked
                | ChartKind::BarStacked100
        ) {
            chart_section(ui, "Series Options", |ui| {
                changed |= chart_number_f32(ui, "Gap Width (0–500%)", &mut format.gap_width);
                changed |= chart_number_f32(ui, "Series Overlap (-100–100%)", &mut format.overlap);
            });
        }
        chart_trendline_controls(app, ui, chart, i);
    }
    changed
}

/// Fill, line and marker overrides for one point of `series`, stored in its `points` map.
///
/// The controls mirror the series ones so a point reads the same way; "Clear point formatting"
/// drops the whole override, letting the renderer fall back to the series' values.
fn chart_point_controls(ui: &mut Ui, format: &mut gridcraft_engine::model::ChartFormat, series: usize, point: usize, lines: bool) -> bool {
    let mut changed = false;
    let clear = {
        let spec = format.point_mut(series, (point - 1) as u32);
        if lines {
            chart_section(ui, "Chart Fill|Fill", |ui| {
                changed |= chart_fill(ui, &mut spec.fill_color);
            });
            chart_section(ui, "Chart|Line", |ui| {
                changed |= chart_number_f32_default(ui, "Line Width (pt)", &mut spec.line_width, 2.25);
                changed |= chart_color(ui, "Line Color & Transparency", &mut spec.line_color);
            });
            chart_section(ui, "Marker Options", |ui| {
                changed |= chart_marker_picker(ui, "point_marker_type", &mut spec.marker);
                changed |= chart_number_f32(ui, "Marker Size (2–72 pt)", &mut spec.marker_size);
            });
        } else {
            chart_section(ui, "Chart Fill|Fill", |ui| {
                if chart_fill(ui, &mut spec.fill_color) {
                    // The renderer ignores `fill_color` while a gradient or pattern is present, so
                    // choosing a fill here must replace the imported fill instead of hiding behind it.
                    spec.gradient = None;
                    spec.pattern = None;
                    changed = true;
                }
            });
        }
        ui.button(crate::widgets::tr(ui, "Clear point formatting")).clicked()
    };
    if clear {
        format.clear_point(series, (point - 1) as u32);
        changed = true;
    }
    changed
}

/// A point label flag shown with the value it inherits until it is overridden; hovering names
/// that inherited value, so an unset checkbox never reads as an explicit choice.
fn chart_point_flag(ui: &mut Ui, label: &str, value: &mut Option<bool>, inherited: bool) -> bool {
    let mut shown = value.unwrap_or(inherited);
    let response = ui.checkbox(&mut shown, crate::widgets::tr(ui, label));
    let response = if value.is_some() {
        response
    } else {
        response.on_hover_text(format!("{}: {}", crate::widgets::tr(ui, "Inherited"), crate::widgets::tr(ui, if inherited { "on" } else { "off" })))
    };
    if response.changed() {
        *value = Some(shown);
        true
    } else {
        false
    }
}

/// A committed text field whose hint shows the value the point inherits from the chart.
fn chart_point_text(ui: &mut Ui, id: egui::Id, current: &str, hint: &str, label: &str) -> Option<String> {
    let draft = id.with("draft");
    let mut text = ui.data_mut(|d| d.get_temp::<String>(draft)).unwrap_or_else(|| current.to_string());
    let r = ui.add(egui::TextEdit::singleline(&mut text).id(id).desired_width(ui.spacing().text_edit_width).hint_text(hint));
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, ui.is_enabled(), label));
    if r.lost_focus() {
        ui.data_mut(|d| d.remove::<String>(draft));
        // Leaving the field without changing it commits nothing, so an inherited value is not
        // turned into an explicit point override that would unlink the source-cell format.
        return (!crate::framework::escape_pressed(ui.ctx()) && text != current).then_some(text);
    }
    if r.has_focus() {
        ui.data_mut(|d| d.insert_temp(draft, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(draft));
    }
    None
}

/// Content and formatting overrides for one data label, stored in the chart's
/// `data_label_options.points`; "Clear point label" drops the override so the chart's own
/// label options apply again.
fn chart_data_label_point_controls(
    ui: &mut Ui,
    chart: &gridcraft_engine::model::Chart,
    options: &mut gridcraft_engine::model::ChartDataLabels,
    series: &mut std::collections::BTreeMap<usize, gridcraft_engine::model::ChartSeriesFormat>,
    point: usize,
) -> bool {
    let index = (point - 1) as u32;
    let inherited = (
        options.show_value,
        options.show_series_name,
        options.show_category_name,
        options.show_percentage,
        options.show_legend_key,
        options.position.clone(),
        options.number_format.clone(),
    );
    let mut changed = false;
    let mut clear = false;
    {
        let spec = options.points.entry(index).or_default();
        chart_section(ui, "Label Options", |ui| {
            let mut deleted = spec.delete == Some(true);
            if ui.checkbox(&mut deleted, crate::widgets::tr(ui, "Delete label")).changed() {
                spec.delete = Some(deleted);
                changed = true;
            }
            ui.label(crate::widgets::tr(ui, "The label inherits the chart's options until you change one."));
            ui.separator();
            ui.label(crate::widgets::tr(ui, "Label Contains"));
            changed |= chart_point_flag(ui, "Value", &mut spec.show_value, inherited.0);
            changed |= chart_point_flag(ui, "Series name", &mut spec.show_series_name, inherited.1);
            changed |= chart_point_flag(ui, "Category name", &mut spec.show_category_name, inherited.2);
            changed |= chart_point_flag(ui, "Percentage", &mut spec.show_percentage, inherited.3);
            changed |= chart_point_flag(ui, "Legend key", &mut spec.show_legend_key, inherited.4);
            ui.label(crate::widgets::tr(ui, "Position"));
            let inherited_label = inherited.5.as_deref().and_then(data_label_position_label).unwrap_or("Automatic");
            let selected = spec.position.as_deref().and_then(data_label_position_label).unwrap_or(inherited_label);
            ComboBox::from_id_salt(("data_label_point_position", chart.id, point)).selected_text(crate::widgets::tr(ui, selected)).show_ui(
                ui,
                |ui| {
                    let automatic = spec.position.is_none();
                    if ui.selectable_label(automatic, crate::widgets::tr(ui, "Automatic")).clicked() && !automatic {
                        spec.position = None;
                        changed = true;
                    }
                    for (value, label) in DATA_LABEL_POSITIONS {
                        let supported = data_label_position_supported(chart.kind, value);
                        let response = ui
                            .add_enabled(supported, egui::Button::selectable(spec.position.as_deref() == Some(value), crate::widgets::tr(ui, label)));
                        if !supported {
                            response.on_disabled_hover_text(crate::widgets::tr(ui, "Not supported by this chart type."));
                        } else if response.clicked() {
                            spec.position = Some(value.to_string());
                            changed = true;
                        }
                    }
                },
            );
            ui.label(crate::widgets::tr(ui, "Number Format"));
            let hint = inherited.6.clone().unwrap_or_else(|| crate::widgets::tr(ui, "Inherited from chart").to_string());
            if let Some(code) = chart_point_text(
                ui,
                ui.scope_id().with(("data_label_point_number_format", chart.id, point)),
                spec.number_format.as_deref().unwrap_or(""),
                &hint,
                crate::widgets::tr(ui, "Number Format"),
            ) {
                if code.trim().is_empty() {
                    spec.number_format = None;
                    spec.number_format_linked = false;
                } else {
                    spec.number_format = Some(code);
                    // An explicit format unlinks the point from its source cells.
                    spec.number_format_linked = false;
                }
                changed = true;
            }
            ui.small(crate::widgets::tr(ui, "Examples: 0.00; 0%; 0.00E+00."));
            ui.separator();
            clear = ui.button(crate::widgets::tr(ui, "Clear point label")).clicked();
        });
    }
    if clear {
        options.points.remove(&index);
        for style in series.values_mut() {
            style.label_points.remove(&index);
        }
        series.retain(|_, style| *style != gridcraft_engine::model::ChartSeriesFormat::default());
        changed = true;
    }
    changed
}

/// The marker-shape dropdown shared by series and point formatting.
fn chart_marker_picker(ui: &mut Ui, id_salt: &str, marker: &mut Option<String>) -> bool {
    let old = marker.clone();
    ComboBox::from_id_salt(id_salt)
        .selected_text(crate::widgets::tr(
            ui,
            match marker.as_deref() {
                None => "Automatic",
                Some("none") => "None",
                Some("circle") => "Circle",
                Some("square") => "Square",
                Some("diamond") => "Diamond",
                Some("triangle") => "Triangle",
                Some("cross") => "X",
                Some("plus") => "Plus (+)",
                Some("star") => "Star",
                Some("dash") => "Dash",
                _ => "Automatic",
            },
        ))
        .show_ui(ui, |ui| {
            ui.selectable_value(marker, None, crate::widgets::tr(ui, "Automatic"));
            for (key, label) in [
                ("none", "None"),
                ("circle", "Circle"),
                ("square", "Square"),
                ("diamond", "Diamond"),
                ("triangle", "Triangle"),
                ("cross", "X"),
                ("plus", "Plus (+)"),
                ("star", "Star"),
                ("dash", "Dash"),
            ] {
                ui.selectable_value(marker, Some(key.into()), crate::widgets::tr(ui, label));
            }
        });
    old != *marker
}

pub fn show(app: &mut SheetApp, ui: &mut Ui) {
    poll_picture_picks(app, ui.ctx());
    // The Comments pane is engine state (`review.showComments`, so agents can drive it); the other
    // panes are UI state. One pane shows at a time: opening another one closes Comments.
    if app.grid.pane.as_deref() == Some("comments") {
        app.grid.pane = None;
        app.run_or_alert("review.showComments", json!({"on": true}));
    } else if app.grid.pane.is_some() && app.session.comments_pane {
        app.run_or_alert("review.showComments", json!({"on": false}));
    }
    let Some(pane) = app.grid.pane.clone().or_else(|| app.session.comments_pane.then(|| "comments".to_string())) else {
        crate::keymap::clear_chart_combo(ui.ctx());
        return;
    };
    // The Current Selection combo id is valid only while the Format Chart pane renders it; a
    // closed pane must not leave a stale id that would receive focus instead of the chart surface.
    if pane != "formatChart" {
        crate::keymap::clear_chart_combo(ui.ctx());
    }
    let t = Tokens::get(ui.ctx());
    // Capped at half the window so a pane can never cover the sheet, whatever its content asks for.
    let max = (ui.available_width() / 2.0).max(300.0);
    let panel = egui::Panel::right("task_pane").default_size(330.0).max_size(max).resizable(true);
    panel.frame(egui::Frame::NONE.fill(t.ribbon).inner_margin(10)).show(ui, |ui| {
        ui.horizontal(|ui| {
            let title = match pane.as_str() {
                "comments" => "Comments",
                "watch" => "Watch Window",
                "selection" => "Selection",
                "formatChart" => "Format Chart",
                "altText" => "Alt Text",
                _ => "",
            };
            let title = if pane == "formatChart" { chart_pane_title(app, ui.ctx()) } else { title };
            let font = if pane == "formatChart" { theme::ui_bold(16.0) } else { theme::ui_font(20.0) };
            ui.label(egui::RichText::new(app.ui.language.tr(title)).font(font).color(t.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::widgets::icon_button(ui, crate::icons::Icon::Close, t.text_dim, "Close", vec2(22.0, 22.0)).clicked() {
                    if pane == "comments" {
                        app.run_or_alert("review.showComments", json!({"on": false}));
                    }
                    app.grid.pane = None;
                }
            });
        });
        ui.separator();
        if pane == "formatChart" {
            format_chart(app, ui);
            return;
        }
        egui::ScrollArea::vertical().show(ui, |ui| match pane.as_str() {
            "comments" => comments(app, ui),
            "watch" => watch(app, ui),
            "selection" => selection(app, ui),
            "formatChart" => format_chart(app, ui),
            "altText" => alt_text(app, ui),
            _ => {}
        });
    });
}

/// Edits the selected chart's alt text: an optional title, a description, and the decorative flag.
///
/// Fields keep the user's draft until Enter or focus loss, then all pending changes go out as one
/// `chart.set` with the cloned format, so one edit is one undo step. Marking the chart decorative
/// clears the description, matching the engine's rule that the two cannot both be set.
fn alt_text(app: &mut SheetApp, ui: &mut Ui) {
    let Some(id) = app.selected_chart() else {
        ui.label(egui::RichText::new("Select a chart to set its alt text.").italics());
        return;
    };
    let Some(chart) = app.session.active().and_then(|d| d.wb.active().and_then(|s| s.charts.iter().find(|c| c.id == id).cloned())) else {
        ui.label("The chart no longer exists.");
        return;
    };
    ui.label(crate::widgets::tr(
        ui,
        "Describe what the chart shows and its context for someone who cannot see it. Two detailed sentences are usually enough.",
    ));
    ui.add_space(8.0);
    let mut format = chart.format.clone();
    if chart_alt_text_fields(ui, id, &mut format) {
        app.run_or_alert("chart.set", json!({"chart": id, "format": format}));
    }
}

/// The chart's alt-text title, description and decorative flag, shared by the Alt Text pane and the
/// Format pane's `Alt Text` section. It mutates the caller's format snapshot, so the pane commits
/// alt text and any same-pass format edit in one `chart.set` instead of replaying a stale snapshot.
fn chart_alt_text_fields(ui: &mut Ui, id: u32, format: &mut gridcraft_engine::model::ChartFormat) -> bool {
    let mut changed = false;
    // Two windows or two workbooks can both contain chart `id`; a draft typed in one must not
    // appear in the other.
    let (wb, window) = crate::chartview::element_scope(ui.ctx());

    ui.label(crate::widgets::tr(ui, "Title"));
    let title_id = egui::Id::unique(("gridcraft.alt_title", wb, window, id));
    let title = format.alt_title.clone().unwrap_or_default();
    let title_label = crate::widgets::tr(ui, "Alt text title");
    if let Some(text) = alt_text_field(ui, title_id, &title, title_label, None) {
        format.alt_title = (!text.is_empty()).then_some(text);
        changed = true;
    }
    ui.add_space(6.0);

    let description_id = egui::Id::unique(("gridcraft.alt_description", wb, window, id));
    let description = format.alt_description.clone().unwrap_or_default();
    let decorative = format.alt_decorative;
    ui.label(crate::widgets::tr(ui, "Description"));
    // A decorative object has no description; keep the field visible but read-only.
    let description_label = crate::widgets::tr(ui, "Alt text description");
    if decorative {
        ui.add_enabled_ui(false, |ui| {
            alt_text_field(ui, description_id, &description, description_label, Some(5));
        });
    } else if let Some(text) = alt_text_field(ui, description_id, &description, description_label, Some(5)) {
        format.alt_description = (!text.is_empty()).then_some(text);
        changed = true;
    }
    ui.label(
        egui::RichText::new(crate::widgets::tr(ui, "Enter applies; Shift+Enter starts a new line.")).small().color(Tokens::get(ui.ctx()).text_dim),
    );
    ui.add_space(6.0);

    let mut mark_decorative = decorative;
    if ui.checkbox(&mut mark_decorative, crate::widgets::tr(ui, "Mark as decorative")).changed() {
        format.alt_decorative = mark_decorative;
        if mark_decorative {
            format.alt_description = None;
            ui.data_mut(|d| d.remove::<String>(description_id.with("draft")));
        }
        changed = true;
    }
    if format.alt_decorative {
        format.alt_description = None;
    }
    changed
}

/// A chart alt-text field that returns the committed text on Enter or focus loss.
///
/// A multiline box commits on Enter instead of inserting a newline; Shift+Enter breaks the line.
fn alt_text_field(ui: &mut Ui, id: egui::Id, current: &str, label: &str, rows: Option<usize>) -> Option<String> {
    let draft = id.with("draft");
    let mut text = ui.data_mut(|d| d.get_temp::<String>(draft)).unwrap_or_else(|| current.to_string());
    let edit = match rows {
        // Plain Enter applies (handled below); Shift+Enter starts a new line, as the hint says.
        Some(rows) => egui::TextEdit::multiline(&mut text)
            .desired_rows(rows)
            .return_key(Some(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter))),
        None => egui::TextEdit::singleline(&mut text),
    };
    let response = ui.add(edit.id(id).desired_width(f32::INFINITY));
    let enter = rows.is_some() && response.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, label));
    let mut committed = None;
    // Only an actual edit commits: a focus change alone must not spend an undo step.
    if enter {
        ui.data_mut(|d| d.remove::<String>(draft));
        if text != current {
            committed = Some(text.clone());
        }
        response.surrender_focus();
    } else if response.lost_focus() {
        ui.data_mut(|d| d.remove::<String>(draft));
        if text != current && !crate::framework::escape_pressed(ui.ctx()) {
            committed = Some(text.clone());
        }
    } else if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(draft, text.clone()));
    }
    committed
}

/// Lists comments and replies, links each to its cell, and runs delete/resolve/reopen/reply commands.
fn comments(app: &mut SheetApp, ui: &mut Ui) {
    let Some(d) = app.session.active() else { return };
    let Some(sh) = d.wb.active() else { return };
    let list: Vec<(String, gridcraft_engine::model::Comment)> = sh.comments.iter().map(|(c, m)| (c.a1(), m.clone())).collect();
    if list.is_empty() {
        ui.label(egui::RichText::new("No comments on this sheet yet. Select a cell and choose New Comment.").italics());
    }
    let t = crate::theme::Tokens::get(ui.ctx());
    for (cell, c) in list {
        egui::Frame::NONE
            .fill(if c.resolved { t.window } else { t.menu_bg })
            .corner_radius(6.0)
            .inner_margin(8.0)
            .stroke(egui::Stroke::new(1.0, t.separator))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    if ui.link(egui::RichText::new(&cell).strong()).clicked() {
                        let _ = app.run("selection.set", json!({"cell": cell}));
                        app.grid.ensure_visible = true;
                    }
                    ui.label(egui::RichText::new(&c.author).color(t.text_dim));
                    if c.resolved {
                        ui.label(egui::RichText::new("Resolved").small().color(t.accent));
                    }
                });
                ui.label(&c.text);
                for (a, txt) in &c.replies {
                    ui.label(egui::RichText::new(format!("↳ {a}: {txt}")).color(t.text));
                }
                let key = egui::Id::unique(("reply", &cell));
                let mut draft: String = ui.ctx().data_mut(|m| m.get_temp(key)).unwrap_or_default();
                // Buttons first, right to left, so the reply field gets exactly the width they leave:
                // a field sized by a guess wider than the row pushes the resizable pane wider every frame.
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Delete").clicked() {
                            app.run_or_alert("review.deleteComment", json!({"cell": cell}));
                        }
                        if ui.small_button(if c.resolved { "Reopen" } else { "Resolve" }).clicked() {
                            app.run_or_alert("review.resolveComment", json!({"cell": cell, "resolved": !c.resolved}));
                        }
                        let send = ui.small_button("Send").clicked();
                        let r = ui.add(egui::TextEdit::singleline(&mut draft).hint_text("Reply…").desired_width(ui.available_width()));
                        if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) || send) && !draft.is_empty() {
                            app.run_or_alert("review.replyComment", json!({"cell": cell, "text": draft}));
                            draft.clear();
                        }
                    });
                });
                ui.ctx().data_mut(|m| m.insert_temp(key, draft));
            });
        ui.add_space(6.0);
    }
}

/// Adds the active cell, lists watch values and formulas, and removes watched entries.
fn watch(app: &mut SheetApp, ui: &mut Ui) {
    if ui.button("Add Watch (active cell)").clicked()
        && let Some(d) = app.session.active()
        && let Some(sh) = d.wb.active()
    {
        let r = format!("{}!{}", gridcraft_engine::formula::quote_sheet(&sh.name), d.selection.active.a1());
        let _ = app.session.run("formulas.watchWindow", json!({"add": r}));
    }
    let list = app.session.run("formulas.watchWindow", json!({})).unwrap_or(Json::Null);
    egui::Grid::new("watch_grid").striped(true).num_columns(4).show(ui, |ui| {
        ui.strong("Cell");
        ui.strong("Value");
        ui.strong("Formula");
        ui.label("");
        ui.end_row();
        for w in list.as_array().cloned().unwrap_or_default() {
            let cell = w["cell"].as_str().unwrap_or("").to_string();
            ui.label(&cell);
            ui.label(w["value"].as_str().unwrap_or(""));
            ui.label(w["formula"].as_str().unwrap_or(""));
            if crate::widgets::icon_button(ui, crate::icons::Icon::Close, Tokens::get(ui.ctx()).text_dim, "Delete", vec2(18.0, 18.0)).clicked() {
                let _ = app.session.run("formulas.watchWindow", json!({"remove": cell}));
            }
            ui.end_row();
        }
    });
}

/// Lists the sheet's objects and dispatches selection and deletion.
fn selection(app: &mut SheetApp, ui: &mut Ui) {
    let list = app.session.run("arrange.selectionPane", json!({})).unwrap_or(Json::Null);
    let items = list.as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        ui.label(egui::RichText::new("There are no shapes, pictures or charts on this sheet.").italics());
    }
    for it in items.iter().rev() {
        let kind = it["kind"].as_str().unwrap_or("").to_string();
        let id = it["id"].as_u64().unwrap_or(0) as u32;
        let obj = ObjKind::parse(&kind).map(|k| ObjRef::new(k, id));
        ui.horizontal(|ui| {
            let sel = obj.is_some() && app.selected_object == obj;
            if ui.selectable_label(sel, it["name"].as_str().unwrap_or("")).clicked() {
                app.selected_object = obj;
            }
            if ui.small_button("▲").on_hover_text("Bring Forward").clicked() {
                app.run_or_alert("arrange.bringForward", json!({"kind": kind, "id": id}));
            }
            if ui.small_button("▼").on_hover_text("Send Backward").clicked() {
                app.run_or_alert("arrange.sendBackward", json!({"kind": kind, "id": id}));
            }
            if crate::widgets::icon_button(ui, crate::icons::Icon::Close, Tokens::get(ui.ctx()).text_dim, "Delete", vec2(18.0, 18.0)).clicked() {
                app.run_or_alert("object.delete", json!({"kind": kind, "id": id}));
            }
        });
    }
}

/// Draws the chart format pane: title, type, legend, elements/axis titles, series colors, palettes/layouts and size.
fn format_chart(app: &mut SheetApp, ui: &mut Ui) {
    let Some(id) = app.selected_chart() else {
        ui.label(egui::RichText::new("Select a chart to format it.").italics());
        return;
    };
    let Some(chart) = app.session.active().and_then(|d| d.wb.active().and_then(|s| s.charts.iter().find(|c| c.id == id).cloned())) else {
        ui.label("The chart no longer exists.");
        return;
    };
    chart_format_controls(app, ui, &chart);
}

/// Points per inch, the unit Excel shows a chart's Height and Width in.
const POINTS_PER_INCH: f64 = 72.0;
/// The spinner step Excel uses for both fields: one hundredth of an inch.
const STEP_POINTS: f32 = 0.72;

/// One Size spinner: the model value in points, shown and edited as inches. Re-entering the
/// displayed hundredths keeps the exact stored points, so focusing the field cannot drift it;
/// any other value converts at 72 points per inch. The ribbon's fields use the same contract.
fn chart_size_field(ui: &mut Ui, label: &str, value: &mut f32, current: f32, range: std::ops::RangeInclusive<f32>) -> egui::Response {
    let formatter = |points: f64, _: std::ops::RangeInclusive<usize>| format!("{:.2}\"", points / POINTS_PER_INCH);
    let parser = move |text: &str| {
        let text = text.trim();
        let text = text.strip_suffix('"').unwrap_or(text).trim();
        let points = text.parse::<f64>().ok()? * POINTS_PER_INCH;
        Some(if (points - f64::from(current)).abs() < 0.005 * POINTS_PER_INCH { f64::from(current) } else { points })
    };
    ui.horizontal(|ui| {
        let shown = crate::widgets::tr(ui, label);
        ui.add_sized(vec2(90.0, 20.0), egui::Label::new(shown));
        let response = ui.add(
            egui::DragValue::new(value)
                .speed(f64::from(STEP_POINTS))
                .range(range)
                .fixed_decimals(2)
                .custom_formatter(formatter)
                .custom_parser(parser),
        );
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(shown));
        response
    })
    .inner
}

/// Keeps shared title, legend, data-table and size controls available on Size & Properties.
fn chart_general_controls(app: &mut SheetApp, ui: &mut Ui, chart: &gridcraft_engine::model::Chart) {
    let id = chart.id;
    let theme = app.session.active().map(|d| d.wb.theme.clone()).unwrap_or_default();
    chart_section(ui, "Size", |ui| {
        // Keep the value being typed or dragged between frames; reloading it from the chart every frame threw the edit away.
        let draft = egui::Id::unique(("gridcraft.chart_size_draft", id));
        let current = (chart.anchor.width, chart.anchor.height);
        let (mut w, mut h) = ui.data_mut(|d| d.get_temp::<(f32, f32)>(draft)).unwrap_or(current);
        // A file can make a chart larger than the 4,000 points a field otherwise reaches. The
        // range keeps such a size, so the field shows it instead of clamping it to 4,000.
        let range = |v: f32| 40.0..=v.max(4000.0);
        let a = chart_size_field(ui, "Width", &mut w, current.0, range(current.0));
        let b = chart_size_field(ui, "Height", &mut h, current.1, range(current.1));
        if a.drag_stopped() || a.lost_focus() || b.drag_stopped() || b.lost_focus() {
            ui.data_mut(|d| d.remove::<(f32, f32)>(draft));
            if !crate::framework::escape_pressed(ui.ctx()) {
                // Only an edited dimension is sent: the other keeps what the chart has, however
                // large a file made it.
                let mut params = serde_json::Map::new();
                params.insert("chart".into(), json!(id));
                if w != current.0 {
                    params.insert("width".into(), json!(w));
                }
                if h != current.1 {
                    params.insert("height".into(), json!(h));
                }
                if params.len() > 1 {
                    app.run_or_alert("chart.set", Json::Object(params));
                }
            }
        } else if a.dragged() || a.has_focus() || b.dragged() || b.has_focus() {
            ui.data_mut(|d| d.insert_temp(draft, (w, h)));
        } else {
            ui.data_mut(|d| d.remove::<(f32, f32)>(draft));
        }
    });
    egui::CollapsingHeader::new(crate::widgets::tr(ui, "Chart Settings")).default_open(true).show(ui, |ui| {
        ui.collapsing(crate::widgets::tr(ui, "Chart Title"), |ui| {
            let field = egui::Id::unique(("gridcraft.chart_title", id));
            if let Some(title) = crate::widgets::committed_text(ui, field, chart.title.as_deref().unwrap_or(""), None) {
                app.run_or_alert("chart.set", json!({"chart": id, "title": title}));
            }
        });
        ui.collapsing(crate::widgets::tr(ui, "Legend"), |ui| {
            ui.horizontal(|ui| {
                for (l, v) in [("None", "none"), ("Bottom", "bottom"), ("Top", "top"), ("Left", "left"), ("Right", "right")] {
                    let cur = format!("{:?}", chart.legend).eq_ignore_ascii_case(v);
                    if ui.selectable_label(cur, crate::widgets::tr(ui, l)).clicked() {
                        app.run_or_alert("chart.set", json!({"chart": id, "legend": v}));
                    }
                }
            });
        });
        ui.collapsing(crate::widgets::tr(ui, "Elements"), |ui| {
            let mut dl = chart.data_labels;
            if ui.checkbox(&mut dl, "Data Labels").changed() {
                app.run_or_alert("chart.set", json!({"chart": id, "dataLabels": dl}));
            }
            let mut gl = chart.gridlines;
            if ui.checkbox(&mut gl, "Gridlines").changed() {
                app.run_or_alert("chart.set", json!({"chart": id, "gridlines": gl}));
            }
            ui.horizontal(|ui| {
                ui.label("Horizontal axis title:");
                let field = egui::Id::unique(("gridcraft.chart_x_title", id));
                if let Some(xt) = crate::widgets::committed_text(ui, field, chart.x_title.as_deref().unwrap_or(""), None) {
                    app.run_or_alert("chart.set", json!({"chart": id, "xTitle": if xt.is_empty() { Json::Null } else { json!(xt) }}));
                }
            });
            ui.horizontal(|ui| {
                ui.label("Vertical axis title:");
                let field = egui::Id::unique(("gridcraft.chart_y_title", id));
                if let Some(yt) = crate::widgets::committed_text(ui, field, chart.y_title.as_deref().unwrap_or(""), None) {
                    app.run_or_alert("chart.set", json!({"chart": id, "yTitle": if yt.is_empty() { Json::Null } else { json!(yt) }}));
                }
            });
        });
        ui.collapsing(crate::widgets::tr(ui, "Data Table"), |ui| {
            let supported = chart.supports_data_table();
            let mut on = chart.data_table.is_some();
            if ui.add_enabled(supported, egui::Checkbox::new(&mut on, "Show Data Table")).changed() {
                app.run_or_alert("chart.set", json!({"chart": id, "dataTable": on}));
            }
            if !supported {
                ui.label("Available for column, bar, line, area and compatible combo charts.");
            }
            if let Some(table) = &chart.data_table {
                for (label, key, mut value) in [
                    ("Show Legend Keys", "dataTableKeys", table.show_keys),
                    ("Horizontal Borders", "dataTableHorizontalBorder", table.horizontal_border),
                    ("Vertical Borders", "dataTableVerticalBorder", table.vertical_border),
                    ("Outline", "dataTableOutline", table.outline),
                ] {
                    if ui.checkbox(&mut value, label).changed() {
                        app.run_or_alert("chart.set", json!({"chart": id, key: value}));
                    }
                }
            }
        });
        ui.collapsing(crate::widgets::tr(ui, "Chart|Series"), |ui| {
            let data = app.session.active().map(|d| gridcraft_chart::resolve(&d.wb, d.wb.active_sheet(), chart));
            for (i, s) in chart.series.iter().enumerate() {
                let name = data.as_ref().and_then(|d| d.series.get(i)).map(|x| x.name.clone()).unwrap_or_else(|| format!("Series {}", i + 1));
                let col = data
                    .as_ref()
                    .and_then(|d| d.series.get(i))
                    .map(|x| Color32::from_rgb(x.color[0], x.color[1], x.color[2]))
                    .unwrap_or(Color32::GRAY);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, 2.0, col);
                    ui.label(&name);
                    ui.label(egui::RichText::new(&s.values).small().color(Tokens::get(ui.ctx()).text_dim));
                    ui.menu_button("Fill…", |ui| {
                        if let Some(c) = crate::widgets::color_palette_fixed(ui, &theme.colors, "Automatic") {
                            app.run_or_alert(
                                "chart.formatSelection",
                                json!({"chart": id, "series": i, "color": if c == "none" { Json::Null } else { json!(c) }}),
                            );
                            ui.close();
                        }
                    });
                });
            }
        });
        ui.collapsing(crate::widgets::tr(ui, "Colors & Layout"), |ui| {
            ui.horizontal_wrapped(|ui| {
                for p in ["colorful", "monochrome", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6"] {
                    if ui.button(p).clicked() {
                        app.run_or_alert("chart.changeColors", json!({"chart": id, "palette": p}));
                    }
                }
            });
            ui.horizontal(|ui| {
                for n in 1..=6 {
                    if ui.button(format!("Layout {n}")).clicked() {
                        app.run_or_alert("chart.quickLayout", json!({"chart": id, "layout": n}));
                    }
                }
            });
        });
    });
}

/// A chart slider that keeps the value being dragged in a per-chart draft and submits it once
/// through `chart.set` when the interaction ends, like the Size controls. Escape cancels, and a
/// value the chart already has is not sent again.
fn chart_slider(ui: &mut Ui, draft: egui::Id, value: u32, range: std::ops::RangeInclusive<u32>, label: &str) -> Option<u32> {
    let mut current = ui.data_mut(|d| d.get_temp::<u32>(draft)).unwrap_or(value);
    let r = ui.add(egui::Slider::new(&mut current, range).text(label));
    if r.drag_stopped() || r.clicked() || r.lost_focus() {
        ui.data_mut(|d| d.remove::<u32>(draft));
        if crate::framework::escape_pressed(ui.ctx()) || current == value { None } else { Some(current) }
    } else if r.dragged() || r.has_focus() {
        ui.data_mut(|d| d.insert_temp(draft, current));
        None
    } else {
        ui.data_mut(|d| d.remove::<u32>(draft));
        None
    }
}

/// The category tabs Excel shows above a chart element's Format pane. The second tab is the
/// text-formatting category; elements without text have a single tab.
fn chart_pane_tabs(element: crate::chartview::ChartElement) -> &'static [&'static str] {
    use crate::chartview::ChartElement;
    match element {
        ChartElement::ChartArea => &["Chart Options", "Text Options"],
        ChartElement::PlotArea => &["Plot Area Options"],
        ChartElement::Series(_) => &["Series Options"],
        ChartElement::Legend => &["Legend Options", "Text Options"],
        ChartElement::DataLabels => &["Label Options", "Text Options"],
        ChartElement::XAxis | ChartElement::YAxis => &["Axis Options", "Text Options"],
        ChartElement::Gridlines => &["Primary Gridlines Options"],
        ChartElement::Title | ChartElement::XAxisTitle | ChartElement::YAxisTitle => &["Title Options", "Text Options"],
        ChartElement::TrendlineText => &["Trendline Options"],
    }
}

/// The gallery tiles under the tabs: the pane's page selector. Effects is offered wherever the
/// selected element has an effects block to edit.
fn chart_pane_tiles(element: crate::chartview::ChartElement) -> &'static [(u8, &'static str, crate::icons::Icon)] {
    use crate::chartview::ChartElement;
    use crate::icons::Icon;
    const FILL: (u8, &str, Icon) = (0, "Fill & Line", Icon::Fill);
    const SIZE: (u8, &str, Icon) = (2, "Size & Properties", Icon::Format);
    const EFFECTS: (u8, &str, Icon) = (3, "Effects", Icon::WordArt);
    match element {
        ChartElement::ChartArea | ChartElement::PlotArea => &[FILL, SIZE, EFFECTS],
        ChartElement::XAxis | ChartElement::YAxis => &[FILL, SIZE, (1, "Axis Options", Icon::ChartBar), EFFECTS],
        ChartElement::Legend => &[FILL, (1, "Legend Options", Icon::ChartBar), EFFECTS],
        ChartElement::Series(_) => &[FILL, (1, "Series Options", Icon::ChartBar), EFFECTS],
        ChartElement::DataLabels => &[FILL, (1, "Label Options", Icon::ChartBar), SIZE, EFFECTS],
        ChartElement::Gridlines => &[FILL, (1, "Gridlines Options", Icon::ChartBar)],
        ChartElement::Title | ChartElement::XAxisTitle | ChartElement::YAxisTitle => &[FILL, (1, "Title Options", Icon::ChartBar), EFFECTS],
        ChartElement::TrendlineText => &[FILL, (1, "Trendline Options", Icon::ChartBar), EFFECTS],
    }
}

/// Gallery tiles for a text-bearing element's Text Options category.
fn chart_text_tiles() -> [(u8, &'static str, crate::icons::Icon); 3] {
    use crate::icons::Icon;
    [(20, "Text Fill & Outline", Icon::FontColor), (21, "Text Effects", Icon::Format), (22, "Text Box", Icon::TextBox)]
}

/// The page a category starts on, matching Excel's initial selection (Fill & Line for areas and
/// series, the element's options page for the rest).
fn chart_page_default(element: crate::chartview::ChartElement, category: u8) -> u8 {
    use crate::chartview::ChartElement;
    if category == 1 {
        return 20;
    }
    if matches!(element, ChartElement::Series(_) | ChartElement::ChartArea | ChartElement::PlotArea) { 0 } else { 1 }
}

/// Excel-style text tabs with the active tab underlined.
fn chart_tab_strip(ui: &mut Ui, tabs: &[&'static str], active: &mut u8) {
    let t = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        for (i, label) in tabs.iter().enumerate() {
            let selected = usize::from(*active) == i;
            let text = egui::RichText::new(crate::widgets::tr(ui, label)).color(if selected { t.text } else { t.text_dim });
            let response = ui.add(egui::Button::new(text).frame(false).selected(selected));
            if selected {
                let y = response.rect.bottom() + 3.0;
                ui.painter()
                    .line_segment([egui::pos2(response.rect.left(), y), egui::pos2(response.rect.right(), y)], egui::Stroke::new(2.0, t.accent));
            }
            if response.clicked() {
                *active = i as u8;
            }
            response.on_hover_text(crate::widgets::tr(ui, label));
        }
    });
}

/// The 40×40 gallery tiles that select a pane page.
fn chart_tile_row(ui: &mut Ui, tiles: &[(u8, &'static str, crate::icons::Icon)], page: &mut u8) {
    let t = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (value, label, icon) in tiles {
            let active = *page == *value;
            let response = ui.add(egui::Button::new("").selected(active).min_size(vec2(40.0, 40.0)));
            let accessible_label = crate::widgets::tr(ui, label);
            let enabled = ui.is_enabled();
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, active, accessible_label));
            if active {
                ui.painter().rect_filled(response.rect, 4.0, t.pressed);
            }
            crate::icons::paint(
                ui.painter(),
                egui::Rect::from_center_size(response.rect.center(), vec2(20.0, 20.0)),
                *icon,
                if active { t.accent } else { t.text_dim },
            );
            if response.clicked() {
                *page = *value;
            }
            response.on_hover_text(crate::widgets::tr(ui, label));
        }
    });
}

/// A collapsed-by-default section, as Excel opens Fill, Border and Alt Text.
fn chart_section_closed(ui: &mut Ui, label: &str, body: impl FnOnce(&mut Ui)) {
    chart_section_with(ui, label, false, body);
}

/// A section that stands in for an Excel section whose fields this build does not model.
fn chart_disabled_section(ui: &mut Ui, label: &str, reason: &'static str) {
    chart_section_with(ui, label, false, |ui| {
        let response = ui.add_enabled(false, egui::Label::new(crate::widgets::tr(ui, reason)).wrap());
        response.on_disabled_hover_text(crate::widgets::tr(ui, reason));
    });
}

fn chart_section_with(ui: &mut Ui, label: &str, default_open: bool, body: impl FnOnce(&mut Ui)) {
    let title = egui::RichText::new(crate::widgets::tr(ui, label)).strong().color(Tokens::get(ui.ctx()).text);
    egui::CollapsingHeader::new(title).id_salt(label).default_open(default_open).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        body(ui);
    });
}

/// The text-formatting block an element's Text Options pages edit. Data labels carry their own
/// block inside `data_label_options`, or in the selected point's override; every other element
/// uses the chart-format text roles.
fn chart_element_text(
    format: &mut gridcraft_engine::model::ChartFormat,
    element: crate::chartview::ChartElement,
    point: usize,
) -> Option<&mut gridcraft_engine::model::ChartTextFormat> {
    if element == crate::chartview::ChartElement::DataLabels {
        let options = format.data_label_options.get_or_insert_default();
        if point > 0 {
            return Some(&mut options.points.entry((point - 1) as u32).or_default().text);
        }
        return Some(&mut options.text);
    }
    crate::chart_tools::text_role(element).map(|role| format.text.entry(role.to_string()).or_default())
}

/// The box surface an element's **Effects** page styles: the legend panel and the data-label
/// backdrop (chart-wide or one selected point) render a filled box, so their effects belong to
/// that box rather than to the text glyphs. A `point` of 0 selects the chart-wide options.
fn chart_element_box_effects(
    format: &mut gridcraft_engine::model::ChartFormat,
    element: crate::chartview::ChartElement,
    point: usize,
) -> Option<&mut gridcraft_engine::model::ChartEffects> {
    match element {
        crate::chartview::ChartElement::Legend => Some(&mut format.legend.effects),
        crate::chartview::ChartElement::DataLabels => {
            let options = format.data_label_options.get_or_insert_default();
            if point > 0 { Some(&mut options.points.entry((point - 1) as u32).or_default().fill.effects) } else { Some(&mut options.fill.effects) }
        }
        _ => None,
    }
}

/// The DrawingML data-label positions the pane offers, in Excel's order. Chart kinds vary in what
/// they accept; unsupported entries stay visible but disabled so the reason stays discoverable.
const DATA_LABEL_POSITIONS: [(&str, &str); 9] = [
    ("center", "Center"),
    ("insideEnd", "Inside End"),
    ("insideBase", "Inside Base"),
    ("outsideEnd", "Outside End"),
    ("bestFit", "Best Fit"),
    ("above", "Above"),
    ("below", "Below"),
    ("left", "Left"),
    ("right", "Right"),
];

/// The pane label for a DrawingML data-label position.
fn data_label_position_label(position: &str) -> Option<&'static str> {
    DATA_LABEL_POSITIONS.iter().find(|(value, _)| *value == position).map(|(_, label)| *label)
}

/// Whether `kind` places its data labels at `position`, matching Excel's per-chart-type list.
fn data_label_position_supported(kind: gridcraft_engine::model::ChartKind, position: &str) -> bool {
    use gridcraft_engine::model::ChartKind::*;
    match kind {
        ColumnClustered | ColumnStacked | ColumnStacked100 | BarClustered | BarStacked | BarStacked100 | Histogram | Waterfall | Funnel | Pareto => {
            matches!(position, "center" | "insideEnd" | "insideBase" | "outsideEnd")
        }
        Line | LineMarkers | LineStacked | LineStacked100 | LineStacked100Markers | Scatter | ScatterLines | Bubble => {
            matches!(position, "center" | "above" | "below" | "left" | "right")
        }
        Pie | Doughnut => matches!(position, "center" | "insideEnd" | "outsideEnd" | "bestFit"),
        Area | AreaStacked | AreaStacked100 => matches!(position, "center" | "insideEnd" | "insideBase"),
        Radar | Stock => matches!(position, "center"),
        Treemap | Sunburst | BoxWhisker => false,
        Combo => true,
    }
}

/// Format Axis ▸ Display units: the divisor applied to the axis labels, with Excel's presets and
/// a custom divisor. `None` leaves the labels unscaled. `custom_id` remembers that Custom was
/// picked while the divisor still matches a preset, which the value alone cannot express.
fn chart_display_units(ui: &mut Ui, axis: &mut gridcraft_engine::model::ChartAxis, custom_id: egui::Id) -> bool {
    const PRESETS: [(&str, Option<f64>); 10] = [
        ("None", None),
        ("Hundreds", Some(100.0)),
        ("Thousands", Some(1_000.0)),
        ("Ten Thousands", Some(10_000.0)),
        ("Hundred Thousands", Some(100_000.0)),
        ("Millions", Some(1_000_000.0)),
        ("Ten Millions", Some(10_000_000.0)),
        ("Hundred Millions", Some(100_000_000.0)),
        ("Billions", Some(1_000_000_000.0)),
        ("Trillions", Some(1_000_000_000_000.0)),
    ];
    let preset = PRESETS.iter().find(|(_, value)| *value == axis.display_unit);
    let mut custom = ui.ctx().data_mut(|d| d.get_temp::<bool>(custom_id)).unwrap_or(false) || (axis.display_unit.is_some() && preset.is_none());
    let mut changed = false;
    let mut pick: Option<Option<f64>> = None;
    ui.horizontal(|ui| {
        ui.label(crate::widgets::tr(ui, "Display Units"));
        ComboBox::from_id_salt("axis_display_units")
            .selected_text(crate::widgets::tr(ui, if custom { "Custom" } else { preset.map_or("Custom", |(label, _)| *label) }))
            .show_ui(ui, |ui| {
                for (label, value) in PRESETS {
                    if ui.selectable_label(preset.is_some_and(|(current, _)| *current == label), crate::widgets::tr(ui, label)).clicked() {
                        pick = Some(value);
                        custom = false;
                    }
                }
                if ui.selectable_label(custom, crate::widgets::tr(ui, "Custom")).clicked() {
                    custom = true;
                }
            });
    });
    if let Some(value) = pick {
        axis.display_unit = value;
        changed = true;
    }
    if custom || (axis.display_unit.is_some() && PRESETS.iter().all(|(_, value)| *value != axis.display_unit)) {
        changed |= chart_number(ui, "Custom Divisor", &mut axis.display_unit);
    }
    ui.ctx().data_mut(|d| d.insert_temp(custom_id, custom));
    changed |= ui.checkbox(&mut axis.display_unit_label, crate::widgets::tr(ui, "Show display unit label")).changed();
    changed
}

/// Familiar Current Selection / Axis Options / Fill & Line controls, backed by chart.set.
fn chart_format_controls(app: &mut SheetApp, ui: &mut Ui, chart: &gridcraft_engine::model::Chart) {
    use crate::chartview::{ChartElement, select_element, selected_element};
    use gridcraft_engine::model::ChartKind;
    let id = chart.id;
    let colors = app.session.active().map(|d| d.wb.theme.colors).unwrap_or_else(|| gridcraft_engine::model::Theme::default().colors);
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("chart_theme_colors"), colors));
    chart_type_controls(app, ui, chart);
    let names = app.session.active().map(|d| gridcraft_chart::series_names(&d.wb, d.wb.active_sheet(), chart)).unwrap_or_default();
    let mut selected = selected_element(ui.ctx(), id);
    let selected_text = match selected {
        ChartElement::Series(i) => {
            format!("{} {}", crate::widgets::tr(ui, "Series"), names.get(i).filter(|name| !name.is_empty()).map(String::as_str).unwrap_or("#?"))
        }
        _ => crate::widgets::tr(ui, selected.label()).to_string(),
    };
    let selection_response =
        ComboBox::new(("chart_current_selection", id), crate::widgets::tr(ui, "Current Selection")).selected_text(selected_text).show_ui(ui, |ui| {
            for e in [
                ChartElement::ChartArea,
                ChartElement::PlotArea,
                ChartElement::Title,
                ChartElement::XAxis,
                ChartElement::YAxis,
                ChartElement::XAxisTitle,
                ChartElement::YAxisTitle,
                ChartElement::Gridlines,
                ChartElement::Legend,
                ChartElement::DataLabels,
                ChartElement::TrendlineText,
            ] {
                ui.selectable_value(&mut selected, e, crate::widgets::tr(ui, e.label()));
            }
            for (i, s) in chart.series.iter().enumerate() {
                ui.selectable_value(
                    &mut selected,
                    ChartElement::Series(i),
                    format!(
                        "{} {} — {}",
                        crate::widgets::tr(ui, "Chart|Series"),
                        i + 1,
                        names.get(i).map(String::as_str).or(s.name.as_deref()).unwrap_or(crate::widgets::tr(ui, "Data"))
                    ),
                );
            }
        });
    crate::keymap::set_chart_combo(ui.ctx(), id, selection_response.response.id);
    select_element(ui.ctx(), id, selected);
    let category_id = ui.scope_id().with(("chart_pane_category", id, selected));
    let mut category = ui.ctx().data_mut(|d| d.get_temp::<u8>(category_id)).unwrap_or(0);
    let tabs = chart_pane_tabs(selected);
    if usize::from(category) >= tabs.len() {
        category = 0;
    }
    chart_tab_strip(ui, tabs, &mut category);
    ui.ctx().data_mut(|d| d.insert_temp(category_id, category));
    let page_id = ui.scope_id().with(("chart_pane_page", id, selected, category));
    let mut page = ui.ctx().data_mut(|d| d.get_temp::<u8>(page_id)).unwrap_or_else(|| chart_page_default(selected, category));
    if category == 1 {
        chart_tile_row(ui, &chart_text_tiles(), &mut page);
    } else {
        chart_tile_row(ui, chart_pane_tiles(selected), &mut page);
    }
    ui.ctx().data_mut(|d| d.insert_temp(page_id, page));
    // Data labels edit either the chart-wide options or one point's override; the selector picks
    // which, and keeps the choice while browsing the element's pages.
    let label_point_count = if selected == ChartElement::DataLabels {
        point_selector_count(
            app.session
                .active()
                .map(|d| {
                    gridcraft_chart::resolve(&d.wb, d.wb.active_sheet(), chart).series.iter().map(|series| series.values.len()).max().unwrap_or(0)
                })
                .unwrap_or(0),
        )
    } else {
        0
    };
    let mut label_point = 0usize;
    if label_point_count > 0 && (category == 1 || page != 2) {
        let key = ui.scope_id().with(("chart_data_label_point", id));
        let mut picked = ui.ctx().data_mut(|d| d.get_temp::<usize>(key)).unwrap_or(0);
        if picked > label_point_count {
            picked = 0;
        }
        ui.horizontal(|ui| {
            ui.label(crate::widgets::tr(ui, "Point"));
            ComboBox::from_id_salt(("chart_data_label_point", id))
                .selected_text(if picked == 0 { crate::widgets::tr(ui, "All").to_string() } else { format!("Point {picked}") })
                .show_ui(ui, |ui| {
                    let row_h = ui.spacing().interact_size.y.max(16.0);
                    egui::ScrollArea::vertical().id_salt(("chart_data_label_point_rows", id)).max_height(row_h * 10.0).show_rows(
                        ui,
                        row_h,
                        label_point_count + 1,
                        |ui, rows| {
                            for row in rows {
                                if row == 0 {
                                    ui.selectable_value(&mut picked, 0, crate::widgets::tr(ui, "All"));
                                } else {
                                    ui.selectable_value(&mut picked, row, format!("Point {row}"));
                                }
                            }
                        },
                    );
                });
            point_number_field(ui, &mut picked, label_point_count);
        });
        ui.ctx().data_mut(|d| d.insert_temp(key, picked));
        label_point = picked;
    }
    ui.separator();
    let mut format = chart.format.clone();
    let mut changed = false;
    let bars = matches!(chart.kind, ChartKind::BarClustered | ChartKind::BarStacked | ChartKind::BarStacked100);
    let scatter = matches!(chart.kind, ChartKind::Scatter | ChartKind::ScatterLines | ChartKind::Bubble);
    let supported = scatter
        || matches!(
            chart.kind,
            ChartKind::ColumnClustered
                | ChartKind::ColumnStacked
                | ChartKind::ColumnStacked100
                | ChartKind::BarClustered
                | ChartKind::BarStacked
                | ChartKind::BarStacked100
                | ChartKind::Line
                | ChartKind::LineMarkers
                | ChartKind::LineStacked
                | ChartKind::LineStacked100
                | ChartKind::LineStacked100Markers
                | ChartKind::Area
                | ChartKind::AreaStacked
                | ChartKind::AreaStacked100
                | ChartKind::Combo
        );
    egui::ScrollArea::vertical().id_salt(("chart_properties_scroll", id, selected, category, page)).auto_shrink([false, false]).show(ui, |ui| {
        if category == 1 {
            ui.push_id(("chart_text_options", id, format!("{selected:?}"), page), |ui| match page {
                21 => {
                    if let Some(text) = chart_element_text(&mut format, selected, label_point) {
                        if chart_effects_controls(ui, &mut text.effects) {
                            text.effects_explicit = true;
                            changed = true;
                        }
                    } else {
                        chart_disabled_section(ui, "Text Effects", "Text effects are not modelled for this element.");
                    }
                }
                22 => chart_disabled_section(ui, "Text Box", "Text box alignment, direction and margins are not modelled."),
                _ => {
                    chart_section(ui, "Text Fill", |ui| {
                        if let Some(text) = chart_element_text(&mut format, selected, label_point) {
                            let mut color = text.color;
                            let mut gradient = text.gradient.clone();
                            let mut pattern = text.pattern.clone();
                            let mut picture = text.picture.clone();
                            let target = match selected {
                                ChartElement::DataLabels if label_point > 0 => PictureTarget::DataLabelPointText((label_point - 1) as u32),
                                ChartElement::DataLabels => PictureTarget::DataLabelsText,
                                _ => PictureTarget::TextRole(crate::chart_tools::text_role(selected).unwrap_or_default().to_string()),
                            };
                            let filled = {
                                let mut fields =
                                    FillFields { solid: &mut color, gradient: &mut gradient, pattern: &mut pattern, picture: &mut picture };
                                chart_fill_gradient(app, ui, &PictureSlot { chart: id, target }, &mut fields)
                            };
                            if filled {
                                text.color = color;
                                text.gradient = gradient;
                                text.pattern = pattern;
                                text.picture = picture;
                                changed = true;
                            }
                        }
                    });
                    chart_disabled_section(ui, "Text Outline", "Text outline is not modelled; use Home > Font for the selected chart text.");
                }
            });
        } else if page == 2 {
            chart_general_controls(app, ui, chart);
            // Chart Settings edits the chart's own format; keep them instead of applying the
            // stale clone captured before this page's controls ran.
            format = chart.format.clone();
        } else if page == 3 {
            if matches!(chart.kind, ChartKind::Radar | ChartKind::Histogram) && matches!(selected, ChartElement::Series(_)) {
                chart_disabled_section(ui, "Effects", "Series effects are not modelled for Radar and Histogram charts.");
            } else {
                let effects = match selected {
                    ChartElement::ChartArea => Some(&mut format.chart_area.effects),
                    ChartElement::PlotArea => Some(&mut format.plot_area.effects),
                    ChartElement::Series(i) if i < chart.series.len() => Some(&mut format.series.entry(i).or_default().effects),
                    ChartElement::Legend | ChartElement::DataLabels => chart_element_box_effects(&mut format, selected, label_point),
                    _ => None,
                };
                let mut box_edited = false;
                if let Some(effects) = effects {
                    box_edited = chart_effects_controls(ui, effects);
                    changed |= box_edited;
                } else if let Some(role) = crate::chart_tools::text_role(selected) {
                    let text = format.text.entry(role.to_string()).or_default();
                    let edited = chart_effects_controls(ui, &mut text.effects);
                    if edited {
                        // An empty list is an explicit "No Effects", not an inherit marker.
                        text.effects_explicit = true;
                        changed = true;
                    }
                } else {
                    chart_disabled_section(ui, "Effects", "Effects are not modelled for this element.");
                }
                if box_edited {
                    match selected {
                        ChartElement::Legend => format.legend.effects_explicit = true,
                        ChartElement::DataLabels => {
                            let options = format.data_label_options.get_or_insert_default();
                            if label_point > 0 {
                                options.points.entry((label_point - 1) as u32).or_default().fill.effects_explicit = true;
                            } else {
                                options.fill.effects_explicit = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
        } else {
            ui.push_id(("chart_format", id, format!("{selected:?}")), |ui| match selected {
                ChartElement::XAxis | ChartElement::YAxis if supported && page == 0 => {
                    let axis = if selected == ChartElement::XAxis { &mut format.x_axis } else { &mut format.y_axis };
                    chart_section(ui, "Chart|Line", |ui| {
                        changed |= chart_stroke(ui, &mut axis.line);
                    });
                    chart_section(ui, "Tick Marks", |ui| {
                        changed |= chart_stroke(ui, &mut axis.tick_line);
                    });
                }
                ChartElement::XAxis | ChartElement::YAxis if supported && page == 1 => {
                    let x = selected == ChartElement::XAxis;
                    let numeric = if x { scatter || bars } else { !bars };
                    let axis = if x { &mut format.x_axis } else { &mut format.y_axis };
                    chart_section(ui, "Axis Options", |ui| {
                        ui.label(crate::widgets::tr(ui, "Axis Title"));
                        let title = if x { chart.x_title.as_deref() } else { chart.y_title.as_deref() }.unwrap_or("");
                        if let Some(title) = crate::widgets::committed_text(ui, ui.scope_id().with("axis_title"), title, None) {
                            let key = if x { "xTitle" } else { "yTitle" };
                            let mut params = json!({"chart":id});
                            params[key] = if title.is_empty() { Json::Null } else { json!(title) };
                            app.run_or_alert("chart.set", params);
                        }
                        if numeric {
                            ui.label(crate::widgets::tr(ui, "Bounds (blank = Automatic)"));
                            changed |= chart_number(ui, "Minimum", &mut axis.minimum);
                            changed |= chart_number(ui, "Maximum", &mut axis.maximum);
                            if !axis.logarithmic {
                                changed |= chart_number(ui, "Major Unit", &mut axis.major_unit);
                            }
                            changed |= ui.checkbox(&mut axis.logarithmic, crate::widgets::tr(ui, "Logarithmic Scale (base 10)")).changed();
                            if axis.logarithmic {
                                ui.small(crate::widgets::tr(ui, "Only positive values can be plotted."));
                            }
                        }
                        changed |= ui
                            .checkbox(
                                &mut axis.reversed,
                                crate::widgets::tr(ui, if numeric { "Values in reverse order" } else { "Categories in reverse order" }),
                            )
                            .changed();
                        if numeric {
                            ui.separator();
                            changed |= chart_display_units(ui, axis, ui.scope_id().with(("axis_display_units_custom", x)));
                        }
                    });
                    chart_section(ui, "Tick Marks", |ui| {
                        changed |= chart_tick_picker(ui, "Minor Tick Marks", &mut axis.minor_tick);
                        if numeric && !axis.logarithmic {
                            changed |= chart_number(ui, "Minor Unit", &mut axis.minor_unit);
                        }
                        ui.label(crate::widgets::tr(ui, "Major Tick Marks"));
                        let old_tick = axis.major_tick.clone();
                        ComboBox::from_id_salt("major_ticks")
                            .selected_text(crate::widgets::tr(
                                ui,
                                match axis.major_tick.as_deref() {
                                    Some("in") => "Inside",
                                    Some("out") => "Outside",
                                    Some("cross") => "Cross",
                                    _ => "None",
                                },
                            ))
                            .show_ui(ui, |ui| {
                                for (value, label) in [("none", "None"), ("in", "Inside"), ("out", "Outside"), ("cross", "Cross")] {
                                    ui.selectable_value(&mut axis.major_tick, Some(value.into()), crate::widgets::tr(ui, label));
                                }
                            });
                        changed |= old_tick != axis.major_tick;
                    });
                    if numeric {
                        chart_section(ui, "Number", |ui| {
                            ui.label(crate::widgets::tr(ui, "Category"));
                            let category = match axis.number_format.as_deref() {
                                None => "Linked to source",
                                Some("General") => "General",
                                Some("0.00") => "Number",
                                Some("0.00%") => "Percentage",
                                Some("0.00E+00") => "Scientific",
                                _ => "Custom",
                            };
                            ComboBox::from_id_salt("number_category").selected_text(crate::widgets::tr(ui, category)).show_ui(ui, |ui| {
                                for (label, code) in [
                                    ("Linked to source", None),
                                    ("General", Some("General")),
                                    ("Number", Some("0.00")),
                                    ("Percentage", Some("0.00%")),
                                    ("Scientific", Some("0.00E+00")),
                                ] {
                                    if ui.selectable_label(category == label, crate::widgets::tr(ui, label)).clicked() {
                                        axis.number_format = code.map(str::to_string);
                                        changed = true;
                                    }
                                }
                            });
                            ui.label(crate::widgets::tr(ui, "Number Format (blank = linked to source)"));
                            if let Some(code) = crate::widgets::committed_text(
                                ui,
                                ui.scope_id().with("axis_number_format"),
                                axis.number_format.as_deref().unwrap_or(""),
                                None,
                            ) {
                                axis.number_format = if code.trim().is_empty() { None } else { Some(code) };
                                changed = true;
                            }
                            ui.small(crate::widgets::tr(ui, "Examples: 0.00; 0%; 0.00E+00; 0 \"kg\". Use the internal format syntax."));
                        });
                    }
                    if ui.button(crate::widgets::tr(ui, "Reset to Automatic")).clicked() {
                        *axis = Default::default();
                        changed = true;
                    }
                }
                ChartElement::Gridlines if page == 0 => {
                    chart_section(ui, "Primary Horizontal", |ui| {
                        changed |= chart_stroke(ui, &mut format.horizontal_gridline);
                    });
                    chart_section(ui, "Primary Vertical", |ui| {
                        changed |= chart_stroke(ui, &mut format.vertical_gridline);
                    });
                }
                ChartElement::Gridlines if page == 1 => {
                    chart_section(ui, "Gridlines Options", |ui| {
                        let mut grid = chart.gridlines;
                        if ui.checkbox(&mut grid, crate::widgets::tr(ui, if bars { "Primary Vertical" } else { "Primary Horizontal" })).changed() {
                            app.run_or_alert("chart.set", json!({"chart":id,"gridlines":grid}));
                        }
                        changed |= ui
                            .checkbox(
                                &mut format.vertical_gridlines,
                                crate::widgets::tr(ui, if bars { "Primary Horizontal" } else { "Primary Vertical" }),
                            )
                            .changed();
                    });
                }
                ChartElement::Series(i)
                    if i < chart.series.len()
                        && (supported || matches!(chart.kind, ChartKind::Pie | ChartKind::Doughnut | ChartKind::Radar | ChartKind::Histogram)) =>
                {
                    changed |= chart_series_controls(app, ui, chart, i, page, &mut format);
                }
                ChartElement::ChartArea if page == 0 => {
                    changed |= chart_surface(app, ui, &PictureSlot { chart: id, target: PictureTarget::ChartArea }, &mut format.chart_area);
                }
                ChartElement::PlotArea if supported && page == 0 => {
                    changed |= chart_surface(app, ui, &PictureSlot { chart: id, target: PictureTarget::PlotArea }, &mut format.plot_area);
                }
                ChartElement::Title if page == 1 => {
                    chart_section(ui, "Title Options", |ui| {
                        ui.label(crate::widgets::tr(ui, "Title Text"));
                        if let Some(title) =
                            crate::widgets::committed_text(ui, ui.scope_id().with("title"), chart.title.as_deref().unwrap_or(""), None)
                        {
                            app.run_or_alert("chart.set", json!({"chart":id,"title":title}));
                        }
                        ui.label(crate::widgets::tr(ui, "Drag the title to reposition it."));
                    });
                }
                ChartElement::Legend if page == 0 => {
                    changed |= chart_surface(app, ui, &PictureSlot { chart: id, target: PictureTarget::Legend }, &mut format.legend);
                }
                ChartElement::DataLabels if page == 0 => {
                    let options = format.data_label_options.get_or_insert_default();
                    if label_point > 0 {
                        let point = options.points.entry((label_point - 1) as u32).or_default();
                        changed |= chart_surface(
                            app,
                            ui,
                            &PictureSlot { chart: id, target: PictureTarget::DataLabelPointSurface((label_point - 1) as u32) },
                            &mut point.fill,
                        );
                    } else {
                        changed |= chart_surface(app, ui, &PictureSlot { chart: id, target: PictureTarget::DataLabelsSurface }, &mut options.fill);
                    }
                }
                ChartElement::Legend if page == 1 => {
                    chart_section(ui, "Legend Options", |ui| {
                        ui.label(crate::widgets::tr(ui, "Legend Position"));
                        ui.horizontal_wrapped(|ui| {
                            for (label, pos) in [("None", "none"), ("Bottom", "bottom"), ("Top", "top"), ("Left", "left"), ("Right", "right")] {
                                if ui.button(crate::widgets::tr(ui, label)).clicked() {
                                    app.run_or_alert("chart.set", json!({"chart":id,"legend":pos}));
                                }
                            }
                        });
                        let mut without_overlap = !format.legend_overlay;
                        if ui.checkbox(&mut without_overlap, crate::widgets::tr(ui, "Show legend without overlapping the plot area")).changed() {
                            format.legend_overlay = !without_overlap;
                            changed = true;
                        }
                        if ui.button(crate::widgets::tr(ui, "Reset Position")).clicked() {
                            format.legend_position = None;
                            changed = true;
                        }
                    });
                }
                ChartElement::DataLabels if page == 1 => {
                    if label_point > 0 {
                        let options = format.data_label_options.get_or_insert_default();
                        changed |= chart_data_label_point_controls(ui, chart, options, &mut format.series, label_point);
                    } else {
                        chart_section(ui, "Label Options", |ui| {
                            let mut on = chart.data_labels;
                            if ui.checkbox(&mut on, crate::widgets::tr(ui, "Show Data Labels")).changed() {
                                app.run_or_alert("chart.set", json!({"chart":id,"dataLabels":on}));
                            }
                            let options = format.data_label_options.get_or_insert_default();
                            ui.separator();
                            ui.label(crate::widgets::tr(ui, "Label Contains"));
                            changed |= ui.checkbox(&mut options.show_value, crate::widgets::tr(ui, "Value")).changed();
                            changed |= ui.checkbox(&mut options.show_series_name, crate::widgets::tr(ui, "Series name")).changed();
                            changed |= ui.checkbox(&mut options.show_category_name, crate::widgets::tr(ui, "Category name")).changed();
                            changed |= ui.checkbox(&mut options.show_percentage, crate::widgets::tr(ui, "Percentage")).changed();
                            changed |= ui.checkbox(&mut options.show_legend_key, crate::widgets::tr(ui, "Legend key")).changed();
                            ui.label(crate::widgets::tr(ui, "Separator"));
                            if let Some(separator) = crate::widgets::committed_text_labeled(
                                ui,
                                ui.scope_id().with("data_label_separator"),
                                options.separator.as_deref().unwrap_or(""),
                                None,
                                crate::widgets::tr(ui, "Separator"),
                            ) {
                                options.separator = if separator.is_empty() { None } else { Some(separator) };
                                changed = true;
                            }
                            ui.label(crate::widgets::tr(ui, "Position"));
                            let position_label = options
                                .position
                                .as_deref()
                                .and_then(|position| DATA_LABEL_POSITIONS.iter().find(|(value, _)| *value == position).map(|(_, label)| *label))
                                .unwrap_or("Automatic");
                            ComboBox::from_id_salt("data_label_position").selected_text(crate::widgets::tr(ui, position_label)).show_ui(ui, |ui| {
                                if ui.selectable_label(options.position.is_none(), crate::widgets::tr(ui, "Automatic")).clicked() {
                                    options.position = None;
                                    changed = true;
                                }
                                for (value, label) in DATA_LABEL_POSITIONS {
                                    let supported = data_label_position_supported(chart.kind, value);
                                    let response = ui.add_enabled(
                                        supported,
                                        egui::Button::selectable(options.position.as_deref() == Some(value), crate::widgets::tr(ui, label)),
                                    );
                                    if !supported {
                                        response.on_disabled_hover_text(crate::widgets::tr(ui, "Not supported by this chart type."));
                                    } else if response.clicked() {
                                        options.position = Some(value.to_string());
                                        changed = true;
                                    }
                                }
                            });
                            ui.label(crate::widgets::tr(ui, "Number Format"));
                            if let Some(code) = crate::widgets::committed_text_labeled(
                                ui,
                                ui.scope_id().with("data_label_number_format"),
                                options.number_format.as_deref().unwrap_or(""),
                                None,
                                crate::widgets::tr(ui, "Number Format"),
                            ) {
                                options.number_format = if code.trim().is_empty() { None } else { Some(code) };
                                changed = true;
                            }
                            ui.small(crate::widgets::tr(ui, "Examples: 0.00; 0%; 0.00E+00."));
                        });
                        ui.label(crate::widgets::tr(ui, "Use Home > Font to format the selected chart text."));
                    }
                }
                ChartElement::XAxisTitle | ChartElement::YAxisTitle if page == 1 => {
                    let x = selected == ChartElement::XAxisTitle;
                    chart_section(ui, "Title Options", |ui| {
                        ui.label(crate::widgets::tr(ui, "Title Text"));
                        let current = if x { chart.x_title.as_deref() } else { chart.y_title.as_deref() }.unwrap_or("");
                        if let Some(title) = crate::widgets::committed_text(ui, ui.scope_id().with("axis_title_text"), current, None) {
                            let mut params = json!({"chart":id});
                            params[if x { "xTitle" } else { "yTitle" }] = if title.is_empty() { Json::Null } else { json!(title) };
                            app.run_or_alert("chart.set", params);
                        }
                    });
                    ui.label(crate::widgets::tr(ui, "Use Home > Font to format the selected chart text."));
                }
                ChartElement::TrendlineText if page == 1 => {
                    chart_section(ui, "Trendline Options", |ui| {
                        let key = ui.scope_id().with(("trendline_series", id));
                        let mut i = ui.ctx().data_mut(|d| d.get_temp::<usize>(key)).unwrap_or(0).min(chart.series.len().saturating_sub(1));
                        ComboBox::from_id_salt("trendline_series")
                            .selected_text(format!("{} {}", crate::widgets::tr(ui, "Chart|Series"), i + 1))
                            .show_ui(ui, |ui| {
                                for j in 0..chart.series.len() {
                                    ui.selectable_value(&mut i, j, format!("{} {}", crate::widgets::tr(ui, "Chart|Series"), j + 1));
                                }
                            });
                        ui.ctx().data_mut(|d| d.insert_temp(key, i));
                        chart_trendline_controls(app, ui, chart, i);
                        ui.label(crate::widgets::tr(ui, "Drag the equation to reposition it."));
                        if ui.button(crate::widgets::tr(ui, "Reset Position")).clicked() {
                            format.trendline_label_position = None;
                            changed = true;
                        }
                    });
                    ui.label(crate::widgets::tr(ui, "Use Home > Font to format the selected chart text."));
                }
                ChartElement::Title
                | ChartElement::Legend
                | ChartElement::DataLabels
                | ChartElement::XAxisTitle
                | ChartElement::YAxisTitle
                | ChartElement::TrendlineText
                    if page == 0 =>
                {
                    chart_disabled_section(ui, "Chart Fill|Fill", "Fill for this chart element is not modelled.");
                    chart_disabled_section(ui, "Chart|Border", "Border for this chart element is not modelled.");
                }
                _ => {
                    ui.label(crate::widgets::tr(ui, "Choose another category to format this element."));
                }
            });
        }
        if category == 0 {
            chart_section_closed(ui, "Alt Text", |ui| changed |= chart_alt_text_fields(ui, id, &mut format));
        }
    });
    if changed {
        crate::chart_tools::sync_series_point_labels(&chart.format, &mut format);
        app.run_or_alert("chart.set", json!({"chart": id, "format": format}));
    }
    ui.separator();
}

/// Keeps chart-type choices directly available in the format pane and marks the active type.
fn chart_type_controls(app: &mut SheetApp, ui: &mut Ui, chart: &gridcraft_engine::model::Chart) {
    let id = chart.id;
    let lang = crate::i18n::current(ui.ctx());
    let title = egui::RichText::new(crate::widgets::tr(ui, "Chart Type")).strong().color(Tokens::get(ui.ctx()).accent);
    egui::CollapsingHeader::new(title).id_salt("Chart Type").default_open(false).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (label, kind, subtype) in [
                ("Column", "column", ""),
                ("Stacked Column", "column", "stacked"),
                ("100% Stacked Column", "column", "stacked100"),
                ("Bar", "bar", ""),
                ("Stacked Bar", "bar", "stacked"),
                ("100% Stacked Bar", "bar", "stacked100"),
                ("Line", "line", ""),
                ("Line with Markers", "line", "markers"),
                ("Stacked Line", "line", "stacked"),
                ("100% Stacked Line", "line", "stacked100"),
                ("100% Stacked Line with Markers", "line", "stacked100Markers"),
                ("Area", "area", ""),
                ("Stacked Area", "area", "stacked"),
                ("100% Stacked Area", "area", "stacked100"),
                ("Pie", "pie", ""),
                ("Doughnut", "doughnut", ""),
                ("Scatter", "scatter", ""),
                ("Radar", "radar", ""),
                ("Pareto", "pareto", ""),
            ] {
                let selected = chart.kind == gridcraft_engine::cmd::insert::chart_kind(kind, subtype);
                if ui.selectable_label(selected, crate::widgets::tr(ui, label)).clicked() {
                    app.run_or_alert("chart.set", json!({"chart": id, "type": kind, "subtype": subtype}));
                }
            }
        });
        if matches!(chart.kind, gridcraft_chart::ChartKind::Pie | gridcraft_chart::ChartKind::Doughnut) {
            let draft = egui::Id::unique(("gridcraft.chart_first_slice_draft", id));
            let current = u32::from(chart.first_slice_angle);
            if let Some(angle) = chart_slider(ui, draft, current, 0..=359, lang.tr("First slice angle")) {
                app.run_or_alert("chart.set", json!({"chart": id, "firstSliceAngle": angle}));
            }
        }
        if chart.kind == gridcraft_chart::ChartKind::Doughnut {
            let draft = egui::Id::unique(("gridcraft.chart_hole_size_draft", id));
            let current = u32::from(chart.hole_size);
            if let Some(hole) = chart_slider(ui, draft, current, 10..=90, lang.tr("Doughnut hole size")) {
                app.run_or_alert("chart.set", json!({"chart": id, "holeSize": hole}));
            }
        }
    });
}

/// Adds supported trendlines through engine commands; draft options do not mutate chart state.
fn chart_trendline_controls(app: &mut SheetApp, ui: &mut Ui, chart: &gridcraft_engine::model::Chart, series: usize) {
    if !gridcraft_chart::supports_trendline(chart.series_kind(series)) {
        return;
    }
    ui.collapsing(crate::widgets::tr(ui, "Trendline"),|ui| {
        let id=ui.scope_id().with(("trendline_draft",chart.id,series));
        let mut draft=ui.ctx().data_mut(|d|d.get_temp::<(String,u32,u32,bool,bool)>(id)).unwrap_or(("linear".into(),2,2,false,false));
        for (key,label) in [("linear","Linear"),("exponential","Exponential"),("logarithmic","Logarithmic"),("power","Power"),("polynomial","Polynomial"),("movingAverage","Moving Average")] {
            ui.radio_value(&mut draft.0,key.to_string(),crate::widgets::tr(ui,label));
        }
        if draft.0=="polynomial" {ui.add(egui::DragValue::new(&mut draft.1).prefix(crate::widgets::tr(ui,"Order ")).range(2..=6));}
        if draft.0=="movingAverage" {ui.add(egui::DragValue::new(&mut draft.2).prefix(crate::widgets::tr(ui,"Period ")).range(2..=255));}
        if draft.0!="movingAverage" {
            ui.checkbox(&mut draft.3,crate::widgets::tr(ui,"Display Equation on Chart"));
            ui.checkbox(&mut draft.4,crate::widgets::tr(ui,"Display R-squared Value on Chart"));
        }
        if ui.button(crate::widgets::tr(ui,"Add Trendline")).clicked() {
            app.run_or_alert("chart.addElement",json!({"chart":chart.id,"element":"trendline","series":series,"type":draft.0,"order":draft.1,"period":draft.2,"displayEquation":draft.3,"displayRSquared":draft.4}));
        }
        if let Some(s)=chart.series.get(series) {
            ui.label(format!("{}: {}",crate::widgets::tr(ui,"Trendlines in this series"),s.trendlines.len()));
            if !s.trendlines.is_empty() && ui.button(crate::widgets::tr(ui,"Remove Trendlines from Series")).clicked() {
                app.run_or_alert("chart.addElement",json!({"chart":chart.id,"element":"trendline","series":series,"on":false}));
            }
        }
        ui.ctx().data_mut(|d|d.insert_temp(id,draft));
    });
}

fn chart_pane_title(app: &SheetApp, ctx: &egui::Context) -> &'static str {
    use crate::chartview::ChartElement;
    match app.selected_chart().map(|id| crate::chartview::selected_element(ctx, id)) {
        Some(ChartElement::XAxis | ChartElement::YAxis) => "Format Axis",
        Some(ChartElement::Series(_)) => "Format Data Series",
        Some(ChartElement::Title) => "Format Chart Title",
        Some(ChartElement::XAxisTitle | ChartElement::YAxisTitle) => "Format Axis Title",
        Some(ChartElement::Legend) => "Format Legend",
        Some(ChartElement::Gridlines) => "Format Major Gridlines",
        Some(ChartElement::DataLabels) => "Format Data Labels",
        Some(ChartElement::TrendlineText) => "Format Trendline Label",
        Some(ChartElement::PlotArea) => "Format Plot Area",
        _ => "Format Chart Area",
    }
}

fn chart_section(ui: &mut Ui, label: &str, body: impl FnOnce(&mut Ui)) {
    chart_section_with(ui, label, true, body);
}

fn chart_surface(app: &mut SheetApp, ui: &mut Ui, slot: &PictureSlot, surface: &mut gridcraft_engine::model::ChartSurface) -> bool {
    let mut changed = false;
    chart_section_closed(ui, "Chart Fill|Fill", |ui| {
        let mut fields =
            FillFields { solid: &mut surface.fill, gradient: &mut surface.gradient, pattern: &mut surface.pattern, picture: &mut surface.picture };
        changed |= chart_fill_gradient(app, ui, slot, &mut fields);
    });
    chart_section_closed(ui, "Chart|Border", |ui| {
        changed |= chart_color(ui, "Border Color", &mut surface.border);
        changed |= chart_number_f32(ui, "Border Width (pt; 0 = no border)", &mut surface.border_width);
    });
    changed
}

fn chart_stroke(ui: &mut Ui, style: &mut gridcraft_engine::model::ChartStroke) -> bool {
    let mut changed = chart_color(ui, "Color", &mut style.color);
    changed |= chart_number_f32(ui, "Line Width (pt)", &mut style.width);
    changed
}

/// The values a preset writes when no shadow/glow exists yet: Excel's black shadow with a small
/// downward offset, and an accent-coloured glow.
fn chart_default_outer_shadow() -> ChartShadow {
    ChartShadow { color: Some([0, 0, 0, 255]), alpha: Some(40), blur: Some(4.0), distance: Some(3.0), direction: Some(90.0), ..Default::default() }
}

fn chart_default_inner_shadow() -> ChartShadow {
    ChartShadow { color: Some([0, 0, 0, 255]), alpha: Some(40), blur: Some(5.0), distance: Some(2.0), direction: Some(90.0), ..Default::default() }
}

fn chart_default_glow() -> ChartGlow {
    ChartGlow { color: Some([255, 192, 0, 255]), alpha: Some(50), radius: Some(5.0) }
}

/// A mirrored reflection with the given vertical size, as the preset buttons offer.
fn chart_reflection_preset(size_y: f32) -> ChartReflection {
    ChartReflection {
        blur: Some(0.0),
        start_alpha: Some(50),
        end_alpha: Some(0),
        start_pos: Some(0.0),
        end_pos: Some(100.0),
        distance: Some(0.0),
        direction: Some(90.0),
        size_x: Some(100.0),
        size_y: Some(size_y),
        rotate_with_shape: Some(false),
    }
}

/// The Effects page, in Excel's order: presets, shadow (outer then inner), glow, soft edges,
/// reflection and blur. Every control mutates the caller's cloned block, so the pane's tail turns
/// one edit into one `chart.set`.
fn chart_effects_controls(ui: &mut Ui, effects: &mut ChartEffects) -> bool {
    let mut changed = false;
    chart_section(ui, "Presets", |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui.button(crate::widgets::tr(ui, "No Effects")).clicked() {
                *effects = ChartEffects::default();
                changed = true;
            }
            let presets = [
                ("Shadow Below", ChartEffects { outer_shadow: Some(chart_default_outer_shadow()), ..Default::default() }),
                (
                    "Shadow Offset",
                    ChartEffects {
                        outer_shadow: Some(ChartShadow {
                            alpha: Some(35),
                            blur: Some(8.0),
                            distance: Some(6.0),
                            direction: Some(45.0),
                            ..chart_default_outer_shadow()
                        }),
                        ..Default::default()
                    },
                ),
                ("Inner Shadow", ChartEffects { inner_shadow: Some(chart_default_inner_shadow()), ..Default::default() }),
            ];
            for (label, preset) in presets {
                if ui.button(crate::widgets::tr(ui, label)).clicked() {
                    *effects = preset;
                    changed = true;
                }
            }
        });
        ui.small(crate::widgets::tr(ui, "A preset replaces the element's whole effects block."));
    });
    chart_section(ui, "Shadow", |ui| {
        changed |= chart_shadow_controls(ui, "Outer Shadow", false, &mut effects.outer_shadow);
        changed |= chart_shadow_controls(ui, "Inner Shadow", true, &mut effects.inner_shadow);
    });
    chart_section(ui, "Glow", |ui| {
        let mut on = effects.glow.is_some();
        if ui.checkbox(&mut on, crate::widgets::tr(ui, "Show Glow")).changed() {
            effects.glow = on.then(chart_default_glow);
            changed = true;
        }
        if let Some(glow) = effects.glow.as_mut() {
            changed |= chart_effect_color(ui, "Glow Color", &mut glow.color);
            changed |= chart_effect_transparency(ui, "Glow Transparency (%)", &mut glow.alpha);
            changed |= chart_number_f32(ui, "Glow Size (0–150 pt)", &mut glow.radius);
        }
    });
    chart_section(ui, "Soft Edges", |ui| {
        let current = effects.soft_edge.as_ref().map(|edge| edge.radius);
        ui.horizontal_wrapped(|ui| {
            for (label, radius) in [
                ("None", None),
                ("1 pt", Some(1.0)),
                ("2.5 pt", Some(2.5)),
                ("5 pt", Some(5.0)),
                ("10 pt", Some(10.0)),
                ("25 pt", Some(25.0)),
                ("50 pt", Some(50.0)),
                ("100 pt", Some(100.0)),
            ] {
                let selected = match (current, radius) {
                    (None, None) => true,
                    (Some(a), Some(b)) => (a - b).abs() < f32::EPSILON,
                    _ => false,
                };
                if ui.selectable_label(selected, crate::widgets::tr(ui, label)).clicked() {
                    effects.soft_edge = radius.map(|radius| ChartSoftEdge { radius });
                    changed = true;
                }
            }
        });
    });
    chart_section(ui, "Reflection", |ui| {
        let presets = [("No Reflection", None), ("Tight Reflection", Some(25.0)), ("Half Reflection", Some(50.0)), ("Full Reflection", Some(100.0))];
        ui.horizontal_wrapped(|ui| {
            for (label, size) in presets {
                let selected = match (&effects.reflection, size) {
                    (None, None) => true,
                    (Some(reflection), Some(size)) => reflection.size_y.is_some_and(|v| (v - size).abs() < f32::EPSILON),
                    _ => false,
                };
                if ui.selectable_label(selected, crate::widgets::tr(ui, label)).clicked() {
                    effects.reflection = size.map(chart_reflection_preset);
                    changed = true;
                }
            }
        });
        if let Some(reflection) = effects.reflection.as_mut() {
            changed |= chart_effect_transparency(ui, "Reflection Start Transparency (%)", &mut reflection.start_alpha);
            changed |= chart_effect_transparency(ui, "Reflection End Transparency (%)", &mut reflection.end_alpha);
            changed |= chart_number_f32(ui, "Reflection Size (%)", &mut reflection.size_y);
            ui.add_enabled_ui(false, |ui| {
                chart_number_f32(ui, "Reflection Horizontal Size (%)", &mut reflection.size_x);
            });
            changed |= chart_number_f32(ui, "Reflection Distance (pt)", &mut reflection.distance);
            changed |= chart_number_f32(ui, "Reflection Blur (pt)", &mut reflection.blur);
        }
    });
    chart_section(ui, "Blur", |ui| {
        let mut on = effects.blur.is_some();
        if ui.checkbox(&mut on, crate::widgets::tr(ui, "Show Blur")).changed() {
            effects.blur = on.then_some(ChartBlur { radius: 4.0 });
            changed = true;
        }
        if let Some(blur) = effects.blur.as_mut() {
            let mut radius = Some(blur.radius);
            if chart_number_f32(ui, "Blur (0–100 pt)", &mut radius) {
                blur.radius = radius.unwrap_or(0.0).clamp(0.0, 100.0);
                changed = true;
            }
        }
    });
    chart_disabled_section(ui, "3-D Format", "3-D format (bevel, material, lighting and rotation) is not modelled.");
    changed
}

fn chart_shadow_controls(ui: &mut Ui, label: &str, inner: bool, value: &mut Option<ChartShadow>) -> bool {
    let mut changed = false;
    chart_section(ui, label, |ui| {
        let mut on = value.is_some();
        let show = format!("Show {label}");
        if ui.checkbox(&mut on, crate::widgets::tr(ui, &show)).changed() {
            *value = on.then(|| if inner { chart_default_inner_shadow() } else { chart_default_outer_shadow() });
            changed = true;
        }
        if let Some(shadow) = value.as_mut() {
            let color = format!("{label} Color");
            changed |= chart_effect_color(ui, &color, &mut shadow.color);
            let transparency = format!("{label} Transparency (%)");
            changed |= chart_effect_transparency(ui, &transparency, &mut shadow.alpha);
            let blur = format!("{label} Blur (0–150 pt)");
            changed |= chart_number_f32(ui, &blur, &mut shadow.blur);
            let distance = format!("{label} Distance (0–200 pt)");
            changed |= chart_number_f32(ui, &distance, &mut shadow.distance);
            let angle = format!("{label} Angle (0–359°)");
            if chart_number_f32(ui, &angle, &mut shadow.direction) {
                // The angle is the user's explicit direction; a stale `align` would override it.
                shadow.align = None;
                changed = true;
            }
        }
    });
    changed
}

/// A colour swatch and HEX box for an effect. Effect transparency is a separate field, so the
/// palette keeps the chosen colour's alpha untouched.
fn chart_effect_color(ui: &mut Ui, label: &str, value: &mut Option<[u8; 4]>) -> bool {
    let mut changed = false;
    ui.push_id(label, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.allocate_ui_with_layout(vec2((ui.available_width() - 76.0).max(40.0), 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(crate::widgets::tr(ui, label)).wrap());
            });
            let preview = value.map(|c| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])).unwrap_or(Tokens::get(ui.ctx()).text_dim);
            let response = ui
                .menu_button(egui::RichText::new("■  ▾").color(preview).size(18.0), |ui| {
                    let colors = ui
                        .ctx()
                        .data_mut(|d| d.get_temp::<[u32; 12]>(egui::Id::unique("chart_theme_colors")))
                        .unwrap_or_else(|| gridcraft_engine::model::Theme::default().colors);
                    if let Some(color) = crate::widgets::color_palette(ui, &colors, crate::widgets::tr(ui, "Automatic")) {
                        *value = if color == "none" {
                            None
                        } else {
                            gridcraft_engine::model::Color::from_hex(&color)
                                .and_then(|c| c.resolve(&Default::default()))
                                .map(|c| [c[0], c[1], c[2], value.map(|v| v[3]).unwrap_or(255)])
                        };
                        changed = true;
                        ui.close();
                    }
                    ui.separator();
                    ui.label(crate::widgets::tr(ui, "HEX Color"));
                    let text = value.map(|c| format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])).unwrap_or_default();
                    let hex_label = format!("{} HEX", crate::widgets::tr(ui, label));
                    if let Some(text) = crate::widgets::committed_text_labeled(ui, ui.scope_id().with("hex"), &text, Some(120.0), &hex_label) {
                        if text.trim().is_empty() {
                            if value.is_some() {
                                *value = None;
                                changed = true;
                            }
                        } else if let Some(c) = gridcraft_engine::model::Color::from_hex(&text).and_then(|c| c.resolve(&Default::default())) {
                            let next = Some([c[0], c[1], c[2], value.map(|v| v[3]).unwrap_or(255)]);
                            if *value != next {
                                *value = next;
                                changed = true;
                            }
                        }
                    }
                })
                .response;
            let accessible = crate::widgets::tr(ui, label);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), accessible));
            response.on_hover_text(crate::widgets::tr(ui, "Choose Color…"));
        });
    });
    changed
}

/// A 0–100 percent effect field. It commits on Enter or focus loss, like every numeric field in
/// the pane, so a typed value becomes one `chart.set`.
fn chart_effect_percent(ui: &mut Ui, label: &str, value: &mut Option<u8>) -> bool {
    let mut n = value.map(f64::from);
    if chart_number(ui, label, &mut n) {
        *value = n.map(|v| v.round().clamp(0.0, 100.0) as u8);
        true
    } else {
        false
    }
}

/// An effect's transparency shown as `100 - opacity`, stored as the opacity the renderer and
/// the XLSX writer both read: entering 100 makes the effect fully opaque, 0 fully transparent.
fn chart_effect_transparency(ui: &mut Ui, label: &str, opacity: &mut Option<u8>) -> bool {
    let mut transparency = opacity.map(|value| f64::from(100 - value.min(100)));
    if chart_number(ui, label, &mut transparency) {
        *opacity = transparency.map(|value| 100 - value.round().clamp(0.0, 100.0) as u8);
        true
    } else {
        false
    }
}

fn chart_tick_picker(ui: &mut Ui, label: &str, value: &mut Option<String>) -> bool {
    ui.label(crate::widgets::tr(ui, label));
    let old = value.clone();
    ComboBox::from_id_salt(label)
        .selected_text(crate::widgets::tr(
            ui,
            match value.as_deref() {
                Some("in") => "Inside",
                Some("out") => "Outside",
                Some("cross") => "Cross",
                _ => "None",
            },
        ))
        .show_ui(ui, |ui| {
            for (key, label) in [("none", "None"), ("in", "Inside"), ("out", "Outside"), ("cross", "Cross")] {
                ui.selectable_value(value, Some(key.into()), crate::widgets::tr(ui, label));
            }
        });
    old != *value
}

/// The gradient a `Gradient Fill` choice starts from: a light top-to-bottom ramp.
fn chart_default_gradient() -> ChartGradient {
    let mut gradient = ChartGradient::two_stop([255, 255, 255, 255], [166, 166, 166, 255]);
    gradient.angle = Some(90.0);
    gradient.path = Some(ChartGradientPath::Linear);
    gradient
}

/// The gallery's two-stop presets, each with the angle that makes its name readable.
fn chart_gradient_presets() -> [(&'static str, ChartGradient); 3] {
    let preset = |from: [u8; 4], to: [u8; 4], angle: f32| {
        let mut gradient = ChartGradient::two_stop(from, to);
        gradient.angle = Some(angle);
        gradient.path = Some(ChartGradientPath::Linear);
        gradient
    };
    [
        ("Light Variation", preset([255, 255, 255, 255], [217, 217, 217, 255], 90.0)),
        ("Dark Variation", preset([89, 89, 89, 255], [0, 0, 0, 255], 90.0)),
        ("Top Spotlight", preset([255, 255, 255, 255], [128, 128, 128, 255], 270.0)),
    ]
}

/// The pattern a `Pattern Fill` choice starts from, in Excel's black-on-white preview colours.
fn chart_default_pattern() -> ChartPattern {
    ChartPattern { preset: PATTERN_PRESETS[0].to_string(), ..Default::default() }
}

/// Solid/No Fill/Automatic/Gradient/Pattern/Picture choice plus the matching editor. Choosing
/// Gradient leaves the solid colour stored but unused; choosing Pattern or Picture clears the
/// solid colour and gradient; choosing anything else clears the pattern and picture. Choosing
/// Picture with no file yet is pending and changes nothing until the picker returns one.
fn chart_fill_gradient(app: &mut SheetApp, ui: &mut Ui, slot: &PictureSlot, fields: &mut FillFields) -> bool {
    let pending_id = ui.scope_id().with("chart_fill_picture_pending");
    let mut pending = ui.ctx().data_mut(|d| d.get_temp::<bool>(pending_id)).unwrap_or(false);
    if fields.picture.is_some() {
        pending = false;
    }
    let mut kind = if fields.picture.is_some() || pending {
        5
    } else if fields.pattern.is_some() {
        4
    } else if fields.gradient.is_some() {
        3
    } else {
        match fields.solid {
            None => 0,
            Some(color) if color[3] == 0 => 1,
            _ => 2,
        }
    };
    let old = kind;
    for (value, label) in [(0, "Automatic"), (1, "No Fill"), (2, "Solid Fill"), (3, "Gradient Fill"), (4, "Pattern Fill"), (5, "Picture Fill")] {
        ui.radio_value(&mut kind, value, crate::widgets::tr(ui, label));
    }
    let mut changed = false;
    if kind != old {
        if kind == 5 && fields.picture.is_none() {
            // No file yet: keep the previous fill until one is chosen.
            pending = true;
        } else {
            chart_apply_fill_kind(kind, &mut *fields.solid, &mut *fields.gradient, &mut *fields.pattern, &mut *fields.picture);
            pending = false;
            changed = true;
        }
    }
    if kind == 5 {
        chart_section(ui, "Picture", |ui| changed |= chart_picture_controls(app, ui, slot, fields, &mut pending));
    } else if kind == 2 {
        changed |= chart_color(ui, "Color", &mut *fields.solid);
    } else if kind == 3
        && let Some(gradient) = fields.gradient.as_mut()
    {
        chart_section(ui, "Gradient", |ui| changed |= chart_gradient_controls(ui, gradient));
    } else if kind == 4
        && let Some(pattern) = fields.pattern.as_mut()
    {
        changed |= chart_pattern_controls(ui, pattern);
    }
    if fields.picture.is_some() {
        pending = false;
    }
    ui.ctx().data_mut(|d| {
        if pending {
            d.insert_temp(pending_id, true);
        } else {
            d.remove::<bool>(pending_id);
        }
    });
    changed
}

/// Stores the fill the radio choice `kind` means: Automatic, No Fill, Solid, Gradient, Pattern or
/// Picture. Every other kind is cleared, except that a picture keeps its own data when reselected.
fn chart_apply_fill_kind(
    kind: u8,
    solid: &mut Option<[u8; 4]>,
    gradient: &mut Option<ChartGradient>,
    pattern: &mut Option<ChartPattern>,
    picture: &mut Option<ChartPictureFill>,
) {
    match kind {
        0 => {
            *solid = None;
            *gradient = None;
            *pattern = None;
            *picture = None;
        }
        1 => {
            *solid = Some([0, 0, 0, 0]);
            *gradient = None;
            *pattern = None;
            *picture = None;
        }
        2 => {
            *gradient = None;
            *pattern = None;
            *picture = None;
            // `No Fill` leaves a transparent colour behind; selecting Solid Fill again has to
            // restore something visible or the shape stays invisible and reverts on redraw.
            if solid.is_none_or(|color| color[3] == 0) {
                *solid = Some([128, 128, 128, 255]);
            }
        }
        3 => {
            *pattern = None;
            *picture = None;
            if gradient.is_none() {
                *gradient = Some(chart_default_gradient());
            }
        }
        4 => {
            *solid = None;
            *gradient = None;
            *picture = None;
            if pattern.is_none() {
                *pattern = Some(chart_default_pattern());
            }
        }
        _ => {
            *solid = None;
            *gradient = None;
            *pattern = None;
        }
    }
}

/// The image's MIME type from its signature, limited to what every picture path can decode and
/// paint (the UI, the rasteriser and the PDF export). Vector metafiles are not rendered, so a
/// picture fill never stores one.
fn chart_picture_mime(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.starts_with(b"BM") {
        Some("image/bmp")
    } else if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") {
        Some("image/tiff")
    } else {
        None
    }
}

/// Largest encoded picture file the fill picker will read, so a file larger than the decoded
/// limit is rejected before it is allocated.
const MAX_PICTURE_FILE_BYTES: u64 = if gridcraft_chart::MAX_PICTURE_DECODE_BYTES < gridcraft_engine::model::MAX_CHART_PICTURE_BYTES {
    gridcraft_chart::MAX_PICTURE_DECODE_BYTES
} else {
    gridcraft_engine::model::MAX_CHART_PICTURE_BYTES
};

type NamedPicture = (std::sync::Arc<Vec<u8>>, String);

/// One chart-format fill choice and the slot it edits.
struct FillFields<'a> {
    solid: &'a mut Option<[u8; 4]>,
    gradient: &'a mut Option<ChartGradient>,
    pattern: &'a mut Option<ChartPattern>,
    picture: &'a mut Option<ChartPictureFill>,
}

/// The chart id and slot a fill control edits.
struct PictureSlot {
    chart: u32,
    target: PictureTarget,
}

/// The chart-format slot a picture picker click belongs to, so a browser result lands on the
/// original chart and element even if the selection moved while the picker was open.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum PictureTarget {
    ChartArea,
    PlotArea,
    Legend,
    DataLabelsSurface,
    DataLabelPointSurface(u32),
    DataLabelsText,
    DataLabelPointText(u32),
    Series(usize),
    TextRole(String),
}

#[derive(Clone)]
struct PendingPicture {
    wb: u64,
    /// The target sheet's stable identity: its index is resolved from this when the result
    /// arrives, so inserting or moving a sheet before the chart's sheet keeps the pick on it.
    sheet_uid: u64,
    window: u64,
    chart: u32,
    /// The chart's lifetime when the pick started: a replacement reusing the id (inserted by a
    /// command, a macro or Recommended Charts) rejects the result, and a series target also
    /// rejects a rebuilt series list.
    chart_lifetime: ChartLifetime,
    target: PictureTarget,
    /// The chart's series identity when a series target started: any structural change rejects
    /// the result instead of applying it to whichever series moved into the index.
    series_identity: Option<Vec<crate::chartview::ChartSeriesIdentity>>,
    inbox: crate::Inbox,
    arrived: Option<(ChartPictureFill, String)>,
}

fn pending_pictures_id() -> egui::Id {
    egui::Id::unique("chart_picture_pending_picks")
}

fn picture_file_id(wb: u64, window: u64, chart: u32, target: &PictureTarget) -> egui::Id {
    egui::Id::unique(("chart_picture_file", wb, window, chart, target))
}

/// Applies a validated picture to the slot the picker was opened for.
fn apply_picture_target(format: &mut gridcraft_engine::model::ChartFormat, target: &PictureTarget, fill: ChartPictureFill) -> bool {
    let set_surface = |surface: &mut gridcraft_engine::model::ChartSurface, fill: ChartPictureFill| {
        surface.fill = None;
        surface.gradient = None;
        surface.pattern = None;
        surface.picture = Some(fill);
    };
    let set_text = |text: &mut gridcraft_engine::model::ChartTextFormat, fill: ChartPictureFill| {
        text.color = None;
        text.gradient = None;
        text.pattern = None;
        text.picture = Some(fill);
    };
    match target {
        PictureTarget::ChartArea => {
            set_surface(&mut format.chart_area, fill);
            true
        }
        PictureTarget::PlotArea => {
            set_surface(&mut format.plot_area, fill);
            true
        }
        PictureTarget::Legend => {
            set_surface(&mut format.legend, fill);
            true
        }
        PictureTarget::Series(i) if *i < 256 => {
            let series = format.series.entry(*i).or_default();
            series.fill_color = None;
            series.gradient = None;
            series.pattern = None;
            series.picture = Some(fill);
            true
        }
        PictureTarget::DataLabelsSurface => {
            set_surface(&mut format.data_label_options.get_or_insert_default().fill, fill);
            true
        }
        PictureTarget::DataLabelPointSurface(point) => {
            set_surface(&mut format.data_label_options.get_or_insert_default().points.entry(*point).or_default().fill, fill);
            true
        }
        PictureTarget::DataLabelsText => {
            set_text(&mut format.data_label_options.get_or_insert_default().text, fill);
            true
        }
        PictureTarget::DataLabelPointText(point) => {
            set_text(&mut format.data_label_options.get_or_insert_default().points.entry(*point).or_default().text, fill);
            true
        }
        PictureTarget::TextRole(role) => {
            set_text(format.text.entry(role.clone()).or_default(), fill);
            true
        }
        _ => false,
    }
}

/// The format a validated picture writes: the slot's fill is set and the chart-wide point-label
/// overrides are synchronized with it, so a series-local label fill cannot keep overriding the
/// chosen picture.
fn picture_target_format(
    before: &gridcraft_engine::model::ChartFormat,
    target: &PictureTarget,
    fill: ChartPictureFill,
) -> Option<gridcraft_engine::model::ChartFormat> {
    let mut format = before.clone();
    if !apply_picture_target(&mut format, target, fill) {
        return None;
    }
    crate::chart_tools::sync_series_point_labels(before, &mut format);
    Some(format)
}

/// The sheet a pending pick targets, resolved by its stable uid; `None` when that sheet was
/// deleted from the workbook.
fn pending_pick_sheet(wb: &gridcraft_engine::model::Workbook, pick: &PendingPicture) -> Option<usize> {
    wb.sheets.iter().position(|sheet| sheet.uid.get() == pick.sheet_uid)
}

/// Whether a pending pick still belongs to the chart and series it started on: the chart's
/// lifetime generation must match, and a series target's series list must be both unchanged and
/// the same series lifetime (a delete followed by a rebuild restores the same name and range).
fn picture_pick_still_valid(pick: &PendingPicture, current: &[crate::chartview::ChartSeriesIdentity], lifetime: ChartLifetime) -> bool {
    if lifetime.generation != pick.chart_lifetime.generation {
        return false;
    }
    match (&pick.series_identity, &pick.target) {
        (Some(expected), PictureTarget::Series(_)) => current == expected && lifetime.series == pick.chart_lifetime.series,
        _ => true,
    }
}

/// Applies a browser picture picker's result once its bytes arrive, on its original chart and
/// element and in the workbook/sheet it was picked from.
fn poll_picture_picks(app: &mut SheetApp, ctx: &egui::Context) {
    let Some(mut picks) = ctx.data_mut(|d| d.get_temp::<Vec<PendingPicture>>(pending_pictures_id())) else { return };
    let mut keep = Vec::new();
    for mut pick in picks.drain(..) {
        if pick.arrived.is_none() {
            let result = pick.inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pop();
            if let Some((name, bytes)) = result {
                match chart_picture_from_bytes(bytes, Some(&name)) {
                    Ok((fill, name)) => pick.arrived = Some((fill, name)),
                    Err(error) => {
                        app.alert(error);
                        continue;
                    }
                }
            }
        }
        let Some((fill, name)) = pick.arrived.take() else {
            keep.push(pick);
            continue;
        };
        let Some(doc) = app.session.active().filter(|d| d.uid == pick.wb) else {
            pick.arrived = Some((fill, name));
            keep.push(pick);
            continue;
        };
        let Some(sheet) = pending_pick_sheet(&doc.wb, &pick) else { continue };
        if doc.wb.active_sheet() != sheet {
            pick.arrived = Some((fill, name));
            keep.push(pick);
            continue;
        }
        let lifetime = app.session.active_mut().map(|d| d.chart_lifetime(sheet, pick.chart)).unwrap_or_default();
        let Some(chart) = app.session.active().and_then(|d| d.wb.sheet(sheet)).and_then(|sh| sh.charts.iter().find(|c| c.id == pick.chart)) else {
            continue;
        };
        if !picture_pick_still_valid(&pick, &crate::chartview::series_identity(chart), lifetime) {
            continue;
        }
        let identity = fill.data.clone();
        let Some(format) = picture_target_format(&chart.format, &pick.target, fill) else {
            continue;
        };
        ctx.data_mut(|d| {
            d.insert_temp::<NamedPicture>(picture_file_id(pick.wb, pick.window, pick.chart, &pick.target), (identity, name));
        });
        app.run_or_alert("chart.set", json!({"chart": pick.chart, "format": format}));
    }
    ctx.data_mut(|d| {
        if keep.is_empty() {
            d.remove::<Vec<PendingPicture>>(pending_pictures_id());
        } else {
            d.insert_temp(pending_pictures_id(), keep);
        }
    });
}

/// Reads a picture file through a byte limit: a file past `max_bytes` is rejected without
/// allocating more than `max_bytes + 1` bytes.
fn read_picture_file(path: &str, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "the picture is too large"));
    }
    Ok(bytes)
}

/// Validates picture bytes into a fill and the display name shown beside it.
fn chart_picture_from_bytes(bytes: Vec<u8>, name: Option<&str>) -> Result<(ChartPictureFill, String), String> {
    if bytes.len() as u64 > MAX_PICTURE_FILE_BYTES {
        return Err("The picture could not be read: the picture is too large".to_string());
    }
    let mime = chart_picture_mime(&bytes).ok_or_else(|| "Choose a PNG, JPEG, GIF, BMP or TIFF picture.".to_string())?;
    // Decode before replacing the current fill: a signature alone does not prove the pixels
    // decode, and a picture fill wins over the solid, gradient or pattern it would hide.
    let format =
        image::ImageFormat::from_mime_type(mime).ok_or_else(|| "The picture's pixels do not decode; the current fill was kept.".to_string())?;
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes.as_slice()), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(gridcraft_chart::MAX_PICTURE_SIDE);
    limits.max_image_height = Some(gridcraft_chart::MAX_PICTURE_SIDE);
    limits.max_alloc = Some(gridcraft_chart::MAX_PICTURE_DECODE_BYTES);
    reader.limits(limits);
    reader.decode().map_err(|_| "The picture's pixels do not decode; the current fill was kept.".to_string())?;
    let name = name.filter(|name| !name.is_empty()).unwrap_or("Picture").to_string();
    Ok((ChartPictureFill { data: std::sync::Arc::new(bytes), mime: mime.to_string(), ..Default::default() }, name))
}

/// Reads `path` into a picture fill and the file name shown beside it.
fn chart_picture_from_path(path: &str) -> Result<(ChartPictureFill, String), String> {
    let bytes = read_picture_file(path, MAX_PICTURE_FILE_BYTES).map_err(|error| format!("The picture could not be read: {error}"))?;
    let name = std::path::Path::new(path).file_name().and_then(|name| name.to_str());
    chart_picture_from_bytes(bytes, name)
}

/// A file size as Excel's picture panel shows it.
fn chart_picture_size(bytes: usize) -> String {
    const KIB: f64 = 1024.0;
    let bytes_f = bytes as f64;
    if bytes_f >= KIB * KIB {
        format!("{:.1} MB", bytes_f / (KIB * KIB))
    } else if bytes_f >= KIB {
        format!("{:.1} KB", bytes_f / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// The chosen file's name, type and size, the picker, then transparency, crop and tiling.
fn chart_picture_controls(app: &mut SheetApp, ui: &mut Ui, slot: &PictureSlot, fields: &mut FillFields, pending: &mut bool) -> bool {
    let mut changed = false;
    let (wb, window) = crate::chartview::element_scope(ui.ctx());
    let file_id = picture_file_id(wb, window, slot.chart, &slot.target);
    let info = fields.picture.as_ref().map(|fill| {
        let stored: Option<NamedPicture> = ui.ctx().data_mut(|d| d.get_temp(file_id));
        let name = stored
            .filter(|(bytes, _)| std::sync::Arc::ptr_eq(bytes, &fill.data))
            .map(|(_, name)| name)
            .unwrap_or_else(|| crate::widgets::tr(ui, "Picture").to_string());
        (name, fill.mime.clone(), fill.data.len())
    });
    if let Some((name, mime, size)) = info {
        ui.label(format!("{name} · {mime} · {}", chart_picture_size(size)));
    }
    if ui.button(crate::widgets::tr(ui, "Choose Image…")).clicked() {
        let picked = app.services.pick_picture.as_ref().and_then(|pick| pick());
        if let Some(path) = picked {
            match chart_picture_from_path(&path) {
                Ok((fill, name)) => {
                    let identity = fill.data.clone();
                    *fields.picture = Some(fill);
                    // Only a successful load replaces the previous fill; a cancel or read error
                    // leaves it in place and sends no second fill in the chart.set.
                    chart_apply_fill_kind(5, &mut *fields.solid, &mut *fields.gradient, &mut *fields.pattern, &mut *fields.picture);
                    *pending = false;
                    ui.ctx().data_mut(|d| d.insert_temp::<NamedPicture>(file_id, (identity, name)));
                    changed = true;
                }
                Err(error) => app.alert(error),
            }
        } else if app.services.pick_picture.is_some() {
            // The synchronous picker was dismissed; keep the current fill.
        } else if let Some(start) = app.services.pick_picture_async.as_ref() {
            let inbox = crate::Inbox::default();
            start(inbox.clone());
            let sheet = app.session.active().map(|d| d.wb.active_sheet()).unwrap_or(0);
            let sheet_uid = app.session.active().and_then(|d| d.wb.sheet(sheet)).map(|sh| sh.uid.get()).unwrap_or_default();
            let chart_lifetime = app.session.active_mut().map(|d| d.chart_lifetime(sheet, slot.chart)).unwrap_or_default();
            let series_identity = matches!(slot.target, PictureTarget::Series(_))
                .then(|| {
                    app.session
                        .active()
                        .and_then(|d| d.wb.sheet(sheet))
                        .and_then(|sh| sh.charts.iter().find(|chart| chart.id == slot.chart))
                        .map(crate::chartview::series_identity)
                })
                .flatten();
            let mut pending_pictures = ui.ctx().data_mut(|d| d.get_temp::<Vec<PendingPicture>>(pending_pictures_id())).unwrap_or_default();
            pending_pictures.retain(|pick| !(pick.wb == wb && pick.window == window && pick.chart == slot.chart && pick.target == slot.target));
            pending_pictures.push(PendingPicture {
                wb,
                sheet_uid,
                window,
                chart: slot.chart,
                chart_lifetime,
                target: slot.target.clone(),
                series_identity,
                inbox,
                arrived: None,
            });
            ui.ctx().data_mut(|d| d.insert_temp(pending_pictures_id(), pending_pictures));
        } else {
            app.alert(crate::widgets::tr(ui, "Choosing a picture is not available in this host.").to_string());
        }
    }
    if let Some(fill) = fields.picture.as_mut() {
        let transparency = fill.alpha.map_or(0.0, |alpha| f64::from(100 - alpha.min(100)));
        let mut value = Some(transparency);
        if chart_number(ui, "Transparency (%)", &mut value) {
            let alpha = value.map(|value| (100.0 - value).round().clamp(0.0, 100.0) as u8);
            if fill.alpha != alpha {
                fill.alpha = alpha;
                changed = true;
            }
        }
        chart_section(ui, "Crop", |ui| changed |= chart_picture_crop(ui, &mut fill.source_rect));
        changed |= chart_picture_tile(ui, &mut fill.tile);
    }
    changed
}

/// Left, top, right and bottom crop insets in percent; all zero means no crop. The model
/// stores the crop as the source rectangle the renderer reads — `[left, top, right, bottom]`
/// bounds in percent of the picture — so the insets convert on the way in and out, and a zero
/// inset on every side is the full picture (`None`), never a zero-area rectangle.
fn chart_picture_crop(ui: &mut Ui, rect: &mut Option<[f32; 4]>) -> bool {
    let source = rect.map(|r| r.map(|v| v.clamp(0.0, 100.0))).unwrap_or([0.0, 0.0, 100.0, 100.0]);
    let mut insets = [source[0], source[1], (100.0 - source[2]).max(0.0), (100.0 - source[3]).max(0.0)];
    let mut changed = false;
    for (index, label) in ["Left", "Top", "Right", "Bottom"].into_iter().enumerate() {
        let mut value = Some(insets[index]);
        if chart_number_f32(ui, &format!("Crop {label} (%)"), &mut value) {
            let mut value = value.unwrap_or(0.0).clamp(0.0, 100.0);
            // The four insets are independent, but opposing insets must leave a sliver of the
            // picture visible: left + right and top + bottom stay under 100.
            value = match index {
                0 | 1 => value.min((99.0 - insets[index + 2]).max(0.0)),
                _ => value.min((99.0 - insets[index - 2]).max(0.0)),
            };
            insets[index] = value;
            changed = true;
        }
    }
    if changed {
        let crop = [insets[0], insets[1], 100.0 - insets[2], 100.0 - insets[3]];
        *rect = (crop != [0.0, 0.0, 100.0, 100.0]).then_some(crop);
    }
    changed
}

/// The `Tile Picture` toggle and, while tiled, its offsets, scales, alignment and mirroring.
fn chart_picture_tile(ui: &mut Ui, tile: &mut Option<ChartTile>) -> bool {
    let mut enabled = tile.is_some();
    let mut changed = ui.checkbox(&mut enabled, crate::widgets::tr(ui, "Tile Picture")).changed();
    if changed {
        *tile = enabled.then(|| ChartTile { scale_x: Some(100.0), scale_y: Some(100.0), align: Some("tl".into()), ..Default::default() });
        return changed;
    }
    let scope = ui.scope_id();
    let Some(tile) = tile.as_mut() else { return changed };
    for (label, value) in [
        ("Offset X (pt)", &mut tile.offset_x),
        ("Offset Y (pt)", &mut tile.offset_y),
        ("Scale X (%)", &mut tile.scale_x),
        ("Scale Y (%)", &mut tile.scale_y),
    ] {
        let (min, max) = if label.starts_with("Scale") { (0.0, 100.0) } else { (-100.0, 100.0) };
        if chart_number_f32(ui, label, value) {
            *value = value.map(|value| value.clamp(min, max));
            changed = true;
        }
    }
    ui.horizontal(|ui| {
        ui.label(crate::widgets::tr(ui, "Alignment"));
        let align = tile.align.clone().unwrap_or_else(|| "tl".to_string());
        ComboBox::from_id_salt(("chart_picture_align", scope)).selected_text(align).show_ui(ui, |ui| {
            for token in ["tl", "t", "tr", "l", "ctr", "r", "bl", "b", "br"] {
                if ui.selectable_label(tile.align.as_deref() == Some(token), token).clicked() {
                    tile.align = Some(token.to_string());
                    changed = true;
                }
            }
        });
    });
    ui.horizontal(|ui| {
        ui.label(crate::widgets::tr(ui, "Mirror"));
        let mirror = tile.mirror.clone().unwrap_or_else(|| "none".to_string());
        ComboBox::from_id_salt(("chart_picture_mirror", scope)).selected_text(mirror).show_ui(ui, |ui| {
            for token in ["none", "x", "y", "xy"] {
                if ui.selectable_label(tile.mirror.as_deref() == Some(token), token).clicked() {
                    tile.mirror = Some(token.to_string());
                    changed = true;
                }
            }
        });
    });
    changed
}

/// The 54-preset Excel pattern gallery: six swatches per row, the chosen preset's name, then its
/// foreground and background colours.
fn chart_pattern_controls(ui: &mut Ui, pattern: &mut ChartPattern) -> bool {
    let mut changed = false;
    chart_section(ui, "Pattern", |ui| {
        egui::Grid::new(("chart_pattern_gallery", ui.scope_id())).spacing(vec2(4.0, 4.0)).show(ui, |ui| {
            for (index, preset) in PATTERN_PRESETS.iter().enumerate() {
                if chart_pattern_swatch(ui, preset, pattern).clicked() {
                    pattern.preset = (*preset).to_string();
                    changed = true;
                }
                if (index + 1) % 6 == 0 {
                    ui.end_row();
                }
            }
        });
        ui.label(format!("{}: {}", crate::widgets::tr(ui, "Pattern"), pattern.preset));
        let mut foreground = Some(pattern.foreground);
        if chart_effect_color(ui, "Foreground", &mut foreground) {
            pattern.foreground = foreground.unwrap_or([0, 0, 0, 255]);
            changed = true;
        }
        let mut background = Some(pattern.background);
        if chart_effect_color(ui, "Background", &mut background) {
            pattern.background = background.unwrap_or([255, 255, 255, 255]);
            changed = true;
        }
    });
    changed
}

fn chart_pattern_color(color: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3])
}

/// A preset swatch painted in the pattern's colours, with its DrawingML name as accessible label.
fn chart_pattern_swatch(ui: &mut Ui, preset: &str, pattern: &ChartPattern) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::click());
    let selected = pattern.preset == preset;
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, preset));
    if ui.is_rect_visible(rect) {
        let tokens = Tokens::get(ui.ctx());
        let foreground = chart_pattern_color(pattern.foreground);
        let background = chart_pattern_color(pattern.background);
        let painter = ui.painter();
        painter.rect_filled(rect, 2.0, background);
        chart_pattern_preview(painter, rect.shrink(3.0), preset, foreground);
        let stroke = egui::Stroke::new(if selected { 2.0 } else { 1.0 }, if selected { tokens.accent } else { tokens.separator });
        painter.rect_stroke(rect, 2.0, stroke, egui::StrokeKind::Inside);
    }
    response
}

/// A schematic preview: the preset's family determines the strokes drawn in the foreground colour.
fn chart_pattern_dashed(painter: &egui::Painter, from: egui::Pos2, to: egui::Pos2, stroke: egui::Stroke) {
    let steps = 5;
    for step in 0..steps {
        let t0 = step as f32 / steps as f32;
        let t1 = (step as f32 + 0.55) / steps as f32;
        let at = |t: f32| egui::pos2(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        painter.line_segment([at(t0), at(t1)], stroke);
    }
}

fn chart_pattern_horizontal(painter: &egui::Painter, rect: egui::Rect, spacing: f32, dashed: bool, stroke: egui::Stroke) {
    let mut y = rect.top() + spacing * 0.5;
    while y < rect.bottom() {
        if dashed {
            chart_pattern_dashed(painter, egui::pos2(rect.left(), y), egui::pos2(rect.right(), y), stroke);
        } else {
            painter.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], stroke);
        }
        y += spacing;
    }
}

fn chart_pattern_vertical(painter: &egui::Painter, rect: egui::Rect, spacing: f32, dashed: bool, stroke: egui::Stroke) {
    let mut x = rect.left() + spacing * 0.5;
    while x < rect.right() {
        if dashed {
            chart_pattern_dashed(painter, egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom()), stroke);
        } else {
            painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], stroke);
        }
        x += spacing;
    }
}

fn chart_pattern_diagonals(painter: &egui::Painter, rect: egui::Rect, downward: bool, spacing: f32, stroke: egui::Stroke) {
    let (width, height) = (rect.width(), rect.height());
    let mut offset = -height;
    while offset < width {
        let (from, to) = if downward {
            (egui::pos2(rect.left() + offset, rect.top()), egui::pos2(rect.left() + offset + height, rect.bottom()))
        } else {
            (egui::pos2(rect.left() + offset, rect.bottom()), egui::pos2(rect.left() + offset + height, rect.top()))
        };
        painter.line_segment([from, to], stroke);
        offset += spacing.max(2.0);
    }
}

fn chart_pattern_dots(painter: &egui::Painter, rect: egui::Rect, spacing: f32, radius: f32, color: Color32) {
    let mut y = rect.top() + spacing * 0.5;
    while y < rect.bottom() {
        let mut x = rect.left() + spacing * 0.5;
        while x < rect.right() {
            painter.circle_filled(egui::pos2(x, y), radius, color);
            x += spacing;
        }
        y += spacing;
    }
}

/// The preset's family determines the strokes drawn in the foreground colour. The painter is
/// clipped to the swatch: diagonal endpoints deliberately reach past the rect, and strokes that
/// escape would overlap neighbouring previews.
fn chart_pattern_preview(painter: &egui::Painter, rect: egui::Rect, preset: &str, color: Color32) {
    let stroke = egui::Stroke::new(1.0, color);
    let painter = painter.with_clip_rect(rect);
    if let Some(percent) = preset.strip_prefix("pct").and_then(|value| value.parse::<f32>().ok()) {
        chart_pattern_dots(&painter, rect, 2.0 + (1.0 - percent / 100.0) * 8.0, 0.9, color);
    } else if preset.contains("Horz") || preset == "horz" {
        chart_pattern_horizontal(&painter, rect, preset_line_spacing(preset), preset.starts_with("dash"), stroke);
    } else if preset.contains("Vert") || preset == "vert" {
        chart_pattern_vertical(&painter, rect, preset_line_spacing(preset), preset.starts_with("dash"), stroke);
    } else if preset == "cross" {
        chart_pattern_horizontal(&painter, rect, 4.5, false, stroke);
        chart_pattern_vertical(&painter, rect, 4.5, false, stroke);
    } else if preset.contains("Diag") || preset.contains("diag") {
        let up = preset.ends_with("UpDiag") || preset == "upDiag";
        let down = !up;
        chart_pattern_diagonals(&painter, rect, down, if preset.starts_with("dash") { 6.0 } else { 4.0 }, stroke);
        if preset == "diagCross" {
            chart_pattern_diagonals(&painter, rect, !down, 4.0, stroke);
        }
    } else if preset == "smGrid" || preset == "lgGrid" || preset == "dotGrid" {
        let spacing = if preset == "smGrid" { 3.5 } else { 5.0 };
        chart_pattern_horizontal(&painter, rect, spacing, false, stroke);
        chart_pattern_vertical(&painter, rect, spacing, false, stroke);
    } else if preset.contains("Confetti") {
        let small = preset == "smConfetti";
        chart_pattern_dots(&painter, rect, if small { 3.5 } else { 5.0 }, if small { 0.6 } else { 1.1 }, color);
    } else if preset == "sphere" || preset == "divot" || preset == "shingle" {
        chart_pattern_dots(&painter, rect, 4.0, 1.2, color);
    } else {
        chart_pattern_motif(&painter, rect, preset, stroke, color);
    }
}

fn preset_line_spacing(preset: &str) -> f32 {
    if preset.starts_with("dk") {
        3.0
    } else if preset.starts_with("lt") {
        6.0
    } else {
        4.5
    }
}

/// The block-shaped presets: checks, bricks, diamonds, waves and zigzags.
fn chart_pattern_motif(painter: &egui::Painter, rect: egui::Rect, preset: &str, stroke: egui::Stroke, color: Color32) {
    let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let (width, height) = (rect.width(), rect.height());
    if preset == "smCheck" || preset == "lgCheck" {
        let cell = if preset == "smCheck" { width / 3.0 } else { width / 2.0 };
        let mut row = 0;
        let mut y = top;
        while y < bottom {
            let mut column = 0;
            let mut x = left;
            while x < right {
                if (row + column) % 2 == 0 {
                    painter.rect_filled(egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(cell, cell)), 0.0, color);
                }
                x += cell;
                column += 1;
            }
            y += cell;
            row += 1;
        }
    } else if preset.contains("Brick") {
        let rows = 4;
        for row in 0..rows {
            let y = top + height * row as f32 / rows as f32;
            painter.line_segment([egui::pos2(left, y), egui::pos2(right, y)], stroke);
            let shift = if preset == "diagBrick" { row as f32 * 2.0 } else { 0.0 };
            painter.line_segment([egui::pos2(left + shift, y), egui::pos2(left + shift, y + height / rows as f32)], stroke);
        }
    } else if preset.contains("Dmnd") {
        for cy in [height * 0.5, 0.0, height] {
            let cx = left + width * 0.5;
            let cy = top + cy;
            painter.line_segment([egui::pos2(cx, cy - 2.0), egui::pos2(cx + 3.0, cy)], stroke);
            painter.line_segment([egui::pos2(cx + 3.0, cy), egui::pos2(cx, cy + 2.0)], stroke);
            painter.line_segment([egui::pos2(cx, cy + 2.0), egui::pos2(cx - 3.0, cy)], stroke);
            painter.line_segment([egui::pos2(cx - 3.0, cy), egui::pos2(cx, cy - 2.0)], stroke);
        }
    } else if preset == "wave" {
        let mut points = Vec::new();
        let steps = 12;
        for step in 0..=steps {
            let x = left + width * step as f32 / steps as f32;
            let y = top + height * 0.5 + (step as f32 * 0.8).sin() * height * 0.3;
            points.push(egui::pos2(x, y));
        }
        painter.add(egui::Shape::line(points, stroke));
    } else if preset == "zigZag" {
        for row in 0..3 {
            let y = top + (row as f32 + 0.5) * height / 3.0;
            let mut points = Vec::new();
            for step in 0..5 {
                points.push(egui::pos2(left + step as f32 * width / 4.0, y + if step % 2 == 0 { -2.0 } else { 2.0 }));
            }
            painter.add(egui::Shape::line(points, stroke));
        }
    } else {
        chart_pattern_diagonals(painter, rect, true, 4.0, stroke);
        chart_pattern_diagonals(painter, rect, false, 4.0, stroke);
    }
}

/// Presets, type (linear angle or radial path) and the stop list. Stops stay sanitized on write.
fn chart_gradient_controls(ui: &mut Ui, gradient: &mut ChartGradient) -> bool {
    let original = gradient.clone();
    let mut changed = false;
    chart_section(ui, "Presets", |ui| {
        ui.horizontal_wrapped(|ui| {
            for (label, preset) in chart_gradient_presets() {
                if ui.button(crate::widgets::tr(ui, label)).clicked() {
                    *gradient = preset;
                    changed = true;
                }
            }
        });
        ui.small(crate::widgets::tr(ui, "A preset replaces both stops."));
    });
    chart_section(ui, "Type", |ui| {
        let imported_radial = matches!(gradient.path, Some(ChartGradientPath::Circle | ChartGradientPath::Rect | ChartGradientPath::Shape));
        let mut linear = !imported_radial;
        let was_linear = linear;
        let radial_note = crate::widgets::tr(ui, "Radial gradients are not rendered yet; an imported radial gradient is kept.");
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut linear, true, crate::widgets::tr(ui, "Linear"));
            ui.add_enabled_ui(false, |ui| ui.radio_value(&mut linear, false, crate::widgets::tr(ui, "Radial")))
                .inner
                .on_disabled_hover_text(radial_note);
        });
        if linear != was_linear {
            if linear {
                gradient.angle = Some(gradient.angle.unwrap_or(0.0));
                gradient.path = Some(ChartGradientPath::Linear);
            } else {
                gradient.angle = None;
                if !matches!(gradient.path, Some(ChartGradientPath::Circle | ChartGradientPath::Rect | ChartGradientPath::Shape)) {
                    gradient.path = Some(ChartGradientPath::Circle);
                }
            }
            changed = true;
        }
        if linear {
            changed |= chart_number_f32(ui, "Angle (0–359°)", &mut gradient.angle);
        } else {
            // Imported radial paths round-trip untouched until the renderer draws them.
            let mut path = gradient.path.unwrap_or(ChartGradientPath::Circle);
            let old = path;
            ui.add_enabled_ui(false, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (value, label) in
                        [(ChartGradientPath::Circle, "Circle"), (ChartGradientPath::Rect, "Rectangle"), (ChartGradientPath::Shape, "Shape")]
                    {
                        ui.radio_value(&mut path, value, crate::widgets::tr(ui, label));
                    }
                });
            });
            ui.small(radial_note);
            if path != old {
                gradient.path = Some(path);
                changed = true;
            }
        }
    });
    chart_section(ui, "Stops", |ui| {
        ui.small(crate::widgets::tr(ui, "Two to ten stops, from 0% to 100%."));
        changed |= chart_gradient_stops(ui, gradient);
    });
    if changed {
        match gradient.sanitized() {
            Some(clean) => *gradient = clean,
            None => {
                // An invalid draft (e.g. a stop past 100%) is not committed.
                *gradient = original;
                return false;
            }
        }
    }
    changed
}

fn chart_gradient_stops(ui: &mut Ui, gradient: &mut ChartGradient) -> bool {
    let mut changed = false;
    let count = gradient.stops.len();
    let can_remove = count > 2;
    for index in 0..count {
        let remove = ui
            .push_id(("gradient_stop", index), |ui| {
                let stop = &mut gradient.stops[index];
                ui.label(format!("{} {}", crate::widgets::tr(ui, "Stop"), index + 1));
                let mut position = Some(f64::from(stop.pos) / 10.0);
                if chart_number(ui, "Position (%)", &mut position) {
                    stop.pos = (position.unwrap_or(0.0).clamp(0.0, 100.0) * 10.0).round() as u16;
                    changed = true;
                }
                let color_label = format!("{} {} — {}", crate::widgets::tr(ui, "Stop"), index + 1, crate::widgets::tr(ui, "Color"));
                let mut color = Some(stop.color);
                if chart_effect_color(ui, &color_label, &mut color) {
                    if let Some(color) = color {
                        stop.color = color;
                    }
                    changed = true;
                }
                changed |= chart_gradient_stop_transparency(ui, stop);
                let remove_label = format!("{} {}", crate::widgets::tr(ui, "Remove Stop"), index + 1);
                ui.add_enabled(can_remove, egui::Button::new(remove_label)).clicked()
            })
            .inner;
        if remove {
            gradient.stops.remove(index);
            changed = true;
            break;
        }
    }
    if ui.add_enabled(gradient.stops.len() < 10, egui::Button::new(crate::widgets::tr(ui, "Add Stop"))).clicked() {
        let pos = (0..=10).map(|i| i * 100).find(|pos| !gradient.stops.iter().any(|stop| stop.pos == *pos)).unwrap_or(500);
        let color = gradient.stops.last().map_or([128, 128, 128, 255], |stop| stop.color);
        gradient.stops.push(ChartGradientStop { pos, color, alpha: None });
        changed = true;
    }
    changed
}

/// Excel shows transparency, while the model stores the inverse opacity. Store the chosen opacity
/// once: the percentage in `alpha` when partial, with a fully opaque colour channel, so the
/// renderer and the XLSX writer agree and opacity is not multiplied twice.
fn chart_gradient_stop_transparency(ui: &mut Ui, stop: &mut ChartGradientStop) -> bool {
    let effective = stop.alpha.unwrap_or_else(|| (u32::from(stop.color[3]) * 100 / 255).min(100) as u8);
    let mut transparency = Some(100 - effective);
    if !chart_effect_percent(ui, "Transparency (%)", &mut transparency) {
        return false;
    }
    let alpha = 100 - transparency.unwrap_or(0).min(100);
    stop.alpha = (alpha < 100).then_some(alpha);
    stop.color[3] = 255;
    true
}

/// Commit RGB/HEX and transparency edits as commands, rather than one undo entry per slider frame.
fn chart_fill(ui: &mut Ui, value: &mut Option<[u8; 4]>) -> bool {
    let mut kind = match value {
        None => 0,
        Some(c) if c[3] == 0 => 1,
        _ => 2,
    };
    let old = kind;
    for (i, label) in [(0, "Automatic"), (1, "No Fill"), (2, "Solid Fill")] {
        ui.radio_value(&mut kind, i, crate::widgets::tr(ui, label));
    }
    if kind != old {
        *value = match kind {
            0 => None,
            1 => Some([0, 0, 0, 0]),
            _ => Some([128, 128, 128, 255]),
        };
    }
    let mut changed = kind != old;
    if kind == 2 {
        changed |= chart_color(ui, "Color", value);
    }
    changed
}

/// Palette/HEX edits preserve alpha; a transparency drag commits once when the interaction ends.
fn chart_color(ui: &mut Ui, label: &str, value: &mut Option<[u8; 4]>) -> bool {
    let mut changed = false;
    ui.push_id(label, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.allocate_ui_with_layout(vec2((ui.available_width() - 76.0).max(40.0), 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(crate::widgets::tr(ui, label)).wrap());
            });
            let preview = value.map(|c| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])).unwrap_or(Tokens::get(ui.ctx()).text_dim);
            let response = ui
                .menu_button(egui::RichText::new("■  ▾").color(preview).size(18.0), |ui| {
                    let colors = ui
                        .ctx()
                        .data_mut(|d| d.get_temp::<[u32; 12]>(egui::Id::unique("chart_theme_colors")))
                        .unwrap_or_else(|| gridcraft_engine::model::Theme::default().colors);
                    if let Some(color) = crate::widgets::color_palette(ui, &colors, crate::widgets::tr(ui, "Automatic")) {
                        *value = if color == "none" {
                            None
                        } else {
                            gridcraft_engine::model::Color::from_hex(&color)
                                .and_then(|c| c.resolve(&Default::default()))
                                .map(|c| [c[0], c[1], c[2], value.map(|v| v[3]).unwrap_or(255)])
                        };
                        changed = true;
                        ui.close();
                    }
                    ui.separator();
                    ui.label(crate::widgets::tr(ui, "HEX Color"));
                    let text = value.map(|c| format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])).unwrap_or_default();
                    let hex_label = format!("{} HEX", crate::widgets::tr(ui, label));
                    if let Some(text) = crate::widgets::committed_text_labeled(ui, ui.scope_id().with("hex"), &text, Some(120.0), &hex_label) {
                        if text.trim().is_empty() {
                            if value.is_some() {
                                *value = None;
                                changed = true;
                            }
                        } else if let Some(c) = gridcraft_engine::model::Color::from_hex(&text).and_then(|c| c.resolve(&Default::default())) {
                            let next = Some([c[0], c[1], c[2], value.map(|v| v[3]).unwrap_or(255)]);
                            if *value != next {
                                *value = next;
                                changed = true;
                            }
                        }
                    }
                })
                .response;
            let accessible = crate::widgets::tr(ui, label);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), accessible));
            response.on_hover_text(crate::widgets::tr(ui, "Choose Color…"));
        });
        if let Some(mut c) = *value {
            let slider_id = ui.scope_id().with("transparency_draft");
            let mut percent = ui.ctx().data_mut(|d| d.get_temp::<f64>(slider_id)).unwrap_or((255 - c[3]) as f64 * 100.0 / 255.0);
            let response = ui.add(egui::Slider::new(&mut percent, 0.0..=100.0).suffix("%").text(crate::widgets::tr(ui, "Transparency")));
            let commit = response.drag_stopped() || (response.changed() && !ui.input(|i| i.pointer.any_down()));
            if commit {
                ui.ctx().data_mut(|d| d.remove::<f64>(slider_id));
                c[3] = ((100.0 - percent) * 255.0 / 100.0).round() as u8;
                *value = Some(c);
                changed = true;
            } else if response.dragged() || response.has_focus() {
                ui.ctx().data_mut(|d| d.insert_temp(slider_id, percent));
            } else {
                ui.ctx().data_mut(|d| d.remove::<f64>(slider_id));
            }
        }
    });
    changed
}

/// Optional numeric override: blank/Reset restores inheritance, while stepping starts from the role's default.
fn chart_number(ui: &mut Ui, label: &str, value: &mut Option<f64>) -> bool {
    chart_number_default(ui, label, value, None)
}

fn chart_number_default(ui: &mut Ui, label: &str, value: &mut Option<f64>, default_override: Option<f64>) -> bool {
    let mut changed = false;
    ui.push_id(label, |ui| {
        ui.horizontal(|ui| {
            let short = match label {
                "Marker Size (2–72 pt)" => "Size",
                "Line Width (pt)" | "Border Width (pt)" | "Marker Border Width (pt)" | "Border Width (pt; 0 = no border)" => "Width",
                "Gap Width (0–500%)" => "Gap Width",
                "Series Overlap (-100–100%)" => "Series Overlap",
                "Position (%)" => "Position",
                _ => label,
            };
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.allocate_ui_with_layout(
                vec2((ui.available_width() - 180.0).max(40.0), 24.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.add(egui::Label::new(crate::widgets::tr(ui, short)).wrap()).on_hover_text(crate::widgets::tr(ui, label));
                },
            );
            let text = value.map(|v| v.to_string()).unwrap_or_default();
            let accessible_label = crate::widgets::tr(ui, short);
            if let Some(draft) = crate::widgets::committed_text_labeled(ui, ui.scope_id().with("value"), &text, Some(62.0), accessible_label) {
                let draft = draft.trim().replace(',', ".");
                if draft.is_empty() {
                    *value = None;
                    changed = true;
                } else if let Ok(n) = draft.parse::<f64>()
                    && n.is_finite()
                    && *value != Some(n)
                {
                    *value = Some(n);
                    changed = true;
                }
            }
            let (default, min, max, step) = if let Some(default) = default_override {
                (default, 0.0, 20.0, 0.25)
            } else if label == "Marker Size (2–72 pt)" {
                (5.0, 2.0, 72.0, 1.0)
            } else if label.ends_with("Angle (0–359°)") {
                (90.0, 0.0, 359.0, 1.0)
            } else if label.ends_with("Blur (0–150 pt)") {
                (4.0, 0.0, 150.0, 1.0)
            } else if label.ends_with("Blur (0–100 pt)") {
                (4.0, 0.0, 100.0, 1.0)
            } else if label.ends_with("Distance (0–200 pt)") {
                (3.0, 0.0, 200.0, 1.0)
            } else if label.ends_with("Size (0–150 pt)") {
                (5.0, 0.0, 150.0, 1.0)
            } else if label.ends_with("Size (%)") {
                (50.0, 0.0, 100.0, 1.0)
            } else if label.ends_with("Transparency (%)") || label.ends_with("Blur (pt)") {
                (0.0, 0.0, 100.0, 1.0)
            } else if label.ends_with("Distance (pt)") {
                (0.0, 0.0, 200.0, 1.0)
            } else if label.starts_with("Scale X (%)") || label.starts_with("Scale Y (%)") {
                (100.0, 0.0, 100.0, 1.0)
            } else if label.starts_with("Offset X (pt)") || label.starts_with("Offset Y (pt)") {
                (0.0, -100.0, 100.0, 1.0)
            } else if label.contains("(pt") {
                (0.75, 0.0, 20.0, 0.25)
            } else if label == "Gap Width (0–500%)" {
                (150.0, 0.0, 500.0, 1.0)
            } else if label == "Series Overlap (-100–100%)" {
                (0.0, -100.0, 100.0, 1.0)
            } else if label == "Position (%)" {
                (50.0, 0.0, 100.0, 1.0)
            } else if matches!(label, "Major Unit" | "Minor Unit") {
                (1.0, 0.000001, 1e100, 0.1)
            } else {
                (0.0, -1e100, 1e100, 1.0)
            };
            for (caption, delta) in [("−", -step), ("+", step)] {
                if ui.small_button(caption).clicked() {
                    *value = Some((value.unwrap_or(default) + delta).clamp(min, max));
                    changed = true;
                }
            }
            if ui.small_button(crate::widgets::tr(ui, if value.is_some() { "Reset" } else { "Auto" })).clicked() {
                *value = None;
                changed = true;
            }
        });
    });
    changed
}

/// Uses the shortest f32 spelling so controls do not display binary-conversion noise.
fn chart_number_f32(ui: &mut Ui, label: &str, value: &mut Option<f32>) -> bool {
    chart_number_f32_default(ui, label, value, None)
}

/// [`chart_number_f32`] with an explicit fallback the stepper starts from when `value` is unset.
fn chart_number_f32_default(ui: &mut Ui, label: &str, value: &mut Option<f32>, default: impl Into<Option<f64>>) -> bool {
    // Preserve the shortest f32 spelling when the shared f64 editor builds its text.
    let mut n = value.and_then(|v| v.to_string().parse::<f64>().ok());
    if chart_number_default(ui, label, &mut n, default.into()) {
        match n {
            Some(v) if !v.is_finite() || !(v as f32).is_finite() => false,
            _ => {
                *value = n.map(|v| v as f32);
                true
            }
        }
    } else {
        false
    }
}

#[cfg(test)]
mod chart_picture_tests {
    use super::*;
    use gridcraft_engine::model::{ChartDataLabels, ChartFormat, ChartPointLabels, ChartSurface};

    fn identity(name: &str) -> crate::chartview::ChartSeriesIdentity {
        crate::chartview::ChartSeriesIdentity { name: Some(name.to_string()), values: format!("Sheet1!${name}$1:${name}$3"), categories: None }
    }

    fn pick(target: PictureTarget, series: Option<Vec<crate::chartview::ChartSeriesIdentity>>, lifetime: ChartLifetime) -> PendingPicture {
        PendingPicture {
            wb: 1,
            sheet_uid: 0,
            window: 2,
            chart: 7,
            chart_lifetime: lifetime,
            target,
            series_identity: series,
            inbox: crate::Inbox::default(),
            arrived: None,
        }
    }

    #[test]
    fn a_picture_pick_is_rejected_once_its_series_shifted() {
        let before = vec![identity("A"), identity("B")];
        let after = vec![identity("B"), identity("C")];
        let life = ChartLifetime { generation: 3, series: 0 };
        let pending = pick(PictureTarget::Series(1), Some(before.clone()), life);
        assert!(!picture_pick_still_valid(&pending, &after, life), "a series that moved into the index rejects the result");
        assert!(picture_pick_still_valid(&pending, &before, life), "an unchanged series list keeps the result");
    }

    #[test]
    fn a_picture_pick_is_rejected_once_its_series_was_rebuilt() {
        let before = vec![identity("A"), identity("B")];
        let pending = pick(PictureTarget::Series(1), Some(before.clone()), ChartLifetime { generation: 3, series: 0 });
        let rebuilt = ChartLifetime { generation: 3, series: 2 };
        assert!(!picture_pick_still_valid(&pending, &before, rebuilt), "a rebuilt series with the same name and range rejects the result");
    }

    #[test]
    fn a_picture_pick_is_rejected_once_its_chart_was_replaced() {
        let pending = pick(PictureTarget::ChartArea, None, ChartLifetime { generation: 3, series: 0 });
        assert!(
            !picture_pick_still_valid(&pending, &[], ChartLifetime { generation: 4, series: 0 }),
            "a replacement reusing the chart id rejects the result"
        );
        assert!(picture_pick_still_valid(&pending, &[], ChartLifetime { generation: 3, series: 0 }), "the same chart lifetime keeps the result");
    }

    #[test]
    fn a_pending_pick_follows_its_sheet_when_a_sheet_is_inserted_before_it() {
        use gridcraft_engine::model::{Sheet, Workbook};
        let chart_sheet = std::sync::Arc::new(Sheet::new("Chart"));
        let mut wb = Workbook::new();
        wb.sheets = vec![std::sync::Arc::new(Sheet::new("Data")), chart_sheet.clone()];
        let pending = pick(PictureTarget::ChartArea, None, ChartLifetime { generation: 1, series: 0 });
        let pending = PendingPicture { sheet_uid: chart_sheet.uid.get(), ..pending };
        assert_eq!(pending_pick_sheet(&wb, &pending), Some(1), "the pick resolves its sheet at its current index");
        wb.sheets.insert(0, std::sync::Arc::new(Sheet::new("Inserted")));
        assert_eq!(pending_pick_sheet(&wb, &pending), Some(2), "inserting a sheet before it moves the pick's sheet, not the pick");
        wb.sheets.retain(|sheet| sheet.uid.get() != chart_sheet.uid.get());
        assert_eq!(pending_pick_sheet(&wb, &pending), None, "a deleted sheet drops the pick");
    }

    #[test]
    fn a_point_label_picture_clears_the_series_local_fill() {
        let mut before = ChartFormat {
            data_label_options: Some(ChartDataLabels { points: [(0u32, ChartPointLabels::default())].into_iter().collect(), ..Default::default() }),
            ..Default::default()
        };
        let local = before.series.entry(0).or_default();
        local.label_points.insert(
            0,
            ChartPointLabels {
                fill: ChartSurface { fill: Some([255, 0, 0, 255]), ..Default::default() },
                text: gridcraft_engine::model::ChartTextFormat { size: Some(14.0), ..Default::default() },
                ..Default::default()
            },
        );
        let picture = ChartPictureFill { data: std::sync::Arc::new(vec![1, 2, 3]), mime: "image/png".into(), ..Default::default() };
        let after = picture_target_format(&before, &PictureTarget::DataLabelPointSurface(0), picture).expect("the point takes the picture");
        let group = after.data_label_options.as_ref().and_then(|options| options.points.get(&0));
        assert!(group.and_then(|point| point.fill.picture.as_ref()).is_some(), "the group point keeps the chosen picture");
        let label = after.series.get(&0).and_then(|series| series.label_points.get(&0));
        assert!(label.is_none_or(|label| label.fill.fill.is_none()), "the local red label fill no longer overrides the picture");
        assert_eq!(label.and_then(|label| label.text.size), Some(14.0), "an unrelated local label property survives");
    }
}

#[cfg(test)]
mod chart_numeric_tests {
    use super::*;
    use egui_kittest::kittest::Queryable as _;
    #[test]
    fn chart_f32_width_displays_short_decimal_and_steps_from_it() {
        let mut h = egui_kittest::Harness::builder().build_ui_state(
            |ui, value: &mut Option<f32>| {
                chart_number_f32(ui, "Line Width (pt)", value);
            },
            Some(1.1),
        );
        h.run_steps(2);
        assert_eq!(h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Width").value().as_deref(), Some("1.1"));
        h.get_by_label("+").click();
        h.run_steps(2);
        assert_eq!(*h.state(), Some(1.35));
        assert_eq!(h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Width").value().as_deref(), Some("1.35"));
    }

    #[test]
    fn scale_steppers_start_from_one_hundred_percent() {
        let mut h = egui_kittest::Harness::builder().build_ui_state(
            |ui, value: &mut Option<f64>| {
                chart_number(ui, "Scale X (%)", value);
            },
            None,
        );
        h.run_steps(2);
        h.get_by_label("−").click();
        h.run_steps(2);
        assert_eq!(*h.state(), Some(99.0), "decrementing an unset scale starts from the rendered 100%");
    }

    #[test]
    fn an_f32_overflow_keeps_the_previous_width() {
        let mut h = egui_kittest::Harness::builder().build_ui_state(
            |ui, value: &mut Option<f32>| {
                chart_number_f32(ui, "Line Width (pt)", value);
            },
            Some(1.5f32),
        );
        h.run_steps(2);
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Width").focus();
        h.input_mut().events.push(egui::Event::Text("1e400".into()));
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(*h.state(), Some(1.5), "an overflowing entry does not replace the width");
    }

    #[test]
    fn tile_offset_steppers_use_the_offset_range() {
        let mut h = egui_kittest::Harness::builder().build_ui_state(
            |ui, value: &mut Option<f32>| {
                chart_number_f32(ui, "Offset X (pt)", value);
            },
            Some(50.0),
        );
        h.run_steps(2);
        h.get_by_label("+").click();
        h.run_steps(2);
        assert_eq!(*h.state(), Some(51.0), "a positive offset steps up instead of clamping to the generic point range");

        let mut h = egui_kittest::Harness::builder().build_ui_state(
            |ui, value: &mut Option<f32>| {
                chart_number_f32(ui, "Offset Y (pt)", value);
            },
            Some(-50.0),
        );
        h.run_steps(2);
        h.get_by_label("+").click();
        h.run_steps(2);
        assert_eq!(*h.state(), Some(-49.0), "a negative offset keeps its negative range");
    }

    #[test]
    fn point_selectors_stop_at_the_u16_override_limit() {
        assert_eq!(point_selector_count(7), 7);
        assert_eq!(point_selector_count(100_000), MAX_POINT_SELECTOR);
        let mut seen = std::collections::BTreeSet::new();
        for point in 1..=point_selector_count(100_000) {
            assert!(seen.insert((point - 1) as u32), "point {point} must address its own override");
        }
        assert_eq!(seen.len(), MAX_POINT_SELECTOR);
    }

    #[test]
    fn element_effects_style_the_box_of_the_legend_and_labels() {
        let mut format = gridcraft_engine::model::ChartFormat::default();
        let legend = chart_element_box_effects(&mut format, crate::chartview::ChartElement::Legend, 0).expect("legend box effects");
        legend.outer_shadow = Some(chart_default_outer_shadow());
        assert!(!format.legend.effects.is_default(), "Legend Effects edits the legend box, not the legend text");
        assert!(!format.text.contains_key("legend"), "Text Effects keeps the glyph role");

        let labels = chart_element_box_effects(&mut format, crate::chartview::ChartElement::DataLabels, 0).expect("label box effects");
        labels.glow = Some(ChartGlow { color: Some([1, 2, 3, 255]), alpha: Some(50), radius: Some(4.0) });
        assert!(!format.data_label_options.as_ref().unwrap().fill.effects.is_default());
        let point = chart_element_box_effects(&mut format, crate::chartview::ChartElement::DataLabels, 2).expect("point label box effects");
        point.soft_edge = Some(ChartSoftEdge { radius: 3.0 });
        let options = format.data_label_options.as_ref().unwrap();
        assert!(!options.points[&1].fill.effects.is_default(), "a selected point's Effects targets its own label box");
        assert_eq!(options.fill.effects.soft_edge, None, "the chart-wide label box keeps its own effects");
    }

    #[test]
    fn picture_files_are_read_through_a_byte_limit() {
        let path = std::env::temp_dir().join(format!("gridcraft-chart-limit-{}.bin", std::process::id()));
        std::fs::write(&path, vec![7u8; 16]).unwrap();
        let path = path.to_string_lossy().into_owned();
        assert!(read_picture_file(&path, 8).is_err(), "a file past the limit is rejected");
        assert_eq!(read_picture_file(&path, 16).unwrap().len(), 16, "a file at the limit is read whole");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn chart_picture_files_must_decode_before_replacing_the_fill() {
        let dir = std::env::temp_dir();
        let bad = dir.join(format!("gridcraft-chart-bad-{}.png", std::process::id()));
        std::fs::write(&bad, b"\x89PNG\r\n\x1a\n").unwrap();
        let result = chart_picture_from_path(&bad.to_string_lossy());
        let _ = std::fs::remove_file(&bad);
        assert!(result.is_err(), "a signature-only PNG is rejected before it replaces the fill");

        let good = dir.join(format!("gridcraft-chart-good-{}.png", std::process::id()));
        let mut bytes = Vec::new();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        std::fs::write(&good, &bytes).unwrap();
        let result = chart_picture_from_path(&good.to_string_lossy());
        let _ = std::fs::remove_file(&good);
        let (fill, name) = result.expect("a valid PNG loads");
        assert_eq!(fill.mime, "image/png");
        assert_eq!(name, good.file_name().unwrap().to_str().unwrap());
    }

    #[test]
    fn chart_marker_step_buttons_work_from_automatic_and_respect_bounds() {
        let mut h = egui_kittest::Harness::builder().build_ui_state(
            |ui, value: &mut Option<f64>| {
                chart_number(ui, "Marker Size (2–72 pt)", value);
            },
            None,
        );
        h.run_steps(2);
        h.get_by_label("+").click();
        h.run_steps(2);
        assert_eq!(*h.state(), Some(6.0));
        h.get_by_label("−").click();
        h.run_steps(2);
        assert_eq!(*h.state(), Some(5.0));
        *h.state_mut() = Some(72.0);
        h.run_steps(2);
        h.get_by_label("+").click();
        h.run_steps(2);
        assert_eq!(*h.state(), Some(72.0));
        h.get_by_label("Reset").click();
        h.run_steps(2);
        assert_eq!(*h.state(), None);
        h.get_by_label("−").click();
        h.run_steps(2);
        assert_eq!(*h.state(), Some(4.0));
    }
}
