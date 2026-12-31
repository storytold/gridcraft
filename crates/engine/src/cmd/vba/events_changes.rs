//! Capture event targets before an edit; deliver them only after success.
use super::events::{descriptor, host_event};
use super::{Json, RangeRef, Result, Session, Target, bad, json, target};
#[derive(Default)]
pub(super) struct EditEvents {
    prior: Vec<Json>,
    target: Option<(usize, RangeRef)>,
    source: Option<(usize, RangeRef)>,
    kind: &'static str,
    content: bool,
}
fn clipboard_source(s: &Session) -> Option<(usize, RangeRef)> {
    let c = s.clipboard.as_ref()?;
    (c.cut && s.active().is_some_and(|d| d.uid == c.doc_uid))
        .then_some((c.sheet, if c.selected.is_full_cols() || c.selected.is_full_rows() { c.selected } else { c.range }))
}
pub(super) fn before_action(s: &Session, a: &Json) -> Result<EditEvents> {
    let mut plan = EditEvents { prior: host_event(s, a)?, ..Default::default() };
    if a.get("op").and_then(Json::as_str) != Some("call") {
        return Ok(plan);
    }
    let method = a.get("method").and_then(Json::as_str).unwrap_or("");
    if method == "tables" {
        if let Target::Sheet(si) = target(s, a.get("path").unwrap_or(&Json::Null))? {
            plan.kind = "table";
            plan.target = Some((si, RangeRef::cell(gridcraft_core::CellRef::new(0, 0))));
        }
        return Ok(plan);
    }
    if !matches!(method, "copy" | "cut" | "pastespecial" | "sort" | "insert" | "delete") {
        return Ok(plan);
    }
    let Target::Range(si, r) = target(s, a.get("path").unwrap_or(&Json::Null))? else { return Ok(plan) };
    let p = a.get("args").and_then(Json::as_array).and_then(|a| a.first()).unwrap_or(&Json::Null);
    plan.target = Some((si, r));
    match method {
        "copy" | "cut" => {
            if let Some(destination) = p.get("destination").filter(|v| !v.is_null()) {
                let Target::Range(di, dest) = target(s, destination)? else { return Err(bad("host/sync", "Destination must be a Range")) };
                plan.kind = "paste";
                plan.content = true;
                plan.target = Some((di, dest));
                if method == "cut" {
                    plan.source = Some((si, r));
                }
            }
        }
        "pastespecial" => {
            plan.kind = "paste";
            plan.content = matches!(p.get("paste").and_then(Json::as_i64), Some(-4104 | -4123 | -4163 | 7 | 11 | 12));
            if p.get("paste").and_then(Json::as_i64) == Some(-4104) {
                plan.source = clipboard_source(s);
            }
        }
        "sort" => plan.kind = "sort",
        _ => {
            plan.kind = "structure";
            plan.target = Some((
                si,
                match p.get("shift").and_then(Json::as_i64) {
                    Some(0) => RangeRef::rows(r.start.row, r.end.row),
                    Some(1) => RangeRef::cols(r.start.col, r.end.col),
                    _ => r,
                },
            ));
        }
    };
    Ok(plan)
}
pub(super) fn before_command(s: &Session, id: &str, p: &Json) -> Result<EditEvents> {
    let si = crate::cmd::target_sheet(s, p)?;
    let r = crate::cmd::target_range(s, p)?;
    let mut plan = EditEvents { target: Some((si, r)), ..Default::default() };
    match id {
        "edit.paste" | "edit.pasteSpecial" => {
            plan.kind = "paste";
            let mode = p.get("what").and_then(Json::as_str).unwrap_or("all");
            plan.content = matches!(mode, "all" | "values" | "formulas" | "allExceptBorders" | "formulasAndNumberFormats" | "valuesAndNumberFormats");
            if mode == "all" && p.get("text").is_none() {
                plan.source = clipboard_source(s);
            }
        }
        "data.sort" | "data.sortAscending" | "data.sortDescending" => plan.kind = "sort",
        "home.insertCells" | "home.deleteCells" => {
            plan.kind = "structure";
            plan.target = Some((
                si,
                match p.get("shift").and_then(Json::as_str) {
                    Some("row" | "entireRow") => RangeRef::rows(r.start.row, r.end.row),
                    Some("column" | "entireColumn") => RangeRef::cols(r.start.col, r.end.col),
                    _ => r,
                },
            ));
        }
        _ => {}
    };
    Ok(plan)
}
// Disjoint areas of the exact union of two rectangles, at most five areas.
fn areas(a: RangeRef, b: RangeRef) -> Vec<RangeRef> {
    let Some(i) = a.intersection(&b) else { return vec![a, b] };
    let mut out = vec![b];
    let cell = gridcraft_core::CellRef::new;
    if a.start.row < i.start.row {
        out.push(RangeRef::new(a.start, cell(i.start.row - 1, a.end.col)));
    }
    if a.end.row > i.end.row {
        out.push(RangeRef::new(cell(i.end.row + 1, a.start.col), a.end));
    }
    if a.start.col < i.start.col {
        out.push(RangeRef::new(cell(i.start.row, a.start.col), cell(i.end.row, i.start.col - 1)));
    }
    if a.end.col > i.end.col {
        out.push(RangeRef::new(cell(i.start.row, i.end.col + 1), cell(i.end.row, a.end.col)));
    }
    out
}
pub(super) fn change(s: &Session, si: usize, ranges: &[RangeRef]) -> Result<Json> {
    let first = ranges.first().copied().ok_or_else(|| bad("VBA events", "missing range"))?;
    let bounds = ranges.iter().skip(1).fold(first, |a, b| a.union(b));
    let mut event = descriptor(s, "Change", Some(si), Some(bounds))?;
    if ranges.len() > 1 {
        event["ranges"] = json!(ranges.iter().map(RangeRef::a1).collect::<Vec<_>>());
    }
    Ok(event)
}
impl EditEvents {
    pub(super) fn after(mut self, s: &Session, result: &Json) -> Result<Vec<Json>> {
        let Some((si, r)) = self.target else { return Ok(self.prior) };
        if self.kind == "table" {
            if let Some(areas) = result.get("changed").and_then(Json::as_array) {
                for area in areas.iter().take(16) {
                    let r = area.as_str().and_then(RangeRef::parse).ok_or_else(|| bad("host/sync", "invalid table change range"))?;
                    self.prior.push(change(s, si, &[r])?);
                }
            }
            return Ok(self.prior);
        }
        let changed = match self.kind {
            "paste" if self.content => result.get("pasted").or_else(|| result.get("range")).and_then(Json::as_str).and_then(RangeRef::parse),
            "sort" => result.get("sorted").and_then(Json::as_str).and_then(RangeRef::parse),
            "structure" => Some(r),
            _ => None,
        };
        if let Some(dest) = changed {
            if let Some((ss, source)) = self.source {
                if ss == si {
                    self.prior.push(change(s, si, &areas(source, dest))?);
                    return Ok(self.prior);
                }
                self.prior.push(change(s, ss, &[source])?);
            }
            self.prior.push(change(s, si, &[dest])?);
        }
        Ok(self.prior)
    }
}
