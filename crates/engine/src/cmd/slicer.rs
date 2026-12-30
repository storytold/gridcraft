//! Slicers: on-sheet widgets that filter one column of a table by clicking value tiles.
//!
//! A slicer is a thin front-end over the existing filter machinery: its selection is written as a
//! [`FilterCriterion::Values`] into the table's filter and the rows are re-evaluated. The selection
//! shown is always read back from that filter, so filtering from the header drop-down and filtering
//! from a slicer stay in step. Creating a slicer (`insert.slicer` / `table.insertSlicer`) applies no
//! filter.

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::{Anchor, AnchorMode, AutoFilter, FilterCriterion, Sheet, Slicer, Table, Workbook};
use serde_json::{Value as Json, json};

use super::{
    CommandSpec, EngineError, Result, Session, bad, bool_param, cell_param_on, cmd, edit, f64_param, has_doc, str_param, target_sheet, u32_param,
};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "insert.slicer",
            "Slicer",
            ["Insert", "Filters"],
            None,
            "{table?, column?: \"Region\", fields?: [\"Region\", \"Product\"], columns?: 1, at?: \"H2\", width?, height?}",
            has_doc,
            insert_slicer
        ),
        cmd!(
            "table.insertSlicer",
            "Insert Slicer",
            ["Table", "Tools"],
            None,
            "{table?, column?: \"Region\", fields?: [\"Region\", \"Product\"], columns?: 1, at?, width?, height?}",
            has_doc,
            insert_slicer
        ),
        cmd!(
            "slicer.set",
            "Slicer Settings",
            [],
            None,
            "{slicer?: id, ids?: [..] (apply to several slicers), caption?, showHeader?: bool, descending?: bool, columns?: 1..20, buttonHeight?: px, buttonWidth?: px, width?: px, height?: px, style?: \"SlicerStyleDark2\"}",
            has_doc,
            slicer_set
        ),
        cmd!("slicer.toggle", "Toggle Slicer Value", [], None, "{slicer?: id, value: \"East\", multi?: false}", has_doc, slicer_toggle),
        cmd!("slicer.selectAll", "Clear Slicer Filter", [], None, "{slicer?: id}", has_doc, slicer_select_all),
        cmd!("slicer.clear", "Clear Slicer Filter", [], None, "{slicer?: id}", has_doc, slicer_select_all),
        cmd!("slicer.delete", "Delete Slicer", [], None, "{slicer?: id}", has_doc, slicer_delete),
    ]
}

/// Distinct, non-blank display values of a table column, in first-seen order. Used to populate a
/// slicer's tiles and to detect "everything selected".
pub fn column_values(wb: &Workbook, _sheet: usize, table: &str, column: &str) -> Vec<String> {
    let Some((_, sh, t)) = find_table(wb, table) else { return vec![] };
    let Some(ci) = t.column_index(column) else { return vec![] };
    let Some(dr) = t.data_range() else { return vec![] };
    let col = dr.start.col + ci as u32;
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for row in dr.start.row..=dr.end.row {
        let Some(tile) = super::data::slicer_tile_text(wb, sh, CellRef::new(row, col)) else {
            continue;
        };
        if seen.insert(tile.to_lowercase()) {
            out.push(tile);
        }
    }
    out
}

/// A slicer's table and the sheet that holds it, which need not be the slicer's own: a file can
/// put a slicer on any sheet.
fn find_table<'a>(wb: &'a Workbook, name: &str) -> Option<(usize, &'a Sheet, &'a Table)> {
    wb.sheets.iter().enumerate().find_map(|(i, sh)| Some((i, &**sh, sh.tables.iter().find(|t| t.name.eq_ignore_ascii_case(name))?)))
}

/// The filtered column of a slicer, as an offset within its table.
fn column_offset(t: &Table, column: &str) -> Option<u32> {
    t.column_index(column).and_then(|i| u32::try_from(i).ok())
}

