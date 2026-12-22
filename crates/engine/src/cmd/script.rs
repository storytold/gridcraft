//! Office Scripts: saved TypeScript programs that drive the workbook through the ExcelScript
//! object model, and the recorder that writes one from the command journal.
//!
//! The scripts live outside the workbook, in the application's settings folder
//! ([`gridcraft_script::ScriptStore`]), so opening a workbook never carries someone else's code.
//! A run is one undo step: the bridge turns each call into a command (see [`crate::script`]),
//! failures and timeouts roll the whole run back, and `script.run` itself is not journaled — the
//! commands it issued are.
//!
//! Recording reads the existing journal: `script.record {on: true}` remembers its position and
//! `{on: false}` turns what arrived since into a script. Nothing about the running session is
//! recorded twice.

use serde_json::{Value as Json, json};

use gridcraft_script::host::Limits;
use gridcraft_script::recorder::JournalStep;
use gridcraft_script::{ScriptStore, StoreError};

use super::{CommandSpec, EngineError, Result, Session, bad, bool_param, cmd, str_param};

/// What the pane says when there is no runtime at all (wasm, or a host that never installed one).
const NO_RUNTIME: &str = "Office Scripts need Bun, a JavaScript/TypeScript runtime, which is downloaded separately. \
                          Install Bun, then point GridCraft at it with GRIDCRAFT_BUN or put it in the runtimes folder \
                          (Automate ▸ Office Scripts shows both). This build has no script runtime.";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "script.list",
            "List Scripts",
            ["Automate", "Scripting Tools"],
            None,
            "{} → [{id, name, code, created, modified}] (created and modified in milliseconds since 1970-01-01 UTC)",
            super::always,
            list
        ),
        cmd!(
            "script.save",
            "Save Script",
            ["Automate", "Scripting Tools"],
            None,
            "{name, code, id?} saves the script under the name (replacing a script with that name, ignoring case) → {id, name, code, created, modified}; the code is checked for balanced strings, comments and brackets, and the run reports the real error",
            super::always,
            save
        ),
        cmd!("script.delete", "Delete Script", ["Automate", "Scripting Tools"], None, "{id}", super::always, delete),
        cmd!(
            query "script.runtime",
            "Script Runtime",
            ["Automate", "Scripting Tools"],
            None,
            "{} → {found, message, path?, expectedPath, downloadUrl, version?}: where the Office Scripts runtime is, or what to do about it",
            super::always,
            runtime
        ),
        cmd!(
            query "script.run",
            "Run Script",
            ["Automate", "Scripting Tools"],
            None,
            "{id | code, timeoutMs? (default 30000, at most 600000)} runs the script as one undo step; a syntax error, a runtime error or a timeout leaves the workbook as it was → {id?, name?, calls, output: [console.log lines]}",
            super::has_doc,
            run
        ),
        cmd!(query "script.workbook", "Script Workbook", [], None, "{} → {name, app, version, activeSheet, dirty}: the workbook facts the Office Scripts bridge reads", super::always, workbook_info),
        cmd!(
            query "script.rangeInfo",
            "Script Range Info",
            [],
            None,
            "{range?, sheet?} → {sheet, address, rowIndex, columnIndex, rowCount, columnCount, values, texts, formulas, numberFormats} (the used range when `range` is omitted); bridge support for Office Scripts getters",
            super::has_doc,
            range_info
        ),
        cmd!(
            query "script.rangeBorders",
            "Script Range Borders",
            [],
            None,
            "{range, sheet?} → {sheet, address, borders: {top, bottom, left, right, diagonalDown, diagonalUp}}: the border lines of the cells each edge writes, without the range's values (bridge support for RangeBorder)",
            super::has_doc,
            borders_info
        ),
        cmd!(
            query "script.sheets", "Script Sheets", [], None, "{} → {workbook, active, sheets: [{name, index, usedRange, visible, standardHeight, standardWidth, tables, charts}]}: bridge support for the Worksheet collection", super::has_doc, sheets_info
        ),
        cmd!(
            query "script.selection",
            "Script Selection",
            [],
            None,
            "{} → {sheet, address, active, areas: [{sheet, address}]}: the selection as Office Scripts sees it",
            super::has_doc,
            selection_info
        ),
        cmd!(
            query "script.tables",
            "Script Tables",
            [],
            None,
            "{sheet?} → [{name, range, headerRow, totalsRow, style, columns: [{name, index, range, headerRowRange, dataBodyRange, totalsRowRange}]}]: bridge support for Table",
            super::has_doc,
            tables_info
        ),
        cmd!(
            query "script.charts",
            "Script Charts",
            [],
            None,
            "{sheet?} → [{id, index, name, type, source, left, top, width, height, worksheet}]: bridge support for Chart",
            super::has_doc,
            charts_info
        ),
        cmd!(
            query "script.validation",
            "Script Validation",
            [],
            None,
            "{cell?, sheet?} → {type, operator, formula1, formula2, allowBlank, errorStyle, errorTitle, errorMessage, inputTitle, inputMessage} or null: bridge support for DataValidation, with ExcelScript's enum names (`WholeNumber`, `EqualTo`, `Stop`)",
            super::has_doc,
            validation_info
        ),
        cmd!(
            query "script.folder",
            "Script Folder",
            ["Automate", "Scripting Tools"],
            None,
            "{path?: a folder GridCraft keeps scripts in, e.g. a synced OneDrive/Documents/Office Scripts; path: \"\" resets to the app's own folder} → {folder, default, custom}",
            super::always,
            folder
        ),
        cmd!(
            query "script.osts",
            "Script File Format",
            [],
            None,
            "{id?} → {formatVersion, apiInfo, honoured, bodyCrLf, unknownFields}: whether GridCraft can honour the file's Office Scripts API variant",
            super::always,
            osts_info
        ),
        cmd!(
            "script.import",
            "Import Script",
            ["Automate", "Scripting Tools"],
            None,
            "{path, name?} imports an Office Scripts .osts file (version 0.x, CRLF body, unknown fields kept) → {id, name, code, created, modified}",
            super::always,
            import
        ),
        cmd!(
            "script.export",
            "Export Script",
            ["Automate", "Scripting Tools"],
            None,
            "{id, path} writes the script as an Office Scripts .osts file, with the fields it was imported with → {path, bytes}",
            super::always,
            export
        ),
        cmd!(
            noundo "script.record",
            "Record Script",
            ["Automate", "Scripting Tools"],
            None,
            "{on?: bool, name?} toggles recording from the command journal; on stopping, the commands since it started become a script (Recorded Script, or `name`) → {recording} or {recording: false, id, name, code, steps, skipped: [{id, reason}]}",
            super::always,
            record
        ),
    ]
}

fn store(s: &Session) -> Result<ScriptStore> {
    s.scripts_dir
        .clone()
        .map(ScriptStore::new)
        .ok_or_else(|| EngineError::Other("Office Scripts are unavailable: this session has no scripts folder to keep them in.".into()))
}

/// The scripts folder for an operation that only reads it (`script.list`, `script.run`,
/// `script.osts`, `script.export`).
fn read_store(s: &Session) -> Result<ScriptStore> {
    allowed_store(s, false)
}

/// The scripts folder for an operation that writes it (`script.save`, `script.delete`,
/// `script.record`, `script.import`). A save or a delete lists the folder first, so a write also
/// needs read authority.
fn write_store(s: &Session) -> Result<ScriptStore> {
    allowed_store(s, true)
}

/// A confined session (`gridcraft-cli mcp` with automation roots) may only use a scripts folder
/// inside them. Every path the store touches is `<folder>/<id>.json` with an id it made or
/// validated, and it never follows a symlink in the folder. In a confined session the folder is
/// pinned through the retained automation root, so the store's list, load, save and delete go
/// through that handle and never reopen the checked pathname; without roots nothing is checked.
fn allowed_store(s: &Session, write: bool) -> Result<ScriptStore> {
    let folder = store(s)?;
    let dir = folder.root().display().to_string();
    #[cfg(not(target_arch = "wasm32"))]
    if crate::file_access::confined() {
        let pinned = crate::file_access::open_script_dir(&dir, write).map_err(|e| bad("script", e))?;
        return Ok(ScriptStore::pinned(dir.as_str(), pinned));
    }
    if write {
        crate::file_access::check_write(&dir).map_err(|e| bad("script", e))?;
    }
    crate::file_access::check_read(&dir).map_err(|e| bad("script", e))?;
    Ok(folder)
}

fn store_error(cmd: &str, e: StoreError) -> EngineError {
    bad(cmd, e.to_string())
}

fn list(s: &mut Session, _: &Json) -> Result<Json> {
    let records = read_store(s)?.list().map_err(|e| store_error("script.list", e))?;
    serde_json::to_value(records).map_err(|e| EngineError::Other(e.to_string()))
}

fn save(s: &mut Session, p: &Json) -> Result<Json> {
    let name = str_param(p, "name").ok_or_else(|| bad("script.save", "missing `name`"))?;
    let code = str_param(p, "code").ok_or_else(|| bad("script.save", "missing `code`"))?;
    let expected = str_param(p, "id");
    let modified = revision_param(p, "script.save")?;
    if modified.is_some() && expected.is_none() {
        return Err(bad("script.save", "a revision check needs the script `id`"));
    }
    let store = write_store(s)?;
    let record = match modified {
        Some(modified) => store.save_checked_revision(name, code, expected, modified),
        None => store.save_checked(name, code, expected),
    }
    .map_err(|e| store_error("script.save", e))?;
    serde_json::to_value(record).map_err(|e| EngineError::Other(e.to_string()))
}

fn delete(s: &mut Session, p: &Json) -> Result<Json> {
    let id = str_param(p, "id").ok_or_else(|| bad("script.delete", "missing `id`"))?;
    write_store(s)?.delete(id).map_err(|e| store_error("script.delete", e))?;
    Ok(json!({"deleted": id}))
}

fn runtime(s: &mut Session, _: &Json) -> Result<Json> {
    let info = match &s.script_host {
        Some(host) => host.runtime(),
        None => gridcraft_script::RuntimeInfo::missing("", NO_RUNTIME),
    };
    serde_json::to_value(info).map_err(|e| EngineError::Other(e.to_string()))
}

fn run(s: &mut Session, p: &Json) -> Result<Json> {
    let (id, name, code) = match str_param(p, "code") {
        Some(code) => (None, None, code.to_string()),
        None => {
            let id = str_param(p, "id").ok_or_else(|| bad("script.run", "missing `code` or `id`"))?;
            let record = read_store(s)?.load(id).map_err(|e| store_error("script.run", e))?;
            (Some(record.id), Some(record.name), record.code)
        }
    };
    // The real grammar is the runtime's job; this catches the damage that would make it fail
    // before the first statement, and it does so before the workbook can be touched.
    gridcraft_script::syntax::check(&code).map_err(|e| bad("script.run", e.to_string()))?;
    let timeout_ms = match p.get("timeoutMs") {
        None | Some(Json::Null) => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| bad("script.run", "`timeoutMs` must be a whole number of milliseconds"))?),
    };
    // A native runtime would act outside the automation roots that confine an MCP session or a
    // confined request to the window; such a session reports the same no-runtime outcome as a
    // missing Bun instead of running the script.
    if crate::file_access::confined() {
        return Err(EngineError::Other(NO_RUNTIME.into()));
    }
    let limits = Limits::default().with_timeout(timeout_ms);
    let host = s.script_host.clone().ok_or_else(|| EngineError::Other(NO_RUNTIME.into()))?;
    let label = match &name {
        Some(name) => format!("Run Script: {name}"),
        None => "Run Script".to_string(),
    };
    // A script that fails is rolled back; its writes must not stay in the journal either, or a
    // recording would save steps the workbook no longer holds. Entries trimmed off the front
    // during the run shift the boundary, so it is kept in absolute positions.
    let journal_start = s.journal_dropped.saturating_add(s.journal.len() as u64);
    let report = match s.grouped(&label, |s| {
        let mut exec = crate::script::SessionBridge { session: s };
        host.run(&code, &limits, &mut exec).map_err(|e| EngineError::Other(e.to_string()))
    }) {
        Ok(report) => report,
        Err(error) => {
            let keep = journal_start.saturating_sub(s.journal_dropped) as usize;
            s.truncate_journal(keep);
            return Err(error);
        }
    };
    let mut out = json!({
        "calls": report.calls,
        "output": crate::script::capped_output(report.output),
        "refusals": report.refusals,
    });
    if let Some(id) = id {
        out["id"] = Json::String(id);
    }
    if let Some(name) = name {
        out["name"] = Json::String(name);
    }
    Ok(out)
}

