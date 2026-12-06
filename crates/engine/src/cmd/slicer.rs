//! Slicers: on-sheet widgets that filter one column of a table by clicking value tiles.
//!
//! A slicer is a thin front-end over the existing filter machinery: its selection is written as a
//! [`FilterCriterion::Values`] into the target table's sheet [`AutoFilter`] and
//! [`super::data::apply_filter`] hides the rows. An imported slicer can live on a different sheet
//! than its table. Creating a slicer (`insert.slicer` / `table.insertSlicer`) applies no filter.

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::{Anchor, AnchorMode, AutoFilter, FilterCriterion, Slicer, Workbook};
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
            "{table?, column?: \"Region\", columns?: 1, at?: \"H2\", width?, height?}",
            has_doc,
            insert_slicer
        ),
        cmd!(
            "table.insertSlicer",
            "Insert Slicer",
            ["Table", "Tools"],
            None,
            "{table?, column?: \"Region\", columns?: 1, at?, width?, height?}",
            has_doc,
            insert_slicer
        ),
        cmd!("slicer.toggle", "Toggle Slicer Value", [], None, "{slicer?: id, value: \"East\", multi?: false}", has_doc, slicer_toggle),
        cmd!("slicer.selectAll", "Clear Slicer Filter", [], None, "{slicer?: id}", has_doc, slicer_select_all),
        cmd!("slicer.clear", "Clear Slicer Filter", [], None, "{slicer?: id}", has_doc, slicer_select_all),
        cmd!("slicer.delete", "Delete Slicer", [], None, "{slicer?: id}", has_doc, slicer_delete),
    ]
}

/// The table on the slicer's sheet, or the same named table elsewhere in the workbook.
fn table_target(wb: &Workbook, sheet: usize, table: &str) -> Option<(usize, usize)> {
    wb.sheet(sheet).and_then(|sh| sh.tables.iter().position(|t| t.name.eq_ignore_ascii_case(table))).map(|ti| (sheet, ti)).or_else(|| wb.table(table))
}

/// Distinct, non-blank display values of a table column, in first-seen order. Used to populate a
/// slicer's tiles and to detect "everything selected".
pub fn column_values(wb: &Workbook, sheet: usize, table: &str, column: &str) -> Vec<String> {
    let Some((si, ti)) = table_target(wb, sheet, table) else { return vec![] };
    let Some(sh) = wb.sheet(si) else { return vec![] };
    let t = &sh.tables[ti];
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

/// A slicer's tiles as `(value, selected)`, for the UI. `selected` is true for every tile when the
/// slicer has no filter (`selected == None`).
pub fn slicer_items(wb: &Workbook, sheet: usize, sl: &Slicer) -> Vec<(String, bool)> {
    column_values(wb, sheet, &sl.table, &sl.column)
        .into_iter()
        .map(|v| {
            let on = match &sl.selected {
                None => true,
                Some(set) => set.iter().any(|x| x.trim().to_lowercase() == v.trim().to_lowercase()),
            };
            (v, on)
        })
        .collect()
}

/// Resolves the table's sheet, index and column offset while the slicer still exists.
fn filter_target(wb: &Workbook, sheet: usize, sl: &Slicer) -> Option<(usize, usize, u32)> {
    let (si, ti) = table_target(wb, sheet, &sl.table)?;
    let col = wb.sheet(si)?.tables[ti].column_index(&sl.column)?;
    Some((si, ti, col as u32))
}

fn reapply_slicer(wb: &mut Workbook, sheet: usize, id: u32) {
    let Some(sl) = wb.sheet(sheet).and_then(|sh| sh.slicers.iter().find(|sl| sl.id == id)) else { return };
    if let Some(target) = filter_target(wb, sheet, sl) {
        update_slicer_filter(wb, target, sl.selected.clone());
    }
}

/// Changes only this slicer's criterion on its table's sheet. When activating a filter for
/// an imported table, move its saved criteria into the live filter rather than leaving the
/// old selection active on save or dropping filters on its other columns.
fn update_slicer_filter(wb: &mut Workbook, (sheet, ti, col): (usize, usize, u32), selected: Option<Vec<String>>) {
    let Some(sh) = wb.sheet_mut(sheet) else { return };
    let table = &mut sh.tables[ti];
    let range = RangeRef::new(table.range.start, table.data_range().map_or(table.range.end, |r| r.end));
    let af = sh.autofilter.get_or_insert_with(|| AutoFilter { range, criteria: std::mem::take(&mut table.filter) });
    table.filter.retain(|(off, _)| *off != col);
    let off = (table.range.start.col + col).saturating_sub(af.range.start.col);
    af.criteria.retain(|(o, _)| *o != off);
    if let Some(values) = selected {
        let identities = values.iter().map(|v| super::data::slicer_identity_token(v)).collect();
        af.criteria.push((off, FilterCriterion::Values { values, blanks: false, identities }));
    }
    super::data::apply_filter(wb, sheet);
}

/// Inserts a slicer for a table column on the active sheet or the named table's sheet.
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
    let column = match str_param(p, "column") {
        Some(c) => t
            .columns
            .iter()
            .find(|tc| tc.name.eq_ignore_ascii_case(c))
            .map(|tc| tc.name.clone())
            .ok_or_else(|| bad("insert.slicer", format!("table has no column `{c}`")))?,
        None => {
            // Default to the active cell's column within the table, else the first column.
            let idx = d.selection.active.col.checked_sub(t.range.start.col).map(|o| o as usize).filter(|o| *o < t.columns.len()).unwrap_or(0);
            t.columns.get(idx).map(|tc| tc.name.clone()).ok_or_else(|| bad("insert.slicer", "the table has no columns"))?
        }
    };
    let table = t.name.clone();
    let at = cell_param_on(s, p, "at", sheet)?
        .unwrap_or_else(|| CellRef::new(t.range.start.row, t.range.end.col.saturating_add(2).min(gridcraft_core::MAX_COLS - 1)));
    let columns = u32_param(p, "columns").unwrap_or(1).clamp(1, 10);
    let width = f64_param(p, "width").unwrap_or(168.0).clamp(60.0, 10000.0) as f32;
    let height = f64_param(p, "height").unwrap_or(200.0).clamp(60.0, 10000.0) as f32;
    let id = d.wb.next_object_id();
    let slicer = Slicer {
        id,
        table,
        column: column.clone(),
        caption: column,
        anchor: Anchor { cell: at, dx: 4.0, dy: 4.0, width, height, mode: AnchorMode::MoveOnly },
        selected: None,
        columns,
    };
    edit(s, |cx| {
        cx.sheet_mut(sheet)?.slicers.push(slicer);
        Ok(json!({"slicer": id}))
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
        (sl.table.clone(), sl.column.clone(), sl.selected.clone())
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
        if let Some(sl) = cx.sheet_mut(sheet)?.slicers.get_mut(idx) {
            sl.selected = new_selected;
        }
        reapply_slicer(&mut cx.wb, sheet, id);
        cx.structural = true;
        Ok(Json::Null)
    })
}

