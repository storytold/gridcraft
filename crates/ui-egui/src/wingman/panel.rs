use crate::{SheetApp, i18n::Language, theme::Tokens};
use craft_wingman::ICON_BYTES as ICON;
use egui::{Align2, Button, Context, Rect, ScrollArea, Stroke, StrokeKind, Ui, pos2, vec2};
use serde_json::json;

pub(super) fn visual_approval(ctx: &Context, app: &SheetApp, target: &super::Target, arguments: &str) -> Result<String, String> {
    if !target.matches(app) {
        return Err("The workbook target changed. Send a new request.".into());
    }
    // Do not repeatedly scan a worksheet by title while the physical user is deciding.
    // Keep at most one short label/error, never an image or workbook, in the UI cache.
    let slot = egui::Id::unique("gridcraft.wingman.visual_approval_label");
    let key = slot.with((
        target.window,
        target.doc,
        target.revision,
        target.sheet,
        target.object,
        target.selection.active,
        target.selection.current(),
        target.selection.ranges.len(),
        arguments,
    ));
    type Cached = (egui::Id, Result<String, String>);
    if let Some((_, label)) = ctx.data(|d| d.get_temp::<Cached>(slot)).filter(|(k, _)| *k == key) {
        return label;
    }
    let label = serde_json::from_str(arguments)
        .map_err(|_| "Invalid visual inspection arguments.".to_string())
        .and_then(|args| super::workbook::resolve_visual(app, &args).map(|r| r.description))
        .map_err(|s| s.chars().take(192).map(|c| if c.is_control() { '�' } else { c }).collect::<String>());
    ctx.data_mut(|d| d.insert_temp(slot, (key, label.clone())));
    label
}

#[derive(Default)]
pub(super) struct RibbonGuide {
    section: String,
    query: String,
    offset: usize,
    page: Option<serde_json::Value>,
}

impl RibbonGuide {
    pub(super) fn show(&mut self, ui: &mut Ui, l: Language) {
        ui.collapsing(l.tr("Ribbon guide"), |ui| {
            let Ok(sections) = super::workbook::menu::sections() else {
                ui.label(l.tr("The ribbon guide is unavailable."));
                return;
            };
            let mut changed = false;
            egui::ComboBox::from_id_salt("wingman_guide_section")
                .selected_text(if self.section.is_empty() { l.tr("All sections") } else { l.tr(&self.section) })
                .show_ui(ui, |ui| {
                    changed |= ui.selectable_value(&mut self.section, String::new(), l.tr("All sections")).changed();
                    for &name in sections {
                        changed |= ui.selectable_value(&mut self.section, name.to_owned(), l.tr(name)).changed();
                    }
                });
            changed |= ui.add(egui::TextEdit::singleline(&mut self.query).char_limit(120).hint_text(l.tr("Find a control or group…"))).changed();
            if changed {
                self.offset = 0;
                self.page = None;
            }
            if self.page.is_none() {
                let section = (!self.section.is_empty()).then_some(&self.section);
                self.page = super::workbook::menu::find(&json!({"search":self.query,"section":section,"offset":self.offset})).ok();
            }
            let Some(page) = &self.page else {
                return;
            };
            ScrollArea::vertical().id_salt("wingman_guide_results").max_height(160.0).show(ui, |ui| {
                for entry in page["items"].as_array().into_iter().flatten() {
                    let get = |k: &str| entry[k].as_str().unwrap_or("");
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(l.tr(get("label")));
                        ui.weak(format!("{} › {}", l.tr(get("section")), l.tr(get("group"))));
                    });
                    let tool = get("wingmanTool");
                    if tool.is_empty() {
                        ui.small(l.tr("Manual control"));
                    } else {
                        ui.small(format!("{} · {tool}", l.tr(get("access"))));
                    }
                }
                if page["items"].as_array().is_none_or(Vec::is_empty) {
                    ui.label(l.tr("No matching controls."));
                }
            });
            let next = page["nextOffset"].as_u64().map(|n| n as usize);
            ui.horizontal(|ui| {
                if ui.add_enabled(self.offset > 0, Button::new(l.tr("Previous"))).clicked() {
                    self.offset = self.offset.saturating_sub(16);
                    self.page = None;
                }
                if ui.add_enabled(next.is_some(), Button::new(l.tr("Next"))).clicked() {
                    self.offset = next.unwrap_or(self.offset);
                    self.page = None;
                }
            });
        });
    }
}

fn icon(ctx: &Context) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique("gc_wingman_icon");
    if let Some(texture) = ctx.data(|d| d.get_temp(id)) {
        return Some(texture);
    }
    let pixels = image::load_from_memory_with_format(ICON, image::ImageFormat::Png).ok()?.into_rgba8();
    let image = egui::ColorImage::from_rgba_unmultiplied([pixels.width() as usize, pixels.height() as usize], &pixels);
    let texture = ctx.load_texture("gridcraft-wingman", image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    Some(texture)
}

