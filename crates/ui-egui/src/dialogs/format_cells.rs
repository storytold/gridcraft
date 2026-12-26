use egui::{Sense, Stroke, StrokeKind, vec2};
use gridcraft_engine::model::{Color as CellColor, Fill, GradientFill, GradientKind, GradientStop, PatternType, Style, Theme};

use super::show::ok_cancel;
use super::{Dialog, SheetApp, json, theme};

/// The Format Cells style draft kept across frames, and the last style written to
/// `Dialog::values["style"]`. Keeping the parsed draft avoids cloning and (de)serialising a
/// large imported gradient's stop list on every frame; the saved copy lets unchanged frames
/// skip serialisation as well.
#[derive(Clone, Debug, Default)]
pub(super) struct Draft {
    style: Option<Style>,
    saved: Option<Style>,
    /// A stop that Tab/Shift+Tab asked to focus after the list scrolls its row into the built
    /// viewport: `(stop index, focus its first control instead of its last)`.
    pending_stop_focus: Option<(usize, bool)>,
    /// The first and last built stop controls last frame: `(index, first control id, index,
    /// last control id)`, so Tab past them can jump to the next unbuilt stop.
    stop_edges: Option<(usize, egui::Id, usize, egui::Id)>,
    /// The stop whose colour popup or slider is the active edit: its samples are kept in the
    /// preview on the unchanged frames between edits, not just the frame that reported a change.
    preview_stop: Option<usize>,
}

/// Most stops the preview paints. The tessellator caps its columns at 65; sampling a huge
/// imported stop list keeps the preview and its colour resolution bounded while the visible
/// rows stay editable.
const MAX_PREVIEW_STOPS: usize = 64;

/// A preview gradient with at most [`MAX_PREVIEW_STOPS`] stops, keeping the first and last and
/// any `extra` indices (the stop being edited) so its colour shows. Sorted by position.
fn preview_gradient(g: &GradientFill, extra: &[usize]) -> GradientFill {
    if g.stops.len() <= MAX_PREVIEW_STOPS {
        return GradientFill::new(g.kind, g.stops.clone());
    }
    let last = g.stops.len() - 1;
    // Keep source order: the preview's stable sort then leaves stops that share a position in
    // the same order as the stored fill, instead of moving an appended edited stop after them.
    let mut indices: Vec<usize> = (0..MAX_PREVIEW_STOPS).map(|i| i * last / (MAX_PREVIEW_STOPS - 1)).collect();
    indices.extend(extra.iter().copied().filter(|i| *i < g.stops.len()));
    indices.sort_unstable();
    indices.dedup();
    let picked: Vec<GradientStop> = indices.into_iter().map(|i| g.stops[i]).collect();
    GradientFill::new(g.kind, picked)
}

/// Draws a colour control for `color`; returns its response and the newly picked colour when it
/// changed.
fn gradient_color_button(ui: &mut egui::Ui, color: CellColor, theme: &Theme, name: &str) -> (egui::Response, Option<CellColor>) {
    let mut rgb = color.resolve(theme).unwrap_or([0, 0, 0]);
    let resp = ui.color_edit_button_srgb(&mut rgb);
    ui.ctx().accesskit_node_builder(resp.id, |node| node.set_label(name.to_string()));
    let picked = resp.changed().then(|| CellColor::rgb(rgb[0], rgb[1], rgb[2]));
    (resp, picked)
}

