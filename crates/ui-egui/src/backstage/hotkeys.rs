//! File › Options › Hotkeys: search any application command, record a chord, assign it or clear it.

use std::sync::Arc;

use egui::{RichText, Ui, vec2};

use super::{Language, SheetApp};
use crate::hotkeys;
use crate::theme::Tokens;

/// Display text is built only when the search changes. The catalog itself is static.
struct Row {
    id: &'static str,
    text: String,
}

#[derive(Clone, Default)]
struct Editor {
    query: String,
    rows: Option<Arc<Vec<Row>>>,
    selected: String,
    recording: bool,
    recorded: String,
    notice: String,
    success: bool,
    /// Keys already held when Record was clicked. A key still in this list is not the new chord.
    held_at_arm: Vec<egui::Key>,
}

fn editor_id() -> egui::Id {
    egui::Id::unique("gridcraft.hotkey_editor")
}

fn page_id() -> egui::Id {
    egui::Id::unique("gridcraft.hotkey_page")
}

/// The General / Hotkeys switch. Returns whether the Hotkeys page is showing.
pub(super) fn open(ui: &mut Ui, lang: Language) -> bool {
    let mut hotkeys_page = ui.data(|data| data.get_temp::<bool>(page_id()).unwrap_or(false));
    ui.horizontal(|ui| {
        if ui.selectable_label(!hotkeys_page, lang.tr("General")).clicked() {
            hotkeys_page = false;
        }
        if ui.selectable_label(hotkeys_page, lang.tr("Hotkeys")).clicked() {
            hotkeys_page = true;
        }
    });
    ui.data_mut(|data| data.insert_temp(page_id(), hotkeys_page));
    ui.add_space(12.0);
    hotkeys_page
}

/// The Hotkeys page: every application command, a recorded chord, Assign and Clear.
pub(super) fn page(app: &mut SheetApp, ui: &mut Ui) {
    let lang = app.ui.language;
    let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
    let mut editor = ui.data(|data| data.get_temp::<Editor>(editor_id()).unwrap_or_default());
    if editor.recording {
        capture(ui, &mut editor, mac);
    }
    ui.label(lang.tr("Search for a command, record a shortcut, then assign it. Clear restores the built-in shortcut."));
    ui.add_space(8.0);
    let search = ui.add(egui::TextEdit::singleline(&mut editor.query).desired_width(ui.available_width()).hint_text(lang.tr("Search commands")));
    search.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, lang.tr("Search commands")));
    if editor.recording {
        ui.memory_mut(|memory| memory.surrender_focus(search.id));
    }

    if search.changed() || editor.rows.is_none() {
        editor.rows = Some(Arc::new(matching_commands(&editor.query.to_ascii_lowercase())));
    }
    let rows = editor.rows.as_deref().map_or(&[][..], Vec::as_slice);
    let previous = editor.selected.clone();
    if !rows.iter().any(|row| row.id == editor.selected) {
        editor.selected = rows.first().map_or("", |row| row.id).to_owned();
    }

    ui.add_space(8.0);
    command_list(ui, lang, rows, &mut editor.selected);
    if editor.selected != previous {
        editor.notice.clear();
        editor.recorded.clear();
        editor.recording = false;
        editor.held_at_arm.clear();
    }
    ui.add_space(10.0);
    let selected = editor.selected.clone();
    let current = hotkeys::current_shortcut(&app.ui.command_hotkeys, &selected, mac).unwrap_or_else(|| lang.tr("None").to_string());
    ui.label(format!("{} {current}", lang.tr("Current shortcut:")));
    let pending = if editor.recording && editor.recorded.is_empty() {
        lang.tr("Press a shortcut…").to_string()
    } else {
        hotkeys::display_chord(&editor.recorded, mac).unwrap_or_else(|| lang.tr("None").to_string())
    };
    if editor.recording {
        let status = ui.strong(format!("{} {pending}", lang.tr("Recording:")));
        ui.ctx().accesskit_node_builder(status.id, |node| node.set_live(egui::accesskit::Live::Polite));
    } else {
        ui.label(format!("{} {pending}", lang.tr("Recorded:")));
    }
    if !editor.notice.is_empty() {
        let text = RichText::new(lang.tr(&editor.notice));
        let status = ui.label(if editor.success { text } else { text.color(Tokens::get(ui.ctx()).danger) });
        ui.ctx().accesskit_node_builder(status.id, |node| node.set_live(egui::accesskit::Live::Polite));
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let record = ui.add_enabled(!selected.is_empty(), egui::Button::new(lang.tr(if editor.recording { "Stop" } else { "Record" })));
        if record.clicked() {
            editor.recording = !editor.recording;
            editor.success = false;
            if editor.recording {
                // Keep clipboard events with this egui widget. With no focused host
                // widget Craft routes Copy, Cut and Paste to the window instead.
                record.request_focus();
                editor.recorded.clear();
                editor.notice.clear();
                editor.held_at_arm = ui.input(|input| input.keys_down.iter().copied().collect());
            } else {
                editor.held_at_arm.clear();
            }
        }
        if ui.add_enabled(!editor.recorded.is_empty() && !selected.is_empty(), egui::Button::new(lang.tr("Assign"))).clicked() {
            match app.run("ui.assignHotkey", serde_json::json!({"command":selected,"chord":editor.recorded})) {
                Ok(_) => {
                    editor.success = true;
                    editor.notice = "Shortcut assigned.".into();
                    editor.recorded.clear();
                    editor.recording = false;
                }
                Err(message) => {
                    editor.success = false;
                    editor.notice = message;
                }
            }
        }
        let has_override = app.ui.command_hotkeys.contains_key(&selected);
        if ui.add_enabled(has_override, egui::Button::new(lang.tr("Clear"))).clicked() {
            match app.run("ui.clearHotkey", serde_json::json!({"command":selected})) {
                Ok(_) => {
                    editor.success = true;
                    editor.notice = "Shortcut cleared.".into();
                }
                Err(message) => {
                    editor.success = false;
                    editor.notice = message;
                }
            }
        }
    });
    ui.data_mut(|data| data.insert_temp(editor_id(), editor));
}

