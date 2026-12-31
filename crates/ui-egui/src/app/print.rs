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
        if self.printing.message != self.print_feedback_seen {
            self.print_feedback_seen = self.printing.message.clone();
            if let Some(message @ (printing::Feedback::Submitted(_) | printing::Feedback::Failed(_) | printing::Feedback::WorkerStopped)) =
                self.printing.message.clone()
            {
                let text = printing::feedback(&message, self.ui.language, |label| self.ui.language.tr(label).to_owned());
                if matches!(message, printing::Feedback::Submitted(_)) {
                    self.toast = Some((text, now_ms()));
                } else {
                    self.alert(text);
                }
            }
        }
        if !self.printing.busy()
            && let Some(job) = self.vba_print_queue.pop_front()
            && let Err(e) = self.submit_vba_print(&job)
        {
            self.alert(e);
        }
    }
}

impl SheetApp {
    pub(super) fn accept_vba_print(&mut self, job: gridcraft_engine::VbaPrintJob) {
        if job.preview {
            self.printing.settings.copies = job.copies;
            if let Some(printer) = &job.printer {
                self.printing.settings.destination = printing::Destination::Printer(printer.clone());
            }
            let mut bs = crate::backstage::Backstage::new(crate::backstage::Page::Print);
            bs.vba_print = Some(Box::new(job));
            self.backstage = Some(bs);
        } else if self.printing.busy() {
            if self.vba_print_queue.len() < 8 {
                self.vba_print_queue.push_back(job);
            } else {
                self.alert("The print queue is full.".into());
            }
        } else if let Err(e) = self.submit_vba_print(&job) {
            self.alert(e);
        }
    }
    pub(crate) fn submit_vba_print(&mut self, job: &gridcraft_engine::VbaPrintJob) -> Result<(), String> {
        if let Some(submit) = &self.services.print_native {
            let mut settings = self.printing.settings.clone();
            if !job.preview {
                settings.copies = job.copies;
                if let Some(printer) = &job.printer {
                    if !self.printing.printers.iter().any(|p| p.name == *printer) {
                        return Err("The requested printer is unavailable.".into());
                    }
                    settings.destination = printing::Destination::Printer(printer.clone());
                }
            }
            let available = match &settings.destination {
                printing::Destination::File => true,
                printing::Destination::Printer(name) => !self.printing.discovering() && self.printing.printers.iter().any(|p| p.name == *name),
                _ => false,
            };
            if self.printing.busy() || !available {
                return Err("Select an available printer in File > Print before submitting.".into());
            }
            self.printing.begin(submit(job.bytes.clone(), settings)).map_err(|_| "A print job is already being submitted.".to_string())?;
            self.print_feedback_seen = None;
        } else if let Some(print) = &self.services.print {
            if job.copies != 1 || job.printer.is_some() {
                return Err("This print backend does not support explicit copies or a printer name.".into());
            }
            print(&job.bytes);
        } else {
            return Err("Printing is unavailable here; export a PDF instead.".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Services,
        printing::{Feedback, Printer},
    };
    use gridcraft_engine::{Session, VbaPrintJob};
    fn job(s: &Session, preview: bool) -> VbaPrintJob {
        let wb = s.active().unwrap().wb.clone();
        let layouts = gridcraft_engine::cmd::print::layouts(&wb, &Default::default());
        let rendered = gridcraft_engine::cmd::print::render_pdf(&wb, &layouts, "example", "").unwrap();
        let (bytes, pages) = (rendered.bytes, rendered.pages);
        VbaPrintJob { bytes, pages, layouts, workbook: wb, preview, copies: 2, printer: Some("Queue".into()) }
    }
    #[test]
    fn v40_preview_does_not_spool_and_two_print_jobs_wait_for_the_worker() {
        use std::{cell::RefCell, rc::Rc};
        let mut s = Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell":"A1","input":"snapshot"})).unwrap();
        let mut app = SheetApp::new(s, Services::default());
        let jobs = Rc::new(RefCell::new(Vec::new()));
        let observed = jobs.clone();
        let completions = Rc::new(RefCell::new(Vec::new()));
        let senders = completions.clone();
        app.services.print_native = Some(Box::new(move |bytes, settings| {
            observed.borrow_mut().push((bytes, settings));
            let (tx, rx) = std::sync::mpsc::channel();
            senders.borrow_mut().push(tx);
            rx
        }));
        app.printing.printers.push(Printer::new("Queue").is_default(true));
        app.run("ui.printSettings", json!({"printer":"Queue"})).unwrap();
        app.accept_vba_print(job(&app.session, true));
        assert!(jobs.borrow().is_empty());
        let preview = app.backstage.as_ref().unwrap().vba_print.as_ref().unwrap();
        assert_eq!(preview.preview_info()["pages"], 1);
        app.accept_vba_print(job(&app.session, false));
        app.accept_vba_print(job(&app.session, false));
        assert_eq!(jobs.borrow().len(), 1);
        assert_eq!(app.vba_print_queue.len(), 1);
        completions.borrow_mut().remove(0).send(Err("offline".into())).unwrap();
        app.poll_printing(&egui::Context::default());
        assert_eq!(jobs.borrow().len(), 2);
        assert!(app.message.as_ref().unwrap().1.contains("offline"));
        completions.borrow_mut().remove(0).send(Ok("job 2".into())).unwrap();
        app.poll_printing(&egui::Context::default());
        assert_eq!(app.printing.message, Some(Feedback::Submitted("job 2".into())));
        for (bytes, settings) in jobs.borrow().iter() {
            assert!(bytes.starts_with(b"%PDF-"));
            assert_eq!(settings.copies, 2);
            assert_eq!(settings.destination, printing::Destination::Printer("Queue".into()));
        }
    }

    #[test]
    fn review_5892_preview_uses_user_print_settings_while_direct_jobs_keep_macro_overrides() {
        use std::{cell::RefCell, rc::Rc};
        for preview in [false, true] {
            let mut s = Session::new();
            s.new_workbook();
            let mut app = SheetApp::new(s, Services::default());
            let jobs = Rc::new(RefCell::new(Vec::new()));
            let observed = jobs.clone();
            let senders = Rc::new(RefCell::new(Vec::new()));
            let completions = senders.clone();
            app.services.print_native = Some(Box::new(move |bytes, settings| {
                observed.borrow_mut().push((bytes, settings));
                let (tx, rx) = std::sync::mpsc::channel();
                completions.borrow_mut().push(tx);
                rx
            }));
            app.printing.printers.extend([Printer::new("Queue"), Printer::new("Chosen")]);
            let captured = job(&app.session, preview);
            if preview {
                app.accept_vba_print(captured.clone());
            }
            app.run("ui.printSettings", json!({"printer":"Chosen","copies":7})).unwrap();
            app.submit_vba_print(&captured).unwrap();
            let jobs = jobs.borrow();
            let settings = &jobs[0].1;
            assert_eq!(settings.copies, if preview { 7 } else { captured.copies });
            assert_eq!(settings.destination, printing::Destination::Printer(if preview { "Chosen" } else { "Queue" }.into()));
            assert_eq!(jobs[0].0, captured.bytes);
        }
    }
}
