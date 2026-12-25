//! Host save payloads and workbook receipts, shared with native regression tests.

use std::sync::Arc;

use gridcraft_engine::{DocState, model::Workbook};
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

/// A file handed to the host, and the id a host can answer `saved` with (a workbook Save As has
/// one).
pub struct Handed {
    pub name: String,
    pub id: Option<String>,
}

/// A decrypted workbook's copy the host hasn't said it stored.
struct Unconfirmed {
    id: String,
    doc: u64,
    wb: Arc<Workbook>,
    name: String,
}

/// Which workbooks handed to the host count as saved.
#[derive(Default)]
pub struct Receipts {
    /// The latest copy of each decrypted workbook: an answer about an earlier one changes
    /// nothing, because newer edits are still waiting.
    unconfirmed: Vec<Unconfirmed>,
}

impl Receipts {
    /// Takes the files handed to the host and the ids it answered `saved` for since the last
    /// frame. Only a workbook counts, not an export. It is saved once it was handed over, except
    /// one opened with its password: its host asks where the copy goes, and if the user cancels
    /// there, nothing is stored and the protected original doesn't have the edits. That one stays
    /// unsaved until the host answers with the copy's id.
    pub fn sync(&mut self, handed: Vec<Handed>, stored: &[String], app: &mut SheetApp) {
        if let Some(Handed { name, id }) = handed.into_iter().rev().find(|h| is_workbook(&h.name))
            && let Some(doc) = app.session.active_mut()
        {
            self.unconfirmed.retain(|u| u.doc != doc.uid);
            match id.filter(|_| doc.decrypted) {
                Some(id) => self.unconfirmed.push(Unconfirmed { id, doc: doc.uid, wb: doc.wb.clone(), name }),
                None => mark_saved(doc, doc.wb.clone(), name),
            }
        }
        for id in stored {
            let Some(at) = self.unconfirmed.iter().position(|u| u.id == *id) else { continue };
            let Unconfirmed { doc, wb, name, .. } = self.unconfirmed.remove(at);
            if let Some(doc) = app.session.document_mut(doc) {
                mark_saved(doc, wb, name);
            }
        }
        // A closed workbook's copy has nothing left to mark.
        self.unconfirmed.retain(|u| app.session.documents().iter().any(|d| d.uid == u.doc));
    }
}

fn mark_saved(doc: &mut DocState, wb: Arc<Workbook>, name: String) {
    doc.saved = wb;
    if doc.path.is_none() {
        doc.title = name;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_engine::Session;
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

    fn edited_app() -> Result<SheetApp, String> {
        let mut session = Session::new();
        session.new_workbook();
        session.execute("cell.set", json!({"cell": "A1", "input": "42"})).map_err(|e| e.to_string())?;
        Ok(SheetApp::new(session, Default::default()))
    }

    fn hand_over(names: &[&str], app: &mut SheetApp) {
        Receipts::default().sync(names.iter().map(|n| Handed { name: (*n).to_string(), id: None }).collect(), &[], app);
    }

    #[test]
    fn pdf_receipts_leave_the_workbook_dirty_and_its_title_unchanged() -> Result<(), String> {
        for name in ["finance.pdf", "finance.PDF"] {
            let mut app = edited_app()?;
            let doc = app.session.active().ok_or("no active document")?;
            assert!(doc.is_dirty());
            let title = doc.title.clone();
            let saved = doc.saved.clone();
            hand_over(&[name], &mut app);
            let doc = app.session.active().ok_or("no active document")?;
            assert!(doc.is_dirty(), "{name}");
            assert!(Arc::ptr_eq(&saved, &doc.saved), "an export must not replace the saved snapshot");
            assert_eq!(doc.title, title);
        }
        Ok(())
    }

    #[test]
    fn workbook_receipts_mark_saved_and_later_exports_do_not_replace_them() -> Result<(), String> {
        for name in ["finance.xlsx", "finance.XLSX"] {
            let mut app = edited_app()?;
            assert!(app.session.active().ok_or("no active document")?.is_dirty());
            hand_over(&[name, "finance.pdf"], &mut app);
            let doc = app.session.active().ok_or("no active document")?;
            assert!(!doc.is_dirty());
            assert!(Arc::ptr_eq(&doc.saved, &doc.wb));
            assert_eq!(doc.title, name);
            app.session.execute("cell.set", json!({"cell": "A1", "input": "43"})).map_err(|e| e.to_string())?;
            hand_over(&["finance.PDF"], &mut app);
            assert!(app.session.active().ok_or("no active document")?.is_dirty(), "a subsequent export leaves new edits unsaved");
        }
        Ok(())
    }

    fn edit(app: &mut SheetApp, input: &str) -> Result<(), String> {
        app.session.execute("cell.set", json!({"cell": "A1", "input": input})).map(|_| ()).map_err(|e| e.to_string())
    }

    fn copy(id: &str) -> Vec<Handed> {
        vec![Handed { name: "copy.xlsx".into(), id: Some(id.into()) }]
    }

    fn dirty(app: &SheetApp) -> bool {
        app.session.documents().iter().any(gridcraft_engine::DocState::is_dirty)
    }

    #[test]
    fn a_decrypted_workbook_is_saved_once_the_host_stored_its_copy() -> Result<(), String> {
        let mut app = edited_app()?;
        app.session.active_mut().ok_or("no active document")?.decrypted = true;
        let title = app.session.active().ok_or("no active document")?.title.clone();
        let mut receipts = Receipts::default();

        receipts.sync(copy("1"), &[], &mut app);
        assert!(dirty(&app), "the host may still be asking where the copy goes");
        assert_eq!(app.session.active().ok_or("no active document")?.title, title);

        // Saved again after another edit: an answer about the first copy leaves the edit unsaved.
        edit(&mut app, "43")?;
        receipts.sync(copy("2"), &[], &mut app);
        receipts.sync(vec![], &["1".into()], &mut app);
        assert!(dirty(&app));

        // The answer comes while another workbook is in front, and marks the one it is about.
        app.session.new_workbook();
        receipts.sync(vec![], &["2".into()], &mut app);
        assert!(!dirty(&app));
        assert!(app.session.documents().iter().any(|d| d.decrypted && d.title == "copy.xlsx"));
        Ok(())
    }

    #[test]
    fn edits_made_while_the_host_stores_a_copy_stay_unsaved() -> Result<(), String> {
        let mut app = edited_app()?;
        app.session.active_mut().ok_or("no active document")?.decrypted = true;
        let mut receipts = Receipts::default();
        receipts.sync(copy("1"), &[], &mut app);
        edit(&mut app, "43")?;
        receipts.sync(vec![], &["1".into()], &mut app);
        assert!(dirty(&app));
        // A page can answer before the frame ends, together with the save itself.
        receipts.sync(copy("2"), &["2".into()], &mut app);
        assert!(!dirty(&app));
        Ok(())
    }

    #[test]
    fn an_unprotected_workbook_is_saved_without_an_answer() -> Result<(), String> {
        let mut app = edited_app()?;
        Receipts::default().sync(copy("1"), &[], &mut app);
        assert!(!dirty(&app), "hosts that don't answer keep working");
        Ok(())
    }
}
