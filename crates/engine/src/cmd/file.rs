//! File menu: new, open, save, close, export, properties, options.

use serde_json::{Value as Json, json};

use super::{CommandSpec, Result, Session, always, bad, bool_param, cmd, edit, has_doc, ok, str_param, target_sheet, u32_param};
use crate::{DocState, EngineError};

mod losses;
pub use losses::{SaveLosses, save_losses, xlsx_save_losses};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "file.new", "New Workbook", ["File"], Some("Cmd+N"), "{sample?: \"budget\"|\"sales\"|\"grades\"}", always, new_workbook),
        cmd!(noundo "file.open", "Open…", ["File"], Some("Cmd+O"), "{path} | {name, base64}, plus {password} for a password-protected workbook, {modifyPassword} for one with a password to modify (or {readOnly: true} to open it without; Save then asks for a new file), and {csvAsText?: bool} to keep every csv/tsv/txt field as text, with no number or date conversion (xlsx, xlsm, xls import, xlsb and ods data import, csv, tsv, txt, json)", always, open),
        cmd!(noundo "file.save", "Save", ["File"], Some("Cmd+S"), "{path?} (xlsx by default; .csv/.tsv/.json/.html/.pdf by extension) → {path, bytes, warnings?: what the format could not keep}", has_doc, |s, p| losses::reported(s, "file.save", p, save)),
        cmd!(noundo "file.saveAs", "Save As…", ["File"], Some("Cmd+Shift+S"), "{path} (.xlsx, .csv, .tsv, .json, .html, or .pdf: a PDF of the active sheet) → {path, bytes, warnings?: what the format could not keep}", has_doc, |s, p| losses::reported(s, "file.saveAs", p, save_as)),
        cmd!(query "file.saveBytes", "Encode Workbook", [], None, "{format?: xlsx|csv|tsv|json|html, acknowledge?: bool, prepareAcknowledge?: bool} → {base64, acknowledgment?, warnings?: what the format could not keep}; acknowledge: the host confirms it delivered the bytes as a saved copy (a browser download), so a cut insertion they hold claims its transfer like a saved destination; prepareAcknowledge: delivery may still be cancelled, so the claim is held pending the host's file.acknowledgeSaveBytes answer for the returned token", has_doc, |s, p| losses::reported_bytes(s, p, save_bytes)),
        cmd!(query "file.acknowledgeSaveBytes", "Acknowledge Encoded Workbook", [], None, "{acknowledgment, delivered: bool} → {acknowledged}: the host's answer for a file.saveBytes prepareAcknowledge token — a completed delivery claims the cut insertions the encoded bytes held, a cancelled or failed one leaves no claim", always, acknowledge_save_bytes),
        cmd!(noundo "file.close", "Close", ["File"], Some("Cmd+W"), "{force?: bool, document?: bool} (closes the active window, or with `document` the workbook and all its windows; the workbook closes with its last window)", has_doc, close),
        cmd!(noundo "file.exportCsv", "Export as CSV", ["File", "Export"], None, "{path, sheet?, values?: bool} → {path, bytes}: writes the cells as displayed, like Excel's Save As CSV; `values: true` writes raw values instead (full-precision numbers, ISO 8601 dates and times, TRUE/FALSE)", has_doc, |s, p| export(s, p, "csv")),
        cmd!(noundo "file.exportHtml", "Save as Web Page", ["File", "Export"], None, "{path}", has_doc, |s, p| export(s, p, "html")),
        cmd!("file.properties", "Properties", ["File"], None, "{title?, subject?, author?, company?, keywords?, description?}", has_doc, properties),
        cmd!(
            query "file.options",
            "Options",
            ["File"],
            None,
            "{} → {calculation: {mode, iterative, maxIterations, maxChange, precisionAsDisplayed}} for the active workbook (the interface opens File › Options; change settings with their own commands, e.g. formulas.calculationOptions, view.theme, app.language.set)",
            always,
            options
        ),
        cmd!(
            query "options.newWorkbookColumnWidth",
            "Default Column Width for New Workbooks",
            [],
            None,
            "{width?: 0..1800 (96-dpi pixels)} → {width}: set or read the width used for newly created workbooks",
            always,
            new_workbook_column_width
        ),
        cmd!(noundo "window.activate", "Switch Window", ["Window"], None, "{window} | {doc} | {index} (a window id, a workbook id, or the workbook's position in the list)", has_doc, activate_window),
        cmd!(noundo "window.close", "Close Window", ["Window"], None, "{window?, doc?, force?: bool} → {closed, document}: closes a window (the active one by default); its workbook closes with its last window, asking first when it has unsaved changes unless `force`", has_doc, close_window),
        cmd!(query "window.list", "Windows", ["Window"], None, "{} → [{window, doc, index, title, dirty, active, hidden}]", always, |s, _| Ok(s.window_list())),
    ]
}

