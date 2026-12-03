//! The print page's printer controls (craft-print's `PrintPanel` over its `State`) and their
//! localized feedback. The panel's own words come from the framework host.
pub use craft_print::ui::{Destination, Discover, Duplex, Feedback, Printer, Settings, State};

mod paper;
pub(crate) use paper::PaperSelection;
pub use paper::{DiscoverPapers, Paper};

pub type Submit = Box<dyn Fn(Vec<u8>, Settings, Option<Paper>) -> std::sync::mpsc::Receiver<Result<String, String>>>;

/// Draws the shared print controls and the feedback of the last discovery or job.
///
/// `State::run` also polls the workers, on top of [`crate::SheetApp::poll_printing`] in `logic`.
/// That poll is idempotent (it only drains worker messages into the same state), and the
/// logic-side poll is what lets a hidden window and a logic-only frame see completion, so it stays.
pub fn show(state: &mut State, ui: &mut egui::Ui, discover: &Discover, translate: impl Fn(&str) -> String) {
    ui.push_id("gridcraft_print_settings", |ui| state.run(ui, discover));
    if let Some(message) = &state.message {
        ui.label(feedback(message, crate::i18n::current(ui.ctx()), translate));
    }
}

/// The printer queue the settings name; empty for none.
pub(crate) fn printer_name(settings: &Settings) -> &str {
    match &settings.destination {
        Destination::Printer(name) => name,
        _ => "",
    }
}

/// File › Print's page range (Pages … to …): 1-based page numbers counted over the whole print
/// job. `None` prints from the first page or to the last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageRange {
    pub from: Option<u32>,
    pub to: Option<u32>,
}

impl PageRange {
    /// Adds the range to print-command params as `from` and `to`, unless they name a range of
    /// their own (either bound, `null` included).
    pub fn apply(&self, params: &mut serde_json::Value) {
        let Some(map) = params.as_object_mut() else { return };
        if map.contains_key("from") || map.contains_key("to") {
            return;
        }
        for (key, page) in [("from", self.from), ("to", self.to)] {
            if let Some(page) = page {
                map.insert(key.into(), page.into());
            }
        }
    }
}

/// Read print settings/status, or validate an explicit update before changing anything.
/// `refresh: true` starts discovery only; this command never submits a job or opens a dialog.
/// `from` and `to` set the Print view's page range (`null` clears a bound).
pub(crate) fn settings(
    state: &mut State,
    paper: &mut PaperSelection,
    pages: &mut PageRange,
    params: &serde_json::Value,
    discover: Option<&Discover>,
    has_catalog: bool,
) -> Result<serde_json::Value, String> {
    use serde_json::{Value, json};
    let object = params.as_object().ok_or("print settings must be an object")?;
    if object.keys().any(|key| !["printer", "paper", "copies", "duplex", "grayscale", "from", "to", "refresh"].contains(&key.as_str())) {
        return Err("unknown print setting; use printer, paper, copies, duplex, grayscale, from, to or refresh".into());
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
    let mut range = *pages;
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
    let queue = printer_name(&next);
    let requested_paper = match object.get("paper") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => {
            let id = value.as_str().ok_or("paper must be an id from the selected printer or null for workbook paper")?;
            if !paper.offered(queue).iter().any(|size| size.id == id) {
                return Err("paper must be an id from the selected printer's available papers".into());
            }
            Some(Some(id.to_owned()))
        }
    };
    let refresh = object.get("refresh").map(|value| value.as_bool().ok_or("refresh must be a boolean")).transpose()?.unwrap_or(false);
    if refresh {
        let discover = discover.ok_or("native printer discovery is unavailable here")?;
        if !state.refresh(discover) {
            return Err("printer discovery or submission is already active".into());
        }
    }
    paper.set_queue(queue);
    if let Some(requested) = requested_paper {
        paper.selected = requested;
    }
    state.settings = next;
    *pages = range;
    let queue = printer_name(&state.settings);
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
        "grayscale": state.settings.grayscale, "from": pages.from, "to": pages.to,
        "paper": paper.selected(queue).map(|size| size.id.as_str()),
        "papers": paper.offered(queue).iter().map(|size| json!({"id":size.id,"name":size.name,"width":size.width,"height":size.height})).collect::<Vec<_>>(),
        "papersLoading": has_catalog && paper.loading(queue),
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