/// Draws the No Fill/Solid/Gradient selector and applies the chosen mode, including an explicit
/// click on Solid while a patterned fill is active. Returns the mode the body below should show.
fn fill_mode_selector(ui: &mut egui::Ui, fill: &mut Fill, lang: crate::i18n::Language) -> usize {
    let was = if fill.is_gradient() {
        2
    } else if fill.pattern != PatternType::None {
        1
    } else {
        0
    };
    let mut mode = was;
    let mut solid_clicked = false;
    ui.horizontal(|ui| {
        let no_fill = ui.selectable_value(&mut mode, 0, lang.tr("No Fill"));
        super::show::enter_activated(ui, &no_fill);
        let solid = ui.selectable_value(&mut mode, 1, lang.tr("Solid"));
        solid_clicked = solid.clicked();
        super::show::enter_activated(ui, &solid);
        let gradient = ui.selectable_value(&mut mode, 2, lang.tr("Gradient"));
        super::show::enter_activated(ui, &gradient);
    });
    // Selecting Solid while a patterned fill is active must convert it even though both count as
    // mode 1; merely opening the tab (same mode) leaves the pattern alone.
    if mode != was || (solid_clicked && fill.pattern != PatternType::None && fill.pattern != PatternType::Solid) {
        match mode {
            0 => *fill = Fill::default(),
            1 => {
                let c = fill
                    .gradient
                    .as_ref()
                    .and_then(|g| g.stops.first())
                    .map(|s| s.color)
                    // An automatic stop leaves the solid fill invisible: fall back to the
                    // gradient mode's start colour (Accent 1) instead.
                    .filter(|c| *c != CellColor::Auto)
                    .unwrap_or_else(|| if fill.fg == CellColor::Auto { CellColor::Theme(4, 0) } else { fill.fg });
                *fill = Fill::solid(c);
            }
            _ => {
                let start = if fill.pattern == PatternType::Solid && fill.fg != CellColor::Auto { fill.fg } else { CellColor::Theme(4, 0) };
                *fill = Fill::gradient(
                    GradientKind::Linear { degree: 90.0 },
                    vec![GradientStop { position: 0.0, color: start }, GradientStop { position: 1.0, color: CellColor::Theme(0, 0) }],
                );
            }
        }
    }
    mode
}

