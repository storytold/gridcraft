use super::create::pivot_json;
use super::params::{area_param, func_param, position_param, show_as_param};
use super::{
    Json, PivotCalcField, PivotDateGroup, PivotField, PivotFilter, PivotFunc, PivotShowAs, PivotTable, PivotValue, PivotValueOrigin, Result, Session,
    Workbook, bad, bool_param, edit, find_pivot, json, ok, other, pv, str_param, u32_param,
};
use gridcraft_xlsx::PivotConflict;

// ---------------------------------------------------------------- layout editing (pure)

pub(super) fn in_axes(pt: &PivotTable, field: &str) -> bool {
    pt.rows.iter().chain(pt.columns.iter()).any(|f| f.source_col.eq_ignore_ascii_case(field))
}

/// The name `field` has in the PivotTable (a field keeps the spaces of its source header, `Region `):
/// the stored name equal to it ignoring case, else the one equal to it without its outer spaces
/// when exactly one is; `field` itself when none is. Only the names in `area` count (`rows`,
/// `columns`, `axes` for both, `values` for value fields and their captions, `filters`, or `any`),
/// so a value caption can't stand in for an axis field of the same trimmed name.
pub(super) fn stored_name(pt: &PivotTable, field: &str, area: &str) -> String {
    let mut names: Vec<&str> = vec![];
    if matches!(area, "rows" | "axes" | "any") {
        names.extend(pt.rows.iter().map(|f| f.source_col.as_str()));
    }
    if matches!(area, "columns" | "axes" | "any") {
        names.extend(pt.columns.iter().map(|f| f.source_col.as_str()));
    }
    if matches!(area, "filters" | "any") {
        names.extend(pt.filters.iter().map(|f| f.source_col.as_str()));
    }
    if matches!(area, "values" | "any") {
        for v in &pt.values {
            names.push(&v.source_col);
            names.push(&v.name);
        }
    }
    if let Some(n) = names.iter().find(|n| n.eq_ignore_ascii_case(field)) {
        return n.to_string();
    }
    let key = field.trim().to_lowercase();
    let mut found: Vec<&str> = names.iter().copied().filter(|n| n.trim().to_lowercase() == key).collect();
    found.sort_by_key(|n| n.to_lowercase());
    found.dedup_by_key(|n| n.to_lowercase());
    match found.as_slice() {
        [one] => one.to_string(),
        _ => field.to_string(),
    }
}

/// Name of the Σ Values pseudo-field (where the value fields sit when there are two or more).
const VALUES_FIELD: &str = "Σ Values";

/// Whether `field` names Σ Values: `Σ Values`, or `Values` unless a source field has that name.
fn is_values_field(src: &pv::Source, field: &str) -> bool {
    let f = field.trim();
    f == VALUES_FIELD || (f.eq_ignore_ascii_case("values") && src.col(f).is_none())
}

/// Keeps Σ Values in place after a field left (`inserted` false) or arrived at index `i` of
/// Rows (`rows`) or Columns.
pub(super) fn shift_values(pt: &mut PivotTable, rows: bool, i: usize, inserted: bool) {
    if pt.values_on_rows != rows {
        return;
    }
    let Some(p) = pt.values_position else { return };
    // Σ Values stays just ahead of the field it preceded.
    let p = match inserted {
        true if i <= p => p + 1,
        false if i < p => p - 1,
        _ => p,
    };
    let n = if rows { pt.rows.len() } else { pt.columns.len() };
    pt.values_position = (p < n).then_some(p);
}

/// Takes `field` out of Rows and Columns (Σ Values keeps its place); returns its first entry.
fn take_from_axes(pt: &mut PivotTable, field: &str) -> Option<PivotField> {
    let mut first = None;
    for rows in [true, false] {
        loop {
            let list = if rows { &mut pt.rows } else { &mut pt.columns };
            let Some(i) = list.iter().position(|f| f.source_col.eq_ignore_ascii_case(field)) else { break };
            let f = list.remove(i);
            shift_values(pt, rows, i, false);
            first.get_or_insert(f);
        }
    }
    first
}

/// Inserts `f` into Rows (`rows`) or Columns at `position` (default: the end).
fn insert_axis_field(pt: &mut PivotTable, rows: bool, f: PivotField, position: Option<usize>) {
    let list = if rows { &mut pt.rows } else { &mut pt.columns };
    let at = position.unwrap_or(list.len()).min(list.len());
    list.insert(at, f);
    shift_values(pt, rows, at, true);
}

/// Moves Σ Values between Rows and Columns, or within Rows, to `position` (default: the end).
/// In Columns it always comes after the last column field: the column layout doesn't place it
/// anywhere else yet.
fn move_values_field(cmd: &str, pt: &mut PivotTable, from: &str, to: &str, position: Option<usize>) -> Result<Json> {
    let current = if pt.values_on_rows { "rows" } else { "columns" };
    if from != current {
        return Err(bad(cmd, format!("`{VALUES_FIELD}` isn't in the {from} area")));
    }
    if !matches!(to, "rows" | "columns") {
        return Err(other("The field you are moving cannot be placed in that PivotTable area."));
    }
    pt.values_on_rows = to == "rows";
    pt.values_position = position.filter(|p| pt.values_on_rows && *p < pt.rows.len());
    Ok(json!({"field": VALUES_FIELD, "to": to}))
}

/// The canonical source field name for `field`.
pub(super) fn canonical(cmd: &str, src: &pv::Source, field: &str) -> Result<String> {
    src.col(field).and_then(|c| src.headers.get(c).cloned()).ok_or_else(|| bad(cmd, format!("no field `{field}` in the source data")))
}

/// The names by which XLSX reopens the source columns.
pub(super) fn source_cache_names(wb: &Workbook, src: &pv::Source) -> Vec<String> {
    wb.sheet(src.sheet).map(|sheet| gridcraft_xlsx::source_cache_headers(sheet, src.range).collect()).unwrap_or_default()
}