/// Create a blank or sample workbook using the session region before its first calculation.
fn new_workbook(s: &mut Session, p: &Json) -> Result<Json> {
    let i = match str_param(p, "sample") {
        Some(name) => {
            let mut wb = crate::sample::build(name).ok_or_else(|| bad("file.new", format!("unknown sample `{name}`")))?;
            wb.region = s.region();
            let title = crate::sample::title(name);
            s.add_document(DocState::new(wb, None, title, crate::Trust::Local))
        }
        None => s.new_workbook(),
    };
    Ok(json!({"index": i, "title": s.doc()?.display_title()}))
}

/// Open a file or supplied bytes, then attach its document under the current session region.
fn open(s: &mut Session, p: &Json) -> Result<Json> {
    let (name, bytes, empty_placeholder) = if let Some(b) = str_param(p, "base64") {
        (
            str_param(p, "name").unwrap_or("Book.xlsx").to_string(),
            crate::io::base64_decode(b).ok_or_else(|| bad("file.open", "invalid base64"))?,
            false,
        )
    } else if let Some(path) = str_param(p, "path") {
        // Already open? Switch to it.
        if let Some(i) = s.documents().iter().position(|d| d.path.as_deref() == Some(path)) {
            s.set_active(i);
            return Ok(json!({"index": i, "alreadyOpen": true}));
        }
        let bytes = crate::io::read_file(path)?;
        // Only an existing empty .xlsx on disk is a placeholder for a new workbook.
        let empty_placeholder = bytes.is_empty()
            && std::path::Path::new(path).extension().and_then(std::ffi::OsStr::to_str).is_some_and(|ext| ext.eq_ignore_ascii_case("xlsx"));
        (path.to_string(), bytes, empty_placeholder)
    } else {
        s.ui_requests.push(crate::UiRequest::Dialog("open".into(), json!({})));
        return ok();
    };
    let encrypted = gridcraft_xlsx::sniff(&bytes) == gridcraft_xlsx::Format::Encrypted;
    let (mut wb, warnings) = if empty_placeholder {
        (gridcraft_model::Workbook::new(), Vec::new())
    } else {
        crate::io::open_bytes_with(&name, &bytes, str_param(p, "password"), bool_param(p, "csvAsText").unwrap_or(false))?
    };
    // A password to modify: the right one or a read-only open, or the workbook doesn't open.
    let mut read_only = false;
    if let Some(hash) = wb.write_reservation.as_ref().and_then(|r| r.password.as_ref()) {
        read_only = bool_param(p, "readOnly").unwrap_or(false);
        match str_param(p, "modifyPassword") {
            _ if read_only => {}
            None => return Err(EngineError::Other(format!("'{name}' {}", crate::io::MODIFY_PASSWORD_REQUIRED))),
            Some(pw) if !hash.verify(pw).map_err(|e| bad("file.open", e))? => {
                return Err(EngineError::Other(crate::io::WRONG_PASSWORD.into()));
            }
            Some(_) => {}
        }
    }
    // DATEVALUE and TIMEVALUE must use the session region on the first opening-time recalc.
    wb.region = s.region();
    wb.source_dir = str_param(p, "path").and_then(crate::io::source_dir);
    // What `CELL("filename")` reports (#1489). A workbook opened from bytes knows its name but
    // never a folder, so it reports `[name]Sheet` with none; an import reports the file it came
    // from, as Excel does, even though Save must still ask where to put the .xlsx.
    wb.source_path = match str_param(p, "path") {
        Some(path) => crate::io::source_path(path),
        None => Some(std::path::PathBuf::from(&name)),
    };
    let imported =
        matches!(crate::io::FileKind::from_path(&name), Some(crate::io::FileKind::Ods | crate::io::FileKind::Xlsb | crate::io::FileKind::Xls))
            || matches!(gridcraft_xlsx::sniff(&bytes), gridcraft_xlsx::Format::Ods | gridcraft_xlsx::Format::Xlsb | gridcraft_xlsx::Format::Xls);
    let title = if imported {
        format!("{} (imported).xlsx", std::path::Path::new(&name).file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or("Book"))
    } else {
        std::path::Path::new(&name).file_name().and_then(std::ffi::OsStr::to_str).unwrap_or("Book").to_string()
    };
    // An import has no save target: ordinary Save must ask for a new destination. Neither does a
    // workbook decrypted with its password, so Save never replaces the encrypted original with
    // an unprotected copy.
    let path = str_param(p, "path").filter(|_| !imported && !encrypted && !read_only).map(str::to_string);
    // Replace an untouched blank Book1 like Excel does.
    if s.documents().len() == 1
        && s.active().is_some_and(|d| d.path.is_none() && !d.is_dirty() && d.undo.is_empty() && d.wb.sheets.iter().all(|sh| sh.cells.is_empty()))
    {
        s.close_document(0);
    }
    // Someone else may have made the file: its active content asks before it runs.
    let mut doc = DocState::new(wb, path, title, crate::Trust::FromFile);
    if read_only {
        doc.read_only_source = str_param(p, "path").map(str::to_string);
    }
    if crate::io::FileKind::from_path(&name).is_none() && gridcraft_xlsx::sniff(&bytes) == gridcraft_xlsx::Format::Xlsx {
        doc.content_kind = Some(crate::io::FileKind::Xlsx);
    }
    let i = s.add_document(doc);
    // Reopening a destination file whose insertion was removed and
    // saved elsewhere releases its retained claim; one still holding
    // the insertion rebinds the claim to this document, renumbered
    // objects included. Only this opening is evidence: a document
    // already open at the path keeps its stale snapshot out of it.
    if let Some(path) = s.doc().ok().and_then(|d| d.path.clone()) {
        let (uid, wb) = (s.doc()?.uid, s.doc()?.saved.clone());
        s.note_destination_file_opened(uid, &path, &wb);
    }
    // The decrypted-workbook notice is for the info bar, not a message box.
    let shown: Vec<&str> = warnings.iter().map(String::as_str).filter(|w| *w != crate::io::DECRYPTED_NOTICE).collect();
    if !shown.is_empty() {
        let mut message = shown.iter().take(5).copied().collect::<Vec<_>>().join("\n\n");
        if shown.len() > 5 {
            message.push_str(&format!("\n\n{} additional import warnings.", shown.len() - 5));
        }
        s.ui_requests.push(crate::UiRequest::Message(message));
    }
    let d = s.doc()?;
    Ok(
        json!({"index": i, "title": d.display_title(), "sheets": d.wb.sheets.iter().map(|s| s.name.clone()).collect::<Vec<_>>(), "warnings": warnings}),
    )
}

