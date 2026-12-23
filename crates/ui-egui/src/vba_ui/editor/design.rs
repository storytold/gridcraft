//! Isolated per-form drafts and explicit command-based layout persistence.
use super::{Action, Kind, Page, Snapshot};
use crate::{SheetApp, theme::Tokens};
use gridcraft_engine::vba::designer::Document;
use serde_json::{Value, json};
use std::collections::VecDeque;

mod canvas;
const MAX_OPEN: usize = 8;
#[derive(Default)]
struct History {
    undo: VecDeque<String>,
    redo: VecDeque<String>,
}
fn push(queue: &mut VecDeque<String>, text: String) {
    queue.push_back(text);
    let mut bytes = queue.iter().map(String::len).sum::<usize>();
    while queue.len() > 20 || bytes > 1 << 20 {
        if let Some(old) = queue.pop_front() {
            bytes = bytes.saturating_sub(old.len());
        } else {
            break;
        }
    }
}
pub(super) struct Draft {
    doc: Document,
    expected: Option<String>,
    selected: Option<usize>,
    history: History,
    gesture: Option<canvas::Gesture>,
    error: Option<String>,
    discard: bool,
}
impl Draft {
    fn new(source: String, expected: Option<String>) -> Result<Self, String> {
        Ok(Self { doc: Document::parse(source)?, expected, selected: None, history: History::default(), gesture: None, error: None, discard: false })
    }
    pub(super) fn dirty(&self) -> bool {
        self.expected.as_deref() != Some(self.doc.source())
    }
    fn edit<T>(&mut self, operation: impl FnOnce(&mut Document) -> Result<T, String>) -> Option<T> {
        let mut next = self.doc.clone();
        match operation(&mut next) {
            Ok(value) => {
                if next.source() != self.doc.source() {
                    push(&mut self.history.undo, self.doc.source().into());
                    self.history.redo.clear();
                    self.doc = next;
                }
                self.error = None;
                Some(value)
            }
            Err(error) => {
                self.error = Some(error);
                None
            }
        }
    }
    fn property(&mut self, key: &str, value: Value) {
        let selected = self.selected;
        self.edit(|d| d.set(selected, key, value));
    }
    fn undo(&mut self, redo: bool) {
        let source = if redo { self.history.redo.pop_back() } else { self.history.undo.pop_back() };
        if let Some(source) = source {
            match Document::parse(source) {
                Ok(doc) => {
                    let old = self.doc.source().to_string();
                    if redo {
                        push(&mut self.history.undo, old);
                    } else {
                        push(&mut self.history.redo, old);
                    }
                    self.doc = doc;
                    self.selected = None;
                    self.gesture = None;
                }
                Err(error) => self.error = Some(error),
            }
        }
    }
}

pub(super) fn new_form(draft: &mut super::Draft, snap: &Snapshot) -> Result<(), String> {
    if draft.designs.len() >= MAX_OPEN {
        return Err("Close a saved designer first (limit 8).".into());
    }
    let name = (1..=1024)
        .map(|i| format!("UserForm{i}"))
        .find(|name| {
            !draft.modules.iter().any(|m| m.name.eq_ignore_ascii_case(name))
                && !draft.buffers.iter().any(|m| m.name.eq_ignore_ascii_case(name))
                && !snap.objects.iter().any(|m| m.name.eq_ignore_ascii_case(name))
                && !draft.designs.contains_key(&name.to_ascii_lowercase())
        })
        .ok_or("No unused form name")?;
    let doc = Document::new(&name)?;
    let key = name.to_ascii_lowercase();
    draft.designs.insert(key.clone(), Draft::new(doc.source().into(), None)?);
    draft.design_active = Some(key);
    draft.page = Page::Design;
    draft.explorer = true;
    draft.properties = true;
    Ok(())
}
pub(super) fn open(app: &mut SheetApp, draft: &mut super::Draft, name: &str) -> Result<(), String> {
    let key = name.to_ascii_lowercase();
    if draft.designs.get(&key).is_none_or(|d| !d.dirty()) {
        if !draft.designs.contains_key(&key) && draft.designs.len() >= MAX_OPEN {
            return Err("Close a saved designer first (limit 8).".into());
        }
        let value = app.run("vba.formDesign", json!({"name":name}))?;
        let source = value
            .get("source")
            .and_then(Value::as_str)
            .ok_or("Binary designers are read-only. Create a new text UserForm to use the designer.")?
            .to_string();
        draft.designs.insert(key.clone(), Draft::new(source.clone(), Some(source))?);
    }
    draft.design_active = Some(key);
    draft.page = Page::Design;
    draft.properties = true;
    draft.explorer = true;
    Ok(())
}
pub(super) fn can_save(draft: &super::Draft) -> bool {
    draft.design_active.as_ref().and_then(|key| draft.designs.get(key)).is_some_and(Draft::dirty)
}
pub(super) fn save(app: &mut SheetApp, draft: &mut super::Draft) -> Result<(), String> {
    let key = draft.design_active.clone().ok_or("No form selected")?;
    let design = draft.designs.get(&key).ok_or("No designer loaded")?;
    let name = design.doc.form().name.clone();
    let result = app.run("vba.saveFormDesign", json!({"name":name,"source":design.doc.source(),"expectedSource":design.expected}))?;
    if let Some(design) = draft.designs.get_mut(&key) {
        design.expected = Some(design.doc.source().into());
        design.error = None;
    }
    draft.record("vba.saveFormDesign", &result.to_string());
    super::refresh(app, draft)?;
    // A new designer's class now exists in the real project and can be opened in the code editor.
    if !draft.buffers.iter().any(|b| b.name.eq_ignore_ascii_case(&name)) && draft.buffers.len() < super::MAX_TABS {
        draft.open(&name, Kind::Class, None)?;
    }
    draft.page = Page::Design;
    Ok(())
}

