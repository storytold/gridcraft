//! Undo groups for automation callers: several commands sent one by one (through
//! `window.gridcraft.execute`, the control channel, MCP or the CLI) become one undo step.

use serde_json::{Value as Json, json};

use super::{CommandSpec, EngineError, Result, bool_param, cmd, has_doc, str_param};
use crate::Session;

/// Group ids stay below this: JavaScript holds them exactly, and they can't run out and repeat.
const MAX_GROUP_ID: u64 = 1 << 53;

/// The most groups open at once: each keeps a snapshot of its workbook.
const MAX_OPEN_GROUPS: usize = 64;

/// The longest name an undo step can be given: the journal keeps the names of open groups past the
/// trim that bounds its size.
const MAX_LABEL_CHARS: usize = 255;

/// The undo step's name when `history.beginGroup` is given none.
const DEFAULT_LABEL: &str = "Grouped Changes";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            noundo "history.beginGroup",
            "Begin Undo Group",
            [],
            None,
            "{label?: undo step name, up to 255 characters (default \"Grouped Changes\"), group?: the id to give it, above every earlier one (a replayed journal names them)} → {group: id to pass to history.endGroup, open: groups now open on the active workbook}: until history.endGroup, the commands that change the active workbook make one undo step, and Undo, Redo and saving the workbook wait. Groups nest and end innermost first; a command that fails inside one doesn't end it, and what it changed before failing stays in the group (end with rollback to discard the whole group). The id is a handle, not a permission: any caller of this session that has it can end the group. Commands aren't tied to a group: one that arrives after Stop Action ended the group runs on its own, so a caller that may be stopped checks `grouping` in history.list, or waits for each reply, before sending more",
            has_doc,
            begin_group
        ),
        cmd!(
            noundo "history.endGroup",
            "End Undo Group",
            [],
            None,
            "{group: id from history.beginGroup, rollback?: bool (default false), anyWorkbook?: bool (default false): also end it when its workbook isn't active, as a replayed journal does} → {changed, open}: ends that group. It must be open on the active workbook (or any, with anyWorkbook), with no group opened inside it still open (end that one first); one already ended is an error, not the next group. Its changes become one undo step (part of the outer group's step when nested), or with rollback the workbook and its undo history go back to how they were when it began, so does the clipboard (unless another workbook's commands changed it since), and the journal and a Record Actions recording drop the commands it ran there",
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
    s.history_groups = tokens.into_iter().filter(|(_, t)| s.group_is_open(t)).collect();
}

/// Whether a group these commands opened is still open on the document with this uid.
pub(crate) fn open_on(s: &Session, doc: u64) -> bool {
    s.history_groups.iter().any(|(_, t)| t.doc() == doc && s.group_is_open(t))
}

/// How many groups are open on the active workbook.
fn open_here(s: &Session) -> usize {
    let active = s.active().map(|d| d.uid);
    s.history_groups.iter().filter(|(_, t)| Some(t.doc()) == active).count()
}

fn begin_group(s: &mut Session, p: &Json) -> Result<Json> {
    on_its_own(s, "history.beginGroup")?;
    prune(s);
    let label = str_param(p, "label").map(str::trim).filter(|l| !l.is_empty()).unwrap_or(DEFAULT_LABEL);
    if label.chars().count() > MAX_LABEL_CHARS {
        return Err(EngineError::Other(format!("label can have up to {MAX_LABEL_CHARS} characters.")));
    }
    let next = s.last_history_group.saturating_add(1);
    let group = match p.get("group").filter(|g| !g.is_null()) {
        None => next,
        // An id already given out could let a delayed end reach this group.
        Some(g) => g.as_u64().filter(|id| *id >= next).ok_or_else(|| EngineError::Other(format!("group must be a new id: {next} or above.")))?,
    };
    if group >= MAX_GROUP_ID {
        return Err(EngineError::Other(format!("group must be below {MAX_GROUP_ID}, and no id below it is left after the last one.")));
    }
    if s.history_groups.len() >= MAX_OPEN_GROUPS {
        return Err(EngineError::Other(format!("{MAX_OPEN_GROUPS} undo groups are already open: end one first.")));
    }
    let token = s.group_begin(label)?;
    s.last_history_group = group;
    s.history_groups.push((group, token));
    Ok(json!({"group": group, "open": open_here(s)}))
}

fn end_group(s: &mut Session, p: &Json) -> Result<Json> {
    on_its_own(s, "history.endGroup")?;
    prune(s);
    let active = s.active().map(|d| d.uid);
    // Without the id, a delayed end could end a group another caller opened later. A session
    // doesn't know its callers apart, so whoever has the id can end the group.
    let g = p
        .get("group")
        .filter(|g| !g.is_null())
        .ok_or_else(|| EngineError::Other("history.endGroup needs the group id history.beginGroup returned.".into()))?;
    let id = g.as_u64().ok_or_else(|| EngineError::Other("group must be the id history.beginGroup returned.".into()))?;
    // A delayed or repeated end finds its group gone and says so, rather than ending whichever
    // group was opened after it.
    let at = s
        .history_groups
        .iter()
        .position(|(n, _)| *n == id)
        .ok_or_else(|| EngineError::Other("That undo group has already ended (history.endGroup, Stop Action or closing its workbook).".into()))?;
    if Some(s.history_groups[at].1.doc()) != active && bool_param(p, "anyWorkbook") != Some(true) {
        return Err(EngineError::Other("That undo group is on another workbook: activate it to end the group.".into()));
    }
    // Ending it would end the groups opened inside it too, and take their callers' decision to
    // keep or discard their changes.
    if s.group_has_inner(&s.history_groups[at].1) {
        return Err(EngineError::Other("A group opened inside that undo group is still open: end it first.".into()));
    }
    let (_, token) = s.history_groups.remove(at);
    let changed = if bool_param(p, "rollback").unwrap_or(false) {
        s.group_rollback(token)?;
        false
    } else {
        s.group_end(token)?
    };
    prune(s);
    Ok(json!({"changed": changed, "open": open_here(s)}))
}