fn fill_tab(ui: &mut egui::Ui, fill: &mut Fill, theme: &Theme, lang: crate::i18n::Language, draft: &mut Draft) {
    let mode = fill_mode_selector(ui, fill, lang);
    ui.add_space(4.0);
    match mode {
        0 => {
            ui.weak(lang.tr("No fill"));
        }
        1 => {
            ui.label(lang.tr("Background Color:"));
            if let Some(c) = crate::widgets::color_palette(ui, &theme.colors, lang.tr("No Color")) {
                *fill = if c == "none" { Fill::default() } else { Fill::solid(CellColor::from_hex(&c).unwrap_or_default()) };
            }
        }
        _ => {
            let Some(g) = fill.gradient.as_deref() else { return };
            let mut kind = g.kind;
            let mut linear = g.is_linear();
            ui.horizontal(|ui| {
                let linear_radio = ui.radio_value(&mut linear, true, lang.tr("Linear"));
                super::show::enter_activated(ui, &linear_radio);
                let path_radio = ui.radio_value(&mut linear, false, lang.tr("Path"));
                super::show::enter_activated(ui, &path_radio);
            });
            if linear != g.is_linear() {
                kind =
                    if linear { GradientKind::Linear { degree: 90.0 } } else { GradientKind::Path { left: 0.5, right: 0.5, top: 0.5, bottom: 0.5 } };
            }
            match &mut kind {
                GradientKind::Linear { degree } => {
                    ui.add(egui::Slider::new(degree, 0.0..=360.0).text(lang.tr("Angle")));
                    ui.horizontal(|ui| {
                        for (label, value) in [("Vertical", 90.0), ("Diagonal up", 315.0), ("Horizontal", 0.0), ("Diagonal down", 45.0)] {
                            let resp = ui.small_button(lang.tr(label));
                            if resp.clicked() {
                                *degree = value;
                            }
                            super::show::enter_activated(ui, &resp);
                        }
                    });
                }
                GradientKind::Path { left, right, top, bottom } => {
                    ui.horizontal(|ui| {
                        let centre = ui.small_button(lang.tr("From center"));
                        if centre.clicked() {
                            *left = 0.5;
                            *right = 0.5;
                            *top = 0.5;
                            *bottom = 0.5;
                        }
                        super::show::enter_activated(ui, &centre);
                        let corner = ui.small_button(lang.tr("From corner"));
                        if corner.clicked() {
                            *left = 0.0;
                            *right = 0.0;
                            *top = 0.0;
                            *bottom = 0.0;
                        }
                        super::show::enter_activated(ui, &corner);
                    });
                    ui.add(egui::Slider::new(left, 0.0..=1.0).text(lang.tr("Left")));
                    ui.add(egui::Slider::new(right, 0.0..=1.0).text(lang.tr("Right")));
                    ui.add(egui::Slider::new(top, 0.0..=1.0).text(lang.tr("Top")));
                    ui.add(egui::Slider::new(bottom, 0.0..=1.0).text(lang.tr("Bottom")));
                }
            }
            ui.separator();
            let count = g.stops.len();
            let mut remove = None;
            let mut add_stop = false;
            let mut editing = false;
            let mut color_edits: Vec<(usize, CellColor)> = Vec::new();
            let mut position_edits: Vec<(usize, f64)> = Vec::new();
            let row_height = ui.spacing().interact_size.y;
            let step = row_height + ui.spacing().item_spacing.y;
            // Tab moves only among the controls built this frame: from the last built stop's last
            // control it jumps to the next stop (scrolling it into the built rows and focusing
            // its first control next frame), and Shift+Tab does the same backwards.
            let prev_edges = draft.stop_edges;
            let focused_before = ui.memory(|m| m.focused());
            let (tab_next, tab_prev) = ui.input(|i| {
                let mut next = false;
                let mut prev = false;
                for event in &i.events {
                    if let egui::Event::Key { key: egui::Key::Tab, pressed: true, modifiers, .. } = event {
                        next |= !modifiers.any();
                        prev |= modifiers.shift_only();
                    }
                }
                (next, prev)
            });
            let jump = match (prev_edges, focused_before) {
                (Some((first_i, first_id, last_i, last_id)), Some(focused)) if count > 0 => {
                    if tab_next && focused == last_id && last_i + 1 < count {
                        Some((last_i + 1, true))
                    } else if tab_prev && focused == first_id && first_i > 0 {
                        Some((first_i - 1, false))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if jump.is_some() {
                // Cancel egui's Tab traversal for this frame, or it would land on `Add Stop`
                // instead of the stop outside the built rows.
                ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                draft.pending_stop_focus = jump;
            }
            let mut pending = draft.pending_stop_focus;
            let mut edges: Option<(usize, egui::Id, usize, egui::Id)> = None;
            // A long stop list scrolls inside a bounded height so it cannot push the preview and
            // the dialog's OK/Cancel footer out of the window; only the visible rows are built,
            // so an imported list of thousands of stops costs a few rows per frame.
            let max_height = (ui.available_height() - 54.0 - 48.0 - row_height).max(48.0);
            egui::ScrollArea::vertical().id_salt("gradientStops").max_height(max_height).auto_shrink([false, true]).show_rows(
                ui,
                row_height,
                count,
                |ui, rows| {
                    let top = ui.cursor().top() - rows.start as f32 * step;
                    let mut first_edge: Option<(usize, egui::Id)> = None;
                    let mut last_edge: Option<(usize, egui::Id)> = None;
                    for i in rows {
                        let Some(stop) = g.stops.get(i) else { break };
                        ui.push_id(("gradient_stop", i), |ui| {
                            ui.horizontal(|ui| {
                                // Each control names the stop it edits: "×" alone says nothing in a row of stops.
                                let stop_name = format!("{}{}", lang.tr("Gradient|Stop"), i + 1);
                                ui.label(stop_name.as_str());
                                let (color_resp, color) =
                                    gradient_color_button(ui, stop.color, theme, &format!("{} {}", stop_name, lang.tr("Fill Color")));
                                if let Some(color) = color {
                                    color_edits.push((i, color));
                                }
                                super::show::enter_activated(ui, &color_resp);
                                // A focused colour control keeps its row bound to this stop too.
                                // `has_focus` includes window focus; `Memory::has_focus` keeps the
                                // row bound when the window loses focus.
                                editing |= ui.memory(|m| m.has_focus(color_resp.id));
                                let color_id = color_resp.id;
                                let mut pct = stop.position * 100.0;
                                let resp = ui.add(egui::Slider::new(&mut pct, 0.0..=100.0).suffix("%"));
                                ui.ctx().accesskit_node_builder(resp.id, |node| node.set_label(stop_name.clone()));
                                if resp.changed() {
                                    position_edits.push((i, pct / 100.0));
                                }
                                // A dragged slider keeps keyboard focus afterwards, so the row stays
                                // bound to its stop until the edit ends.
                                if resp.dragged() {
                                    resp.request_focus();
                                }
                                // Keyboard changes set `changed` but not `dragged`; keep the row bound to
                                // the same stop while its slider still owns focus as well. Widget focus
                                // (not window focus) is what binds the row.
                                editing |= resp.dragged() || ui.memory(|m| m.has_focus(resp.id));
                                let mut last_id = resp.id;
                                if count > 2 {
                                    let remove_stop = ui.small_button("×");
                                    ui.ctx()
                                        .accesskit_node_builder(remove_stop.id, |node| node.set_label(format!("{} {stop_name}", lang.tr("Delete"))));
                                    if remove_stop.clicked() {
                                        remove = Some(i);
                                    }
                                    super::show::enter_activated(ui, &remove_stop);
                                    // Tab moves the delete button here; sorting now would point it
                                    // at the stop that took this row's place.
                                    editing |= ui.memory(|m| m.has_focus(remove_stop.id));
                                    last_id = remove_stop.id;
                                }
                                if pending.is_some_and(|(target, _)| target == i) {
                                    let want_first = pending.take().is_some_and(|(_, first)| first);
                                    ui.memory_mut(|m| m.request_focus(if want_first { color_id } else { last_id }));
                                }
                                first_edge.get_or_insert((i, color_id));
                                last_edge = Some((i, last_id));
                            });
                        });
                    }
                    if let (Some((first_i, first_id)), Some((last_i, last_id))) = (first_edge, last_edge) {
                        edges = Some((first_i, first_id, last_i, last_id));
                    }
                    if let Some((target, want_first)) = pending {
                        let rect = egui::Rect::from_min_size(
                            egui::pos2(ui.min_rect().left(), top + target as f32 * step),
                            vec2(ui.available_width().max(1.0), row_height),
                        );
                        let align = if want_first { egui::Align::Max } else { egui::Align::Min };
                        ui.scroll_to_rect_animation(rect, Some(align), egui::style::ScrollAnimation::none());
                    }
                },
            );
            draft.pending_stop_focus = pending;
            draft.stop_edges = edges;
            let add_resp = ui.small_button(lang.tr("Add Stop"));
            // The engine refuses a newly constructed gradient with more than 1,024 stops, so the
            // editor must not append past that bound either.
            if add_resp.clicked() && count < 1024 {
                add_stop = true;
            }
            super::show::enter_activated(ui, &add_resp);
            // Sorting while a stop is being dragged, keyboard-edited or has its colour popup open
            // would move a different stop under that control (the popup is bound to its row).
            editing |= ui.ctx().any_popup_open();
            if let Some((i, _)) = color_edits.first() {
                draft.preview_stop = Some(*i);
            } else if let Some((i, _)) = position_edits.first() {
                draft.preview_stop = Some(*i);
            }
            if !editing {
                draft.preview_stop = None;
            }
            // Deleting an earlier row shifts every later stop: remap the retained preview index
            // before it is used to sample this frame.
            if let Some(i) = remove {
                draft.preview_stop = match draft.preview_stop {
                    Some(p) if p == i => None,
                    Some(p) if p > i => Some(p - 1),
                    other => other,
                };
            }
            let changed = kind != g.kind || !color_edits.is_empty() || !position_edits.is_empty() || remove.is_some() || add_stop;
            let mut focus: Vec<usize> = color_edits.iter().map(|&(i, _)| i).chain(position_edits.iter().map(|&(i, _)| i)).collect();
            if let Some(i) = draft.preview_stop
                && !focus.contains(&i)
            {
                focus.push(i);
            }
            if let Some(i) = remove {
                focus.push(i);
            }
            if add_stop {
                focus.push(count);
            }
            let mut draft = changed.then(|| {
                let mut draft = g.clone();
                draft.kind = kind;
                for (i, color) in color_edits {
                    if let Some(stop) = draft.stops.get_mut(i) {
                        stop.color = color;
                    }
                }
                for (i, position) in position_edits {
                    if let Some(stop) = draft.stops.get_mut(i) {
                        stop.position = position;
                    }
                }
                if let Some(i) = remove
                    && i < draft.stops.len()
                    && draft.stops.len() > 2
                {
                    draft.stops.remove(i);
                }
                if add_stop {
                    let color = draft.stops.last().map(|s| s.color).unwrap_or(CellColor::Auto);
                    draft.stops.push(GradientStop { position: 0.5, color });
                }
                draft
            });
            // Keep the row order until the edit ends; only the preview is sorted. Once the edit
            // ends the stored fill is sorted and normalised again; an unchanged sorted fill is
            // left in place rather than cloned and re-fingerprinted every frame.
            let mut stored: Option<GradientFill> = None;
            // `focus` indexes the unsorted row order, so preview the unsorted fill and only then
            // normalise the stored one; sorting first would point those indices at other stops.
            let preview = match draft.as_mut() {
                Some(draft) if editing => preview_gradient(draft, &focus),
                Some(draft) => {
                    let preview = preview_gradient(draft, &focus);
                    stored = Some(GradientFill::new(draft.kind, std::mem::take(&mut draft.stops)));
                    preview
                }
                None if editing => preview_gradient(g, &focus),
                None if g.stops.windows(2).all(|w| w[0].position <= w[1].position) => preview_gradient(g, &focus),
                None => {
                    let preview = preview_gradient(g, &focus);
                    stored = Some(GradientFill::new(g.kind, g.stops.clone()));
                    preview
                }
            };
            let (rect, _) = ui.allocate_exact_size(vec2(240.0, 54.0), Sense::hover());
            crate::gradient::paint_rect(ui.painter(), rect, &preview, theme, false);
            let t = crate::theme::Tokens::get(ui.ctx());
            ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0, t.separator), StrokeKind::Inside);
            if let Some(normalized) = stored {
                *fill = Fill { pattern: PatternType::None, fg: CellColor::Auto, bg: CellColor::Auto, gradient: Some(normalized.into()) };
            } else if let Some(draft) = draft {
                *fill = Fill { pattern: PatternType::None, fg: CellColor::Auto, bg: CellColor::Auto, gradient: Some(draft.into()) };
            }
        }
    }
}

/// Draws the six-tab Format Cells editor (number, alignment, font, border, fill, protection); the Number tab shows a sample preview, and the style draft updates.
pub(super) fn format_cells(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool) {
    // `d.tab` stays the English name (it is what `open_dialog` and tests pass); only the drawn
    // labels are translated. The Fill tab is keyed by context: the Alignment tab's "Fill" is a
    // different word in some languages.
    let lang = app.ui.language;
    ui.horizontal(|ui| {
        for (tab, key) in [
            ("Number", "Number"),
            ("Alignment", "Alignment"),
            ("Font", "Font"),
            ("Border", "Border"),
            ("Fill", "Format Cells|Fill"),
            ("Protection", "Protection"),
        ] {
            if ui.selectable_label(d.tab == tab, lang.tr(key)).clicked() {
                d.tab = tab.to_string();
            }
        }
    });
    ui.separator();
    let mut st = match d.format_cells.style.take() {
        Some(st) => st,
        None => {
            let parsed: Option<Style> = d.values.get("style").and_then(|v| serde_json::from_value(v.clone()).ok());
            if let Some(parsed) = &parsed {
                d.format_cells.saved = Some(parsed.clone());
            }
            parsed.unwrap_or_default()
        }
    };
    let sample = app.session.active().and_then(|doc| doc.wb.active().map(|s| s.value(doc.selection.active))).unwrap_or_default();
    match d.tab.as_str() {
        "Number" => {
            let mut code = st.num_fmt.as_str().to_string();
            let mut number_format_edited = false;
            ui.columns(2, |cols| {
                cols[0].label(egui::RichText::new(lang.tr("Category:")).strong());
                for name in
                    ["General", "Number", "Currency", "Accounting", "Short Date", "Long Date", "Time", "Percentage", "Fraction", "Scientific", "Text"]
                {
                    let c = if name == "Accounting" {
                        gridcraft_engine::cmd::format::preferred_accounting_format(&app.session.prefs)
                    } else {
                        gridcraft_engine::cmd::format::format_code_for(name).to_string()
                    };
                    // Any accounting-style code counts as Accounting, as in the ribbon's Number Format
                    // box, so a cell formatted before the default currency changed stays highlighted.
                    let selected = code == c
                        || (name == "Accounting"
                            && gridcraft_engine::display::number_format(&code).kind() == gridcraft_engine::numfmt::FormatKind::Accounting);
                    if cols[0].selectable_label(selected, lang.tr(name)).clicked() {
                        code = c;
                        number_format_edited = true;
                    }
                }
                cols[1].label(egui::RichText::new(lang.tr("Sample")).strong());
                let preview = app.session.active().map(|doc| gridcraft_engine::display::format(&sample, &code, &doc.wb).text).unwrap_or_default();
                cols[1].label(egui::RichText::new(preview).font(theme::ui_font(15.0)));
                cols[1].add_space(8.0);
                let label = cols[1].label(lang.tr("Type (custom format code):"));
                number_format_edited |= cols[1].text_edit_singleline(&mut code).labelled_by(label.id).changed();
                for c in [
                    "0",
                    "0.00",
                    "#,##0",
                    "#,##0.00",
                    "#,##0;[Red]-#,##0",
                    "0%",
                    "0.00%",
                    "0.00E+00",
                    "# ?/?",
                    "m/d/yyyy",
                    "d-mmm-yy",
                    "mmmm d, yyyy",
                    "h:mm AM/PM",
                    "h:mm:ss",
                    "[h]:mm:ss",
                    "@",
                ] {
                    if cols[1].small_button(c).clicked() {
                        code = c.to_string();
                        number_format_edited = true;
                    }
                }
            });
            if number_format_edited {
                st.num_fmt = gridcraft_engine::model::NumFmt::new(&code);
            }
        }
        "Alignment" => {
            use gridcraft_engine::model::{HAlign, ReadingOrder, VAlign};
            ui.label(egui::RichText::new(lang.tr("Horizontal")).strong());
            ui.horizontal_wrapped(|ui| {
                for (h, n) in [
                    (HAlign::General, "General"),
                    (HAlign::Left, "Left"),
                    (HAlign::Center, "Center"),
                    (HAlign::Right, "Right"),
                    (HAlign::Fill, "Fill"),
                    (HAlign::Justify, "Justify"),
                    (HAlign::CenterAcross, "Center Across Selection"),
                    (HAlign::Distributed, "Distributed"),
                ] {
                    ui.radio_value(&mut st.align.h, h, lang.tr(n));
                }
            });
            ui.label(egui::RichText::new(lang.tr("Vertical")).strong());
            ui.horizontal_wrapped(|ui| {
                for (v, n) in [
                    (VAlign::Top, "Top"),
                    (VAlign::Center, "Center"),
                    (VAlign::Bottom, "Bottom"),
                    (VAlign::Justify, "Justify"),
                    (VAlign::Distributed, "Distributed"),
                ] {
                    ui.radio_value(&mut st.align.v, v, lang.tr(n));
                }
            });
            ui.label(egui::RichText::new(lang.tr("Reading direction")).strong());
            ui.horizontal_wrapped(|ui| {
                for (order, name) in
                    [(ReadingOrder::Context, "Context"), (ReadingOrder::LeftToRight, "Left to right"), (ReadingOrder::RightToLeft, "Right to left")]
                {
                    let selected = st.align.reading_order.unwrap_or_default() == order;
                    if ui.radio(selected, lang.tr(name)).clicked() {
                        st.align.reading_order = Some(order);
                    }
                }
            });
            let mut indent = st.align.indent as f32;
            ui.add(egui::Slider::new(&mut indent, 0.0..=15.0).text(lang.tr("Indent")));
            st.align.indent = indent as u8;
            let mut rot = if st.align.rotation == 255 { 0.0 } else { st.align.rotation as f32 };
            ui.add(egui::Slider::new(&mut rot, -90.0..=90.0).text(lang.tr("Orientation (degrees)")));
            st.align.rotation = rot as i16;
            ui.checkbox(&mut st.align.wrap, lang.tr("Wrap text"));
            ui.checkbox(&mut st.align.shrink, lang.tr("Shrink to fit"));
        }
        "Font" => {
            egui::ComboBox::from_label(lang.tr("Font")).selected_text(st.font.name.clone()).show_ui(ui, |ui| {
                for f in crate::fonts::families() {
                    ui.selectable_value(&mut st.font.name, f.clone(), f.clone());
                }
            });
            ui.add(egui::Slider::new(&mut st.font.size, 6.0..=72.0).text(lang.tr("Size")));
            ui.horizontal(|ui| {
                ui.checkbox(&mut st.font.bold, lang.tr("Bold"));
                ui.checkbox(&mut st.font.italic, lang.tr("Italic"));
                ui.checkbox(&mut st.font.strike, lang.tr("Strikethrough"));
            });
            use gridcraft_engine::model::{Underline, VertAlign};
            ui.horizontal(|ui| {
                for (u, n) in [
                    (Underline::None, "None"),
                    (Underline::Single, "Single"),
                    (Underline::Double, "Double"),
                    (Underline::SingleAccounting, "Single Accounting"),
                    (Underline::DoubleAccounting, "Double Accounting"),
                ] {
                    ui.radio_value(&mut st.font.underline, u, lang.tr(n));
                }
            });
            ui.horizontal(|ui| {
                ui.radio_value(&mut st.font.vert, VertAlign::Baseline, lang.tr("Normal"));
                ui.radio_value(&mut st.font.vert, VertAlign::Superscript, lang.tr("Superscript"));
                ui.radio_value(&mut st.font.vert, VertAlign::Subscript, lang.tr("Subscript"));
            });
            ui.label(lang.tr("Color:"));
            let colors = app.session.active().map(|doc| doc.wb.theme.colors).unwrap_or_default();
            if let Some(c) = crate::widgets::color_palette(ui, &colors, lang.tr("Automatic")) {
                st.font.color =
                    if c == "none" { gridcraft_engine::model::Color::Auto } else { gridcraft_engine::model::Color::from_hex(&c).unwrap_or_default() };
            }
        }
        "Border" => {
            use gridcraft_engine::model::{BorderLine, BorderStyle};
            let line = BorderLine { style: BorderStyle::Thin, color: gridcraft_engine::model::Color::Auto };
            ui.horizontal(|ui| {
                if ui.button(lang.tr("None")).clicked() {
                    st.borders = Default::default();
                }
                if ui.button(lang.tr("Outline")).clicked() {
                    st.borders.top = line;
                    st.borders.bottom = line;
                    st.borders.left = line;
                    st.borders.right = line;
                }
            });
            for (n, slot) in [
                ("Top", &mut st.borders.top),
                ("Bottom", &mut st.borders.bottom),
                ("Left", &mut st.borders.left),
                ("Right", &mut st.borders.right),
                ("Diagonal ↘", &mut st.borders.diag_down),
                ("Diagonal ↗", &mut st.borders.diag_up),
            ] {
                let n = lang.tr(n);
                ui.horizontal(|ui| {
                    ui.label(format!("{n}:"));
                    for (s, label) in [
                        (BorderStyle::None, "none"),
                        (BorderStyle::Thin, "thin"),
                        (BorderStyle::Medium, "medium"),
                        (BorderStyle::Thick, "thick"),
                        (BorderStyle::Dashed, "dashed"),
                        (BorderStyle::Dotted, "dotted"),
                        (BorderStyle::Double, "double"),
                    ] {
                        let label = lang.tr(label);
                        let response = ui.selectable_label(slot.style == s, label);
                        let selected = slot.style == s;
                        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, format!("{n} {label}")));
                        if response.clicked() {
                            slot.style = s;
                        }
                    }
                });
            }
            let theme = app.session.active().map(|doc| &doc.wb.theme).cloned().unwrap_or_default();
            crate::border_preview::sample(ui, &st.borders, &theme);
        }
        "Fill" => {
            let theme = app.session.active().map(|doc| doc.wb.theme.clone()).unwrap_or_default();
            fill_tab(ui, &mut st.fill, &theme, lang, &mut d.format_cells);
        }
        "Protection" => {
            ui.checkbox(&mut st.protection.locked, lang.tr("Locked"));
            ui.checkbox(&mut st.protection.hidden, lang.tr("Hidden"));
            ui.label(
                egui::RichText::new(
                    lang.tr("Locking cells or hiding formulas has no effect until you protect the worksheet (Review › Protect Sheet)."),
                )
                .small(),
            );
        }
        _ => {}
    }
    // Only serialise when the draft changed or on OK: unchanged frames of a large gradient do
    // no serde work, and the parsed draft in `d.format_cells` avoids re-parsing it every frame.
    let changed = *confirm || d.format_cells.saved.as_ref() != Some(&st);
    if changed && let Ok(v) = gridcraft_engine::cmd::format::format_cells_style_json(&st) {
        d.values.insert("style".into(), v);
        d.format_cells.saved = Some(st.clone());
    }
    d.format_cells.style = Some(st);
    let mut open = true;
    ok_cancel(ui, confirm, &mut open);
    if *confirm && let Some(style) = d.values.get("style").cloned() {
        app.run_or_alert("home.formatCells", json!({"style": dialog_style_patch(style)}));
    }
    if !open {
        app.dialog = None;
        *confirm = true; // closes
    }
}

fn dialog_style_patch(mut style: serde_json::Value) -> serde_json::Value {
    // These effects have no controls in this dialog. Keep each selected cell's values.
    if let Some(font) = style.get_mut("font").and_then(serde_json::Value::as_object_mut) {
        for effect in ["shadow", "condense", "extend"] {
            font.remove(effect);
        }
    }
    style
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An edited stop that shares its position with a sampled stop keeps source order, as the
    /// stored fill does after its stable sort.
    #[test]
    fn preview_keeps_source_order_at_a_shared_position() {
        let stops: Vec<GradientStop> = (0..65).map(|i| GradientStop { position: (i as f64 / 64.0).min(0.5), color: CellColor::Rgb(i) }).collect();
        let g = GradientFill::new(GradientKind::Linear { degree: 0.0 }, stops);
        let preview = preview_gradient(&g, &[63]);
        let tail: Vec<u32> = preview.stops.iter().rev().take(2).map(|s| if let CellColor::Rgb(v) = s.color { v } else { u32::MAX }).collect();
        assert_eq!(tail, vec![64, 63], "the sampled blue 64 stays before the edited red 63");
    }
}
