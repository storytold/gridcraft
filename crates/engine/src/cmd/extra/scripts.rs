use super::{EngineError, Json, Result, SCRIPTS_NAME, Session, Workbook, bad, bool_param, edit, json, stash_get, stash_map, stash_set, str_param};

/// Window and workbook actions that a saved script cannot replay (scripts stay inside their
/// workbook) and that would move an Automate recording away from its workbook: refused while
/// Record Actions is recording, so they never reach the journal or the saved script.
pub(crate) fn blocked_while_recording(id: &str) -> bool {
    matches!(id, "file.new" | "file.open" | "file.close" | "window.close" | "view.newWindow" | "view.hideWindow")
}

/// The message for a window or workbook action refused during Record Actions.
pub(crate) const RECORDING_WINDOW_BLOCK: &str = "Stop recording before switching or closing workbooks: a script belongs to one workbook.";

pub(super) fn record(s: &mut Session, p: &Json) -> Result<Json> {
    if bool_param(p, "stop").unwrap_or(false) || s.recording.is_some() {
        let Some(start) = s.recording.take() else { return Ok(json!({"recording": false})) };
        let recording_doc = s.recording_doc.take();
        if s.recording_lost > 0 {
            // The journal limit dropped steps the recording had already seen: the script would be
            // missing earlier work, so it is not saved as if complete.
            let lost = std::mem::take(&mut s.recording_lost);
            return Err(EngineError::Other(format!(
                "the recording lost {lost} step(s) when the command history reached its limit; nothing was saved"
            )));
        }
        let mut cmds = Vec::new();
        for ((id, params), doc) in s.journal.iter().skip(start).zip(s.journal_docs.iter().skip(start).copied()) {
            if recording_doc.is_some_and(|rec| rec != doc) {
                continue;
            }
            if id == "automate.runScript"
                && let Some(steps) = params.get("commands").and_then(Json::as_array)
            {
                cmds.extend(steps.iter().cloned());
            } else if crate::record::script_step_eligible(id, doc, recording_doc) {
                cmds.push(json!({"command": id, "params": params}));
            }
        }
        let name = str_param(p, "name").map(str::to_string).unwrap_or_else(|| format!("Script {}", start));
        let steps = cmds.len();
        let params = json!({"name": name, "commands": cmds});
        // A targeted Stop saves into the workbook the recording belongs to, not into whichever
        // workbook the target envelope temporarily made current. If the save is refused (a paused
        // macro debugger locks that workbook), the recording stays active so Stop can be retried.
        let saved = if let Some(uid) = recording_doc
            && s.active().map(|d| d.uid) != Some(uid)
            && let Some(win) = s.doc_window(uid)
        {
            s.with_target(crate::Target::Window(win), |s| s.execute("automate.newScript", params)).and_then(|r| r)
        } else {
            s.execute("automate.newScript", params)
        };
        if let Err(e) = saved {
            s.recording = Some(start);
            s.recording_doc = recording_doc;
            return Err(e);
        }
        return Ok(json!({"recording": false, "saved": name, "steps": steps}));
    }
    s.recording = Some(s.journal.len());
    s.recording_doc = s.active().map(|d| d.uid);
    s.recording_lost = 0;
    Ok(json!({"recording": true}))
}

pub(super) fn new_script(s: &mut Session, p: &Json) -> Result<Json> {
    let name = str_param(p, "name").ok_or_else(|| bad("automate.newScript", "missing `name`"))?.to_string();
    let cmds = p.get("commands").cloned().unwrap_or(json!([]));
    if !cmds.is_array() {
        return Err(bad("automate.newScript", "`commands` must be an array"));
    }
    edit(s, |cx| {
        let mut all = stash_map(&cx.wb, SCRIPTS_NAME);
        all[name.as_str()] = cmds.clone();
        stash_set(&mut cx.wb, SCRIPTS_NAME, &all);
        Ok(json!({"name": name}))
    })
}

pub(super) fn all_scripts(s: &mut Session, _: &Json) -> Result<Json> {
    let d = s.doc()?;
    let (wb, trusted) = (&d.wb, d.scripts_trusted);
    let all = stash_get(wb, SCRIPTS_NAME);
    let mut list: Vec<Json> = all
        .as_object()
        .map(|o| o.iter().map(|(k, v)| json!({"name": k, "steps": v.as_array().map_or(0, Vec::len), "trusted": trusted})).collect())
        .unwrap_or_default();
    // A preserved VBA project is reported alongside GridCraft's own scripts; it is carried on
    // save but never executed here, so it has no step count.
    if let Some(bytes) = &wb.vba_project {
        list.push(json!({"name": "(VBA)", "steps": 0, "kind": "vba", "size": bytes.len(), "executed": false}));
    }
    Ok(Json::Array(list))
}

/// Whether `wb` carries GridCraft scripts (a workbook opened with them starts untrusted).
pub(crate) fn has_scripts(wb: &Workbook) -> bool {
    stash_map(wb, SCRIPTS_NAME).as_object().is_some_and(|o| !o.is_empty())
}

