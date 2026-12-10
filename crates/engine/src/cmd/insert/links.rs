use super::{
    Cell, Color, Comment, EngineError, Hyperlink, Json, RangeRef, Result, Session, Underline, Workbook, bad, bool_param, cell_param_on, edit, json,
    ok, split_sheet, str_param, target_ranges, target_sheet,
};
use gridcraft_model::CellComments;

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
        let link_style = cx.wb.styles.derive(cx.wb.sheet(sheet).map(|sh| sh.style_id(at)).unwrap_or_default(), |st| {
            st.font.color = Color::Theme(10, 0);
            st.font.underline = Underline::Single;
        });
        let sh = cx.sheet_mut(sheet)?;
        if let Some(t) = text.clone().or_else(|| {
            (sh.spill_anchor(at).is_none() && sh.value(at).is_empty() && sh.cell(at).is_none_or(|cell| !cell.has_content())).then(|| target.clone())
        }) {
            sh.set_cell(at, Cell { value: gridcraft_core::Value::text(t.as_str()), formula: None, style: link_style, py: None });
        } else {
            sh.set_style(at, link_style);
        }
        sh.hyperlinks.insert(at, Hyperlink { target: target.clone(), tooltip: tooltip.clone(), external });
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

fn thread_param(p: &Json) -> Result<Option<usize>> {
    let thread = p
        .get("thread")
        .map(|v| v.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| bad("thread", "expected a zero-based thread index")))
        .transpose()?;
    if thread.is_some() && p.get("range").is_some_and(|v| !v.is_null()) {
        return Err(bad("thread", "a thread index requires a single cell, not a range"));
    }
    Ok(thread)
}

fn selected_thread(comments: &CellComments, thread: Option<usize>) -> Result<&Comment> {
    if thread.is_none() && !comments.additional_threads.is_empty() {
        return Err(bad("thread", "this cell has multiple threads; specify a thread index"));
    }
    comments.get(thread.unwrap_or(0)).ok_or_else(|| bad("thread", "no thread at this index in the cell"))
}

fn missing_thread() -> EngineError {
    EngineError::Other("There's no comment in this cell.".into())
}

pub(super) fn comment(s: &mut Session, p: &Json, threaded: bool) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let at = cell_param_on(s, p, "cell", sheet)?.unwrap_or(s.doc()?.selection.active);
    let thread = thread_param(p)?;
    let text = str_param(p, "text").unwrap_or("");
    let named = str_param(p, "author");
    let current = s.doc()?.wb.sheet(sheet).and_then(|sh| sh.comments.get(&at));
    let update = if let Some(comments) = current {
        let c = selected_thread(comments, thread)?;
        if c.threaded != threaded && thread.is_some() {
            return Err(bad("thread", "the selected entry is a different kind of comment"));
        }
        // Keep editing and replacing a single entry as before, but never replace siblings.
        c.threaded == threaded
    } else if thread.is_some() {
        return Err(missing_thread());
    } else {
        false
    };
    let author = (!update).then(|| named.unwrap_or(&s.prefs.user_name).to_owned());
    edit(s, |cx| {
        let comments = &mut cx.sheet_mut(sheet)?.comments;
        if let Some(author) = author {
            comments.insert(at, Comment { author, text: text.into(), threaded, ..Default::default() }.into());
        } else {
            let c = comments.get_mut(&at).and_then(|cs| cs.get_mut(thread.unwrap_or(0))).ok_or_else(missing_thread)?;
            c.text = text.into();
            if let Some(author) = named.filter(|author| *author != c.author) {
                c.author = author.into();
                if let Some(Some(root)) = c.thread_entries.first_mut() {
                    root.person = None;
                }
            }
        }
        Ok(json!({"cell": at.a1()}))
    })
}

pub(super) fn reply_comment(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let at = cell_param_on(s, p, "cell", sheet)?.unwrap_or(s.doc()?.selection.active);
    let thread = thread_param(p)?;
    let comments = s.doc()?.wb.sheet(sheet).and_then(|sh| sh.comments.get(&at)).ok_or_else(missing_thread)?;
    selected_thread(comments, thread)?;
    let text = str_param(p, "text").unwrap_or("").to_owned();
    let author = str_param(p, "author").map_or_else(|| s.prefs.user_name.clone(), str::to_owned);
    edit(s, |cx| {
        let c = cx.sheet_mut(sheet)?.comments.get_mut(&at).and_then(|cs| cs.get_mut(thread.unwrap_or(0))).ok_or_else(missing_thread)?;
        c.replies.push((author, text));
        Ok(Json::Null)
    })
}

