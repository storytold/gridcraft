use super::{
    Cell, CellRef, EngineError, Json, RangeRef, Result, Session, bad, bool_param, cell_param_on, col_param, data_target, edit, guess_header, json,
    ok, str_param, target_range, target_sheet,
};

// ---------------------------------------------------------------- tools

/// Most cells (rows times compared columns) one Remove Duplicates call reads.
const MAX_COMPARED_CELLS: u64 = 50_000_000;

pub(super) fn remove_duplicates(s: &mut Session, p: &Json) -> Result<Json> {
    let (sheet, r) = data_target(s, p, "data.removeDuplicates")?;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    // Rows and columns past the data are blank: only the part with data is compared (whole
    // columns compared a million blank rows and reported them as removed duplicates).
    let r = sh.used_range().and_then(|u| r.intersection(&u)).unwrap_or(RangeRef::cell(r.start));
    let header = bool_param(p, "header").unwrap_or_else(|| guess_header(&d.wb, sh, r));
    let cols: Vec<u32> = p
        .get("columns")
        .and_then(Json::as_array)
        .map(|a| a.iter().filter_map(|c| col_param(Some(c), r.start.col)).collect())
        .unwrap_or_else(|| (r.start.col..=r.end.col).collect());
    // With no column to compare, every row key is empty: the first row would survive and every
    // other row would be deleted as a duplicate. A column outside the range compares data the
    // user didn't select. Excel refuses both.
    if cols.is_empty() || cols.iter().any(|c| !(r.start.col..=r.end.col).contains(c)) {
        return Err(bad("data.removeDuplicates", "`columns` must name at least one column of the range"));
    }
    // Rows are compared one by one, so a sparse sheet's enclosing rectangle is bounded like a list.
    if r.count() > MAX_COMPARED_CELLS {
        return Err(bad("data.removeDuplicates", "the range is too large"));
    }
    let start = r.start.row + header as u32;
    // If the range covers a table's columns, exclude its totals row from duplicate comparison and
    // shrink the table (moving its totals row up) when trailing data rows are removed. A range
    // that stops above the totals row leaves it where it is, so references to it keep reading it.
    let table_match = sh.tables.iter().enumerate().find_map(|(ti, t)| {
        if r.start.col == t.range.start.col && r.end.col == t.range.end.col && r.start.row >= t.range.start.row && r.end.row <= t.range.end.row {
            let data_end = if t.totals_row { t.range.end.row.saturating_sub(1) } else { t.range.end.row };
            let dedup_end = if t.totals_row && r.end.row == t.range.end.row { data_end } else { r.end.row };
            Some((ti, r.end.row == t.range.end.row, dedup_end))
        } else {
            None
        }
    });
    let dedup_end = table_match.map_or(r.end.row, |(_, _, end)| end);
    let mut removed = 0;
    edit(s, |cx| {
        let Some(sh) = cx.wb.sheet(sheet) else { return Ok(()) };
        let mut seen = std::collections::HashSet::new();
        let mut keep: Vec<u32> = Vec::new();
        let mut removed_rows: Vec<u32> = Vec::new();
        // Cells are compared by the text they show, as in Excel: the same date in two formats
        // isn't a duplicate, while 1.01 and 1.02 shown as 1.0 are.
        let shown = |c: CellRef| crate::display::format(&sh.value(c), cx.wb.styles.get(sh.style_id(c)).num_fmt.as_str(), &cx.wb).text;
        for row in start..=dedup_end {
            let key: Vec<String> = cols.iter().map(|c| shown(CellRef::new(row, *c)).to_lowercase()).collect();
            if seen.insert(key) {
                keep.push(row);
            } else {
                removed_rows.push(row);
            }
        }
        removed = removed_rows.len();
        let pictures: Vec<_> = keep
            .iter()
            .enumerate()
            .flat_map(|(i, row)| {
                (r.start.col..=r.end.col)
                    .filter_map(move |col| sh.cell_pictures.get(&CellRef::new(*row, col)).map(|p| (CellRef::new(start + i as u32, col), p.clone())))
            })
            .collect();
        // Rows a filter keeps are compacted to `start + i`, so the notes and hyperlinks that
        // describe them move with them; the ones on removed rows are dropped with the row.
        let notes: Vec<_> = keep
            .iter()
            .enumerate()
            .flat_map(|(i, row)| {
                (r.start.col..=r.end.col)
                    .filter_map(move |col| sh.comments.get(&CellRef::new(*row, col)).map(|cm| (CellRef::new(start + i as u32, col), cm.clone())))
            })
            .collect();
        let links: Vec<_> = keep
            .iter()
            .enumerate()
            .flat_map(|(i, row)| {
                (r.start.col..=r.end.col)
                    .filter_map(move |col| sh.hyperlinks.get(&CellRef::new(*row, col)).map(|h| (CellRef::new(start + i as u32, col), h.clone())))
            })
            .collect();
        let rows: Vec<Vec<Option<Cell>>> =
            keep.iter().map(|row| (r.start.col..=r.end.col).map(|c| sh.cell(CellRef::new(*row, c)).cloned()).collect()).collect();
        let shm = cx.sheet_mut(sheet)?;
        for row in start..=dedup_end {
            for c in r.start.col..=r.end.col {
                shm.remove_cell(CellRef::new(row, c));
            }
        }
        for row in start..=dedup_end {
            for c in r.start.col..=r.end.col {
                let at = CellRef::new(row, c);
                shm.comments.remove(&at);
                shm.hyperlinks.remove(&at);
            }
        }
        for (i, cells) in rows.into_iter().enumerate() {
            for (j, cell) in cells.into_iter().enumerate() {
                if let Some(cell) = cell {
                    shm.set_cell(CellRef::new(start + i as u32, r.start.col + j as u32), cell);
                }
            }
        }
        shm.cell_pictures.extend(pictures);
        for (at, cm) in notes {
            shm.comments.insert(at, cm);
        }
        for (at, h) in links {
            shm.hyperlinks.insert(at, h);
        }
        let mut extra_changed = Vec::new();
        if removed > 0
            && let Some((ti, true, _)) = table_match
            && let Some((totals_row, old_range)) = shm.tables.get(ti).map(|t| (t.totals_row, t.range))
        {
            let old_end = old_range.end.row;
            let (c0, c1) = (old_range.start.col, old_range.end.col);
            let new_end = old_end.saturating_sub(removed as u32);
            let host = shm.name.clone();
            let moves_totals = totals_row && new_end < old_end;
            if moves_totals {
                let shift = new_end as i64 - old_end as i64;
                for col in c0..=c1 {
                    let src = CellRef::new(old_end, col);
                    let dst = CellRef::new(new_end, col);
                    let mut cell = cx.wb.sheet(sheet).and_then(|sh| sh.cell(src)).cloned();
                    if let Some(cell) = cell.as_mut()
                        && let Some(f) = cell.formula.clone()
                    {
                        // Cells outside the table don't move with its rows, so what the total should
                        // read there afterwards isn't known: refuse rather than guess.
                        if f.with_expr(|x| reads_outside(&cx.wb, sheet, x, src, old_range)).unwrap_or(false) {
                            return Err(bad(
                                "data.removeDuplicates",
                                "the totals row can't be moved up, because a formula in it refers to cells outside the table",
                            ));
                        }
                        let adjusted = f.with_expr(|x| adjust_within_table(x, &host, &removed_rows, old_range)).flatten();
                        // The legacy array range moves with its formula.
                        let array = f.array.and_then(|a| Some(RangeRef::new(a.start.offset(shift, 0)?, a.end.offset(shift, 0)?)));
                        let moved = match adjusted {
                            Some(new) => gridcraft_model::Formula { array, dynamic: f.dynamic, ..gridcraft_model::Formula::from_expr(new) },
                            None => gridcraft_model::Formula { array, ..(*f).clone() },
                        };
                        // What a defined name reads keeps its rows, so after the move it can cover
                        // the totals cell itself: refuse rather than make it circular.
                        if moved.with_expr(|x| refers_to(&cx.wb, sheet, x, dst)).unwrap_or(false) {
                            return Err(bad("data.removeDuplicates", "moving the totals row would make a totals formula refer to itself"));
                        }
                        cell.formula = Some(std::sync::Arc::new(moved));
                    }
                    let shm = cx.sheet_mut(sheet)?;
                    let pic = shm.cell_pictures.remove(&src);
                    let note = shm.comments.remove(&src);
                    let link = shm.hyperlinks.remove(&src);
                    shm.remove_cell(src);
                    if let Some(cell) = cell {
                        shm.set_cell(dst, cell);
                    } else {
                        shm.remove_cell(dst);
                    }
                    if let Some(p) = pic {
                        shm.cell_pictures.insert(dst, p);
                    }
                    if let Some(n) = note {
                        shm.comments.insert(dst, n);
                    }
                    if let Some(l) = link {
                        shm.hyperlinks.insert(dst, l);
                    }
                    extra_changed.push(src);
                    extra_changed.push(dst);
                }
            }
            if let Some(t) = cx.sheet_mut(sheet)?.tables.get_mut(ti) {
                t.range.end.row = new_end;
            }
            // A structural commit isn't checked for arrays, but the rows kept here are written over
            // other cells: an array from outside the table may still show its values there.
            crate::cmd::check_arrays(cx.before, &cx.wb)?;
            cx.structural = true;
            if moves_totals {
                // References to the totals row (from anywhere in the workbook, and the places a
                // macro run tracks) follow it, as they would a cut and paste.
                let from = RangeRef::new(CellRef::new(old_end, c0), CellRef::new(old_end, c1));
                crate::cmd::sheet::rewrite(cx, &host, &gridcraft_formula::adjust::Edit::Move { from, to_row: new_end, to_col: c0 })?;
            }
        }
        for c in RangeRef::new(CellRef::new(start, r.start.col), CellRef::new(dedup_end, r.end.col)).iter() {
            cx.changed.push((sheet, c));
        }
        for c in extra_changed {
            cx.changed.push((sheet, c));
        }
        Ok(())
    })?;
    let remaining = (dedup_end + 1).saturating_sub(start) as usize - removed;
    Ok(json!({"removed": removed, "remaining": remaining}))
}

