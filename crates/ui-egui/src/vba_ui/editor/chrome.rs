//! Compact editor command bars, using GridCraft's original code-drawn icon set.
use super::{Action, Draft, Kind, Page, Snapshot};
use crate::{
    icons::{self, Icon},
    theme::Tokens,
};
use egui::{Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, vec2};
use serde_json::json;

fn icon_button(ui: &mut Ui, icon: Icon, name: &str, enabled: bool, selected: bool) -> Response {
    ui.add_enabled_ui(enabled, |ui| {
        let t = Tokens::get(ui.ctx());
        let (rect, response) = ui.allocate_exact_size(vec2(25.0, 25.0), Sense::click());
        let fill = if response.is_pointer_button_down_on() {
            t.pressed
        } else if response.hovered() {
            t.hover
        } else {
            t.ribbon
        };
        ui.painter().rect_filled(rect, 2.0, if selected { t.accent_soft } else { fill });
        if selected {
            ui.painter().rect_stroke(rect.shrink(0.5), 2.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
        }
        let color = if !ui.is_enabled() {
            t.text_disabled
        } else if icon == Icon::Play {
            t.accent
        } else if icon == Icon::StopSquare {
            t.danger
        } else {
            t.text
        };
        icons::paint(ui.painter(), Rect::from_center_size(rect.center(), vec2(16.0, 16.0)), icon, color);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
        response.on_hover_text(name)
    })
    .inner
}

pub(super) fn title_bar(ui: &mut Ui, draft: &mut Draft, snap: &Snapshot, close: &mut bool) {
    let l = snap.language;
    let t = Tokens::get(ui.ctx());
    egui::Frame::NONE.fill(t.header_bg).inner_margin(vec2(3.0, 2.0)).show(ui, |ui| {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(20.0, 24.0), Sense::hover());
            icons::paint(ui.painter(), rect.shrink(2.0), Icon::Script, t.header_text);
            let title = format!("GridCraft — {} · {}", l.tr("VBA Editor"), snap.title);
            ui.add_sized(vec2((ui.available_width() - 62.0).max(0.0), 24.0), egui::Label::new(RichText::new(&title).color(t.header_text)).truncate())
                .on_hover_text(title);
            if icon_button(ui, Icon::Collapse, l.tr("Restore editor window"), true, false).clicked() {
                draft.maximized = false;
            }
            if icon_button(ui, Icon::Close, l.tr("Close editor"), true, false).clicked() {
                *close = true;
            }
        });
    });
}

pub(super) fn toolbar(ui: &mut Ui, draft: &mut Draft, snap: &Snapshot, action: &mut Option<Action>, close: &mut bool) {
    let l = snap.language;
    let t = Tokens::get(ui.ctx());
    egui::Frame::NONE.fill(t.ribbon).inner_margin(vec2(3.0, 2.0)).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
        ui.horizontal_wrapped(|ui| {
            if icon_button(ui, Icon::Sheet, l.tr("Back to sheet"), true, false).clicked() {
                *close = true;
            }
            ui.separator();
            if icon_button(ui, Icon::Script, l.tr("Show code"), true, draft.page == Page::Code).clicked() {
                draft.page = Page::Code;
            }
            if icon_button(ui, Icon::Button, l.tr("Show form preview"), true, draft.page == Page::Form).clicked() {
                draft.page = Page::Form;
            }
            let design = draft.page == Page::Design;
            if icon_button(
                ui,
                Icon::Save,
                l.tr(if design { "Save active form" } else { "Save module" }),
                !snap.busy && (!design || super::design::can_save(draft)),
                false,
            )
            .clicked()
            {
                *action = Some(if design { Action::SaveDesign } else { Action::Save });
            }
            if icon_button(ui, Icon::NewFile, l.tr("New module"), !snap.busy, false).clicked() {
                *action = Some(Action::New(Kind::Standard));
            }
            if icon_button(ui, Icon::Redo, l.tr("Refresh project"), !snap.busy, false).clicked() {
                *action = Some(Action::Refresh);
            }
            ui.separator();
            if icon_button(ui, Icon::Copy, l.tr("Copy source"), draft.active().is_some(), false).clicked()
                && let Some(buffer) = draft.active()
            {
                ui.ctx().copy_text(buffer.source.clone());
            }
            ui.separator();
            if icon_button(
                ui,
                Icon::Play,
                l.tr("Run selected macro"),
                (!snap.busy || super::debugger::paused(snap)) && snap.enabled && draft.saved_for_run(),
                false,
            )
            .on_hover_text(l.tr("Save or discard source edits before running a macro."))
            .clicked()
            {
                *action = Some(super::debugger::command(draft, snap, "continue"));
            }
            for (icon, label, command) in [(Icon::Step, "Step into", "step"), (Icon::Continue, "Step over", "next"), (Icon::RunTo, "Step out", "out")]
            {
                let enabled = super::debugger::paused(snap) || command == "step" && !snap.busy && snap.enabled && draft.saved_for_run();
                if icon_button(ui, icon, l.tr(label), enabled, false).clicked() {
                    *action = Some(super::debugger::command(draft, snap, if snap.busy { command } else { "start" }));
                }
            }
            if ui
                .add_enabled(
                    snap.busy && snap.debug["debugging"] == true && !super::debugger::paused(snap),
                    egui::Button::new(l.tr("Pause execution")),
                )
                .clicked()
            {
                *action = Some(Action::Command("vba.debug", json!({"action":"pause"})));
            }
            if icon_button(ui, Icon::StopSquare, l.tr("Stop"), snap.busy, false).clicked() {
                *action = Some(Action::Command("vba.cancel", json!({})));
            }
            if icon_button(ui, Icon::Undo, l.tr("Reset"), !snap.busy, false).clicked() {
                *action = Some(Action::Command("vba.reset", json!({})));
            }
            if icon_button(ui, Icon::Macro, l.tr("List macros"), !snap.busy, false).clicked() {
                *action = Some(Action::Command("vba.list", json!({})));
                draft.console = true;
            }
            ui.separator();
            if !draft.maximized && icon_button(ui, Icon::Expand, l.tr("Fill workspace"), true, false).clicked() {
                draft.maximized = true;
            }
            ui.separator();
            let text = ui.label(l.tr("Macro"));
            ui.add_enabled(!snap.busy, egui::TextEdit::singleline(&mut draft.macro_name).desired_width(175.0).char_limit(256)).labelled_by(text.id);
            if ui.add_enabled(!snap.busy, egui::Button::new(l.tr(if snap.enabled { "Disable macros" } else { "Enable Content" }))).clicked() {
                *action = Some(Action::Command("vba.enable", json!({"enabled":!snap.enabled})));
            }
        });
    });
}