fn slicer_select_all(s: &mut Session, p: &Json) -> Result<Json> {
    let (idx, id) = find_slicer(s, p)?;
    let sheet = s.doc()?.wb.active_sheet();
    edit(s, |cx| {
        if let Some(sl) = cx.sheet_mut(sheet)?.slicers.get_mut(idx) {
            sl.selected = None;
        }
        reapply_slicer(&mut cx.wb, sheet, id);
        cx.structural = true;
        Ok(Json::Null)
    })
}

/// Deletes a slicer and clears its column filter criterion from the target table's sheet.
fn slicer_delete(s: &mut Session, p: &Json) -> Result<Json> {
    let (idx, id) = find_slicer(s, p)?;
    let wb = &s.doc()?.wb;
    let sheet = wb.active_sheet();
    let target = wb.active().and_then(|sh| filter_target(wb, sheet, &sh.slicers[idx]));
    edit(s, |cx| {
        cx.sheet_mut(sheet)?.slicers.retain(|x| x.id != id);
        if let Some(target) = target {
            update_slicer_filter(&mut cx.wb, target, None);
        }
        cx.structural = true;
        Ok(Json::Null)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    /// Verifies same-sheet and cross-sheet slicer filtering/clearing/deletion as well as missing-table fallbacks.
    fn cross_sheet_and_same_sheet_slicer_filters_clears_and_handles_missing_tables() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1:B4", "values": [["Region", "Quarter"], ["East", "Q1"], ["West", "Q2"], ["East", "Q2"]]}))
            .unwrap();
        s.execute("insert.table", json!({"range": "A1:B4", "name": "SalesTable"})).unwrap();
        let region_id = s.execute("insert.slicer", json!({"table": "SalesTable", "column": "Region"})).unwrap()["slicer"].as_u64().unwrap() as u32;
        s.execute("slicer.toggle", json!({"slicer": region_id, "value": "East", "multi": false})).unwrap();

        // 1. Same-sheet slicer on column 2 filters by Quarter, and deleting it preserves column 1's Region filter.
        let same_id = s.execute("insert.slicer", json!({"table": "SalesTable", "column": "Quarter"})).unwrap()["slicer"].as_u64().unwrap() as u32;
        s.execute("slicer.toggle", json!({"slicer": same_id, "value": "Q1", "multi": false})).unwrap();
        assert!(!s.doc().unwrap().wb.sheets[0].is_row_filtered(1), "East/Q1 matches both filters");
        assert!(s.doc().unwrap().wb.sheets[0].is_row_filtered(2), "West/Q2 filtered out");
        assert!(s.doc().unwrap().wb.sheets[0].is_row_filtered(3), "East/Q2 filtered out by Quarter slicer");
        s.execute("slicer.clear", json!({"slicer": same_id})).unwrap();
        assert!(!s.doc().unwrap().wb.sheets[0].is_row_filtered(3), "clearing Quarter slicer unhides East/Q2");
        assert!(s.doc().unwrap().wb.sheets[0].is_row_filtered(2), "Region filter on column 1 still hides West/Q2");
        s.execute("slicer.toggle", json!({"slicer": same_id, "value": "Q1", "multi": false})).unwrap();
        assert!(s.doc().unwrap().wb.sheets[0].is_row_filtered(3));
        s.execute("slicer.delete", json!({"slicer": same_id})).unwrap();
        assert!(!s.doc().unwrap().wb.sheets[0].is_row_filtered(3), "deleting Quarter slicer clears only Quarter criterion");
        assert!(s.doc().unwrap().wb.sheets[0].is_row_filtered(2), "deleting Quarter slicer preserves Region criterion on column 1");
        s.execute("slicer.delete", json!({"slicer": region_id})).unwrap();
        // 2. Cross-sheet slicer retargets and clears the saved selection on its table's sheet.
        s.execute("home.insertSheet", json!({"name": "Dashboard"})).unwrap();
        let id = 42;
        edit(&mut s, |cx| {
            let sh = cx.sheet_mut(0)?;
            sh.autofilter = None;
            sh.tables[0].filter = [(0, "East"), (1, "Q1")]
                .into_iter()
                .map(|(col, value)| (col, FilterCriterion::Values { values: vec![value.into()], blanks: false, identities: vec![] }))
                .collect();
            sh.rows.entry(2).or_default().hidden = true;
            sh.rows.entry(3).or_default().hidden = true;
            cx.sheet_mut(1)?.slicers.push(Slicer {
                id,
                table: "SalesTable".into(),
                column: "Quarter".into(),
                caption: "Quarter".into(),
                anchor: Anchor { cell: CellRef::new(1, 1), dx: 0.0, dy: 0.0, width: 160.0, height: 200.0, mode: AnchorMode::MoveOnly },
                selected: Some(vec!["Q1".into()]),
                columns: 1,
            });
            Ok(Json::Null)
        })
        .unwrap();
        let wb = &s.doc().unwrap().wb;
        assert_eq!(column_values(wb, 1, "SalesTable", "Quarter"), vec!["Q1".to_string(), "Q2".to_string()]);
        assert!(column_values(wb, 1, "NoSuchTable", "Quarter").is_empty());
        assert!(wb.sheets[0].is_row_filtered(3), "the saved Quarter criterion initially hides East/Q2");
        s.execute("slicer.clear", json!({"slicer": id})).unwrap();
        let sh = &s.doc().unwrap().wb.sheets[0];
        assert!(!sh.is_row_hidden(3), "clearing the imported slicer reveals East/Q2");
        assert!(sh.is_row_filtered(2), "the saved Region criterion still hides West/Q2");
        s.execute("selection.set", json!({"range": "Sheet1!A1"})).unwrap();
        s.execute("data.reapply", json!({})).unwrap();
        assert!(!s.doc().unwrap().wb.sheets[0].is_row_hidden(3), "reapply must not restore the stale Quarter filter");
        s.execute("selection.set", json!({"range": "Dashboard!A1"})).unwrap();
        s.execute("slicer.toggle", json!({"slicer": id, "value": "Q1", "multi": false})).unwrap();
        assert!(s.doc().unwrap().wb.sheets[0].is_row_filtered(3), "selecting Q1 on Dashboard filters East/Q2 on Sheet1");
        s.execute("slicer.delete", json!({"slicer": id})).unwrap();
        let sh = &s.doc().unwrap().wb.sheets[0];
        assert!(!sh.is_row_hidden(3), "deleting the Dashboard slicer clears Quarter on Sheet1");
        assert!(sh.is_row_filtered(2), "deleting the Dashboard slicer keeps Region on Sheet1");

        // 3. Unknown table on a slicer: reapply_slicer, selectAll, and delete are safe no-ops/removals.
        let orphan_id = 99;
        edit(&mut s, |cx| {
            cx.sheet_mut(1)?.slicers.push(Slicer {
                id: orphan_id,
                table: "MissingTable".into(),
                column: "Quarter".into(),
                caption: "Quarter".into(),
                anchor: Anchor { cell: CellRef::new(1, 1), dx: 0.0, dy: 0.0, width: 160.0, height: 200.0, mode: AnchorMode::MoveOnly },
                selected: Some(vec!["Q1".into()]),
                columns: 1,
            });
            Ok(Json::Null)
        })
        .unwrap();
        s.execute("slicer.selectAll", json!({"slicer": orphan_id})).unwrap();
        s.execute("slicer.delete", json!({"slicer": orphan_id})).unwrap();
        assert!(s.doc().unwrap().wb.sheets[1].slicers.is_empty());
    }
}