/// Consume a fresh press, ignoring keys held before recording began.
fn capture(ui: &mut Ui, editor: &mut Editor, mac: bool) {
    let pressed = ui.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers, .. } if !editor.held_at_arm.contains(key) => {
                Some((*key, *physical_key, *modifiers))
            }
            _ => {
                let (key, _) = hotkeys::clipboard_chord(event)?;
                // A deferred paste can arrive after the platform modifier is released.
                let modifiers = egui::Modifiers { command: true, ..input.modifiers };
                (!editor.held_at_arm.contains(&key)).then_some((key, None, modifiers))
            }
        })
    });
    let outcome = if let Some((key, physical, modifiers)) = pressed {
        ui.input_mut(|input| {
            input.consume_key(modifiers, key);
            input.events.retain(|event| !matches!(hotkeys::clipboard_chord(event), Some((k, _)) if k == key));
        });
        hotkeys::record(key, physical, modifiers, mac)
    } else {
        // The press can land on a pass that never reaches this page. The key stays down.
        ui.input(|input| {
            editor.held_at_arm.retain(|key| input.keys_down.contains(key));
            hotkeys::record_held(&input.keys_down, &editor.held_at_arm, input.modifiers, mac)
        })
    };
    match outcome {
        Ok(chord) => {
            editor.recorded = chord;
            editor.notice.clear();
            editor.recording = false;
            editor.held_at_arm.clear();
        }
        Err(message) if !message.is_empty() => {
            editor.notice = message.to_string();
            editor.recording = false;
            editor.held_at_arm.clear();
        }
        Err(_) => {}
    }
}

/// Look up labels and paths without computing session-dependent command availability.
fn matching_commands(query: &str) -> Vec<Row> {
    gridcraft_engine::command_specs()
        .iter()
        .filter(|command| {
            query.is_empty()
                || command.label.to_ascii_lowercase().contains(query)
                || command.id.to_ascii_lowercase().contains(query)
                || command.menu.join(" ").to_ascii_lowercase().contains(query)
        })
        .map(|command| {
            let text =
                if command.menu.is_empty() { command.label.to_owned() } else { format!("{}    {}", command.label, command.menu.join(" › ")) };
            Row { id: command.id, text }
        })
        .collect()
}

/// Show full menu paths on hover when available width truncates a row.
fn command_list(ui: &mut Ui, lang: Language, commands: &[Row], selected: &mut String) {
    egui::ScrollArea::vertical().max_height(360.0).auto_shrink([false, false]).show(ui, |ui| {
        if commands.is_empty() {
            let empty = ui.label(lang.tr("No commands match."));
            ui.ctx().accesskit_node_builder(empty.id, |node| node.set_live(egui::accesskit::Live::Polite));
            return;
        }
        let width = ui.available_width();
        for row in commands {
            let button = egui::Button::selectable(selected == row.id, row.text.as_str()).truncate().min_size(vec2(width, 28.0));
            if ui.add(button).on_hover_text(&row.text).clicked() {
                row.id.clone_into(selected);
            }
        }
    });
}
