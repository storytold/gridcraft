use super::{Cell, CellRef, EngineError, HashSet, Json, RangeRef, Result, Session, Value, bad, bool_param, edit, json, parse_range, str_param};

// ---------------------------------------------------------------- advanced filter

#[derive(Clone, Debug)]
enum Cond {
    /// Column offset in the list, comparison operator and operand text.
    Compare(u32, Value),
    /// A computed criterion: formula relative to the first data row, evaluated at `at`.
    Computed(gridcraft_formula::Expr, CellRef),
}

/// Splits `">=10"` into (`">="`, `"10"`); text without an operator means "begins with".
fn split_op(t: &str) -> (&str, &str) {
    for op in ["<>", ">=", "<=", "=", ">", "<"] {
        if let Some(rest) = t.strip_prefix(op) {
            return (op, rest);
        }
    }
    ("begins", t)
}

/// [`criterion_matches_in`] with en-US numbers.
#[cfg(test)]
pub(crate) fn criterion_matches(v: &Value, text: &str, crit: &Value) -> bool {
    criterion_matches_in(v, text, crit, gridcraft_core::DateSystem::D1900, &gridcraft_core::region::EN_US)
}

/// Does a list value match one criteria cell's value (Excel's advanced-filter semantics)? The
/// criterion is cell text, so a number in it is read as typed in `region` (`>1.200` is 1200 and
/// `>12,5` is 12.5 in `pt-BR`), not as a command parameter's en-US `.`.
pub(crate) fn criterion_matches_in(v: &Value, text: &str, crit: &Value, sys: gridcraft_core::DateSystem, region: &gridcraft_core::Region) -> bool {
    let crit_text = match crit {
        Value::Empty => return true,
        Value::Number(n) => return v.as_f64().is_some_and(|x| (x - n).abs() <= 1e-12 * n.abs().max(1.0)),
        Value::Bool(b) => return matches!(v, Value::Bool(x) if x == b),
        Value::Error(e) => return v.as_error() == Some(*e),
        Value::Text(t) => t.to_string(),
        Value::Array(_) => return false,
    };
    let (op, operand) = split_op(&crit_text);
    if operand.is_empty() {
        return match op {
            "=" => v.is_empty() || text.is_empty(),
            "<>" => !(v.is_empty() || text.is_empty()),
            _ => true,
        };
    }
    let num = gridcraft_core::parse::parse_number_text_in_region(operand, sys, region);
    let lower_text = text.to_lowercase();
    let lower_op = operand.to_lowercase();
    use std::cmp::Ordering;
    let cmp: Option<Ordering> = match (v, num) {
        (Value::Number(a), Some(b)) => a.partial_cmp(&b),
        (Value::Number(_), None) => None,
        (Value::Empty, _) => None,
        (_, Some(_)) if op != "begins" => None,
        _ => Some(gridcraft_core::compare_text(text, operand)),
    };
    let wild = |pat: &str| crate::cmd::edit::wildcard(&lower_text, pat);
    match op {
        "=" => {
            if num.is_none() && operand.contains(['*', '?']) {
                wild(&lower_op)
            } else if num.is_none() {
                lower_text == lower_op
            } else {
                cmp == Some(Ordering::Equal)
            }
        }
        "<>" => {
            if num.is_none() && operand.contains(['*', '?']) {
                !wild(&lower_op)
            } else if num.is_none() {
                lower_text != lower_op
            } else {
                cmp != Some(Ordering::Equal)
            }
        }
        ">" => cmp == Some(Ordering::Greater),
        "<" => cmp == Some(Ordering::Less),
        ">=" => matches!(cmp, Some(Ordering::Greater | Ordering::Equal)),
        "<=" => matches!(cmp, Some(Ordering::Less | Ordering::Equal)),
        _ => {
            // Plain text criterion: begins with (wildcards allowed); a plain number equals.
            match (v, num) {
                (Value::Number(a), Some(b)) => (a - b).abs() <= 1e-12 * b.abs().max(1.0),
                _ => !v.is_empty() && wild(&format!("{lower_op}*")),
            }
        }
    }
}