/// The name to store for a source column: its cache name if that finds the same column here,
/// otherwise the displayed header.
pub(super) fn stable_source_name<'a>(src: &'a pv::Source, cache_names: &'a [String], column: usize) -> Option<&'a String> {
    cache_names.get(column).filter(|name| src.col(name) == Some(column)).or_else(|| src.headers.get(column))
}

/// The name a new role stores: the stable name, unless existing native roles use only the displayed
/// header. The presence of a calculated formula does not change this choice.
pub(super) fn new_role_source_name<'a>(pt: &PivotTable, src: &'a pv::Source, cache_names: &'a [String], column: usize) -> Option<&'a String> {
    let stable = stable_source_name(src, cache_names, column)?;
    let display = src.headers.get(column).filter(|name| src.col(name) == Some(column));
    display.filter(|name| role_uses(pt, name) && !role_uses(pt, stable)).or(Some(stable))
}

/// The stored names of all source roles.
fn native_roles(pt: &PivotTable) -> impl Iterator<Item = &String> {
    let axes = pt.rows.iter().chain(&pt.columns).map(|f| &f.source_col);
    let filters = pt.filters.iter().map(|f| &f.source_col);
    let values = pt.values.iter().filter(|v| v.origin != PivotValueOrigin::Calculated).map(|v| &v.source_col);
    axes.chain(filters).chain(values)
}

/// Whether a source role is stored under exactly this name (ignoring case).
fn role_uses(pt: &PivotTable, wanted: &str) -> bool {
    native_roles(pt).any(|name| name.eq_ignore_ascii_case(wanted))
}

/// Whether the role stored as `name` was proven, when selected, to be this column with this header.
fn has_alias_proof(pt: &PivotTable, src: &pv::Source, column: usize, name: &str) -> bool {
    pt.alias_proofs.get(&name.to_ascii_lowercase()).is_some_and(|(c, display)| *c == column && src.headers.get(column) == Some(display))
}

/// Call before adding a role that stores `name` for `column`. If it is the first role of the
/// column and the cells prove its raw name, moves the quoted tokens of that column to the name
/// and records the proof. A role that already resolves to the column proves nothing.
pub(super) fn prepare_new_role(pt: &mut PivotTable, src: &pv::Source, wb: &Workbook, cache_names: &[String], column: usize, name: &str) {
    // The proof of a removed role must not pass to a later one.
    let active: Vec<String> = native_roles(pt).map(|n| n.to_ascii_lowercase()).collect();
    let selected = name.to_ascii_lowercase();
    pt.alias_proofs.retain(|key, (offset, display)| {
        active.contains(key)
            || (active.iter().any(|name| name.eq_ignore_ascii_case(display))
                && (key != &selected
                    || (*offset == column
                        && src.headers.get(*offset) == Some(display)
                        && cache_names.get(*offset).is_some_and(|name| name.eq_ignore_ascii_case(key)))))
    });
    if role_uses(pt, name) || native_roles(pt).any(|n| src.col(n) == Some(column)) {
        return;
    }
    let Some(display) = src.headers.get(column) else { return };
    if !is_proven_raw_name(&src.headers, &source_raw_headers(wb, src), cache_names, column, name) {
        return;
    }
    normalize_formulas(pt, src, column, name);
    pt.alias_proofs.insert(name.to_ascii_lowercase(), (column, display.clone()));
}

/// Records the proven raw names of the current roles again, after an approved source change.
pub(super) fn rebuild_alias_proofs(pt: &mut PivotTable, src: &pv::Source, wb: &Workbook, cache_names: &[String]) {
    let raw = source_raw_headers(wb, src);
    let proofs = native_roles(pt)
        .filter_map(|name| {
            let column = src.col(name)?;
            let display = src.headers.get(column)?;
            is_proven_raw_name(&src.headers, &raw, cache_names, column, name).then(|| (name.to_ascii_lowercase(), (column, display.clone())))
        })
        .collect();
    pt.alias_proofs = proofs;
}

/// Rewrites the quoted displayed header of `column` to its proven `name` in all formulas, or in
/// none if a binding would change.
fn normalize_formulas(pt: &mut PivotTable, src: &pv::Source, column: usize, name: &str) {
    let set = crate::pivot_calc::CalcSet::new(pt, &src.headers);
    let mut copy = pt.clone();
    let mut changed = Vec::new();
    for (i, field) in copy.calculated_fields.iter_mut().enumerate() {
        let renamed = |header: &str| (src.col(header) == Some(column)).then_some(name);
        if let Some(text) = set.rename_quoted_columns(i, &field.formula, &src.headers, renamed, |_, _| false) {
            field.formula = text;
            changed.push(i);
        }
    }
    if !changed.is_empty() && keeps_bindings(&copy, src, &set, &changed) {
        pt.calculated_fields = copy.calculated_fields;
    }
}

/// Whether the `changed` formulas of `copy` compile and all bindings are the same as in `set`.
fn keeps_bindings(copy: &PivotTable, src: &pv::Source, set: &crate::pivot_calc::CalcSet, changed: &[usize]) -> bool {
    let next = crate::pivot_calc::CalcSet::new(copy, &src.headers);
    changed.iter().all(|&i| next.error(i).is_none() && !next.is_cyclic(i)) && set.changed_binding(&next, |a, b| a == b).is_none()
}

/// The XLSX label of a raw text or number header; `None` for any other type.
fn raw_header_text(value: &gridcraft_core::Value) -> Option<String> {
    match value {
        gridcraft_core::Value::Text(t) => Some(t.to_string()),
        gridcraft_core::Value::Number(n) => Some(gridcraft_core::number_to_text(*n)),
        _ => None,
    }
}

