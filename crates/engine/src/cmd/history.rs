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
            "{label?: undo step name (default \"Grouped Changes\")} → {open: groups now open}: until history.endGroup, the commands that change the active workbook make one undo step, and Undo and Redo wait. Groups nest; a command that fails inside one is undone on its own and the group stays open",
            has_doc,
            begin_group
        ),
        cmd!(
            noundo "history.endGroup",
            "End Undo Group",
            [],
            None,
            "{rollback?: bool (default false)} → {changed, open}: ends the innermost group from history.beginGroup. Its changes become one undo step (part of the outer group's step when nested), or with rollback the workbook and its undo history go back to how they were when it began",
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

fn begin_group(s: &mut Session, p: &Json) -> Result<Json> {
    on_its_own(s, "history.beginGroup")?;
    prune(s);
    let label = str_param(p, "label").map(str::trim).filter(|l| !l.is_empty()).unwrap_or(DEFAULT_LABEL);
    let token = s.group_begin(label)?;
    s.history_groups.push(token);
    Ok(json!({"open": s.history_groups.len()}))
}

fn end_group(s: &mut Session, p: &Json) -> Result<Json> {
    on_its_own(s, "history.endGroup")?;
    prune(s);
    let token = s.history_groups.pop().ok_or_else(|| {
        EngineError::Other("No undo group is open. history.beginGroup opens one; Stop Action and closing its workbook end it.".into())
    })?;
    let changed = if bool_param(p, "rollback").unwrap_or(false) {
        s.group_rollback(token)?;
        false
    } else {
        s.group_end(token)?
    };
    Ok(json!({"changed": changed, "open": s.history_groups.len()}))
}
