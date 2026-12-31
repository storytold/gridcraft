//! The print page's printer controls (craft-print's `PrintPanel` over its `State`) and their
//! localized feedback. The panel's own words come from the framework host.
pub use craft_print::ui::{Destination, Discover, Duplex, Feedback, Printer, Settings, State, Submit};

/// Draws the shared print controls and the feedback of the last discovery or job.
///
/// `State::run` also polls the workers, on top of [`crate::SheetApp::poll_printing`] in `logic`.
/// That poll is idempotent (it only drains worker messages into the same state), and the
/// logic-side poll is what lets a hidden window and a logic-only frame see completion, so it stays.
pub fn show(state: &mut State, ui: &mut egui::Ui, discover: &Discover, translate: impl Fn(&str) -> String) {
    ui.push_id("gridcraft_print_settings", |ui| state.run(ui, discover));
    if let Some(message) = &state.message {
        ui.add(egui::Label::new(feedback(message, crate::i18n::current(ui.ctx()), translate)).selectable(true));
    }
}

/// File › Print's page range: 1-based page numbers counted over the whole print
/// job. `None` prints from the first page or to the last.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageRange {
    /// Keep unfinished typing. An invalid list must block output even after focus moves.
    pub list: Option<String>,
    pub from: Option<u32>,
    pub to: Option<u32>,
}

impl PageRange {
    /// Commit panel edits through the same strict command as automation. Keep incomplete
    /// input in the window's range so even a submission outside the panel sees the error.
    pub(crate) fn edit(self, app: &mut crate::SheetApp) -> Result<(), String> {
        use gridcraft_engine::cmd::print::{MAX_PAGES, parse_output_pages};
        use serde_json::json;
        if let Some(text) = self.list {
            if parse_output_pages(&text, MAX_PAGES).is_err() {
                app.print_pages = PageRange { list: Some(text), ..Default::default() };
                return Ok(());
            }
            app.run("ui.printSettings", json!({"pageRanges": text}))?;
        } else {
            app.run("ui.printSettings", json!({"from": self.from, "to": self.to}))?;
        }
        Ok(())
    }

    /// Adds the range to print-command params as `pageRanges` or `from` and `to`, unless they name a range of
    /// their own (either bound, `null` included).
    pub fn apply(&self, params: &mut serde_json::Value) {
        let Some(map) = params.as_object_mut() else { return };
        if map.contains_key("from") || map.contains_key("to") || map.contains_key("pageRanges") {
            return;
        }
        if let Some(list) = &self.list {
            map.insert("pageRanges".into(), list.as_str().into());
            return;
        }
        for (key, page) in [("from", self.from), ("to", self.to)] {
            if let Some(page) = page {
                map.insert(key.into(), page.into());
            }
        }
    }
}

/// The printer queue the settings name; empty for none.
fn printer_name(settings: &Settings) -> &str {
    match &settings.destination {
        Destination::Printer(name) => name,
        _ => "",
    }
}