/// Whether `name` is proven to be the raw spelling of the displayed header of `column`: the cell
/// holds that text, no other header cell does, XLSX uses it without a suffix, and both spellings
/// find only this column among the displayed and the cache names.
fn is_proven_raw_name(headers: &[String], raw: &[Option<String>], cache_names: &[String], column: usize, name: &str) -> bool {
    let (Some(display), Some(Some(text))) = (headers.get(column), raw.get(column)) else {
        return false;
    };
    let key = text.to_lowercase();
    name.eq_ignore_ascii_case(text)
        && !display.eq_ignore_ascii_case(text)
        && cache_names.get(column) == Some(text)
        && raw.iter().flatten().filter(|t| t.to_lowercase() == key).count() == 1
        && [headers, cache_names].iter().all(|names| [display, text].iter().all(|n| pv::source_header_col(names, n) == Some(column)))
}

/// The raw header texts of the source columns, in column order.
pub(super) fn source_raw_headers(wb: &Workbook, src: &pv::Source) -> Vec<Option<String>> {
    let Some(sheet) = wb.sheet(src.sheet) else { return Vec::new() };
    (src.range.start.col..=src.range.end.col)
        .map(|col| {
            let mut at = src.range.start;
            at.col = col;
            raw_header_text(&sheet.value(at).scalar())
        })
        .collect()
}

/// The text to store for the just edited formula `i` of `set`: each quoted displayed header takes
/// the name a new role would store, if the current cells prove that it is the same column. A later
/// header edit would destroy that proof. `None` keeps the text as written.
fn stable_formula(pt: &PivotTable, src: &pv::Source, wb: &Workbook, set: &crate::pivot_calc::CalcSet, i: usize, formula: &str) -> Option<String> {
    if !formula.contains('\'') {
        return None;
    }
    let cache_names = source_cache_names(wb, src);
    let raw = source_raw_headers(wb, src);
    let text = set.rename_quoted_columns(
        i,
        formula,
        &src.headers,
        |header| {
            let column = src.col(header)?;
            new_role_source_name(pt, src, &cache_names, column)
                .filter(|name| is_proven_raw_name(&src.headers, &raw, &cache_names, column, name))
                // An existing role can be left from another column: only its recorded proof counts.
                .filter(|name| !role_uses(pt, name) || has_alias_proof(pt, src, column, name))
                .map(|name| name.as_str())
        },
        |_, _| false,
    )?;
    // Accept the new text only if it compiles to the same bindings.
    let mut copy = pt.clone();
    copy.calculated_fields.get_mut(i)?.formula = text.clone();
    keeps_bindings(&copy, src, set, &[i]).then_some(text)
}

/// The filter name when moving a value: its stored name, or the only matching page filter's
/// spelling. An existing axis with the stored name keeps it.
fn destination_filter_name(pt: &PivotTable, src: &pv::Source, name: &str) -> String {
    let column = src.col(name);
    if column.is_none() || in_axes(pt, name) {
        return name.to_string();
    }
    let names: Vec<&String> = pt.filters.iter().map(|f| &f.source_col).filter(|n| src.col(n) == column && !in_axes(pt, n)).collect();
    if names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
        return name.to_string();
    }
    match names.split_first() {
        Some((first, rest)) if rest.iter().all(|n| n.eq_ignore_ascii_case(first)) => first.to_string(),
        _ => name.to_string(),
    }
}

/// The calculated field named `field`, if any.
fn calc_field<'a>(pt: &'a PivotTable, field: &str) -> Option<&'a PivotCalcField> {
    pt.calculated_fields.iter().find(|c| c.name.eq_ignore_ascii_case(field.trim()))
}

/// The canonical name of a source or calculated field.
fn canonical_any(cmd: &str, pt: &PivotTable, src: &pv::Source, field: &str) -> Result<String> {
    match calc_field(pt, field) {
        Some(c) if src.col(field).is_none() => Ok(c.name.clone()),
        _ => canonical(cmd, src, field),
    }
}

fn unique_value_name(pt: &PivotTable, base: &str, except: Option<usize>) -> String {
    let taken = |n: &str| pt.values.iter().enumerate().any(|(i, v)| Some(i) != except && v.name.eq_ignore_ascii_case(n));
    if !taken(base) {
        return base.to_string();
    }
    (2..10_000).map(|k| format!("{base}{k}")).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
}

fn auto_name(f: PivotFunc, field: &str) -> String {
    format!("{} of {field}", pv::func_caption(f))
}

/// A calculated field is evaluated on the report's totals, not per source record, so there is
/// no set of values to count the distinct members of.
const NO_CALC_DISTINCT: &str = "A calculated field can't use Distinct Count.";

/// Adds `field` to an area (moving it out of the other axis areas).
pub(super) struct AreaPlacement<'a> {
    pub cmd: &'a str,
    pub field: &'a str,
    pub area: &'a str,
    pub func: Option<PivotFunc>,
    pub name: Option<&'a str>,
    pub position: Option<usize>,
}

pub(super) fn add_to_area(pt: &mut PivotTable, src: &pv::Source, placement: AreaPlacement<'_>) -> Result<()> {
    add_to_area_as(pt, src, placement, None)
}

/// Keeps the selected display name and records any proven name the role takes on reopening XLSX.
pub(super) fn add_initial_role(
    pt: &mut PivotTable,
    src: &pv::Source,
    raw: &[Option<String>],
    cache: &[String],
    placement: AreaPlacement<'_>,
) -> Result<String> {
    let display = canonical(placement.cmd, src, placement.field)?;
    let alias = src.col(placement.field).and_then(|col| {
        let name = cache.get(col)?;
        is_proven_raw_name(&src.headers, raw, cache, col, name).then_some((col, name.as_str()))
    });
    add_to_area_as(pt, src, placement, Some(&display))?;
    if let Some((col, name)) = alias {
        pt.alias_proofs.insert(name.to_ascii_lowercase(), (col, display.clone()));
    }
    Ok(display)
}

