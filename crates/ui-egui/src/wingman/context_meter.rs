//! Local estimate of the conversation against Wingman's input (not generation) budget.
use super::{PanelState, compact};
use crate::{i18n::Language, theme::Tokens};
use egui::{Role, Sense, Stroke, Ui, WidgetInfo, vec2};
use std::f32::consts::{FRAC_PI_2, TAU};

pub(super) fn show(ui: &mut Ui, l: Language, panel: &PanelState) {
    let (agent, used, scope) = match &panel.turn {
        Some(t) if !t.manual_compact => (
            &t.agent,
            t.estimated_input,
            "Latest planned chat prompt, including instructions, tools and attachments. Snapshots, compaction or an automatic retry can change what is sent.",
        ),
        _ => {
            let Some(agent) = panel.agents.get(panel.selected) else { return };
            (
                agent,
                panel.thread.retained(),
                "Retained conversation and summary. The unsent draft and the next request’s instructions and tools are excluded.",
            )
        }
    };
    let limit = compact::budget(agent);
    let ratio = (limit > 0).then(|| used as f64 / limit as f64);
    let name = l.tr("Context");
    let label = ratio.map_or_else(|| format!("{name} —"), |r| format!("{name} {:.0}%", (r * 100.0).floor()));
    let window = agent.context_tokens();
    let detail = format!("{}: {window} · {}: {used} / {limit} {}. {}", l.tr("Full context window"), l.tr("Estimated usage"), l.tr("input tokens (reply space reserved)"), l.tr(scope));
    let theme = Tokens::get(ui.ctx());
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(label.clone(), font, theme.text);
    let side = galley.size().y.max(14.0);
    let (rect, response) = ui.allocate_exact_size(vec2(side + 4.0 + galley.size().x, side.max(24.0)), Sense::focusable_noninteractive());
    response.widget_info(|| WidgetInfo::labeled(Role::Meter, true, name));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_description(detail.as_str());
        if ratio.is_some() {
            node.set_min_numeric_value(0.0);
            node.set_max_numeric_value(limit as f64);
            node.set_numeric_value(used.min(limit) as f64);
        }
        node.set_value(label.as_str());
    });
    if ui.is_rect_visible(rect) {
        let center = egui::pos2(rect.left() + side * 0.5, rect.center().y);
        let radius = side * 0.5 - 2.0;
        ui.painter().circle_stroke(center, radius, Stroke::new(1.0, theme.text_dim));
        if let Some(r) = ratio.filter(|r| *r > 0.0) {
            let fraction = r.min(1.0) as f32;
            let segments = (32.0 * fraction).ceil() as usize;
            let points = (0..=segments)
                .map(|i| {
                    let (y, x) = (TAU * fraction * i as f32 / segments as f32 - FRAC_PI_2).sin_cos();
                    center + radius * vec2(x, y)
                })
                .collect();
            ui.painter().add(egui::Shape::line(points, Stroke::new(2.5, theme.popup_focus_ring())));
        }
        let at = egui::pos2(rect.left() + side + 4.0, rect.center().y - galley.size().y * 0.5);
        ui.painter().galley(at, galley, theme.text);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(rect, 2, Stroke::new(1.5, theme.popup_focus_ring()), egui::StrokeKind::Inside);
        egui::Tooltip::for_widget(&response).show(|ui| ui.label(&detail));
    } else {
        response.on_hover_text(detail);
    }
}
