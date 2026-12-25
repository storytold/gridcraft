use super::create::source_param;
use super::fields::{
    canonical, in_axes, new_role_source_name, prepare_new_role, rebuild_alias_proofs, shift_values, source_cache_names, stable_source_name,
    stored_name, update, update_with_source,
};
use super::params::{group_param, layout_name};
use super::{
    Chart, Json, PivotDateGroup, PivotField, PivotFilter, PivotLayout, PivotSort, PivotTable, PivotValueOrigin, Result, Session, bad, bool_param,
    edit, find_pivot, json, other, pv, str_param,
};

pub(super) fn filter(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "pivot.filter";
    let field = str_param(p, "field").ok_or_else(|| bad(C, "missing `field`"))?.to_string();
    let selected: Option<Vec<String>> = match p.get("selected") {
        None | Some(Json::Null) => None,
        Some(Json::Array(a)) => {
            if a.len() > 100_000 {
                return Err(bad(C, "too many items"));
            }
            let v: Vec<String> = a
                .iter()
                .map(|x| match x {
                    Json::String(s) => s.clone(),
                    Json::Null => "(blank)".into(),
                    other => other.to_string(),
                })
                .collect();
            if v.is_empty() {
                return Err(other("You must select at least one item."));
            }
            Some(v)
        }
        Some(Json::String(s)) => Some(vec![s.clone()]),
        Some(_) => return Err(bad(C, "`selected` is a list of item labels or null")),
    };
    update(s, p, |pt, src, wb| {
        let field = canonical(C, src, &field)?;
        // A kept field can still have the old spelling of a header that gained or lost outer spaces.
        let column = src.col(&field);
        // The exact name wins, because an old alias can now resolve to the same column.
        let exact = |name: &str| name.eq_ignore_ascii_case(&field);
        let same = |name: &str| column.is_some() && src.col(name) == column;
        let i = pt.filters.iter().position(|f| exact(&f.source_col)).or_else(|| pt.filters.iter().position(|f| same(&f.source_col)));
        match (i, selected) {
            (Some(i), None) => {
                // Classify by the filter's own name: an old axis alias can now resolve to its column.
                let on_axis = pt.filters.get(i).is_some_and(|f| in_axes(pt, &f.source_col));
                if on_axis {
                    pt.filters.remove(i);
                } else if let Some(f) = pt.filters.get_mut(i) {
                    f.selected = None;
                }
            }
            (Some(i), Some(sel)) => {
                if let Some(f) = pt.filters.get_mut(i) {
                    f.selected = Some(sel);
                }
            }
            (None, Some(sel)) => {
                let cache_names = source_cache_names(wb, src);
                let axes = || pt.rows.iter().chain(&pt.columns).map(|f| &f.source_col);
                let stored = axes()
                    .find(|name| exact(name))
                    .or_else(|| axes().find(|name| same(name)))
                    .or_else(|| column.and_then(|c| new_role_source_name(pt, src, &cache_names, c)))
                    .cloned()
                    .unwrap_or_else(|| field.clone());
                if let Some(c) = column {
                    prepare_new_role(pt, src, wb, &cache_names, c, &stored);
                }
                pt.filters.push(PivotFilter { source_col: stored, selected: Some(sel) });
            }
            (None, None) => {}
        }
        Ok(json!({"field": field}))
    })
}

fn axis_field<'a>(cmd: &str, pt: &'a mut PivotTable, field: &str) -> Result<&'a mut PivotField> {
    pt.rows
        .iter_mut()
        .chain(pt.columns.iter_mut())
        .find(|f| f.source_col.eq_ignore_ascii_case(field))
        .ok_or_else(|| bad(cmd, format!("`{field}` isn't in the rows or columns area")))
}

