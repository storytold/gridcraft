//! Size: the chart object's Height and Width fields plus the Size and Properties launcher.
//!
//! Excel lays the fields out as a 90 px spinner (a 69 px value box with a 21 px pair of up/down
//! buttons) at x=39 of the group, one at y=13 and one at y=53, with a small dimension glyph to
//! their left and the dialog launcher on the group's caption line. The group is 140 px wide and
//! its controls 101 px; this module keeps those proportions inside the ribbon's card height.
use egui::{Align, Color32, Layout, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use gridcraft_engine::model::Chart;
use serde_json::json;

use crate::SheetApp;
use crate::icons::{self, Icon};
use crate::theme::Tokens;
use crate::widgets::tr;

use super::super::controls::act;

/// Points per inch, the unit Excel shows the chart's Height and Width in.
const POINTS_PER_INCH: f64 = 72.0;
/// The spinner step Excel uses for both fields: one hundredth of an inch.
const STEP_POINTS: f32 = 0.72;
/// What one spinner did this frame: whether it held a draft edit, and whether that edit ended.
#[derive(Default)]
struct Edit {
    active: bool,
    commit: bool,
    cancel: bool,
}

#[derive(Clone, Copy)]
struct SizeDraft {
    id: u32,
    generation: u64,
    width: f32,
    height: f32,
    width_original: f32,
    height_original: f32,
    width_edited: bool,
    height_edited: bool,
}

impl SizeDraft {
    /// Whether the model changed under an edited draft: the typed value belongs to the size the
    /// chart had when the draft started, so it must not overwrite the newer one.
    fn is_stale(&self, current: (f32, f32)) -> bool {
        (self.width_edited && self.width_original != current.0) || (self.height_edited && self.height_original != current.1)
    }
}

/// A 20 px dimension glyph: a double-headed arrow alongside the edge it measures.
fn dimension_glyph(ui: &Ui, rect: Rect, horizontal: bool, color: Color32) {
    let c = rect.center();
    let stroke = Stroke::new(1.0, color);
    let p = ui.painter();
    if horizontal {
        p.rect_stroke(Rect::from_center_size(pos2(c.x, c.y - 4.0), vec2(14.0, 6.0)), 0.0, stroke, StrokeKind::Inside);
        let (left, right, y) = (c.x - 7.0, c.x + 7.0, c.y + 6.0);
        p.line_segment([pos2(left, y), pos2(right, y)], stroke);
        for (tip, from) in [(left, left + 3.0), (right, right - 3.0)] {
            p.line_segment([pos2(tip, y), pos2(from, y - 2.0)], stroke);
            p.line_segment([pos2(tip, y), pos2(from, y + 2.0)], stroke);
        }
    } else {
        p.rect_stroke(Rect::from_center_size(pos2(c.x + 4.0, c.y), vec2(6.0, 14.0)), 0.0, stroke, StrokeKind::Inside);
        let (top, bottom, x) = (c.y - 7.0, c.y + 7.0, c.x - 6.0);
        p.line_segment([pos2(x, top), pos2(x, bottom)], stroke);
        for (tip, from) in [(top, top + 3.0), (bottom, bottom - 3.0)] {
            p.line_segment([pos2(x, tip), pos2(x - 2.0, from)], stroke);
            p.line_segment([pos2(x, tip), pos2(x + 2.0, from)], stroke);
        }
    }
}

/// Parses a typed inch value back to points. Re-entering the displayed hundredths keeps the
/// stored points, so focus and re-entry never drift the value, even at an exact eighth-inch
/// midpoint such as 315 pt (shown as 4.38").
fn parse_points(text: &str, current: f64) -> Option<f64> {
    let text = text.trim();
    let text = text.strip_suffix('"').unwrap_or(text).trim();
    let inches = text.parse::<f64>().ok()?;
    // Only the displayed text keeps the stored points: a typed value with more decimals (4.384)
    // is a new size, even when it rounds to the displayed hundredths.
    if text == format!("{:.2}", current / POINTS_PER_INCH) {
        return Some(current);
    }
    Some(inches * POINTS_PER_INCH)
}

/// One labelled spinner's identity: its caption, the widget id tag and the chart generation the
/// draft belongs to.
struct FieldSpec<'a> {
    label: &'a str,
    tag: &'static str,
    generation: u64,
    horizontal_glyph: bool,
}

