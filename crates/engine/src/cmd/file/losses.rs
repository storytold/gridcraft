//! What saving the workbook would lose: the notice an interactive save asks about first, and the
//! `warnings` of a programmatic one.

use serde_json::{Value as Json, json};

use super::{Result, Session, str_param};
use crate::io::FileKind;

/// Sheet names a warning spells out before it only counts the rest.
const MAX_NAMES: usize = 10;

/// What a format that can't hold a password says when the workbook has one.
pub const PASSWORD_LOST: &str = "This workbook is password-protected, and this format can't keep the password: anyone can open the saved file. Save it as an Excel workbook (.xlsx) to keep the password.";
/// What a save says when the JSON file it writes becomes the workbook's file: the workbook has no
/// password from then on.
pub const PASSWORD_DROPPED: &str = "JSON files can't be encrypted: this workbook was saved without its password.";

/// What a save would lose. Worksheet UIDs and imported chart-sheet IDs with their names
/// identify the exact sheets affected, regardless of tab order. Equal when the same sheets lose
/// something and the password is lost or dropped alike, so agreeing to a loss is agreeing to
/// exactly these losses.
#[derive(Clone, Debug, Default)]
pub struct SaveLosses {
    /// The sheets left out of whole-workbook printing: their identity and name, in tab order.
    excluded: Vec<(u64, String)>,
    /// Source sheet id and name of each chart sheet the native format cannot retain.
    omitted_charts: Vec<(u64, String)>,
    /// Omitted chart sheets whose opaque graphs contain unsupported external relationships.
    unsupported_external_charts: Vec<(u64, String)>,
    native_alternative: bool,
    /// The workbook has a password and this save leaves it behind (the format can't hold it).
    password: bool,
    /// The save makes a JSON file the workbook's file, so the workbook loses its password.
    password_dropped: bool,
    /// The workbook has a password, kept or not: a GridCraft workbook (.json) would drop it, so
    /// .json is no way out of the other losses.
    protected: bool,
}

impl PartialEq for SaveLosses {
    fn eq(&self, other: &SaveLosses) -> bool {
        let worksheets = |entries: &[(u64, String)]| entries.iter().map(|(uid, _)| *uid).collect::<std::collections::BTreeSet<_>>();
        worksheets(&self.excluded) == worksheets(&other.excluded)
            && self.omitted_charts.iter().collect::<std::collections::BTreeSet<_>>()
                == other.omitted_charts.iter().collect::<std::collections::BTreeSet<_>>()
            && self.unsupported_external_charts.iter().collect::<std::collections::BTreeSet<_>>()
                == other.unsupported_external_charts.iter().collect::<std::collections::BTreeSet<_>>()
            && self.password == other.password
            && self.password_dropped == other.password_dropped
    }
}

impl SaveLosses {
    /// Whether this save leaves the workbook's password behind.
    pub fn loses_password(&self) -> bool {
        self.password
    }

    pub fn is_empty(&self) -> bool {
        self.excluded.is_empty() && self.omitted_charts.is_empty() && self.unsupported_external_charts.is_empty() && !self.password
    }

    /// Whether a native copy avoids this XLSX loss without omitting chart sheets or dropping the
    /// password the workbook has.
    pub fn offers_native_alternative(&self) -> bool {
        self.native_alternative && !self.protected
    }

