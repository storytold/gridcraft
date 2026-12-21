use super::{
    Axis, Cell, CellRef, Ctx, Edit, EngineError, Formula, Json, MAX_ROWS, RangeRef, Result, Session, Sheet, Style, Table, TableColumn, TotalsFn, bad,
    block, bool_param, check_table_shift, edit, json, rewrite, shift_cell_features, str_param, target_range, target_sheet, with,
};

#[cfg(test)]
pub(super) fn compiled() -> bool {
    true
}

// ---------------------------------------------------------------- tables

pub(super) fn insert_table(s: &mut Session, p: &Json) -> Result<Json> {
    let r = block(s, p)?;
    let sheet = target_sheet(s, p)?;
    let d = s.doc()?;
    if d.wb.sheet(sheet).is_some_and(|sh| sh.tables.iter().any(|t| t.range.intersects(&r))) {
        return Err(EngineError::Other("A table can't overlap another table.".into()));
    }
    let arrays = |sh: &gridcraft_model::Sheet| {
        sh.cells.iter().any(|(_, x)| x.formula.as_ref().and_then(|f| f.array).is_some_and(|a| !a.is_single() && a.intersects(&r)))
    };
    if d.wb.sheet(sheet).is_some_and(arrays) {
        return Err(EngineError::Other("Multi-cell array formulas aren't allowed in tables.".into()));
    }
    if r.count() > 50_000_000 {
        return Err(bad("insert.table", "range too large"));
    }
    let header = bool_param(p, "header").unwrap_or_else(|| {
        let sh = d.wb.sheet(sheet);
        sh.is_some_and(|sh| (r.start.col..=r.end.col).all(|c| sh.value(CellRef::new(r.start.row, c)).is_text()) && r.height() > 1)
    });
    let name = str_param(p, "name")
        .map(str::to_string)
        .unwrap_or_else(|| (1..).map(|n| format!("Table{n}")).find(|n| d.wb.table(n).is_none()).unwrap_or_else(|| "Table".into()));
    if !valid_table_name(&name) {
        return Err(EngineError::Other("The name that you entered is not valid.".into()));
    }
    if d.wb.table(&name).is_some() || d.wb.names.iter().any(|n| n.name.eq_ignore_ascii_case(&name)) {
        return Err(EngineError::Other("The name entered already exists. Enter a unique name.".into()));
    }
    // Without a header row, the data moves down a row to make room for one: never a table with it.
    let moves_a_table = |sh: &gridcraft_model::Sheet| {
        sh.tables.iter().any(|t| t.range.end.row >= r.start.row && t.range.start.col <= r.end.col && t.range.end.col >= r.start.col)
    };
    if !header && d.wb.sheet(sheet).is_some_and(moves_a_table) {
        return Err(EngineError::Other("This operation isn't allowed: it would shift cells in a table on your worksheet.".into()));
    }
    let style = str_param(p, "style").unwrap_or("TableStyleMedium2").to_string();
    let id = d.wb.next_object_id();
    edit(s, |cx| {
        // Without a header row, insert one with generic names.
        let r = if header {
            r
        } else {
            let sh = cx.sheet_mut(sheet)?;
            // The header row pushes the data down one row: never off the end of the sheet.
            let last = RangeRef::new(CellRef::new(MAX_ROWS - 1, r.start.col), CellRef::new(MAX_ROWS - 1, r.end.col));
            if sh.cells.iter_range(last).any(|(_, x)| x.has_content()) {
                return Err(EngineError::Other("To prevent possible loss of data, cells can't be pushed off the end of the worksheet.".into()));
            }
            sh.cells.shift_rows_in_cols(r.start.col, r.end.col, r.start.row, 1);
            // Like Insert Cells > Shift down: move merges, conditional formats, notes, links and pictures, and re-point every formula
            // reference (on any sheet) at the cells that moved.
            let e = Edit::InsertCells { axis: Axis::Rows, range: RangeRef::new(r.start, CellRef::new(r.start.row, r.end.col)) };
            shift_cell_features(sh, &e);
            let name = sh.name.clone();
            rewrite(cx, &name, &e)?;
            let sh = cx.sheet_mut(sheet)?;
            for (i, c) in (r.start.col..=r.end.col).enumerate() {
                sh.set_value(CellRef::new(r.start.row, c), gridcraft_core::Value::text(format!("Column{}", i + 1)));
            }
            cx.structural = true;
            RangeRef::new(r.start, CellRef::new((r.end.row + 1).min(MAX_ROWS - 1), r.end.col))
        };
        let sh = cx.sheet_mut(sheet)?;
        // As in Excel, the table unmerges the merged cells it covers: a table can't hold them.
        let merged = sh.merges.len();
        sh.merges.retain(|m| !m.intersects(&r));
        if sh.merges.len() != merged {
            cx.structural = true;
        }
        let sh = cx.sheet_mut(sheet)?;
        let mut names: Vec<String> = Vec::new();
        // Lower-case names taken, and the next suffix for each header, so that thousands of equal
        // headers don't take cubic time.
        let mut taken = std::collections::HashSet::new();
        let mut next_suffix = std::collections::HashMap::new();
        for c in r.start.col..=r.end.col {
            let mut n = sh.value(CellRef::new(r.start.row, c)).display();
            if n.is_empty() {
                n = format!("Column{}", c - r.start.col + 1);
            }
            let base = n.clone();
            let key = base.to_ascii_lowercase();
            let mut k = next_suffix.get(&key).copied().unwrap_or(2);
            while taken.contains(&n.to_ascii_lowercase()) {
                n = format!("{base}{k}");
                k += 1;
            }
            next_suffix.insert(key, k);
            taken.insert(n.to_ascii_lowercase());
            // Headers are text.
            sh.set_value(CellRef::new(r.start.row, c), gridcraft_core::Value::text(n.as_str()));
            names.push(n);
        }
        sh.tables.push(Table {
            id,
            name: name.clone(),
            range: r,
            header_row: true,
            totals_row: false,
            columns: names
                .into_iter()
                .map(|n| TableColumn { name: n, totals: TotalsFn::None, totals_label: None, formula: None, unique_name: None, xml: None })
                .collect(),
            style,
            banded_rows: true,
            banded_cols: false,
            first_col: false,
            last_col: false,
            filter_button: true,
            filter: vec![],
            table_type: None,
            connection_id: None,
        });
        cx.structural = true;
        Ok(json!({"table": name, "range": r.a1()}))
    })
}