/// Where a table column's criterion lives: whether in the sheet's filter (else in the table's own),
/// and at which column offset. The sheet filter holds it when it covers the column, or starts at or
/// left of the table, and either already filters that column or the table has no criteria of its
/// own, as a loaded file may.
fn criterion_slot(sh: &Sheet, t: &Table, column: &str) -> Option<(bool, u32)> {
    let off = column_offset(t, column)?;
    let col = t.range.start.col.saturating_add(off);
    let sheet_filter = sh.autofilter.as_ref().filter(|af| {
        af.range.start.row == t.range.start.row
            && af.range.start.col <= col
            && (col <= af.range.end.col || af.range.start.col <= t.range.start.col)
            && t.data_range().is_some_and(|d| af.range.end.row >= d.end.row)
            && (t.filter.is_empty() || af.criteria.iter().any(|(o, _)| *o == col - af.range.start.col))
    });
    Some(match sheet_filter {
        Some(af) => (true, col - af.range.start.col),
        None => (sh.autofilter.is_none() && t.filter.is_empty(), off),
    })
}

/// The values the table's filter currently lets through for the slicer's column; `None` when the
/// column is not filtered by values.
pub fn selection(wb: &Workbook, _sheet: usize, sl: &Slicer) -> Option<Vec<String>> {
    let (_, sh, t) = find_table(wb, &sl.table)?;
    let (on_sheet, off) = criterion_slot(sh, t, &sl.column)?;
    let criteria = if on_sheet { &sh.autofilter.as_ref()?.criteria } else { &t.filter };
    match criteria.iter().find(|(o, _)| *o == off) {
        Some((_, FilterCriterion::Values { values, .. })) => Some(values.clone()),
        // Another kind of filter (a number or text condition) is not a choice of buttons.
        Some(_) => sl.selected.clone(),
        None => None,
    }
}

fn key(v: &str) -> String {
    v.trim().to_lowercase()
}

/// One slicer button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlicerItem {
    pub value: String,
    pub selected: bool,
    /// False when the filters on other columns leave no row with this value: it is drawn dimmed.
    pub has_data: bool,
}

/// A slicer's buttons in display order: sorted, numbers by value, and the values the other filters
/// leave without data last.
pub fn items(wb: &Workbook, sheet: usize, sl: &Slicer) -> Vec<SlicerItem> {
    let mut values = column_values(wb, sheet, &sl.table, &sl.column);
    values.sort_by_cached_key(|v| {
        let number = v.trim().parse::<f64>().ok().filter(|n| n.is_finite());
        (number.is_none(), number.map(|n| if n == 0.0 { 0 } else { total_order_key(n) }), key(v))
    });
    if sl.descending {
        values.reverse();
    }
    let chosen: Option<std::collections::HashSet<String>> = selection(wb, sheet, sl).map(|s| s.iter().map(|v| key(v)).collect());
    // A header filter can name a value differently from its button (Show Formulas keeps the result,
    // the button its formatted text), so the buttons follow the rows that pass it.
    let passing = passing_values(wb, sl);
    let present = present_values(wb, sl);
    let mut out: Vec<SlicerItem> = values
        .into_iter()
        .map(|value| {
            let k = key(&value);
            // With a value filter on the column, what is on is what that filter lets through.
            let selected = match &passing {
                Some(passing) => passing.contains(&k),
                None => chosen.as_ref().is_none_or(|c| c.contains(&k)),
            };
            SlicerItem { selected, has_data: present.as_ref().is_none_or(|p| p.contains(&k)), value }
        })
        .collect();
    out.sort_by_key(|i| !i.has_data);
    out
}

/// Sorts like `f64::total_cmp`, as a key.
fn total_order_key(n: f64) -> i64 {
    let bits = n.to_bits() as i64;
    bits ^ (((bits >> 63) as u64) >> 1) as i64
}

/// The buttons with a row that passes the slicer column's own value filter; `None` without one,
/// or for a table without a header row, which is not filtered.
fn passing_values(wb: &Workbook, sl: &Slicer) -> Option<std::collections::HashSet<String>> {
    find_table(wb, &sl.table).filter(|(_, _, t)| t.header_row).and_then(|(_, sh, t)| {
        let (on_sheet, off) = criterion_slot(sh, t, &sl.column)?;
        let (range, criteria) = if on_sheet {
            let af = sh.autofilter.as_ref()?;
            (af.range, &af.criteria)
        } else {
            (RangeRef::new(t.range.start, CellRef::new(t.data_range()?.end.row, t.range.end.col)), &t.filter)
        };
        let criterion = criteria.iter().find(|(o, c)| *o == off && matches!(c, FilterCriterion::Values { .. }))?;
        let col = range.start.col.saturating_add(off);
        Some(
            super::data::rows_passing_criterion(wb, sh, range, criterion)
                .into_iter()
                .filter_map(|row| super::data::slicer_tile_text(wb, sh, CellRef::new(row, col)))
                .map(|v| key(&v))
                .collect(),
        )
    })
}