pub(super) fn sort(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "pivot.sort";
    let field = str_param(p, "field").ok_or_else(|| bad(C, "missing `field`"))?.to_string();
    let order = match str_param(p, "order").unwrap_or("asc").to_ascii_lowercase().as_str() {
        "asc" | "ascending" | "a-z" => PivotSort::Asc,
        "desc" | "descending" | "z-a" => PivotSort::Desc,
        "none" | "manual" | "source" => PivotSort::None,
        o => return Err(bad(C, format!("unknown order `{o}` (asc|desc|none)"))),
    };
    // Sort by a value field (its caption or source field) instead of by the item labels.
    let by = str_param(p, "by").map(str::to_string);
    update(s, p, |pt, src, _| {
        let by = match by {
            Some(b) => Some(
                pt.values
                    .iter()
                    .find(|v| v.name.eq_ignore_ascii_case(&b))
                    .or_else(|| pt.values.iter().find(|v| v.source_col.eq_ignore_ascii_case(&b)))
                    .or_else(|| {
                        // The displayed header of a source measure stored under another spelling.
                        let column = src.col(&b)?;
                        pt.values.iter().find(|v| v.origin != PivotValueOrigin::Calculated && src.col(&v.source_col) == Some(column))
                    })
                    .map(|v| v.name.clone())
                    .ok_or_else(|| bad(C, format!("`{b}` isn't in the values area")))?,
            ),
            None => None,
        };
        let field = stored_name(pt, &field, "axes");
        let f = axis_field(C, pt, &field)?;
        f.sort = order;
        f.sort_by = by;
        f.sort_scope.clear();
        Ok(json!({}))
    })
}

pub(super) fn group(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "pivot.group";
    let field = str_param(p, "field").ok_or_else(|| bad(C, "missing `field`"))?.to_string();
    let raw = str_param(p, "by").unwrap_or("months");
    let by = group_param(Some(raw)).ok_or_else(|| bad(C, format!("unknown grouping `{raw}` (years|quarters|months|days|none)")))?;
    update(s, p, |pt, src, _| {
        let field = stored_name(pt, &field, "axes");
        if by != PivotDateGroup::None {
            let c = src.col(&field).ok_or_else(|| bad(C, format!("no field `{field}` in the source data")))?;
            if !src.numeric.get(c).copied().unwrap_or(false) {
                return Err(other("Cannot group that selection."));
            }
        }
        let f = axis_field(C, pt, &field)?;
        f.date_group = by;
        f.collapsed_items.clear();
        Ok(json!({}))
    })
}

pub(super) fn collapse(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "pivot.collapse";
    let field = str_param(p, "field").ok_or_else(|| bad(C, "missing `field`"))?.to_string();
    let on = bool_param(p, "collapse").unwrap_or(true);
    let items: Option<Vec<String>> =
        p.get("items").and_then(Json::as_array).map(|a| a.iter().take(100_000).filter_map(|x| x.as_str().map(str::to_string)).collect());
    update(s, p, |pt, src, wb| {
        let field = stored_name(pt, &field, "axes");
        let all = match &items {
            Some(v) => v.clone(),
            None => {
                let f = pt.rows.iter().chain(pt.columns.iter()).find(|f| f.source_col.eq_ignore_ascii_case(&field));
                let g = f.map(|f| f.date_group).unwrap_or_default();
                match src.col(&field) {
                    Some(c) => pv::distinct_labels(wb, src, c, g, 100_000),
                    None => vec![],
                }
            }
        };
        let f = axis_field(C, pt, &field)?;
        if on {
            for it in all {
                if !f.collapsed_items.iter().any(|x| x.eq_ignore_ascii_case(&it)) {
                    f.collapsed_items.push(it);
                }
            }
        } else if items.is_none() {
            f.collapsed_items.clear();
        } else {
            f.collapsed_items.retain(|x| !all.iter().any(|a| a.eq_ignore_ascii_case(x)));
        }
        Ok(json!({"collapsed": f.collapsed_items}))
    })
}