/// Whether two paths name one file, whatever their spelling (`./book.xlsx`, a symlink).
fn same_file(a: &str, b: &str) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

fn save(s: &mut Session, p: &Json) -> Result<Json> {
    let path = match str_param(p, "path").map(str::to_string).or_else(|| s.active().and_then(|d| d.path.clone())) {
        Some(p) => p,
        None => {
            s.ui_requests.push(crate::UiRequest::Dialog("saveAs".into(), json!({"saveAs": false})));
            return ok();
        }
    };
    if s.active().and_then(|d| d.read_only_source.as_deref()).is_some_and(|src| same_file(src, &path)) {
        return Err(bad("file.save", "is reserved by its author and open read-only. Save As to another file."));
    }
    // A PDF is a print of the sheet (Page Setup applies), not a copy of the workbook: the
    // document keeps its file and its unsaved changes.
    if std::path::Path::new(&path).extension().and_then(std::ffi::OsStr::to_str).is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
        return super::print::export_pdf(s, &json!({"path": path}));
    }
    // A full-fidelity save must not leave a cut transfer in two files
    // (see `Session::check_transfer_save`); a CSV or web page carries no
    // floating objects and is not guarded.
    {
        let d = s.doc()?;
        if matches!(save_kind(d, &path), Some(crate::io::FileKind::Xlsx | crate::io::FileKind::Json)) {
            s.check_transfer_save(d.uid)?;
        }
    }
    // The file this save leaves behind, when it writes a different
    // one: a cut insertion its saved state holds keeps its claim
    // there (see `Session::retain_previous_file_claims`).
    let leaving = {
        let d = s.doc()?;
        match (&d.path, save_kind(d, &path)) {
            (Some(old), Some(crate::io::FileKind::Xlsx | crate::io::FileKind::Json)) if !same_file(old, &path) => {
                Some((d.uid, old.clone(), d.saved.clone()))
            }
            _ => None,
        }
    };
    let d = s.doc_mut()?;
    // Relative paths to linked workbooks are rewritten for the new folder.
    let kind = save_kind(d, &path);
    let rebased = crate::io::source_dir(&path).and_then(|f| gridcraft_xlsx::rebase_links(&d.wb, &f));
    let wb = rebased.as_ref().unwrap_or(&d.wb);
    let bytes = match kind {
        Some(kind) => crate::io::save_bytes_as(wb, &path, kind)?,
        None => crate::io::save_bytes(wb, &path)?,
    };
    crate::io::write_file(&path, &bytes)?;
    // Only a field the user was not told about yet raises the notice: a known path is no proof,
    // since a Distinct Count added after an earlier save is still unreported.
    let distinct = distinct_count_fields(wb);
    let distinct_notice = kind == Some(crate::io::FileKind::Xlsx) && distinct.iter().any(|f| !d.distinct_disclosed.contains(f));
    if kind == Some(crate::io::FileKind::Xlsx) {
        d.distinct_disclosed = distinct;
    }
    // Only a full-fidelity format clears the dirty flag and becomes the document's file.
    if matches!(kind, Some(crate::io::FileKind::Xlsx | crate::io::FileKind::Json)) {
        // The new file is the workbook's own now, so `CELL("filename")` reports it (#1489). Set
        // before the `saved` snapshot, or the workbook would read as dirty the moment it was
        // saved; and only when it changes, so an ordinary Save does not clone the workbook.
        let file = crate::io::source_path(&path);
        if d.wb.source_path != file {
            std::sync::Arc::make_mut(&mut d.wb).source_path = file;
        }
        d.saved = d.wb.clone();
        d.path = Some(path.clone());
    }
    if let Some((uid, old_path, old_saved)) = &leaving {
        s.retain_previous_file_claims(*uid, old_path, old_saved);
    }
    if distinct_notice {
        s.ui_requests.push(crate::UiRequest::Message(DISTINCT_COUNT_NOTICE.into()));
    }
    // Saving this file without a retained claim's insertion — the
    // reopened destination with its copy deleted — releases the
    // claim. Only this save is evidence: another open document's
    // stale snapshot of the path never releases it.
    if matches!(kind, Some(crate::io::FileKind::Xlsx | crate::io::FileKind::Json)) {
        let (uid, wb) = (s.doc()?.uid, s.doc()?.saved.clone());
        s.note_destination_file_saved(uid, &path, &wb);
    }
    Ok(json!({"path": path, "bytes": bytes.len()}))
}

