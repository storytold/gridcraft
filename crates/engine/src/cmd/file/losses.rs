//! What saving the workbook would lose: the notice an interactive save asks about first, and the
//! `warnings` of a programmatic one.

use serde_json::{Value as Json, json};

use super::{Result, Session, str_param};
use crate::io::FileKind;

/// Sheet names a warning spells out before it only counts the rest.
const MAX_NAMES: usize = 10;

/// What a save would lose. Equal when the same sheets lose something, whatever they are called or
/// wherever they are, and the password is lost or kept alike, so agreeing to a loss is agreeing to
/// exactly these losses; the messages name only some of the sheets.
#[derive(Clone, Debug, Default)]
pub struct SaveLosses {
    /// The sheets left out of whole-workbook printing: their identity and name, in tab order.
    excluded: Vec<(u64, String)>,
    /// The workbook was opened with a password and the format can't keep it.
    password: bool,
    /// The workbook was opened with a password, kept or not: not a loss, but a GridCraft workbook
    /// (.json) would drop it, so .json is no way out of the other losses.
    protected: bool,
}

impl PartialEq for SaveLosses {
    fn eq(&self, other: &SaveLosses) -> bool {
        let sheets = |l: &SaveLosses| l.excluded.iter().map(|(uid, _)| *uid).collect::<std::collections::BTreeSet<_>>();
        sheets(self) == sheets(other) && self.password == other.password
    }
}

impl SaveLosses {
    pub fn loses_password(&self) -> bool {
        self.password
    }

    pub fn is_empty(&self) -> bool {
        self.excluded.is_empty() && !self.password
    }

    /// Whether a GridCraft workbook (.json) is a way out: not for a workbook opened with a
    /// password, which .json drops too.
    pub fn offers_json(&self) -> bool {
        !self.protected
    }

    /// What to tell the user, one message for each kind of loss.
    pub fn messages(&self) -> Vec<String> {
        self.messages_with(|text| text)
    }

    /// Translate templates before inserting worksheet names and counts.
    pub fn messages_with<'a>(&self, tr: impl Fn(&'static str) -> &'a str) -> Vec<String> {
        let mut messages = Vec::new();
        if self.password {
            messages.push(
                tr("This workbook is password-protected, and this format can't keep the password: anyone can open the saved file. Save it as an Excel workbook (.xlsx) to keep the password.").to_string(),
            );
        }
        if self.excluded.is_empty() {
            return messages;
        }
        let mut list = self.excluded.iter().take(MAX_NAMES).map(|(_, name)| name.as_str()).collect::<Vec<_>>().join(", ");
        if let Some(more) = self.excluded.len().checked_sub(MAX_NAMES).filter(|n| *n > 0) {
            list.push_str(&tr(" (and {more} more)").replace("{more}", &more.to_string()));
        }
        let json = if self.offers_json() { tr(" A GridCraft workbook (.json) keeps it.") } else { "" };
        messages.push(tr(
            "An .xlsx file can't keep that a sheet is left out of whole-workbook printing. Once the file is opened again, these sheets print with the others: {list}."
        ).replace("{list}", &list) + json);
        messages
    }
}

/// What the save command `id` (`file.save`, `file.saveAs`, `file.exportCsv`, `file.exportHtml`,
/// `file.exportPdf`, `file.print` with a `path`) with these params would lose; nothing when the
/// format keeps everything, and when the command would ask for a file first (Save As with no path
/// always does, so nothing is known about what it writes).
pub fn save_losses(s: &Session, id: &str, p: &Json) -> SaveLosses {
    let Some(d) = s.active() else { return SaveLosses::default() };
    // An export writes its own format whatever the path's extension says; a PDF with no path is
    // handed over as bytes, still without the password.
    match id {
        "file.saveBytes" => {
            let name = format!("Book.{}", str_param(p, "format").unwrap_or("xlsx"));
            return kind_losses(d, FileKind::from_path(&name));
        }
        "file.exportCsv" => return kind_losses(d, Some(FileKind::Csv)),
        "file.exportHtml" => return kind_losses(d, Some(FileKind::Html)),
        "file.exportPdf" => return password_losses(d),
        // Printing writes a file only when it is given a path.
        "file.print" if str_param(p, "path").is_some_and(|x| !x.is_empty()) => return password_losses(d),
        "file.print" => return SaveLosses::default(),
        _ => {}
    }
    let own = d.path.as_deref().filter(|_| id != "file.saveAs");
    let Some(path) = str_param(p, "path").or(own) else { return SaveLosses::default() };
    // Save writes a .pdf as a PDF of the active sheet, which is not a `FileKind`.
    if std::path::Path::new(path).extension().and_then(std::ffi::OsStr::to_str).is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
        return password_losses(d);
    }
    kind_losses(d, super::save_kind(d, path))
}

/// What writing `d` as `kind` loses. CSV, TSV, HTML and JSON are copies that never become an
/// encrypted file, so for them only the password is asked about; the .xlsx family keeps it.
fn kind_losses(d: &crate::DocState, kind: Option<FileKind>) -> SaveLosses {
    match kind {
        Some(FileKind::Xlsx) => xlsx_losses(d),
        Some(_) => password_losses(d),
        None => SaveLosses::default(),
    }
}

/// What a copy that can't be encrypted (CSV, HTML, JSON, PDF) loses: the password, if any.
fn password_losses(d: &crate::DocState) -> SaveLosses {
    SaveLosses { password: d.password.is_some(), protected: d.password.is_some(), ..SaveLosses::default() }
}

/// What encoding the active workbook as .xlsx (a download) would lose.
pub fn xlsx_save_losses(s: &Session) -> SaveLosses {
    s.active().map(xlsx_losses).unwrap_or_default()
}

fn xlsx_losses(d: &crate::DocState) -> SaveLosses {
    let excluded = d.wb.sheets.iter().filter(|sh| sh.print.excluded).map(|sh| (sh.uid.get(), sh.name.clone())).collect();
    SaveLosses { excluded, password: false, protected: d.password.is_some() }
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
