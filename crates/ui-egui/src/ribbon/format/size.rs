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

/// One labelled spinner: 20 px glyph, then Excel's 69 px value box and 21 px stepper column.
///
/// `dirty_id` remembers whether the user changed this field since it got focus: losing focus
/// commits only a changed draft, so merely tabbing through an untouched field cannot send its
/// stale value back over a newer one set by another path.
fn field(
    ui: &mut Ui,
    horizontal_glyph: bool,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    tag: &'static str,
    dirty_id: egui::Id,
) -> Edit {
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
        let mut field_ui = ui.new_child(egui::UiBuilder::new().max_rect(text_rect).layout(Layout::left_to_right(Align::Center)));
        // The model stays in points; the field reads and writes inches. Re-entering the displayed
        // hundredths keeps the exact points, so merely focusing the field cannot drift it.
        let current = f64::from(*value);
        let formatter = |points: f64, _: std::ops::RangeInclusive<usize>| format!("{:.2}\"", points / POINTS_PER_INCH);
        let parser = move |text: &str| {
            let text = text.trim();
            let text = text.strip_suffix('"').unwrap_or(text).trim();
            let points = text.parse::<f64>().ok()? * POINTS_PER_INCH;
            Some(if (points - current).abs() < 0.005 * POINTS_PER_INCH { current } else { points })
        };
        let resp = field_ui.add(
            egui::DragValue::new(value)
                .speed(f64::from(STEP_POINTS))
                .range(range)
                .fixed_decimals(2)
                .custom_formatter(formatter)
                .custom_parser(parser)
                .min_size(text_rect.size()),
        );
        ui.ctx().accesskit_node_builder(resp.id, |node| node.set_label(label));

        let inc_rect = Rect::from_min_max(pos2(split, rect.top()), pos2(rect.right(), rect.center().y));
        let dec_rect = Rect::from_min_max(pos2(split, rect.center().y), rect.right_bottom());
        let increase = crate::widgets::tr(ui, "Increase {label}").replace("{label}", label);
        let decrease = crate::widgets::tr(ui, "Decrease {label}").replace("{label}", label);
        for (id, r, icon, name, delta) in
            [(("inc", tag), inc_rect, Icon::ChevronUp, increase, STEP_POINTS), (("dec", tag), dec_rect, Icon::Chevron, decrease, -STEP_POINTS)]
        {
            let button = ui.interact(r, ui.scope_id().with(id), Sense::click());
            if button.is_pointer_button_down_on() {
                ui.painter().rect_filled(r.shrink(1.0), 2.0, t.pressed);
            } else if button.hovered() {
                ui.painter().rect_filled(r.shrink(1.0), 2.0, t.hover);
            }
            if button.has_focus() {
                ui.painter().rect_stroke(r.shrink(1.0), 2.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
            }
            icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(10.0, 10.0)), icon, t.text_dim);
            if button.clicked() {
                *value = (*value + delta).clamp(lo, hi);
                edit.commit = true;
            }
            let enabled = ui.is_enabled();
            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name.clone()));
        }

        let typed_id = dirty_id.with("typed");
        let typed_now = resp.has_focus()
            && ui.input(|i| {
                i.events.iter().any(|e| match e {
                    egui::Event::Text(text) | egui::Event::Paste(text) => !text.is_empty(),
                    egui::Event::Key { key: egui::Key::Backspace | egui::Key::Delete, pressed: true, .. } => true,
                    _ => false,
                })
            });
        let mut typed = ui.data_mut(|d| d.get_temp::<bool>(typed_id)).unwrap_or(false);
        if typed_now {
            typed = true;
            ui.data_mut(|d| d.insert_temp(typed_id, true));
        }
        let mut dirty = ui.data_mut(|d| d.get_temp::<bool>(dirty_id)).unwrap_or(false);
        // A committed text edit counts even when it parses back to the current value (re-entering
        // the displayed hundredths keeps the exact points but is still an explicit edit). An
        // untouched focused draft must not submit on Enter and revert a newer automation value.
        if resp.changed() || (resp.lost_focus() && typed && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
            dirty = true;
            ui.data_mut(|d| d.insert_temp(dirty_id, true));
        }
        if resp.dragged() || resp.has_focus() {
            edit.active = true;
        }
        if resp.drag_stopped() {
            // A completed drag is an explicit edit: commit it.
            edit.commit = true;
        }
        if resp.lost_focus() && dirty {
            edit.commit = true;
        }
        if resp.lost_focus() || edit.commit {
            ui.data_mut(|d| d.insert_temp(typed_id, false));
        }
        if edit.commit {
            ui.data_mut(|d| d.remove::<bool>(dirty_id));
        }
    });
    edit
}