/// Like [`add_to_area`], but a source field is matched and stored in every area as `role_source`.
fn add_to_area_as(pt: &mut PivotTable, src: &pv::Source, placement: AreaPlacement<'_>, role_source: Option<&str>) -> Result<()> {
    let AreaPlacement { cmd, field, area, func, name, position } = placement;
    let is_calc = src.col(field).is_none() && calc_field(pt, field).is_some();
    if is_calc && area != "values" {
        return Err(other("A calculated field can only be placed in the Values area."));
    }
    let field = canonical_any(cmd, pt, src, field)?;
    let source = role_source.filter(|_| !is_calc).unwrap_or(&field).to_string();
    match area {
        "rows" | "columns" => {
            if pt.rows.len() + pt.columns.len() >= pv::MAX_AXIS_FIELDS && !in_axes(pt, &source) {
                return Err(other(format!("A PivotTable can have at most {} row and column fields.", pv::MAX_AXIS_FIELDS)));
            }
            let existing = take_from_axes(pt, &source).unwrap_or_else(|| PivotField { source_col: source.clone(), ..Default::default() });
            // A report filter that selects nothing in particular goes away; a selection stays
            // as the field's hidden items.
            pt.filters.retain(|f| !(f.source_col.eq_ignore_ascii_case(&source) && f.selected.is_none()));
            insert_axis_field(pt, area == "rows", existing, position);
        }
        "values" => {
            if pt.values.len() >= pv::MAX_VALUE_FIELDS {
                return Err(other(format!("A PivotTable can have at most {} value fields.", pv::MAX_VALUE_FIELDS)));
            }
            let numeric = is_calc || src.col(&field).and_then(|c| src.numeric.get(c).copied()).unwrap_or(false);
            let f = func.unwrap_or(if numeric { PivotFunc::Sum } else { PivotFunc::Count });
            if is_calc && f == PivotFunc::DistinctCount {
                return Err(other(NO_CALC_DISTINCT));
            }
            let base = match name {
                Some(n) if !n.trim().is_empty() => {
                    if src.col(n).is_some() {
                        return Err(other("PivotTable field name already exists."));
                    }
                    n.to_string()
                }
                _ => auto_name(f, &field),
            };
            let nm = unique_value_name(pt, &base, None);
            let origin = if is_calc { PivotValueOrigin::Calculated } else { PivotValueOrigin::Source };
            let v = PivotValue { source_col: source, origin, func: f, name: nm, show_as: PivotShowAs::Normal, number_format: None };
            let at = position.unwrap_or(pt.values.len()).min(pt.values.len());
            pt.values.insert(at, v);
        }
        _ => {
            take_from_axes(pt, &source);
            let existing = pt.filters.iter().position(|f| f.source_col.eq_ignore_ascii_case(&source));
            let entry = match existing {
                Some(i) => pt.filters.remove(i),
                None => PivotFilter { source_col: source, selected: None },
            };
            let at = position.unwrap_or(pt.filters.len()).min(pt.filters.len());
            pt.filters.insert(at, entry);
        }
    }
    Ok(())
}

fn remove_value(cmd: &str, pt: &mut PivotTable, field: &str) -> Result<PivotValue> {
    let index = pt
        .values
        .iter()
        .position(|v| v.name.eq_ignore_ascii_case(field))
        .or_else(|| pt.values.iter().position(|v| v.source_col.eq_ignore_ascii_case(field)))
        .ok_or_else(|| bad(cmd, format!("`{field}` isn't in the values area")))?;
    Ok(pt.values.remove(index))
}

/// Removes `field` from an area; returns the source field it referred to.
fn remove_from_area(cmd: &str, pt: &mut PivotTable, field: &str, area: &str) -> Result<String> {
    match area {
        "rows" | "columns" => {
            let rows = area == "rows";
            let list = if rows { &mut pt.rows } else { &mut pt.columns };
            let i = list
                .iter()
                .position(|f| f.source_col.eq_ignore_ascii_case(field))
                .ok_or_else(|| bad(cmd, format!("`{field}` isn't in the {area} area")))?;
            let f = list.remove(i);
            shift_values(pt, rows, i, false);
            pt.filters.retain(|x| !x.source_col.eq_ignore_ascii_case(&f.source_col));
            Ok(f.source_col)
        }
        "values" => Ok(remove_value(cmd, pt, field)?.source_col),
        _ => {
            let i = pt
                .filters
                .iter()
                .position(|f| f.source_col.eq_ignore_ascii_case(field) && !in_axes(pt, &f.source_col))
                .ok_or_else(|| bad(cmd, format!("`{field}` isn't in the filters area")))?;
            Ok(pt.filters.remove(i).source_col)
        }
    }
}

// ---------------------------------------------------------------- shared update

/// Validates the targeted pivot's current source, applies `f`, and re-renders it as one undo step.
pub(super) fn update(s: &mut Session, p: &Json, f: impl FnOnce(&mut PivotTable, &pv::Source, &Workbook) -> Result<Json>) -> Result<Json> {
    update_with_source(s, p, None, f)
}

/// Applies `f` and refreshes the targeted pivot as one atomic, undoable edit.
///
/// When `source` is supplied, validate that replacement before invoking `f` instead of
/// reading the old source. This lets Change Data Source repair an invalid existing source.
/// Source, protection, and occupied-cell errors leave the workbook and history unchanged.
pub(super) fn update_with_source(
    s: &mut Session,
    p: &Json,
    source: Option<&str>,
    f: impl FnOnce(&mut PivotTable, &pv::Source, &Workbook) -> Result<Json>,
) -> Result<Json> {
    update_pivot(s, p, source, None, f)
}