fn record(s: &mut Session, p: &Json) -> Result<Json> {
    if bool_param(p, "discard").unwrap_or(false) {
        // Abandoning a capture is explicit and never publishes it; only its owner may do it.
        if is_confined() && !s.script_recording_confined {
            return Err(bad("script.record", "this capture was started by another session; only its owner can discard it"));
        }
        s.script_recording = None;
        s.script_recording_confined = false;
        s.script_recording_end = None;
        s.script_recording_doc = None;
        s.script_recording_pending = None;
        s.script_recording_pending_dropped = 0;
        s.script_recording_dropped = 0;
        s.script_recording_lost = 0;
        return Ok(json!({"recording": false, "discarded": true}));
    }
    let on = bool_param(p, "on").unwrap_or_else(|| s.script_recording.is_none());
    if on {
        // The journal is shared by every participant: a confined caller recording it could
        // collect the local user's edits. Recording is a local-session feature.
        if is_confined() {
            return Err(bad("script.record", "recording is unavailable in a confined session"));
        }
        // Starting a capture is a write decision: it must have the recorder's write grant, not
        // merely mark the session so an authorized person can later publish it.
        let _ = write_store(s)?;
        if s.script_recording.is_none() {
            s.script_recording = Some(s.journal.len());
            s.script_recording_confined = is_confined();
            s.script_recording_end = None;
            s.script_recording_doc = None;
            s.script_recording_pending = None;
            s.script_recording_pending_dropped = 0;
            s.script_recording_doc = s.doc().ok().map(|d| d.uid);
            s.script_recording_dropped = s.journal_dropped;
            s.script_recording_lost = 0;
        }
        return Ok(json!({"recording": true}));
    }
    // Keep the marker until the recording is published: a transient store failure must leave a
    // capture the owner can Stop again, not lose the only supported way to finish it.
    let Some(start) = s.script_recording else {
        return Ok(json!({"recording": false}));
    };
    let start_doc = s.script_recording_doc;
    if is_confined() && !s.script_recording_confined {
        return Err(bad("script.record", "this capture was started by another session; only its owner can finish it"));
    }
    let end = s.script_recording_end.unwrap_or(s.journal.len()).min(s.journal.len());
    s.script_recording_end = Some(end);

    // A journal trimmed past the start loses the beginning of the recording, never the workbook.
    // A retry publishes the retained snapshot, which still holds the captured steps.
    let dropped = if s.script_recording_pending.is_some() { s.script_recording_pending_dropped } else { s.script_recording_lost };
    let start = start.min(s.journal.len());
    // A recorded `cell.set` replays what its own command stored, not the typed text: each step
    // carries the value its command read back when it ran (like `range.setValues`' capture), so
    // a later edit to the same cell cannot rewrite an earlier step. A formula replays as the
    // formula it is; a number replays as a number (the shim drops `parse`, so the saved script
    // must carry what the cell stored, not the text typed). A stale sheet index cannot replay
    // anyway, so it stays skipped by the recorder.
    let steps: Vec<JournalStep> = if let Some(pending) = s.script_recording_pending.clone() {
        pending
    } else {
        let cell_values: Vec<Option<Json>> = s.cell_inputs.get(start..end).map(|slice| slice.to_vec()).unwrap_or_default();
        s.journal[start..end]
            .iter()
            .enumerate()
            .filter(|(_, (id, _))| id != "script.record")
            .map(|(offset, (id, params))| {
                if start_doc.is_some() && s.journal_docs.get(start + offset).copied() != start_doc {
                    return JournalStep::new("other.document", json!({}));
                }
                let name = s.sheet_names.get(start + offset).cloned().flatten();
                let mut params = crate::script::resolve_recorded_sheet_named(params, name.as_deref());
                if id == "home.insertSheet"
                    && let Json::Object(map) = &mut params
                    && let Some(index) = s.insert_positions.get(start + offset).copied().flatten()
                {
                    // The index the command reported when it ran, before any later sheet move.
                    map.insert("position".into(), json!(index));
                }
                if id == "cell.set"
                    && let Json::Object(map) = &mut params
                    && let Some(stored) = cell_values.get(offset).cloned().flatten()
                {
                    // The saved script carries what the cell stored, like a range write's values:
                    // the shim drops `parse`, so the text typed would replay as the wrong value.
                    map.insert("input".into(), stored);
                    map.remove("parse");
                }
                if id == "range.setValues"
                    && let Json::Object(map) = &mut params
                {
                    // The values the command stored (typed input and the cell's format applied). The
                    // range narrows to the block the values cover either way, so a declared `A1:C3`
                    // with an uncaptured 2x2 write still records `A1:B2`.
                    let captured = s.write_values.get(start + offset).cloned().flatten();
                    let shape = captured.as_ref().or_else(|| map.get("values"));
                    let address = map.get("range").and_then(Json::as_str).and_then(|range| written_address(Some(range), shape?));
                    if let Some(address) = address {
                        map.insert("range".into(), Json::String(address));
                    }
                    match captured {
                        Some(values) => {
                            map.insert("values".into(), values);
                            // The values are the cells' stored values, not typed input: a replay stores
                            // them as they are (`'=1+1` is text, a number stays a number).
                            map.insert("parse".into(), Json::Bool(false));
                        }
                        // Above the capture bound the stored values are unknown: the recorder leaves
                        // the step out instead of replaying inputs that may have read differently.
                        None => {
                            map.insert("uncaptured".into(), Json::Bool(true));
                        }
                    }
                }
                JournalStep::new(id.clone(), params)
            })
            .collect()
    };
    let recording = gridcraft_script::recorder::record(&steps);
    let store = match write_store(s) {
        Ok(store) => store,
        Err(e) => {
            if s.script_recording_pending.is_none() {
                s.script_recording_pending_dropped = s.script_recording_lost;
            }
            s.script_recording_pending = Some(steps.clone());
            return Err(e);
        }
    };
    let base = str_param(p, "name").unwrap_or("Recorded Script");
    let mut base = base.to_string();
    let saved = loop {
        let name = store.free_name(&base).map_err(|e| {
            if s.script_recording_pending.is_none() {
                s.script_recording_pending_dropped = s.script_recording_lost;
            }
            s.script_recording_pending = Some(steps.clone());
            store_error("script.record", e)
        })?;
        match store.save_checked(&name, &recording.code, Some("")) {
            Ok(saved) => break saved,
            // Another process took the name between the lookup and the save: pick the next
            // free name instead of replacing that script.
            Err(StoreError::Invalid(message)) if message.contains("already exists") => {
                base = name;
                continue;
            }
            Err(e) => {
                if s.script_recording_pending.is_none() {
                    s.script_recording_pending_dropped = s.script_recording_lost;
                }
                s.script_recording_pending = Some(steps.clone());
                return Err(store_error("script.record", e));
            }
        }
    };
    s.script_recording = None;
    s.script_recording_confined = false;
    s.script_recording_end = None;
    s.script_recording_doc = None;
    s.script_recording_pending = None;
    s.script_recording_pending_dropped = 0;
    s.script_recording_dropped = 0;
    s.script_recording_lost = 0;
    let skipped: Vec<Json> = recording.skipped.iter().map(|s| json!({"id": s.id, "reason": s.reason})).collect();
    Ok(json!({
        "recording": false,
        "id": saved.id,
        "name": saved.name,
        "code": saved.code,
        "steps": recording.calls.len(),
        "skipped": skipped,
        "dropped": dropped,
        "revision": saved.revision,
        "modified": saved.modified,
    }))
}

/// The address `values` cover from the start of `range`, keeping the sheet prefix as written: a
/// declared `A1:C3` with two rows of two values is `A1:B2`, and one value stays its cell. `None`
/// when the range is not an address this can narrow (a multi-area range, a named range).
fn written_address(range: Option<&str>, values: &Json) -> Option<String> {
    let range = range?;
    let rows = values.as_array()?;
    let cols = rows.iter().map(|row| row.as_array().map_or(1, Vec::len)).max()?;
    if rows.is_empty() || cols == 0 {
        return None;
    }
    // Everything up to the last `!` is the sheet as the command wrote it (a quoted name may hold
    // one), so the prefix is kept verbatim.
    let (prefix, address) = match range.rsplit_once('!') {
        Some((sheet, address)) => (&range[..sheet.len() + 1], address),
        None => ("", range),
    };
    let start = gridcraft_core::RangeRef::parse(address)?.start;
    let end = start.offset(rows.len() as i64 - 1, cols as i64 - 1)?;
    let block = if start.row == end.row && start.col == end.col { start.a1() } else { format!("{}:{}", start.a1(), end.a1()) };
    Some(format!("{prefix}{block}"))
}

// ---------------------------------------------------------------------------
// Bridge support queries. They are commands like every other query, so the CLI, the control
// channel and MCP can inspect the same facts the Office Scripts object model reads.
// ---------------------------------------------------------------------------

/// The types a range needs to answer `getValues` and friends in one round trip.
fn range_info(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = super::target_sheet(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let range = match super::str_param(p, "range") {
        Some(_) => super::target_range(s, p)?,
        None => sh.used_range().unwrap_or_else(|| gridcraft_core::RangeRef::cell(d.selection.active)),
    };
    if range.count() > 1_000_000 {
        return Err(bad("script.rangeInfo", "range larger than 1,000,000 cells; read it in parts"));
    }
    let mut values = Vec::new();
    let mut texts = Vec::new();
    let mut formulas = Vec::new();
    let mut number_formats = Vec::new();
    for row in range.start.row..=range.end.row {
        let mut v = Vec::new();
        let mut t = Vec::new();
        let mut f = Vec::new();
        let mut n = Vec::new();
        for col in range.start.col..=range.end.col {
            let at = gridcraft_core::CellRef::new(row, col);
            v.push(super::super::cmd::inspect::value_json(&sh.value(at)));
            t.push(Json::String(crate::display::cell_text(&d.wb, sh, at)));
            f.push(sh.cell(at).and_then(|c| c.formula.as_ref()).map(|f| Json::String(format!("={}", f.text))).unwrap_or(Json::Null));
            let style = d.wb.styles.get(sh.style_id(at));
            n.push(Json::String(style.num_fmt.as_str().to_string()));
        }
        values.push(Json::Array(v));
        texts.push(Json::Array(t));
        formulas.push(Json::Array(f));
        number_formats.push(Json::Array(n));
    }
    Ok(json!({
        "sheet": sh.name,
        "address": range.a1(),
        "rowIndex": range.start.row,
        "columnIndex": range.start.col,
        "rowCount": range.height(),
        "columnCount": range.width(),
        "values": values,
        "texts": texts,
        "formulas": formulas,
        "numberFormats": number_formats,
        "style": style_json(&d.wb, sh, range.start),
    }))
}

/// The border lines of the cells each edge of a range writes, without the range's values, texts,
/// formulas and number formats that `script.rangeInfo` builds: `home.borders` takes up to
/// 2,000,000 cells (a whole column is an ordinary border update), while `script.rangeInfo` stops at
/// 1,000,000. The cell reported for an edge is the one `home.drawBorder` writes it on.
fn borders_info(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = super::target_sheet(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let range = super::target_range(s, p)?;
    let line = |at: gridcraft_core::CellRef, pick: fn(&gridcraft_model::Borders) -> &gridcraft_model::BorderLine| {
        let b = &d.wb.styles.get(sh.style_id(at)).borders;
        let l = pick(b);
        json!({"style": border_style_name(l.style), "color": l.color.hex(&d.wb.theme), "weight": border_weight(l.style)})
    };
    let bottom_row = gridcraft_core::CellRef::new(range.end.row, range.start.col);
    let last_column = gridcraft_core::CellRef::new(range.start.row, range.end.col);
    Ok(json!({
        "sheet": sh.name,
        "address": range.a1(),
        // `home.drawBorder` writes `top`/`left` on the range's first cell, `bottom` on its bottom
        // row and `right` on its last column; a diagonal goes on every cell, so the first cell
        // stands for it.
        "borders": {
            "top": line(range.start, |b| &b.top),
            "bottom": line(bottom_row, |b| &b.bottom),
            "left": line(range.start, |b| &b.left),
            "right": line(last_column, |b| &b.right),
            "diagonalDown": line(range.start, |b| &b.diag_down),
            "diagonalUp": line(range.start, |b| &b.diag_up),
        }
    }))
}

/// The style facts the Office Scripts `Format`, `Font`, `Fill` and `Borders` getters read. It is
/// the top-left cell's style, as ExcelScript's `RangeFormat` is.
fn style_json(wb: &gridcraft_model::Workbook, sh: &gridcraft_model::Sheet, at: gridcraft_core::CellRef) -> Json {
    let st = wb.styles.get(sh.style_id(at));
    let border = |line: &gridcraft_model::BorderLine| {
        json!({
            "style": border_style_name(line.style),
            "color": line.color.hex(&wb.theme),
            "weight": border_weight(line.style),
        })
    };
    let fill = if st.fill.pattern == gridcraft_model::PatternType::Solid { st.fill.fg.hex(&wb.theme) } else { None };
    json!({
        "font": {
            "name": st.font.name,
            "size": st.font.size,
            "bold": st.font.bold,
            "italic": st.font.italic,
            "underline": underline_name(st.font.underline),
            "strikethrough": st.font.strike,
            "color": st.font.color.hex(&wb.theme),
        },
        "fill": { "color": fill },
        "borders": {
            "top": border(&st.borders.top),
            "bottom": border(&st.borders.bottom),
            "left": border(&st.borders.left),
            "right": border(&st.borders.right),
            // The diagonal borders `BorderIndex.diagonalDown`/`diagonalUp` name.
            "diagonalDown": border(&st.borders.diag_down),
            "diagonalUp": border(&st.borders.diag_up),
        },
        "numberFormat": st.num_fmt.as_str(),
        "horizontalAlignment": format!("{:?}", st.align.h),
        "verticalAlignment": format!("{:?}", st.align.v),
    })
}

/// The ExcelScript `DataValidationType` value for a model kind. ExcelScript's `none` allows any
/// value, which is the model's [`ValidationKind::Any`](gridcraft_model::ValidationKind::Any).
fn validation_type_name(kind: gridcraft_model::ValidationKind) -> &'static str {
    use gridcraft_model::ValidationKind as K;
    match kind {
        K::Any => "None",
        K::Whole => "WholeNumber",
        K::Decimal => "Decimal",
        K::List => "List",
        K::Date => "Date",
        K::Time => "Time",
        K::TextLength => "TextLength",
        K::Custom => "Custom",
    }
}

/// The ExcelScript `DataValidationOperator` value for a model operator.
fn validation_operator_name(op: gridcraft_model::CfOperator) -> &'static str {
    use gridcraft_model::CfOperator as O;
    match op {
        O::Between => "Between",
        O::NotBetween => "NotBetween",
        O::Equal => "EqualTo",
        O::NotEqual => "NotEqualTo",
        O::Greater => "GreaterThan",
        O::Less => "LessThan",
        O::GreaterOrEqual => "GreaterThanOrEqualTo",
        O::LessOrEqual => "LessThanOrEqualTo",
    }
}

fn underline_name(u: gridcraft_model::Underline) -> &'static str {
    match u {
        gridcraft_model::Underline::None => "none",
        gridcraft_model::Underline::Single => "single",
        gridcraft_model::Underline::Double => "double",
        gridcraft_model::Underline::SingleAccounting => "singleAccountant",
        gridcraft_model::Underline::DoubleAccounting => "doubleAccountant",
    }
}

fn border_style_name(s: gridcraft_model::BorderStyle) -> &'static str {
    match s {
        // The PascalCase values `ExcelScriptNs` defines, so a comparison with the enum matches.
        gridcraft_model::BorderStyle::None => "None",
        gridcraft_model::BorderStyle::Dashed | gridcraft_model::BorderStyle::MediumDashed => "Dash",
        gridcraft_model::BorderStyle::Dotted => "Dot",
        gridcraft_model::BorderStyle::DashDot | gridcraft_model::BorderStyle::MediumDashDot => "DashDot",
        gridcraft_model::BorderStyle::DashDotDot | gridcraft_model::BorderStyle::MediumDashDotDot => "DashDotDot",
        gridcraft_model::BorderStyle::SlantDashDot => "SlantDashDot",
        gridcraft_model::BorderStyle::Double => "Double",
        _ => "Continuous",
    }
}