pub(super) fn draw(app: &mut SheetApp, ui: &mut Ui, id: u32, chart: &Chart) {
    let t = Tokens::get(ui.ctx());
    // Each field keeps its own draft and commits only its own dimension: an automation command that
    // changed the other one while the edit was open is not the ribbon's to send back.
    let width_draft = ui.scope_id().with(("ribbon_chart_size_width", id));
    let height_draft = ui.scope_id().with(("ribbon_chart_size_height", id));
    let width_dirty = ui.scope_id().with(("ribbon_chart_size_width_dirty", id));
    let height_dirty = ui.scope_id().with(("ribbon_chart_size_height_dirty", id));
    let current = (chart.anchor.width, chart.anchor.height);
    let mut width = ui.data_mut(|d| d.get_temp::<f32>(width_draft)).unwrap_or(current.0);
    let mut height = ui.data_mut(|d| d.get_temp::<f32>(height_draft)).unwrap_or(current.1);
    let range = |value: f32| 20.0..=value.max(4000.0);
    let height_label = tr(ui, "Height");
    let width_label = tr(ui, "Width");
    let content = ui.max_rect();

    let (height_edit, width_edit) = ui
        .allocate_ui_with_layout(vec2(130.0, 77.0), Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.add_space(13.0);
            let height_edit = field(ui, false, height_label, &mut height, range(current.1), "height", height_dirty);
            ui.add_space(16.0);
            let width_edit = field(ui, true, width_label, &mut width, range(current.0), "width", width_dirty);
            (height_edit, width_edit)
        })
        .inner;

    // The dialog launcher shares the group's caption line at its right edge, as Excel does.
    let launcher = Rect::from_min_size(pos2(content.left() + 110.0, content.bottom()), vec2(20.0, 15.0));
    let button = ui.interact(launcher, ui.scope_id().with(("chart_size_launcher", id)), Sense::click());
    if button.is_pointer_button_down_on() {
        ui.painter().rect_filled(launcher.shrink(1.0), 3.0, t.pressed);
    } else if button.hovered() {
        ui.painter().rect_filled(launcher.shrink(1.0), 3.0, t.hover);
    }
    if button.has_focus() {
        ui.painter().rect_stroke(launcher.shrink(1.0), 3.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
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

    let mut payload = serde_json::Map::new();
    for (edit, draft, dirty, value, key) in
        [(height_edit, height_draft, height_dirty, height, "height"), (width_edit, width_draft, width_dirty, width, "width")]
    {
        if edit.commit {
            ui.data_mut(|d| d.remove::<f32>(draft));
            ui.data_mut(|d| d.remove::<bool>(dirty));
            payload.insert(key.into(), json!(value));
        } else if edit.active {
            ui.data_mut(|d| d.insert_temp(draft, value));
        } else {
            ui.data_mut(|d| d.remove::<f32>(draft));
            ui.data_mut(|d| d.remove::<bool>(dirty));
        }
    }
    if !payload.is_empty() {
        let mut params = json!({"chart": id});
        if let Some(object) = params.as_object_mut() {
            object.append(&mut payload);
        }
        act(app, "chart.set", params);
    }
}