fn update_pivot(
    s: &mut Session,
    p: &Json,
    source: Option<&str>,
    layout_command: Option<&'static str>,
    f: impl FnOnce(&mut PivotTable, &pv::Source, &Workbook) -> Result<Json>,
) -> Result<Json> {
    let (si, pi) = find_pivot(s, p)?;
    let replace = bool_param(p, "replace").unwrap_or(false);
    edit(s, |cx| {
        let before = pivot_at(&cx.wb, (si, pi)).ok_or_else(|| other("There's no such PivotTable."))?;
        let mut new = before.clone();
        if let Some(source) = source {
            new.source = source.to_string();
        }
        let src = pv::read_source(&cx.wb, &new.source, si).map_err(other)?;
        let mut out = f(&mut new, &src, &cx.wb)?;
        let selection = layout_command.and_then(|cmd| moved_page_selection(before, &new).map(|indices| (cmd, indices)));
        if let Some(slot) = cx.sheet_mut(si)?.pivots.get_mut(pi) {
            *slot = new;
        }
        if source.is_some() || selection.is_some() {
            // GETPIVOTDATA can build an imported report's index on first read.
            // Keep a discarded refresh or recalculation from filling the live
            // workbook's shared OnceLock with a layout it never had.
            for sheet in &mut cx.wb.sheets {
                if sheet.pivots.iter().any(|pt| pt.data_index.cells().is_none()) {
                    for pt in &mut std::sync::Arc::make_mut(sheet).pivots {
                        if pt.data_index.cells().is_none() {
                            pt.data_index = Default::default();
                        }
                    }
                }
            }
        }
        let fixed_now = source.map(|_| gridcraft_calc::now_serial());
        let area = pv::refresh_at(&mut cx.wb, si, pi, replace, fixed_now).map_err(other)?;
        cx.structural = true;
        if let Some(now) = fixed_now {
            cx.check_recalc =
                Some(Box::new(move |before, after| pv::validate_repair(before, after, si, pi, now).map_err(|why| bad("pivot.changeSource", why))));
        } else if let Some((cmd, indices)) = selection {
            cx.check_recalc =
                Some(Box::new(move |before, after| validate_moved_page_selection(before, after, (si, pi), indices).map_err(|why| bad(cmd, why))));
        }
        if out.is_null() {
            out = json!({});
        }
        if let Some(m) = out.as_object_mut() {
            m.insert("range".into(), json!(area.a1()));
        }
        Ok(out)
    })
}

pub(super) fn fields(s: &mut Session, p: &Json) -> Result<Json> {
    let (si, pi) = find_pivot(s, p)?;
    let d = s.doc()?;
    let pt = d.wb.sheet(si).and_then(|sh| sh.pivots.get(pi)).ok_or_else(|| other("There's no such PivotTable."))?;
    let mut out = pivot_json(&d.wb, si, pt);
    let src = pv::read_source(&d.wb, &pt.source, si);
    // A stored name can differ from the displayed header, so compare columns, not names.
    let column = |name: &str| src.as_ref().ok().and_then(|src| src.col(name));
    let area_columns: [(&str, std::collections::HashSet<usize>); 4] = [
        ("rows", pt.rows.iter().filter_map(|f| column(&f.source_col)).collect()),
        ("columns", pt.columns.iter().filter_map(|f| column(&f.source_col)).collect()),
        ("values", pt.values.iter().filter(|v| !matches!(v.origin, PivotValueOrigin::Calculated)).filter_map(|v| column(&v.source_col)).collect()),
        // As in `layout::filter`, the filter's own name tells an axis filter from a page filter.
        ("filters", pt.filters.iter().filter(|f| !in_axes(pt, &f.source_col)).filter_map(|f| column(&f.source_col)).collect()),
    ];
    let list: Vec<Json> = match &src {
        Ok(src) => src
            .headers
            .iter()
            .enumerate()
            .map(|(c, h)| {
                let areas: Vec<&str> = area_columns.iter().filter(|(_, columns)| columns.contains(&c)).map(|(area, _)| *area).collect();
                json!({
                    "name": h,
                    "numeric": src.numeric.get(c).copied().unwrap_or(false),
                    "date": src.dates.get(c).copied().unwrap_or(false),
                    "samples": pv::distinct_labels(&d.wb, src, c, PivotDateGroup::None, 5),
                    "areas": areas,
                })
            })
            .collect(),
        Err(_) => vec![],
    };
    let mut list = list;
    for c in &pt.calculated_fields {
        let areas: Vec<&str> = if pt.values.iter().any(|v| v.source_col.eq_ignore_ascii_case(&c.name)) { vec!["values"] } else { vec![] };
        list.push(json!({"name": c.name, "numeric": true, "date": false, "samples": [], "areas": areas, "calculated": true, "formula": c.formula}));
    }
    if let Some(m) = out.as_object_mut() {
        m.insert("fields".into(), Json::Array(list));
        if let Ok(src) = &src {
            m.insert("records".into(), json!(src.rows.len()));
        }
        if let Err(e) = src {
            m.insert("error".into(), json!(e));
        }
    }
    Ok(out)
}

pub(super) fn list(s: &mut Session, _: &Json) -> Result<Json> {
    let d = s.doc()?;
    let mut v = vec![];
    for (si, sh) in d.wb.sheets.iter().enumerate() {
        for pt in &sh.pivots {
            v.push(pivot_json(&d.wb, si, pt));
        }
    }
    Ok(Json::Array(v))
}

/// A drop beside Σ Values changes both positions in one refresh and Undo step.
fn set_drop_values_position(cmd: &str, pt: &mut PivotTable, p: &Json, to: &str) -> Result<()> {
    let Some(value) = p.get("valuesPosition") else { return Ok(()) };
    let position = value.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| bad(cmd, "invalid `valuesPosition`"))?;
    if to != "rows" || !pt.values_on_rows || position > pt.rows.len() {
        return Err(bad(cmd, "`valuesPosition` must name a slot in the Rows area containing Σ Values"));
    }
    pt.values_position = (position < pt.rows.len()).then_some(position);
    Ok(())
}

