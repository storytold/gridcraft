use super::{Cell, CellRef, EngineError, HashMap, Json, RangeRef, Result, Session, StyleId, Value, bad, bool_param, json, parse_range, str_param};
use crate::cmd::edit_with_validation;
use gridcraft_model::Workbook;

// ---------------------------------------------------------------- consolidate

#[derive(Clone, Copy, Debug, Default)]
struct Agg {
    count: u64,
    nums: u64,
    sum: f64,
    product: f64,
    min: f64,
    max: f64,
    error: Option<gridcraft_core::CellError>,
}

impl Agg {
    fn add(&mut self, v: &Value) {
        if v.is_empty() {
            return;
        }
        self.count += 1;
        match v {
            Value::Number(n) => {
                if self.nums == 0 {
                    self.min = *n;
                    self.max = *n;
                    self.product = 1.0;
                }
                self.nums += 1;
                self.sum += n;
                self.product *= n;
                self.min = self.min.min(*n);
                self.max = self.max.max(*n);
            }
            Value::Error(e) if self.error.is_none() => self.error = Some(*e),
            _ => {}
        }
    }
    fn result(&self, func: &str) -> Value {
        if func == "count" {
            return Value::number(self.count as f64);
        }
        if matches!(func, "countNums" | "countnums") {
            return Value::number(self.nums as f64);
        }
        if let Some(e) = self.error {
            return Value::Error(e);
        }
        match func {
            "average" => {
                if self.nums == 0 {
                    Value::Error(gridcraft_core::CellError::Div0)
                } else {
                    Value::number(self.sum / self.nums as f64)
                }
            }
            "max" => Value::number(if self.nums == 0 { 0.0 } else { self.max }),
            "min" => Value::number(if self.nums == 0 { 0.0 } else { self.min }),
            "product" => Value::number(if self.nums == 0 { 0.0 } else { self.product }),
            _ => Value::number(self.sum),
        }
    }
}

/// A row/column key: a position or a label (matched case-insensitively).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Pos(u32),
    Label(String),
}

const MAX_CONSOLIDATE_CELLS: u64 = 5_000_000;

/// The cells a consolidated table writes: every row key meets every column key, plus a label for
/// each key on the sides that have labels.
fn output_cells(rows: usize, cols: usize, top: bool, left: bool) -> u64 {
    let (r, c) = (rows as u64, cols as u64);
    r.saturating_mul(c).saturating_add(if top { c } else { 0 }).saturating_add(if left { r } else { 0 })
}

/// The first anchor, other than one the output replaces, owning a blank result cell.
fn blank_result_spill_owner(
    sh: &gridcraft_model::Sheet,
    output: RangeRef,
    results: &[(CellRef, Value)],
    columns: usize,
    unwritten_corner: Option<CellRef>,
) -> Option<CellRef> {
    let first = results.first()?.0;
    let result_end = results.last()?.0;
    let result_range = RangeRef::new(first, result_end);
    for (anchor, spill) in &sh.spill_ranges {
        // With both labels the top-left corner is part of the reported range but is never written.
        if output.contains(*anchor) && Some(*anchor) != unwritten_corner {
            continue;
        }
        if let Some(overlap) = spill.intersection(&result_range)
            && overlap.iter().any(|c| {
                let row = (c.row - first.row) as usize;
                let col = (c.col - first.col) as usize;
                results[row * columns + col].1.is_empty()
            })
        {
            return Some(*anchor);
        }
    }
    None
}

#[cfg(test)]
#[test]
fn the_output_limit_counts_label_cells() {
    // A million row keys and four column keys are 4 million cells, 5 million with the row labels.
    assert_eq!(output_cells(1_000_000, 4, false, false), 4_000_000);
    assert_eq!(output_cells(1_000_000, 4, false, true), 5_000_000);
    assert!(output_cells(1_000_000, 5, false, true) > MAX_CONSOLIDATE_CELLS);
    assert_eq!(output_cells(3, 2, true, true), 6 + 2 + 3);
    assert_eq!(output_cells(usize::MAX, usize::MAX, true, true), u64::MAX);
}