/// The format saving `d` at `path` writes: the document's own file keeps the format its content
/// had when opened; any other path goes by its extension.
fn save_kind(d: &DocState, path: &str) -> Option<crate::io::FileKind> {
    crate::io::FileKind::from_path(path).or(d.content_kind.filter(|_| d.path.as_deref() == Some(path)))
}

/// Shown when a workbook with a Distinct Count PivotTable value field is saved as .xlsx for the first time (#3336): the
/// file stores a plain Count that only GridCraft's private marker turns back into Distinct Count.
const DISTINCT_COUNT_NOTICE: &str = "This workbook has a PivotTable with a Distinct Count value field. In the .xlsx file it is stored as a plain Count plus a marker that only GridCraft reads, so Excel's Refresh turns it into a plain count.";

/// Every Distinct Count value field of the workbook, as (sheet, pivot, value) positions.
fn distinct_count_fields(wb: &gridcraft_model::Workbook) -> Vec<(usize, usize, usize)> {
    let mut fields = Vec::new();
    for (si, sheet) in wb.sheets.iter().enumerate() {
        for (pi, pt) in sheet.pivots.iter().enumerate() {
            for (vi, v) in pt.values.iter().enumerate() {
                if v.func == gridcraft_model::PivotFunc::DistinctCount {
                    fields.push((si, pi, vi));
                }
            }
        }
    }
    fields
}