/// Shifts a computed criterion's references for one list row.
///
/// Unqualified references with a relative row follow the list sheet and advance per record;
/// explicit references to the list sheet advance per record; all other references stay fixed on
/// their own sheet (or the criteria sheet when unqualified with an absolute row).
fn shift_computed_criterion(
    wb: &gridcraft_model::Workbook,
    list_sheet: usize,
    list_sheet_name: &str,
    expr: gridcraft_formula::Expr,
    dr: i64,
) -> gridcraft_formula::Expr {
    use gridcraft_formula::{Expr, RefKind, Reference, SheetSel, adjust::shift_relative};
    expr.map(&mut |x| match x {
        Expr::Ref(r) => {
            let rel_row = match &r.kind {
                RefKind::Cell(a) => !a.row_abs,
                RefKind::Range(a, b) => !a.row_abs || !b.row_abs,
                RefKind::Rows(_, a0, _, a1) => !a0 || !a1,
                RefKind::Cols(..) => false,
            };
            match &r.sheet {
                SheetSel::Current if rel_row => {
                    let r = Reference { sheet: SheetSel::Named(list_sheet_name.to_owned()), ..r };
                    shift_relative(Expr::Ref(r), dr, 0)
                }
                SheetSel::Named(name) if wb.sheet_index(name) == Some(list_sheet) => shift_relative(Expr::Ref(r), dr, 0),
                _ => Expr::Ref(r),
            }
        }
        other => other,
    })
}

/// Most (list row, criteria row) pairs one Advanced Filter tests.
const MAX_FILTER_TESTS: u64 = 50_000_000;

