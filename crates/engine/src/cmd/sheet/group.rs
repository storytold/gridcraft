//! Sheet groups: several sheets selected together. An edit made on the active sheet is repeated
//! on every other sheet of the group, as one undo step. A group ends when the sheets it names
//! change (added, removed, renamed, moved or hidden) or when a sheet outside it is activated.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use gridcraft_model::{Visibility, Workbook};
use serde_json::{Value as Json, json};

use crate::cmd::{CommandSpec, bad, split_sheet, str_param};
use crate::{EngineError, Result, Selection, Session};

/// The commands a group repeats: entering values, clearing, filling, formatting, and inserting or
/// deleting whole rows and columns. Each acts only on the cells of one sheet, picked by the active
/// sheet and the selection.
const REPEATED: &[&str] = &[
    "cell.set",
    "range.setValues",
    "range.fill",
    "edit.clearAll",
    "edit.clearContents",
    "edit.clearFormats",
    "edit.fillDown",
    "edit.fillLeft",
    "edit.fillRight",
    "edit.fillUp",
    "home.accounting",
    "home.alignBottom",
    "home.alignCenter",
    "home.alignLeft",
    "home.alignMiddle",
    "home.alignRight",
    "home.alignTop",
    "home.bold",
    "home.comma",
    "home.decreaseDecimal",
    "home.decreaseFontSize",
    "home.decreaseIndent",
    "home.doubleUnderline",
    "home.fillColor",
    "home.fontName",
    "home.fontSize",
    "home.increaseDecimal",
    "home.increaseFontSize",
    "home.increaseIndent",
    "home.italic",
    "home.justify",
    "home.percent",
    "home.shrinkToFit",
    "home.strikethrough",
    "home.subscript",
    "home.superscript",
    "home.wrapText",
    "home.insertRows",
    "home.insertColumns",
    "home.deleteRows",
    "home.deleteColumns",
];

/// Whether a command is of a family that edits cells, so a group not repeating it matters.
fn edits_cells(id: &str) -> bool {
    ["cell.", "range.", "edit.", "home."].iter().any(|family| id.starts_with(family))
}

/// Whether the call itself names the sheet it works on (`sheet`, or a `Sheet!` prefix on `range`
/// or `cell`): such a call is aimed at one sheet and is not an edit of the group.
fn names_a_sheet(p: &Json) -> bool {
    p.get("sheet").is_some() || ["range", "cell"].iter().any(|key| str_param(p, key).is_some_and(|r| split_sheet(r).0.is_some()))
}

fn with_flag(result: Json, key: &str) -> Json {
    match result {
        Json::Object(mut object) => {
            object.insert(key.to_string(), Json::Bool(true));
            Json::Object(object)
        }
        Json::Null => {
            let mut object = serde_json::Map::new();
            object.insert(key.to_string(), Json::Bool(true));
            Json::Object(object)
        }
        other => other,
    }
}

pub(super) fn group_sheets(s: &mut Session, p: &Json) -> Result<Json> {
    let asked = p.get("sheets").and_then(Json::as_array).ok_or_else(|| bad("sheet.group", "missing `sheets`: [index, ...]"))?;
    let d = s.doc_mut()?;
    let mut group = vec![d.wb.active_sheet()];
    for v in asked {
        let i = v.as_u64().and_then(|i| usize::try_from(i).ok()).ok_or_else(|| bad("sheet.group", "`sheets` takes sheet indexes"))?;
        match d.wb.sheet(i) {
            None => return Err(bad("sheet.group", format!("no sheet at index {i}"))),
            Some(sheet) if sheet.visibility != Visibility::Visible => return Err(bad("sheet.group", format!("sheet {i} is hidden"))),
            Some(_) => group.push(i),
        }
    }
    group.sort_unstable();
    group.dedup();
    d.grouped = if group.len() > 1 { group } else { Vec::new() };
    Ok(json!({"grouped": d.grouped}))
}

pub(super) fn ungroup_sheets(s: &mut Session, _p: &Json) -> Result<Json> {
    s.doc_mut()?.grouped.clear();
    Ok(json!({"grouped": []}))
}