fn save_as(s: &mut Session, p: &Json) -> Result<Json> {
    if str_param(p, "path").is_none() {
        s.ui_requests.push(crate::UiRequest::Dialog("saveAs".into(), json!({"saveAs": true})));
        return ok();
    }
    save(s, p)
}

fn save_bytes(s: &mut Session, p: &Json) -> Result<Json> {
    let fmt = str_param(p, "format").unwrap_or("xlsx");
    let d = s.doc()?;
    // The guarded formats are the ones the writer below resolves the
    // name to: `XLSX`, `xlsm` and the other macro/template kinds write
    // the full workbook just as `xlsx` does, so they are guarded too.
    let full_fidelity = matches!(crate::io::FileKind::from_path(&format!("Book.{fmt}")), Some(crate::io::FileKind::Xlsx | crate::io::FileKind::Json));
    if full_fidelity {
        s.check_transfer_save(d.uid)?;
    }
    let acknowledge = bool_param(p, "acknowledge").unwrap_or(false);
    let prepare = bool_param(p, "prepareAcknowledge").unwrap_or(false);
    if acknowledge && prepare {
        return Err(bad("file.saveBytes", "acknowledge and prepareAcknowledge are alternatives; pass one"));
    }
    // Acknowledging delivery is the host's assertion that a saved
    // copy left the session. A workbook-authored action — a macro
    // step, whose returned bytes the runner discards, or a command
    // button — is not that host and cannot make it: encoding stays
    // available to it, the claim does not.
    if full_fidelity && (acknowledge || prepare) && s.authored_doc.is_some() {
        return Err(bad(
            "file.saveBytes",
            "a macro or button can't acknowledge delivering the workbook as a saved copy; encode it without acknowledge",
        ));
    }
    let name = format!("{}.{fmt}", std::path::Path::new(&d.display_title()).file_stem().and_then(|x| x.to_str()).unwrap_or("Book"));
    // The file name goes into a PivotChart's link to its PivotTable.
    let bytes = crate::io::save_bytes(&d.wb, &name)?;
    // The host acknowledges delivering these bytes as a saved copy (a
    // browser download): a cut insertion they hold is durable in that
    // copy although the live workbook's saved snapshot never moved, so
    // it claims its transfer. Encoding alone, without the
    // acknowledgment, records nothing. A host whose delivery may
    // still be cancelled prepares the acknowledgment instead and
    // answers for the token once delivery is known, so cancelling
    // the browser save picker leaves no claim.
    let distinct_notice = fmt == "xlsx" && !distinct_count_fields(&d.wb).is_empty();
    let uid = d.uid;
    let mut result = json!({"name": name, "base64": crate::io::base64_encode(&bytes), "bytes": bytes.len()});
    if full_fidelity && acknowledge {
        s.record_exported_transfer_claims(uid);
    } else if full_fidelity && prepare {
        result["acknowledgment"] = json!(s.prepare_exported_transfer_claims(uid));
    }
    if distinct_notice {
        s.ui_requests.push(crate::UiRequest::Message(DISTINCT_COUNT_NOTICE.into()));
    }
    Ok(result)
}