/// The assistant is a peer of the command card rather than its last scrollable group.
/// Return the remaining rectangle so the ribbon's overflow arrows never cover the launcher.
pub(crate) fn ribbon_tile(app: &mut SheetApp, ui: &mut Ui, band: Rect, compact: bool) -> Rect {
    if !app.ui.show_wingman_pane || band.width() < 128.0 {
        return band;
    }
    let l = app.ui.language;
    let label = l.tr("Wingman");
    let t = Tokens::get(ui.ctx());
    let width = if compact { 88.0 } else { 74.0 };
    let tile = Rect::from_min_max(pos2(band.right() - width, band.top() + 1.0), pos2(band.right(), band.bottom() - 1.0));
    let response = ui.interact(tile, ui.make_persistent_id("wingman_tile"), egui::Sense::click());
    app.wingman.launcher_id = Some(response.id);
    let open = app.wingman.open;
    ui.painter().rect_filled(
        tile,
        if compact { 6.0 } else { 10.0 },
        if response.hovered() {
            t.hover
        } else if open {
            t.accent_soft
        } else {
            t.ribbon
        },
    );
    ui.painter().rect_stroke(
        tile,
        if compact { 6.0 } else { 10.0 },
        Stroke::new(if response.has_focus() { 2.0 } else { 1.0 }, if response.has_focus() || open { t.accent } else { t.ribbon_border }),
        StrokeKind::Inside,
    );
    let (center, side, caption, anchor) = if compact {
        (pos2(tile.left() + 14.0, tile.center().y), 20.0, pos2(tile.left() + 28.0, tile.center().y), Align2::LEFT_CENTER)
    } else {
        (tile.center() - vec2(0.0, 10.0), 32.0, tile.center() + vec2(0.0, 19.0), Align2::CENTER_CENTER)
    };
    if let Some(texture) = icon(ui.ctx()) {
        ui.painter().image(
            texture.id(),
            Rect::from_center_size(center, vec2(side, side)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }
    ui.painter().text(caption, anchor, label, crate::theme::ui_font(13.0), t.text);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, app.wingman.open, label));
    if response.on_hover_text(l.tr("Open or close the workbook assistant")).clicked() {
        app.run_or_alert("view.wingman", json!({}));
    }
    Rect::from_min_max(band.min, pos2(tile.left() - 6.0, band.bottom()))
}

pub(crate) fn show(app: &mut SheetApp, ui: &mut Ui) {
    if !app.ui.show_wingman_pane || !app.wingman.open {
        return;
    }
    // Workbook actions need the ordinary &mut SheetApp dispatch path. This panel is restored
    // before grid rendering and parks with the other per-window UI in multi-window mode.
    let mut runtime = std::mem::take(&mut app.wingman.runtime);
    let ctx = ui.ctx().clone();
    let l = app.ui.language;
    let t = Tokens::get(&ctx);
    let max = (ui.available_width() * 0.65).max(160.0);
    let panel = egui::Panel::right("wingman")
        .min_size(195.0f32.min(max))
        .default_size(330.0f32.min(max))
        .max_size(max)
        .resizable(true)
        .frame(egui::Frame::NONE.fill(t.ribbon).inner_margin(8))
        .show(ui, |ui| {
            super::history::shortcuts(app, ui, runtime.composer());
            if runtime.show_localized(ui, app, l) {
                app.wingman.open = false;
                if let Some(id) = app.wingman.launcher_id {
                    ui.memory_mut(|m| m.request_focus(id));
                }
            }
        });
    app.wingman.dock_rect = app.wingman.open.then_some(panel.response.rect);
    app.wingman.runtime = runtime;
}

#[cfg(test)]
mod shortcut_tests {
    #[test]
    fn editor_shortcuts_consume_only_the_chat_key_and_leave_other_editors_alone() {
        use crate::SheetApp;
        use craft_wingman::{Composer, Host, Wingman};
        use egui::{Event, Id, Key};
        #[derive(Default)]
        struct Widgets {
            panel: Wingman<super::super::host::WorkbookTurn>,
            chat: String,
            other: String,
            unhandled: Vec<Key>,
        }
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let app = SheetApp::new(session, crate::Services::default());
        let other_id = Id::unique("wingman.fixture.other_text");
        let mut h = egui_kittest::Harness::builder().with_context_setup(crate::framework::install_headless).build_ui_state(
            move |ui, w: &mut Widgets| {
                ui.vertical(|ui| {
                    w.panel.transcript_shortcuts(app.shortcuts_available(), ui);
                    for key in [Key::O, Key::T] {
                        if ui.input(|i| i.key_pressed(key)) {
                            w.unhandled.push(key);
                        }
                    }
                    ui.add(egui::TextEdit::singleline(&mut w.chat).id(Composer::id()));
                });
                ui.add(egui::TextEdit::singleline(&mut w.other).id(other_id));
            },
            Widgets::default(),
        );
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::CTRL };
        h.ctx.memory_mut(|m| m.request_focus(Composer::id()));
        h.event(key(Key::O));
        h.event(key(Key::T));
        h.run_steps(2);
        assert!(h.state().panel.transcript_preferences() == (true, true));
        assert!(h.state().unhandled.is_empty());
        h.ctx.memory_mut(|m| m.request_focus(other_id));
        h.event(key(Key::T));
        h.run_steps(2);
        assert!(h.state().panel.transcript_preferences().1);
        assert_eq!(h.state().unhandled, [Key::T]);
    }
}
