//! The interface state each window keeps for itself.
//!
//! [`SheetApp`]'s per-window fields (the cell draft, dialog, Backstage view, grid gestures…) hold
//! the state of one window: the engine's active window. Every other window's state is parked in a
//! [`WindowUi`] and swapped in when that window is activated or drawn, the way the engine swaps a
//! window's selection and sheet into its workbook. So a draft, a dialog or a message stays in the
//! window it belongs to.

use gridcraft_engine::core::CellRef;

use crate::{Notice, SheetApp, backstage, dialogs, editor, grid, keytips, office_scripts, text_box};

/// One window's parked interface state (see the module docs).
#[derive(Default)]
pub struct WindowUi {
    editor: Option<editor::EditState>,
    text_box_editor: Option<text_box::EditState>,
    dialog: Option<dialogs::Dialog>,
    backstage: Option<backstage::Backstage>,
    message: Option<(String, String)>,
    toast: Option<(String, f64)>,
    notice: Option<Notice>,
    grid: grid::GridState,
    name_box: Option<String>,
    keytips: keytips::KeyTips,
    selected_object: Option<gridcraft_engine::model::ObjRef>,
    tab_run: Option<(u64, usize, u32, CellRef)>,
    open_switch_windows: bool,
    /// The ribbon tab this window shows. A contextual tab depends on this window's selection, so
    /// another window's frame must not reset it.
    ribbon_tab: String,
    /// The status bar's Ready/Enter/Edit, which follows the window's cell draft.
    mode: gridcraft_engine::Mode,
    /// A key tip's control request waiting for the frame that draws this window's ribbon.
    keytip_invoke_next: Option<&'static str>,
    /// Automate › Office Scripts: this window's script list, draft and runtime state. Recording
    /// itself is the session's (`SheetApp::script_recording`), not a window's.
    office_scripts: office_scripts::Pane,
}