/// Adjusts a moved totals-row formula, which reads nothing outside `table` ([`reads_outside`]), for
/// the actual rows compaction removed (`removed_rows`, strictly increasing).
fn adjust_within_table(e: &gridcraft_formula::Expr, host: &str, removed_rows: &[u32], table: RangeRef) -> Option<gridcraft_formula::Expr> {
    use gridcraft_formula::{Expr, SheetSel};

    let mut changed = false;
    let out = e.clone().map(&mut |x| {
        let Expr::Ref(r) = &x else { return x };
        let on_host = match &r.sheet {
            SheetSel::Current => true,
            SheetSel::Named(n) => n.eq_ignore_ascii_case(host),
            SheetSel::Span(..) => false,
        };
        let span = r.range();
        if !on_host || span.end.row > table.end.row || span.start.col < table.start.col || span.end.col > table.end.col {
            return x;
        }
        let adjusted = match adjust_table_ref(r, removed_rows) {
            Some(r) => Expr::Ref(r),
            None => Expr::Error(gridcraft_core::CellError::Ref),
        };
        changed |= adjusted != x;
        adjusted
    });
    changed.then_some(out)
}

/// Whether `e`, the formula of cell `at` on sheet `sheet`, reads that cell itself, directly, through
/// a sheet span or through the defined names it uses.
fn refers_to(wb: &gridcraft_model::Workbook, sheet: usize, e: &gridcraft_formula::Expr, at: CellRef) -> bool {
    any_read(wb, sheet, e, at, &|_, area| area.is_some_and(|a| a.sheet == sheet && a.range.contains(at)))
}

