use super::selection::{select_region, selection_set};
use super::{CellRef, EngineError, Json, RangeRef, Result, Session, Value, bad, bool_param, coalesce, json, split_sheet, str_param};

mod differences;

use differences::{Line, select_differences};

/// How many references the Go To dialog keeps for going back to.
pub(super) const GO_TO_RECENT: usize = 10;

/// The most areas one Go To selects.
pub(super) const GO_TO_MAX_AREAS: usize = 2000;

/// How deep a name that refers to other names is followed.
const GO_TO_NAME_DEPTH: usize = 8;

pub(in super::super) fn go_to(s: &mut Session, p: &Json) -> Result<Json> {
    if bool_param(p, "list") == Some(true) {
        let d = s.doc()?;
        return Ok(json!({"names": go_to_names(&d.wb, d.wb.active_sheet()), "recent": d.go_to_recent}));
    }
    let Some(reference) = str_param(p, "reference").or_else(|| str_param(p, "range")) else { return Err(bad("edit.goTo", "missing `reference`")) };
    let d = s.doc()?;
    let active_sheet = d.wb.active_sheet();
    let mut names = Resolver::new(&d.wb);
    let mut target: Option<usize> = None;
    let mut areas: Vec<RangeRef> = Vec::new();
    let mut named = false;
    let mut qualified_sheet = false;
    for part in reference_parts(reference) {
        let mut found = Vec::new();
        let Some((sheet, _, by_name)) = names.target(active_sheet, part, 0, Some(&mut found)) else {
            return Err(EngineError::Other("Reference isn't valid.".into()));
        };
        // One selection holds the areas of one sheet.
        if target.is_some_and(|t| t != sheet) {
            return Err(EngineError::Other("Reference isn't valid.".into()));
        }
        target = Some(sheet);
        named |= by_name;
        qualified_sheet = qualified_sheet || split_sheet(part).0.is_some();
        areas.extend(found);
        if areas.len() > GO_TO_MAX_AREAS {
            return Err(EngineError::Other(format!("Go To selects at most {GO_TO_MAX_AREAS} areas.")));
        }
    }
    let Some(sheet) = target else { return Err(EngineError::Other("Reference isn't valid.".into())) };
    let range = areas.iter().map(RangeRef::a1).collect::<Vec<_>>().join(",");
    let mut selection = json!({"range": range});
    if qualified_sheet || sheet != active_sheet {
        selection["sheet"] = json!(sheet);
    }
    let out = selection_set(s, &selection)?;
    if bool_param(p, "record") == Some(true) && !named {
        let d = s.doc_mut()?;
        let prefix = gridcraft_core::quote_sheet(&d.wb.sheet(sheet).map(|sh| sh.name.clone()).unwrap_or_default());
        let entry = areas.iter().map(|r| format!("{prefix}!{}", r.a1())).collect::<Vec<_>>().join(",");
        d.go_to_recent.retain(|r| !r.eq_ignore_ascii_case(&entry));
        d.go_to_recent.insert(0, entry);
        d.go_to_recent.truncate(GO_TO_RECENT);
    }
    Ok(out)
}

/// The parts of a Go To reference, split at the commas outside quoted sheet names and
/// parentheses: `Price, Type` or `B14:C22,F19:G30`. The parts are read one at a time, so a caller
/// that stops at an invalid part or at `GO_TO_MAX_AREAS` does not split the rest of the text.
pub(super) fn reference_parts(text: &str) -> impl Iterator<Item = &str> {
    let (mut depth, mut quoted, mut start, mut done) = (0usize, false, 0, false);
    let mut chars = text.char_indices();
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        for (i, c) in chars.by_ref() {
            match c {
                '\'' => quoted = !quoted,
                '(' if !quoted => depth += 1,
                ')' if !quoted => depth = depth.saturating_sub(1),
                ',' if !quoted && depth == 0 => {
                    let part = text.get(start..i).unwrap_or("").trim();
                    start = i + 1;
                    return Some(part);
                }
                _ => {}
            }
        }
        done = true;
        Some(text.get(start..).unwrap_or("").trim())
    })
}

