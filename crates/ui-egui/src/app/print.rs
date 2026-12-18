use super::{Json, SheetApp, json, now_ms, printing};

impl SheetApp {
    /// Web: `file.exportPdf` without a path returns the PDF as base64; hand it to the browser as a download.
    pub(super) fn deliver_pdf(&self, result: &Json) {
        if result.get("path").is_some() {
            return;
        }
        if let Some(dl) = &self.services.download
            && let Some(b) = result.get("base64").and_then(Json::as_str).and_then(gridcraft_engine::io::base64_decode)
        {
            let title = self.session.active().map(|d| d.display_title()).unwrap_or_else(|| "Book1".into());
            dl(&std::path::Path::new(&title).with_extension("pdf").to_string_lossy(), &b);
        }
    }

    /// Asks for a `.pdf` path with the save picker, then re-runs `file.exportPdf` with it. Other
    /// params (range, sheets, fitToPage) are kept. A cancelled picker does nothing.
    pub(super) fn export_pdf_with_picker(&mut self, mut params: Json) {
        if !self.commit_edit(0, 0, false, false) {
            return;
        }
        let title = self.session.active().map(|d| d.display_title()).unwrap_or_else(|| "Book1".into());
        let stem = std::path::Path::new(&title).file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or("Book1").to_string();
        let Some(pick) = &self.services.pick_save else { return };
        let Some(path) = pick(&format!("{stem}.pdf")) else { return };
        // The picker may suggest a workbook extension; the export writes a PDF.
        let path = std::path::Path::new(&path).with_extension("pdf").to_string_lossy().into_owned();
        match &mut params {
            Json::Object(map) => {
                map.insert("path".into(), Json::String(path));
            }
            other => *other = json!({"path": path}),
        }
        if let Err(e) = self.run("file.exportPdf", params) {
            self.alert(e);
        }
    }

    /// Builds the selected sheets' print-ready PDF and hands it to the desktop worker or the
    /// browser. Rendering errors use the usual alert; asynchronous spooler errors stay visible
    /// on the Print page. The engine command still returns PDF bytes without submitting.
    pub fn print_now(&mut self, params: Json) {
        // Default interactive native print must disclose possible note pages first.
        // Explicit Backstage submissions already carry their selected sheet scope.
        if params.as_object().is_some_and(|p| p.is_empty()) && self.quick_print_needs_notice() {
            if self.chrome.file_tab {
                self.open_backstage(crate::backstage::Page::Print);
                if let Some(bs) = &mut self.backstage
                    && bs.page == crate::backstage::Page::Print
                {
                    bs.print_scope = crate::backstage::PrintScope::ActiveSheets;
                }
                return;
            }
            match self.submit_print(worksheet_only_params(params)) {
                Ok(_) => self.toast = Some(("Submitted worksheet pages only. Enable File to print legacy notes.".into(), now_ms())),
                Err(error) => self.alert(error),
            }
            return;
        }
        // Public host calls have no proof that the notice was shown.
        match self.submit_print(worksheet_only_params(params)) {
            Ok(_) => {}
            Err(error) => self.alert(error),
        }
    }

    /// Called by File > Print after displaying the scope-aware notice.
    pub(crate) fn print_from_backstage(&mut self, params: Json) {
        if let Err(error) = self.submit_print(params) {
            self.alert(error);
        }
    }

    pub(super) fn submit_print(&mut self, params: Json) -> Result<Json, String> {
        if self.services.print_native.is_some() && !self.printing.ready() {
            return Err("Select an available printer in File > Print before submitting.".into());
        }
        let pdf = self.run("file.print", params)?;
        let encoded = pdf.get("base64").and_then(Json::as_str).ok_or("The print command did not produce a PDF.")?;
        let bytes = gridcraft_engine::io::base64_decode(encoded).ok_or("Couldn't decode the generated PDF.")?;
        let len = bytes.len();
        if let Some(submit) = &self.services.print_native {
            self.printing.begin(submit(bytes, self.printing.settings.clone())).map_err(|_| "A print job is already being submitted.".to_owned())?;
            self.print_feedback_seen = None;
        } else if let Some(print) = &self.services.print {
            print(&bytes);
        } else {
            return Err("Printing is unavailable here; export a PDF instead.".into());
        }
        Ok(json!({"printing": true, "bytes": len, "pending": self.services.print_native.is_some()}))
    }

    /// Terminal feedback also reaches the normal window when printing starts through control.
    /// Polls printing feedback. Called once per frame from [`Self::logic`]; the direct calls in
    /// `tests/native_print.rs` deliberately bypass the lifecycle to test this helper alone.
    pub fn poll_printing(&mut self, ctx: &egui::Context) {
        self.printing.poll(ctx);
        if self.printing.message == self.print_feedback_seen {
            return;
        }
        self.print_feedback_seen = self.printing.message.clone();
        let Some(message @ (printing::Feedback::Submitted(_) | printing::Feedback::Failed(_) | printing::Feedback::WorkerStopped)) =
            self.printing.message.clone()
        else {
            return;
        };
        let text = printing::feedback(&message, self.ui.language, |label| self.ui.language.tr(label).to_owned());
        if matches!(message, printing::Feedback::Submitted(_)) {
            self.toast = Some((text, now_ms()));
        } else {
            self.alert(text);
        }
    }
}

