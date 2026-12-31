//! What saving the workbook would lose: the notice an interactive save asks about first, and the
//! `warnings` of a programmatic one.

use serde_json::{Value as Json, json};

use super::{Result, Session, str_param};
use crate::io::FileKind;

/// Sheet names a warning spells out before it only counts the rest.
const MAX_NAMES: usize = 10;

/// What a save would lose. Worksheet UIDs and imported chart-sheet IDs with their names
/// identify the exact sheets affected, regardless of tab order.
#[derive(Clone, Debug, Default)]
pub struct SaveLosses {
    /// The sheets left out of whole-workbook printing: their identity and name, in tab order.
    excluded: Vec<(u64, String)>,
    /// Source sheet id and name of each chart sheet the native format cannot retain.
    omitted_charts: Vec<(u64, String)>,
    /// Omitted chart sheets whose opaque graphs contain unsupported external relationships.
    unsupported_external_charts: Vec<(u64, String)>,
    /// Chart sheets no format can keep: a sheet they plot is gone, or another sheet has their name.
    dropped_charts: Vec<(u64, String)>,
    native_alternative: bool,
}

impl PartialEq for SaveLosses {
    fn eq(&self, other: &SaveLosses) -> bool {
        let worksheets = |entries: &[(u64, String)]| entries.iter().map(|(uid, _)| *uid).collect::<std::collections::BTreeSet<_>>();
        worksheets(&self.excluded) == worksheets(&other.excluded)
            && self.omitted_charts.iter().collect::<std::collections::BTreeSet<_>>()
                == other.omitted_charts.iter().collect::<std::collections::BTreeSet<_>>()
            && self.unsupported_external_charts.iter().collect::<std::collections::BTreeSet<_>>()
                == other.unsupported_external_charts.iter().collect::<std::collections::BTreeSet<_>>()
            && self.dropped_charts.iter().collect::<std::collections::BTreeSet<_>>()
                == other.dropped_charts.iter().collect::<std::collections::BTreeSet<_>>()
    }
}

impl SaveLosses {
    pub fn is_empty(&self) -> bool {
        self.excluded.is_empty() && self.omitted_charts.is_empty() && self.unsupported_external_charts.is_empty() && self.dropped_charts.is_empty()
    }

    /// Whether a native copy avoids this XLSX loss without omitting chart sheets.
    pub fn offers_native_alternative(&self) -> bool {
        self.native_alternative
    }

    /// What to tell the user, one message for each kind of loss.
    pub fn messages(&self) -> Vec<String> {
        let mut messages = Vec::new();
        if !self.excluded.is_empty() {
            let list = sheet_list(&self.excluded);
            let alternative = if self.native_alternative {
                "A GridCraft workbook (.json) keeps it."
            } else {
                "A GridCraft workbook (.json) would keep it but would leave out chart sheets that it cannot retain."
            };
            messages.push(format!(
                "An .xlsx file can't keep that a sheet is left out of whole-workbook printing. Once the file is opened again, these sheets print with the others: {list}. {alternative}"
            ));
        }
        if !self.dropped_charts.is_empty() {
            let list = sheet_list(&self.dropped_charts);
            messages.push(format!(
                "These chart sheets can't be saved, because a sheet they plot is no longer in the workbook or another sheet has their name: {list}."
            ));
        }
        if !self.omitted_charts.is_empty() {
            let unsupported_ids = self.unsupported_external_charts.iter().map(|(id, _)| *id).collect::<std::collections::BTreeSet<_>>();
            if !self.unsupported_external_charts.is_empty() {
                let list = sheet_list(&self.unsupported_external_charts);
                messages.push(format!("These chart sheets contain unsupported external relationships and will be omitted from the GridCraft workbook: {list}. Other valid chart sheets and workbook content are kept. Keep the original .xlsx file to retain them."));
            }
            let remaining = self.omitted_charts.iter().filter(|(id, _)| !unsupported_ids.contains(id)).cloned().collect::<Vec<_>>();
            if !remaining.is_empty() {
                let list = sheet_list(&remaining);
                messages
                    .push(format!("The native workbook format cannot keep these chart sheets: {list}. Keep the original .xlsx file to retain them."));
            }
        }
        messages
    }
}