impl Session {
    /// The sheet names of the active document while its sheets are grouped, else `None`. A command
    /// compares them afterwards to see whether it changed the sheets a group names.
    pub(crate) fn group_sheet_names(&self) -> Option<Vec<String>> {
        let d = self.active()?;
        (d.grouped.len() > 1).then(|| d.wb.sheets.iter().map(|s| s.name.clone()).collect())
    }

    /// Runs after a command succeeded on a document whose sheets were grouped: ends a group the
    /// command made stale, and repeats a cell edit on the other grouped sheets. If the repeat fails
    /// on a sheet, the workbook and the selection go back to how they were before the command.
    pub(crate) fn settle_group(
        &mut self,
        spec: &CommandSpec,
        params: &Json,
        before: &(u64, Arc<Workbook>, Selection),
        names_before: &[String],
        requests_before: usize,
        ran: Json,
    ) -> Result<Json> {
        let (uid, wb_before, sel_before) = before;
        let Some(d) = self.docs.iter_mut().find(|d| d.uid == *uid) else { return Ok(ran) };
        let stale = d.grouped.len() < 2
            || !d.wb.sheets.iter().map(|s| s.name.as_str()).eq(names_before.iter().map(String::as_str))
            || !d.grouped.contains(&d.wb.active_sheet())
            || d.grouped.iter().any(|i| d.wb.sheet(*i).is_none_or(|s| s.visibility != Visibility::Visible));
        if stale {
            d.grouped.clear();
            return Ok(ran);
        }
        if !spec.undoable || !edits_cells(spec.id) {
            return Ok(ran);
        }
        if !REPEATED.contains(&spec.id) {
            return Ok(with_flag(ran, "groupNotRepeated"));
        }
        // A call aimed at one sheet, or one that only opened a dialog, is not repeated.
        if names_a_sheet(params) || self.ui_requests.len() != requests_before {
            return Ok(ran);
        }
        let Some(d) = self.docs.iter().find(|d| d.uid == *uid) else { return Ok(ran) };
        let home = d.wb.active_sheet();
        let others: Vec<usize> = d.grouped.iter().copied().filter(|g| *g != home).collect();
        let after_selection = d.selection.clone();

        // The repeats are not journaled or recorded: playing a recording back repeats them again.
        self.journal_paused = self.journal_paused.saturating_add(1);
        let run = spec.run;
        // A toggle (Bold) is repeated with the state the active sheet took, so the grouped sheets end
        // up alike instead of each flipping on its own.
        let repeat = crate::record::with_toggle_state(spec.id, params.clone(), &ran);
        let mut failed = None;
        for &g in &others {
            if let Some(d) = self.docs.iter_mut().find(|d| d.uid == *uid) {
                d.wb.set_active_sheet(g);
                d.selection = sel_before.clone();
            }
            match catch_unwind(AssertUnwindSafe(|| run(self, &repeat))) {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => {
                    failed = Some((g, e.to_string()));
                    break;
                }
                Err(_) => {
                    failed = Some((g, "internal error".to_string()));
                    break;
                }
            }
        }
        self.journal_paused = self.journal_paused.saturating_sub(1);

        if let Some((g, why)) = failed {
            if let Some(d) = self.docs.iter_mut().find(|d| d.uid == *uid) {
                d.wb = wb_before.clone();
                d.selection = sel_before.clone();
                d.calc.rebuild(&d.wb);
            }
            // The active sheet lives inside the shared workbook: put it back there too.
            wb_before.set_active_sheet(home);
            let sheet = names_before.get(g).cloned().unwrap_or_default();
            return Err(EngineError::Other(format!("`{}` failed on the grouped sheet `{sheet}` ({why}); no sheet was changed", spec.id)));
        }
        if let Some(d) = self.docs.iter_mut().find(|d| d.uid == *uid) {
            d.wb.set_active_sheet(home);
            d.selection = after_selection;
        }
        wb_before.set_active_sheet(home);
        Ok(ran)
    }
}