    /// What to tell the user, one message for each kind of loss.
    pub fn messages(&self) -> Vec<String> {
        let mut messages = Vec::new();
        if self.password {
            messages.push(if self.password_dropped { PASSWORD_DROPPED } else { PASSWORD_LOST }.to_string());
        }
        if !self.excluded.is_empty() {
            let list = sheet_list(&self.excluded);
            let alternative = if self.offers_native_alternative() {
                "A GridCraft workbook (.json) keeps it."
            } else if self.protected {
                ""
            } else {
                "A GridCraft workbook (.json) would keep it but would leave out chart sheets that it cannot retain."
            };
            let mut text = format!(
                "An .xlsx file can't keep that a sheet is left out of whole-workbook printing. Once the file is opened again, these sheets print with the others: {list}."
            );
            if !alternative.is_empty() {
                text.push(' ');
                text.push_str(alternative);
            }
            messages.push(text);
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

/// What the save command `id` with these params would lose: `file.save` and `file.saveAs`, the
/// exports, `file.saveBytes`, and PDF output (`file.exportPdf`, and `file.print` with a path).
/// Nothing when the format keeps everything, and when the command would ask for a file first
/// (Save As with no path always does, so nothing is known about what it writes). Only what the
/// format itself can't keep is a loss: a copy that isn't the workbook's file (CSV, HTML, PDF)
/// warns but keeps the workbook's password.
pub fn save_losses(s: &Session, id: &str, p: &Json) -> SaveLosses {
    let Some(d) = s.active() else { return SaveLosses::default() };
    // An export writes its own format whatever the path's extension says.
    match id {
        "file.saveBytes" => {
            let name = format!("Book.{}", str_param(p, "format").unwrap_or("xlsx"));
            return format_losses(d, &d.wb, FileKind::from_path(&name));
        }
        "file.exportCsv" => return format_losses(d, &d.wb, Some(FileKind::Csv)),
        "file.exportHtml" => return format_losses(d, &d.wb, Some(FileKind::Html)),
        // A PDF is never encrypted, with or without a path.
        "file.exportPdf" => return password_losses(d),
        // Printing writes a file only when it is given a path; the print dialog gets the bytes.
        "file.print" => {
            return if str_param(p, "path").is_some_and(|x| !x.is_empty()) { password_losses(d) } else { SaveLosses::default() };
        }
        _ => {}
    }
    let own = d.path.as_deref().filter(|_| id != "file.saveAs");
    let Some(path) = str_param(p, "path").or(own) else { return SaveLosses::default() };
    // Save writes a .pdf as a PDF of the active sheet, which is not a `FileKind`.
    if std::path::Path::new(path).extension().and_then(std::ffi::OsStr::to_str).is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
        return password_losses(d);
    }
    let kind = super::save_kind(d, path);
    let mut losses = if kind == Some(FileKind::Json)
        && let Some(rebased) = crate::io::source_dir(path).and_then(|dir| gridcraft_xlsx::rebase_links(&d.wb, &dir))
    {
        format_losses(d, &rebased, kind)
    } else {
        format_losses(d, &d.wb, kind)
    };
    // Save and Save As make a JSON file the workbook's own, and JSON can't hold the password.
    losses.password_dropped = losses.password && kind == Some(FileKind::Json);
    losses
}

fn xlsx_losses(wb: &gridcraft_model::Workbook) -> SaveLosses {
    let excluded: Vec<_> = wb.sheets.iter().filter(|sh| sh.print.excluded).map(|sh| (sh.uid.get(), sh.name.clone())).collect();
    let native_alternative = !excluded.is_empty() && native_losses(wb).omitted_charts.is_empty();
    SaveLosses { excluded, native_alternative, ..SaveLosses::default() }
}

/// What a native JSON save loses that an .xlsx save keeps. A chart sheet whose data sheet is gone
/// is left out of both.
fn native_losses(wb: &gridcraft_model::Workbook) -> SaveLosses {
    let named = |sheet: &gridcraft_model::PreservedSheet| (u64::from(sheet.sheet_id), sheet.name.clone());
    let mut losses =
        SaveLosses { omitted_charts: gridcraft_xlsx::native_chart_sheet_omissions(wb).into_iter().map(named).collect(), ..SaveLosses::default() };
    let native = gridcraft_xlsx::native_workbook(wb);
    if let Some(p) = native.as_ref().unwrap_or(wb).preserved.as_ref() {
        losses.omitted_charts.extend(p.native_chart_sheet_omissions().into_iter().map(named));
        losses.unsupported_external_charts = p.native_chart_sheet_unsupported_external_relationships().into_iter().map(named).collect();
    }
    losses
}

/// What writing `wb`, the workbook of `d` as the save would encode it, as `kind` loses: what the
/// format itself can't hold, and the password unless the format is the .xlsx package, which
/// keeps it.
fn format_losses(d: &crate::DocState, wb: &gridcraft_model::Workbook, kind: Option<FileKind>) -> SaveLosses {
    let mut losses = match kind {
        Some(FileKind::Xlsx) => xlsx_losses(wb),
        Some(FileKind::Json) => native_losses(wb),
        Some(_) => SaveLosses::default(),
        None => return SaveLosses::default(),
    };
    losses.protected = d.password.is_some();
    losses.password = losses.protected && kind != Some(FileKind::Xlsx);
    losses
}

/// What a PDF (which never holds a password) loses: the password, if the workbook has one.
fn password_losses(d: &crate::DocState) -> SaveLosses {
    let protected = d.password.is_some();
    SaveLosses { password: protected, protected, ..SaveLosses::default() }
}

/// Runs a save and adds what it lost to the result as `warnings`. A save with no loss, and one
/// that only asked for a file, return what they did before.
pub(crate) fn reported(s: &mut Session, id: &str, p: &Json, save: fn(&mut Session, &Json) -> Result<Json>) -> Result<Json> {
    let losses = save_losses(s, id, p);
    with_warnings(save(s, p)?, losses)
}

/// [`reported`] for `file.saveBytes`, whose format is named instead of a path.
pub(super) fn reported_bytes(s: &mut Session, p: &Json, save: fn(&mut Session, &Json) -> Result<Json>) -> Result<Json> {
    let losses = save_losses(s, "file.saveBytes", p);
    with_warnings(save(s, p)?, losses)
}

fn with_warnings(mut r: Json, losses: SaveLosses) -> Result<Json> {
    if let Some(o) = r.as_object_mut().filter(|_| !losses.is_empty()) {
        o.insert("warnings".into(), json!(losses.messages()));
    }
    Ok(r)
}