pub(super) fn layout(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "pivot.layout";
    let lay = match str_param(p, "layout").map(|x| x.to_ascii_lowercase()) {
        Some(l) if l == "compact" => Some(PivotLayout::Compact),
        Some(l) if l == "outline" => Some(PivotLayout::Outline),
        Some(l) if l == "tabular" => Some(PivotLayout::Tabular),
        Some(l) => return Err(bad(C, format!("unknown layout `{l}` (compact|outline|tabular)"))),
        None => None,
    };
    let subtotals: Option<(bool, Option<bool>)> = match p.get("subtotals") {
        Some(Json::Bool(b)) => Some((*b, None)),
        Some(Json::String(m)) => match m.to_ascii_lowercase().as_str() {
            "top" => Some((true, Some(true))),
            "bottom" => Some((true, Some(false))),
            "none" | "off" => Some((false, None)),
            o => return Err(bad(C, format!("unknown subtotals `{o}` (top|bottom|none)"))),
        },
        _ => None,
    };
    let style = str_param(p, "style").map(str::to_string);
    if style.as_ref().is_some_and(|s| s.len() > 64) {
        return Err(bad(C, "style name too long"));
    }
    let gr = bool_param(p, "grandTotalsRows");
    let gc = bool_param(p, "grandTotalsCols");
    let hd = bool_param(p, "showHeaders");
    update(s, p, |pt, _, _| {
        if let Some(l) = lay {
            pt.layout = l;
            if l == PivotLayout::Tabular {
                pt.subtotals_top = false;
            }
        }
        if let Some((on, top)) = subtotals {
            // Design › Subtotals applies to every field, replacing per-field settings.
            pt.subtotals = on;
            for f in pt.rows.iter_mut().chain(pt.columns.iter_mut()) {
                f.subtotal = None;
            }
            if let Some(t) = top {
                pt.subtotals_top = t;
            }
        }
        if let Some(st) = &style {
            pt.style = st.clone();
        }
        if let Some(v) = gr {
            pt.grand_totals_rows = v;
        }
        if let Some(v) = gc {
            pt.grand_totals_cols = v;
        }
        if let Some(v) = hd {
            pt.show_headers = v;
        }
        Ok(json!({"layout": layout_name(pt.layout)}))
    })
}

pub(super) fn grand_totals(s: &mut Session, p: &Json) -> Result<Json> {
    let (r, c) = match str_param(p, "mode").map(|m| m.to_ascii_lowercase()) {
        Some(m) if m == "off" => (Some(false), Some(false)),
        Some(m) if m == "on" => (Some(true), Some(true)),
        Some(m) if m == "rows" => (Some(true), Some(false)),
        Some(m) if m == "columns" || m == "cols" => (Some(false), Some(true)),
        Some(m) => return Err(bad("pivot.grandTotals", format!("unknown mode `{m}` (off|on|rows|columns)"))),
        None => (bool_param(p, "rows"), bool_param(p, "cols")),
    };
    let mut q = p.as_object().cloned().unwrap_or_default();
    if let Some(v) = r {
        q.insert("grandTotalsRows".into(), json!(v));
    }
    if let Some(v) = c {
        q.insert("grandTotalsCols".into(), json!(v));
    }
    layout(s, &Json::Object(q))
}

pub(super) fn refresh(s: &mut Session, p: &Json) -> Result<Json> {
    update(s, p, |_, src, _| Ok(json!({"records": src.rows.len()})))
}

pub(super) fn refresh_all(s: &mut Session, p: &Json) -> Result<Json> {
    let replace = bool_param(p, "replace").unwrap_or(false);
    edit(s, |cx| {
        let mut n = 0;
        let mut errors = vec![];
        for si in 0..cx.wb.sheets.len() {
            let count = cx.wb.sheet(si).map(|sh| sh.pivots.len()).unwrap_or(0);
            for pi in 0..count {
                let name = cx.wb.sheet(si).and_then(|sh| sh.pivots.get(pi)).map(|p| p.name.clone()).unwrap_or_default();
                match pv::refresh(&mut cx.wb, si, pi, replace) {
                    Ok(_) => n += 1,
                    Err(e) => errors.push(json!({"pivot": name, "error": e})),
                }
            }
        }
        cx.structural = n > 0;
        Ok(json!({"refreshed": n, "errors": errors}))
    })
}

/// A header can shadow a calculated field through its space-insensitive lookup, even
/// when several source headers would make the normal source lookup ambiguous.
fn contains_source_header(headers: &[String], name: &str) -> bool {
    let name = name.trim().to_lowercase();
    headers.iter().any(|header| header.trim().to_lowercase() == name)
}

/// Validates calculated-field identities and formulas before accepting a replacement source.
///
/// A colliding source header would otherwise shadow a calculated value during refresh.
/// Reject broken formulas or cycles atomically instead of dropping calculated values or
/// retaining a report whose dependent calculated fields can no longer be evaluated.
fn validate_replacement_calculated_fields(pt: &PivotTable, src: &pv::Source) -> Result<crate::pivot_calc::CalcSet> {
    const C: &str = "pivot.changeSource";
    if pt.calculated_fields.len() > crate::pivot_calc::MAX_CALC_FIELDS {
        return Err(bad(C, "too many calculated fields"));
    }
    let set = crate::pivot_calc::CalcSet::new(pt, &src.headers);
    for (i, field) in pt.calculated_fields.iter().enumerate() {
        if contains_source_header(&src.headers, &field.name) {
            return Err(bad(C, format!("source header conflicts with calculated field `{}`", field.name)));
        }
        if let Some(error) = set.error(i) {
            return Err(bad(C, format!("calculated field `{}` is invalid with this source: {error}", field.name)));
        }
        if set.is_cyclic(i) {
            return Err(bad(C, format!("calculated field `{}` refers to itself through its formula", field.name)));
        }
    }
    Ok(set)
}