/// The values that still have a row once every other column's filter applies.
fn present_values(wb: &Workbook, sl: &Slicer) -> Option<std::collections::HashSet<String>> {
    let (_, sh, t) = find_table(wb, &sl.table)?;
    let off = column_offset(t, &sl.column)?;
    let dr = t.data_range()?;
    let range = RangeRef::new(t.range.start, CellRef::new(dr.end.row, t.range.end.col));
    let col = t.range.start.col.saturating_add(off);
    // Without a header row the range starts on data, which counts too.
    let first = if t.header_row { range.start.row.saturating_add(1) } else { range.start.row };
    Some(
        super::data::rows_passing_other_columns(wb, sh, range, first, off)
            .into_iter()
            .filter_map(|row| super::data::slicer_tile_text(wb, sh, CellRef::new(row, col)))
            .map(|v| key(&v))
            .collect(),
    )
}

/// A slicer's buttons as `(value, selected)`, in display order.
pub fn slicer_items(wb: &Workbook, sheet: usize, sl: &Slicer) -> Vec<(String, bool)> {
    items(wb, sheet, sl).into_iter().map(|i| (i.value, i.selected)).collect()
}

/// Writes `selected` as the filter of the slicer's column, shares it with the other slicers on that
/// column, and re-applies the filters. `None` removes the column's filter. The filter and the rows
/// are those of the table's sheet, wherever the slicer is.
fn set_selection(wb: &mut Workbook, sheet: usize, id: u32, selected: Option<Vec<String>>) -> Result<()> {
    let info = wb.sheet(sheet).and_then(|shown_on| {
        let sl = shown_on.slicers.iter().find(|s| s.id == id)?;
        let (home, sh, t) = find_table(wb, &sl.table)?;
        let (on_sheet, off) = criterion_slot(sh, t, &sl.column)?;
        // A table with only its header has no data rows, and its filter can still be cleared.
        let mut last_row = t.data_range().map_or(t.range.start.row, |d| d.end.row);
        // A loaded sheet filter may reach further down than the table: its rows are refreshed too.
        if let Some(af) = sh.autofilter.as_ref().filter(|_| on_sheet) {
            last_row = last_row.max(af.range.end.row);
        }
        Some((home, t.name.clone(), sl.column.clone(), last_row, t.range, off, on_sheet))
    });
    let Some((home, table, column, last_row, table_range, off, on_sheet)) = info else {
        return Err(bad("slicer", "the slicer's table or column no longer exists"));
    };
    let range = RangeRef::new(table_range.start, CellRef::new(last_row, table_range.end.col));
    let shared = |sl: &Slicer| sl.table.eq_ignore_ascii_case(&table) && sl.column.eq_ignore_ascii_case(&column);
    for i in 0..wb.sheets.len() {
        // Only the sheets that show such a slicer are written to.
        if wb.sheet(i).is_some_and(|sh| sh.slicers.iter().any(shared))
            && let Some(sh) = wb.sheet_mut(i)
        {
            for sl in sh.slicers.iter_mut().filter(|sl| shared(sl)) {
                sl.selected.clone_from(&selected);
            }
        }
    }
    let Some(sh) = wb.sheet_mut(home) else { return Ok(()) };
    let criteria = if on_sheet {
        &mut sh.autofilter.get_or_insert_with(|| AutoFilter { range: table_range, criteria: vec![] }).criteria
    } else {
        let Some(t) = sh.tables.iter_mut().find(|t| t.name.eq_ignore_ascii_case(&table)) else { return Ok(()) };
        &mut t.filter
    };
    criteria.retain(|(o, _)| *o != off);
    if let Some(values) = selected {
        let identities = values.iter().map(|v| super::data::slicer_identity_token(v)).collect();
        criteria.push((off, FilterCriterion::Values { values, blanks: false, identities }));
    }
    super::data::apply_all_filters_in(wb, home, range);
    Ok(())
}