pub(super) fn menus(ui: &mut Ui, draft: &mut Draft, snap: &Snapshot, action: &mut Option<Action>) {
    let l = snap.language;
    egui::MenuBar::new().ui(ui, |ui| {
        ui.menu_button(l.tr("File"), |ui| {
            if ui.add_enabled(!snap.busy, egui::Button::new(l.tr("Save module"))).clicked() {
                *action = Some(Action::Save);
                ui.close();
            }
            if ui.add_enabled(!snap.busy, egui::Button::new(l.tr("Refresh project"))).clicked() {
                *action = Some(Action::Refresh);
                ui.close();
            }
            if ui.button(l.tr("Import forms")).clicked() {
                draft.page = Page::Import;
                ui.close();
            }
        });
        ui.menu_button(l.tr("Edit"), |ui| {
            if ui.add_enabled(draft.active().is_some(), egui::Button::new(l.tr("Copy source"))).clicked() {
                if let Some(buffer) = draft.active() {
                    ui.ctx().copy_text(buffer.source.clone());
                }
                ui.close();
            }
            ui.label(l.tr("Undo, redo, cut and paste use the code field's keyboard shortcuts."));
        });
        ui.menu_button(l.tr("View"), |ui| {
            if ui.button(l.tr("Object Browser")).clicked() {
                draft.page = Page::Browser;
                ui.close();
            }
            ui.checkbox(&mut draft.maximized, l.tr("Fill workspace"));
            ui.separator();
            ui.checkbox(&mut draft.explorer, l.tr("Project Explorer"));
            ui.checkbox(&mut draft.properties, l.tr("Properties"));
            ui.checkbox(&mut draft.console, l.tr("Output"));
            if ui.button(l.tr("Code")).clicked() {
                draft.page = Page::Code;
                ui.close();
            }
            if ui.button(l.tr("Form preview")).clicked() {
                draft.page = Page::Form;
                ui.close();
            }
        });
        ui.menu_button(l.tr("Insert"), |ui| {
            if ui.add_enabled(!snap.busy, egui::Button::new(l.tr("New UserForm"))).clicked() {
                *action = Some(Action::NewForm);
                ui.close();
            }
            for (name, kind) in [("Module", Kind::Standard), ("Class module", Kind::Class)] {
                if ui.add_enabled(!snap.busy, egui::Button::new(l.tr(name))).clicked() {
                    *action = Some(Action::New(kind));
                    ui.close();
                }
            }
            if ui.button(l.tr("Import forms")).clicked() {
                draft.page = Page::Import;
                ui.close();
            }
        });
        ui.menu_button(l.tr("Debug"), |ui| {
            if ui
                .add_enabled(
                    snap.busy && snap.debug["debugging"] == true && !super::debugger::paused(snap),
                    egui::Button::new(l.tr("Pause execution")),
                )
                .clicked()
            {
                *action = Some(Action::Command("vba.debug", json!({"action":"pause"})));
                ui.close();
            }
            if ui.add_enabled(super::debugger::can_set_next(draft, snap), egui::Button::new(l.tr("Set Next Statement"))).clicked() {
                *action = Some(super::debugger::command(draft, snap, "setNext"));
                ui.close();
            }
            ui.menu_button(l.tr("Break on errors"), |ui| {
                for (mode, label) in [("none", "Never"), ("unhandled", "Unhandled errors"), ("all", "All runtime errors")] {
                    ui.add_enabled_ui(!snap.busy, |ui| {
                        ui.radio_value(&mut draft.break_on_error, mode.into(), l.tr(label));
                    });
                }
            });

            for (label, command) in [("Step into", "step"), ("Step over", "next"), ("Step out", "out"), ("Run to cursor", "runTo")] {
                let enabled = super::debugger::paused(snap) || command == "step" && !snap.busy && snap.enabled && draft.saved_for_run();
                if ui.add_enabled(enabled, egui::Button::new(l.tr(label))).clicked() {
                    *action = Some(super::debugger::command(draft, snap, if snap.busy { command } else { "start" }));
                    ui.close();
                }
            }
            for (label, panel) in [("Watches", 1), ("Immediate", 2), ("Breakpoints", 3)] {
                if ui.button(l.tr(label)).clicked() {
                    draft.debug_panel = panel;
                    draft.console = true;
                    ui.close();
                }
            }
            if ui.button(l.tr("Clear breakpoints")).clicked() {
                draft.breakpoints.clear();
                ui.close();
            }
            ui.weak(l.tr("F5 continue · F8 step · Shift+F8 step over · F9 breakpoint"));
        });
        ui.menu_button(l.tr("Run"), |ui| {
            if ui
                .add_enabled(
                    (!snap.busy || super::debugger::paused(snap)) && snap.enabled && draft.saved_for_run(),
                    egui::Button::new(l.tr("Run macro")),
                )
                .clicked()
            {
                *action = Some(super::debugger::command(draft, snap, "continue"));
                ui.close();
            }
            ui.menu_button(l.tr("Macros"), |ui| {
                for name in &draft.macros {
                    if ui.selectable_label(name == &draft.macro_name, name).clicked() {
                        draft.macro_name.clone_from(name);
                        ui.close();
                    }
                }
            });
            if ui.add_enabled(snap.busy, egui::Button::new(l.tr("Stop"))).clicked() {
                *action = Some(Action::Command("vba.cancel", json!({})));
                ui.close();
            }
            if ui.add_enabled(!snap.busy, egui::Button::new(l.tr("Reset"))).clicked() {
                *action = Some(Action::Command("vba.reset", json!({})));
                ui.close();
            }
        });
        ui.menu_button(l.tr("Tools"), |ui| {
            if ui.button(l.tr("Permissions")).clicked() {
                draft.page = Page::Permissions;
                ui.close();
            }
            if ui.add_enabled(!snap.busy, egui::Button::new(l.tr("Form import diagnostics"))).clicked() {
                *action = Some(Action::Command("vba.formDiagnostics", json!({})));
                ui.close();
            }
        });
        ui.menu_button(l.tr("Window"), |ui| {
            for (uid, title) in &snap.documents {
                if ui.add_enabled(!snap.busy, egui::Button::new(title).selected(*uid == snap.uid)).clicked() {
                    *action = Some(Action::Switch(*uid));
                    ui.close();
                }
            }
        });
        ui.menu_button(l.tr("Help"), |ui| {
            if ui.button(l.tr("Editor capabilities")).clicked() {
                draft.page = Page::Help;
                ui.close();
            }
        });
    });
}

