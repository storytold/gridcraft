use super::{CellRef, EngineError, Json, RangeRef, Result, Session, bad, edit, f64_param, json, str_param, target_range, target_sheet};

// ---------------------------------------------------------------- fill

/// Copies one edge of the selection across it (Fill Down, Up, Right, or Left).
///
/// A whole row filled down copies the row above, across the whole row. A whole column filled
/// right copies the column to the left, down the whole column. On a whole column, Ctrl+D fills
/// only the first contiguous block; cells outside that block are left as they are. Excel fills
/// the entire column.
pub(super) fn fill_dir(s: &mut Session, p: &Json, dr: i64, dc: i64) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let mut r = target_range(s, p)?;
    let full_rows = r.is_full_rows();
    let full_cols = r.is_full_cols();
    // The whole sheet is bounded on both axes. Otherwise the current region narrows only the
    // axis we fill along: rows for Fill Down/Up on a whole column, columns for Fill Right/Left
    // on a whole row. A whole-row Fill Down keeps every column, and a whole-column Fill Right
    // keeps every row — including cells outside the first contiguous block.
    let entire = full_rows && full_cols;
    let vertical = dr != 0;
    let shrink_rows = entire || (full_cols && !full_rows && vertical);
    let shrink_cols = entire || (full_rows && !full_cols && !vertical);
    if shrink_rows || shrink_cols {
        let doc = s.doc()?;
        let Some(sh) = doc.wb.sheet(sheet) else { return Ok(Json::Null) };
        let Some(used) = sh.used_range() else { return Ok(Json::Null) };
        let Some(inter) = r.intersection(&used) else { return Ok(Json::Null) };
        let Some((anchor, _)) = sh.cells.iter_range(inter).next() else { return Ok(Json::Null) };
        let region = crate::selection::current_region(sh, anchor);
        let sparse = region.intersection(&inter).unwrap_or(region);
        let (row0, row1) = if shrink_rows { (sparse.start.row, sparse.end.row) } else { (r.start.row, r.end.row) };
        let (col0, col1) = if shrink_cols { (sparse.start.col, sparse.end.col) } else { (r.start.col, r.end.col) };
        r = RangeRef::new(CellRef::new(row0, col0), CellRef::new(row1, col1));
    }
    // One selected row copies the row above; one selected column copies the column to the left.
    // A sparse block is already the fill area: a single cell has nothing further to fill, and
    // pulling in the line outside the block would overwrite it.
    if dr == 1 && r.height() == 1 && !shrink_rows {
        r.start.row = r.start.row.saturating_sub(1);
    }
    if dc == 1 && r.width() == 1 && !shrink_cols {
        r.start.col = r.start.col.saturating_sub(1);
    }
    // Every requested lane counts, blank ones included. Bands skip writing empty lanes
    // but must not drop them from the cap: A1:Z1000000 stays too large when only two
    // columns hold a value. The source edge itself is not part of the product, so A:E
    // (every row, four columns copied) still fits.
    if copied_cells(r, dr, dc) > crate::fill::MAX_FILL_CELLS {
        return Err(bad("edit.fill", "range too large"));
    }
    let bands = {
        let doc = s.doc()?;
        match doc.wb.sheet(sheet) {
            Some(sh) => copy_bands(sh, r, vertical),
            None => return Ok(Json::Null),
        }
    };
    let skip = s.doc()?.wb.sheet(sheet).map(|sh| super::filtered_rows(sh, r)).unwrap_or_default();
    edit(s, |cx| {
        cx.entry = true;
        for band in bands {
            crate::fill::fill_except(cx, sheet, source_edge(band, dr, dc), band, crate::fill::FillMode::Copy, &skip)?;
        }
        Ok(Json::Null)
    })
}

/// Above this many lanes, Copy fill visits only lanes that already store a cell.
const SPARSE_COPY_LANES: u32 = 10_000;

/// Cells `fill_except` writes for `band`: lanes of the source edge times the steps past it.
/// The source edge itself is not part of the product.
fn copied_cells(band: RangeRef, dr: i64, dc: i64) -> u64 {
    let src = source_edge(band, dr, dc);
    let (lane_count, steps) = if dr != 0 {
        let steps = if dr > 0 { band.end.row.saturating_sub(src.end.row) } else { src.start.row.saturating_sub(band.start.row) };
        (src.width(), steps)
    } else {
        let steps = if dc > 0 { band.end.col.saturating_sub(src.end.col) } else { src.start.col.saturating_sub(band.start.col) };
        (src.height(), steps)
    };
    u64::from(lane_count).saturating_mul(u64::from(steps))
}

fn source_edge(r: RangeRef, dr: i64, dc: i64) -> RangeRef {
    if dr == 1 {
        RangeRef::new(r.start, CellRef::new(r.start.row, r.end.col))
    } else if dr == -1 {
        RangeRef::new(CellRef::new(r.end.row, r.start.col), r.end)
    } else if dc == 1 {
        RangeRef::new(r.start, CellRef::new(r.end.row, r.start.col))
    } else {
        RangeRef::new(CellRef::new(r.start.row, r.end.col), r.end)
    }
}

fn band_range(r: RangeRef, vertical: bool, a: u32, b: u32) -> RangeRef {
    if vertical {
        RangeRef::new(CellRef::new(r.start.row, a), CellRef::new(r.end.row, b))
    } else {
        RangeRef::new(CellRef::new(a, r.start.col), CellRef::new(b, r.end.col))
    }
}