/// Format as Table inside a table restyles that table, as in Excel; elsewhere it makes a new one.
pub(super) fn format_as_table(s: &mut Session, p: &Json) -> Result<Json> {
    // Without a range, the active area decides (as in insert_table), not the first one.
    let r = if p.get("range").is_some() { target_range(s, p)? } else { s.doc()?.selection.current() };
    let sheet = target_sheet(s, p)?;
    let inside = s.doc()?.wb.sheet(sheet).and_then(|sh| sh.tables.iter().find(|t| t.range.contains_range(&r))).map(|t| (t.name.clone(), t.range));
    match inside {
        Some((table, range)) => {
            table_style(s, &with(p, "table", json!(table)))?;
            Ok(json!({"table": table, "range": range.a1()}))
        }
        None => insert_table(s, p),
    }
}

fn find_table(s: &Session, p: &Json) -> Result<(usize, usize)> {
    let d = s.doc()?;
    if let Some(n) = str_param(p, "table") {
        return d.wb.table(n).ok_or_else(|| bad("table", format!("no table named `{n}`")));
    }
    let sheet = d.wb.active_sheet();
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let ti = sh
        .tables
        .iter()
        .position(|t| t.range.contains(d.selection.active))
        .ok_or_else(|| EngineError::Disabled("table".into(), "select a cell in a table".into()))?;
    Ok((sheet, ti))
}