fn border_weight(s: gridcraft_model::BorderStyle) -> &'static str {
    match s {
        gridcraft_model::BorderStyle::Hair => "Hairline",
        gridcraft_model::BorderStyle::Medium
        | gridcraft_model::BorderStyle::MediumDashed
        | gridcraft_model::BorderStyle::MediumDashDot
        | gridcraft_model::BorderStyle::MediumDashDotDot => "Medium",
        gridcraft_model::BorderStyle::Thick => "Thick",
        _ => "Thin",
    }
}

fn workbook_info(s: &mut Session, _: &Json) -> Result<Json> {
    let d = s.doc()?;
    Ok(json!({
        "name": d.title,
        "app": "GridCraft",
        "version": env!("CARGO_PKG_VERSION"),
        "activeSheet": d.wb.active().map(|sh| sh.name.clone()),
        "dirty": !std::sync::Arc::ptr_eq(&d.wb, &d.saved),
    }))
}

fn sheets_info(s: &mut Session, _: &Json) -> Result<Json> {
    let d = s.doc()?;
    let sheets: Vec<Json> =
        d.wb.sheets
            .iter()
            .enumerate()
            .map(|(index, sh)| {
                json!({
                    "name": sh.name,
                    "index": index,
                    "usedRange": sh.used_range().map(|r| r.a1()),
                    "visible": sh.visibility == gridcraft_model::Visibility::Visible,
                    "standardHeight": sh.default_row_height,
                    "standardWidth": sh.default_col_width,
                    "tables": sh.tables.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
                    "charts": sh.charts.iter().map(|c| c.id).collect::<Vec<_>>(),
                })
            })
            .collect();
    Ok(json!({
        "workbook": d.title,
        "active": d.wb.active().map(|sh| sh.name.clone()),
        "sheets": sheets,
    }))
}

fn selection_info(s: &mut Session, _: &Json) -> Result<Json> {
    let d = s.doc()?;
    let sh = d.wb.active().ok_or(EngineError::NoDocument)?;
    let areas: Vec<Json> = d.selection.ranges.iter().map(|r| json!({"sheet": sh.name, "address": r.a1()})).collect();
    Ok(json!({
        "sheet": sh.name,
        "address": d.selection.current().a1(),
        "active": d.selection.active.a1(),
        "areas": areas,
    }))
}