pub(super) fn advanced_filter(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "data.advancedFilter";
    let d = s.doc()?;
    let (si, list) = match str_param(p, "range") {
        Some(t) => parse_range(&d.wb, t, CMD)?,
        None => {
            let sh = d.wb.active().ok_or(EngineError::NoDocument)?;
            (d.wb.active_sheet(), crate::selection::current_region(sh, d.selection.active))
        }
    };
    let criteria = str_param(p, "criteria").filter(|t| !t.trim().is_empty()).map(|t| parse_range(&d.wb, t, CMD)).transpose()?;
    if list.height() < 1 || list.count() > 50_000_000 {
        return Err(bad(CMD, "the list range is too large"));
    }
    if let Some((_, crit)) = criteria
        && (crit.width() > 1024 || crit.height() > 10_000)
    {
        return Err(bad(CMD, "the criteria range is too large"));
    }
    let wb = &d.wb;
    let sh = wb.sheet(si).ok_or(EngineError::NoDocument)?;
    // The value's General text, not the cell's display text: a format never changes the match, and
    // General's 11-character width never rounds two numeric headers into one key.
    let header_key =
        |sheet: &gridcraft_model::Sheet, c: CellRef| crate::display::value_text_full_as(wb, &sheet.value(c), "General").trim().to_lowercase();
    let headers: Vec<String> = (list.start.col..=list.end.col).map(|c| header_key(sh, CellRef::new(list.start.row, c))).collect();
    let first_data = list.start.row + 1;
    // Criteria rows → conditions.
    let mut rows: Vec<Vec<Cond>> = Vec::new();
    if let Some((csi, crit)) = criteria {
        let csh = wb.sheet(csi).ok_or(EngineError::NoDocument)?;
        for cr in crit.start.row + 1..=crit.end.row {
            let mut conds = Vec::new();
            for cc in crit.start.col..=crit.end.col {
                let at = CellRef::new(cr, cc);
                let cell = csh.cell(at);
                let v = csh.value(at);
                let formula = cell.and_then(|c| c.formula.as_ref());
                if v.is_empty() && formula.is_none() {
                    continue;
                }
                let head_cell = CellRef::new(crit.start.row, cc);
                let head = header_key(csh, head_cell);
                match headers.iter().position(|h| !head.is_empty() && *h == head) {
                    Some(off) => conds.push(Cond::Compare(off as u32, v)),
                    None => match formula.and_then(|f| f.expr()) {
                        Some(e) => conds.push(Cond::Computed(e, at)),
                        None => {
                            let shown = crate::display::cell_text(wb, csh, head_cell);
                            let label = if shown.trim().is_empty() {
                                crate::display::value_text_full_as(wb, &csh.value(head_cell), "General")
                            } else {
                                shown
                            };
                            return Err(EngineError::Other(format!("The criteria label `{}` doesn't match a column of the list.", label.trim())));
                        }
                    },
                }
            }
            rows.push(conds);
        }
    }
    // Each list row is tried against every criteria row, so bound their product too.
    if u64::from(list.height()) * rows.len() as u64 > MAX_FILTER_TESTS {
        return Err(bad(CMD, "the list and criteria ranges together are too large"));
    }
    let matches_row = |row: u32| -> bool {
        if rows.is_empty() {
            return true;
        }
        rows.iter().any(|conds| {
            conds.iter().all(|c| match c {
                Cond::Compare(off, crit) => {
                    let at = CellRef::new(row, list.start.col + off);
                    let v = sh.value(at);
                    let text = crate::display::cell_text(wb, sh, at);
                    criterion_matches_in(&v, &text, crit, wb.date_system, wb.region)
                }
                Cond::Computed(e, at) => {
                    let shifted = shift_computed_criterion(wb, si, &sh.name, e.clone(), row as i64 - first_data as i64);
                    let v = gridcraft_calc::recalc::evaluate_expr(wb, criteria.map(|(si, _)| si).unwrap_or(si), *at, &shifted);
                    matches!(v.scalar().to_bool(), Ok(true))
                }
            })
        })
    };
    let unique = bool_param(p, "unique").unwrap_or(false);
    let mut seen: HashSet<Vec<String>> = HashSet::new();
    let mut keep: Vec<(u32, bool)> = Vec::new();
    for row in first_data..=list.end.row {
        let mut ok = matches_row(row);
        if ok && unique {
            let key: Vec<String> =
                (list.start.col..=list.end.col).map(|c| crate::display::cell_text(wb, sh, CellRef::new(row, c)).to_lowercase()).collect();
            ok = seen.insert(key);
        }
        keep.push((row, ok));
    }
    let matched = keep.iter().filter(|(_, k)| *k).count();
    if let Some(t) = str_param(p, "copyTo") {
        let (dsi, dest) = parse_range(wb, t, CMD)?;
        let dest = dest.start;
        let mut rows_out: Vec<u32> = vec![list.start.row];
        rows_out.extend(keep.iter().filter(|(_, k)| *k).map(|(r, _)| *r));
        let end =
            dest.offset(rows_out.len() as i64 - 1, list.width() as i64 - 1).ok_or_else(|| bad(CMD, "the extract range exceeds the worksheet"))?;
        let out_range = RangeRef::new(dest, end);
        if dsi == si && out_range.intersects(&list) {
            return Err(EngineError::Other("The extract range can't overlap the list range.".into()));
        }
        let cells: Vec<(CellRef, Cell)> = rows_out
            .iter()
            .enumerate()
            .flat_map(|(i, row)| {
                (list.start.col..=list.end.col).map(move |c| {
                    let src = CellRef::new(*row, c);
                    // The full output footprint was checked above.
                    let to = CellRef::new(dest.row + i as u32, dest.col + c - list.start.col);
                    let style = sh.style_id(src);
                    (to, Cell { value: sh.value(src), formula: None, style, py: None })
                })
            })
            .collect();
        edit(s, |cx| {
            let shm = cx.sheet_mut(dsi)?;
            let old: Vec<CellRef> = shm.cells.iter_range(out_range).map(|(c, _)| c).collect();
            for c in &old {
                shm.remove_cell(*c);
            }
            for (c, cell) in cells {
                shm.set_cell(c, cell);
            }
            for c in old {
                cx.touch(dsi, c);
            }
            for c in out_range.iter() {
                cx.touch(dsi, c);
            }
            Ok(())
        })?;
        return Ok(json!({"matched": matched, "range": out_range.a1()}));
    }
    let hidden = keep.iter().filter(|(_, k)| !*k).count();
    edit(s, |cx| {
        let shm = cx.sheet_mut(si)?;
        for (row, k) in &keep {
            if *k {
                if let Some(e) = shm.rows.get_mut(row) {
                    e.hidden = false;
                    if *e == gridcraft_model::LineInfo::default() {
                        shm.rows.remove(row);
                    }
                }
            } else {
                shm.rows.entry(*row).or_default().hidden = true;
            }
        }
        cx.structural = true;
        Ok(())
    })?;
    Ok(json!({"matched": matched, "hiddenRows": hidden}))
}
