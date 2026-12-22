//! Undo groups for automation callers: several commands sent one by one (through
//! `window.gridcraft.execute`, the control channel, MCP or the CLI) become one undo step.

use serde_json::{Value as Json, json};

use super::{CommandSpec, EngineError, Result, bool_param, cmd, has_doc, str_param};
use crate::Session;

/// The undo step's name when `history.beginGroup` is given none.
const DEFAULT_LABEL: &str = "Grouped Changes";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            noundo "history.beginGroup",
            "Begin Undo Group",
            [],
            None,
            "{label?: undo step name (default \"Grouped Changes\")} → {group: id to pass to history.endGroup, open: groups now open on the active workbook}: until history.endGroup, the commands that change the active workbook make one undo step, and Undo and Redo wait. Groups nest; a command that fails inside one doesn't end it, and what it changed before failing stays in the group (end with rollback to discard the whole group)",
            has_doc,
            begin_group
        ),
        cmd!(
            noundo "history.endGroup",
            "End Undo Group",
            [],
            None,
            "{group?: id from history.beginGroup, rollback?: bool (default false)} → {changed, open}: ends that group (it must be open on the active workbook; one already ended is an error, not the next group), or without group the innermost one history.beginGroup opened on the active workbook. Its changes become one undo step (part of the outer group's step when nested), or with rollback the workbook and its undo history go back to how they were when it began",
            has_doc,
            end_group
        ),
    ]
}

/// A group outlives the call that opens it, so a step of a script or macro can't open or end
/// one: the script's own undo step would then hold half a group.
fn on_its_own(s: &Session, id: &str) -> Result<()> {
    if s.depth() > 1 {
        return Err(EngineError::Disabled(id.into(), "Undo groups are opened and ended on their own, not as a step of a script or macro.".into()));
    }
    Ok(())
}

/// Forgets groups something else ended: Stop Action (`automate.stopAction`), closing their
/// workbook, or ending an outer group they were opened in.
fn prune(s: &mut Session) {
    let tokens = std::mem::take(&mut s.history_groups);
    s.history_groups = tokens.into_iter().filter(|t| s.group_is_open(t)).collect();
}

/// How many groups are open on the active workbook.
fn open_here(s: &Session) -> usize {
    let active = s.active().map(|d| d.uid);
    s.history_groups.iter().filter(|t| Some(t.doc()) == active).count()
}

fn begin_group(s: &mut Session, p: &Json) -> Result<Json> {
    on_its_own(s, "history.beginGroup")?;
    prune(s);
    let label = str_param(p, "label").map(str::trim).filter(|l| !l.is_empty()).unwrap_or(DEFAULT_LABEL);
    let token = s.group_begin(label)?;
    let group = token.id();
    s.history_groups.push(token);
    Ok(json!({"group": group, "open": open_here(s)}))
}

fn end_group(s: &mut Session, p: &Json) -> Result<Json> {
    on_its_own(s, "history.endGroup")?;
    prune(s);
    let active = s.active().map(|d| d.uid);
    let at = match p.get("group").filter(|g| !g.is_null()) {
        // The group the caller opened: a delayed or repeated end finds it gone and says so,
        // rather than ending whichever group was opened after it.
        Some(g) => {
            let id = g.as_u64().ok_or_else(|| EngineError::Other("group must be the id history.beginGroup returned.".into()))?;
            let at = s.history_groups.iter().position(|t| t.id() == id).ok_or_else(|| {
                EngineError::Other("That undo group has already ended (history.endGroup, Stop Action or closing its workbook).".into())
            })?;
            if Some(s.history_groups[at].doc()) != active {
                return Err(EngineError::Other("That undo group is on another workbook: activate it to end the group.".into()));
            }
            at
        }
        // The active workbook's innermost group: groups on other workbooks are theirs to end.
        None => s.history_groups.iter().rposition(|t| Some(t.doc()) == active).ok_or_else(|| {
            EngineError::Other(
                "No undo group is open on this workbook. history.beginGroup opens one; Stop Action and closing the workbook end it.".into(),
            )
        })?,
    };
    let token = s.history_groups.remove(at);
    let changed = if bool_param(p, "rollback").unwrap_or(false) {
        s.group_rollback(token)?;
        false
    } else {
        s.group_end(token)?
    };
    Ok(json!({"changed": changed, "open": open_here(s)}))
}