pub(super) fn show(ui: &mut egui::Ui, draft: &mut super::Draft, snap: &Snapshot, action: &mut Option<Action>) {
    let l = snap.language;
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(!snap.busy, egui::Button::new(l.tr("New UserForm"))).clicked() {
            *action = Some(Action::NewForm);
        }
        let name = draft.design_active.as_ref().and_then(|key| draft.designs.get(key)).map(|d| d.doc.form().name.clone()).unwrap_or_default();
        let mut selected = None;
        egui::ComboBox::from_id_salt(("design_choice", snap.uid))
            .selected_text(if name.is_empty() { l.tr("Select a form") } else { &name })
            .show_ui(ui, |ui| {
                for f in &draft.forms {
                    if ui.selectable_label(f.name == name, &f.name).clicked() {
                        selected = Some(f.name.clone());
                    }
                }
                for d in draft.designs.values().filter(|d| !draft.forms.iter().any(|f| f.name.eq_ignore_ascii_case(&d.doc.form().name))) {
                    if ui.selectable_label(d.doc.form().name == name, format!("{} *", d.doc.form().name)).clicked() {
                        selected = Some(d.doc.form().name.clone());
                    }
                }
            })
            .response
            .accessible_name(l.tr("Select a form"));
        if let Some(name) = selected {
            *action = Some(Action::OpenDesign(name));
        }
    });
    let Some(key) = draft.design_active.clone() else {
        ui.label(l.tr("Create a UserForm or open a text form with Design in Project Explorer."));
        return;
    };
    let Some(d) = draft.designs.get_mut(&key) else {
        return;
    };
    let mut close = false;
    ui.add_enabled_ui(!snap.busy, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("{}{}", d.doc.form().name, if d.dirty() { " *" } else { "" }));
            if ui.add_enabled(d.dirty(), egui::Button::new(l.tr("Save form design"))).clicked() {
                *action = Some(Action::SaveDesign);
            }
            if ui.add_enabled(!d.history.undo.is_empty(), egui::Button::new(l.tr("Undo design"))).clicked() {
                d.undo(false);
            }
            if ui.add_enabled(!d.history.redo.is_empty(), egui::Button::new(l.tr("Redo design"))).clicked() {
                d.undo(true);
            }
            if ui.add_enabled(d.selected.is_some(), egui::Button::new(l.tr("Remove control"))).clicked()
                && let Some(index) = d.selected
            {
                d.edit(|doc| doc.remove(index));
                d.selected = None;
            }
            if ui.button(l.tr(if d.dirty() { "Discard design changes" } else { "Close designer" })).clicked() {
                if d.dirty() {
                    d.discard = true;
                } else {
                    close = true;
                }
            }
        });
        if d.discard {
            ui.horizontal_wrapped(|ui| {
                ui.label(l.tr("Discard unsaved form design?"));
                if ui.button(l.tr("Discard design")).clicked() {
                    close = true;
                }
                if ui.button(l.tr("Keep editing")).clicked() {
                    d.discard = false;
                }
            });
        }
        ui.small(l.tr("Saving a design resets stopped VBA variables and unloads forms. Save the XLSM to persist it."));
        if let Some(error) = &d.error {
            ui.colored_label(Tokens::get(ui.ctx()).danger, error);
        }
        egui::Panel::left(("form_toolbox", snap.uid)).resizable(false).exact_size(148.0).show(ui, |ui| {
            ui.strong(l.tr("Toolbox"));
            let parent = d
                .selected
                .and_then(|i| d.doc.form().controls.get(i).filter(|c| matches!(c.kind.as_str(), "Frame" | "Page" | "MultiPage")).map(|_| i));
            ui.small(
                parent
                    .and_then(|i| d.doc.form().controls.get(i))
                    .map(|c| format!("Container: {}", c.name))
                    .unwrap_or_else(|| "Container: UserForm".into()),
            );
            for kind in gridcraft_engine::vba::designer::KINDS {
                if ui.button(kind).accessible_name(format!("Add {kind}")).clicked()
                    && let Some(index) = d.edit(|doc| doc.insert_into(parent, kind))
                {
                    d.selected = Some(index);
                }
            }
            ui.small(l.tr("Drag to move. Drag a handle to resize. Snap: 4 pt."));
        });
        egui::CentralPanel::no_frame().show(ui, |ui| canvas::show(ui, d, snap.uid));
    });
    if close {
        draft.designs.remove(&key);
        draft.design_active = None;
    }
}