/// Whether `e`, the formula of cell `at` on sheet `sheet`, refers to any cell outside `table` there,
/// directly or through the defined names it uses, a range that only partly lies in it included. So
/// does a reference to another table, a sheet span, and INDIRECT and OFFSET, whose cells are known
/// only once calculated.
fn reads_outside(wb: &gridcraft_model::Workbook, sheet: usize, e: &gridcraft_formula::Expr, at: CellRef, table: RangeRef) -> bool {
    use gridcraft_formula::{Expr, SheetSel};

    let other_table = |name: &str| {
        let found = wb.table(name).and_then(|(si, ti)| Some((si, wb.sheet(si)?.tables.get(ti)?.range)));
        found.is_some_and(|found| found != (sheet, table))
    };
    any_read(wb, sheet, e, at, &|x, area| match (x, area) {
        (_, Some(a)) => a.sheet != sheet || !table.contains_range(&a.range),
        (Expr::Ref(r), None) => matches!(r.sheet, SheetSel::Span(..)),
        // Without a table name (`[Amount]`) it is the formula's own table.
        (Expr::Struct(r), None) => !r.table.is_empty() && other_table(&r.table),
        // A table's name alone is its data.
        (Expr::Name(n), None) => wb.name(n, sheet).is_none() && other_table(n),
        (Expr::Call(n, _), None) => ["INDIRECT", "OFFSET"].iter().any(|f| n.eq_ignore_ascii_case(f)),
        _ => false,
    })
}