pub(super) fn consolidate(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "data.consolidate";
    let func = str_param(p, "function").unwrap_or("sum").to_string();
    if !["sum", "count", "countNums", "countnums", "average", "max", "min", "product"].contains(&func.as_str()) {
        return Err(bad(CMD, format!("unknown function `{func}`")));
    }
    let skip_text = matches!(func.as_str(), "sum" | "countNums" | "countnums" | "average");
    let top = bool_param(p, "topRow").unwrap_or(false);
    let left = bool_param(p, "leftColumn").unwrap_or(false);
    let d = s.doc()?;
    let srcs: Vec<String> = p
        .get("sources")
        .and_then(Json::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .or_else(|| str_param(p, "sources").map(|t| t.split(';').map(str::to_string).collect()))
        .unwrap_or_default();
    if srcs.is_empty() {
        return Err(bad(CMD, "give at least one source range in `sources`"));
    }
    if srcs.len() > 255 {
        return Err(bad(CMD, "too many sources (255 max)"));
    }
    let (dsi, dest) = match str_param(p, "destination") {
        Some(t) => {
            let (si, r) = parse_range(&d.wb, t, CMD)?;
            (si, r.start)
        }
        None => (d.wb.active_sheet(), d.selection.active),
    };
    // Keys in first-seen order, each with its index: a lookup is one probe, not a scan.
    let mut row_keys: Vec<Key> = Vec::new();
    let mut col_keys: Vec<Key> = Vec::new();
    let mut row_index: HashMap<Key, usize> = HashMap::new();
    let mut col_index: HashMap<Key, usize> = HashMap::new();
    let mut row_label: HashMap<Key, String> = HashMap::new();
    let mut col_label: HashMap<Key, String> = HashMap::new();
    let mut aggs: HashMap<(usize, usize), Agg> = HashMap::new();
    let mut total: u64 = 0;
    // Writing from inside a source would overwrite its values or formulas (#3799).
    let mut dest_in_source = false;
    let index_of = |keys: &mut Vec<Key>, index: &mut HashMap<Key, usize>, k: Key| -> usize {
        *index.entry(k).or_insert_with_key(|k| {
            keys.push(k.clone());
            keys.len() - 1
        })
    };
    for t in &srcs {
        let (si, r) = parse_range(&d.wb, t, CMD)?;
        total = total.saturating_add(r.count());
        if total > MAX_CONSOLIDATE_CELLS {
            return Err(bad(CMD, "the sources are too large"));
        }
        dest_in_source |= si == dsi && r.contains(dest);
        let sh = d.wb.sheet(si).ok_or(EngineError::NoDocument)?;
        let r0 = r.start.row + top as u32;
        let c0 = r.start.col + left as u32;
        if r0 > r.end.row || c0 > r.end.col {
            continue;
        }
        let label = |c: CellRef| crate::display::cell_text(&d.wb, sh, c).trim().to_string();
        // Column keys of this source.
        let mut cols: Vec<(u32, usize)> = Vec::new();
        for col in c0..=r.end.col {
            let k = if top {
                let l = label(CellRef::new(r.start.row, col));
                if l.is_empty() {
                    continue;
                }
                let k = Key::Label(l.to_lowercase());
                col_label.entry(k.clone()).or_insert(l);
                k
            } else {
                Key::Pos(col - c0)
            };
            cols.push((col, index_of(&mut col_keys, &mut col_index, k)));
        }
        for row in r0..=r.end.row {
            let k = if left {
                let l = label(CellRef::new(row, r.start.col));
                if l.is_empty() {
                    continue;
                }
                let k = Key::Label(l.to_lowercase());
                row_label.entry(k.clone()).or_insert(l);
                k
            } else {
                Key::Pos(row - r0)
            };
            let ri = index_of(&mut row_keys, &mut row_index, k);
            for (col, ci) in &cols {
                let value = sh.value(CellRef::new(row, *col));
                // The axes still include this position, even when every contribution is text.
                if skip_text && matches!(value, Value::Text(_)) {
                    continue;
                }
                aggs.entry((ri, *ci)).or_default().add(&value);
            }
        }
    }
    let (out_r0, out_c0) = (dest.row + top as u32, dest.col + left as u32);
    if out_r0 as u64 + row_keys.len() as u64 > gridcraft_core::MAX_ROWS as u64
        || out_c0 as u64 + col_keys.len() as u64 > gridcraft_core::MAX_COLS as u64
    {
        return Err(EngineError::Other("The consolidated data doesn't fit below and right of the destination.".into()));
    }
    if output_cells(row_keys.len(), col_keys.len(), top, left) > MAX_CONSOLIDATE_CELLS {
        return Err(bad(CMD, "the consolidated table would be too large"));
    }
    if dest_in_source {
        return Err(EngineError::Other("A source reference overlaps the destination area.".into()));
    }
    let mut cells: Vec<(CellRef, Value)> = Vec::new();
    if top {
        for (ci, k) in col_keys.iter().enumerate() {
            cells.push((CellRef::new(dest.row, out_c0 + ci as u32), Value::text(col_label.get(k).cloned().unwrap_or_default())));
        }
    }
    if left {
        for (ri, k) in row_keys.iter().enumerate() {
            cells.push((CellRef::new(out_r0 + ri as u32, dest.col), Value::text(row_label.get(k).cloned().unwrap_or_default())));
        }
    }
    let first_result = cells.len();
    for ri in 0..row_keys.len() {
        for ci in 0..col_keys.len() {
            let v = aggs.get(&(ri, ci)).map(|a| if a.count == 0 { Value::Empty } else { a.result(&func) }).unwrap_or_default();
            cells.push((CellRef::new(out_r0 + ri as u32, out_c0 + ci as u32), v));
        }
    }
    let end = CellRef::new(
        (out_r0 + row_keys.len() as u32).saturating_sub(1).max(dest.row),
        (out_c0 + col_keys.len() as u32).saturating_sub(1).max(dest.col),
    );
    let output = RangeRef::new(dest, end);
    let sh = d.wb.sheet(dsi).ok_or(EngineError::NoDocument)?;
    let results = &cells[first_result..];
    let has_blank = results.iter().any(|(_, value)| value.is_empty());
    if has_blank
        && !sh.spill_ranges.is_empty()
        && let Some(anchor) = blank_result_spill_owner(sh, output, results, col_keys.len(), (top && left).then_some(dest))
    {
        return Err(bad(CMD, format!("cannot write a blank result into the spill from {} without replacing its anchor", anchor.a1())));
    }
    // Table headers and newly calculated spills can both occupy a planned blank.
    let validate = has_blank.then_some(|wb: &Workbook| {
        let sh = wb.sheet(dsi).ok_or(EngineError::NoDocument)?;
        for (c, value) in results {
            if value.is_empty() && sh.value_ref(*c).is_some_and(|v| !v.is_empty()) {
                return Err(bad(CMD, format!("the intended blank result at {} has a value after the edit", c.a1())));
            }
        }
        if let Some(anchor) = blank_result_spill_owner(sh, output, results, col_keys.len(), (top && left).then_some(dest)) {
            return Err(bad(CMD, format!("cannot write a blank result into the spill from {} without replacing its anchor", anchor.a1())));
        }
        Ok(())
    });
    edit_with_validation(
        s,
        |cx| {
            for (c, v) in &cells {
                let c = *c;
                let sh = cx.sheet_mut(dsi)?;
                let style = sh.style_id(c);
                if v.is_empty() && style == StyleId::DEFAULT {
                    sh.remove_cell(c);
                } else {
                    sh.set_cell(c, Cell { value: v.clone(), formula: None, style, py: None });
                }
                cx.touch(dsi, c);
            }
            Ok(())
        },
        validate,
    )?;
    Ok(json!({"range": output.a1(), "rows": row_keys.len(), "columns": col_keys.len()}))
}