pub(super) fn rail(ui: &mut Ui, draft: &mut Draft, snap: &Snapshot) {
    let l = snap.language;
    ui.spacing_mut().item_spacing.y = 9.0;
    if icon_button(ui, Icon::Folder, l.tr("Project Explorer"), true, draft.explorer).clicked() {
        draft.explorer = !draft.explorer;
    }
    if icon_button(ui, Icon::Settings, l.tr("Properties"), true, draft.properties).clicked() {
        draft.properties = !draft.properties;
        if draft.properties {
            draft.explorer = true;
        }
    }
    if icon_button(ui, Icon::TextBox, l.tr("Output"), true, draft.console).clicked() {
        draft.console = !draft.console;
    }

    ui.separator();
    for (name, icon, page) in [
        ("Code", Icon::Script, Page::Code),
        ("Form designer", Icon::Button, Page::Design),
        ("Form preview", Icon::Find, Page::Form),
        ("Import forms", Icon::OpenFolder, Page::Import),
        ("Object Browser", Icon::Book, Page::Browser),
        ("Permissions", Icon::Lock, Page::Permissions),
        ("Editor capabilities", Icon::Info, Page::Help),
    ] {
        if icon_button(ui, icon, l.tr(name), true, draft.page == page).clicked() {
            draft.page = page;
        }
    }
}