/// Whether `test` holds for any area that `e`, the formula of cell `at` on sheet `sheet`, reads
/// (given with the whole formula) or for any part of it (given with no area), the definitions of the
/// names it uses included.
fn any_read(
    wb: &gridcraft_model::Workbook,
    sheet: usize,
    e: &gridcraft_formula::Expr,
    at: CellRef,
    test: &dyn Fn(&gridcraft_formula::Expr, Option<&gridcraft_calc::eval::Area>) -> bool,
) -> bool {
    use gridcraft_formula::{Expr, adjust};

    // Each name is followed once per sheet it is read on, so names that use each other end.
    let mut seen = std::collections::HashSet::new();
    let mut pending = vec![(std::borrow::Cow::Borrowed(e), sheet)];
    while let Some((e, on)) = pending.pop() {
        if gridcraft_calc::eval::precedents(wb, on, &e).0.iter().any(|a| test(&e, Some(a))) {
            return true;
        }
        let mut found = false;
        e.walk(&mut |x| {
            found |= test(x, None);
            let n = match x {
                Expr::Name(n) => n,
                // A name holding a LAMBDA is called like a function.
                Expr::Call(n, _) if gridcraft_functions::lookup(n).is_none() => n,
                _ => return,
            };
            // Looked up as the evaluator does: `Sheet1!Name` from that sheet, others from this one.
            let (from, bare) = match n.rsplit_once('!') {
                Some((s, bare)) => (wb.sheet_index(s), bare),
                None => (Some(on), n.as_str()),
            };
            let Some(def) = from.and_then(|from| wb.name(bare, from)) else { return };
            let on = def.scope.unwrap_or(on);
            if seen.insert((std::ptr::from_ref(def), on))
                && let Ok(target) = gridcraft_formula::parse_name(&def.formula)
            {
                // Relative references in a name move with the cell that uses it.
                let target = adjust::shift_relative_wrapping(target, at.row as i64, at.col as i64);
                pending.push((std::borrow::Cow::Owned(target), on));
            }
        });
        if found {
            return true;
        }
    }
    false
}

/// Maps a single in-table reference across the strictly increasing `removed_rows` deleted by
/// deduplication, matching sequential `DeleteCells` on those rows.
fn adjust_table_ref(r: &gridcraft_formula::Reference, removed_rows: &[u32]) -> Option<gridcraft_formula::Reference> {
    use gridcraft_formula::{Anchor, RefKind, Reference};

    let kind = match &r.kind {
        RefKind::Cell(a) => RefKind::Cell(Anchor { row: map_removed_row(a.row, removed_rows)?, ..*a }),
        RefKind::Range(a, b) => {
            let (lo, hi) = map_removed_span(a.row.min(b.row), a.row.max(b.row), removed_rows)?;
            RefKind::Range(Anchor { row: lo, ..*a }, Anchor { row: hi, ..*b })
        }
        RefKind::Rows(r0, a0, r1, a1) => {
            let (lo, hi) = map_removed_span((*r0).min(*r1), (*r0).max(*r1), removed_rows)?;
            RefKind::Rows(lo, *a0, hi, *a1)
        }
        RefKind::Cols(..) => r.kind.clone(),
    };
    Some(Reference { sheet: r.sheet.clone(), kind })
}

fn map_removed_row(row: u32, removed_rows: &[u32]) -> Option<u32> {
    match removed_rows.binary_search(&row) {
        Ok(_) => None,
        Err(before) => Some(row.saturating_sub(before as u32)),
    }
}