/// The host's answer for a prepared download acknowledgment (see
/// `file.saveBytes`): only the host that took the bytes can say
/// whether they were delivered, so a workbook-authored action
/// cannot answer for it either.
fn acknowledge_save_bytes(s: &mut Session, p: &Json) -> Result<Json> {
    if s.authored_doc.is_some() {
        return Err(bad("file.acknowledgeSaveBytes", "a macro or button can't acknowledge delivering the workbook as a saved copy"));
    }
    let token = p.get("acknowledgment").and_then(Json::as_u64).ok_or_else(|| bad("file.acknowledgeSaveBytes", "missing `acknowledgment` token"))?;
    let delivered = bool_param(p, "delivered").ok_or_else(|| bad("file.acknowledgeSaveBytes", "missing `delivered`"))?;
    if !s.acknowledge_exported_transfer_claims(token, delivered) {
        return Err(bad("file.acknowledgeSaveBytes", "unknown acknowledgment token; it was already answered or forgotten"));
    }
    Ok(json!({"acknowledged": delivered}))
}

/// File › Close closes the active window; the workbook closes with its last window.
fn close(s: &mut Session, p: &Json) -> Result<Json> {
    if !bool_param(p, "document").unwrap_or(false)
        && let Some(id) = s.active_window()
        && let Some(doc) = s.window(id).map(|w| w.doc_uid)
        && s.windows().iter().filter(|w| w.doc_uid == doc).count() > 1
    {
        s.close_window(id);
        return Ok(json!({"closed": true, "document": false}));
    }
    let force = bool_param(p, "force").unwrap_or(false);
    let d = s.doc()?;
    if d.is_dirty() && !force {
        s.ui_requests.push(crate::UiRequest::Dialog("saveChanges".into(), json!({"title": d.display_title()})));
        return Ok(json!({"closed": false, "dirty": true}));
    }
    s.check_transfer_close(d.uid)?;
    let i = s.active_index();
    s.close_document(i);
    Ok(json!({"closed": true}))
}

fn export(s: &mut Session, p: &Json, ext: &str) -> Result<Json> {
    let path = str_param(p, "path").ok_or_else(|| bad("file.export", "missing `path`"))?.to_string();
    let d = s.doc()?;
    let wb = (*d.wb).clone();
    if p.get("sheet").is_some() {
        wb.set_active_sheet(target_sheet(s, p)?);
    }
    let target = if path.ends_with(&format!(".{ext}")) { path.clone() } else { format!("{path}.{ext}") };
    let bytes = if ext == "csv" && bool_param(p, "values").unwrap_or(false) {
        crate::io::csv_values_bytes(&wb)?
    } else {
        crate::io::save_bytes(&wb, &target)?
    };
    crate::io::write_file(&target, &bytes)?;
    Ok(json!({"path": target, "bytes": bytes.len()}))
}