pub(super) fn add_field(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "pivot.addField";
    let field = str_param(p, "field").ok_or_else(|| bad(C, "missing `field`"))?.to_string();
    let area = area_param(C, str_param(p, "area"))?;
    let func = match str_param(p, "func") {
        Some(f) => Some(func_param(Some(f)).ok_or_else(|| bad(C, format!("unknown function `{f}`")))?),
        None => None,
    };
    let name = str_param(p, "name").map(str::to_string);
    let pos = position_param(p);
    update_pivot(s, p, None, Some(C), |pt, src, wb| {
        let cache_names = source_cache_names(wb, src);
        let role_source = src.col(&field).and_then(|c| new_role_source_name(pt, src, &cache_names, c)).map(String::as_str);
        if let (Some(column), Some(stored), None) = (src.col(&field), role_source, calc_field(pt, &field)) {
            prepare_new_role(pt, src, wb, &cache_names, column, stored);
        }
        let placement = AreaPlacement { cmd: C, field: &field, area, func, name: name.as_deref(), position: pos };
        add_to_area_as(pt, src, placement, role_source)?;
        set_drop_values_position(C, pt, p, area)?;
        Ok(json!({"field": canonical_any(C, pt, src, &field)?, "area": area}))
    })
}

pub(super) fn calculated_field(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "pivot.calculatedField";
    let Some(name) = str_param(p, "name").map(|n| n.trim().to_string()) else {
        // Menu-style call: the Insert Calculated Field dialog.
        let (si, pi) = find_pivot(s, p)?;
        let d = s.doc()?;
        let pt = d.wb.sheet(si).and_then(|sh| sh.pivots.get(pi)).ok_or_else(|| other("There's no such PivotTable."))?;
        let n = (1..).map(|k| format!("Field{k}")).find(|n| calc_field(pt, n).is_none()).unwrap_or_else(|| "Field1".into());
        let pivot = pt.name.clone();
        s.ui_requests.push(crate::UiRequest::Dialog("pivotCalculatedField".into(), json!({"pivot": pivot, "name": n, "formula": "= 0"})));
        return ok();
    };
    if name.is_empty() || name.chars().count() > 255 {
        return Err(bad(C, "`name` must be 1 to 255 characters"));
    }
    let delete = bool_param(p, "delete").unwrap_or(false);
    let formula = str_param(p, "formula").map(|f| {
        let f = f.trim();
        if f.starts_with('=') { f.to_string() } else { format!("={f}") }
    });
    let to_values = bool_param(p, "values").unwrap_or(true);
    if !delete && formula.is_none() {
        return Err(bad(C, "missing `formula`"));
    }
    update(s, p, |pt, src, wb| {
        let existing = pt.calculated_fields.iter().position(|c| c.name.eq_ignore_ascii_case(&name));
        if delete {
            let i = existing.ok_or_else(|| bad(C, format!("no calculated field `{name}`")))?;
            let gone = pt.calculated_fields.remove(i);
            pt.values.retain(|v| v.origin == PivotValueOrigin::Source || !v.source_col.eq_ignore_ascii_case(&gone.name));
            return Ok(json!({"name": gone.name, "deleted": true}));
        }
        let formula = formula.clone().unwrap_or_default();
        if src.col(&name).is_some() {
            return Err(other("PivotTable field name already exists."));
        }
        let canon = match existing {
            Some(i) => {
                let c = pt.calculated_fields.get_mut(i).ok_or_else(|| other("There's no such calculated field."))?;
                c.formula = formula.clone();
                c.name.clone()
            }
            None => {
                if pt.calculated_fields.len() >= crate::pivot_calc::MAX_CALC_FIELDS {
                    return Err(other(format!("A PivotTable can have at most {} calculated fields.", crate::pivot_calc::MAX_CALC_FIELDS)));
                }
                pt.calculated_fields.push(PivotCalcField { name: name.clone(), formula: formula.clone() });
                name.clone()
            }
        };
        let set = crate::pivot_calc::CalcSet::new(pt, &src.headers);
        let i = set.index(&canon).ok_or_else(|| other("There's no such calculated field."))?;
        if let Some(e) = set.error(i) {
            return Err(bad(C, e.to_string()));
        }
        if set.is_cyclic(i) {
            return Err(bad(C, format!("`{canon}` refers to itself through its formula")));
        }
        let formula = match stable_formula(pt, src, wb, &set, i, &formula) {
            Some(text) => {
                let c = pt.calculated_fields.get_mut(i).ok_or_else(|| other("There's no such calculated field."))?;
                c.formula = text.clone();
                text
            }
            None => formula,
        };
        if existing.is_none()
            && to_values
            && !pt.values.iter().any(|v| v.origin != PivotValueOrigin::Source && v.source_col.eq_ignore_ascii_case(&canon))
        {
            add_to_area(pt, src, AreaPlacement { cmd: C, field: &canon, area: "values", func: Some(PivotFunc::Sum), name: None, position: None })?;
        }
        Ok(json!({
            "name": canon,
            "formula": formula,
            "calculatedFields": pt.calculated_fields.iter().map(|c| json!({"name": c.name, "formula": c.formula})).collect::<Vec<_>>(),
        }))
    })
}

pub(super) fn remove_field(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "pivot.removeField";
    let field = str_param(p, "field").ok_or_else(|| bad(C, "missing `field`"))?.to_string();
    let area = match str_param(p, "area") {
        Some(a) => Some(area_param(C, Some(a))?),
        None => None,
    };
    update(s, p, |pt, _, _| {
        let field = stored_name(pt, &field, area.unwrap_or("any"));
        match area {
            Some(a) => {
                remove_from_area(C, pt, &field, a)?;
            }
            None => {
                let mut any = false;
                for a in ["rows", "columns", "values", "filters"] {
                    any |= remove_from_area(C, pt, &field, a).is_ok();
                }
                if !any {
                    return Err(bad(C, format!("`{field}` isn't in the PivotTable")));
                }
            }
        }
        Ok(json!({}))
    })
}