fn map_removed_span(lo: u32, hi: u32, removed_rows: &[u32]) -> Option<(u32, u32)> {
    let before_lo = removed_rows.partition_point(|&r| r < lo);
    let up_to_hi = removed_rows.partition_point(|&r| r <= hi);
    let removed_in_span = up_to_hi.saturating_sub(before_lo) as u64;
    if removed_in_span > hi.saturating_sub(lo) as u64 {
        return None;
    }
    Some((lo.saturating_sub(before_lo as u32), hi.saturating_sub(up_to_hi as u32)))
}

pub(super) fn text_to_columns(s: &mut Session, p: &Json) -> Result<Json> {
    let r = target_range(s, p)?;
    let sheet = target_sheet(s, p)?;
    let mut delims: Vec<char> = p
        .get("delimiters")
        .and_then(Json::as_array)
        .map(|a| a.iter().filter_map(|d| d.as_str().and_then(|x| x.chars().next())).collect())
        .unwrap_or_else(|| vec!['\t']);
    if let Some(o) = str_param(p, "other").and_then(|o| o.chars().next()) {
        delims.push(o);
    }
    let fixed: Option<Vec<usize>> =
        p.get("fixedWidths").and_then(Json::as_array).map(|a| a.iter().filter_map(|x| x.as_u64().map(|v| v as usize)).collect());
    let consecutive = bool_param(p, "treatConsecutive").unwrap_or(false);
    let quote = str_param(p, "textQualifier").and_then(|q| q.chars().next()).unwrap_or('"');
    let dest = cell_param_on(s, p, "destination", sheet)?.unwrap_or(r.start);
    edit(s, |cx| {
        let Some(sh) = cx.wb.sheet(sheet) else { return Ok(()) };
        let mut out: Vec<(CellRef, String)> = Vec::new();
        for (i, row) in (r.start.row..=r.end.row).enumerate() {
            let text = sh.value(CellRef::new(row, r.start.col)).display();
            let parts: Vec<String> = match &fixed {
                Some(w) => {
                    let chars: Vec<char> = text.chars().collect();
                    let mut cuts = vec![0];
                    let mut breaks: Vec<usize> = w.iter().copied().filter(|x| *x > 0 && *x < chars.len()).collect();
                    breaks.sort_unstable();
                    breaks.dedup();
                    cuts.extend(breaks);
                    cuts.push(chars.len());
                    cuts.windows(2)
                        .map(|p| chars.get(p[0]..p[1]).map(|s| s.iter().collect::<String>().trim().to_string()).unwrap_or_default())
                        .collect()
                }
                None => split_delimited(&text, &delims, consecutive, quote),
            };
            for (j, part) in parts.into_iter().enumerate() {
                out.push((CellRef::new(dest.row + i as u32, dest.col + j as u32), part));
            }
        }
        for (c, t) in out {
            let cell = match crate::cmd::edit::input_to_cell(&t, sheet, c, &mut cx.wb) {
                Ok(cell) => cell,
                // `=PY(…)` doesn't make a Python cell (that takes python.set): the piece is kept
                // as text rather than lost.
                Err(_) if gridcraft_model::python::is_py_formula(&t) => {
                    let style = cx.wb.sheet(sheet).map(|sh| sh.style_id(c)).unwrap_or_default();
                    Some(Cell { value: gridcraft_core::Value::text(t.as_str()), formula: None, style, py: None })
                }
                Err(_) => None,
            };
            let shm = cx.sheet_mut(sheet)?;
            match cell {
                Some(x) => shm.set_cell(c, x),
                None => {
                    shm.remove_cell(c);
                }
            }
            cx.changed.push((sheet, c));
        }
        Ok(())
    })?;
    ok()
}

pub(super) fn split_delimited(text: &str, delims: &[char], consecutive: bool, quote: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_q = false;
    let mut last_delim = false;
    let mut chars = text.chars().peekable();
    let mut at_start = true;
    while let Some(c) = chars.next() {
        if c == quote && (in_q || at_start) {
            at_start = false;
            last_delim = false;
            if in_q && chars.peek() == Some(&quote) {
                cur.push(quote);
                chars.next();
            } else {
                in_q = !in_q;
            }
            continue;
        }
        if !in_q && delims.contains(&c) {
            if consecutive && last_delim {
                continue;
            }
            out.push(std::mem::take(&mut cur));
            last_delim = true;
            at_start = true;
            continue;
        }
        last_delim = false;
        at_start = false;
        cur.push(c);
    }
    out.push(cur);
    out
}