/// One band per contiguous run of lanes that store a cell or display a spill, or the whole range when it is small.
fn copy_bands(sh: &gridcraft_model::Sheet, r: RangeRef, vertical: bool) -> Vec<RangeRef> {
    let lanes_n = if vertical { r.width() } else { r.height() };
    if lanes_n <= SPARSE_COPY_LANES && r.count() <= crate::fill::MAX_FILL_CELLS {
        return vec![r];
    }
    let mut lanes: Vec<u32> = if vertical {
        let mut cols = std::collections::BTreeSet::new();
        for (c, _) in sh.cells.iter_range(r) {
            cols.insert(c.col);
        }
        cols.into_iter().collect()
    } else {
        let mut rows = Vec::new();
        let mut last = u32::MAX;
        for (c, _) in sh.cells.iter_range(r) {
            if c.row != last {
                rows.push(c.row);
                last = c.row;
            }
        }
        rows
    };
    // A spill display is not a stored cell. Its lane is the column when filling down, the row
    // otherwise. The walk is the spill entries inside `r`, not the height of `r`.
    if !sh.spill.is_empty() {
        let mut extra = Vec::new();
        for (c, _) in sh.spill.range(r.start..=r.end) {
            if r.contains(*c) {
                extra.push(if vertical { c.col } else { c.row });
            }
        }
        extra.sort_unstable();
        extra.dedup();
        if !extra.is_empty() {
            lanes = union_sorted_lanes(lanes, extra);
        }
    }
    let mut out = Vec::new();
    let Some(&first) = lanes.first() else { return out };
    let (mut start, mut prev) = (first, first);
    for &lane in lanes.iter().skip(1) {
        if lane == prev.saturating_add(1) && lane != prev {
            prev = lane;
        } else {
            out.push(band_range(r, vertical, start, prev));
            start = lane;
            prev = lane;
        }
    }
    out.push(band_range(r, vertical, start, prev));
    out
}

/// `a` and `b` are sorted and unique. The result is too, with a lane from either kept once.
fn union_sorted_lanes(a: Vec<u32>, b: Vec<u32>) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => {
                out.push(a[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                out.push(b[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    out
}

pub(super) fn auto_fill(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let src = str_param(p, "source").and_then(RangeRef::parse).map_or_else(|| target_range(s, p), Ok)?;
    let Some(target) = str_param(p, "target").and_then(RangeRef::parse) else { return Err(bad("edit.autoFill", "missing `target`")) };
    let mode = match str_param(p, "mode").unwrap_or("series") {
        "copy" => crate::fill::FillMode::Copy,
        "alternate" => crate::fill::FillMode::Alternate,
        "formats" => crate::fill::FillMode::Formats,
        "values" => crate::fill::FillMode::ValuesOnly,
        "extend" => crate::fill::FillMode::Extend,
        "days" => crate::fill::FillMode::Dates(crate::fill::DateUnit::Day),
        "weekdays" => crate::fill::FillMode::Dates(crate::fill::DateUnit::Weekday),
        "months" => crate::fill::FillMode::Dates(crate::fill::DateUnit::Month),
        "years" => crate::fill::FillMode::Dates(crate::fill::DateUnit::Year),
        "linearTrend" => crate::fill::FillMode::LinearTrend,
        "growthTrend" => crate::fill::FillMode::GrowthTrend,
        _ => crate::fill::FillMode::Series,
    };
    if target.count() > crate::fill::MAX_FILL_CELLS || src.count() > crate::fill::MAX_FILL_CELLS {
        return Err(bad("edit.autoFill", "range too large"));
    }
    // Excel refuses a target that doesn't hold the source in a corner. Such targets used to fill
    // every source lane across the whole target extent: billions of cells for whole rows (`2:3`)
    // into whole columns (`A:A`).
    if !crate::fill::holds_source_in_corner(src, target) {
        return Err(bad("edit.autoFill", "the target must contain the source in one of its corners"));
    }
    edit(s, |cx| {
        cx.entry = !matches!(mode, crate::fill::FillMode::Formats);
        crate::fill::fill(cx, sheet, src, target, mode)?;
        *cx.sel = crate::Selection { active: src.start, anchor: src.start, ranges: vec![target.union(&src)] };
        Ok(Json::Null)
    })
}

pub(super) fn fill_series(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let r = target_range(s, p)?;
    let rows = str_param(p, "direction").map(|d| d == "rows").unwrap_or(r.width() > r.height());
    let kind = str_param(p, "type").unwrap_or("linear").to_string();
    let step = f64_param(p, "step").unwrap_or(1.0);
    let stop = f64_param(p, "stop");
    let unit = str_param(p, "dateUnit").unwrap_or("day").to_string();
    edit(s, |cx| {
        cx.entry = true;
        crate::fill::series(cx, sheet, crate::fill::SeriesOptions { range: r, rows, kind: &kind, step, stop, unit: &unit })?;
        Ok(Json::Null)
    })
}

pub(super) fn flash_fill(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let r = target_range(s, p)?;
    let n = edit(s, |cx| {
        cx.entry = true;
        crate::fill::flash_fill(cx, sheet, r.start)
    })?;
    if n == 0 {
        return Err(EngineError::Other(
            "We looked at all the data next to your selection and didn't see a pattern for filling in values for you.".into(),
        ));
    }
    Ok(json!({"filled": n}))
}
