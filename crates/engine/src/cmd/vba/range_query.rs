//! Bounded, non-mutating range queries; selection and active cell stay unchanged.
use super::{CellRef, EngineError, Json, RangeRef, Result, Session, Target, bad, json, quote_sheet, target};
use gridcraft_core::Value;
pub(super) fn address(s: &Session, si: usize, r: RangeRef) -> Result<Json> {
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    Ok(json!(format!("{}!{}", quote_sheet(&sh.name), r.a1())))
}
pub(super) fn find(s: &Session, si: usize, r: RangeRef, p: &Json) -> Result<Json> {
    let what = p.get("what").and_then(Json::as_str).filter(|v| v.len() <= 65_536).ok_or_else(|| bad("host/sync", "invalid search value"))?;
    let read = |key, default| p.get(key).and_then(Json::as_i64).unwrap_or(default);
    let (look, part, order, direction) = (read("lookIn", -4123), read("lookAt", 2), read("searchOrder", 1), read("searchDirection", 1));
    if !matches!(look, -4123 | -4163 | -4144) || !matches!(part, 1 | 2) || !matches!(order, 1 | 2) || !matches!(direction, 1 | 2) {
        return Err(bad("host/sync", "invalid Find option"));
    }
    if r.count() > 1_000_000 {
        return Err(bad("host/sync", "search range exceeds one million cells"));
    }
    let after = match p.get("after").filter(|v| !v.is_null()) {
        Some(path) => match target(s, path)? {
            Target::Range(sheet, at) if sheet == si && at.is_single() && r.contains(at.start) => at.start,
            _ => return Err(bad("host/sync", "After must be one cell in the search range")),
        },
        None => r.start,
    };
    let cols = order == 2;
    let start = if cols {
        u64::from(after.col - r.start.col) * u64::from(r.height()) + u64::from(after.row - r.start.row)
    } else {
        u64::from(after.row - r.start.row) * u64::from(r.width()) + u64::from(after.col - r.start.col)
    };
    let case = p.get("matchCase").and_then(Json::as_bool).unwrap_or(false);
    let needle = if case { what.to_string() } else { what.to_lowercase() };
    let pattern = if part == 1 { needle } else { format!("*{needle}*") };
    let wb = &s.doc()?.wb;
    let sh = wb.sheet(si).ok_or(EngineError::NoDocument)?;
    let mut budget = 16usize << 20;
    for step in 1..=r.count() {
        let i = if direction == 2 { (start + r.count() - step) % r.count() } else { (start + step) % r.count() };
        let at = if cols {
            CellRef::new(r.start.row + (i % u64::from(r.height())) as u32, r.start.col + (i / u64::from(r.height())) as u32)
        } else {
            CellRef::new(r.start.row + (i / u64::from(r.width())) as u32, r.start.col + (i % u64::from(r.width())) as u32)
        };
        let text = if look == -4144 {
            sh.comments.get(&at).map(|c| c.text.clone()).unwrap_or_default()
        } else if look == -4123 {
            sh.cell(at).and_then(|c| c.formula.as_ref()).map(|f| format!("={}", f.text)).unwrap_or_else(|| crate::display::cell_text(wb, sh, at))
        } else {
            crate::display::cell_text(wb, sh, at)
        };
        if text.is_empty() {
            continue;
        }
        if text.len() > 1 << 20 {
            return Err(bad("host/sync", "cell text exceeds Find budget"));
        }
        budget = budget
            .checked_sub(text.len().saturating_mul(3).saturating_add(pattern.len()))
            .ok_or_else(|| bad("host/sync", "Find text budget exceeded"))?;
        let text = if case { text } else { text.to_lowercase() };
        if super::super::edit::wildcard(&text, &pattern) {
            return address(s, si, RangeRef::cell(at));
        }
    }
    Ok(Json::Null)
}
pub(super) fn special(s: &Session, si: usize, mut r: RangeRef, p: &Json) -> Result<Json> {
    let wb = &s.doc()?.wb;
    let sh = wb.sheet(si).ok_or(EngineError::NoDocument)?;
    let ty = p.get("type").and_then(Json::as_i64).ok_or_else(|| bad("host/sync", "missing cell type"))?;
    let mask = p.get("value").and_then(Json::as_i64).unwrap_or(23);
    if !matches!(ty, 2 | 4 | -4123 | -4144 | 11 | 12 | -4172 | -4174) || mask < 1 || mask & !23 != 0 {
        return Err(bad("host/sync", "unsupported SpecialCells option"));
    }
    if ty == 11 {
        return address(s, si, RangeRef::cell(sh.used_range().map(|r| r.end).unwrap_or_default()));
    }
    if r.is_single() && !matches!(ty, -4144 | -4172 | -4174) {
        r = sh.used_range().unwrap_or(r);
    }
    if matches!(ty, 2 | -4123) {
        r = match sh.used_range().and_then(|used| r.intersection(&used)) {
            Some(r) => r,
            None => return Err(bad("host/sync", "No cells were found")),
        };
    }
    if r.count() > 1_000_000 {
        return Err(bad("host/sync", "SpecialCells range exceeds one million cells"));
    }
    let mut cells = Vec::new();
    for at in r.iter() {
        let cell = sh.cell(at);
        let value = sh.value(at);
        let kind = match value {
            Value::Number(_) => 1,
            Value::Text(_) => 2,
            Value::Bool(_) => 4,
            Value::Error(_) => 16,
            _ => 0,
        };
        let selected = match ty {
            2 => cell.is_some_and(|c| c.has_content() && c.formula.is_none() && c.py.is_none()) && mask & kind != 0,
            -4123 => cell.is_some_and(|c| c.formula.is_some()) && mask & kind != 0,
            4 => cell.is_none_or(|c| !c.has_content()) && value.is_empty(),
            -4144 => sh.comments.contains_key(&at),
            12 => !sh.is_row_hidden(at.row) && !sh.cols.get(&at.col).is_some_and(|c| c.hidden),
            -4172 | -4173 => sh.cond_formats.iter().any(|cf| cf.ranges.iter().any(|r| r.contains(at))),
            -4174 | -4175 => sh.validations.iter().any(|dv| dv.ranges.iter().any(|r| r.contains(at))),
            _ => false,
        };
        if selected {
            cells.push(at);
        }
    }
    if cells.is_empty() {
        return Err(bad("host/sync", "No cells were found"));
    }
    let mut ranges: Vec<RangeRef> = Vec::new();
    for at in cells {
        if let Some(last) = ranges.last_mut()
            && last.start.row == at.row
            && last.end.col.checked_add(1) == Some(at.col)
        {
            last.end = at;
        } else {
            ranges.push(RangeRef::cell(at));
        }
    }
    let mut vertical: std::collections::BTreeMap<(u32, u32), usize> = Default::default();
    let mut areas: Vec<RangeRef> = Vec::new();
    for span in ranges {
        let key = (span.start.col, span.end.col);
        if let Some(area) = vertical.get(&key).and_then(|i| areas.get_mut(*i))
            && area.end.row + 1 == span.start.row
        {
            area.end = span.end;
            continue;
        }
        vertical.insert(key, areas.len());
        areas.push(span);
        if areas.len() > 65_536 {
            return Err(bad("host/sync", "too many SpecialCells areas"));
        }
    }
    areas.iter().map(|r| address(s, si, *r)).collect::<Result<Vec<_>>>().map(Json::Array)
}
pub(super) fn size(s: &Session, si: usize, r: RangeRef, p: &str) -> Result<Json> {
    let sh = s.doc()?.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    let rows = matches!(p, "rowheight" | "height");
    let (a, b) = if rows { (r.start.row, r.end.row) } else { (r.start.col, r.end.col) };
    let mut first: Option<f64> = None;
    let mut total = 0.0;
    for i in a..=b {
        let px = if rows { sh.row_height(i) } else { sh.col_width(i) } as f64;
        let n = if rows {
            px * 0.75
        } else if px < 12.0 {
            px / 12.0
        } else {
            (px - 5.0) / 7.0
        };
        if matches!(p, "rowheight" | "columnwidth") && first.is_some_and(|f| (f - n).abs() > 1e-6) {
            return Ok(Json::Null);
        }
        if first.is_none() {
            first = Some(n);
        }
        total += px * 0.75;
    }
    Ok(json!(if matches!(p, "height" | "width") { total } else { first.unwrap_or(0.0) }))
}