fn sheet_list(entries: &[(u64, String)]) -> String {
    let mut list = entries.iter().take(MAX_NAMES).map(|(_, name)| name.as_str()).collect::<Vec<_>>().join(", ");
    if let Some(more) = entries.len().checked_sub(MAX_NAMES).filter(|n| *n > 0) {
        list.push_str(&format!(" (and {more} more)"));
    }
    list
}

/// What the save command `id` (`file.save`, `file.saveAs`) with these params would lose; nothing
/// when the format keeps everything, and when the command would ask for a file first (Save As
/// with no path always does, so nothing is known about what it writes). CSV and HTML are copies
/// that never become the workbook's file, so only workbook formats are asked about.
pub fn save_losses(s: &Session, id: &str, p: &Json) -> SaveLosses {
    let Some(d) = s.active() else { return SaveLosses::default() };
    let own = d.path.as_deref().filter(|_| id != "file.saveAs");
    let Some(path) = str_param(p, "path").or(own) else { return SaveLosses::default() };
    let kind = super::save_kind(d, path);
    if kind == Some(FileKind::Json)
        && let Some(rebased) = crate::io::source_dir(path).and_then(|dir| gridcraft_xlsx::rebase_links(&d.wb, &dir))
    {
        return format_losses(&rebased, kind);
    }
    format_losses(&d.wb, kind)
}

/// What encoding the active workbook as .xlsx (a download) would lose.
pub fn xlsx_save_losses(s: &Session) -> SaveLosses {
    s.active().map(|d| xlsx_losses(&d.wb)).unwrap_or_default()
}

fn xlsx_losses(wb: &gridcraft_model::Workbook) -> SaveLosses {
    let excluded: Vec<_> = wb.sheets.iter().filter(|sh| sh.print.excluded).map(|sh| (sh.uid.get(), sh.name.clone())).collect();
    let native = native_losses(wb);
    let native_alternative = !excluded.is_empty() && native.omitted_charts.is_empty() && native.dropped_charts.is_empty();
    SaveLosses { excluded, dropped_charts: native.dropped_charts, native_alternative, ..SaveLosses::default() }
}

/// What a native JSON save loses: the chart sheets no save can keep, and those only an .xlsx save
/// keeps.
fn native_losses(wb: &gridcraft_model::Workbook) -> SaveLosses {
    let named = |sheet: &gridcraft_model::PreservedSheet| (u64::from(sheet.sheet_id), sheet.name.clone());
    let mut losses = SaveLosses {
        omitted_charts: gridcraft_xlsx::native_chart_sheet_omissions(wb).into_iter().map(named).collect(),
        dropped_charts: gridcraft_xlsx::unusable_chart_sheets(wb).into_iter().map(named).collect(),
        ..SaveLosses::default()
    };
    let native = gridcraft_xlsx::native_workbook(wb);
    if let Some(p) = native.as_ref().unwrap_or(wb).preserved.as_ref() {
        losses.omitted_charts.extend(p.native_chart_sheet_omissions().into_iter().map(named));
        losses.unsupported_external_charts = p.native_chart_sheet_unsupported_external_relationships().into_iter().map(named).collect();
    }
    losses
}

fn format_losses(wb: &gridcraft_model::Workbook, kind: Option<FileKind>) -> SaveLosses {
    match kind {
        Some(FileKind::Xlsx) => xlsx_losses(wb),
        Some(FileKind::Json) => native_losses(wb),
        _ => SaveLosses::default(),
    }
}

/// Runs a save and adds what it lost to the result as `warnings`. A save with no loss, and one
/// that only asked for a file, return what they did before.
pub(super) fn reported(s: &mut Session, id: &str, p: &Json, save: fn(&mut Session, &Json) -> Result<Json>) -> Result<Json> {
    let losses = save_losses(s, id, p);
    with_warnings(save(s, p)?, losses)
}

/// [`reported`] for `file.saveBytes`, whose format is named instead of a path.
pub(super) fn reported_bytes(s: &mut Session, p: &Json, save: fn(&mut Session, &Json) -> Result<Json>) -> Result<Json> {
    let name = format!("Book.{}", str_param(p, "format").unwrap_or("xlsx"));
    let losses = format_losses(&s.doc()?.wb, FileKind::from_path(&name));
    with_warnings(save(s, p)?, losses)
}

fn with_warnings(mut r: Json, losses: SaveLosses) -> Result<Json> {
    if let Some(o) = r.as_object_mut().filter(|_| !losses.is_empty()) {
        o.insert("warnings".into(), json!(losses.messages()));
    }
    Ok(r)
}