pub(super) fn move_field(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "pivot.moveField";
    let field = str_param(p, "field").ok_or_else(|| bad(C, "missing `field`"))?.to_string();
    let from = area_param(C, str_param(p, "from"))?;
    let to = area_param(C, str_param(p, "to"))?;
    let pos = position_param(p);
    update_pivot(s, p, None, Some(C), |pt, src, _| {
        let field = stored_name(pt, &field, from);
        if is_values_field(src, &field) {
            if p.get("valuesPosition").is_some() {
                return Err(bad(C, "use `position` when moving Σ Values itself"));
            }
            return move_values_field(C, pt, from, to, pos);
        }
        if from == to {
            // Reorder within the area.
            match from {
                "rows" | "columns" => {
                    let rows = from == "rows";
                    let list = if rows { &mut pt.rows } else { &mut pt.columns };
                    let i = list
                        .iter()
                        .position(|f| f.source_col.eq_ignore_ascii_case(&field))
                        .ok_or_else(|| bad(C, format!("`{field}` isn't in the {from} area")))?;
                    let f = list.remove(i);
                    shift_values(pt, rows, i, false);
                    insert_axis_field(pt, rows, f, pos);
                }
                "values" => {
                    let v = remove_value(C, pt, &field)?;
                    let at = pos.unwrap_or(pt.values.len()).min(pt.values.len());
                    pt.values.insert(at, v);
                }
                _ => {
                    let i = pt
                        .filters
                        .iter()
                        .position(|f| f.source_col.eq_ignore_ascii_case(&field))
                        .ok_or_else(|| bad(C, format!("`{field}` isn't in the filters area")))?;
                    let f = pt.filters.remove(i);
                    let at = pos.unwrap_or(pt.filters.len()).min(pt.filters.len());
                    pt.filters.insert(at, f);
                }
            }
            set_drop_values_position(C, pt, p, to)?;
            return Ok(json!({}));
        }
        let (src_field, kept, hidden) = if from == "values" {
            let value = remove_value(C, pt, &field)?;
            if value.origin == PivotValueOrigin::Calculated {
                return Err(other("A calculated field can only be placed in the Values area."));
            }
            // A value caption can match an unrelated axis or filter. Placement keeps settings
            // already associated with the source field.
            (value.source_col, None, None)
        } else {
            let kept = pt.rows.iter().chain(pt.columns.iter()).find(|f| f.source_col.eq_ignore_ascii_case(&field)).cloned();
            let hidden = pt.filters.iter().find(|f| f.source_col.eq_ignore_ascii_case(&field)).cloned();
            let source = remove_from_area(C, pt, &field, from)?;
            // Axes and page filters bind only to source columns. When moving into Values,
            // the same name must not fall back to a calculation if that column disappeared.
            if to == "values" {
                canonical(C, src, &source)?;
            }
            (source, kept, hidden)
        };
        // Moving an axis keeps its identity even when a header edit makes a page filter an alias.
        let target = if from == "values" && to == "filters" { destination_filter_name(pt, src, &src_field) } else { src_field.clone() };
        if from == "values"
            && matches!(to, "rows" | "columns")
            && let Some(column) = src.col(&src_field)
        {
            let names = || pt.rows.iter().chain(&pt.columns).map(|f| &f.source_col).chain(pt.filters.iter().map(|f| &f.source_col));
            // The XLSX cache shares one field between an axis and its filter. Adding another spelling
            // of that field would make it unexportable, and lookup alone cannot prove they were the same field.
            if !names().any(|name| name.eq_ignore_ascii_case(&target))
                && let Some(other) = names().find(|name| src.col(name) == Some(column))
            {
                return Err(bad(
                    C,
                    format!(
                        "fields `{other}` and `{target}` would use the same XLSX source field. Remove the axis or filter `{other}` before moving"
                    ),
                ));
            }
        }
        let role_source = src.col(&src_field).is_some().then_some(target.as_str());
        let placement = AreaPlacement { cmd: C, field: &src_field, area: to, func: None, name: None, position: pos };
        add_to_area_as(pt, src, placement, role_source)?;
        if matches!(to, "rows" | "columns") {
            let list = if to == "rows" { &mut pt.rows } else { &mut pt.columns };
            if let (Some(mut k), Some(slot)) = (kept, list.iter_mut().find(|f| f.source_col.eq_ignore_ascii_case(&target))) {
                k.source_col = target.clone();
                *slot = k;
            }
            if let Some(mut h) = hidden.filter(|h| h.selected.is_some())
                && !pt.filters.iter().any(|f| f.source_col.eq_ignore_ascii_case(&target))
            {
                h.source_col = target.clone();
                pt.filters.push(h);
            }
        }
        set_drop_values_position(C, pt, p, to)?;
        Ok(json!({"field": src_field, "to": to}))
    })
}

fn pivot_at(wb: &Workbook, (si, pi): (usize, usize)) -> Option<&PivotTable> {
    wb.sheet(si)?.pivots.get(pi)
}

/// Indices of a retained single-item selection newly placed on an axis by a layout edit.
fn moved_page_selection(before: &PivotTable, after: &PivotTable) -> Option<(usize, usize)> {
    before.filters.iter().enumerate().find_map(|(old_index, filter)| {
        if filter.selected.as_ref().is_none_or(|items| items.len() != 1) || in_axes(before, &filter.source_col) || !in_axes(after, &filter.source_col)
        {
            return None;
        }
        after.filters.iter().position(|f| f == filter).map(|new_index| (old_index, new_index))
    })
}

/// A page selection uses an item index; an axis selection needs a hidden item in the cache.
/// Inspect the recalculated source to account for formulas that read the report.
fn validate_moved_page_selection(
    old: &Workbook,
    new: &Workbook,
    index: (usize, usize),
    (old_index, new_index): (usize, usize),
) -> std::result::Result<(), String> {
    let (Some(before), Some(after)) = (pivot_at(old, index), pivot_at(new, index)) else { return Ok(()) };
    let si = index.0;
    let result = validate_filter_selection(new, si, after, new_index);
    if result.is_err() && validate_filter_selection(old, si, before, old_index).is_err() {
        // An existing invalid page selection should not veto the edit.
        return Ok(());
    }
    result
}