fn journal_script_steps(s: &mut Session, p: &Json, commands: Vec<Json>, parent_nesting: u32) {
    if parent_nesting != 0 || s.journal_paused != 0 || commands.is_empty() {
        return;
    }
    let mut replay = crate::cmd::journal_params(p);
    if !replay.is_object() {
        replay = Json::Object(Default::default());
    }
    if let Some(params) = replay.as_object_mut() {
        params.insert("commands".into(), Json::Array(commands));
        // The entry holds no consent: replaying it in a workbook whose scripts are not trusted
        // is refused, as running the script by name would be.
        params.remove("trusted");
    }
    s.push_journal("automate.runScript", replay);
}

/// Why a script step is refused, whatever the workbook's trust: scripts stay inside the
/// workbook. Anything that reads or writes files (`file.*`, or any `path` parameter: Get Data,
/// From Text/CSV, Insert Picture) or leaves the app (`link.*` opens URLs) is the caller's to run
/// directly, not a stored script's. (Nested `automate.*` steps are skipped.) This check goes by
/// command id and parameter name, so it is only the up-front refusal: the steps also run inside
/// an [`crate::io::ScriptSandbox`] (file access refused whatever the parameter is called) and
/// [`run_script`] drops any `OpenUrl` request a step raises.
fn denied_script_step(id: &str, params: &Json) -> Option<String> {
    if id.starts_with("file.") || id.starts_with("link.") {
        return Some(format!("scripts can't run `{id}`: it reaches outside the workbook"));
    }
    // Scripts are scoped to their workbook: a step that switches the active window would
    // point every later step at another open document, so those are refused too.
    if id.starts_with("window.") || matches!(id, "view.switchWindows" | "view.newWindow" | "view.hideWindow" | "view.unhideWindow") {
        return Some(format!("scripts can't run `{id}`: it reaches outside the workbook"));
    }
    if params.get("path").is_some() {
        return Some(format!("scripts can't pass a file `path` to `{id}`"));
    }
    None
}

pub(super) fn trust_scripts(s: &mut Session, p: &Json) -> Result<Json> {
    // Only a missing `trusted` means "trust"; `"false"`, `0` or `null` are mistakes, not consent.
    let trusted = match p.get("trusted") {
        None => true,
        Some(Json::Bool(b)) => *b,
        Some(_) => return Err(bad("automate.trustScripts", "`trusted` must be true or false")),
    };
    s.doc_mut()?.scripts_trusted = trusted;
    Ok(json!({"trusted": trusted}))
}

/// Runs a script: the steps of an inline `commands` array, or else the stored script `name`.
/// Scripts in a workbook opened from a file run only once the workbook is trusted for this
/// session (`automate.trustScripts`, or `trusted: true` on this call); steps that reach outside
/// the workbook ([`denied_script_step`]) are refused before any step runs. When a step fails, the
/// workbook and its history are left as they were and nothing is journaled.
pub(super) fn run_script(s: &mut Session, p: &Json) -> Result<Json> {
    let d = s.doc()?;
    let inline = match p.get("commands") {
        None | Some(Json::Null) => None,
        Some(Json::Array(commands)) => Some(commands.clone()),
        Some(_) => return Err(bad("automate.runScript", "`commands` must be an array")),
    };
    // An empty `commands` names no steps, so `name` still counts; without a name it runs none.
    let steps = match inline {
        Some(commands) if !commands.is_empty() || str_param(p, "name").is_none() => commands,
        _ => {
            let name = str_param(p, "name").ok_or_else(|| bad("automate.runScript", "missing `name`"))?;
            let all = stash_get(&d.wb, SCRIPTS_NAME);
            all.get(name).and_then(Json::as_array).cloned().ok_or_else(|| bad("automate.runScript", "no such script"))?
        }
    };
    if !d.scripts_trusted && !bool_param(p, "trusted").unwrap_or(false) {
        return Err(bad(
            "automate.runScript",
            "scripts in this workbook came from a file and are disabled; trust the workbook first (Trust Scripts in View › Macros, Alt+F8; `automate.trustScripts`; or `trusted: true`)",
        ));
    }
    let steps: Vec<Json> = steps.into_iter().take(100_000).collect();
    for st in &steps {
        let id = st["command"].as_str().unwrap_or("");
        if let Some(why) = denied_script_step(id, &st["params"]) {
            return Err(bad("automate.runScript", why));
        }
    }
    let _sandbox = crate::io::ScriptSandbox::enter();
    let journal_parent = s.journal_nesting;
    s.journal_nesting = s.journal_nesting.saturating_add(1);
    let saved = s.doc().ok().map(|d| (d.uid, d.wb.clone(), d.saved.clone(), d.selection.clone(), d.undo.clone(), d.redo.clone()));
    let run = run_steps(s, &steps);
    s.journal_nesting = journal_parent;
    if run.is_err()
        && let Some((uid, wb, saved_mark, selection, undo, redo)) = saved
        && let Some(d) = s.docs.iter_mut().find(|d| d.uid == uid)
    {
        // A step failed: the steps before it are taken back, with the history they made.
        // (An undo group would do the same, but a step may be Undo or Redo, which a group
        // refuses.)
        // The saved mark goes back too: a view step on a clean workbook moves it along.
        d.wb = wb;
        d.saved = saved_mark;
        d.selection = selection;
        d.undo = undo;
        d.redo = redo;
        d.calc.rebuild(&d.wb);
        d.revision += 1;
    }
    let (n, ran_steps, journal_steps) = run?;
    if s.recorder.is_some() {
        s.script_ran = Some(ran_steps);
    }
    journal_script_steps(s, p, journal_steps, journal_parent);
    Ok(json!({"ran": n}))
}