pub(super) fn properties(ui: &mut egui::Ui, draft: &mut super::Draft, snap: &Snapshot) {
    let l = snap.language;
    let Some(d) = draft.design_active.as_ref().and_then(|k| draft.designs.get_mut(k)) else {
        return;
    };
    ui.strong(l.tr("Design properties"));
    ui.add_enabled_ui(!snap.busy, |ui| {
        let mut selected = d.selected;
        egui::ComboBox::from_id_salt(("control_choice", snap.uid))
            .selected_text(selected.and_then(|i| d.doc.form().controls.get(i)).map(|c| c.name.as_str()).unwrap_or("UserForm"))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut selected, None, "UserForm");
                for (i, c) in d.doc.form().controls.iter().enumerate() {
                    ui.selectable_value(&mut selected, Some(i), &c.name);
                }
            })
            .response
            .accessible_name(l.tr("Selected design control"));
        d.selected = selected;
        let form = d.doc.form().clone();
        let control = selected.and_then(|i| form.controls.get(i));
        ui.small(l.tr("Names stay fixed to preserve existing VBA event handlers."));
        egui::ScrollArea::vertical().id_salt(("design_properties", snap.uid)).show(ui, |ui| {
            egui::Grid::new(("design_property_grid", snap.uid)).num_columns(2).striped(true).show(ui, |ui| {
                ui.label("(Name)");
                ui.label(control.map(|c| c.name.as_str()).unwrap_or(&form.name));
                ui.end_row();
                let mut caption = control.map(|c| c.caption.clone()).unwrap_or(form.caption);
                text_property(ui, d, l.tr("Caption"), "Caption", &mut caption);
                for (label, key, mut value) in if let Some(c) = control {
                    vec![("Left", "Left", c.left), ("Top", "Top", c.top), ("Width", "Width", c.width), ("Height", "Height", c.height)]
                } else {
                    vec![("Width", "ClientWidth", form.width), ("Height", "ClientHeight", form.height)]
                } {
                    let label = ui.label(l.tr(label));
                    if ui.add(egui::DragValue::new(&mut value).range(0.0..=1500.0).speed(1.0)).labelled_by(label.id).changed() {
                        d.property(key, json!(value));
                    }
                    ui.end_row();
                }
                if let Some(c) = control {
                    for (key, mut value) in [("Enabled", c.enabled), ("Visible", c.visible)] {
                        let label = ui.label(l.tr(key));
                        if ui.checkbox(&mut value, "").labelled_by(label.id).changed() {
                            d.property(key, json!(value));
                        }
                        ui.end_row();
                    }
                    if matches!(c.kind.as_str(), "TextBox" | "ComboBox") {
                        let mut text = c.value.as_str().unwrap_or_default().to_string();
                        text_property(ui, d, l.tr("Text"), "Text", &mut text);
                    }
                    let mut tag = c.tag.clone();
                    text_property(ui, d, "Tag", "Tag", &mut tag);
                    let mut tip = c.tip.clone();
                    text_property(ui, d, l.tr("ControlTipText"), "ControlTipText", &mut tip);
                    if matches!(c.kind.as_str(), "TextBox" | "CheckBox" | "OptionButton" | "ToggleButton" | "ListBox" | "ComboBox") {
                        let mut binding = c.control_source.clone();
                        text_property(ui, d, "ControlSource", "ControlSource", &mut binding);
                    }
                    if matches!(c.kind.as_str(), "ListBox" | "ComboBox") {
                        let mut binding = c.row_source.clone();
                        text_property(ui, d, "RowSource", "RowSource", &mut binding);
                    }
                }
            });
        });
    });
}
fn text_property(ui: &mut egui::Ui, d: &mut Draft, label: &str, key: &str, text: &mut String) {
    let label = ui.label(label);
    if ui.add(egui::TextEdit::singleline(text).desired_width(140.0).char_limit(65536)).labelled_by(label.id).changed() {
        d.property(key, json!(text));
    }
    ui.end_row();
}

#[cfg(test)]
mod tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) fn runtime_cases(out: &mut Vec<crate::vba_runtime_tests::Case>) {
    tests::runtime_cases(out);
}