pub(super) fn table_flag(s: &mut Session, p: &Json, which: &str) -> Result<Json> {
    let (si, ti) = find_table(s, p)?;
    let on = bool_param(p, "on");
    edit(s, |cx| {
        let sh = cx.sheet_mut(si)?;
        let Some(t) = sh.tables.get_mut(ti) else { return Ok(Json::Null) };
        match which {
            "totals" => {
                let v = on.unwrap_or(!t.totals_row);
                if v != t.totals_row {
                    if v && t.range.end.row.saturating_add(1) >= MAX_ROWS {
                        return Err(EngineError::Other("There's no room below the table for the total row.".into()));
                    }
                    t.totals_row = v;
                    if v {
                        t.range.end.row += 1;
                        if let Some(first) = t.columns.first_mut() {
                            first.totals_label = Some("Total".into());
                        }
                        if t.columns.len() > 1
                            && let Some(last) = t.columns.last_mut()
                            && last.totals == TotalsFn::None
                        {
                            last.totals = TotalsFn::Sum;
                        }
                    } else {
                        let row = t.range.end.row;
                        t.range.end.row = t.range.end.row.saturating_sub(1);
                        let (c0, c1) = (t.range.start.col, t.range.end.col);
                        for c in c0..=c1 {
                            sh.remove_cell(CellRef::new(row, c));
                        }
                    }
                    write_totals(sh, ti);
                    cx.structural = true;
                }
            }
            "bandedRows" => t.banded_rows = on.unwrap_or(!t.banded_rows),
            "bandedCols" => t.banded_cols = on.unwrap_or(!t.banded_cols),
            "firstCol" => t.first_col = on.unwrap_or(!t.first_col),
            "lastCol" => t.last_col = on.unwrap_or(!t.last_col),
            _ => {}
        }
        Ok(Json::Null)
    })
}