fn insert_slicer(s: &mut Session, p: &Json) -> Result<Json> {
    // A table named by `table` is found on any sheet, as the other table commands find it, and the slicer goes on that
    // table's sheet. Looked up on the active sheet only, a named table on another sheet gave "Select a cell inside a
    // table first, or pass `table`" although `table` was passed.
    let named = match str_param(p, "table") {
        Some(name) => Some(s.doc()?.wb.table(name).ok_or_else(|| bad("insert.slicer", format!("no table named `{name}`")))?),
        None => None,
    };
    let sheet = match named {
        Some((si, _)) => si,
        None => target_sheet(s, p)?,
    };
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let t = match named {
        Some((_, ti)) => sh.tables.get(ti),
        None => sh.table_at(d.selection.active),
    }
    .ok_or_else(|| EngineError::Other("Select a cell inside a table first, or pass `table`.".into()))?;
    let find_column = |c: &str| {
        t.columns
            .iter()
            .find(|tc| tc.name.eq_ignore_ascii_case(c))
            .map(|tc| tc.name.clone())
            .ok_or_else(|| bad("insert.slicer", format!("table has no column `{c}`")))
    };
    let chosen: Vec<String> = match (p.get("fields").filter(|f| !f.is_null()), str_param(p, "column")) {
        (Some(fields), _) => {
            let fields = fields.as_array().ok_or_else(|| bad("insert.slicer", "`fields` must be a list of column names"))?;
            let mut out: Vec<String> = Vec::new();
            for f in fields {
                let name = find_column(f.as_str().ok_or_else(|| bad("insert.slicer", "`fields` must be a list of column names"))?)?;
                if !out.contains(&name) {
                    out.push(name);
                }
            }
            if out.is_empty() {
                return Err(bad("insert.slicer", "choose at least one field"));
            }
            out
        }
        (None, Some(c)) => vec![find_column(c)?],
        (None, None) => {
            // Default to the active cell's column within the table, else the first column.
            let idx = d.selection.active.col.checked_sub(t.range.start.col).map(|o| o as usize).filter(|o| *o < t.columns.len()).unwrap_or(0);
            vec![t.columns.get(idx).map(|tc| tc.name.clone()).ok_or_else(|| bad("insert.slicer", "the table has no columns"))?]
        }
    };
    let table = t.name.clone();
    let at = cell_param_on(s, p, "at", sheet)?
        .unwrap_or_else(|| CellRef::new(t.range.start.row, t.range.end.col.saturating_add(2).min(gridcraft_core::MAX_COLS - 1)));
    let columns = u32_param(p, "columns").unwrap_or(1).clamp(1, 20);
    let width = f64_param(p, "width").unwrap_or(168.0).clamp(60.0, 10000.0) as f32;
    let height = f64_param(p, "height").unwrap_or(200.0).clamp(60.0, 10000.0) as f32;
    // Several slicers cascade down and to the right, so each header stays reachable.
    // All hang from one cell (the header row, which filtering never hides) at growing offsets.
    let anchors: Vec<Anchor> = (0..chosen.len())
        .map(|i| {
            let step = (i % 16) as f32 * 28.0;
            Anchor { cell: at, dx: 4.0 + step, dy: 4.0 + step, width, height, mode: AnchorMode::MoveOnly }
        })
        .collect();
    let first_id = d.wb.next_object_id();
    let slicers: Vec<Slicer> = chosen
        .into_iter()
        .zip(anchors)
        .zip(first_id..)
        .map(|((column, anchor), id)| {
            let mut slicer = Slicer::new(id, table.clone(), column, anchor);
            slicer.columns = columns;
            slicer
        })
        .collect();
    let ids: Vec<u32> = slicers.iter().map(|x| x.id).collect();
    edit(s, |cx| {
        // A slicer added to an already filtered column starts with that column's selection.
        let selected: Vec<_> = slicers.iter().map(|x| selection(&cx.wb, sheet, x)).collect();
        let target = &mut cx.sheet_mut(sheet)?.slicers;
        for (mut slicer, selected) in slicers.into_iter().zip(selected) {
            slicer.selected = selected;
            target.push(slicer);
        }
        Ok(json!({"slicer": first_id, "slicers": ids}))
    })
}