/// One labelled spinner: 20 px glyph, then Excel's 69 px value box and 21 px stepper column.
fn field(ui: &mut Ui, spec: FieldSpec<'_>, value: &mut f32, edited: &mut bool, range: std::ops::RangeInclusive<f32>) -> Edit {
    let FieldSpec { label, tag, generation, horizontal_glyph } = spec;
    let t = Tokens::get(ui.ctx());
    let mut edit = Edit::default();
    let (lo, hi) = (*range.start(), *range.end());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(14.0);
        let (glyph, _) = ui.allocate_exact_size(vec2(20.0, 24.0), Sense::hover());
        dimension_glyph(ui, glyph, horizontal_glyph, t.text);
        ui.add_space(4.0);

        let (rect, _) = ui.allocate_exact_size(vec2(90.0, 24.0), Sense::hover());
        ui.painter().rect_filled(rect, 3.0, t.input_bg);
        ui.painter().rect_stroke(rect, 3.0, Stroke::new(1.0, t.input_border), StrokeKind::Inside);
        let split = rect.right() - 21.0;
        let text_rect = Rect::from_min_max(rect.min + vec2(5.0, 0.0), pos2(split - 4.0, rect.bottom()));
        let mut field_ui = ui.new_child(
            egui::UiBuilder::new().id_salt(("chart_size_field", tag, generation)).max_rect(text_rect).layout(Layout::left_to_right(Align::Center)),
        );
        // The model stays in points; the field reads and writes inches. Re-entering the displayed
        // hundredths keeps the exact points, so merely focusing the field cannot drift it.
        let current = f64::from(*value);
        let formatter = |points: f64, _: std::ops::RangeInclusive<usize>| format!("{:.2}\"", points / POINTS_PER_INCH);
        let parser = move |text: &str| parse_points(text, current);
        let resp = field_ui.add(
            egui::DragValue::new(value)
                .speed(f64::from(STEP_POINTS))
                .range(range)
                .fixed_decimals(2)
                .custom_formatter(formatter)
                .custom_parser(parser)
                .update_while_editing(false)
                .min_size(text_rect.size()),
        );
        ui.ctx().accesskit_node_builder(resp.id, |node| node.set_label(label));

        let inc_rect = Rect::from_min_max(pos2(split, rect.top()), pos2(rect.right(), rect.center().y));
        let dec_rect = Rect::from_min_max(pos2(split, rect.center().y), rect.right_bottom());
        let lang = crate::i18n::current(ui.ctx());
        for (id, r, icon, name, delta) in [
            (("inc", tag, generation), inc_rect, Icon::ChevronUp, lang.tr_fill("Increase {name}", &[("name", label)]), STEP_POINTS),
            (("dec", tag, generation), dec_rect, Icon::Chevron, lang.tr_fill("Decrease {name}", &[("name", label)]), -STEP_POINTS),
        ] {
            let button = ui.interact(r, ui.scope_id().with(id), Sense::click());
            if button.is_pointer_button_down_on() {
                ui.painter().rect_filled(r.shrink(1.0), 2.0, t.pressed);
            } else if button.hovered() {
                ui.painter().rect_filled(r.shrink(1.0), 2.0, t.hover);
            }
            if button.has_focus() {
                ui.painter().rect_stroke(r.shrink(1.0), 2.0, egui::Stroke::new(1.5, ui.visuals().selection.stroke.color), egui::StrokeKind::Inside);
            }
            icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(10.0, 10.0)), icon, t.text_dim);
            if button.clicked() {
                *value = (*value + delta).clamp(lo, hi);
                *edited = true;
                edit.commit = true;
            }
            let enabled = ui.is_enabled();
            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name.clone()));
        }

        if resp.dragged() || resp.has_focus() {
            edit.active = true;
        }
        let typed = resp.has_focus()
            && ui.input(|i| {
                i.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Key { key: egui::Key::Backspace | egui::Key::Delete, pressed: true, .. }
                    )
                })
            });
        if typed || (resp.changed() && (resp.has_focus() || resp.dragged())) {
            *edited = true;
        }
        if resp.changed() && !resp.has_focus() && !resp.dragged() {
            // AccessKit Increment/Decrement/SetValue adjust the value without keyboard focus,
            // and a typed value committed by Enter in the same frame must not be lost.
            *edited = true;
            edit.commit = true;
        }
        if resp.drag_stopped() {
            edit.commit = true;
        } else if resp.lost_focus() {
            if crate::framework::escape_pressed(ui.ctx()) {
                edit.cancel = true;
            } else {
                edit.commit = true;
            }
        }
    });
    edit
}