/// Read print settings/status, or validate an explicit update before changing anything.
/// `refresh: true` starts discovery only; this command never submits a job or opens a dialog.
/// Set a custom list or a pair of bounds. `null` clears the list or one bound.
pub fn settings(
    state: &mut State,
    pages: &mut PageRange,
    params: &serde_json::Value,
    discover: Option<&Discover>,
) -> Result<serde_json::Value, String> {
    use serde_json::{Value, json};
    let object = params.as_object().ok_or("print settings must be an object")?;
    let keys = ["printer", "copies", "duplex", "grayscale", "from", "to", "pageRanges", "refresh"];
    if object.keys().any(|key| !keys.contains(&key.as_str())) {
        return Err("unknown print setting; use printer, copies, duplex, grayscale, from, to, pageRanges or refresh".into());
    }
    if state.busy() && !object.is_empty() {
        return Err("wait for the active print submission before changing settings".into());
    }
    let mut next = state.settings.clone();
    if let Some(value) = object.get("printer") {
        let printer = value.as_str().ok_or("printer must be a name from the discovered list")?;
        if !state.printers.iter().any(|available| available.name == printer) {
            return Err("printer must be a name from the discovered list".into());
        }
        next.destination = Destination::Printer(printer.to_owned());
    }
    if let Some(value) = object.get("copies") {
        let copies = value.as_u64().filter(|copies| (1..=999).contains(copies)).ok_or("copies must be an integer from 1 to 999")?;
        next.copies = copies as u32;
    }
    if let Some(value) = object.get("duplex") {
        next.duplex = match value.as_str() {
            Some("printerDefault") => None,
            Some("off") => Some(Duplex::Off),
            Some("longEdge") => Some(Duplex::LongEdge),
            Some("shortEdge") => Some(Duplex::ShortEdge),
            None if value.is_null() => None,
            _ => return Err("duplex must be printerDefault, off, longEdge or shortEdge".into()),
        };
    }
    if let Some(value) = object.get("grayscale") {
        next.grayscale = value.as_bool().ok_or("grayscale must be a boolean")?;
    }
    let mut range = pages.clone();
    let bounds = object.contains_key("from") || object.contains_key("to");
    if let Some(value) = object.get("pageRanges") {
        if bounds && !value.is_null() {
            return Err("use either pageRanges or from/to".into());
        }
        if value.is_null() {
            range.list = None;
        } else {
            let text = value.as_str().ok_or("pageRanges must be a page list or null")?;
            // Scope is chosen at submission. Check syntax here and actual pagination on output.
            use gridcraft_engine::cmd::print::{MAX_PAGES, parse_output_pages};
            parse_output_pages(text, MAX_PAGES).map_err(|e| format!("pageRanges: {e}"))?;
            range = PageRange { list: Some(text.to_owned()), ..Default::default() };
        }
    } else if bounds {
        range.list = None;
    }
    for (key, bound) in [("from", &mut range.from), ("to", &mut range.to)] {
        if let Some(value) = object.get(key) {
            *bound = match value {
                Value::Null => None,
                _ => Some(
                    value
                        .as_u64()
                        .and_then(|page| u32::try_from(page).ok())
                        .filter(|page| *page >= 1)
                        .ok_or_else(|| format!("{key} must be a page number from 1, or null for no limit"))?,
                ),
            };
        }
    }
    let refresh = object.get("refresh").map(|value| value.as_bool().ok_or("refresh must be a boolean")).transpose()?.unwrap_or(false);
    if refresh {
        let discover = discover.ok_or("native printer discovery is unavailable here")?;
        if !state.refresh(discover) {
            return Err("printer discovery or submission is already active".into());
        }
    }
    state.settings = next;
    *pages = range;
    let (status, detail) = match state.message.as_ref() {
        None => ("idle", ""),
        Some(Feedback::FindingPrinters) => ("findingPrinters", ""),
        Some(Feedback::NoPrinters) => ("noPrinters", ""),
        Some(Feedback::DiscoveryFailed) => ("discoveryFailed", ""),
        Some(Feedback::Submitting) => ("submitting", ""),
        Some(Feedback::Submitted(receipt)) => ("submitted", receipt.as_str()),
        Some(Feedback::Failed(error)) => ("failed", error.as_str()),
        Some(Feedback::WorkerStopped) => ("workerStopped", ""),
        Some(_) => ("unknown", ""),
    };
    Ok(json!({
        "printer": printer_name(&state.settings), "copies": state.settings.copies,
        "duplex": match state.settings.duplex { Some(Duplex::Off) => "off", Some(Duplex::LongEdge) => "longEdge", Some(Duplex::ShortEdge) => "shortEdge", _ => "printerDefault" },
        "grayscale": state.settings.grayscale, "from": pages.from, "to": pages.to, "pageRanges": pages.list,
        "printers": state.printers.iter().map(|printer| json!({"name": printer.name, "default": printer.default})).collect::<Vec<Value>>(),
        "busy": state.busy(), "discovering": state.discovering(), "ready": state.ready(), "status": status, "detail": detail,
    }))
}

pub fn feedback(message: &Feedback, language: crate::i18n::Language, translate: impl Fn(&str) -> String) -> String {
    match message {
        Feedback::FindingPrinters => translate("Finding printers…"),
        Feedback::NoPrinters => translate("No printers found. Configure a system printer or export a PDF."),
        Feedback::DiscoveryFailed => translate("Printer discovery failed."),
        Feedback::Submitting => translate("Submitting print job…"),
        Feedback::Submitted(receipt) if receipt.trim().is_empty() => translate("Print job submitted."),
        Feedback::Submitted(receipt) => translate("Print job submitted: {receipt}").replace("{receipt}", receipt),
        Feedback::Failed(error) => translate("Print failed: {error}").replace("{error}", &language.tr_error(error)),
        Feedback::WorkerStopped => translate("Print failed: the printing worker stopped."),
        _ => String::new(),
    }
}