/// Resolves Go To references against one workbook. Defined names are found through an index
/// built once, and whether a name refers to a reference is remembered: listing the names of a
/// workbook full of names that alias other names would otherwise scan every name for every alias
/// of every name.
struct Resolver<'a> {
    wb: &'a gridcraft_model::Workbook,
    /// Indexes into `wb.names` by scope and folded name, in workbook order.
    by_name: std::collections::HashMap<(Option<usize>, String), Vec<usize>>,
    /// [`Resolver::name_areas`] without areas, by name index, sheet and depth: the target sheet
    /// and the number of areas.
    memo: std::collections::HashMap<(usize, usize, usize), Option<(usize, usize)>>,
}

impl<'a> Resolver<'a> {
    fn new(wb: &'a gridcraft_model::Workbook) -> Self {
        let mut by_name: std::collections::HashMap<(Option<usize>, String), Vec<usize>> = std::collections::HashMap::new();
        for (i, n) in wb.names.iter().enumerate() {
            by_name.entry((n.scope, gridcraft_formula::fold_name(&n.name))).or_default().push(i);
        }
        Self { wb, by_name, memo: std::collections::HashMap::new() }
    }

    /// The first name of scope `scope` that `same` accepts, as a scan of `wb.names` finds it.
    /// Names `same` accepts fold alike, so only that bucket is checked.
    fn find(&self, scope: Option<usize>, body: &str, same: impl Fn(&str, &str) -> bool) -> Option<usize> {
        self.by_name
            .get(&(scope, gridcraft_formula::fold_name(body)))?
            .iter()
            .copied()
            .find(|&i| self.wb.names.get(i).is_some_and(|n| same(&n.name, body)))
    }

    /// Where one part of a Go To reference points, seen from sheet `sheet`: the sheet, how many
    /// areas (appended to `areas` when given), and whether a defined name or a table gave them.
    /// `Sheet2!Name` is the name scoped to Sheet2. A name counts when what it refers to is a
    /// reference; a constant or a formula is not one.
    fn target(&mut self, sheet: usize, part: &str, depth: usize, areas: Option<&mut Vec<RangeRef>>) -> Option<(usize, usize, bool)> {
        let wb = self.wb;
        if part.is_empty() || depth > GO_TO_NAME_DEPTH {
            return None;
        }
        let (prefix, body) = split_sheet(part);
        let on = match &prefix {
            Some(n) => wb.sheet_index(n)?,
            None => sheet,
        };
        if let Some(r) = RangeRef::parse(&body.replace('$', "")) {
            if let Some(a) = areas {
                a.push(r);
            }
            return Some((on, 1, false));
        }
        // As `Workbook::name`: the sheet's own name, else the workbook's.
        let name = match prefix {
            Some(_) => self.find(Some(on), body, gridcraft_formula::same_name),
            None => self.find(Some(sheet), body, str::eq_ignore_ascii_case).or_else(|| self.find(None, body, str::eq_ignore_ascii_case)),
        };
        if let Some(i) = name {
            return self.name_areas(i, sheet, depth, areas).map(|(t, n)| (t, n, true));
        }
        if prefix.is_none()
            && let Some((si, ti)) = wb.table(body)
        {
            // As in Excel, a table's name stands for its data, without the header and totals rows.
            let t = wb.sheet(si)?.tables.get(ti)?;
            if let Some(a) = areas {
                a.push(t.data_range().unwrap_or(t.range));
            }
            return Some((si, 1, true));
        }
        None
    }

    /// The sheet and number of areas defined name `wb.names[i]` refers to, seen from sheet
    /// `sheet`, when that is a reference; the areas are appended to `areas` when given.
    fn name_areas(&mut self, i: usize, sheet: usize, depth: usize, mut areas: Option<&mut Vec<RangeRef>>) -> Option<(usize, usize)> {
        let key = (i, sheet, depth);
        if areas.is_none()
            && let Some(known) = self.memo.get(&key)
        {
            return *known;
        }
        let out = self.name_areas_uncached(i, sheet, depth, areas.as_deref_mut());
        if areas.is_none() {
            self.memo.insert(key, out);
        }
        out
    }