/// The `chart.set` parameters for a committed size, keeping only dimensions that differ from
/// `current`; `None` when nothing changed so focus loss alone never touches the document.
fn size_params(id: u32, current: (f32, f32), (width, height): (f32, f32), commit_width: bool, commit_height: bool) -> Option<serde_json::Value> {
    let mut params = json!({"chart": id});
    let mut changed = false;
    if commit_width && width != current.0 {
        params["width"] = json!(width);
        changed = true;
    }
    if commit_height && height != current.1 {
        params["height"] = json!(height);
        changed = true;
    }
    changed.then_some(params)
}

pub(super) fn draw(app: &mut SheetApp, ui: &mut Ui, id: u32, chart: &Chart) {
    let t = Tokens::get(ui.ctx());
    let generation = app
        .session
        .active_mut()
        .map(|d| {
            let sheet = d.wb.active_sheet();
            d.chart_lifetime(sheet, id).generation
        })
        .unwrap_or(0);
    let draft_key = ui.scope_id().with(("ribbon_chart_size", app.ui_window(), generation));
    let current = (chart.anchor.width, chart.anchor.height);
    let mut state = match ui.data_mut(|d| d.get_temp::<SizeDraft>(draft_key)) {
        Some(mut draft) if draft.id == id && draft.generation == generation && !draft.is_stale(current) => {
            if !draft.width_edited {
                draft.width = current.0;
                draft.width_original = current.0;
            }
            if !draft.height_edited {
                draft.height = current.1;
                draft.height_original = current.1;
            }
            draft
        }
        _ => {
            ui.data_mut(|d| d.remove::<SizeDraft>(draft_key));
            SizeDraft {
                id,
                generation,
                width: current.0,
                height: current.1,
                width_original: current.0,
                height_original: current.1,
                width_edited: false,
                height_edited: false,
            }
        }
    };
    let (mut height, mut width) = (state.height, state.width);
    let (mut height_edited, mut width_edited) = (state.height_edited, state.width_edited);
    let range = |value: f32| 20.0..=value.max(4000.0);
    let height_label = tr(ui, "Height");
    let width_label = tr(ui, "Width");
    let content = ui.max_rect();

    let (height_edit, width_edit) = ui
        .allocate_ui_with_layout(vec2(130.0, 77.0), Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.add_space(13.0);
            let height_edit = field(
                ui,
                FieldSpec { label: height_label, tag: "height", generation, horizontal_glyph: false },
                &mut height,
                &mut height_edited,
                range(current.1),
            );
            ui.add_space(16.0);
            let width_edit = field(
                ui,
                FieldSpec { label: width_label, tag: "width", generation, horizontal_glyph: true },
                &mut width,
                &mut width_edited,
                range(current.0),
            );
            (height_edit, width_edit)
        })
        .inner;
    state.height = height;
    state.width = width;
    state.height_edited = height_edited;
    state.width_edited = width_edited;

    // The dialog launcher shares the group's caption line at its right edge, as Excel does.
    let launcher = Rect::from_min_size(pos2(content.left() + 110.0, content.bottom()), vec2(20.0, 15.0));
    let button = ui.interact(launcher, ui.scope_id().with(("chart_size_launcher", id, generation)), Sense::click());
    if button.is_pointer_button_down_on() {
        ui.painter().rect_filled(launcher.shrink(1.0), 3.0, t.pressed);
    } else if button.hovered() {
        ui.painter().rect_filled(launcher.shrink(1.0), 3.0, t.hover);
    }
    let glyph = Rect::from_center_size(launcher.center(), vec2(11.0, 11.0));
    let stroke = Stroke::new(1.0, t.text);
    ui.painter().rect_stroke(glyph, 0.0, stroke, StrokeKind::Inside);
    ui.painter().line_segment([glyph.left_top() + vec2(3.0, 3.0), glyph.right_bottom() - vec2(2.0, 2.0)], stroke);
    ui.painter().line_segment([glyph.right_bottom() - vec2(2.0, 4.0), glyph.right_bottom() - vec2(2.0, 2.0)], stroke);
    ui.painter().line_segment([glyph.right_bottom() - vec2(4.0, 2.0), glyph.right_bottom() - vec2(2.0, 2.0)], stroke);
    let enabled = ui.is_enabled();
    let launcher_name = tr(ui, "Size and Properties");
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, launcher_name));
    let button = button.on_hover_text(launcher_name);
    if button.clicked() {
        app.grid.pane = Some("formatChart".into());
    }

    if height_edit.cancel || width_edit.cancel {
        ui.data_mut(|d| d.remove::<SizeDraft>(draft_key));
    } else if height_edit.commit || width_edit.commit {
        ui.data_mut(|d| d.remove::<SizeDraft>(draft_key));
        // Send only a field the user actually edited: a pristine field refreshing from the model
        // must not write its stale value back on focus loss.
        if let Some(params) =
            size_params(id, current, (state.width, state.height), width_edit.commit && state.width_edited, height_edit.commit && state.height_edited)
        {
            act(app, "chart.set", params);
        }
    } else if height_edit.active || width_edit.active || state.width_edited || state.height_edited {
        ui.data_mut(|d| d.insert_temp(draft_key, state));
    } else {
        ui.data_mut(|d| d.remove::<SizeDraft>(draft_key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reentering_the_displayed_inches_keeps_the_exact_points() {
        for points in [297.0_f64, 300.0, 315.0, 333.0, 351.0] {
            let shown = format!("{:.2}", points / POINTS_PER_INCH);
            assert_eq!(parse_points(&shown, points), Some(points), "re-entering {shown}\" keeps {points} pt");
            assert_eq!(parse_points(&format!("{shown}\""), points), Some(points), "a trailing quote is accepted");
        }
        let converted = parse_points("5.91", 300.0).unwrap();
        assert!((converted - 5.91 * POINTS_PER_INCH).abs() < 1e-9, "a new inch value converts at 72 pt/in: {converted}");
    }

    #[test]
    fn committing_an_unchanged_size_skips_chart_set() {
        assert!(size_params(3, (320.0, 240.0), (320.0, 240.0), true, true).is_none());
        assert!(size_params(3, (320.0, 240.0), (320.0, 240.0), true, false).is_none());
        let only_width = size_params(3, (320.0, 240.0), (400.0, 240.0), true, true).unwrap();
        assert_eq!(only_width, json!({"chart": 3, "width": 400.0}));
        let only_height = size_params(3, (320.0, 240.0), (320.0, 300.0), true, true).unwrap();
        assert_eq!(only_height, json!({"chart": 3, "height": 300.0}));
        // An uncommitted field is never sent even when the draft differs.
        assert!(size_params(3, (320.0, 240.0), (400.0, 300.0), false, false).is_none());
        assert_eq!(size_params(3, (320.0, 240.0), (320.0, 300.0), false, true).unwrap(), json!({"chart": 3, "height": 300.0}));
    }
}