/// Replaces a pivot's source and refreshes it without requiring the old source to be valid.
///
/// Retains fields found in the replacement, preserves the position of the values axis,
/// and returns the source, dropped field names, and refreshed range. The edit is atomic.
pub(super) fn change_source(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "pivot.changeSource";
    if str_param(p, "source").or_else(|| str_param(p, "range")).is_none_or(|t| t.trim().is_empty()) {
        return Err(bad(C, "missing `source`"));
    }
    let source = source_param(s, p)?;
    let (si, pi) = find_pivot(s, p)?;
    let previous_headers = {
        let wb = &s.doc()?.wb;
        let old = wb.sheet(si).and_then(|sh| sh.pivots.get(pi)).ok_or_else(|| other("There's no such PivotTable."))?;
        pv::resolve_source(wb, &old.source, si).ok().and_then(|(sheet, range)| pv::source_headers(wb, sheet, range).ok())
    };
    update_with_source(s, p, Some(&source), |pt, src, wb| {
        let calculated = validate_replacement_calculated_fields(pt, src)?;
        for value in &pt.values {
            match value.origin {
                // A missing source value is reported in `dropped` below. It can
                // never switch to a calculation, even if the old names overlap.
                PivotValueOrigin::Source => {}
                PivotValueOrigin::Unknown => {
                    if pt.has_calculated_name_alias(&value.source_col) {
                        return Err(bad(
                            C,
                            format!(
                                "cannot identify calculated field `{}`. If necessary, restore the current source first. To confirm the origin of `{}`, remove it from Values. For a calculation with outer spaces in its name, recreate it under a distinct name without outer spaces and check dependent formulas. Otherwise add the intended field again",
                                value.source_col, value.name
                            ),
                        ));
                    }
                }
                PivotValueOrigin::Calculated => {
                    let calculation = calculated.index(&value.source_col).and_then(|i| pt.calculated_fields.get(i));
                    if calculation.is_none_or(|field| !field.name.eq_ignore_ascii_case(&value.source_col))
                        || previous_headers
                            .as_ref()
                            .is_none_or(|headers| headers.iter().any(String::is_empty) || contains_source_header(headers, &value.source_col))
                    {
                        return Err(bad(C, format!("cannot identify calculated field `{}` separately from the previous source", value.source_col)));
                    }
                }
            }
        }
        if let Some(sheet) = wb.sheet(src.sheet)
            && let Some(reason) = pv::xlsx_binding_conflict(wb, sheet, src.range, pt, &src.headers, &calculated, &mut |_| false)
        {
            return Err(bad(C, reason));
        }
        // Without readable old headers there are no bindings to compare. The check above
        // already rejects displayed calculations when old headers are missing or blank.
        // Formulas that failed on the old source are skipped so that they can be repaired.
        let previous = previous_headers.as_ref().map(|headers| (headers, crate::pivot_calc::CalcSet::new(pt, headers)));
        if let Some((headers, previous)) = &previous {
            let same_column = |old: usize, new: usize| headers.get(old).is_some_and(|h| src.col(h) == Some(new));
            if let Some((name, token)) = previous.changed_binding(&calculated, same_column) {
                return Err(bad(C, format!("calculated field `{name}` would change the meaning of `{token}` with this source")));
            }
        }
        let measures = || pt.values.iter().filter(|v| v.origin != PivotValueOrigin::Calculated).map(|v| &v.source_col);
        let fields = || pt.rows.iter().chain(&pt.columns).map(|f| &f.source_col).chain(pt.filters.iter().map(|f| &f.source_col));
        if let Some(name) = fields().chain(measures()).find(|name| src.is_ambiguous(name)) {
            return Err(bad(C, format!("field `{name}` matches several source headers that differ only by outer spaces")));
        }
        // Roles and measures may share a column only under the same stored name. The old headers
        // may have been edited since the last refresh, so their fallback match proves nothing.
        // Every retained field takes the new spelling below, so approved changes stay consistent.
        let mut used = std::collections::HashMap::new();
        for (name, measure) in measures().map(|name| (name, true)).chain(fields().map(|name| (name, false))) {
            let Some(column) = src.col(name) else { continue };
            let (first, first_measure) = *used.entry(column).or_insert((name, measure));
            if first.eq_ignore_ascii_case(name) {
                continue;
            }
            let kind = if measure && first_measure { "values" } else { "fields" };
            return Err(bad(C, format!("{kind} `{first}` and `{name}` would use the same source column")));
        }
        // A column read by a formula must not merge with a different native field either.
        if let Some((headers, previous)) = &previous {
            for old in previous.formula_source_columns() {
                let Some(field) = headers.get(old) else { continue };
                let Some(&(name, measure)) = src.col(field).and_then(|column| used.get(&column)) else { continue };
                let kind = if measure { "value" } else { "field" };
                let tokens: Vec<&str> = previous.formula_bindings().filter(|b| b.1 == Some(old)).map(|b| b.2).collect();
                // A quoted reference is an explicit spelling and may have meant a column whose header
                // was edited later. Only an exact header or the same stored name identifies it.
                let unproven = previous.quoted_source_names(old).find(|t| !t.eq_ignore_ascii_case(field) && !t.eq_ignore_ascii_case(name));
                if let Some(token) = unproven {
                    return Err(bad(
                        C,
                        format!(
                            "formula reference `{token}` and {kind} `{name}` would use the same source column, but the current headers do not show that they were the same field. Restore the original header `{token}`, or edit the formula to refer to `{field}` explicitly, then change the source again"
                        ),
                    ));
                }
                // A field found only by the spacing fallback, in any role, was the same field
                // only if the formula writes that very name for this column.
                let same_before = name.eq_ignore_ascii_case(field)
                    || (pv::source_header_col(headers, name) == Some(old) && tokens.iter().any(|t| t.eq_ignore_ascii_case(name)));
                if !same_before {
                    return Err(bad(C, format!("{kind} `{name}` and formula reference `{field}` would use the same source column")));
                }
            }
        }
        // Store the name by which XLSX reopens each column, so that saving does not change a
        // later source change. If that name does not find the same column here, use the displayed
        // header; the XLSX checks below still reject a real conflict.
        let cache_headers = source_cache_names(wb, src);
        let stable_name = |column: usize| stable_source_name(src, &cache_headers, column);
        // Keep the approved column in quoted formula references too. Only a token that matches
        // its old header or the stored name of a native field on the same column exactly is
        // rewritten; the result must pass the same checks again.
        let rewritten: Vec<(usize, String)> = match &previous {
            Some((headers, previous)) => pt
                .calculated_fields
                .iter()
                .enumerate()
                .filter_map(|(i, field)| {
                    let text = previous.rename_quoted_columns(
                        i,
                        &field.formula,
                        headers,
                        |old| src.col(old).and_then(stable_name).map(String::as_str),
                        |old, token| {
                            headers
                                .get(old)
                                .and_then(|header| src.col(header))
                                .and_then(|column| used.get(&column))
                                .is_some_and(|(name, _)| name.eq_ignore_ascii_case(token))
                        },
                    )?;
                    Some((i, text))
                })
                .collect(),
            None => vec![],
        };
        let recompiled = if rewritten.is_empty() {
            None
        } else {
            for (i, formula) in rewritten {
                if let Some(field) = pt.calculated_fields.get_mut(i) {
                    field.formula = formula;
                }
            }
            let set = validate_replacement_calculated_fields(pt, src)?;
            if let Some((headers, previous)) = &previous {
                let same_column = |old: usize, new: usize| headers.get(old).is_some_and(|h| src.col(h) == Some(new));
                if let Some((name, token)) = previous.changed_binding(&set, same_column) {
                    return Err(bad(C, format!("calculated field `{name}` would change the meaning of `{token}` with this source")));
                }
            }
            Some(set)
        };
        let mut dropped: Vec<String> = vec![];
        let keep = |name: &str, dropped: &mut Vec<String>| {
            let ok = src.col(name).is_some();
            if !ok {
                dropped.push(name.to_string());
            }
            ok
        };
        // Keep only the sort scope items in use before any field leaves or is renamed: those
        // naming the other axis's fields, outer first, up to the first field not named. A dormant
        // item must not attach to a field that takes its name below. As in the report, a field
        // missing from the old source doesn't end the path.
        let in_old_source = |name: &str| previous_headers.as_ref().is_none_or(|headers| pv::source_header_col(headers, name).is_some());
        for rows in [true, false] {
            let (fields, others) = if rows { (&mut pt.rows, &pt.columns) } else { (&mut pt.columns, &pt.rows) };
            for field in fields.iter_mut() {
                let mut active = vec![false; field.sort_scope.len()];
                for other in others.iter() {
                    match field.sort_scope.iter().position(|item| item.is_of(other)) {
                        Some(i) => {
                            if let Some(slot) = active.get_mut(i) {
                                *slot = true;
                            }
                        }
                        None if in_old_source(&other.source_col) => break,
                        None => {}
                    }
                }
                let mut active = active.into_iter();
                field.sort_scope.retain(|item| active.next().unwrap_or(false) && src.col(&item.source_col).is_some());
            }
        }
        // Axis fields leave one by one so Σ Values keeps its place among the rest.
        for rows in [true, false] {
            let mut i = 0;
            loop {
                let list = if rows { &mut pt.rows } else { &mut pt.columns };
                let Some(f) = list.get(i) else { break };
                if keep(&f.source_col, &mut dropped) {
                    i += 1;
                } else {
                    list.remove(i);
                    shift_values(pt, rows, i, false);
                }
            }
        }
        pt.values.retain(|f| f.origin == PivotValueOrigin::Calculated || keep(&f.source_col, &mut dropped));
        pt.filters.retain(|f| keep(&f.source_col, &mut dropped));
        // Keep the identity chosen by this change, so that a later one does not see the old spelling.
        let mut names_changed = recompiled.is_some();
        let mut approve = |name: &mut String| {
            if let Some(header) = src.col(name.as_str()).and_then(stable_name)
                && *name != *header
            {
                name.clone_from(header);
                names_changed = true;
            }
        };
        for value in pt.values.iter_mut().filter(|v| v.origin != PivotValueOrigin::Calculated) {
            approve(&mut value.source_col);
        }
        for filter in &mut pt.filters {
            approve(&mut filter.source_col);
        }
        // A sort scope names items of other axis fields, so it follows the renamed dimension.
        // Only items in use are left here.
        for field in pt.rows.iter_mut().chain(pt.columns.iter_mut()) {
            approve(&mut field.source_col);
            for item in field.sort_scope.iter_mut() {
                approve(&mut item.source_col);
            }
        }
        // New native names can change the XLSX bindings even when no formula was rewritten.
        let set = recompiled.as_ref().unwrap_or(&calculated);
        if names_changed
            && let Some(sheet) = wb.sheet(src.sheet)
            && let Some(reason) = pv::xlsx_binding_conflict(wb, sheet, src.range, pt, &src.headers, set, &mut |_| false)
        {
            return Err(bad(C, format!("XLSX source field binding conflict after updating field names: {reason}")));
        }
        gridcraft_xlsx::validate_pivot_replacement(wb, pt, si, &mut |_| false).map_err(|reason| bad(C, reason))?;
        rebuild_alias_proofs(pt, src, wb, &cache_headers);
        Ok(json!({"source": source, "dropped": dropped}))
    })
}

pub(super) fn delete(s: &mut Session, p: &Json) -> Result<Json> {
    let (si, pi) = find_pivot(s, p)?;
    edit(s, |cx| {
        // Its PivotCharts become ordinary charts.
        let link = cx.wb.sheet(si).and_then(|sh| sh.pivots.get(pi).map(|pt| (sh.name.clone(), pt.name.clone())));
        if let Some((sheet, name)) = link {
            for i in 0..cx.wb.sheets.len() {
                let linked = |c: &Chart| c.pivot.as_deref().is_some_and(|l| pv::links_to(l, &sheet, &name));
                if cx.wb.sheet(i).is_some_and(|sh| sh.charts.iter().any(linked)) {
                    for c in cx.sheet_mut(i)?.charts.iter_mut().filter(|c| linked(c)) {
                        c.pivot = None;
                    }
                }
            }
        }
        pv::clear_output(&mut cx.wb, si, pi);
        let sh = cx.sheet_mut(si)?;
        if pi < sh.pivots.len() {
            sh.pivots.remove(pi);
        }
        cx.structural = true;
        Ok(json!({}))
    })
}