/// Check the moved filter using the same membership and cache checks as XLSX export.
fn validate_filter_selection(wb: &Workbook, sheet: usize, pt: &PivotTable, index: usize) -> std::result::Result<(), String> {
    // The XLSX binding check enumerates native values before filters, then axes.
    let binding = pt.values.iter().filter(|v| v.origin != PivotValueOrigin::Calculated).count() + index;
    // The separate shared-column check enumerates axes before filters.
    let role = pt.rows.len() + pt.columns.len() + index;
    let mut unrelated = |issue| match issue {
        PivotConflict::FilterMembership { filter, .. }
        | PivotConflict::MissingItem(filter, _)
        | PivotConflict::AmbiguousItem(filter)
        | PivotConflict::EmptySelection(filter)
        | PivotConflict::NoExcludedItem(filter) => filter != index,
        PivotConflict::DuplicateFilter(a, b) => a != index && b != index,
        PivotConflict::SourceBinding(i) => i != binding,
        PivotConflict::SharedColumn(a, b) => a != role && b != role,
        _ => true,
    };
    if let Some(reason) = pv::report_binding_conflict(wb, sheet, pt, &mut unrelated) {
        return Err(reason);
    }
    gridcraft_xlsx::validate_pivot_replacement(wb, pt, sheet, &mut unrelated)
}

pub(super) fn value_settings(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "pivot.valueSettings";
    let field = str_param(p, "field").map(str::to_string);
    let index = u32_param(p, "index").map(|v| v as usize);
    let func = match str_param(p, "func") {
        Some(f) => Some(func_param(Some(f)).ok_or_else(|| bad(C, format!("unknown function `{f}`")))?),
        None => None,
    };
    let show = match str_param(p, "showAs") {
        Some(v) => Some(show_as_param(v).ok_or_else(|| bad(C, format!("unknown showAs `{v}`")))?),
        None => None,
    };
    let name = str_param(p, "name").map(str::to_string);
    let fmt = p.get("numberFormat").cloned();
    update(s, p, |pt, src, _| {
        let field = field.as_deref().map(|f| stored_name(pt, f, "values"));
        let i = match (index, &field) {
            (Some(i), _) => i,
            (None, Some(f)) => pt
                .values
                .iter()
                .position(|v| v.name.eq_ignore_ascii_case(f))
                .or_else(|| pt.values.iter().position(|v| v.source_col.eq_ignore_ascii_case(f)))
                .ok_or_else(|| bad(C, format!("`{f}` isn't in the values area")))?,
            (None, None) => {
                if pt.values.len() == 1 {
                    0
                } else {
                    return Err(bad(C, "pass `field` or `index`"));
                }
            }
        };
        let cur = pt.values.get(i).cloned().ok_or_else(|| bad(C, "no value field at that index"))?;
        let mut v = cur.clone();
        if let Some(f) = func {
            let is_calc = match cur.origin {
                PivotValueOrigin::Source => false,
                PivotValueOrigin::Calculated => true,
                PivotValueOrigin::Unknown => src.col(&cur.source_col).is_none() && calc_field(pt, &cur.source_col).is_some(),
            };
            if f == PivotFunc::DistinctCount && is_calc {
                return Err(other(NO_CALC_DISTINCT));
            }
            v.func = f;
            // An automatic caption follows the function. Count Numbers was captioned "Count
            // Numbers of …" before it took Excel's "Count of …", and saved workbooks still carry it.
            // The caption may spell the field as stored or as its header is displayed; an exact
            // match wins over one with a numeric suffix.
            let captions = |field: &str| {
                let mut names = vec![auto_name(cur.func, field)];
                if cur.func == PivotFunc::CountNumbers {
                    names.push(format!("Count Numbers of {field}"));
                }
                names
            };
            let numbered = |base: &str| cur.name.strip_prefix(base).is_some_and(|r| r.chars().all(|c| c.is_ascii_digit()));
            let display = src.col(&cur.source_col).filter(|_| !is_calc).and_then(|c| src.headers.get(c));
            let spellings: Vec<&String> = std::iter::once(&cur.source_col).chain(display).collect();
            let spelling = spellings
                .iter()
                .find(|s| captions(s).iter().any(|base| cur.name.eq_ignore_ascii_case(base)))
                .or_else(|| spellings.iter().find(|s| captions(s).iter().any(|base| numbered(base))));
            if let Some(s) = spelling {
                v.name = unique_value_name(pt, &auto_name(f, s), Some(i));
            }
        }
        if let Some(n) = &name {
            let n = n.trim();
            if n.is_empty() {
                return Err(other("The name isn't valid."));
            }
            if src.col(n).is_some() {
                return Err(other("PivotTable field name already exists."));
            }
            if pt.values.iter().enumerate().any(|(j, x)| j != i && x.name.eq_ignore_ascii_case(n)) {
                return Err(other("PivotTable field name already exists."));
            }
            v.name = n.to_string();
        }
        if let Some(sa) = show {
            v.show_as = sa;
        }
        match &fmt {
            Some(Json::String(f)) if !f.is_empty() && f.len() <= 255 => v.number_format = Some(f.clone()),
            Some(Json::Null) => v.number_format = None,
            Some(Json::String(f)) if f.is_empty() => v.number_format = None,
            Some(_) => return Err(bad(C, "`numberFormat` is a format code or null")),
            None => {}
        }
        let name = v.name.clone();
        // Fields sorted by this value field follow its new caption.
        for f in pt.rows.iter_mut().chain(pt.columns.iter_mut()) {
            if f.sort_by.as_deref().is_some_and(|b| b.eq_ignore_ascii_case(&cur.name)) {
                f.sort_by = Some(name.clone());
            }
        }
        if let Some(slot) = pt.values.get_mut(i) {
            *slot = v;
        }
        Ok(json!({"name": name}))
    })
}