/// Control and chrome-free jobs omit note appendices even when given nonobject parameters.
pub(super) fn worksheet_only_params(params: Json) -> Json {
    let mut params = if params.is_object() { params } else { json!({}) };
    params["includeNoteAppendix"] = json!(false);
    params
}

impl SheetApp {
    fn quick_print_needs_notice(&self) -> bool {
        self.services.print_native.is_some()
            && self
                .session
                .active()
                .and_then(|d| d.wb.sheet(d.wb.active_sheet()))
                .is_some_and(|sh| sh.print.note_print_mode == Some(gridcraft_engine::model::NotePrintMode::AtEnd) && !sh.comments.is_empty())
    }
}

#[cfg(test)]
mod quick_print_tests {
    use super::SheetApp;
    use crate::{
        Services,
        backstage::{Page, PrintScope},
        printing::Printer,
    };
    use gridcraft_engine::{
        Session,
        model::{Comment, NotePrintMode},
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn quick_print_discloses_notes_before_spooling_and_keeps_ordinary_route() {
        let mut session = Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Services::default());
        let jobs = Arc::new(AtomicUsize::new(0));
        let count = jobs.clone();
        let bytes = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let captured = bytes.clone();
        app.services.print_native = Some(Box::new(move |pdf, _| {
            *captured.lock().unwrap() = pdf.to_vec();
            count.fetch_add(1, Ordering::SeqCst);
            let (sender, receiver) = std::sync::mpsc::channel();
            sender.send(Ok("queued".into())).unwrap();
            receiver
        }));
        app.printing.printers.push(Printer::new("Queue").is_default(true));
        app.run("ui.printSettings", serde_json::json!({"printer": "Queue"})).unwrap();
        app.run("cell.set", serde_json::json!({"cell": "A1", "input": "Body"})).unwrap();
        let doc = app.session.active_mut().unwrap();
        let sh = Arc::make_mut(&mut doc.wb).sheet_mut(0).unwrap();
        sh.print.note_print_mode = Some(NotePrintMode::AtEnd);
        sh.comments.insert(
            gridcraft_engine::core::CellRef::new(0, 0),
            Comment {
                uid: Default::default(),
                author: String::new(),
                text: "Note".into(),
                replies: vec![],
                other_threads: vec![],
                threaded: false,
                resolved: false,
                visible: false,
                dates: vec![],
                note_box: None,
                preserved_note_text: None,
            },
        );
        let pdf = app.run("file.print", serde_json::json!({})).unwrap();
        let pdf = gridcraft_engine::io::base64_decode(pdf["base64"].as_str().unwrap()).unwrap();
        assert!(String::from_utf8_lossy(&pdf).contains("(Note: Note) Tj"));
        app.open_backstage(Page::Print);
        app.backstage.as_mut().unwrap().print_scope = PrintScope::EntireWorkbook;
        app.print_now(serde_json::json!({}));
        let bs = app.backstage.as_ref().unwrap();
        assert_eq!(bs.page, Page::Print);
        assert_eq!(bs.print_scope, PrintScope::ActiveSheets);
        assert_eq!(jobs.load(Ordering::SeqCst), 0);

        app.run("ui.printSubmit", serde_json::Value::Null).unwrap();
        assert_eq!(jobs.load(Ordering::SeqCst), 1);
        assert!(!String::from_utf8_lossy(&bytes.lock().unwrap()).contains("(Note: Note) Tj"));
        app.poll_printing(&egui::Context::default());
        app.print_now(serde_json::json!({"sheets": "active"}));
        assert_eq!(jobs.load(Ordering::SeqCst), 2);
        assert!(!String::from_utf8_lossy(&bytes.lock().unwrap()).contains("(Note: Note) Tj"));
        app.poll_printing(&egui::Context::default());
        app.print_from_backstage(serde_json::json!({"sheets": "active"}));
        assert_eq!(jobs.load(Ordering::SeqCst), 3);
        assert!(String::from_utf8_lossy(&bytes.lock().unwrap()).contains("(Note: Note) Tj"));
        app.poll_printing(&egui::Context::default());

        app.backstage = None;
        app.chrome.file_tab = false;
        app.print_now(serde_json::json!({}));
        assert_eq!(jobs.load(Ordering::SeqCst), 4);
        assert!(!String::from_utf8_lossy(&bytes.lock().unwrap()).contains("(Note: Note) Tj"));
        app.poll_printing(&egui::Context::default());
        let doc = app.session.active_mut().unwrap();
        Arc::make_mut(&mut doc.wb).sheet_mut(0).unwrap().print.note_print_mode = Some(NotePrintMode::None);
        app.print_now(serde_json::json!({}));
        assert!(app.backstage.is_none());
        assert_eq!(jobs.load(Ordering::SeqCst), 5);
    }
}