pub(super) fn resolve_comment(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let at = cell_param_on(s, p, "cell", sheet)?.unwrap_or(s.doc()?.selection.active);
    let thread = thread_param(p)?;
    let Some(comments) = s.doc()?.wb.sheet(sheet).and_then(|sh| sh.comments.get(&at)) else {
        return if thread.is_some() { Err(missing_thread()) } else { ok() };
    };
    let c = selected_thread(comments, thread)?;
    let v = bool_param(p, "resolved").unwrap_or(true);
    if c.resolved == v {
        return ok();
    }
    edit(s, |cx| {
        let c = cx.sheet_mut(sheet)?.comments.get_mut(&at).and_then(|cs| cs.get_mut(thread.unwrap_or(0))).ok_or_else(missing_thread)?;
        c.resolved = v;
        Ok(Json::Null)
    })
}

pub(super) fn delete_comment(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    if let Some(thread) = thread_param(p)? {
        let at = cell_param_on(s, p, "cell", sheet)?.unwrap_or(s.doc()?.selection.active);
        let comments = s.doc()?.wb.sheet(sheet).and_then(|sh| sh.comments.get(&at)).ok_or_else(missing_thread)?;
        selected_thread(comments, Some(thread))?;
        return edit(s, |cx| {
            let comments = &mut cx.sheet_mut(sheet)?.comments;
            let std::collections::btree_map::Entry::Occupied(mut entry) = comments.entry(at) else { return Err(missing_thread()) };
            let cell = entry.get_mut();
            if thread > 0 {
                cell.additional_threads.remove(thread - 1);
            } else if cell.additional_threads.is_empty() {
                entry.remove();
            } else {
                cell.primary = cell.additional_threads.remove(0);
            }
            Ok(Json::Null)
        });
    }
    // A malformed cell/range must not fall back to deleting the current selection.
    for key in ["cell", "range"] {
        if let Some(v) = p.get(key).filter(|v| !v.is_null()) {
            let text = v.as_str().ok_or_else(|| bad(key, "expected a range reference"))?;
            if let (Some(name), _) = split_sheet(text)
                && s.doc()?.wb.sheet_index(&name) != Some(sheet)
            {
                return Err(bad(key, "reference names a different sheet"));
            }
        }
    }
    let ranges = target_ranges(s, p)?;
    let contains = |c: gridcraft_core::CellRef| ranges.iter().any(|r| r.contains(c));
    if let Some(sh) = s.doc()?.wb.sheet(sheet) {
        for (at, comments) in &sh.comments {
            if contains(*at) && !comments.additional_threads.is_empty() {
                return Err(bad("thread", format!("{} has multiple threads; specify a thread index or use Clear Comments and Notes", at.a1())));
            }
        }
    }
    edit(s, |cx| {
        cx.sheet_mut(sheet)?.comments.retain(|c, _| !contains(*c));
        Ok(Json::Null)
    })
}

pub(super) fn show_note(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let at = cell_param_on(s, p, "cell", sheet)?.unwrap_or(s.doc()?.selection.active);
    let thread = thread_param(p)?;
    let Some(comments) = s.doc()?.wb.sheet(sheet).and_then(|sh| sh.comments.get(&at)) else {
        return if thread.is_some() { Err(missing_thread()) } else { ok() };
    };
    let index = if let Some(index) = thread {
        if selected_thread(comments, thread)?.threaded {
            return Err(bad("thread", "the selected entry is not a note"));
        }
        index
    } else {
        let mut notes = comments.iter().enumerate().filter(|(_, c)| !c.threaded);
        let Some((index, _)) = notes.next() else { return ok() };
        if notes.next().is_some() {
            return Err(bad("thread", "this cell has multiple notes; specify a thread index"));
        }
        index
    };
    edit(s, |cx| {
        let c = cx.sheet_mut(sheet)?.comments.get_mut(&at).and_then(|cs| cs.get_mut(index)).ok_or_else(missing_thread)?;
        c.visible = !c.visible;
        Ok(Json::Null)
    })
}
