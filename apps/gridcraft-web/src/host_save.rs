//! Host save payloads, shared by the browser bridge and native regression tests.

use gridcraft_ui_egui::{HostSaveMode, Services};

pub struct SaveMessage<'a> {
    pub name: &'a str,
    pub bytes: &'a [u8],
    pub save_as: bool,
    pub export: bool,
}

impl<'a> SaveMessage<'a> {
    pub fn new(name: &'a str, bytes: &'a [u8], mode: HostSaveMode) -> Self {
        Self { name, bytes, save_as: mode == HostSaveMode::SaveAs, export: mode == HostSaveMode::Export }
    }
}

/// Workbook receipts are applied inline by the UI; downloads are exports and cannot clean a
/// document. Both transports use the same payload contract.
pub fn wire_save_services<F>(services: &mut Services, post: F)
where
    F: Fn(SaveMessage<'_>) -> Result<(), String> + Clone + 'static,
{
    let post_workbook = post.clone();
    services.host_save = Some(Box::new(move |path, bytes, mode| {
        let name = craft_web_host::file_name(Some(path), "document");
        post_workbook(SaveMessage::new(&name, bytes, mode))
    }));
    services.download = Some(Box::new(move |path, bytes| {
        let name = craft_web_host::file_name(Some(path), "document");
        if let Err(e) = post(SaveMessage::new(&name, bytes, HostSaveMode::Export)) {
            log::error!("couldn't hand {name} to the page: {e}");
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_engine::{Session, io};
    use gridcraft_ui_egui::SheetApp;
    use serde_json::json;
    use std::{cell::RefCell, rc::Rc, sync::Arc};

    #[test]
    fn save_payload_marks_exports_and_preserves_name_and_bytes() {
        let bytes = [0, 1, 127, 128, 255];
        for (name, mode, save_as, export) in [
            ("finance.xlsx", HostSaveMode::SaveAs, true, false),
            ("finance.XLSM", HostSaveMode::Save, false, false),
            ("finance.xltx", HostSaveMode::SaveAs, true, false),
            ("finance.XLTM", HostSaveMode::SaveAs, true, false),
            ("finance.pdf", HostSaveMode::Export, false, true),
            ("finance.xlsx", HostSaveMode::Export, false, true),
        ] {
            let message = SaveMessage::new(name, &bytes, mode);
            assert_eq!((message.save_as, message.export), (save_as, export), "{name} {mode:?}");
            assert_eq!(message.name, name);
            assert_eq!(message.bytes, bytes.as_slice());
            assert_eq!(message.bytes.as_ptr(), bytes.as_ptr(), "the payload borrows the original bytes");
        }
    }

    type Delivery = (String, Vec<u8>, bool, bool);

    fn edited_app(deliveries: Rc<RefCell<Vec<Delivery>>>) -> Result<SheetApp, String> {
        let mut session = Session::new();
        session.new_workbook();
        session.execute("cell.set", json!({"cell": "A1", "input": "42"})).map_err(|e| e.to_string())?;
        let mut services = Services::default();
        wire_save_services(&mut services, move |save| {
            deliveries.borrow_mut().push((save.name.into(), save.bytes.to_vec(), save.save_as, save.export));
            Ok(())
        });
        Ok(SheetApp::new(session, services))
    }

    #[test]
    fn pdf_receipts_leave_the_workbook_dirty_and_its_title_unchanged() -> Result<(), String> {
        let deliveries = Rc::new(RefCell::new(Vec::new()));
        let mut app = edited_app(deliveries.clone())?;
        let doc = app.session.active().ok_or("no active document")?;
        let title = doc.title.clone();
        let saved = doc.saved.clone();
        app.run("file.exportPdf", json!({}))?;
        let events = deliveries.borrow();
        let [(name, bytes, false, true)] = events.as_slice() else { return Err("expected one PDF export".into()) };
        assert!(name.ends_with(".pdf") && bytes.starts_with(b"%PDF-"));
        let doc = app.session.active().ok_or("no active document")?;
        assert!(doc.is_dirty());
        assert!(Arc::ptr_eq(&saved, &doc.saved), "an export must not replace the saved snapshot");
        assert_eq!(doc.title, title);
        Ok(())
    }

    #[test]
    fn workbook_receipts_mark_saved_and_later_exports_do_not_replace_them() -> Result<(), String> {
        let deliveries = Rc::new(RefCell::new(Vec::new()));
        let mut app = edited_app(deliveries.clone())?;
        app.run("file.save", json!({}))?;
        let doc = app.session.active().ok_or("no active document")?;
        assert!(!doc.is_dirty() && Arc::ptr_eq(&doc.saved, &doc.wb));
        assert_eq!(doc.title, "Book1.xlsx");
        assert_eq!(doc.wb.source_path.as_deref(), Some(std::path::Path::new("Book1.xlsx")));

        app.run("cell.set", json!({"cell": "A1", "input": "43"}))?;
        app.run("file.save", json!({}))?;
        app.run("file.new", json!({}))?;
        app.run("cell.set", json!({"cell": "A1", "input": "99"}))?;
        app.run("file.exportPdf", json!({}))?;
        let [saved, dirty] = app.session.documents() else { return Err("expected two open workbooks".into()) };
        assert!(!saved.is_dirty() && dirty.is_dirty(), "saves affect the submitting workbook only");

        let events = deliveries.borrow();
        let [(first, _, true, false), (second, bytes, false, false), (_, _, false, true)] = events.as_slice() else {
            return Err("expected Save As, Save and PDF export in order".into());
        };
        assert_eq!((first.as_str(), second.as_str()), ("Book1.xlsx", "Book1.xlsx"));
        let (wb, _) = io::open_bytes(second, bytes).map_err(|e| e.to_string())?;
        let value = wb.active().ok_or("no saved sheet")?.value(gridcraft_engine::core::CellRef::new(0, 0));
        assert_eq!(value, gridcraft_engine::core::Value::Number(43.0));
        Ok(())
    }
}
