//! File menu: new, open, save, close, export, properties, options.

use serde_json::{Value as Json, json};

use super::{CommandSpec, Result, Session, always, bad, bool_param, cmd, edit, has_doc, ok, str_param, target_sheet, u32_param};
use crate::{DocState, EngineError};

mod losses;
pub use losses::{SaveLosses, save_losses, xlsx_save_losses};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "file.new", "New Workbook", ["File"], Some("Cmd+N"), "{sample?: \"budget\"|\"sales\"|\"grades\"}", always, new_workbook),
        cmd!(noundo "file.open", "Open…", ["File"], Some("Cmd+O"), "{path} | {name, base64}, plus {password} for a password-protected workbook, {modifyPassword} for one with a password to modify (or {readOnly: true} to open it without; Save then asks for a new file), and {csvAsText?: bool} to keep every csv/tsv/txt/prn field as text, with no number or date conversion (xlsx, xlsm, xls import, xlsb and ods data import, csv, tsv, txt, prn, json). A text file also takes {delimiter?: \"auto\" (a sep= line's, else comma, semicolon or tab, whichever fits) | \";\" (any one character) | \"none\" (each line in one cell), treatConsecutive?: bool, textQualifier?: \"\\\"\" | \"'\" | \"none\", startRow?: int (the first line read, from 1), decimal?: \".\" | \",\"}; without `delimiter`, .txt and .tsv split at tabs, .prn keeps each line in one cell and .csv is \"auto\"", always, open),
        cmd!(query "file.previewText", "Preview Text File", [], None, "{path} | {name, base64}, file.open's text settings (delimiter, treatConsecutive, textQualifier, startRow, decimal, csvAsText) and {rows?: 20 (at most 200)} → {preview: [[text, …], …], delimiter: the one the lines were split at, or null, warnings, partial: whether the file goes on past the first MiB, which is all that is read}; opens nothing", always, preview_text),
        cmd!(noundo "file.save", "Save", ["File"], Some("Cmd+S"), "{path?} (xlsx by default; .csv/.tsv/.prn/.json/.html/.pdf by extension) → {path, bytes, warnings?: what the format could not keep}", has_doc, |s, p| losses::reported(s, "file.save", p, save)),
        cmd!(noundo "file.saveAs", "Save As…", ["File"], Some("Cmd+Shift+S"), "{path} (.xlsx, .csv, .tsv, .prn (formatted text), .json, .html, or .pdf: a PDF of the active sheet) → {path, bytes, warnings?: what the format could not keep}", has_doc, |s, p| losses::reported(s, "file.saveAs", p, save_as)),
        cmd!(query "file.saveBytes", "Encode Workbook", [], None, "{format?: xlsx|csv|tsv|prn|json|html} → {base64, warnings?: what the format could not keep}", has_doc, |s, p| losses::reported_bytes(s, p, save_bytes)),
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
    let text = text_options("file.open", p)?;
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
        crate::io::open_bytes_text(&name, &bytes, str_param(p, "password"), &text)?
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

/// The settings `file.open` and `file.previewText` read a text file with. A value of the wrong kind
/// is an error, never the default.
fn text_options(cmd: &str, p: &Json) -> Result<crate::io::TextOpen> {
    use crate::io::TextSplit;
    let text = |key: &str| match p.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(v) => v.as_str().map(Some).ok_or_else(|| bad(cmd, format!("`{key}` is a string"))),
    };
    let mut open = crate::io::TextOpen::default();
    open.options.parse_values = !bool_param(p, "csvAsText").unwrap_or(false);
    open.split = match text("delimiter")? {
        None => TextSplit::ByKind,
        Some("auto") => TextSplit::Detect,
        Some("none") => TextSplit::Lines,
        Some(_) => super::extra::delimiter_param(p)?.map_or(TextSplit::ByKind, TextSplit::At),
    };
    open.options.merge_delimiters = match p.get("treatConsecutive") {
        None | Some(Json::Null) => false,
        Some(v) => v.as_bool().ok_or_else(|| bad(cmd, "`treatConsecutive` is true or false"))?,
    };
    match text("textQualifier")? {
        None | Some("\"") => {}
        Some("'") => open.options.quote = b'\'',
        Some("none") => open.options.no_quote = true,
        Some(other) => return Err(bad(cmd, format!("unknown `textQualifier` `{other}`: use \"\\\"\", \"'\" or \"none\""))),
    }
    open.options.skip_lines = match p.get("startRow") {
        None | Some(Json::Null) => 0,
        Some(v) => {
            let row = v.as_u64().filter(|row| *row >= 1).ok_or_else(|| bad(cmd, "`startRow` is a line number from 1"))?;
            u32::try_from(row - 1).unwrap_or(u32::MAX)
        }
    };
    match text("decimal")? {
        None | Some(".") => {}
        // German (Germany) stands for the files written with a decimal comma: groups with a point,
        // days first in `31.12.2026`, amounts in euros.
        Some(",") => open.options.region = gridcraft_core::region::lookup("de-DE"),
        Some(other) => return Err(bad(cmd, format!("unknown `decimal` `{other}`: use \".\" or \",\""))),
    }
    Ok(open)
}

/// The first rows of a text file as `file.open` would read it with the same settings. Only the
/// start of the file is read, since a dialog asks again on every change.
fn preview_text(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "file.previewText";
    let limit = crate::io::PREVIEW_BYTES;
    // One byte more than the limit says whether the file goes on.
    let (name, mut bytes, cut) = if let Some(b) = str_param(p, "base64") {
        // Four characters hold three bytes.
        let head = b.get(..(limit / 3 + 1) * 4).unwrap_or(b);
        let bytes = crate::io::base64_decode(head).ok_or_else(|| bad(CMD, "invalid base64"))?;
        (str_param(p, "name").unwrap_or("Book.txt"), bytes, head.len() < b.len())
    } else if let Some(path) = str_param(p, "path") {
        (path, crate::io::read_file_head(path, limit as u64 + 1)?, false)
    } else {
        return Err(bad(CMD, "missing `path` or `base64`"));
    };
    let partial = cut || bytes.len() > limit;
    if partial {
        bytes.truncate(limit);
        // Up to the last line end, so neither a row nor a character is cut in two.
        if let Some(end) = bytes.iter().rposition(|b| matches!(b, b'\r' | b'\n')) {
            bytes.truncate(end + 1);
        }
    }
    let rows = u32_param(p, "rows").unwrap_or(20).min(200);
    let r = crate::io::preview_text(name, &bytes, &text_options(CMD, p)?, rows, s.region())?;
    Ok(json!({"preview": r.rows, "delimiter": r.delimiter, "warnings": r.warnings, "partial": partial}))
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
    if distinct_notice {
        s.ui_requests.push(crate::UiRequest::Message(DISTINCT_COUNT_NOTICE.into()));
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
    let name = format!("{}.{fmt}", std::path::Path::new(&d.display_title()).file_stem().and_then(|x| x.to_str()).unwrap_or("Book"));
    // The file name goes into a PivotChart's link to its PivotTable.
    let bytes = crate::io::save_bytes(&d.wb, &name)?;
    if fmt == "xlsx" && !distinct_count_fields(&d.wb).is_empty() {
        s.ui_requests.push(crate::UiRequest::Message(DISTINCT_COUNT_NOTICE.into()));
    }
    Ok(json!({"name": name, "base64": crate::io::base64_encode(&bytes), "bytes": bytes.len()}))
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
    s.close_window(id);
    Ok(json!({"closed": true, "document": true}))
}