/// What [`run_steps`] ran: the number of steps, the steps a recorder in progress keeps with the
/// run (so editing or deleting the script before the recording stops does not change what it
/// saved), and the steps the journal entry carries.
type RanSteps = (usize, Vec<(String, Json)>, Vec<Json>);

/// Runs a script's steps in order; the first step that fails, or asks to open a link, ends the
/// run with its error.
fn run_steps(s: &mut Session, steps: &[Json]) -> Result<RanSteps> {
    let mut n = 0;
    let mut ran_steps: Vec<(String, Json)> = Vec::new();
    let mut journal_steps: Vec<Json> = Vec::new();
    for st in steps {
        let id = st["command"].as_str().unwrap_or("");
        if id.starts_with("automate.") {
            continue;
        }
        let before = s.ui_requests.len();
        let wb_before = s.doc().ok().map(|d| (d.uid, d.wb.clone()));
        let ran = s.execute(id, st["params"].clone());
        // A step that asks the host to open a URL leaves the app: drop the request and stop.
        if s.ui_requests.get(before..).is_some_and(|new| new.iter().any(|r| matches!(r, crate::UiRequest::OpenUrl(_)))) {
            let mut i = 0;
            s.ui_requests.retain(|r| {
                i += 1;
                i <= before || !matches!(r, crate::UiRequest::OpenUrl(_))
            });
            return Err(bad("automate.runScript", format!("scripts can't open links (`{id}`)")));
        }
        let result = ran?;
        n += 1;
        let journaled = crate::cmd::find_command(id).is_some_and(|spec| spec.journal);
        // A journaled step is journaled as it would be on its own, whatever dialogs it opened.
        if journaled {
            journal_steps.push(json!({"command": id, "params": crate::cmd::journal_params(&st["params"])}));
        }
        if s.recorder.is_some() {
            // The recorder's rule for each step, as for a command run on its own: a menu-style
            // step that only opened a dialog is left out (playing it back would stop at the
            // dialog), and a toggle keeps the state it set.
            let opened_dialog = s.ui_requests.get(before..).is_some_and(|new| new.iter().any(|r| matches!(r, crate::UiRequest::Dialog(..))));
            let changed = wb_before.as_ref().is_some_and(|(uid, wb)| s.docs.iter().any(|d| d.uid == *uid && !std::sync::Arc::ptr_eq(&d.wb, wb)));
            if !opened_dialog || changed {
                ran_steps.push((id.to_string(), crate::record::with_toggle_state(id, st["params"].clone(), &result)));
            }
        }
    }
    Ok((n, ran_steps, journal_steps))
}

/// Redo work there again. A macro being debugged on that workbook is stopped with them.
pub(super) fn stop_action(s: &mut Session, _: &Json) -> Result<Json> {
    // Inside another command the open groups are that command's own (an action in progress):
    // a step of it that stopped them would pull the workbook from under the rest of its run.
    if s.depth() > 1 {
        return Err(EngineError::Disabled("automate.stopAction".into(), "Stop Action runs on its own, not as a step of a script or macro.".into()));
    }
    let uid = s.doc()?.uid;
    let mut out = json!({"stopped": s.abort_groups(uid)});
    // A macro being debugged here had its group among them: its run is over.
    if let Some((name, wrote_files)) = crate::macros::debug::end_stopped(s, uid) {
        out["macro"] = json!(name);
        out["message"] = json!(format!(
            "Macro '{name}', which was being debugged, was stopped and rolled back. {}",
            crate::macros::run::rolled_back(&wrote_files)
        ));
    }
    Ok(out)
}

pub(super) fn delete_script(s: &mut Session, p: &Json) -> Result<Json> {
    let name = str_param(p, "name").ok_or_else(|| bad("automate.deleteScript", "missing `name`"))?.to_string();
    edit(s, |cx| {
        let mut all = stash_map(&cx.wb, SCRIPTS_NAME);
        if let Some(o) = all.as_object_mut() {
            o.remove(&name);
        }
        stash_set(&mut cx.wb, SCRIPTS_NAME, &all);
        Ok(Json::Null)
    })
}