    fn name_areas_uncached(&mut self, i: usize, sheet: usize, depth: usize, mut areas: Option<&mut Vec<RangeRef>>) -> Option<(usize, usize)> {
        let n = self.wb.names.get(i)?;
        let from = n.scope.unwrap_or(sheet);
        let formula = n.formula.trim().trim_start_matches('=');
        let mut target: Option<usize> = None;
        let mut count = 0usize;
        for p in reference_parts(formula) {
            let (s, found, _) = self.target(from, p, depth + 1, areas.as_deref_mut())?;
            if target.is_some_and(|t| t != s) {
                return None;
            }
            target = Some(s);
            count += found;
            if count > GO_TO_MAX_AREAS {
                return None;
            }
        }
        target.map(|t| (t, count))
    }
}

/// The names the Go To dialog lists, seen from sheet `sheet`: the named ranges of the workbook and
/// of every sheet, in alphabetical order. A name scoped to another sheet is written `Sheet2!Name`,
/// and the active sheet's own name hides the workbook name it shares. Hidden names and names that
/// do not refer to a range are left out.
pub fn go_to_names(wb: &gridcraft_model::Workbook, sheet: usize) -> Vec<String> {
    let own: std::collections::HashSet<String> =
        wb.names.iter().filter(|n| n.scope == Some(sheet)).map(|n| gridcraft_formula::fold_name(&n.name)).collect();
    let mut names = Resolver::new(wb);
    let mut out: Vec<String> = wb
        .names
        .iter()
        .enumerate()
        .filter(|(i, n)| !n.hidden && names.name_areas(*i, sheet, 0, None).is_some())
        .filter_map(|(_, n)| match n.scope {
            None if own.contains(&gridcraft_formula::fold_name(&n.name)) => None,
            None => Some(n.name.clone()),
            Some(s) if s == sheet => Some(n.name.clone()),
            Some(s) => Some(format!("{}!{}", gridcraft_core::quote_sheet(&wb.sheet(s)?.name), n.name)),
        })
        .collect();
    out.sort_by_cached_key(|n| gridcraft_formula::fold_name(n));
    out.dedup_by(|a, b| gridcraft_formula::same_name(a, b));
    out
}

/// The most cells one Go To Special looks at.
const MAX_SPECIAL_CELLS: u64 = 4_000_000;

const SPECIAL_NUMBERS: u8 = 1;
const SPECIAL_TEXT: u8 = 2;
const SPECIAL_LOGICALS: u8 = 4;
const SPECIAL_ERRORS: u8 = 8;
const SPECIAL_ALL: u8 = SPECIAL_NUMBERS | SPECIAL_TEXT | SPECIAL_LOGICALS | SPECIAL_ERRORS;

fn special_value_types(kind: &str, value_types: Option<&Json>) -> Result<Option<u8>> {
    let Some(value_types) = value_types.filter(|v| !v.is_null()) else { return Ok(None) };
    if !matches!(kind, "constants" | "formulas") {
        return Err(bad("edit.goToSpecial", "valueTypes applies only to constants or formulas"));
    }
    let types = value_types.as_array().ok_or_else(|| bad("edit.goToSpecial", "valueTypes must be an array"))?;
    let mut filter = 0;
    for value_type in types {
        filter |= match value_type.as_str() {
            Some("numbers") => SPECIAL_NUMBERS,
            Some("text") => SPECIAL_TEXT,
            Some("logicals") => SPECIAL_LOGICALS,
            Some("errors") => SPECIAL_ERRORS,
            _ => return Err(bad("edit.goToSpecial", "valueTypes entries must be numbers, text, logicals or errors")),
        };
    }
    // An all-types selection includes formula results that have no value-type bit.
    Ok((filter != SPECIAL_ALL).then_some(filter))
}

fn special_value_type(value: &Value) -> u8 {
    match value {
        Value::Number(_) => SPECIAL_NUMBERS,
        Value::Text(_) => SPECIAL_TEXT,
        Value::Bool(_) => SPECIAL_LOGICALS,
        Value::Error(_) => SPECIAL_ERRORS,
        Value::Empty | Value::Array(_) => 0,
    }
}

