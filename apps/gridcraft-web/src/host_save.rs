//! Host save payloads, and which handed workbooks count as saved, shared with native regression tests.

use gridcraft_ui_egui::SheetApp;

/// Only these outputs replace the editable workbook in the host.
const WORKBOOK_EXTS: &[&str] = &["xlsx"];

pub struct SaveMessage<'a> {
    pub name: &'a str,
    pub bytes: &'a [u8],
    pub export: bool,
    pub save_as: bool,
}

impl<'a> SaveMessage<'a> {
    pub fn new(name: &'a str, bytes: &'a [u8], save_as: bool) -> Self {
        let export = !is_workbook(name);
        Self { name, bytes, export, save_as: save_as && !export }
    }
}

fn is_workbook(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| WORKBOOK_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

/// Settles the workbooks handed to the host since the last frame, and those it answered `saved`
/// for (`stored`, the save ids).
pub fn settle(app: &mut SheetApp, stored: &[String]) {
    for doc in app.session.documents_mut() {
        doc.settle_handed(stored);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_engine::Session;
    use gridcraft_ui_egui::{HandedOver, Services};
    use serde_json::json;

    #[test]
    fn save_payload_marks_exports_and_preserves_name_and_bytes() {
        let bytes = [0, 1, 127, 128, 255];
        for (name, export) in [("finance.xlsx", false), ("finance.XLSX", false), ("finance.pdf", true), ("finance.PDF", true)] {
            for save_as in [false, true] {
                let message = SaveMessage::new(name, &bytes, save_as);
                assert_eq!(message.save_as, save_as && !export, "{name}");
                assert_eq!(message.export, export, "{name}");
                assert_eq!(message.name, name);
                assert_eq!(message.bytes, bytes.as_slice());
                assert_eq!(message.bytes.as_ptr(), bytes.as_ptr(), "the payload borrows the original bytes");
            }
        }
    }

    #[test]
    fn other_outputs_are_exports_not_workbook_saves() {
        for name in ["finance.csv", "finance.bin", "finance", "finance.xlsx.pdf", "finance.xlsx.bak"] {
            assert!(SaveMessage::new(name, &[], false).export, "{name}");
        }
        assert!(!SaveMessage::new("finance.pdf.xlsx", &[], false).export);
    }

    /// A hosted app with an edited workbook, opened with its password when `decrypted`. The host
    /// gets every save as "1", "2" and so on.
    fn hosted_app(decrypted: bool) -> Result<SheetApp, String> {
        let mut session = Session::new();
        session.new_workbook();
        session.active_mut().ok_or("no active document")?.decrypted = decrypted;
        let ids = std::cell::Cell::new(0);
        let services = Services {
            download: Some(Box::new(|_, _| {})),
            host_save: Some(Box::new(move |_, _, _| {
                ids.set(ids.get() + 1);
                Some(HandedOver { id: Some(ids.get().to_string()) })
            })),
            ..Default::default()
        };
        let mut app = SheetApp::new(session, services);
        edit(&mut app, "42")?;
        Ok(app)
    }

    fn edit(app: &mut SheetApp, input: &str) -> Result<(), String> {
        app.run("cell.set", json!({"cell": "A1", "input": input})).map(|_| ())
    }

    fn save(app: &mut SheetApp) {
        app.open_dialog("saveAs", json!({}));
    }

    fn answer(app: &mut SheetApp, id: &str) {
        settle(app, &[id.to_string()]);
    }

    fn dirty(app: &SheetApp) -> bool {
        app.session.documents().iter().any(gridcraft_engine::DocState::is_dirty)
    }

    #[test]
    fn an_unprotected_workbook_is_saved_without_an_answer_and_an_export_saves_nothing() -> Result<(), String> {
        let mut app = hosted_app(false)?;
        app.run("file.exportPdf", json!({}))?;
        settle(&mut app, &[]);
        assert!(dirty(&app), "a PDF is a separate file");
        save(&mut app);
        settle(&mut app, &[]);
        assert!(!dirty(&app), "hosts that don't answer keep working");
        edit(&mut app, "43")?;
        app.run("file.exportPdf", json!({}))?;
        settle(&mut app, &[]);
        assert!(dirty(&app), "a later export leaves new edits unsaved");
        Ok(())
    }

    #[test]
    fn a_decrypted_workbook_is_saved_once_the_host_stored_its_copy() -> Result<(), String> {
        let mut app = hosted_app(true)?;
        save(&mut app);
        settle(&mut app, &[]);
        assert!(dirty(&app), "the host may still be asking where the copy goes");

        // Saved again after another edit: an answer about the first copy leaves the edit unsaved.
        edit(&mut app, "43")?;
        save(&mut app);
        // Undoing that edit goes back to what the host stored.
        answer(&mut app, "1");
        assert!(dirty(&app));
        app.run("edit.undo", json!({}))?;
        assert!(!dirty(&app));
        app.run("edit.redo", json!({}))?;
        assert!(dirty(&app));

        // The answer comes while another workbook is in front, and marks the one it is about.
        app.run("file.new", json!({}))?;
        answer(&mut app, "2");
        assert!(!dirty(&app));
        Ok(())
    }

    #[test]
    fn a_save_covers_the_workbook_and_the_edits_it_was_made_of() -> Result<(), String> {
        for decrypted in [false, true] {
            // Edited again before the frame ends, as queued automation can.
            let mut app = hosted_app(decrypted)?;
            save(&mut app);
            edit(&mut app, "43")?;
            answer(&mut app, "1");
            assert!(dirty(&app), "decrypted: {decrypted}");

            // Another workbook came to the front before the frame ended.
            let mut app = hosted_app(decrypted)?;
            save(&mut app);
            app.run("file.new", json!({}))?;
            edit(&mut app, "1")?;
            answer(&mut app, "1");
            let unsaved: Vec<bool> = app.session.documents().iter().map(gridcraft_engine::DocState::is_dirty).collect();
            assert_eq!(unsaved, [false, true], "decrypted: {decrypted}");
        }
        Ok(())
    }

    #[test]
    fn either_answer_about_the_same_edits_saves_them() -> Result<(), String> {
        for id in ["1", "2"] {
            let mut app = hosted_app(true)?;
            save(&mut app);
            save(&mut app);
            answer(&mut app, id);
            assert!(!dirty(&app), "{id}");
        }
        Ok(())
    }

    #[test]
    fn a_view_change_does_not_move_an_older_copy_to_newer_edits() -> Result<(), String> {
        let mut app = hosted_app(true)?;
        save(&mut app);
        edit(&mut app, "43")?;
        save(&mut app);
        app.run("view.zoom", json!({"percent": 150}))?;
        answer(&mut app, "1");
        assert!(dirty(&app), "the host stored only the first copy");
        answer(&mut app, "2");
        assert!(!dirty(&app));
        Ok(())
    }

    #[test]
    fn a_view_or_region_change_before_the_answer_is_not_an_edit() -> Result<(), String> {
        for (command, params) in [("app.region", json!({"region": "de-DE"})), ("view.zoom", json!({"percent": 150})), ("view.pageLayout", json!({}))]
        {
            let mut app = hosted_app(true)?;
            save(&mut app);
            let handed = app.session.active().ok_or("no active document")?.wb.clone();
            app.run(command, params)?;
            let now = &app.session.active().ok_or("no active document")?.wb;
            assert!(!std::sync::Arc::ptr_eq(&handed, now), "{command} changes the workbook's settings");
            answer(&mut app, "1");
            assert!(!dirty(&app), "{command}");
        }
        Ok(())
    }
}