/// Header Row, as Excel: turning it off drops the header row from the table (the range starts one
/// row lower and the header cells are cleared), removes the filter, and keeps the column names in
/// the table definition. Turning it back on restores the row, writes those names into it and shows
/// the filter buttons again; when the row above is taken (or the table starts in row 1) a row's
/// worth of cells is inserted for the header instead of refusing.
pub(super) fn table_header(s: &mut Session, p: &Json, on: Option<bool>) -> Result<Json> {
    let (si, ti) = find_table(s, p)?;
    // Turning the header off removes the table's filter and can reveal the rows it hid, which a
    // protected sheet allows only with the Filtering permission, as Data › Filter does.
    let Some((clears_filter, restores_filter)) = s.doc()?.wb.sheet(si).and_then(|sh| {
        sh.tables.get(ti).map(|t| {
            let want = on.unwrap_or(!t.header_row);
            // The Filter Button arrows are the table's filter too: turning the header off removes
            // them even when no criteria are active. Turning it on restores them, which also
            // changes what Filtering allows on a protected sheet.
            (!want && t.header_row, want && !t.header_row)
        })
    }) else {
        return Ok(Json::Null);
    };
    if clears_filter || restores_filter {
        crate::cmd::refuse_unless_allowed(s, si, "Filtering", |p| p.autofilter)?;
    }
    // The insertion path moves cells, so a cut waiting in the clipboard would paste from cells
    // that moved: the copy mode is cancelled when the edit succeeds, as Insert Cells does.
    let mut inserted = false;
    let out = edit(s, |cx| {
        let Some(t) = cx.wb.sheet(si).and_then(|sh| sh.tables.get(ti)) else { return Ok(Json::Null) };
        let want = on.unwrap_or(!t.header_row);
        if want == t.header_row {
            return Ok(Json::Null);
        }
        let c0 = t.range.start.col;
        let c1 = t.range.end.col;
        if want {
            let start = t.range.start.row;
            let names: Vec<String> = t.columns.iter().map(|c| c.name.clone()).collect();
            // The row above can take the header when it exists, holds nothing in the table's
            // columns, doesn't belong to another table and is not part of a merge or a spill: a
            // merge covering the header's cells would take two column names into one merged
            // area, and a name written into a spilled cell would break the spill.
            let free_above = start.checked_sub(1).is_some_and(|row| {
                cx.wb.sheet(si).is_some_and(|sh| {
                    (c0..=c1).all(|c| {
                        !sh.tables.iter().enumerate().any(|(i, o)| i != ti && o.range.contains(CellRef::new(row, c)))
                            && sh.cell(CellRef::new(row, c)).is_none_or(|x| x.formula.is_none() && x.py.is_none() && x.value.is_empty())
                            && sh.spill_anchor(CellRef::new(row, c)).is_none()
                    }) && !sh.merges.iter().any(|m| m.start.row <= row && row <= m.end.row && m.start.col <= c1 && c0 <= m.end.col)
                })
            });
            if free_above {
                let new_start = start.saturating_sub(1);
                let Some(t) = cx.wb.sheet_mut(si).and_then(|sh| sh.tables.get_mut(ti)) else { return Ok(Json::Null) };
                t.range.start.row = new_start;
                t.header_row = true;
                t.filter_button = true;
                let Some(sh) = cx.wb.sheet_mut(si) else { return Ok(Json::Null) };
                for (i, name) in names.iter().enumerate() {
                    sh.set_value(CellRef::new(new_start, c0 + i as u32), gridcraft_core::Value::text(name.as_str()));
                }
            } else {
                // Excel inserts a row's worth of cells over the table's columns and shifts the
                // table down, keeping whatever sits above it (a value typed in A1 stays in A1).
                let e = Edit::InsertCells { axis: Axis::Rows, range: RangeRef::new(CellRef::new(start, c0), CellRef::new(start, c1)) };
                let name = {
                    let sh = cx.wb.sheet(si).ok_or(EngineError::NoDocument)?;
                    check_table_shift(sh, &e)?;
                    let bottom = RangeRef::new(CellRef::new(MAX_ROWS - 1, c0), CellRef::new(MAX_ROWS - 1, c1));
                    let last_row_has_note = sh.comments.keys().any(|c| c.row == MAX_ROWS - 1 && (c0..=c1).contains(&c.col));
                    if last_row_has_note || sh.cells.iter_range(bottom).any(|(_, x)| x.formula.is_some() || x.py.is_some() || !x.value.is_empty()) {
                        return Err(EngineError::Other(
                            "To prevent possible loss of data, Excel cannot shift nonblank cells off of the worksheet.".into(),
                        ));
                    }
                    // A table that moves down with the shift must stay on the sheet: the shift
                    // drops a table whose last row would pass the last row, and the command
                    // would report success with the table gone.
                    for t in &sh.tables {
                        let moves = t.range.end.row >= start && t.range.start.col <= c1 && t.range.end.col >= c0;
                        if moves && t.range.end.row >= MAX_ROWS - 1 {
                            return Err(EngineError::Other("There's no room below the table for the header row.".into()));
                        }
                    }
                    // The header is written into the row the table shifts out of: a spilled
                    // formula covering it would break, so the header is refused there.
                    if (c0..=c1).any(|c| sh.spill_anchor(CellRef::new(start, c)).is_some()) {
                        return Err(EngineError::Other("A spilled formula covers the row the header would take.".into()));
                    }
                    // A merge that only partly overlaps the inserted cells would be split: its
                    // text moves while part of the merged area stays behind.
                    let split = sh.merges.iter().any(|m| {
                        m.end.row >= start && m.start.col <= c1 && m.end.col >= c0 && !(m.start.row >= start && m.start.col >= c0 && m.end.col <= c1)
                    });
                    if split {
                        return Err(EngineError::Other("A merged area would be split by the inserted header row.".into()));
                    }
                    // A standalone filter that only partly overlaps the inserted columns would
                    // shift some of its rows: refuse rather than misalign its range.
                    let split_filter = sh.autofilter.as_ref().is_some_and(|a| {
                        a.range.end.row >= start
                            && a.range.start.col <= c1
                            && a.range.end.col >= c0
                            && !(a.range.start.col >= c0 && a.range.end.col <= c1)
                    });
                    if split_filter {
                        return Err(EngineError::Other("A filtered list would be split by the inserted header row.".into()));
                    }
                    // A legacy array whose range is only partly in the shifted columns would have
                    // its formula cell move without its declared range.
                    let shift_rect = RangeRef::new(CellRef::new(start, c0), CellRef::new(MAX_ROWS - 1, c1));
                    let split_array = sh.cells.iter().any(|(_, cell)| {
                        cell.formula.as_ref().and_then(|f| f.array).is_some_and(|a| {
                            a.intersects(&shift_rect)
                                && (!(a.start.row >= start && a.start.col >= c0 && a.end.col <= c1) || a.end.row >= MAX_ROWS - 1)
                        })
                    });
                    if split_array {
                        return Err(EngineError::Other("An array formula would be split by the inserted header row.".into()));
                    }
                    // A dynamic spill that only partly overlaps the shifted columns would be
                    // blocked when its anchor moves.
                    let split_spill = sh.spill_ranges.values().any(|r| {
                        r.intersects(&shift_rect) && (!(r.start.row >= start && r.start.col >= c0 && r.end.col <= c1) || r.end.row >= MAX_ROWS - 1)
                    });
                    if split_spill {
                        return Err(EngineError::Other("A spill would be split by the inserted header row.".into()));
                    }
                    sh.name.clone()
                };
                let sh = cx.sheet_mut(si)?;
                sh.cells.shift_rows_in_cols(c0, c1, start, 1);
                shift_cell_features(sh, &e);
                rewrite(cx, &name, &e)?;
                let Some(t) = cx.wb.sheet_mut(si).and_then(|sh| sh.tables.get_mut(ti)) else { return Ok(Json::Null) };
                t.range.start.row = start;
                t.header_row = true;
                t.filter_button = true;
                let Some(sh) = cx.wb.sheet_mut(si) else { return Ok(Json::Null) };
                for (i, name) in names.iter().enumerate() {
                    sh.set_value(CellRef::new(start, c0 + i as u32), gridcraft_core::Value::text(name.as_str()));
                }
                // The shift moved other records (and any filtered table below) down: their filters
                // must hide the same records again, not the rows those records used to sit on.
                // Without the Filtering grant the reapply would change row visibility the sheet
                // owner did not allow, so it is left as the merge base had it.
                let may_filter = cx.wb.sheet(si).and_then(|sh| sh.protection.as_ref()).is_none_or(|p| p.autofilter);
                if may_filter {
                    // After the commit recalculates: a moved formula may now have a new value.
                    cx.reapply_filters.push((si, c0, c1, start));
                }
                inserted = true;
            }
        } else {
            let old_start = t.range.start.row;
            let data_end = t.range.end.row.saturating_sub(t.totals_row as u32);
            if data_end <= old_start {
                return Err(EngineError::Other("A table without data rows needs its header row.".into()));
            }
            clear_table_filter(cx, si, ti);
            let Some(t) = cx.wb.sheet_mut(si).and_then(|sh| sh.tables.get_mut(ti)) else { return Ok(Json::Null) };
            t.range.start.row = old_start + 1;
            t.header_row = false;
            t.filter_button = false;
            let Some(sh) = cx.wb.sheet_mut(si) else { return Ok(Json::Null) };
            for c in c0..=c1 {
                sh.remove_cell(CellRef::new(old_start, c));
            }
            // The contextual tab follows an active cell: keep it inside the table when the header
            // row it was in just disappeared. `cx.sel` belongs to the active sheet, so a table on
            // another sheet must not move it.
            if cx.wb.active_sheet() == si && cx.sel.active.row == old_start && (c0..=c1).contains(&cx.sel.active.col) {
                let at = CellRef::new(old_start + 1, cx.sel.active.col);
                *cx.sel = crate::selection::Selection { active: at, anchor: at, ranges: vec![RangeRef::new(at, at)] };
            }
        }
        cx.structural = true;
        Ok(Json::Null)
    })?;
    if inserted {
        // The cells a cut recorded have moved, so the cut is over: the clipboard is left as it
        // was when the edit failed.
        crate::cmd::sheet::cancel_copy_mode(s);
    }
    Ok(out)
}