fn properties(s: &mut Session, p: &Json) -> Result<Json> {
    edit(s, |cx| {
        let pr = &mut cx.wb.props;
        let mut fields = serde_json::Map::new();
        for (k, slot) in [
            ("title", &mut pr.title),
            ("subject", &mut pr.subject),
            ("author", &mut pr.author),
            ("company", &mut pr.company),
            ("keywords", &mut pr.keywords),
            ("description", &mut pr.description),
        ] {
            if let Some(v) = str_param(p, k) {
                *slot = v.to_string();
            }
            fields.insert(k.to_owned(), Json::String(slot.clone()));
        }
        Ok(Json::Object(fields))
    })
}

/// File › Options: reports the workbook-level settings and asks the interface to show its Options
/// page. Nothing changes here; every setting has its own command.
fn options(s: &mut Session, _: &Json) -> Result<Json> {
    s.ui_requests.push(crate::UiRequest::Dialog("options".into(), json!({})));
    let calculation = s.active().map(|d| {
        let c = &d.wb.calc;
        let mode = match c.mode {
            gridcraft_model::CalcMode::Automatic => "automatic",
            gridcraft_model::CalcMode::AutomaticExceptTables => "automaticExceptTables",
            gridcraft_model::CalcMode::Manual => "manual",
        };
        json!({"mode": mode, "iterative": c.iterative, "maxIterations": c.max_iterations, "maxChange": c.max_change, "precisionAsDisplayed": c.precision_as_displayed})
    });
    Ok(json!({"calculation": calculation}))
}

/// Application preference, not a workbook edit. An empty request reads it.
fn new_workbook_column_width(s: &mut Session, p: &Json) -> Result<Json> {
    if let Some(value) = p.get("width").filter(|v| !v.is_null()) {
        let width = value
            .as_f64()
            .filter(|w| w.is_finite() && (0.0..=1800.0).contains(w))
            .ok_or_else(|| bad("options.newWorkbookColumnWidth", "`width` must be a number from 0 to 1800 pixels"))?;
        s.prefs.default_column_width = width as f32;
    }
    // Reply with the shortest decimal the stored f32 prints as (112.3, not 112.30000305175781).
    let width = s.prefs.new_workbook_column_width();
    Ok(json!({"width": width.to_string().parse::<f64>().unwrap_or(f64::from(width))}))
}
fn activate_window(s: &mut Session, p: &Json) -> Result<Json> {
    let id = match u32_param(p, "index").filter(|_| p.get("window").is_none_or(Json::is_null) && p.get("doc").is_none_or(Json::is_null)) {
        Some(i) => {
            let uid = s.documents().get(i as usize).map(|d| d.uid).ok_or_else(|| bad("window.activate", "no such window"))?;
            s.doc_window(uid).ok_or_else(|| bad("window.activate", "no such window"))?
        }
        None if p.get("window").is_none_or(Json::is_null) && p.get("doc").is_none_or(Json::is_null) => {
            return Err(bad("window.activate", "missing `window`"));
        }
        None => super::extra::window_param(s, "window.activate", p)?,
    };
    s.unhide_window(id);
    ok()
}

fn close_window(s: &mut Session, p: &Json) -> Result<Json> {
    let id = super::extra::window_param(s, "window.close", p)?;
    let doc = s.window(id).map(|w| w.doc_uid).unwrap_or_default();
    if s.windows().iter().filter(|w| w.doc_uid == doc).count() > 1 {
        s.close_window(id);
        return Ok(json!({"closed": true, "document": false}));
    }
    let force = bool_param(p, "force").unwrap_or(false);
    let d = s.documents().iter().find(|d| d.uid == doc).ok_or(crate::EngineError::NoDocument)?;
    if d.is_dirty() && !force {
        let title = d.display_title();
        s.activate_window(id);
        s.ui_requests.push(crate::UiRequest::Dialog("saveChanges".into(), json!({"title": title})));
        return Ok(json!({"closed": false, "dirty": true}));
    }
    s.check_transfer_close(doc)?;
    s.close_window(id);
    Ok(json!({"closed": true, "document": true}))
}
