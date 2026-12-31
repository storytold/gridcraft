use super::{
    Cell, Comment, EngineError, Hyperlink, Json, PROTECTED, RangeRef, Result, Session, Workbook, bool_param, cell_param_on, edit, json, ok,
    split_sheet, str_param, target_ranges, target_sheet,
};

#[cfg(test)]
pub(super) fn compiled() -> bool {
    true
}

// ---------------------------------------------------------------- links & comments

pub(super) fn insert_link(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let at = cell_param_on(s, p, "cell", sheet)?.unwrap_or(s.doc()?.selection.active);
    if bool_param(p, "remove").unwrap_or(false) {
        return edit(s, |cx| {
            cx.sheet_mut(sheet)?.hyperlinks.remove(&at);
            Ok(Json::Null)
        });
    }
    let Some(target) = str_param(p, "target").map(str::to_string) else {
        s.ui_requests.push(crate::UiRequest::Dialog("insertLink".into(), json!({})));
        return ok();
    };
    let text = str_param(p, "text").map(str::to_string);
    let tooltip = str_param(p, "tooltip").map(str::to_string);
    let external = links_outside(&s.doc()?.wb, sheet, &target);
    edit(s, |cx| {
        let base = cx.wb.sheet(sheet).map(|sh| sh.style_id(at)).unwrap_or_default();
        let link_style = crate::links::hyperlink_style(&mut cx.wb, base);
        let sh = cx.sheet_mut(sheet)?;
        if let Some(t) = text.clone().or_else(|| {
            (sh.spill_anchor(at).is_none() && sh.value(at).is_empty() && sh.cell(at).is_none_or(|cell| !cell.has_content())).then(|| target.clone())
        }) {
            sh.set_cell(at, Cell { value: gridcraft_core::Value::text(t.as_str()), formula: None, style: link_style, py: None });
        } else {
            sh.set_style(at, link_style);
        }
        sh.hyperlinks.insert(at, Hyperlink { target: target.clone(), tooltip: tooltip.clone(), external, auto_pasted: false });
        cx.touch(sheet, at);
        Ok(Json::Null)
    })
}

/// Follows a link: a reference selects it; anything else is refused ([`crate::links::classify`]).
/// An `http`/`https`/`mailto` address is refused too unless the host set
/// [`crate::links::LinkPolicy::Allow`]: every caller of a command may be a script or an agent, so
/// the user opens such links by clicking and confirming, and the UI then calls
/// [`Session::open_confirmed_link`] (#2181). Opens no dialog.
pub(super) fn open_link(s: &mut Session, p: &Json) -> Result<Json> {
    let target = match str_param(p, "url").or_else(|| str_param(p, "target")) {
        Some(t) => t.to_string(),
        None => {
            let sheet = target_sheet(s, p)?;
            let at = cell_param_on(s, p, "cell", sheet)?.unwrap_or(s.doc()?.selection.active);
            let Some(h) = crate::links::cell_link(&s.doc()?.wb, sheet, at) else {
                return Err(EngineError::Other("There's no hyperlink in this cell.".into()));
            };
            h.target
        }
    };
    match crate::links::classify(&target) {
        crate::links::LinkKind::Internal(r) => crate::cmd::edit::go_to(s, &json!({"reference": r.trim_start_matches('#')})),
        crate::links::LinkKind::External(u) => {
            if s.link_policy != crate::links::LinkPolicy::Allow {
                return Err(EngineError::Other(crate::links::NEEDS_CONFIRMATION.into()));
            }
            s.ui_requests.push(crate::UiRequest::OpenUrl(u.clone()));
            Ok(json!({"opened": u}))
        }
        crate::links::LinkKind::Refused(why) => Err(EngineError::Other(why)),
    }
}

/// Sorts a link target as the two pages of Excel's Insert Hyperlink dialog do: "Place in This
/// Document" is a sheet reference, a defined name or `#…`; anything else ("Existing File or Web
/// Page") is outside the workbook and saved as a relationship.
fn links_outside(wb: &Workbook, sheet: usize, target: &str) -> bool {
    let t = target.trim();
    if t.starts_with('#') || wb.name(t, sheet).is_some() || wb.table(t).is_some() {
        return false;
    }
    let (on, body) = split_sheet(t);
    // Sheet names can't hold `: \ / ? * [ ]`, so `https://…!A1` or `C:\…!A1` is no sheet reference,
    // and `Book.xlsx#Sheet1!A1` is a place in another file unless a sheet has that name.
    let on_sheet = on.is_none_or(|name| {
        wb.sheets.iter().any(|s| s.name.eq_ignore_ascii_case(&name))
            || (!name.is_empty() && !name.contains([':', '\\', '/', '?', '*', '[', ']', '#']))
    });
    !(on_sheet && RangeRef::parse(body).is_some())
}

/// Sheet protection locks drawing objects, notes and comments included (there is no
/// `edit_objects` allowance on `SheetProtection` yet).
pub(in crate::cmd) fn check_notes_unlocked(s: &Session, sheet: usize) -> Result<()> {
    if s.doc()?.wb.sheet(sheet).is_some_and(|sh| sh.is_protected()) {
        return Err(EngineError::Other(PROTECTED.into()));
    }
    Ok(())
}

