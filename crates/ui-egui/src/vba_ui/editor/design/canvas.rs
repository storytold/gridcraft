use super::{Draft, push};
use crate::theme::{self, Tokens};
use egui::{Align2, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use gridcraft_engine::vba::designer::Document;

pub(super) struct Gesture {
    index: usize,
    kind: usize,
    source: String,
    rect: [f32; 4],
}
fn snap(n: f32) -> f32 {
    ((n / 4.0).round() * 4.0).clamp(0.0, 1500.0)
}
fn handle(d: &mut Draft, index: usize, kind: usize, response: &Response) {
    if response.clicked() {
        d.selected = Some(index);
    }
    if response.drag_started()
        && let Some(c) = d.doc.form().controls.get(index)
    {
        push(&mut d.history.undo, d.doc.source().into());
        d.history.redo.clear();
        d.gesture = Some(Gesture { index, kind, source: d.doc.source().into(), rect: [c.left, c.top, c.width, c.height] });
        d.selected = Some(index);
    }
    if response.dragged()
        && let Some(g) = &d.gesture
        && g.index == index
        && g.kind == kind
    {
        let Vec2 { x: dx, y: dy } = response.total_drag_delta().unwrap_or_default();
        let [left, top, width, height] = g.rect;
        let (mut x0, mut y0, mut x1, mut y1) = (left, top, left + width, top + height);
        if kind == 8 {
            x0 = snap(left + dx).min((d.doc.form().width - width).max(0.0));
            y0 = snap(top + dy).min((d.doc.form().height - height).max(0.0));
            x1 = x0 + width;
            y1 = y0 + height;
        } else {
            if [0, 6, 7].contains(&kind) {
                x0 = snap(left + dx).min((x1 - 8.0).max(0.0));
            }
            if [0, 1, 2].contains(&kind) {
                y0 = snap(top + dy).min((y1 - 8.0).max(0.0));
            }
            if [2, 3, 4].contains(&kind) {
                x1 = snap(left + width + dx).max(x0 + 8.0).min(1500.0);
            }
            if [4, 5, 6].contains(&kind) {
                y1 = snap(top + height + dy).max(y0 + 8.0).min(1500.0);
            }
        }
        if let Err(error) = d.doc.geometry(index, [x0, y0, x1 - x0, y1 - y0]) {
            d.error = Some(error);
        }
    }
    if response.drag_stopped() {
        d.gesture = None;
    }
}
pub(super) fn show(ui: &mut Ui, d: &mut Draft, uid: u64) {
    if ui.input(|i| i.key_pressed(egui::Key::Escape))
        && let Some(g) = d.gesture.take()
    {
        match Document::parse(g.source) {
            Ok(doc) => d.doc = doc,
            Err(error) => d.error = Some(error),
        }
    }
    let t = Tokens::get(ui.ctx());
    egui::ScrollArea::both().id_salt(("design_canvas", uid)).auto_shrink([false, false]).show(ui, |ui| {
        let mut form = d.doc.form().clone();
        if let Some(index) = d.selected {
            form.reveal(index);
        }
        for c in &mut form.controls {
            c.visible = true;
        }
        let (area, response) = ui.allocate_exact_size(vec2(form.width.max(24.0) + 24.0, form.height.max(24.0) + 54.0), Sense::click());
        let origin = area.min + vec2(12.0, 38.0);
        let canvas = Rect::from_min_size(origin, vec2(form.width.max(24.0), form.height.max(24.0)));
        ui.painter().rect_filled(area, 0.0, t.desk);
        ui.painter().rect_filled(canvas, 0.0, t.window);
        ui.painter().rect_stroke(canvas, 0.0, Stroke::new(1.0, t.input_border), StrokeKind::Inside);
        ui.painter().text(area.min + vec2(12.0, 10.0), Align2::LEFT_TOP, &form.caption, theme::ui_font(13.0), t.text);
        let painter = ui.painter().with_clip_rect(canvas.intersect(ui.clip_rect()));
        for row in 1..100 {
            for col in 1..100 {
                let point = origin + vec2(col as f32 * 16.0, row as f32 * 16.0);
                if canvas.contains(point) {
                    painter.circle_filled(point, 0.6, t.separator);
                }
            }
        }
        if response.clicked() {
            d.selected = None;
        }
        for (i, c) in form.controls.iter().enumerate() {
            let Some(([left, top, width, height], _, _, visible)) = form.placement(i) else { continue };
            if c.kind == "Page" || !visible {
                continue;
            }
            let rect = Rect::from_min_size(origin + vec2(left, top), vec2(width.max(1.0), height.max(1.0)));
            let clipped = rect.intersect(canvas);
            if !clipped.is_positive() {
                continue;
            }
            let text =
                if c.kind == "TextBox" || c.kind == "ComboBox" { c.value.as_str().filter(|s| !s.is_empty()).unwrap_or(&c.name) } else { &c.caption };
            painter.rect_filled(rect, 1.0, if c.kind == "CommandButton" || c.kind == "ToggleButton" { t.ribbon } else { t.input_bg });
            painter.rect_stroke(
                rect,
                1.0,
                Stroke::new(1.0, if d.doc.form().controls.get(i).is_some_and(|c| c.visible) { t.input_border } else { t.text_disabled }),
                StrokeKind::Inside,
            );
            let inset = if matches!(c.kind.as_str(), "CheckBox" | "OptionButton") { 20.0 } else { 4.0 };
            if c.kind == "CheckBox" || c.kind == "OptionButton" {
                let box_rect = Rect::from_min_size(rect.min + vec2(4.0, 4.0), vec2(11.0, 11.0));
                painter.rect_stroke(box_rect, if c.kind == "OptionButton" { 5.0 } else { 0.0 }, Stroke::new(1.0, t.text_dim), StrokeKind::Inside);
            }
            painter.with_clip_rect(clipped.shrink(2.0)).text(rect.min + vec2(inset, 4.0), Align2::LEFT_TOP, text, theme::ui_font(12.0), t.text);
            if c.kind == "ComboBox" {
                crate::icons::paint(
                    &painter,
                    Rect::from_min_size(rect.right_top() + vec2(-16.0, 4.0), vec2(12.0, 12.0)),
                    crate::icons::Icon::Chevron,
                    t.text,
                );
            }
            if c.kind == "MultiPage" {
                for (page, (child, control)) in form.children(Some(&c.name)).enumerate() {
                    let tab = Rect::from_min_size(rect.min + vec2(page as f32 * 88.0, 0.0), vec2(88.0, 24.0)).intersect(clipped);
                    painter.rect_filled(tab, 0.0, if c.value.as_u64() == Some(page as u64) { t.ribbon } else { t.input_bg });
                    painter.with_clip_rect(tab).text(tab.min + vec2(4.0, 4.0), Align2::LEFT_TOP, &control.caption, theme::ui_font(12.0), t.text);
                    let response = ui
                        .interact(tab, egui::Id::unique(("design_page", uid, &control.name)), Sense::click())
                        .accessible_name(format!("Design page {}", control.name));
                    if response.clicked() {
                        d.selected = Some(child);
                    }
                }
            }
            let r = ui
                .interact(
                    if c.kind == "MultiPage" { clipped.shrink2(vec2(0.0, 26.0)) } else { clipped },
                    egui::Id::unique(("design_control", uid, &form.name, &c.name)),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::Move);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), format!("Design control {}", c.name)));
            handle(d, i, 8, &r);
        }
        if let Some(index) = d.selected
            && let Some(c) = d.doc.form().controls.get(index).cloned()
        {
            let Some(([left, top, width, height], _, _, visible)) = form.placement(index) else { return };
            if !visible || c.kind == "Page" {
                return;
            }
            let rect = Rect::from_min_size(origin + vec2(left, top), vec2(width.max(1.0), height.max(1.0)));
            painter.rect_stroke(rect, 0.0, Stroke::new(1.5, t.accent), StrokeKind::Outside);
            let corners: [Pos2; 8] = [
                rect.left_top(),
                pos2(rect.center().x, rect.top()),
                rect.right_top(),
                pos2(rect.right(), rect.center().y),
                rect.right_bottom(),
                pos2(rect.center().x, rect.bottom()),
                rect.left_bottom(),
                pos2(rect.left(), rect.center().y),
            ];
            for (kind, point) in corners.into_iter().enumerate() {
                let r = Rect::from_center_size(point, vec2(8.0, 8.0));
                painter.rect_filled(r, 0.0, t.accent);
                painter.rect_stroke(r, 0.0, Stroke::new(1.0, t.window), StrokeKind::Inside);
                let response = ui
                    .interact(r, egui::Id::unique(("design_handle", uid, &form.name, &c.name, kind)), Sense::click_and_drag())
                    .on_hover_cursor(egui::CursorIcon::Crosshair);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), format!("Resize {} {kind}", c.name)));
                handle(d, index, kind, &response);
            }
        }
    });
}