/// Filter Button: shows or hides the header dropdowns, as the Table Design box does. Hiding them
/// keeps the criteria and the hidden rows; Data › Filter removes the filter. It needs a header row.
pub(super) fn table_filter_button(s: &mut Session, p: &Json, on: Option<bool>) -> Result<Json> {
    let (si, ti) = find_table(s, p)?;
    // The dropdowns are the table filter's control: changing them is Filtering, as Data › Filter
    // is, and a protected sheet without that grant must not be able to clear the header guard.
    crate::cmd::refuse_unless_allowed(s, si, "Filtering", |p| p.autofilter)?;
    edit(s, |cx| {
        let want = on.unwrap_or(!cx.wb.sheet(si).and_then(|sh| sh.tables.get(ti)).is_some_and(|t| t.filter_button));
        set_table_filter_button(cx, si, ti, want)?;
        Ok(json!({"on": want}))
    })
}

/// Applies Filter Button for the Table Design checkbox: it only shows or hides the header
/// dropdowns. The criteria and the rows they hide stay as they are; removing the filter is
/// Data › Filter (`toggle_filter`), which also reveals the rows.
pub(crate) fn set_table_filter_button(cx: &mut Ctx, si: usize, ti: usize, want: bool) -> Result<()> {
    let Some((header, current)) = cx.wb.sheet(si).and_then(|sh| sh.tables.get(ti)).map(|t| (t.header_row, t.filter_button)) else {
        return Ok(());
    };
    if want && !header {
        return Err(EngineError::Disabled("table.filterButton".into(), "turn Header Row on first".into()));
    }
    if want == current {
        return Ok(());
    }
    if let Some(t) = cx.wb.sheet_mut(si).and_then(|sh| sh.tables.get_mut(ti)) {
        t.filter_button = want;
    }
    cx.structural = true;
    Ok(())
}