/// The time now as files write a comment's, in UTC (`2026-03-05T10:20:30.00`); empty without a clock.
fn now_iso() -> String {
    use gridcraft_core::date;
    let now = date::unix_now_ms().and_then(|ms| date::datetime_from_serial(date::DateSystem::D1900, date::serial_from_unix_ms(ms)));
    now.map_or_else(String::new, |d| format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.00", d.year, d.month, d.day, d.hour, d.minute, d.second))
}

pub(super) fn comment(s: &mut Session, p: &Json, threaded: bool) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let at = cell_param_on(s, p, "cell", sheet)?.unwrap_or(s.doc()?.selection.active);
    let text = str_param(p, "text").unwrap_or("").to_string();
    let named = str_param(p, "author").map(str::to_string);
    let author = named.clone().unwrap_or_else(|| s.prefs.user_name.clone());
    check_notes_unlocked(s, sheet)?;
    edit(s, |cx| {
        let comments = &mut cx.sheet_mut(sheet)?.comments;
        // Writing a note on a cell that has one edits it, as Excel's Edit Note does: the box, the
        // replies, the dates and who wrote it stay. A note replaces a comment and vice versa.
        if let Some(c) = comments.get_mut(&at).filter(|c| c.threaded == threaded) {
            if c.text != text || named.as_ref().is_some_and(|author| author != &c.author) {
                c.preserved_note_text = None;
            }
            c.text = text.clone();
            if let Some(author) = named.clone() {
                c.author = author;
            }
            return Ok(json!({"cell": at.a1()}));
        }
        comments.insert(
            at,
            Comment {
                uid: Default::default(),
                author: author.clone(),
                text: text.clone(),
                replies: vec![],
                other_threads: vec![],
                threaded,
                resolved: false,
                visible: false,
                dates: if threaded { vec![now_iso()] } else { vec![] },
                note_box: None,
                preserved_note_text: None,
            },
        );
        Ok(json!({"cell": at.a1()}))
    })
}

pub(super) fn reply_comment(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let at = cell_param_on(s, p, "cell", sheet)?.unwrap_or(s.doc()?.selection.active);
    let text = str_param(p, "text").unwrap_or("").to_string();
    let author = str_param(p, "author").map(str::to_string).unwrap_or_else(|| s.prefs.user_name.clone());
    check_notes_unlocked(s, sheet)?;
    edit(s, |cx| {
        let c = cx.sheet_mut(sheet)?.comments.get_mut(&at).ok_or_else(|| EngineError::Other("There's no comment in this cell.".into()))?;
        // Dates are the comment's and then each reply's, blank when unknown. Files keep none for a
        // note.
        if c.threaded {
            c.dates.resize(c.replies.len() + 1, String::new());
            c.dates.push(now_iso());
        }
        c.replies.push((author.clone(), text.clone()));
        c.preserved_note_text = None;
        Ok(Json::Null)
    })
}

pub(super) fn resolve_comment(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let at = cell_param_on(s, p, "cell", sheet)?.unwrap_or(s.doc()?.selection.active);
    let v = bool_param(p, "resolved").unwrap_or(true);
    check_notes_unlocked(s, sheet)?;
    edit(s, |cx| {
        if let Some(c) = cx.sheet_mut(sheet)?.comments.get_mut(&at) {
            c.resolved = v;
        }
        Ok(Json::Null)
    })
}

pub(super) fn delete_comment(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let primary_only = match p.get("primaryOnly") {
        None | Some(Json::Null) => false,
        Some(Json::Bool(value)) => *value,
        _ => return Err(crate::cmd::bad("primaryOnly", "expected a boolean")),
    };
    if primary_only {
        let at = cell_param_on(s, p, "cell", sheet)?.ok_or_else(|| crate::cmd::bad("cell", "a comment cell is required"))?;
        check_notes_unlocked(s, sheet)?;
        return edit(s, |cx| {
            let comments = &mut cx.sheet_mut(sheet)?.comments;
            if let Some(comment) = comments.get_mut(&at)
                && let Some(previous) = comment.other_threads.pop()
            {
                // The last imported root is primary. Promote its predecessor in the same order.
                comment.uid = previous.uid;
                comment.author = previous.author;
                comment.text = previous.text;
                comment.replies = previous.replies;
                comment.resolved = previous.resolved;
                comment.dates = previous.dates;
            } else {
                comments.remove(&at);
            }
            Ok(Json::Null)
        });
    }
    let ranges = target_ranges(s, p)?;
    check_notes_unlocked(s, sheet)?;
    edit(s, |cx| {
        cx.sheet_mut(sheet)?.comments.retain(|cell, _| !ranges.iter().any(|range| range.contains(*cell)));
        Ok(Json::Null)
    })
}

pub(super) fn show_note(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let at = cell_param_on(s, p, "cell", sheet)?.unwrap_or(s.doc()?.selection.active);
    check_notes_unlocked(s, sheet)?;
    edit(s, |cx| {
        if let Some(c) = cx.sheet_mut(sheet)?.comments.get_mut(&at) {
            c.visible = !c.visible;
        }
        Ok(Json::Null)
    })
}