/// The target slicer: by `slicer` id, else the last one on the active sheet.
fn find_slicer(s: &Session, p: &Json) -> Result<(usize, u32)> {
    let d = s.doc()?;
    let sh = d.wb.active().ok_or(EngineError::NoDocument)?;
    let idx = match u32_param(p, "slicer") {
        Some(id) => sh.slicers.iter().position(|x| x.id == id),
        None => sh.slicers.len().checked_sub(1),
    };
    idx.and_then(|i| sh.slicers.get(i).map(|x| (i, x.id))).ok_or_else(|| bad("slicer", "no slicer on this sheet"))
}

fn slicer_toggle(s: &mut Session, p: &Json) -> Result<Json> {
    let (idx, id) = find_slicer(s, p)?;
    let value = str_param(p, "value").ok_or_else(|| bad("slicer.toggle", "missing `value`"))?.to_string();
    let multi = bool_param(p, "multi").unwrap_or(false);
    let sheet = s.doc()?.wb.active_sheet();
    let (table, column, current) = {
        let d = s.doc()?;
        let sl = d.wb.active().and_then(|sh| sh.slicers.get(idx)).ok_or_else(|| bad("slicer.toggle", "no slicer"))?;
        // The buttons that are on, by their own text: what Ctrl+click adds to or takes from.
        let current = selection(&d.wb, sheet, sl)
            .map(|stored| if multi { items(&d.wb, sheet, sl).into_iter().filter(|i| i.selected).map(|i| i.value).collect() } else { stored });
        (sl.table.clone(), sl.column.clone(), current)
    };
    let all = column_values(&s.doc()?.wb, sheet, &table, &column);
    let trimmed_val = value.trim();
    if !all.iter().any(|v| v.trim().to_lowercase() == trimmed_val.to_lowercase()) {
        return Err(bad("slicer.toggle", "value is not in the column"));
    }
    let dedup_tiles = |items: Vec<String>| -> Vec<String> {
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        for item in items {
            let t = item.trim();
            if !t.is_empty() && seen.insert(t.to_lowercase()) {
                out.push(t.to_string());
            }
        }
        out
    };
    let normalized_current = current.map(dedup_tiles);
    let new_selected: Option<Vec<String>> = if multi {
        let mut set: Vec<String> = normalized_current.unwrap_or_else(|| all.clone());
        let before = set.len();
        set.retain(|x| x.trim().to_lowercase() != trimmed_val.to_lowercase());
        if set.len() == before {
            set.push(trimmed_val.to_string());
        }
        // Everything selected is the same as no filter.
        if set.len() == all.len() && all.iter().all(|a| set.iter().any(|x| x.trim().to_lowercase() == a.trim().to_lowercase())) {
            None
        } else {
            Some(set)
        }
    } else {
        // Single click: show only this value; clicking the sole selected value clears the filter.
        match &normalized_current {
            Some(set) if set.len() == 1 && set.iter().any(|x| x.trim().to_lowercase() == trimmed_val.to_lowercase()) => None,
            _ => Some(vec![trimmed_val.to_string()]),
        }
    };
    edit(s, |cx| {
        set_selection(&mut cx.wb, sheet, id, new_selected)?;
        cx.structural = true;
        Ok(Json::Null)
    })
}

fn slicer_select_all(s: &mut Session, p: &Json) -> Result<Json> {
    let (_, id) = find_slicer(s, p)?;
    let sheet = s.doc()?.wb.active_sheet();
    edit(s, |cx| {
        set_selection(&mut cx.wb, sheet, id, None)?;
        cx.structural = true;
        Ok(Json::Null)
    })
}