/// Clears a table's filter (its own `Table::filter` and a sheet AutoFilter covering it) and
/// reveals the rows those criteria hid. Evaluation is shared with `apply_filter`, so manually
/// hidden rows that pass the criteria are left hidden; rows the filters that stay in place (the
/// sheet AutoFilter or another table's criteria) exclude stay hidden too.
pub(crate) fn clear_table_filter(cx: &mut Ctx, si: usize, ti: usize) {
    let Some((full, table_filter, filter_range)) =
        cx.wb.sheet(si).and_then(|sh| sh.tables.get(ti)).map(|t| (t.range, t.filter.clone(), t.filter_range()))
    else {
        return;
    };
    let af = cx.wb.sheet(si).and_then(|sh| sh.autofilter.clone());
    // The sheet AutoFilter hosted on this table's header row is the table's filter too: the
    // install path accepts a filter that starts on the table's first row and lies inside its
    // columns, so the removal path must accept the same ranges. A filter narrower than the
    // table's width is still the table's filter.
    let hosted = af.as_ref().is_some_and(|a| a.range.start.row == full.start.row && full.contains(a.range.start) && full.contains(a.range.end));
    // The rows the removed filter covered: the span below its header. A row whose value changed
    // since the filter was applied no longer fails its criteria, but the filter hid it, so it is
    // revealed with the rest.
    let mut covered: std::collections::HashSet<u32> = std::collections::HashSet::new();
    if !table_filter.is_empty()
        && let Some(r) = filter_range
    {
        covered.extend(r.start.row.saturating_add(1)..=r.end.row);
    }
    if hosted
        && let Some(a) = &af
        && !a.criteria.is_empty()
    {
        covered.extend(a.range.start.row.saturating_add(1)..=a.range.end.row);
    }
    let saved_af = if hosted { None } else { af };
    // Rows the filters that stay in place exclude must stay hidden: the retained sheet AutoFilter
    // and every other table's saved criteria (over its filter span, so a totals row is not
    // evaluated). Evaluate them without touching row state, so a manually hidden row that passes
    // them keeps its own state.
    let mut excluded: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let candidates: Vec<u32> = covered.iter().copied().collect();
    if !candidates.is_empty()
        && let Some(sh) = cx.wb.sheet(si)
    {
        if let Some(a) = &saved_af
            && !a.criteria.is_empty()
        {
            excluded.extend(crate::cmd::data::criteria_hide_candidate_rows(&cx.wb, sh, a.range, &a.criteria, &candidates));
        }
        let others = sh
            .tables
            .iter()
            .enumerate()
            .filter(|(i, t)| *i != ti && !t.filter.is_empty())
            .filter_map(|(_, t)| t.filter_range().map(|r| (r, t.filter.clone())));
        for (range, criteria) in others {
            excluded.extend(crate::cmd::data::criteria_hide_candidate_rows(&cx.wb, sh, range, &criteria, &candidates));
        }
    }
    let Some(sh) = cx.wb.sheet_mut(si) else { return };
    sh.autofilter = saved_af;
    if let Some(t) = sh.tables.get_mut(ti) {
        t.filter.clear();
    }
    for row in &covered {
        // A row a filter that stays in place excludes keeps its state, and a row the user hid by
        // hand is not the filter's to reveal.
        if excluded.contains(row) {
            continue;
        }
        if let Some(info) = sh.rows.get_mut(row) {
            if info.manual || info.advanced {
                // The removed filter no longer owns the row, even though the hide stays.
                info.filtered = false;
                continue;
            }
            info.hidden = false;
            info.filtered = false;
        }
    }
    // The filters that stay in place keep the rows they exclude hidden, but only the rows the
    // removed filter covered: a retained filter elsewhere on the sheet is not this table's
    // business, and its criteria need not have been reapplied since.
    for row in covered.iter().filter(|row| excluded.contains(row)) {
        // A retained filter keeps an already-hidden row hidden; it does not newly hide a visible
        // row whose value changed since the filter was applied.
        if let Some(e) = sh.rows.get_mut(row)
            && e.hidden
            && !e.manual
        {
            e.filtered = true;
        }
    }
}