fn tables_info(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = super::target_sheet(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let tables: Vec<Json> = sh
        .tables
        .iter()
        .map(|t| {
            let columns: Vec<Json> = t
                .columns
                .iter()
                .enumerate()
                .map(|(index, col)| {
                    let c = t.range.start.col.saturating_add(index as u32).min(t.range.end.col);
                    let header = t.header_row.then(|| {
                        // One cell: the column's own header, as the totals row and body ranges are.
                        let cell = gridcraft_core::CellRef::new(t.range.start.row, c);
                        gridcraft_core::RangeRef::new(cell, cell)
                    });
                    let body_start = t.range.start.row.saturating_add(u32::from(t.header_row));
                    let body_end = t.range.end.row.saturating_sub(u32::from(t.totals_row));
                    let body = (body_start <= body_end).then(|| {
                        gridcraft_core::RangeRef::new(gridcraft_core::CellRef::new(body_start, c), gridcraft_core::CellRef::new(body_end, c))
                    });
                    let totals = t.totals_row.then(|| {
                        gridcraft_core::RangeRef::new(
                            gridcraft_core::CellRef::new(t.range.end.row, c),
                            gridcraft_core::CellRef::new(t.range.end.row, c),
                        )
                    });
                    json!({
                        "name": col.name,
                        "index": index,
                        "range": gridcraft_core::RangeRef::new(
                            gridcraft_core::CellRef::new(t.range.start.row, c),
                            gridcraft_core::CellRef::new(t.range.end.row, c),
                        ).a1(),
                        "headerRowRange": header.map(|r| r.a1()),
                        "dataBodyRange": body.map(|r| r.a1()),
                        "totalsRowRange": totals.map(|r| r.a1()),
                    })
                })
                .collect();
            json!({
                "name": t.name,
                "range": t.range.a1(),
                "headerRow": t.header_row,
                "totalsRow": t.totals_row,
                "style": t.style,
                "columns": columns,
                "worksheet": sh.name,
            })
        })
        .collect();
    Ok(Json::Array(tables))
}

fn charts_info(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = super::target_sheet(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let rows = gridcraft_model::LineIndex::new(&sh.rows, sh.default_row_height, gridcraft_core::MAX_ROWS);
    let cols = gridcraft_model::LineIndex::new(&sh.cols, sh.default_col_width, gridcraft_core::MAX_COLS);
    let charts: Vec<Json> = sh
        .charts
        .iter()
        .enumerate()
        .map(|(index, c)| {
            // ExcelScript positions are from the sheet origin and sizes are typographic points;
            // the model keeps the anchor cell, offsets and pixels.
            let x = cols.start(c.anchor.cell.col) + f64::from(c.anchor.dx);
            let y = rows.start(c.anchor.cell.row) + f64::from(c.anchor.dy);
            json!({
                "id": c.id,
                "index": index,
                "name": c.title.clone().unwrap_or_else(|| format!("Chart{}", c.id)),
                "type": crate::script::chart_type_name(c.kind),
                "source": c.source,
                "left": x * 0.75,
                "top": y * 0.75,
                "width": f64::from(c.anchor.width) * 0.75,
                "height": f64::from(c.anchor.height) * 0.75,
                "anchor": c.anchor.cell.a1(),
                "worksheet": sh.name,
            })
        })
        .collect();
    Ok(Json::Array(charts))
}

fn validation_info(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = super::target_sheet(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let at = super::cell_param_on(s, p, "cell", sheet)?.unwrap_or(d.selection.active);
    let Some(dv) = sh.validations.iter().find(|v| v.ranges.iter().any(|r| r.contains(at))) else { return Ok(Json::Null) };
    Ok(json!({
        // ExcelScript's own enum values, so `getType() === DataValidationType.wholeNumber` holds
        // and a rule from `getRule()` can be passed back to `setRule()`.
        "type": validation_type_name(dv.kind),
        "operator": validation_operator_name(dv.op),
        "formula1": dv.f1,
        "formula2": dv.f2,
        // The criterion is anchored at the top-left of every area; report that area, not just
        // the first stored one, so a subrange guard compares against the right anchor.
        "range": dv
            .ranges
            .iter()
            .min_by_key(|r| (r.start.row, r.start.col))
            .map(|r| r.a1())
            .unwrap_or_default(),
        "allowBlank": dv.allow_blank,
        "inCellDropdown": dv.in_cell_dropdown,
        "errorStyle": format!("{:?}", dv.error_style),
        "errorTitle": dv.error_title,
        "errorMessage": dv.error_message,
        "inputTitle": dv.input_title,
        "inputMessage": dv.input_message,
        "showError": dv.show_error,
        "showInput": dv.show_input,
    }))
}

fn is_confined() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::file_access::confined()
    }
    #[cfg(target_arch = "wasm32")]
    {
        false
    }
}

fn folder(s: &mut Session, p: &Json) -> Result<Json> {
    let Some(path) = super::str_param(p, "path") else {
        return Ok(json!({
            "folder": s.scripts_dir,
            "default": s.scripts_dir_default,
            "custom": s.scripts_dir != s.scripts_dir_default,
        }));
    };
    if path.trim().is_empty() {
        // Reset to the app's own folder, checked like an explicit choice: a confined caller may
        // not move the library outside its roots through the reset branch.
        if let Some(default) = s.scripts_dir_default.clone() {
            #[cfg(not(target_arch = "wasm32"))]
            if crate::file_access::confined() {
                crate::file_access::create_dir_all(&default).map_err(|e| bad("script.folder", format!("the folder cannot be made: {e}")))?;
                crate::file_access::write_probe(std::path::Path::new(&default))
                    .map_err(|e| bad("script.folder", format!("the folder is not writable: {e}")))?;
            }
        }
        if !is_confined() {
            s.prefs.scripts_dir = None;
        }
        s.scripts_dir = s.scripts_dir_default.clone();
        return Ok(json!({"folder": s.scripts_dir, "default": s.scripts_dir_default, "custom": s.scripts_dir != s.scripts_dir_default}));
    }
    let path = std::path::Path::new(path);
    if !path.is_absolute() {
        return Err(bad("script.folder", "give an absolute folder path, e.g. a synced OneDrive folder"));
    }
    // A confined session may only point the scripts folder inside its automation roots; the
    // folder and the probe are made through the retained root, not reopened by name.
    let text = path.display().to_string();
    crate::file_access::create_dir_all(&text).map_err(|e| bad("script.folder", format!("the folder cannot be made: {e}")))?;
    // Writability: a folder a script cannot be saved in is not a scripts folder. The probe is
    // removed before returning, and a script's own save is the real write.
    crate::file_access::write_probe(path).map_err(|e| bad("script.folder", format!("the folder is not writable: {e}")))?;
    s.scripts_dir = Some(text.clone());
    // A confined caller has authority inside its grant, not authority to persist a change to the
    // local user's library preference.
    if !is_confined() {
        s.prefs.scripts_dir = Some(text.clone());
    }
    Ok(json!({"folder": text, "default": s.scripts_dir_default, "custom": s.scripts_dir != s.scripts_dir_default}))
}

fn osts_info(s: &mut Session, p: &Json) -> Result<Json> {
    let meta = match super::str_param(p, "id") {
        Some(id) => {
            let record = read_store(s)?.load(id).map_err(|e| store_error("script.osts", e))?;
            record.osts.unwrap_or_default()
        }
        None => gridcraft_script::OstsMeta::default(),
    };
    let file = meta.file("");
    let (api, honoured) = file.api();
    let mut unknown: Vec<String> = meta.extra.keys().cloned().collect();
    unknown.sort();
    Ok(json!({
        "formatVersion": gridcraft_script::osts::FORMAT_VERSION,
        "apiInfo": api,
        "honoured": honoured,
        "bodyCrLf": true,
        "unknownFields": unknown,
    }))
}

fn import(s: &mut Session, p: &Json) -> Result<Json> {
    let path = super::str_param(p, "path").ok_or_else(|| bad("script.import", "missing `path`"))?;
    // A confined session may only import a file inside its read root.
    crate::file_access::check_read(path).map_err(|e| bad("script.import", e))?;
    let path_text = path;
    let path = std::path::Path::new(path);
    // Open the file itself (nonblocking and no-follow on Unix, regular files only) and read through
    // that handle, bounded: a FIFO cannot block the import and a file that grows cannot be read
    // whole. A confined session opens through the retained read root, so the checked path is not
    // reopened by name; `MAX_OSTS_BYTES` is the same limit the parser enforces.
    let mut bytes = Vec::new();
    let limit = gridcraft_script::osts::MAX_OSTS_BYTES as u64 + 1;
    let opened: std::result::Result<std::fs::File, String> = {
        #[cfg(not(target_arch = "wasm32"))]
        if crate::file_access::confined() {
            crate::file_access::open_read(path_text)
        } else {
            gridcraft_script::store::open_regular(path).map_err(|e| e.to_string())
        }
        #[cfg(target_arch = "wasm32")]
        {
            gridcraft_script::store::open_regular(path).map_err(|e| e.to_string())
        }
    };
    opened
        .and_then(|file| std::io::Read::read_to_end(&mut std::io::Read::take(file, limit), &mut bytes).map_err(|e| e.to_string()))
        .map_err(|e| bad("script.import", e))?;
    if bytes.len() > gridcraft_script::osts::MAX_OSTS_BYTES {
        return Err(bad("script.import", format!("the file is larger than {} bytes", gridcraft_script::osts::MAX_OSTS_BYTES)));
    }
    let text = String::from_utf8(bytes).map_err(|_| bad("script.import", "the file is not UTF-8 text".to_string()))?;
    let file = gridcraft_script::OstsFile::parse(&text).map_err(|e| bad("script.import", e.to_string()))?;
    let stem = path.file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or("Script");
    let name = super::str_param(p, "name")
        .map(str::to_string)
        .unwrap_or_else(|| if file.description.trim().is_empty() { stem.to_string() } else { file.description.clone() });
    let name = gridcraft_script::osts::check_description(&name).map_err(|e| bad("script.import", e.to_string()))?;
    let store = write_store(s)?;
    let meta = gridcraft_script::OstsMeta::from_file(&file);
    let mut base = name;
    let record = loop {
        let name = store.free_name(&base).map_err(|e| store_error("script.import", e))?;
        match store.save_imported_checked(&name, &file.code(), meta.clone(), Some("")) {
            Ok(record) => break record,
            Err(StoreError::Invalid(message)) if message.contains("already exists") => {
                base = name;
                continue;
            }
            Err(e) => return Err(store_error("script.import", e)),
        }
    };
    serde_json::to_value(record).map_err(|e| EngineError::Other(e.to_string()))
}

/// The `modified` precondition: absent means no check, a present value must be a whole number.
fn revision_param(p: &Json, cmd: &str) -> Result<Option<u64>> {
    match p.get("modified") {
        None | Some(Json::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or_else(|| bad(cmd, "`modified` must be a whole number")),
    }
}

fn export(s: &mut Session, p: &Json) -> Result<Json> {
    let id = super::str_param(p, "id").ok_or_else(|| bad("script.export", "missing `id`"))?;
    let path = super::str_param(p, "path").ok_or_else(|| bad("script.export", "missing `path`"))?;
    let record = read_store(s)?.load(id).map_err(|e| store_error("script.export", e))?;
    if let Some(modified) = revision_param(p, "script.export")?
        && record.revision_token() != modified
    {
        return Err(bad("script.export", "the script changed after it was saved; reload it before exporting"));
    }
    let file = match &record.osts {
        Some(meta) => meta.file(&record.code),
        None => gridcraft_script::OstsFile::for_script(&record.name, &record.code),
    };
    let text = file.without_record().to_json();
    if text.len() > gridcraft_script::osts::MAX_OSTS_BYTES {
        return Err(bad("script.export", "the exported script would be too large"));
    }
    // The parent is made and the file written through the retained write root: validation,
    // temporary-file creation and rename all happen relative to the pinned directory, so a
    // folder swapped for an escaping symlink after the check is never followed.
    if let Some(parent) = std::path::Path::new(path).parent().filter(|p| !p.as_os_str().is_empty()) {
        crate::file_access::create_dir_all(&parent.display().to_string()).map_err(|e| bad("script.export", e))?;
    }
    crate::io::write_file(path, text.as_bytes()).map_err(|e| bad("script.export", e.to_string()))?;
    Ok(json!({"path": path, "bytes": text.len()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use gridcraft_core::{CellRef, Value};
    use gridcraft_script::bridge::FailureKind;
    use gridcraft_script::host::FakeHost;
    use gridcraft_script::recorder::{self, JournalStep};
    use gridcraft_script::{BridgeCall, RuntimeInfo, ScriptError, ScriptHost};

    fn session(tag: &str) -> Session {
        let mut s = Session::new();
        let dir = std::env::temp_dir().join(format!("gridcraft-engine-script-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        s.scripts_dir = Some(dir.display().to_string());
        s.execute("file.new", json!({})).unwrap();
        s
    }

    fn calls(s: &mut Session, calls: Vec<BridgeCall>) {
        s.script_host = Some(Arc::new(FakeHost::new(calls)) as Arc<dyn ScriptHost>);
    }

    fn value(s: &Session, sheet: usize, a1: &str) -> Value {
        let at = CellRef::parse(a1).unwrap();
        s.doc().unwrap().wb.sheet(sheet).map(|sh| sh.value(at)).unwrap_or_default()
    }

    fn set_call(range: &str, value: Json) -> BridgeCall {
        BridgeCall::new("Range.setValue", json!({"range": range, "value": value}))
    }

    const SCRIPT: &str = "function main(workbook: ExcelScript.Workbook) { workbook.getActiveWorksheet().getRange(\"A1\").setValue(42); }";

    #[test]
    fn a_border_setter_accepts_the_excel_border_index_spelling() {
        // `getRangeBorder(ExcelScript.BorderIndex.edgeTop).setColor(…)` sends "EdgeTop": the
        // setter path must lowercase it like the getter does, or the call is refused.
        let mut s = session("border-index");
        let mut bridge = crate::script::SessionBridge { session: &mut s };
        let call = BridgeCall::new("RangeBorder.setColor", json!({"range": "A1:B2", "side": "EdgeTop", "color": "#ff0000"}));
        gridcraft_script::BridgeExecutor::execute(&mut bridge, &call).unwrap();
        let lower = BridgeCall::new("RangeBorder.setColor", json!({"range": "A1:B2", "side": "edgebottom", "color": "#00ff00"}));
        gridcraft_script::BridgeExecutor::execute(&mut bridge, &lower).unwrap();
    }

    fn border(s: &Session, a1: &str, side: &str) -> gridcraft_model::BorderStyle {
        let doc = s.doc().unwrap();
        let sh = doc.wb.sheet(0).unwrap();
        let st = doc.wb.styles.get(sh.style_id(CellRef::parse(a1).unwrap()));
        let line = match side {
            "top" => &st.borders.top,
            "bottom" => &st.borders.bottom,
            "left" => &st.borders.left,
            _ => &st.borders.right,
        };
        line.style
    }

    fn border_call(s: &mut Session, method: &str, params: Json) {
        let mut bridge = crate::script::SessionBridge { session: s };
        gridcraft_script::BridgeExecutor::execute(&mut bridge, &BridgeCall::new(method, params)).unwrap();
    }

    #[test]
    fn border_style_and_weight_keep_the_half_the_call_does_not_name() {
        // The engine takes one style name for both halves: setStyle(Dash) then setWeight(Medium)
        // is a medium dashed edge, not a plain medium line — and the other order agrees.
        let mut s = session("border-pair");
        border_call(&mut s, "RangeBorder.setStyle", json!({"range": "A1", "side": "EdgeTop", "style": "Dash"}));
        assert_eq!(border(&s, "A1", "top"), gridcraft_model::BorderStyle::Dashed);
        border_call(&mut s, "RangeBorder.setWeight", json!({"range": "A1", "side": "EdgeTop", "weight": "Medium"}));
        assert_eq!(border(&s, "A1", "top"), gridcraft_model::BorderStyle::MediumDashed, "the line style survived the weight");
        border_call(&mut s, "RangeBorder.setWeight", json!({"range": "A1", "side": "EdgeLeft", "weight": "Medium"}));
        assert_eq!(border(&s, "A1", "left"), gridcraft_model::BorderStyle::Medium);
        border_call(&mut s, "RangeBorder.setStyle", json!({"range": "A1", "side": "EdgeLeft", "style": "Dash"}));
        assert_eq!(border(&s, "A1", "left"), gridcraft_model::BorderStyle::MediumDashed, "the weight survived the line style");
        // A weight on an edge with no line yet starts the plain line at that weight, as Excel does.
        border_call(&mut s, "RangeBorder.setWeight", json!({"range": "B1", "side": "EdgeTop", "weight": "Thick"}));
        assert_eq!(border(&s, "B1", "top"), gridcraft_model::BorderStyle::Thick);
    }

    #[test]
    fn a_border_update_reads_the_cells_it_writes() {
        // `home.drawBorder` puts a bottom edge on the range's bottom row, so a weight set on
        // A1:A5 must keep A5's line style (dashed → mediumDashed), not A1's (none).
        let mut s = session("border-edge-cells");
        s.execute("home.drawBorder", json!({"range": "A5", "preset": "bottom", "style": "dashed"})).unwrap();
        border_call(&mut s, "RangeBorder.setWeight", json!({"range": "A1:A5", "side": "EdgeBottom", "weight": "Medium"}));
        assert_eq!(border(&s, "A5", "bottom"), gridcraft_model::BorderStyle::MediumDashed, "A5's line style composed with the weight");
        assert_eq!(border(&s, "A1", "bottom"), gridcraft_model::BorderStyle::None, "A1 is not an edge cell of a bottom border");
        // A whole column is 1,048,576 cells: the border path must read the edge cells, not every
        // value of the range (`script.rangeInfo` stops at 1,000,000 cells).
        border_call(&mut s, "RangeBorder.setStyle", json!({"range": "A:A", "side": "EdgeTop", "style": "Continuous"}));
        assert_eq!(border(&s, "A1", "top"), gridcraft_model::BorderStyle::Thin);
        let getter = BridgeCall::new("RangeBorder.getStyle", json!({"range": "A:A", "side": "EdgeTop"}));
        let mut bridge = crate::script::SessionBridge { session: &mut s };
        assert_eq!(gridcraft_script::BridgeExecutor::execute(&mut bridge, &getter).unwrap(), json!("Continuous"));
    }

    #[test]
    fn a_none_style_removes_a_hairline_border() {
        // `setStyle(None)` on an edge whose weight reports Hairline must clear the line, not keep
        // a hairline: the weight only says what the line would be.
        let mut s = session("border-hairline-none");
        border_call(&mut s, "RangeBorder.setWeight", json!({"range": "A1", "side": "EdgeTop", "weight": "Hairline"}));
        assert_eq!(border(&s, "A1", "top"), gridcraft_model::BorderStyle::Hair);
        border_call(&mut s, "RangeBorder.setStyle", json!({"range": "A1", "side": "EdgeTop", "style": "None"}));
        assert_eq!(border(&s, "A1", "top"), gridcraft_model::BorderStyle::None, "None removes the hairline");
    }

    #[test]
    fn data_validation_getters_report_the_excelscript_enum_values() {
        // `getType() === ExcelScript.DataValidationType.wholeNumber` must hold, and `getRule` must
        // be feedable back to `setRule` without the engine rejecting its names.
        let mut s = session("validation-names");
        s.execute("data.validation", json!({"range": "A1", "type": "whole", "operator": "equal", "formula1": "5", "ignoreBlank": false})).unwrap();
        let get = |s: &mut Session, method: &str| {
            let mut bridge = crate::script::SessionBridge { session: s };
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &BridgeCall::new(method, json!({"cell": "A1"}))).unwrap()
        };
        assert_eq!(get(&mut s, "DataValidation.getType"), json!("WholeNumber"));
        let rule = get(&mut s, "DataValidation.getRule");
        assert_eq!(rule["wholeNumber"]["operator"], json!("EqualTo"), "the operator is the ExcelScript enum value");
        assert_eq!(rule["wholeNumber"]["formula1"], json!("5"));
        let mut bridge = crate::script::SessionBridge { session: &mut s };
        let set = BridgeCall::new("DataValidation.setRule", json!({"cell": "A1", "rule": rule}));
        gridcraft_script::BridgeExecutor::execute(&mut bridge, &set).unwrap();
        let dv = s.doc().unwrap().wb.sheet(0).and_then(|sh| sh.validations.first().cloned()).expect("the rule survives a get/set round trip");
        assert_eq!(dv.kind, gridcraft_model::ValidationKind::Whole);
        assert_eq!(dv.op, gridcraft_model::CfOperator::Equal);
        assert_eq!(dv.f1, "5");
    }

    #[test]
    fn a_blank_range_returns_a_validation_object_that_clears_its_whole_range() {
        let mut s = session("validation-object");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let get = BridgeCall::new("Range.getDataValidation", json!({"range": "A1:A3"}));
            let info = gridcraft_script::BridgeExecutor::execute(&mut bridge, &get).unwrap();
            assert_eq!(info, json!({"sheet": "Sheet1", "cell": "A1", "range": "A1:A3"}), "the object exists before any rule");
            let set = BridgeCall::new(
                "DataValidation.setRule",
                json!({"cell": "A1", "range": "A1:A3", "rule": {"type": "WholeNumber", "operator": "EqualTo", "formula1": 1}}),
            );
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &set).unwrap();
        }
        let validation = s.doc().unwrap().wb.sheet(0).and_then(|sh| sh.validations.first().cloned()).expect("the rule was created");
        assert!(validation.ranges.iter().any(|r| r.a1() == "A1:A3"), "{:?}", validation.ranges);
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let part = BridgeCall::new(
                "DataValidation.setPrompt",
                json!({"cell": "A2", "range": "A2:A3", "prompt": {"message": "x", "title": "x", "showPrompt": true}}),
            );
            let error = gridcraft_script::BridgeExecutor::execute(&mut bridge, &part).unwrap_err();
            assert_eq!(error.code, gridcraft_script::ErrorCode::InvalidArgument);
            assert!(error.message.contains("whole rule"), "{}", error.message);
            let whole = BridgeCall::new(
                "DataValidation.setPrompt",
                json!({"cell": "A1", "range": "A1:A3", "prompt": {"message": "x", "title": "x", "showPrompt": true}}),
            );
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &whole).unwrap();
        }
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let clear = BridgeCall::new("DataValidation.clear", json!({"cell": "A1", "range": "A1:A3"}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &clear).unwrap();
        }
        assert!(s.doc().unwrap().wb.sheet(0).is_none_or(|sh| sh.validations.is_empty()), "clear removed the whole rule");
    }

    #[test]
    fn table_delete_clears_the_tables_cells() {
        let mut s = session("table-delete");
        for (cell, input) in [("A1", "Name"), ("B1", "Qty"), ("A2", "x"), ("B2", "1")] {
            s.execute("cell.set", json!({"cell": cell, "input": input})).unwrap();
        }
        s.execute("insert.table", json!({"range": "A1:B2", "header": true})).unwrap();
        let name = s.execute("script.tables", json!({"sheet": 0})).unwrap()[0]["name"].as_str().unwrap().to_string();
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let delete = BridgeCall::new("Table.delete", json!({"table": name}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &delete).unwrap();
        }
        for cell in ["A1", "B1", "A2", "B2"] {
            assert_eq!(value(&s, 0, cell), Value::Empty, "{cell}");
        }
        assert!(s.execute("script.tables", json!({"sheet": 0})).unwrap().as_array().is_some_and(Vec::is_empty));
    }

    #[test]
    fn set_rule_reads_the_public_typed_sections() {
        let mut s = session("validation-public");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let set = BridgeCall::new(
                "DataValidation.setRule",
                json!({"cell": "A1", "range": "A1:A3", "rule": {"wholeNumber": {"operator": "Between", "formula1": 1, "formula2": 10}}}),
            );
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &set).unwrap();
            assert!(s.ui_requests.is_empty(), "the public typed shape writes a rule, not a dialog");
        }
        let validation = s.doc().unwrap().wb.sheet(0).and_then(|sh| sh.validations.first().cloned()).expect("the rule was written");
        assert_eq!(validation.kind, gridcraft_model::ValidationKind::Whole);
        assert_eq!(validation.op, gridcraft_model::CfOperator::Between);
        assert_eq!(validation.f1, "1");
        assert!(validation.ranges.iter().any(|r| r.a1() == "A1:A3"));
        let mut bridge = crate::script::SessionBridge { session: &mut s };
        let bad = BridgeCall::new("DataValidation.setRule", json!({"cell": "A1", "rule": {"formula1": 1}}));
        let error = gridcraft_script::BridgeExecutor::execute(&mut bridge, &bad).unwrap_err();
        assert_eq!(error.code, gridcraft_script::ErrorCode::InvalidArgument);
        assert!(error.message.contains("validation type"), "{}", error.message);
    }

    #[test]
    fn set_rule_reads_the_public_nested_rule_shape() {
        // The documented `DataValidationRule` nests its criteria and carries the alert and the
        // prompt as objects; `setRule` must apply every part instead of queueing a dialog (a rule
        // with no `type` at the top level opens the data-validation dialog and changes nothing).
        let mut s = session("validation-nested");
        s.execute("data.validation", json!({"range": "A1", "type": "whole", "formula1": "1", "formula2": "100", "ignoreBlank": false})).unwrap();
        let rule = json!({
            "criteria": {"type": "WholeNumber", "operator": "Between", "formula1": 1, "formula2": 100},
            "errorAlert": {"message": "1 to 100", "title": "Whole", "style": "Warning", "showAlert": true},
            "prompt": {"message": "Type a number", "title": "Hint", "showPrompt": true},
            "ignoreBlanks": true
        });
        let mut bridge = crate::script::SessionBridge { session: &mut s };
        let set = BridgeCall::new("DataValidation.setRule", json!({"cell": "A1", "rule": rule}));
        gridcraft_script::BridgeExecutor::execute(&mut bridge, &set).unwrap();
        assert!(s.ui_requests.is_empty(), "setRule must not open the data-validation dialog");
        let dv = s.doc().unwrap().wb.sheet(0).and_then(|sh| sh.validations.first().cloned()).expect("the rule was written");
        assert_eq!(dv.kind, gridcraft_model::ValidationKind::Whole);
        assert_eq!(dv.op, gridcraft_model::CfOperator::Between);
        assert_eq!(dv.f1, "1", "a numeric formula1 reaches the rule as text");
        assert_eq!(dv.f2.as_deref(), Some("100"));
        assert!(dv.allow_blank, "`ignoreBlanks` maps to the engine's `ignoreBlank`");
        assert_eq!(dv.error_style, gridcraft_model::ErrorStyle::Warning);
        assert_eq!(dv.error_message, "1 to 100");
        assert_eq!(dv.error_title, "Whole");
        assert!(dv.show_error);
        assert_eq!(dv.input_message, "Type a number");
        assert_eq!(dv.input_title, "Hint");
        assert!(dv.show_input);
    }

    #[test]
    fn an_unknown_visibility_is_refused_instead_of_hiding_the_sheet() {
        let mut s = session("visibility-typo");
        s.execute("home.insertSheet", json!({"name": "Data"})).unwrap();
        let visibility = |s: &Session| {
            let doc = s.doc().unwrap();
            let index = doc.wb.sheet_index("Data").expect("the sheet is there");
            doc.wb.sheets.get(index).expect("the sheet is there").visibility
        };
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let visible = BridgeCall::new("Worksheet.setVisibility", json!({"sheet": "Data", "visibility": "Visible"}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &visible).unwrap();
        }
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let typo = BridgeCall::new("Worksheet.setVisibility", json!({"sheet": "Data", "visibility": "Visble"}));
            let error = gridcraft_script::BridgeExecutor::execute(&mut bridge, &typo).unwrap_err();
            assert_eq!(error.code, gridcraft_script::ErrorCode::InvalidArgument, "{}", error.message);
        }
        assert_eq!(visibility(&s), gridcraft_model::Visibility::Visible, "a name the enum does not have must not hide the sheet");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let hidden = BridgeCall::new("Worksheet.setVisibility", json!({"sheet": "Data", "visibility": "Hidden"}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &hidden).unwrap();
        }
        assert_eq!(visibility(&s), gridcraft_model::Visibility::Hidden, "`Hidden` still hides");
    }

    #[test]
    fn the_accounting_underlines_land_on_the_accounting_models() {
        // ExcelScript spells them `singleAccountant`/`doubleAccountant` (excelscript-api.txt);
        // the setter must reach the model's accounting underline on both spellings, so a get→set
        // round trip does not quietly downgrade to a plain single or double underline.
        let mut s = session("underline-accounting");
        for (name, want) in [
            ("DoubleAccountant", gridcraft_model::Underline::DoubleAccounting),
            ("SingleAccountant", gridcraft_model::Underline::SingleAccounting),
            ("DoubleAccounting", gridcraft_model::Underline::DoubleAccounting),
            ("double", gridcraft_model::Underline::Double),
            ("none", gridcraft_model::Underline::None),
        ] {
            {
                let mut bridge = crate::script::SessionBridge { session: &mut s };
                let call = BridgeCall::new("RangeFont.setUnderline", json!({"range": "A1", "underline": name}));
                gridcraft_script::BridgeExecutor::execute(&mut bridge, &call).unwrap();
            }
            let doc = s.doc().unwrap();
            let sh = doc.wb.sheet(0).unwrap();
            let got = doc.wb.styles.get(sh.style_id(CellRef::parse("A1").unwrap())).font.underline;
            assert_eq!(got, want, "{name}");
        }
    }

    #[test]
    fn an_export_path_with_no_file_name_is_an_error_not_a_panic() {
        // A path with no file name (`/`, `..`) is refused by the save-parent split: a CLI or MCP
        // caller naming one gets an error back instead of taking the host down.
        let mut s = session("export-no-file");
        let record = s.execute("script.save", json!({"name": "One", "code": SCRIPT})).unwrap();
        for path in ["/", ".."] {
            let error = s.execute("script.export", json!({"id": record["id"], "path": path})).unwrap_err().to_string();
            assert!(error.contains("not a file path"), "{error}");
        }
    }

    #[test]
    fn a_script_call_lands_as_a_number_and_one_undo_step() {
        let mut s = session("number");
        calls(&mut s, vec![set_call("A1", json!(42))]);
        let before = s.doc().unwrap().undo.len();
        let result = s.execute("script.run", json!({"code": SCRIPT})).unwrap();
        assert_eq!(result["calls"], 1);
        assert_eq!(value(&s, 0, "A1"), Value::Number(42.0));
        assert_eq!(s.doc().unwrap().undo.len(), before + 1, "the whole run is one step");
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(value(&s, 0, "A1"), Value::Empty);
    }

    #[test]
    fn a_failing_script_changes_nothing() {
        let mut s = session("failing");
        let host = FakeHost::failing_after(1, vec![set_call("A1", json!(1)), set_call("A2", json!(2))], ScriptError::runtime("boom"));
        s.script_host = Some(Arc::new(host) as Arc<dyn ScriptHost>);
        // The writes the rolled-back run made must not reach a recording either: the workbook no
        // longer holds them, so a later replay would write values that never stuck.
        s.execute("script.record", json!({"on": true})).unwrap();
        let error = s.execute("script.run", json!({"code": SCRIPT})).unwrap_err().to_string();
        assert!(error.contains("boom"), "{error}");
        assert_eq!(value(&s, 0, "A1"), Value::Empty);
        assert_eq!(value(&s, 0, "A2"), Value::Empty);
        assert_eq!(s.doc().unwrap().undo.len(), 0);
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        assert_eq!(stopped["steps"], 0, "the failed run's steps are gone from the journal");
        assert!(!stopped["code"].as_str().unwrap_or_default().contains("setValue"));
    }

    #[test]
    fn a_timeout_rolls_the_run_back() {
        let mut s = session("timeout");
        let host = FakeHost::failing_after(1, vec![set_call("A1", json!(1)), set_call("A2", json!(2))], ScriptError::timeout(50));
        s.script_host = Some(Arc::new(host) as Arc<dyn ScriptHost>);
        let error = s.execute("script.run", json!({"code": SCRIPT, "timeoutMs": 50})).unwrap_err().to_string();
        assert!(error.contains("did not finish"), "{error}");
        assert_eq!(value(&s, 0, "A1"), Value::Empty);
        assert_eq!(value(&s, 0, "A2"), Value::Empty);
    }

    #[test]
    fn a_syntax_error_touches_nothing() {
        let mut s = session("syntax");
        calls(&mut s, vec![set_call("A1", json!(1))]);
        let error = s.execute("script.run", json!({"code": "function main() { "})).unwrap_err().to_string();
        assert!(error.contains("never closed"), "{error}");
        assert_eq!(value(&s, 0, "A1"), Value::Empty);
    }

    #[test]
    fn without_a_runtime_the_commands_say_what_to_do() {
        let mut s = session("none");
        let error = s.execute("script.run", json!({"code": SCRIPT})).unwrap_err().to_string();
        assert!(error.contains("Bun"), "{error}");
        let info = s.execute("script.runtime", json!({})).unwrap();
        assert_eq!(info["found"], false);
        assert!(info["message"].as_str().unwrap_or_default().contains("Bun"));
    }

    #[test]
    fn the_runtime_query_reports_a_found_runtime() {
        let mut s = session("found");
        s.script_host = Some(
            Arc::new(FakeHost::with_runtime(RuntimeInfo::found("C:/bun/bun.exe", "C:/bun/bun.exe", Some("1.2.3".into())))) as Arc<dyn ScriptHost>
        );
        let info = s.execute("script.runtime", json!({})).unwrap();
        assert_eq!(info["found"], true);
        assert_eq!(info["version"], "1.2.3");
    }

    #[test]
    fn scripts_are_saved_listed_run_and_deleted() {
        let mut s = session("store");
        let saved = s.execute("script.save", json!({"name": "Setter", "code": SCRIPT})).unwrap();
        assert_eq!(saved["id"], "setter");
        let revision = saved["modified"].as_u64().unwrap();
        let error = s
            .execute("script.save", json!({"name": "Setter", "code": SCRIPT, "id": "setter", "modified": revision + 1_000_000}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("changed in another window"), "{error}");
        let current = s.execute("script.save", json!({"name": "Setter", "code": SCRIPT, "id": "setter", "modified": revision})).unwrap();
        let revision = current["modified"].as_u64().unwrap();
        let exported = std::env::temp_dir().join(format!("gridcraft-revision-{}.osts", std::process::id()));
        let error = s
            .execute("script.export", json!({"id": "setter", "path": exported.display().to_string(), "modified": revision + 1_000_000}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("changed after it was saved"), "{error}");
        s.execute("script.export", json!({"id": "setter", "path": exported.display().to_string(), "modified": revision})).unwrap();
        let _ = std::fs::remove_file(&exported);
        let list = s.execute("script.list", json!({})).unwrap();
        assert_eq!(list.as_array().map(Vec::len), Some(1));
        calls(&mut s, vec![set_call("A1", json!(42))]);
        let ran = s.execute("script.run", json!({"id": "setter"})).unwrap();
        assert_eq!(ran["name"], "Setter");
        assert_eq!(value(&s, 0, "A1"), Value::Number(42.0));
        s.execute("script.delete", json!({"id": "setter"})).unwrap();
        assert_eq!(s.execute("script.list", json!({})).unwrap().as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn a_script_id_cannot_escape_the_scripts_folder() {
        let mut s = session("traversal");
        for id in ["../x", "..", "a/b"] {
            assert!(s.execute("script.delete", json!({"id": id})).is_err(), "{id}");
            assert!(s.execute("script.run", json!({"id": id})).is_err(), "{id}");
        }
    }

    #[test]
    fn the_recorder_writes_a_script_that_replays_through_the_bridge() {
        let mut s = session("record");
        let start = s.journal.len();
        s.execute("script.record", json!({"on": true})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": 1})).unwrap();
        s.execute("range.setValues", json!({"range": "A2:B2", "values": [[2, "x"]]})).unwrap();
        s.execute("home.bold", json!({"range": "A1", "on": true})).unwrap();
        s.execute("home.italic", json!({"range": "A1"})).unwrap();
        s.execute("home.insertSheet", json!({"name": "Data"})).unwrap();
        // A second `cell.set` on its own cell, so each write replays the value its own cell
        // stored (a later edit to the same cell must not rewrite an earlier step).
        s.execute("cell.set", json!({"sheet": 1, "cell": "B1", "input": 5})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default().to_string();
        assert!(code.contains("getRange(\"A1\").setValue(1);"), "{code}");
        assert!(code.contains("getRange(\"A2:B2\").setValues([[2, \"x\"]]);"), "{code}");
        assert!(code.contains("getRange(\"A1\").getFormat().getFont().setBold(true);"), "{code}");
        assert!(code.contains("// Skipped: home.italic (not supported by the Office Scripts bridge)."), "{code}");
        assert_eq!(stopped["steps"], 5);
        assert_eq!(stopped["skipped"][0]["id"], "home.italic");
        // Mirror the substitution `record()` applies, so the replay runs the same calls: each
        // `cell.set` carries what its own command stored.
        let stored_values: Vec<Option<Json>> = s.cell_inputs.get(start..).map(|slice| slice.to_vec()).unwrap_or_default();
        let steps: Vec<JournalStep> = s.journal[start..]
            .iter()
            .enumerate()
            .filter(|(_, (id, _))| id != "script.record")
            .map(|(offset, (id, params))| {
                let name = s.sheet_names.get(start + offset).cloned().flatten();
                let mut params = crate::script::resolve_recorded_sheet_named(params, name.as_deref());
                if id == "home.insertSheet"
                    && let Json::Object(map) = &mut params
                    && let Some(name) = map.get("name").and_then(Json::as_str)
                    && let Ok(d) = s.doc()
                    && let Some(index) = d.wb.sheet_index(name)
                {
                    // The final position is what a replay must reproduce; an unnamed insert appends.
                    map.insert("position".into(), json!(index));
                }
                if id == "cell.set"
                    && let Json::Object(map) = &mut params
                    && let Some(stored) = stored_values.get(offset).cloned().flatten()
                {
                    map.insert("input".into(), stored);
                }
                JournalStep::new(id.clone(), params)
            })
            .collect();
        let rec = recorder::record(&steps);
        let mut replay = session("record-replay");
        replay.script_host = Some(Arc::new(FakeHost::new(rec.calls)) as Arc<dyn ScriptHost>);
        replay.execute("script.run", json!({"code": code})).unwrap();
        // Each write replays what its own cell stored.
        assert_eq!(value(&replay, 0, "A1"), Value::Number(1.0));
        assert_eq!(value(&replay, 0, "A2"), Value::Number(2.0));
        assert_eq!(value(&replay, 0, "B2"), Value::Text("x".into()));
        assert_eq!(value(&replay, 1, "B1"), Value::Number(5.0));
    }

    #[test]
    fn recording_stops_without_a_recording() {
        let mut s = session("no-record");
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        assert_eq!(stopped["recording"], false);
        assert!(stopped.get("id").is_none());
    }

    #[test]
    fn a_recorded_range_write_holds_the_value_the_cell_format_gave_it() {
        let mut s = session("record-format");
        s.execute("home.numberFormat", json!({"range": "A1:B1", "code": "0%"})).unwrap();
        s.execute("home.numberFormat", json!({"range": "C1", "code": "@"})).unwrap();
        s.execute("script.record", json!({"on": true})).unwrap();
        s.execute("range.setValues", json!({"range": "A1:C1", "values": [["2", "0.5", "2"]]})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default();
        // The format decides the stored value: a percent cell holds 0.02 for "2", a text cell "2".
        assert!(code.contains("setValues([[0.02, 0.5, \"2\"]]);"), "{code}");
    }

    #[test]
    fn a_recorded_range_write_holds_the_value_the_command_parsed() {
        let mut s = session("record-parse");
        s.execute("script.record", json!({"on": true})).unwrap();
        s.execute("range.setValues", json!({"range": "A1:B1", "values": [["2.500", "text"]]})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default();
        // Typed input read "2.500" as 2.5; the script must hold that, not the text.
        assert!(code.contains("setValues([[2.5, \"text\"]]);"), "{code}");
    }

    #[test]
    fn a_recorded_range_write_keeps_the_formula_it_wrote() {
        let mut s = session("record-formula");
        s.execute("cell.set", json!({"cell": "B1", "input": 1})).unwrap();
        s.execute("cell.set", json!({"cell": "B2", "input": 2})).unwrap();
        s.execute("script.record", json!({"on": true})).unwrap();
        s.execute("range.setValues", json!({"range": "A1", "values": [["=SUM(B1:B2)"]]})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default();
        // A1 holds 3 now, but the recording replays the formula, so changing B1:B2 recalculates it.
        assert!(code.contains("setValues([[\"=SUM(B1:B2)\"]]);"), "{code}");
        assert!(!code.contains("setValues([[3]])"), "{code}");
    }

    #[test]
    fn a_recorded_range_write_holds_only_the_cells_the_values_cover() {
        let mut s = session("record-cells");
        s.execute("script.record", json!({"on": true})).unwrap();
        // A range larger than the values: the command writes the 2x2 block, not the whole
        // declared range, so the script names that block and holds two rows, not a padded grid.
        s.execute("range.setValues", json!({"range": "A1:C3", "values": [[1, 2], [3, 4]]})).unwrap();
        // The other way round: one declared cell, four values written from it.
        s.execute("range.setValues", json!({"range": "E1", "values": [[5, 6], [7, 8]]})).unwrap();
        // A sheet-qualified range keeps its sheet and narrows the same way.
        s.execute("home.insertSheet", json!({"name": "Data"})).unwrap();
        s.execute("range.setValues", json!({"range": "Data!A1:C3", "values": [[1, 2], [3, 4]]})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default();
        assert!(code.contains("getRange(\"A1:B2\").setValues([[1, 2], [3, 4]]);"), "{code}");
        assert!(code.contains("getRange(\"E1:F2\").setValues([[5, 6], [7, 8]]);"), "{code}");
        assert!(code.contains("workbook.getWorksheet(\"Data\").getRange(\"A1:B2\").setValues([[1, 2], [3, 4]]);"), "{code}");
    }

    #[test]
    fn a_recorded_range_write_keeps_text_that_looks_like_a_formula() {
        let mut s = session("record-text-formula");
        s.execute("script.record", json!({"on": true})).unwrap();
        // A typed apostrophe stores the text `=1+1`; the recording must not replay it as a formula.
        s.execute("range.setValues", json!({"range": "A1", "values": [["'=1+1"]]})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default();
        assert!(code.contains("setValues([[\"'=1+1\"]]);"), "{code}");
        // The generated call, through the bridge: the marked text is stored as text.
        let mut replay = session("record-text-formula-replay");
        replay.execute("range.setValues", json!({"range": "A1", "values": [["'=1+1"]], "parse": false, "decode": true})).unwrap();
        assert_eq!(value(&replay, 0, "A1"), Value::Text("=1+1".into()));
    }

    #[test]
    fn a_verbatim_write_keeps_a_literal_leading_apostrophe() {
        // `setText` and `setTexts` store the text given: a leading apostrophe is text, not the
        // marker that keeps formula-like text a text.
        let mut s = session("verbatim-apostrophe");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let text = BridgeCall::new("Range.setText", json!({"range": "A1", "text": "'=1+1"}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &text).unwrap();
            assert_eq!(value(bridge.session, 0, "A1"), Value::Text("'=1+1".into()));
            let texts = BridgeCall::new("Range.setTexts", json!({"range": "A2", "texts": [["'abc"]]}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &texts).unwrap();
            assert_eq!(value(bridge.session, 0, "A2"), Value::Text("'abc".into()));
            // The old code also preserved `'abc` here; only the `=` case regressed, which
            // `a_verbatim_text_write_keeps_text_that_starts_with_equals` already covers with
            // `setText("=1+1")` and `setTexts("=B1*2")`. This pins the same path with a leading
            // apostrophe: `setTexts` stores the text given, marker included.
            let equals = BridgeCall::new("Range.setTexts", json!({"range": "A3", "texts": [["'=1+1"]]}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &equals).unwrap();
            assert_eq!(value(bridge.session, 0, "A3"), Value::Text("'=1+1".into()));
        }
        // The recording's marker still decodes: `'=1+1` with `parse: false` is the text `=1+1`.
        s.execute("range.setValues", json!({"range": "A3", "values": [["'=1+1"]], "parse": false, "decode": true})).unwrap();
        assert_eq!(value(&s, 0, "A3"), Value::Text("=1+1".into()));
    }

    #[test]
    fn a_verbatim_text_write_keeps_text_that_starts_with_equals() {
        // `setText` never parses: `=1+1` is the text given, not a formula, as in Excel.
        let mut s = session("verbatim-equals");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let text = BridgeCall::new("Range.setText", json!({"range": "A1", "text": "=1+1"}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &text).unwrap();
            assert_eq!(value(bridge.session, 0, "A1"), Value::Text("=1+1".into()), "setText stores the text, not a formula");
            let texts = BridgeCall::new("Range.setTexts", json!({"range": "A2", "texts": [["=B1*2"]]}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &texts).unwrap();
            assert_eq!(value(bridge.session, 0, "A2"), Value::Text("=B1*2".into()));
        }
        // A formula write still parses: `setFormula` is the call that means a formula.
        s.execute("range.setValues", json!({"range": "A3", "values": [["=1+1"]], "parse": true})).unwrap();
        assert_eq!(value(&s, 0, "A3"), Value::Number(2.0));
    }

    #[test]
    fn a_recorded_range_write_keeps_the_blank_it_cleared() {
        // A `null` in the values clears its cell: the cell then has no stored entry, and the
        // capture holds an empty string for it — not `null`, which Excel reads as "leave the
        // cell alone". One blank must not turn the whole step into "uncaptured".
        let mut s = session("record-range-blank");
        s.execute("cell.set", json!({"cell": "A1", "input": "old"})).unwrap();
        s.execute("cell.set", json!({"cell": "B1", "input": "old"})).unwrap();
        s.execute("script.record", json!({"on": true})).unwrap();
        s.execute("range.setValues", json!({"range": "A1:B1", "values": [["new", null]]})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default();
        assert!(code.contains("getRange(\"A1:B1\").setValues([[\"new\", \"\"]]);"), "{code}");
        assert_eq!(stopped["skipped"], json!([]), "{code}");
        assert_eq!(stopped["steps"], 1, "{code}");
        // The recorded call clears the cell it names.
        let mut replay = session("record-range-blank-replay");
        replay.execute("cell.set", json!({"cell": "B1", "input": "old"})).unwrap();
        replay.execute("range.setValues", json!({"range": "A1:B1", "values": [["new", ""]], "parse": false})).unwrap();
        assert_eq!(value(&replay, 0, "B1"), Value::Empty);
        assert_eq!(value(&replay, 0, "A1"), Value::Text("new".into()));
    }

    #[test]
    fn a_range_write_above_the_capture_bound_is_skipped() {
        let mut s = session("record-uncaptured");
        s.execute("script.record", json!({"on": true})).unwrap();
        let row = Json::Array((0..10_001).map(|i| json!(i)).collect());
        s.execute("range.setValues", json!({"range": "A1", "values": [row]})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default();
        // The stored values are unknown above the bound, so the step is left out with its reason.
        assert!(code.contains("// Skipped: range.setValues (its stored values are above the 10,000-cell capture bound)."), "{code}");
        assert!(!code.contains("setValues("), "{code}");
        assert_eq!(stopped["steps"], 0);
        assert_eq!(stopped["skipped"][0]["id"], "range.setValues");
    }

    #[test]
    fn a_recorded_cell_write_keeps_what_the_cell_read() {
        // `record()` substitutes what the cell stored: `42` replays as the number 42 (the shim
        // drops `parse`, so the saved script must carry the stored value, not the typed text).
        // The replay runs the recorded calls through the bridge, as the existing fake-host
        // test does for the whole recording.
        let mut s = session("record-cell-parse");
        s.execute("script.record", json!({"on": true})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": "42"})).unwrap();
        s.execute("cell.set", json!({"cell": "B1", "input": "Sales"})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default();
        assert!(code.contains("getRange(\"A1\").setValue(42);"), "{code}");
        assert!(code.contains("getRange(\"B1\").setValue(\"Sales\");"), "{code}");
        assert_eq!(value(&s, 0, "A1"), Value::Number(42.0));
        assert_eq!(value(&s, 0, "B1"), Value::Text("Sales".into()));
    }
    #[test]
    fn a_recording_keeps_each_cell_write_it_saw() {
        // Each `cell.set` replays what its own command stored: A1 set to `42` and then `7`
        // records `setValue(42)` followed by `setValue(7)`, not two sevens. A later edit to
        // the same cell must not rewrite an earlier step (the value used to be read when
        // recording stopped).
        let mut s = session("record-cell-sequence");
        s.execute("script.record", json!({"on": true})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": "42"})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": "7"})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default();
        assert!(code.contains("getRange(\"A1\").setValue(42);"), "{code}");
        assert!(code.contains("getRange(\"A1\").setValue(7);"), "{code}");
        assert_eq!(value(&s, 0, "A1"), Value::Number(7.0));
    }

    #[test]
    fn a_recording_reports_the_name_it_saved() {
        let mut s = session("record-name");
        s.execute("script.record", json!({"on": true})).unwrap();
        let first = s.execute("script.record", json!({"on": false})).unwrap();
        assert_eq!(first["name"], "Recorded Script");
        s.execute("script.record", json!({"on": true})).unwrap();
        let second = s.execute("script.record", json!({"on": false})).unwrap();
        assert_eq!(second["name"], "Recorded Script 2");
    }

    #[test]
    fn a_very_hidden_request_is_refused() {
        let mut s = session("very-hidden");
        s.execute("home.insertSheet", json!({"name": "Data"})).unwrap();
        let mut bridge = crate::script::SessionBridge { session: &mut s };
        let call = BridgeCall::new("Worksheet.setVisibility", json!({"sheet": "Data", "visibility": "VeryHidden"}));
        let error = gridcraft_script::BridgeExecutor::execute(&mut bridge, &call).unwrap_err();
        assert!(error.message.contains("veryHidden"), "{}", error.message);
        assert_eq!(error.code, gridcraft_script::ErrorCode::NotSupported);
    }

    #[test]
    fn a_parsed_set_value_replays_typed_input_as_a_number() {
        let mut s = session("parse-set");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let parsed = BridgeCall::new("Range.setValue", json!({"range": "A1", "value": "42", "parse": true}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &parsed).unwrap();
            let verbatim = BridgeCall::new("Range.setValue", json!({"range": "B1", "value": "42"}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &verbatim).unwrap();
        }
        assert_eq!(value(&s, 0, "A1"), Value::Number(42.0), "typed input stays a number");
        assert_eq!(value(&s, 0, "B1"), Value::Text("42".into()), "a verbatim write stays text");
    }

    /// The cell's number format, as the stored style holds it.
    fn number_format(s: &Session, a1: &str) -> String {
        let doc = s.doc().unwrap();
        let sh = doc.wb.sheet(0).unwrap();
        doc.wb.styles.get(sh.style_id(CellRef::parse(a1).unwrap())).num_fmt.as_str().to_string()
    }

    #[test]
    fn a_validation_setter_keeps_the_rule_it_rewrites() {
        // `script.validation` names the rule as ExcelScript does (`TextLength`, `NotBetween`,
        // `Warning`); `data.validation` parses the camelCase names case-sensitively and fails on
        // anything else. A setter that writes one part back must keep the rest of the rule.
        let mut s = session("validation-setter");
        s.execute(
            "data.validation",
            json!({
                "range": "A1",
                "type": "textLength",
                "operator": "notBetween",
                "formula1": "1",
                "formula2": "3",
                "errorStyle": "warning",
                "ignoreBlank": false,
            }),
        )
        .unwrap();
        let rule = |s: &Session| s.doc().unwrap().wb.sheet(0).and_then(|sh| sh.validations.first().cloned());
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let alert = BridgeCall::new(
                "DataValidation.setErrorAlert",
                json!({"cell": "A1", "alert": {"message": "Use 1 to 3", "title": "Length", "style": "Stop"}}),
            );
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &alert).unwrap();
        }
        let dv = rule(&s).expect("the rule survives its setter");
        assert_eq!(dv.kind, gridcraft_model::ValidationKind::TextLength);
        assert_eq!(dv.op, gridcraft_model::CfOperator::NotBetween);
        assert_eq!(dv.f1, "1");
        assert_eq!(dv.f2.as_deref(), Some("3"));
        assert_eq!(dv.error_style, gridcraft_model::ErrorStyle::Stop, "`Stop` from getErrorAlert is the `stop` the command takes");
        assert_eq!(dv.error_message, "Use 1 to 3");
        assert_eq!(dv.error_title, "Length");
        assert!(!dv.allow_blank, "the rule kept the blank flag it had");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let blanks = BridgeCall::new("DataValidation.setIgnoreBlanks", json!({"cell": "A1", "ignoreBlanks": true}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &blanks).unwrap();
        }
        assert!(rule(&s).expect("the rule survives its setter").allow_blank, "setIgnoreBlanks writes the blank flag");
    }

    #[test]
    fn set_rule_and_set_prompt_rewrite_a_whole_number_rule_as_a_whole_number_rule() {
        // `script.validation` reports the rule's own names (`Whole`, `NotBetween`); the rewrite
        // path must pass the names `data.validation` parses, map `setRule`'s ExcelScript names
        // (`WholeNumber`, `allowBlank`) onto them, and carry `showPrompt` through to the flag
        // `getPrompt` reports back.
        let mut s = session("validation-rewrite");
        s.execute("data.validation", json!({"range": "A1", "type": "whole", "formula1": "1", "formula2": "100", "ignoreBlank": false})).unwrap();
        let rule = |s: &Session| s.doc().unwrap().wb.sheet(0).and_then(|sh| sh.validations.first().cloned());
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let set = BridgeCall::new(
                "DataValidation.setRule",
                json!({
                    "cell": "A1",
                    "rule": {"type": "WholeNumber", "operator": "Between", "formula1": "1", "formula2": "100", "allowBlank": false,
                             "errorStyle": "Stop", "errorMessage": "1 to 100"}
                }),
            );
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &set).unwrap();
        }
        let dv = rule(&s).expect("the rule survives setRule");
        assert_eq!(dv.kind, gridcraft_model::ValidationKind::Whole, "`WholeNumber` maps to the engine's `whole`");
        assert_eq!(dv.op, gridcraft_model::CfOperator::Between);
        assert!(!dv.allow_blank, "`allowBlank` maps to the engine's `ignoreBlank`");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let set = BridgeCall::new(
                "DataValidation.setPrompt",
                json!({"cell": "A1", "prompt": {"message": "1 to 100", "title": "Hint", "showPrompt": false}}),
            );
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &set).unwrap();
        }
        let dv = rule(&s).expect("the rule survives setPrompt");
        assert_eq!(dv.kind, gridcraft_model::ValidationKind::Whole, "the whole-number type survives the rewrite");
        assert_eq!(dv.f1, "1", "the formulas survive the rewrite");
        assert!(!dv.allow_blank, "the blank flag survives the rewrite");
        assert_eq!(dv.input_message, "1 to 100", "the message is written");
        assert!(!dv.show_input, "`showPrompt: false` reaches the rule");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let get = BridgeCall::new("DataValidation.getPrompt", json!({"cell": "A1"}));
            let prompt = gridcraft_script::BridgeExecutor::execute(&mut bridge, &get).unwrap();
            assert_eq!(prompt["showPrompt"], json!(false), "the getter reports the flag it was given");
        }
    }

    #[test]
    fn a_worksheet_reports_its_standard_width_in_characters() {
        // The model keeps the width in pixels (64 px for the default font); ExcelScript's
        // `getStandardWidth` reports the characters of the Column Width dialog, as the script's
        // `range.columnWidth` does, so a width used in a calculation is in the right unit.
        let mut s = session("standard-width");
        let mut bridge = crate::script::SessionBridge { session: &mut s };
        let width = gridcraft_script::BridgeExecutor::execute(&mut bridge, &BridgeCall::new("Worksheet.getStandardWidth", json!({}))).unwrap();
        let width = width.as_f64().unwrap_or_default();
        assert!((width - 8.43).abs() < 0.001, "the standard width is characters, not pixels: {width}");
        let height = gridcraft_script::BridgeExecutor::execute(&mut bridge, &BridgeCall::new("Worksheet.getStandardHeight", json!({}))).unwrap();
        assert_eq!(height, json!(20.0), "the height path is unchanged");
    }

    #[test]
    fn a_chart_on_another_sheet_can_be_renamed_and_deleted() {
        let mut s = session("chart-owner");
        s.execute("home.insertSheet", json!({"name": "Data"})).unwrap();
        s.execute("sheet.activate", json!({"sheet": "Data"})).unwrap();
        s.execute("insert.chart", json!({"type": "line"})).unwrap();
        let id = s.execute("script.charts", json!({"sheet": "Data"})).unwrap()[0]["id"].as_u64().unwrap();
        s.execute("sheet.activate", json!({"sheet": "Sheet1"})).unwrap();
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let rename = BridgeCall::new("Chart.setName", json!({"id": id, "name": "Renamed"}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &rename).unwrap();
        }
        let charts = s.execute("script.charts", json!({"sheet": "Data"})).unwrap();
        assert_eq!(charts[0]["name"], "Renamed", "the inactive sheet's chart was renamed");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let delete = BridgeCall::new("Chart.delete", json!({"id": id}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &delete).unwrap();
        }
        assert!(s.execute("script.charts", json!({"sheet": "Data"})).unwrap().as_array().is_some_and(Vec::is_empty));
    }

    #[test]
    fn scalar_range_setters_fill_the_whole_range_and_ignore_null() {
        let mut s = session("scalar-fill");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let value = BridgeCall::new("Range.setValue", json!({"range": "A1:B2", "value": 7}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &value).unwrap();
        }
        for cell in ["A1", "A2", "B1", "B2"] {
            assert_eq!(value(&s, 0, cell), Value::Number(7.0), "{cell}");
        }
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            // ExcelScript ignores a null scalar; it is not a clear.
            let null = BridgeCall::new("Range.setValue", json!({"range": "A1:B2", "value": null}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &null).unwrap();
            let formula = BridgeCall::new("Range.setFormula", json!({"range": "C1:C2", "formula": "=A1+1"}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &formula).unwrap();
        }
        assert_eq!(value(&s, 0, "A1"), Value::Number(7.0), "null did not clear the cell");
        assert_eq!(value(&s, 0, "C1"), Value::Number(8.0));
        assert_eq!(value(&s, 0, "C2"), Value::Number(8.0), "the formula filled both cells");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let huge = BridgeCall::new("Range.setValue", json!({"range": "A1:A10000", "value": "x".repeat(1024 * 1024)}));
            let error = gridcraft_script::BridgeExecutor::execute(&mut bridge, &huge).unwrap_err();
            assert_eq!(error.code, gridcraft_script::ErrorCode::InvalidArgument);
            assert!(error.message.contains("too large"), "{}", error.message);
        }
    }

    #[test]
    fn set_values_checks_dimensions_and_formulas_keep_constants() {
        let mut s = session("matrix-shape");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let wrong = BridgeCall::new("Range.setValues", json!({"range": "A1", "values": [[1, 2], [3, 4]]}));
            let error = gridcraft_script::BridgeExecutor::execute(&mut bridge, &wrong).unwrap_err();
            assert_eq!(error.code, gridcraft_script::ErrorCode::InvalidArgument);
            let constants = BridgeCall::new("Range.setFormulas", json!({"range": "A1:A2", "formulas": [["kept"], ["=1+1"]]}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &constants).unwrap();
            let apostrophe = BridgeCall::new("Range.setFormulas", json!({"range": "B1:B2", "formulas": [["'=1+1"], ["=1+1"]]}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &apostrophe).unwrap();
            let signed = BridgeCall::new("Range.setValues", json!({"range": "C1:C2", "values": [["+1+1"], ["-2"]]}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &signed).unwrap();
        }
        assert_eq!(value(&s, 0, "A1"), Value::Text("kept".into()), "a constant from getFormulas stays a constant");
        assert_eq!(value(&s, 0, "A2"), Value::Number(2.0));
        assert_eq!(value(&s, 0, "B1"), Value::Text("'=1+1".into()), "the literal apostrophe survives");
        assert_eq!(value(&s, 0, "B2"), Value::Number(2.0), "the formula next to it still parses");
        assert_eq!(value(&s, 0, "C1"), Value::Number(2.0), "a leading + is a formula");
        assert_eq!(value(&s, 0, "C2"), Value::Number(-2.0), "a leading - is a formula");
        s.execute("range.setValues", json!({"range": "D1:D2", "values": [["''abc"], ["''abc"]], "parse": false})).unwrap();
        assert_eq!(value(&s, 0, "D1"), Value::Text("''abc".into()), "ordinary parse:false keeps both");
        s.execute("range.setValues", json!({"range": "D2", "values": [["''abc"]], "parse": false, "decode": true})).unwrap();
        assert_eq!(value(&s, 0, "D2"), Value::Text("'abc".into()), "replay decodes one marker");
    }

    #[test]
    fn formulas_report_constants_and_fill_reads_the_style() {
        let mut s = session("formulas-and-fill");
        s.execute("cell.set", json!({"cell": "A1", "input": "kept"})).unwrap();
        s.execute("cell.set", json!({"cell": "A2", "input": "=1+1"})).unwrap();
        s.execute("cell.set", json!({"cell": "A3", "input": "=1/0"})).unwrap();
        s.execute("cell.set", json!({"cell": "A4", "input": "#N/A"})).unwrap();
        let mut bridge = crate::script::SessionBridge { session: &mut s };
        let formulas = BridgeCall::new("Range.getFormulas", json!({"range": "A1:A4"}));
        let formulas = gridcraft_script::BridgeExecutor::execute(&mut bridge, &formulas).unwrap();
        assert_eq!(formulas, json!([["kept"], ["=1+1"], ["=1/0"], ["#N/A"]]));
        let set = BridgeCall::new("RangeFill.setColor", json!({"range": "A1", "color": "#ff0000"}));
        gridcraft_script::BridgeExecutor::execute(&mut bridge, &set).unwrap();
        let color = BridgeCall::new("RangeFill.getColor", json!({"range": "A1"}));
        let color = gridcraft_script::BridgeExecutor::execute(&mut bridge, &color).unwrap();
        assert!(color.as_str().unwrap_or_default().to_ascii_lowercase().contains("ff0000"), "{color}");
    }

    #[test]
    fn a_range_clear_applies_only_what_was_asked() {
        let mut s = session("clear-apply");
        s.execute("cell.set", json!({"cell": "A1", "input": "Text"})).unwrap();
        s.execute("home.numberFormat", json!({"range": "A1", "code": "@"})).unwrap();
        assert_eq!(number_format(&s, "A1"), "@");
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let contents = BridgeCall::new("Range.clear", json!({"range": "A1", "applyTo": "Contents"}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &contents).unwrap();
        }
        assert_eq!(value(&s, 0, "A1"), Value::Empty, "contents cleared");
        assert_eq!(number_format(&s, "A1"), "@", "the format stays with the cell");
        s.execute("cell.set", json!({"cell": "A1", "input": "Text"})).unwrap();
        {
            let mut bridge = crate::script::SessionBridge { session: &mut s };
            let formats = BridgeCall::new("Range.clear", json!({"range": "A1", "applyTo": "Formats"}));
            gridcraft_script::BridgeExecutor::execute(&mut bridge, &formats).unwrap();
        }
        assert_eq!(value(&s, 0, "A1"), Value::Text("Text".into()), "the contents stay");
        assert_eq!(number_format(&s, "A1"), "General", "the format went back to General");
        // A clear deletes: an applyTo the enum does not have is refused, not read as `all`.
        let mut bridge = crate::script::SessionBridge { session: &mut s };
        let bogus = BridgeCall::new("Range.clear", json!({"range": "A1", "applyTo": "resercontents"}));
        let error = gridcraft_script::BridgeExecutor::execute(&mut bridge, &bogus).unwrap_err();
        assert_eq!(error.code, gridcraft_script::ErrorCode::InvalidArgument);
        assert!(error.message.contains("resercontents"), "{}", error.message);
        // A non-string applyTo (for example `clear(42 as any)`) is refused too, not read as `all`.
        for apply_to in [json!(42), json!(true), json!(["contents"])] {
            let call = BridgeCall::new("Range.clear", json!({"range": "A1", "applyTo": apply_to}));
            let error = gridcraft_script::BridgeExecutor::execute(&mut bridge, &call).unwrap_err();
            assert_eq!(error.code, gridcraft_script::ErrorCode::InvalidArgument, "{apply_to}");
            assert!(error.message.contains("applyTo"), "{}", error.message);
        }
        assert_eq!(value(&s, 0, "A1"), Value::Text("Text".into()), "nothing was cleared");
    }

    #[test]
    fn a_table_is_found_on_another_worksheet() {
        let mut s = session("table-other-sheet");
        s.execute("home.insertSheet", json!({"name": "Data"})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": "Name"})).unwrap();
        s.execute("cell.set", json!({"cell": "A2", "input": "x"})).unwrap();
        s.execute("insert.table", json!({"range": "A1:A2", "header": true})).unwrap();
        s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
        let mut bridge = crate::script::SessionBridge { session: &mut s };
        let call = BridgeCall::new("Table.getHeaderRowRange", json!({"table": "Table1"}));
        let range = gridcraft_script::BridgeExecutor::execute(&mut bridge, &call).unwrap();
        assert_eq!(range, json!({"address": "A1", "sheet": "Data"}), "the header cell, found on the sheet that owns the table");
    }

    #[test]
    fn a_table_columns_header_range_is_one_cell() {
        let mut s = session("table-header-range");
        for (cell, text) in [("A1", "Name"), ("B1", "Qty"), ("A2", "x"), ("B2", "1")] {
            s.execute("cell.set", json!({"cell": cell, "input": text})).unwrap();
        }
        s.execute("insert.table", json!({"range": "A1:B2", "header": true})).unwrap();
        let tables = s.execute("script.tables", json!({})).unwrap();
        let columns = tables[0]["columns"].as_array().cloned().unwrap_or_default();
        assert_eq!(columns.len(), 2, "{tables}");
        // The header range is the column's own header cell, not every header up to it.
        assert_eq!(columns[0]["headerRowRange"], json!("A1"), "{tables}");
        assert_eq!(columns[1]["headerRowRange"], json!("B1"), "{tables}");
    }

    #[test]
    fn a_recording_keeps_the_sheet_a_command_edited_when_the_order_changes() {
        // Record starts with Sheet1, Two, Three. The command edits index 1 (Two), then a sheet
        // before it is deleted, which moves every later index. The recording must still name Two,
        // not the sheet that took index 1 afterwards.
        let mut s = session("record-sheet-order");
        s.execute("home.insertSheet", json!({"name": "Two"})).unwrap();
        s.execute("home.insertSheet", json!({"name": "Three"})).unwrap();
        s.execute("script.record", json!({"on": true})).unwrap();
        s.execute("cell.set", json!({"sheet": 1, "cell": "A1", "input": "kept"})).unwrap();
        s.execute("home.deleteSheet", json!({"sheet": 0})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default();
        assert!(code.contains("workbook.getWorksheet(\"Two\").getRange(\"A1\").setValue(\"kept\");"), "{code}");
        // The delete names the sheet it removed (Sheet1 at index 0), not the one that took the
        // index afterwards (Two).
        assert!(code.contains("workbook.getWorksheet(\"Sheet1\").delete();"), "{code}");
        assert_eq!(stopped["steps"], 2, "the cell and the delete");
    }

    #[test]
    fn a_saved_script_body_stays_out_of_the_journal() {
        let base = std::env::temp_dir().join(format!("gc-script-journal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mut s = Session::new();
        s.scripts_dir = Some(base.display().to_string());
        const SECRET: &str = "top-secret-script-body-8271";
        s.execute("script.save", json!({"name": "Kept", "code": format!("function main() {{ /* {SECRET} */ }}")})).unwrap();
        let serialized = serde_json::to_string(&s.journal).unwrap();
        assert!(!serialized.contains(SECRET), "{serialized}");
        assert!(!s.journal.iter().any(|(id, _)| id.starts_with("script.")), "{:?}", s.journal);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_journal_trim_moves_the_recording_start_with_it() {
        // Record starts at the end of a full journal; the next workbook command evicts the
        // oldest half. The start must move with the eviction, or the recording is empty (the
        // start sits past the end of the journal). `script.record` itself is not journaled.
        let mut s = session("record-trim");
        while s.journal.len() < crate::JOURNAL_MAX_ENTRIES {
            s.execute("selection.set", json!({"range": "B2"})).unwrap();
        }
        assert_eq!(s.journal.len(), crate::JOURNAL_MAX_ENTRIES);
        s.execute("script.record", json!({"on": true})).unwrap();
        assert_eq!(s.journal.len(), crate::JOURNAL_MAX_ENTRIES, "script.record is not journaled");
        s.execute("selection.set", json!({"range": "B3"})).unwrap();
        assert!(s.journal.len() < crate::JOURNAL_MAX_ENTRIES, "the next command trimmed the journal");
        s.execute("cell.set", json!({"cell": "A1", "input": 1})).unwrap();
        s.execute("cell.set", json!({"cell": "A2", "input": 2})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default();
        assert!(code.contains("getRange(\"A1\").setValue(1);"), "{code}");
        assert!(code.contains("getRange(\"A2\").setValue(2);"), "{code}");
        assert_eq!(stopped["steps"], 2);
    }

    #[test]
    fn a_recording_keeps_the_insert_position_after_a_later_move() {
        let mut s = session("record-insert-position");
        s.execute("script.record", json!({"on": true})).unwrap();
        s.execute("home.insertSheet", json!({"name": "Data"})).unwrap();
        s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
        // Move Data after Other: the recording must still replay the index it was inserted at.
        s.execute("sheet.move", json!({"sheet": "Data", "to": 2})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default();
        assert!(code.contains("workbook.addWorksheet(\"Data\", 1);"), "{code}");
        let _ = std::fs::remove_dir_all(s.scripts_dir.clone().unwrap_or_default());
    }

    #[test]
    fn a_recording_reports_another_workbooks_commands_as_skipped() {
        let mut s = session("record-docs");
        s.execute("script.record", json!({"on": true})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": 1})).unwrap();
        s.execute("file.new", json!({})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": 2})).unwrap();
        let stopped = s.execute("script.record", json!({"on": false})).unwrap();
        let code = stopped["code"].as_str().unwrap_or_default();
        assert!(code.contains("another workbook"), "{code}");
        let _ = std::fs::remove_dir_all(s.scripts_dir.clone().unwrap_or_default());
    }

    #[test]
    fn a_failed_recording_save_keeps_the_capture_for_a_retry() {
        let mut s = session("record-retry");
        let dir = s.scripts_dir.clone().unwrap();
        s.execute("script.record", json!({"on": true})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": 1})).unwrap();
        // A path that is a file, not a folder, makes the publication fail.
        let broken = std::env::temp_dir().join(format!("gridcraft-record-broken-{}", std::process::id()));
        std::fs::write(&broken, b"x").unwrap();
        s.scripts_dir = Some(broken.display().to_string());
        assert!(s.execute("script.record", json!({"on": false})).is_err());
        assert!(s.script_recording.is_some(), "the capture survives a failed publication");
        // Work done after the failed Stop is not part of the retried capture.
        s.scripts_dir = Some(dir);
        s.execute("cell.set", json!({"cell": "A2", "input": 2})).unwrap();
        let retried = s.execute("script.record", json!({"on": false})).unwrap();
        let code = retried["code"].as_str().unwrap_or_default();
        assert!(code.contains("A1"), "{code}");
        assert!(!code.contains("A2"), "a retry publishes only the first Stop's extent: {code}");
        let _ = std::fs::remove_file(&broken);
    }

    #[test]
    fn a_failed_recording_save_leaves_the_recording_off() {
        let mut s = Session::new();
        s.scripts_dir = None;
        let error = s.execute("script.record", json!({"on": true})).unwrap_err().to_string();
        assert!(error.contains("scripts folder"), "{error}");
        assert!(s.script_recording.is_none(), "a refused start leaves no capture");
    }

    #[test]
    #[allow(clippy::disallowed_methods)]
    fn an_osts_file_round_trips_through_import_and_export() {
        let mut s = session("osts");
        let dir = std::env::temp_dir().join(format!(
            "gridcraft-osts-{}-{}",
            std::process::id(),
            web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let imported = dir.join("Excel Script.osts");
        let body = "function main(workbook: ExcelScript.Workbook) {\r\n  workbook.getActiveWorksheet().getRange(\"A1\").setValue(7);\r\n}\r\n";
        std::fs::write(
            &imported,
            serde_json::json!({
                "version": "0.3.0",
                "body": body,
                "description": "From Excel",
                "noCodeMetadata": "",
                "parameterInfo": "{\"version\":1}",
                "apiInfo": "{\"variant\":\"synchronous\",\"variantVersion\":2}",
                "futureField": {"kept": true}
            })
            .to_string(),
        )
        .unwrap();
        let record = s.execute("script.import", json!({"path": imported.display().to_string()})).unwrap();
        let id = record["id"].as_str().unwrap().to_string();
        assert_eq!(record["name"], "From Excel");
        let exported = dir.join("out.osts");
        s.execute("script.export", json!({"id": id, "path": exported.display().to_string()})).unwrap();
        let text = std::fs::read_to_string(&exported).unwrap();
        assert!(text.contains("futureField"), "{text}");
        assert!(text.contains("\\r\\n"), "{text}");
        assert!(text.contains("synchronous"), "{text}");
        let policy = s.execute("script.osts", json!({"id": id})).unwrap();
        assert_eq!(policy["honoured"], true);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_scripts_folder_is_set_validated_and_reset() {
        let mut s = session("folder");
        let default = s.scripts_dir.clone();
        s.scripts_dir_default = default.clone();
        let dir = std::env::temp_dir().join(format!("gridcraft-scripts-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let set = s.execute("script.folder", json!({"path": dir.display().to_string()})).unwrap();
        assert_eq!(set["custom"], true);
        assert_eq!(s.scripts_dir.as_deref(), Some(dir.display().to_string().as_str()));
        assert!(s.execute("script.folder", json!({"path": "relative/folder"})).is_err());
        let reset = s.execute("script.folder", json!({"path": ""})).unwrap();
        assert_eq!(reset["custom"], false);
        assert_eq!(s.scripts_dir, default);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_leftover_probe_from_a_crash_does_not_block_the_folder() {
        let mut s = session("folder-leftover");
        let dir = std::env::temp_dir().join(format!("gridcraft-scripts-leftover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The name a crashed run of the old pid-only probe left behind: a unique name is used
        // now, so the leftover is never touched and the folder still accepts a script folder.
        let leftover = dir.join(format!(".gridcraft-write-test-{}", std::process::id()));
        std::fs::write(&leftover, b"stale").unwrap();
        let set = s.execute("script.folder", json!({"path": dir.display().to_string()})).unwrap();
        assert_eq!(set["custom"], true);
        assert!(leftover.exists(), "the person's leftover file is left alone");
        assert!(s.execute("script.save", json!({"name": "Probe", "code": SCRIPT})).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn script_storage_stays_inside_the_automation_roots() {
        use crate::file_access::{AutomationRoots, confine};
        let base = std::env::temp_dir().join(format!("gridcraft-script-roots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let inside = base.join("in");
        let outside = base.join("outside");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let roots = AutomationRoots::new(Some(&inside), Some(&inside)).unwrap().unwrap();
        let mut s = Session::new();
        s.scripts_dir = Some(outside.display().to_string());
        let run = |s: &mut Session, id: &str, p: Json| confine(Some(&roots), || s.execute(id, p));
        // The scripts folder itself is confined, before any file in it is touched.
        let error = run(&mut s, "script.list", json!({})).unwrap_err().to_string();
        assert!(error.contains("outside the read root"), "{error}");
        let error = run(&mut s, "script.save", json!({"name": "Book", "code": SCRIPT})).unwrap_err().to_string();
        assert!(error.contains("outside the write root"), "{error}");
        // Inside the roots the store, the folder, import and export all work.
        s.scripts_dir = Some(inside.display().to_string());
        run(&mut s, "script.list", json!({})).unwrap();
        let saved = run(&mut s, "script.save", json!({"name": "Book", "code": SCRIPT})).unwrap();
        assert_eq!(saved["name"], "Book");
        let folder = inside.join("scripts").display().to_string();
        let error = run(&mut s, "script.folder", json!({"path": outside.join("scripts").display().to_string()})).unwrap_err().to_string();
        assert!(error.contains("outside the write root"), "{error}");
        run(&mut s, "script.folder", json!({"path": folder})).unwrap();
        // The write root itself is a valid scripts folder: its relative path is empty, which
        // the probe must accept instead of failing `open_dir("")`.
        run(&mut s, "script.folder", json!({"path": inside.display().to_string()})).unwrap();
        let body = "function main(workbook: ExcelScript.Workbook) {\r\n  workbook.getActiveWorksheet().getRange(\"A1\").setValue(7);\r\n}\r\n";
        let source = outside.join("From Excel.osts");
        std::fs::write(&source, json!({"version": "0.3.0", "body": body, "description": "From Excel"}).to_string()).unwrap();
        let error = run(&mut s, "script.import", json!({"path": source.display().to_string()})).unwrap_err().to_string();
        assert!(error.contains("outside the read root"), "{error}");
        let inside_source = inside.join("From Excel.osts");
        std::fs::copy(&source, &inside_source).unwrap();
        let imported = run(&mut s, "script.import", json!({"path": inside_source.display().to_string()})).unwrap();
        let id = imported["id"].as_str().unwrap().to_string();
        let target = outside.join("out.osts");
        let error = run(&mut s, "script.export", json!({"id": id, "path": target.display().to_string()})).unwrap_err().to_string();
        assert!(error.contains("outside the write root"), "{error}");
        assert!(!target.exists(), "a refused export writes nothing");
        let inside_target = inside.join("out.osts");
        run(&mut s, "script.export", json!({"id": id, "path": inside_target.display().to_string()})).unwrap();
        assert!(inside_target.is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_confined_missing_scripts_folder_lists_nothing_until_a_save_creates_it() {
        use crate::file_access::{AutomationRoots, confine};
        let base = std::env::temp_dir().join(format!("gridcraft-script-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let inside = base.join("in");
        std::fs::create_dir_all(&inside).unwrap();
        let roots = AutomationRoots::new(Some(&inside), Some(&inside)).unwrap().unwrap();
        let mut s = Session::new();
        s.scripts_dir = Some(inside.join("not-yet").display().to_string());
        let run = |s: &mut Session, id: &str, p: Json| confine(Some(&roots), || s.execute(id, p));
        let listed = run(&mut s, "script.list", json!({})).unwrap();
        assert_eq!(listed.as_array().map(Vec::len), Some(0), "{listed}");
        let saved = run(&mut s, "script.save", json!({"name": "Book", "code": SCRIPT})).unwrap();
        assert_eq!(saved["id"], "book");
        assert!(inside.join("not-yet/book.json").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn a_confined_store_pins_the_scripts_folder_against_a_later_symlink_swap() {
        use crate::file_access::{AutomationRoots, confine};
        let base = std::env::temp_dir().join(format!("gridcraft-script-pinned-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let inside = base.join("in");
        let outside = base.join("outside");
        let scripts = inside.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let roots = AutomationRoots::new(Some(&inside), Some(&inside)).unwrap().unwrap();
        let mut s = Session::new();
        s.scripts_dir = Some(scripts.display().to_string());
        // Take the store the way every script command does, while confined.
        let store = confine(Some(&roots), || allowed_store(&s, true)).unwrap();
        let saved = store.save("Kept", SCRIPT).unwrap();
        assert_eq!(saved.id, "kept");
        // Swap the checked folder for a symlink escaping the root after the store was taken.
        std::fs::rename(&scripts, inside.join("retained-scripts")).unwrap();
        std::os::unix::fs::symlink(&outside, &scripts).unwrap();
        let secret = gridcraft_script::ScriptRecord::new("secret", "Secret", SCRIPT, 0);
        std::fs::write(outside.join("secret.json"), serde_json::to_vec(&secret).unwrap()).unwrap();
        // The store keeps going through the retained handle: it sees its own record, never the
        // outside one, and a save lands in the pinned folder.
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(listed[0].id, "kept");
        store.save("Second", SCRIPT).unwrap();
        assert!(!outside.join("second.json").exists(), "the save did not follow the symlink");
        assert!(inside.join("retained-scripts/second.json").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn a_confined_store_saves_through_the_read_root_handle() {
        use crate::file_access::{AutomationRoots, confine};
        let base = std::env::temp_dir().join(format!("gridcraft-script-broader-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let inside = base.join("in");
        let outside = base.join("outside");
        let scripts = inside.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        // The write root is nested in the read root: the save is anchored in the write root and
        // the read root must see the same directory. Swapping a component below the checked path
        // must not move the save outside the write root.
        let read_root = base.join("in");
        let write_root = read_root.join("out");
        let scripts = write_root.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let roots = AutomationRoots::new(Some(&read_root), Some(&write_root)).unwrap().unwrap();
        let mut s = Session::new();
        s.scripts_dir = Some(scripts.display().to_string());
        let store = confine(Some(&roots), || allowed_store(&s, true)).unwrap();
        store.save("Kept", SCRIPT).unwrap();
        std::fs::rename(&write_root, read_root.join("retained-out")).unwrap();
        std::os::unix::fs::symlink(&outside, &write_root).unwrap();
        store.save("Second", SCRIPT).unwrap();
        assert!(!outside.join("second.json").exists(), "the save followed the swapped write-root component");
        assert!(read_root.join("retained-out/scripts/second.json").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_confined_session_runs_no_script_even_with_a_host() {
        use crate::file_access::{AutomationRoots, confine};
        let base = std::env::temp_dir().join(format!("gridcraft-script-confined-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let roots = AutomationRoots::new(Some(&base), Some(&base)).unwrap().unwrap();
        let mut s = session("confined-run");
        s.scripts_dir = Some(base.display().to_string());
        calls(&mut s, vec![set_call("A1", json!(1))]);
        let error = confine(Some(&roots), || s.execute("script.run", json!({"code": SCRIPT}))).unwrap_err().to_string();
        assert!(error.contains("Bun"), "{error}");
        assert_eq!(value(&s, 0, "A1"), Value::Empty, "the host never ran");
        // Without roots the same session runs it: the app and `gridcraft-cli run` are unconfined.
        s.execute("script.run", json!({"code": SCRIPT})).unwrap();
        assert_eq!(value(&s, 0, "A1"), Value::Number(1.0));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn failures_are_kind_tagged_for_the_pane() {
        let error = ScriptError::protocol("bad line");
        assert_eq!(error.kind, FailureKind::Protocol);
    }
}