/// Whether `name` is one of the built-in slicer style names.
pub fn is_style_name(name: &str) -> bool {
    let number = |rest: &str, max: u32| rest.parse::<u32>().is_ok_and(|n| (1..=max).contains(&n) && rest == n.to_string());
    name.strip_prefix("SlicerStyleLight").is_some_and(|r| number(r, 6))
        || name.strip_prefix("SlicerStyleDark").is_some_and(|r| number(r, 6))
        || name.strip_prefix("SlicerStyleOther").is_some_and(|r| number(r, 2))
}

fn slicer_set(s: &mut Session, p: &Json) -> Result<Json> {
    let (_, first) = find_slicer(s, p)?;
    let ids: Vec<u32> = match p.get("ids") {
        None => vec![first],
        Some(ids) => serde_json::from_value(ids.clone()).map_err(|_| bad("slicer.set", "`ids` must be a list of slicer ids"))?,
    };
    let sheet = s.doc()?.wb.active_sheet();
    let style = str_param(p, "style").map(str::to_string);
    if let Some(style) = style.as_deref()
        && !is_style_name(style)
    {
        return Err(bad("slicer.set", "style must be SlicerStyleLight1-6, SlicerStyleDark1-6 or SlicerStyleOther1-2"));
    }
    let caption = str_param(p, "caption").map(|c| c.chars().take(255).collect::<String>());
    let size = |k: &str, lo: f64, hi: f64| f64_param(p, k).filter(|v| v.is_finite()).map(|v| v.clamp(lo, hi) as f32);
    let (width, height, button_height) = (size("width", 60.0, 10000.0), size("height", 40.0, 10000.0), size("buttonHeight", 12.0, 200.0));
    let button_width = size("buttonWidth", 1.0, 2000.0);
    let columns = u32_param(p, "columns").map(|c| c.clamp(1, 20));
    let (show_header, descending) = (bool_param(p, "showHeader"), bool_param(p, "descending"));
    edit(s, |cx| {
        let slicers = &mut cx.sheet_mut(sheet)?.slicers;
        if let Some(missing) = ids.iter().find(|id| !slicers.iter().any(|x| x.id == **id)) {
            return Err(bad("slicer.set", format!("no such slicer: {missing}")));
        }
        for sl in slicers.iter_mut().filter(|x| ids.contains(&x.id)) {
            if let Some(v) = &caption {
                sl.caption.clone_from(v);
            }
            if let Some(v) = &style {
                sl.style.clone_from(v);
            }
            sl.anchor.width = width.unwrap_or(sl.anchor.width);
            sl.anchor.height = height.unwrap_or(sl.anchor.height);
            sl.button_height = button_height.unwrap_or(sl.button_height);
            sl.columns = columns.unwrap_or(sl.columns);
            sl.show_header = show_header.unwrap_or(sl.show_header);
            sl.descending = descending.unwrap_or(sl.descending);
            // Last, as it depends on the columns and the header of each slicer.
            if let Some(button) = button_width {
                sl.anchor.width = sl.width_for_buttons(button).clamp(60.0, 10000.0);
            }
        }
        Ok(Json::Null)
    })
}

fn slicer_delete(s: &mut Session, p: &Json) -> Result<Json> {
    let (_, id) = find_slicer(s, p)?;
    let sheet = s.doc()?.wb.active_sheet();
    edit(s, |cx| {
        let shared = cx.wb.sheet(sheet).and_then(|sh| sh.slicers.iter().find(|x| x.id == id)).is_some_and(|x| {
            cx.wb
                .sheets
                .iter()
                .flat_map(|sh| &sh.slicers)
                .any(|o| o.id != id && o.table.eq_ignore_ascii_case(&x.table) && o.column.eq_ignore_ascii_case(&x.column))
        });
        // The last slicer on a column takes its filter with it.
        let connected = cx
            .wb
            .sheet(sheet)
            .and_then(|sh| sh.slicers.iter().find(|x| x.id == id))
            .is_some_and(|x| find_table(&cx.wb, &x.table).is_some_and(|(_, _, t)| t.column_index(&x.column).is_some()));
        if !shared && connected {
            set_selection(&mut cx.wb, sheet, id, None)?;
        }
        cx.sheet_mut(sheet)?.slicers.retain(|x| x.id != id);
        cx.structural = true;
        Ok(Json::Null)
    })
}