/// Writes the totals row cells (labels and SUBTOTAL formulas).
fn write_totals(sh: &mut Sheet, ti: usize) {
    let Some(t) = sh.tables.get(ti).cloned() else { return };
    if !t.totals_row {
        return;
    }
    let row = t.range.end.row;
    for (i, col) in t.columns.iter().enumerate() {
        let c = CellRef::new(row, t.range.start.col + i as u32);
        if let Some(code) = col.totals.subtotal_code() {
            let f = format!("=SUBTOTAL({code},{}[{}])", t.name, col.name);
            sh.set_cell(
                c,
                Cell { formula: Some(std::sync::Arc::new(Formula::new(&f))), value: gridcraft_core::Value::Empty, style: sh.style_id(c), py: None },
            );
        } else if let Some(l) = &col.totals_label {
            sh.set_value(c, gridcraft_core::Value::text(l.as_str()));
        } else {
            sh.remove_cell(c);
        }
    }
}

pub(super) fn table_total_fn(s: &mut Session, p: &Json) -> Result<Json> {
    let (si, ti) = find_table(s, p)?;
    let col = str_param(p, "column").ok_or_else(|| bad("table.totalFunction", "missing `column`"))?.to_string();
    let f = match str_param(p, "function").unwrap_or("sum") {
        "average" => TotalsFn::Average,
        "count" => TotalsFn::Count,
        "countNums" => TotalsFn::CountNums,
        "max" => TotalsFn::Max,
        "min" => TotalsFn::Min,
        "stdDev" => TotalsFn::StdDev,
        "var" => TotalsFn::Var,
        "none" => TotalsFn::None,
        _ => TotalsFn::Sum,
    };
    edit(s, |cx| {
        let sh = cx.sheet_mut(si)?;
        if let Some(t) = sh.tables.get_mut(ti)
            && let Some(i) = t.column_index(&col)
            && let Some(c) = t.columns.get_mut(i)
        {
            c.totals = f;
        }
        write_totals(sh, ti);
        cx.structural = true;
        Ok(Json::Null)
    })
}

pub(super) fn table_style(s: &mut Session, p: &Json) -> Result<Json> {
    let (si, ti) = find_table(s, p)?;
    let style = str_param(p, "style").unwrap_or("TableStyleMedium2").to_string();
    edit(s, |cx| {
        if let Some(t) = cx.sheet_mut(si)?.tables.get_mut(ti) {
            t.style = style.clone();
        }
        Ok(Json::Null)
    })
}

/// Table names follow the Microsoft name rules, as the xlsx writer does: letters, digits, `_` and `.`,
/// starting with a letter, `_` or `\`, and at most 255 characters. Anything else (a hyphen, say) would
/// read as an operator inside a structured reference, and the writer would rename the table on save.
fn valid_table_name(name: &str) -> bool {
    name.chars().count() <= 255
        && name.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '\\')
        && CellRef::parse(name).is_none()
        && !crate::cmd::formulas::is_r1c1(name)
        && name.chars().enumerate().all(|(i, c)| c.is_alphanumeric() || c == '_' || c == '.' || (i == 0 && c == '\\'))
}