impl WindowUi {
    /// A new window's state. The last border, fill and font colour picked carry over, as they are
    /// the user's recent choices rather than the window's; so does the ribbon tab.
    fn fresh(like: &grid::GridState, ribbon_tab: &str) -> WindowUi {
        WindowUi {
            ribbon_tab: ribbon_tab.to_string(),
            grid: grid::GridState {
                last_border: like.last_border.clone(),
                last_fill: like.last_fill.clone(),
                last_font_color: like.last_font_color.clone(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

impl SheetApp {
    /// Exchanges the per-window fields with `w`. Destructured in full, so a field added to
    /// [`WindowUi`] can't be left out of the swap.
    fn swap_window_ui(&mut self, w: &mut WindowUi) {
        let WindowUi {
            editor,
            text_box_editor,
            dialog,
            backstage,
            message,
            toast,
            notice,
            grid,
            name_box,
            keytips,
            selected_object,
            tab_run,
            open_switch_windows,
            ribbon_tab,
            mode,
            keytip_invoke_next,
            office_scripts,
        } = w;
        std::mem::swap(&mut self.editor, editor);
        std::mem::swap(&mut self.text_box_editor, text_box_editor);
        std::mem::swap(&mut self.dialog, dialog);
        std::mem::swap(&mut self.backstage, backstage);
        std::mem::swap(&mut self.message, message);
        std::mem::swap(&mut self.toast, toast);
        std::mem::swap(&mut self.notice, notice);
        std::mem::swap(&mut self.grid, grid);
        std::mem::swap(&mut self.name_box, name_box);
        std::mem::swap(&mut self.keytips, keytips);
        std::mem::swap(&mut self.selected_object, selected_object);
        std::mem::swap(&mut self.tab_run, tab_run);
        std::mem::swap(&mut self.open_switch_windows, open_switch_windows);
        std::mem::swap(&mut self.ui.ribbon_tab, ribbon_tab);
        std::mem::swap(&mut self.session.mode, mode);
        std::mem::swap(&mut self.ui.keytip_invoke_next, keytip_invoke_next);
        std::mem::swap(&mut self.office_scripts, office_scripts);
    }

    /// The window whose interface state is in the per-window fields.
    pub fn ui_window(&self) -> Option<u64> {
        self.ui_window
    }

    /// Clears the folder-bound Office Scripts selection in every window after the session's
    /// scripts folder changed: a stale id must not save, delete or export over the new folder's
    /// script with the same id. Each pane refreshes when shown; a dirty draft stays.
    pub(crate) fn forget_scripts_selection(&mut self) {
        for w in self.parked.values_mut() {
            w.office_scripts.forget_folder_bound();
        }
        self.office_scripts.forget_folder_bound();
    }

    /// Brings the per-window fields in line with the engine's active window, after a command (or
    /// a script) switched windows: the previous window's state is parked, the active one's swapped
    /// in (a window never seen before starts fresh). A closed window's state is dropped.
    pub fn follow_active_window(&mut self) {
        let active = self.session.active_window();
        // A window hidden while parked (from another window's View › Hide) isn't drawn either:
        // its waiting key tip request goes, as it does for a window hidden as it is left.
        let session = &self.session;
        for (id, parked) in &mut self.parked {
            if session.window(*id).is_some_and(|w| w.hidden) {
                parked.keytip_invoke_next = None;
            }
        }
        if active == self.ui_window {
            return;
        }
        let Some(previous) = self.ui_window else {
            // The first window: the fields are already its state.
            self.ui_window = active;
            return;
        };
        let mut outgoing = WindowUi::fresh(&self.grid, &self.ui.ribbon_tab);
        self.swap_window_ui(&mut outgoing);
        if let Some(window) = self.session.window(previous) {
            // A hidden window isn't drawn: a key tip request waiting for its next frame would
            // fire whenever it is shown again, so it goes.
            if window.hidden {
                outgoing.keytip_invoke_next = None;
            }
            self.parked.insert(previous, outgoing);
        }
        if let Some(mut incoming) = active.and_then(|w| self.parked.remove(&w)) {
            self.swap_window_ui(&mut incoming);
        }
        self.ui_window = active;
        let session = &self.session;
        self.parked.retain(|w, _| session.window(*w).is_some());
    }

    /// Activates window `id` (it becomes the most recently active) with its interface state.
    pub fn enter_window(&mut self, id: u64) {
        self.session.activate_window(id);
        self.follow_active_window();
    }

    /// Makes window `id` and its interface state current while it is drawn, without changing
    /// which window counts as most recently active.
    pub fn show_window(&mut self, id: u64) {
        self.session.show_window(id);
        self.follow_active_window();
    }

    /// Puts back a dialog that was taken out of window `home`'s fields while it ran. A command
    /// run from the dialog may have switched windows meanwhile; the dialog stays in the window it
    /// was opened in (dropped if that window closed).
    pub(crate) fn return_dialog(&mut self, home: Option<u64>, d: dialogs::Dialog) {
        if home == self.ui_window {
            self.dialog = Some(d);
        } else if let Some(w) = home.and_then(|h| self.parked.get_mut(&h))
            && w.dialog.is_none()
        {
            w.dialog = Some(d);
        }
    }

    /// The window that shows the dialog `name`: the current one or a parked one. A window that has
    /// closed shows nothing, even while its parked state is still kept.
    pub(crate) fn window_with_dialog(&self, name: &str) -> Option<u64> {
        if self.dialog.as_ref().is_some_and(|d| d.name == name) {
            return self.ui_window;
        }
        self.parked
            .iter()
            .filter(|(id, w)| w.dialog.as_ref().is_some_and(|d| d.name == name) && self.session.window(**id).is_some())
            .map(|(id, _)| *id)
            .min()
    }

    /// Whether a window other than the current one has a cell or text-box draft open.
    pub fn parked_window_with_draft(&self) -> Option<u64> {
        self.parked.iter().filter(|(_, w)| w.editor.is_some() || w.text_box_editor.is_some()).map(|(id, _)| *id).min()
    }

    /// Whether this window or any parked window holds an unsaved Office Scripts draft.
    pub(crate) fn has_script_draft(&self) -> bool {
        self.office_scripts.dirty || self.parked.iter().any(|(id, w)| self.session.window(*id).is_some() && w.office_scripts.dirty)
    }

    /// The first parked window with an unsaved Office Scripts draft.
    pub(crate) fn parked_window_with_script_draft(&self) -> Option<u64> {
        self.parked.iter().filter(|(id, w)| self.session.window(**id).is_some() && w.office_scripts.dirty).map(|(id, _)| *id).min()
    }
}

/// Whether closing the window `id` names would drop an unsaved Office Scripts draft. The pane is
/// per window, so the close would discard its only copy: the person saves or discards the draft
/// in the pane first. `force` (quitting asks about every workbook itself) goes through.
pub(crate) fn draft_blocks_close(app: &SheetApp, id: &str, params: &serde_json::Value) -> Option<(u64, String)> {
    if params.get("force").and_then(serde_json::Value::as_bool) == Some(true) {
        return None;
    }
    let windows: Vec<u64> = match id {
        "file.close" => {
            // A document close takes every window of the workbook with it, so every one of
            // their drafts must be clean; a window close checks only its own.
            let active = app.session.active_window()?;
            if params.get("document").and_then(serde_json::Value::as_bool) == Some(true) {
                let doc = app.session.active().map(|d| d.uid);
                app.session.windows().iter().filter(|w| Some(w.doc_uid) == doc).map(|w| w.id).collect()
            } else {
                vec![active]
            }
        }
        "window.close" => vec![gridcraft_engine::Target::from_json(params).ok().and_then(|t| app.session.target_window(t).ok())?],
        _ => return None,
    };
    for window in windows {
        // Before the first swap the active window's state is in the per-window fields themselves.
        let current = app.ui_window().is_none_or(|shown| shown == window);
        let Some(pane) = (if current { Some(&app.office_scripts) } else { app.parked.get(&window).map(|w| &w.office_scripts) }) else { continue };
        if pane.dirty {
            return Some((window, "This window has an unsaved Office Scripts draft. Save it, or discard it, before closing the window.".to_string()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_engine::Session;

    fn app() -> SheetApp {
        let mut session = Session::new();
        session.new_workbook();
        SheetApp::new(session, crate::Services::default())
    }

    #[test]
    fn a_folder_change_clears_every_windows_script_selection_but_keeps_drafts() {
        let mut app = app();
        let mut parked = WindowUi::default();
        parked.office_scripts.selected = Some("report".into());
        parked.office_scripts.loaded = true;
        parked.office_scripts.name = "Draft".into();
        parked.office_scripts.code = "function main(workbook: ExcelScript.Workbook) {}".into();
        parked.office_scripts.dirty = true;
        app.parked.insert(7, parked);
        app.office_scripts.selected = Some("report".into());
        app.office_scripts.loaded = true;
        app.forget_scripts_selection();
        assert_eq!(app.office_scripts.selected, None, "the active window's stale id is gone");
        assert!(!app.office_scripts.loaded, "the active window refreshes its new folder");
        let parked = &app.parked[&7].office_scripts;
        assert_eq!(parked.selected, None, "the parked window's stale id is gone");
        assert!(!parked.loaded, "the parked window refreshes when it is shown");
        assert_eq!(parked.name, "Draft", "the unsaved draft stays");
        assert!(parked.code.contains("function main"), "the unsaved code stays");

        // The programmatic entry point (`app.run("script.folder", …)`) invalidates too.
        app.office_scripts.selected = Some("report".into());
        app.office_scripts.loaded = true;
        let folder = std::env::temp_dir().join(format!("gridcraft-ui-folder-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let result = app.run("script.folder", serde_json::json!({"path": folder.display().to_string()}));
        assert!(result.is_ok(), "{}", result.err().map(|e| e.to_string()).unwrap_or_default());
        assert_eq!(app.office_scripts.selected, None, "a programmatic folder change forgets the old id");
        assert!(!app.office_scripts.loaded, "the pane refreshes against the new folder");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_dirty_script_draft_holds_the_close_until_saved_or_discarded() {
        let mut app = app();
        assert!(draft_blocks_close(&app, "file.close", &serde_json::json!({})).is_none(), "a clean draft does not block");
        app.office_scripts.dirty = true;
        assert!(draft_blocks_close(&app, "file.close", &serde_json::json!({})).is_some(), "the draft is the only copy");
        assert!(
            draft_blocks_close(&app, "file.close", &serde_json::json!({"force": true})).is_none(),
            "quitting answers for every unsaved workbook itself"
        );
    }

    #[test]
    fn a_document_close_checks_every_window_of_the_workbook() {
        let mut app = app();
        let first = app.session.active_window().unwrap();
        app.session.execute("view.newWindow", serde_json::json!({})).unwrap();
        let second = app.session.active_window().unwrap();
        let mut parked = WindowUi::default();
        parked.office_scripts.dirty = true;
        app.parked.insert(first, parked);
        app.ui_window = Some(second);
        assert!(
            draft_blocks_close(&app, "file.close", &serde_json::json!({"document": true})).is_some(),
            "the other window's dirty draft goes with the workbook"
        );
        assert!(draft_blocks_close(&app, "file.close", &serde_json::json!({})).is_none(), "a plain file.close only checks the active window");
    }
}