fn select_current_array(s: &mut Session) -> Result<Json> {
    let d = s.doc()?;
    let sheet = d.wb.active().ok_or(EngineError::NoDocument)?;
    let active = d.selection.active;
    // An overlapping formula can retain its declared range even when it failed to fill it.
    // Follow the calculated spill owner when the active cell has no stored value of its own.
    let anchor = if sheet.cell(active).is_some_and(|cell| cell.formula.is_some() || !cell.value.is_empty()) {
        active
    } else {
        sheet.spill_anchor(active).unwrap_or(active)
    };
    let range = sheet
        .cell(anchor)
        .and_then(|cell| cell.formula.as_ref()?.array)
        .filter(|range| {
            range.start == anchor && range.contains(active) && (range.start == range.end || sheet.spill_ranges.get(&anchor) == Some(range))
        })
        .ok_or_else(|| EngineError::Other("No cells were found.".into()))?;
    selection_set(s, &json!({"range": range.a1(), "active": active.a1()}))
}

pub(super) fn go_to_special(s: &mut Session, p: &Json) -> Result<Json> {
    let kind = str_param(p, "kind").unwrap_or("blanks");
    if kind == "currentArray" {
        return select_current_array(s);
    }
    let value_filter = special_value_types(kind, p.get("valueTypes"))?;
    let d = s.doc()?;
    let Some(sheet) = d.wb.active() else { return Err(EngineError::NoDocument) };
    let scope = if d.selection.is_single_cell() { sheet.used_range().unwrap_or(RangeRef::cell(d.selection.active)) } else { d.selection.bounds() };
    if kind == "lastCell" {
        let c = sheet.used_range().map(|r| r.end).unwrap_or_default();
        return selection_set(s, &json!({"cell": c.a1()}));
    }
    if kind == "currentRegion" {
        return select_region(s, &json!({}));
    }
    match kind {
        "rowDifferences" => return select_differences(s, Line::Row),
        "columnDifferences" => return select_differences(s, Line::Column),
        _ => {}
    }
    let mut hits: Vec<CellRef> = Vec::new();
    if scope.count() > MAX_SPECIAL_CELLS {
        return Err(bad("edit.goToSpecial", "range too large"));
    }
    for c in scope.iter() {
        let cell = sheet.cell(c);
        let v = sheet.value(c);
        let ok = match kind {
            "blanks" => v.is_empty(),
            "constants" => cell.is_some_and(|x| x.formula.is_none() && x.py.is_none() && !x.value.is_empty()),
            "formulas" => cell.is_some_and(|x| x.formula.is_some() || x.py.is_some()),
            "comments" | "notes" => sheet.comments.contains_key(&c),
            "errors" => v.is_error(),
            "numbers" => v.is_number(),
            "text" => v.is_text(),
            "visible" => !sheet.is_row_hidden(c.row) && !sheet.is_col_hidden(c.col),
            "conditionalFormats" => sheet.cond_formats.iter().any(|cf| cf.ranges.iter().any(|r| r.contains(c))),
            "dataValidation" => sheet.validations.iter().any(|dv| dv.ranges.iter().any(|r| r.contains(c))),
            _ => return Err(bad("edit.goToSpecial", format!("unknown kind `{kind}`"))),
        };
        if ok && value_filter.is_none_or(|filter| filter & special_value_type(&v) != 0) {
            hits.push(c);
        }
    }
    select_cells(s, &hits)
}

/// Selects the found cells, the first one active.
fn select_cells(s: &mut Session, hits: &[CellRef]) -> Result<Json> {
    let Some(&first) = hits.first() else { return Err(EngineError::Other("No cells were found.".into())) };
    let ranges = coalesce(hits);
    let d = s.doc_mut()?;
    // Past the limit on areas the first cell may be in one that is left out.
    let active = if ranges.iter().any(|r| r.contains(first)) { first } else { ranges.first().map_or(first, |r| r.start) };
    d.selection = crate::Selection { active, anchor: active, ranges };
    Ok(json!({"selection": d.selection.a1(), "count": hits.len()}))
}