pub(super) fn table_rename(s: &mut Session, p: &Json) -> Result<Json> {
    let (si, ti) = find_table(s, p)?;
    let name = str_param(p, "name").ok_or_else(|| bad("table.rename", "missing `name`"))?.to_string();
    if !valid_table_name(&name) {
        return Err(EngineError::Other("The name that you entered is not valid.".into()));
    }
    let wb = &s.doc()?.wb;
    if wb.table(&name).is_some_and(|x| x != (si, ti)) || wb.names.iter().any(|n| n.name.eq_ignore_ascii_case(&name)) {
        return Err(EngineError::Other("The name entered already exists. Enter a unique name.".into()));
    }
    edit(s, |cx| {
        let old = cx.wb.sheet(si).and_then(|sh| sh.tables.get(ti)).map(|t| t.name.clone()).unwrap_or_default();
        if let Some(t) = cx.sheet_mut(si)?.tables.get_mut(ti) {
            t.name = name.clone();
        }
        // Every reference to the table follows the rename. A bare name that is also a defined
        // name where it is held resolves to the defined name, so it is not the table; in a
        // workbook name, that is a workbook-level defined name.
        let shadowed: Vec<bool> = (0..cx.wb.sheets.len()).map(|i| cx.wb.name(&old, i).is_some()).collect();
        let shadowed_in_book = cx.wb.names.iter().any(|n| n.scope.is_none() && n.name.eq_ignore_ascii_case(&old));
        let sheet_of: std::collections::HashMap<String, usize> =
            cx.wb.sheets.iter().enumerate().map(|(i, s)| (s.name.to_ascii_lowercase(), i)).collect();
        let rename = |sheet: Option<usize>, e: gridcraft_formula::Expr| {
            let shadow = sheet.map_or(shadowed_in_book, |i| shadowed.get(i).copied().unwrap_or(false));
            e.map(&mut |x| match x {
                gridcraft_formula::Expr::Struct(mut st) if st.table.eq_ignore_ascii_case(&old) => {
                    st.table = name.clone();
                    gridcraft_formula::Expr::Struct(st)
                }
                gridcraft_formula::Expr::Name(n) if !shadow && n.eq_ignore_ascii_case(&old) => gridcraft_formula::Expr::Name(name.clone()),
                o => o,
            })
        };
        cx.wb.rewrite_references(&|host, e| rename(host.sheet, e));
        // A bare PivotTable source binds to a table before a defined name (`pivot::resolve_source`),
        // so a defined name with the old name doesn't shadow it: it follows the rename regardless.
        for i in 0..cx.wb.sheets.len() {
            let names_old = |src: &str| src.trim().trim_start_matches('=').trim().eq_ignore_ascii_case(&old);
            if !cx.wb.sheet(i).is_some_and(|sh| sh.pivots.iter().any(|pt| names_old(&pt.source))) {
                continue;
            }
            for pt in &mut cx.sheet_mut(i)?.pivots {
                if names_old(&pt.source) {
                    pt.source = name.clone();
                }
            }
        }
        crate::cmd::edit::rewrite_python_refs(&mut cx.wb, &|host, e| rename(sheet_of.get(&host.to_ascii_lowercase()).copied(), e))?;
        cx.structural = true;
        Ok(Json::Null)
    })
}

pub(super) fn table_convert(s: &mut Session, p: &Json) -> Result<Json> {
    let (si, ti) = find_table(s, p)?;
    edit(s, |cx| {
        // Apply the table look as plain formatting, then drop the table.
        let wb = &mut cx.wb;
        let Some(t) = wb.sheet(si).and_then(|sh| sh.tables.get(ti)).cloned() else { return Ok(Json::Null) };
        let looks: Vec<(CellRef, Style)> = t.range.iter().map(|c| (c, crate::tables::table_cell_style(wb, si, &t, c))).collect();
        for (c, st) in looks {
            let id = wb.styles.intern(st);
            if let Some(sh) = wb.sheet_mut(si) {
                sh.set_style(c, id);
            }
        }
        if let Some(sh) = wb.sheet_mut(si) {
            sh.tables.remove(ti);
        }
        cx.structural = true;
        Ok(Json::Null)
    })
}
