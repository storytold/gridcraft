//! GridCraft-only document capabilities and native dock placement. Wingman owns its
//! provider, turn, permissions, transcript, composer and panel in craft-libs.
mod code_preview;
mod composer;
mod history;
mod host;
mod panel;
pub(crate) mod script_editor;
mod vision;
mod workbook;

use crate::SheetApp;
pub use craft_wingman::set_config_dir;
use craft_wingman::{Mode, pixels, snap};
pub(crate) use panel::{ribbon_tile, show};
use serde_json::{Value, json};
impl craft_wingman::Labels for crate::i18n::Language {
    fn tr(self, key: &str) -> &str {
        // Preserve the workbook vocabulary and the existing translations of the shared UI.
        self.tr(match key {
"What would you like to do with this document?"=>"What would you like to do with this workbook?",
"Type @ to attach context or / for panel commands."=>"Type @ to attach cells or / for panel commands.",
"Remote provider: messages and attached document data are sent to this endpoint."=>"Remote provider: messages and attached workbook data are sent to this endpoint.",
"Always allow skips confirmations for edits and connected MCP tools in this thread and access mode. Wingman still asks before sending each document image."=>"Always allow skips confirmations for edits and connected MCP tools in this thread and access mode. Wingman still asks before sending each workbook image.",
"Wingman asks before sending each document image."=>"Wingman asks before sending each workbook image.",
"Connected tools can act without another prompt. The editor cannot undo external actions."=>"Connected tools can act without another prompt. GridCraft cannot undo external actions.",
"Review document edit"=>"Review workbook edit",
"Send document pixels to the configured model"=>"Send workbook pixels to the configured model",
"These arguments go to this server. External actions cannot be undone by the editor."=>"These arguments go to this server. External actions cannot be undone by GridCraft.",
"Type @ to attach context or / for commands"=>"Type @ for workbook context or / for commands",
            _=>key,
        })
    }
}

#[derive(PartialEq, Eq)]
struct Target {
    editor: Option<u64>,
    window: u64,
    doc: u64,
    sheet: u64,
    revision: u64,
    selection: gridcraft_engine::Selection,
    object: Option<gridcraft_engine::model::ObjRef>,
}

impl Target {
    fn same_destination(&self, next: &Self) -> bool {
        self.window == next.window
            && self.doc == next.doc
            && self.sheet == next.sheet
            && self.selection == next.selection
            && self.object == next.object
            && self.editor == next.editor
    }

    fn matches(&self, app: &SheetApp) -> bool {
        self.editor == script_editor::owner(app)
            && app.session.active_window() == Some(self.window)
            && self.object == app.selected_object
            && app.session.active().is_some_and(|d| {
                self.doc == d.uid
                    && self.revision == d.revision
                    && d.wb.active().is_some_and(|s| self.sheet == s.uid.get())
                    && self.selection == d.selection
            })
    }

    fn capture(app: &SheetApp) -> Option<Self> {
        let d = app.session.active()?;
        Some(Self {
            editor: script_editor::owner(app),
            window: app.session.active_window()?,
            doc: d.uid,
            sheet: d.wb.active()?.uid.get(),
            revision: d.revision,
            selection: d.selection.clone(),
            object: app.selected_object,
        })
    }
}

#[derive(Default)]
pub(crate) struct PanelState {
    runtime: craft_wingman::Wingman<host::WorkbookTurn>,
    guide: std::cell::RefCell<panel::RibbonGuide>,
    dock_rect: Option<egui::Rect>,
    launcher_id: Option<egui::Id>,
    open: bool,
}
pub(crate) fn dock_left(app: &SheetApp) -> Option<f32> {
    (app.ui.show_wingman_pane && app.wingman.open).then_some(app.wingman.dock_rect?).map(|r| r.left())
}

impl PanelState {
    pub(crate) fn toggle(&mut self, params: &Value) -> Result<Value, String> {
        let open = match params.get("on") {
            Some(v) => v.as_bool().ok_or("on must be true or false")?,
            None => !self.open,
        };
        if open && !self.open {
            self.runtime.focus_composer();
        } else if !open {
            self.close();
        }
        self.open = open;
        Ok(json!({"on": open}))
    }

    pub(crate) fn close(&mut self) {
        self.open = false;
        self.runtime.close();
        self.dock_rect = None;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Services, UiState};

    #[test]
    fn a_new_revision_keeps_the_offer_destination_but_a_new_selection_does_not() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Services::default());
        let before = Target::capture(&app).unwrap();
        app.session.execute("cell.set", json!({"cell":"A1","input":"1"})).unwrap();
        let edited = Target::capture(&app).unwrap();
        assert_ne!(before.revision, edited.revision);
        assert!(before.same_destination(&edited));
        let sheet = app.session.active().unwrap().wb.active().unwrap().name.clone();
        workbook::execute(&mut app, "select_range", &json!({"sheet":sheet,"range":"B3:C4"}), true).unwrap();
        assert!(!edited.same_destination(&Target::capture(&app).unwrap()));
    }

    #[test]
    fn opting_out_closes_parked_docks_and_survives_restart() {
        let mut session = gridcraft_engine::Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Services::default());
        app.ui = serde_json::from_value(json!({"ribbonCollapsed":true})).unwrap();
        app.follow_active_window();
        assert!(!UiState::default().show_wingman_pane);
        assert!(app.run("view.wingman", json!({"on":true})).is_err());
        app.run("options.showWingmanPane", json!({"on":true})).unwrap();
        let saved: UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert!(saved.at_startup().show_wingman_pane);
        let mut windows = vec![app.ui_window().unwrap()];
        for _ in 0..2 {
            app.run("view.wingman", json!({"on":true})).unwrap();
            windows.push(app.run("view.newWindow", json!({})).unwrap()["window"].as_u64().unwrap());
        }
        app.run("view.wingman", json!({"on":true})).unwrap();
        app.run("options.showWingmanPane", json!({"on":false})).unwrap();
        let saved: UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert!(!saved.at_startup().show_wingman_pane);
        assert!(!app.wingman.open);
        assert!(app.run("view.wingman", json!({})).is_err());
        app.enter_window(windows[0]);
        app.run("options.showWingmanPane", json!({"on":true})).unwrap();
        for id in windows {
            app.enter_window(id);
            assert!(!app.wingman.open);
        }
    }
}
