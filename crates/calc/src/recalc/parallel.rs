//! Parallel formula evaluation on native builds (WASM stays on the caller thread).

use super::graph::{Graph, HashMap, HashSet, Key};
use super::pass_host::{apply_displayed_precision, finish_formula, fit_to_range, spill_cells_in_range};
use crate::eval::{Evaluator, Host, MAX_CELLS, binary_values};
use gridcraft_core::{Array, CellError, CellRef, RangeRef, Value};
use gridcraft_formula::{BinOp, Expr, SheetSel, UnOp};
use gridcraft_model::Workbook;
use std::thread::ThreadId;

/// Cell a worker should panic on, for tests. `u64::MAX` is off. Sheet in the high bits, then the
/// row (20 bits) and the column (14 bits). Only [`eval_frozen`] reads it, so the host fallback
/// does not panic too.
#[cfg(test)]
pub(super) static WORKER_PANIC_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
/// Set when a worker reaches the panic guard, including when the panic is caught.
#[cfg(test)]
pub(super) static WORKER_PANIC_HIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
fn worker_panic_bits(k: Key) -> u64 {
    let sheet = (k.0 as u64) & 0x3FFF_FFFF;
    let row = u64::from(k.1.row) & 0xF_FFFF;
    let col = u64::from(k.1.col) & 0x3FFF;
    (sheet << 34) | (row << 14) | col
}

/// Arms or clears the worker panic guard. `None` turns it off.
#[cfg(test)]
pub(super) fn test_panic_at(k: Option<Key>) {
    let bits = k.map(worker_panic_bits).unwrap_or(u64::MAX);
    WORKER_PANIC_HIT.store(false, std::sync::atomic::Ordering::Relaxed);
    WORKER_PANIC_AT.store(bits, std::sync::atomic::Ordering::Relaxed);
}

pub(super) struct EvalLevelOut {
    pub values: Vec<(Key, Value)>,
    pub spills: HashMap<Key, std::sync::Arc<Array>>,
    pub deferred: Vec<Key>,
    pub threads: HashMap<Key, ThreadId>,
}

#[cfg(not(target_arch = "wasm32"))]
struct SpillCover {
    anchor: Key,
    start_row: u32,
    end_row: u32,
    start_col: u32,
    array: std::sync::Arc<Array>,
}

#[cfg(not(target_arch = "wasm32"))]
struct SpillIndex {
    by_col: HashMap<(usize, u32), Vec<SpillCover>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SpillIndex {
    fn build(spills: &HashMap<Key, std::sync::Arc<Array>>) -> Self {
        let mut by_col: HashMap<(usize, u32), Vec<SpillCover>> = HashMap::default();
        for (anchor, arr) in spills {
            let end_row = anchor.1.row.saturating_add((arr.rows as u32).saturating_sub(1));
            for cc in 0..arr.cols {
                let col = anchor.1.col.saturating_add(cc as u32);
                by_col.entry((anchor.0, col)).or_default().push(SpillCover {
                    anchor: *anchor,
                    start_row: anchor.1.row,
                    end_row,
                    start_col: anchor.1.col,
                    array: std::sync::Arc::clone(arr),
                });
            }
        }
        for v in by_col.values_mut() {
            v.sort_by_key(|c| (c.start_row, c.start_col, c.anchor.1.row, c.anchor.1.col));
        }
        SpillIndex { by_col }
    }

    fn spill_value(&self, sheet: usize, c: CellRef) -> Option<Value> {
        let list = self.by_col.get(&(sheet, c.col))?;
        let hi = list.partition_point(|cover| cover.start_row <= c.row);
        let mut best: Option<&SpillCover> = None;
        for cover in &list[..hi] {
            if c.row <= cover.end_row && c.col >= cover.start_col && c != cover.anchor.1 {
                best = match best {
                    None => Some(cover),
                    Some(b) if (cover.anchor.1.row, cover.anchor.1.col) > (b.anchor.1.row, b.anchor.1.col) => Some(cover),
                    other => other,
                };
            }
        }
        let cover = best?;
        let dr = (c.row - cover.anchor.1.row) as usize;
        let dc = (c.col - cover.anchor.1.col) as usize;
        cover.array.get(dr, dc).cloned()
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct FrozenHost<'a> {
    wb: &'a Workbook,
    prior: &'a HashMap<Key, Value>,
    spills: &'a HashMap<Key, std::sync::Arc<Array>>,
    spill_index: &'a SpillIndex,
    now: f64,
    at: Key,
    used: HashMap<usize, Option<RangeRef>>,
    pending_parallel: &'a HashSet<Key>,
    deferred: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Host for FrozenHost<'_> {
    fn workbook(&self) -> &Workbook {
        self.wb
    }

    fn spill_range(&mut self, sheet: usize, anchor: CellRef) -> Option<RangeRef> {
        let k = (sheet, anchor);
        if self.prior.contains_key(&k) || self.spills.contains_key(&k) {
            let arr = self.spills.get(&k)?;
            let end = CellRef::new(
                anchor.row.saturating_add((arr.rows as u32).saturating_sub(1)),
                anchor.col.saturating_add((arr.cols as u32).saturating_sub(1)),
            );
            return Some(RangeRef::new(anchor, end));
        }
        self.wb.sheet(sheet)?.spill_ranges.get(&anchor).copied()
    }

    fn cell_value(&mut self, sheet: usize, c: CellRef) -> Value {
        let k = (sheet, c);
        if self.pending_parallel.contains(&k) && !self.prior.contains_key(&k) {
            self.deferred = true;
            return self.wb.sheet(sheet).map(|s| s.value(c)).unwrap_or_default();
        }
        if let Some(v) = self.prior.get(&k) {
            return v.clone();
        }
        if let Some(v) = self.spill_index.spill_value(sheet, c) {
            return v;
        }
        self.wb.sheet(sheet).map(|s| s.value(c)).unwrap_or_default()
    }

    fn range_values(&mut self, sheet: usize, range: RangeRef) -> Vec<Value> {
        let (h, w) = (range.height() as usize, range.width() as usize);
        let Some(len) = h.checked_mul(w) else { return Vec::new() };
        if len as u64 > MAX_CELLS {
            return Vec::new();
        }
        let mut out = vec![Value::Empty; len];
        let Some(sh) = self.wb.sheet(sheet) else { return out };
        for (c, cell) in sh.cells.iter_range(range) {
            let i = (c.row - range.start.row) as usize * w + (c.col - range.start.col) as usize;
            let value = if cell.formula.is_some() { self.cell_value(sheet, c) } else { cell.value.clone() };
            if let Some(slot) = out.get_mut(i) {
                *slot = value;
            }
        }
        for (c, v) in sh.spill.range(range.start..=range.end) {
            if range.contains(*c) {
                let i = (c.row - range.start.row) as usize * w + (c.col - range.start.col) as usize;
                if let Some(slot) = out.get_mut(i)
                    && slot.is_empty()
                {
                    *slot = v.clone();
                }
            }
        }
        for (anchor, arr) in self.spills {
            if anchor.0 != sheet {
                continue;
            }
            for r in 0..arr.rows {
                for cc in 0..arr.cols {
                    let c = CellRef::new(anchor.1.row.saturating_add(r as u32), anchor.1.col.saturating_add(cc as u32));
                    if c != anchor.1 && range.contains(c) {
                        let i = (c.row - range.start.row) as usize * w + (c.col - range.start.col) as usize;
                        if let Some(slot) = out.get_mut(i) {
                            *slot = arr.get(r, cc).cloned().unwrap_or_default();
                        }
                    }
                }
            }
        }
        out
    }

    fn visit_range(&mut self, sheet: usize, range: RangeRef, f: &mut dyn FnMut(&Value) -> bool) -> bool {
        let wb = self.wb;
        let Some(sh) = wb.sheet(sheet) else { return false };
        if self.spills.is_empty() && sh.spill.is_empty() && range.height() == 1 && range.width() <= 32 {
            let mut vals: [Value; 32] = std::array::from_fn(|_| Value::Empty);
            let mut n = 0usize;
            let mut plain = true;
            for (_, cell) in sh.cells.row(range.start.row, range.start.col, range.end.col) {
                if cell.formula.is_some() || n >= vals.len() {
                    plain = false;
                    break;
                }
                vals[n] = cell.value.clone();
                n += 1;
            }
            if plain {
                for v in vals.iter().take(n) {
                    if !f(v) {
                        return true;
                    }
                }
                return true;
            }
        }
        let Some(extras) = spill_cells_in_range(sheet, range, &sh.spill, self.spills) else {
            return false;
        };
        let mut i = 0;
        for (c, cell) in sh.cells.iter_range(range) {
            while i < extras.len() && extras[i].0 < c {
                if !f(&extras[i].1) {
                    return true;
                }
                i += 1;
            }
            let go = if cell.formula.is_some() {
                if i < extras.len() && extras[i].0 == c {
                    i += 1;
                }
                let v = self.cell_value(sheet, c);
                f(&v)
            } else if i < extras.len() && extras[i].0 == c {
                let v = extras[i].1.clone();
                i += 1;
                f(&v)
            } else {
                f(&cell.value)
            };
            if !go {
                return true;
            }
        }
        while i < extras.len() {
            if !f(&extras[i].1) {
                return true;
            }
            i += 1;
        }
        true
    }

    fn used_range(&mut self, sheet: usize) -> Option<RangeRef> {
        let wb = self.wb;
        *self.used.entry(sheet).or_insert_with(|| wb.sheet(sheet).and_then(|s| s.used_range()))
    }

    fn now_serial(&self) -> f64 {
        self.now
    }

    fn random(&mut self) -> f64 {
        // A computed criterion calls this once per record. This draw does not advance, so the
        // formula is finished on the caller, whose RNG does.
        self.deferred = true;
        let mut x = 0x9E37_79B9_7F4A_7C15u64
            ^ ((self.at.0 as u64) << 32)
            ^ (self.at.1.row as u64).wrapping_mul(0x1000_0001)
            ^ (self.at.1.col as u64).wrapping_mul(0x9E37);
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct FrozenIn<'a> {
    wb: &'a Workbook,
    graph: &'a Graph,
    prior: &'a HashMap<Key, Value>,
    spills: &'a HashMap<Key, std::sync::Arc<Array>>,
    spill_index: &'a SpillIndex,
    now: f64,
    pending_parallel: &'a HashSet<Key>,
    in_pass: &'a HashSet<Key>,
}

#[cfg(not(target_arch = "wasm32"))]
struct WorkerOut {
    values: Vec<(Key, Value)>,
    spills: HashMap<Key, std::sync::Arc<Array>>,
    deferred: Vec<Key>,
    threads: HashMap<Key, ThreadId>,
}

#[cfg(not(target_arch = "wasm32"))]
fn eval_flat_scalar(
    wb: &Workbook,
    sheet: usize,
    expr: &Expr,
    prior: &HashMap<Key, Value>,
    pending_parallel: &HashSet<Key>,
    budget: &mut u64,
) -> Option<Value> {
    eval_flat_scalar_at(wb, sheet, expr, 0, prior, pending_parallel, budget)
}

/// `false` when `n` does not fit in the caller's aggregate work budget.
fn spend_flat(budget: &mut u64, n: u64) -> bool {
    match budget.checked_sub(n) {
        Some(left) => {
            *budget = left;
            true
        }
        None => false,
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn eval_flat_scalar_at(
    wb: &Workbook,
    sheet: usize,
    expr: &Expr,
    depth: u32,
    prior: &HashMap<Key, Value>,
    pending_parallel: &HashSet<Key>,
    budget: &mut u64,
) -> Option<Value> {
    if depth > 64 {
        return None;
    }
    // One unit per expression, as `Evaluator::enter` charges, plus each aggregate range below.
    if !spend_flat(budget, 1) {
        return None;
    }
    let next = depth + 1;
    match expr {
        Expr::Paren(e) => eval_flat_scalar_at(wb, sheet, e, next, prior, pending_parallel, budget),
        Expr::Number(n) => Some(Value::number(*n)),
        Expr::Bool(b) => Some(Value::Bool(*b)),
        Expr::Text(t) => Some(Value::Text(std::sync::Arc::clone(t))),
        Expr::Error(e) => Some(Value::Error(*e)),
        Expr::Unary(op, e) => {
            let Value::Number(n) = eval_flat_scalar_at(wb, sheet, e, next, prior, pending_parallel, budget)? else {
                return None;
            };
            match op {
                UnOp::Neg => Some(Value::number(-n)),
                UnOp::Plus => Some(Value::number(n)),
                UnOp::Percent => Some(Value::number(n / 100.0)),
                UnOp::At | UnOp::Spill | UnOp::Trim(_) => None,
            }
        }
        Expr::Ref(r) => {
            if !matches!(r.sheet, SheetSel::Current) {
                return None;
            }
            let range = r.range();
            if !range.is_single() {
                return None;
            }
            let key = (sheet, range.start);
            if pending_parallel.contains(&key) && !prior.contains_key(&key) {
                return None;
            }
            if let Some(v) = prior.get(&key) {
                return Some(v.clone());
            }
            Some(wb.sheet(sheet)?.value(range.start))
        }
        Expr::Binary(op, a, b) if !matches!(op, BinOp::Range | BinOp::Union | BinOp::Intersect) => {
            let x = eval_flat_scalar_at(wb, sheet, a, next, prior, pending_parallel, budget)?;
            let y = eval_flat_scalar_at(wb, sheet, b, next, prior, pending_parallel, budget)?;
            Some(binary_values(*op, &x, &y, wb.date_system))
        }
        Expr::Call(name, args) if matches!(name.as_str(), "SUM" | "COUNT" | "AVERAGE") => {
            eval_flat_agg(wb, sheet, name, args, next, prior, pending_parallel, budget)
        }
        _ => None,
    }
}

/// Every number but the last goes into `sum`, so only `SUM` snaps its last addition (`Acc::add`).
#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn acc_add(sum: &mut f64, last: &mut Option<f64>, n: f64) {
    if let Some(prev) = last.replace(n) {
        *sum += prev;
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
#[allow(clippy::too_many_arguments)]
fn fold_stored_ref(
    wb: &Workbook,
    sheet: usize,
    range: RangeRef,
    sum: &mut f64,
    last: &mut Option<f64>,
    count: &mut u64,
    error: &mut Option<CellError>,
    prior: &HashMap<Key, Value>,
    pending_parallel: &HashSet<Key>,
) -> bool {
    let Some(sh) = wb.sheet(sheet) else { return false };
    if !sh.spill.is_empty() || !sh.spill_ranges.is_empty() {
        return false;
    }
    let mut accept = |cell: &gridcraft_model::Cell, c: CellRef| -> bool {
        if cell.formula.is_some() && (prior.contains_key(&(sheet, c)) || pending_parallel.contains(&(sheet, c))) {
            return false;
        }
        match &cell.value {
            Value::Number(n) => {
                acc_add(sum, last, *n);
                *count = count.saturating_add(1);
                true
            }
            Value::Error(e) => {
                if error.is_none() {
                    *error = Some(*e);
                }
                true
            }
            Value::Array(_) => false,
            _ => true,
        }
    };
    if range.height() == 1 {
        let row = range.start.row;
        for (col, cell) in sh.cells.row(row, range.start.col, range.end.col) {
            if !accept(cell, CellRef::new(row, col)) {
                return false;
            }
        }
    } else {
        for (c, cell) in sh.cells.iter_range(range) {
            if !accept(cell, c) {
                return false;
            }
        }
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
#[allow(clippy::too_many_arguments)]
fn eval_flat_agg(
    wb: &Workbook,
    sheet: usize,
    name: &str,
    args: &[Expr],
    depth: u32,
    prior: &HashMap<Key, Value>,
    pending_parallel: &HashSet<Key>,
    budget: &mut u64,
) -> Option<Value> {
    if depth > 64 {
        return None;
    }
    if args.is_empty() {
        return Some(Value::Error(CellError::Value));
    }
    let mut sum = 0.0;
    let mut last: Option<f64> = None;
    let mut count = 0u64;
    let mut error: Option<CellError> = None;
    for a in args {
        match a {
            Expr::Paren(e) => match eval_flat_scalar_at(wb, sheet, e, depth + 1, prior, pending_parallel, budget)? {
                Value::Number(n) => {
                    acc_add(&mut sum, &mut last, n);
                    count = count.saturating_add(1);
                }
                Value::Error(e) => {
                    if error.is_none() {
                        error = Some(e);
                    }
                }
                Value::Bool(_) | Value::Text(_) | Value::Empty | Value::Array(_) => return None,
            },
            Expr::Number(n) => match Value::number(*n) {
                Value::Number(n) => {
                    acc_add(&mut sum, &mut last, n);
                    count = count.saturating_add(1);
                }
                Value::Error(e) => {
                    if error.is_none() {
                        error = Some(e);
                    }
                }
                _ => return None,
            },
            Expr::Ref(r) if matches!(r.sheet, SheetSel::Current) => {
                // The reference node, then the cells the caller would charge for the walked block.
                let range = r.range();
                if !spend_flat(budget, 1) || !spend_flat(budget, crate::eval::aggregate_ref_charge(wb, sheet, range)) {
                    return None;
                }
                if !fold_stored_ref(wb, sheet, range, &mut sum, &mut last, &mut count, &mut error, prior, pending_parallel) {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let plain = sum + last.unwrap_or(0.0);
    let value = if name != "COUNT"
        && let Some(e) = error
    {
        Value::Error(e)
    } else if name == "COUNT" {
        Value::number(count as f64)
    } else if name == "AVERAGE" {
        if count == 0 { Value::Error(CellError::Div0) } else { Value::number(plain / count as f64) }
    } else {
        Value::number(last.map_or(sum, |l| gridcraft_core::arith::snap_add(sum, l)))
    };
    Some(value)
}

#[cfg(not(target_arch = "wasm32"))]
fn eval_frozen(
    inp: &FrozenIn<'_>,
    k: Key,
    legacy: Option<RangeRef>,
    precision: Option<&mut crate::DisplayedPrecision>,
) -> Result<(Value, Option<std::sync::Arc<Array>>), ()> {
    #[cfg(test)]
    if WORKER_PANIC_AT.load(std::sync::atomic::Ordering::Relaxed) == worker_panic_bits(k) {
        WORKER_PANIC_HIT.store(true, std::sync::atomic::Ordering::Relaxed);
        panic!("worker panic test");
    }
    let Some(expr) = inp.graph.nodes.get(&k).and_then(|n| n.expr.as_ref()) else {
        // No formula (a Python cell): the host lays out the kept result.
        return Err(());
    };
    // A root + or - snaps. The flat path does not, so leave it for `value_root`. `(A1-B1)` is a
    // Paren at the root and still takes the flat path.
    let mut work = crate::eval::EVAL_WORK;
    if legacy.is_none()
        && !matches!(expr.as_ref(), Expr::Binary(BinOp::Add | BinOp::Sub, ..))
        && let Some(v) = eval_flat_scalar(inp.wb, k.0, expr, inp.prior, inp.pending_parallel, &mut work)
        && !v.is_empty()
        && !matches!(v, Value::Array(_))
    {
        // Round before returning: this path never reaches `finish_formula`.
        return Ok((apply_displayed_precision(precision, inp.wb, k, v), None));
    }
    let mut host = FrozenHost {
        wb: inp.wb,
        prior: inp.prior,
        spills: inp.spills,
        spill_index: inp.spill_index,
        now: inp.now,
        at: k,
        used: HashMap::default(),
        pending_parallel: inp.pending_parallel,
        deferred: false,
    };
    let v = {
        let mut ev = Evaluator::new(&mut host, k.0, k.1);
        ev.value_root(expr)
    };
    // A deferred formula is finished on the host, which rounds it itself.
    if host.deferred {
        return Err(());
    }
    // Fit a legacy array before rounding, so each cell of the entered range is rounded at its
    // own format. A spill is already the shape its cells occupy. Rounding first would copy the
    // anchor's rounded scalar into every cell of the legacy range.
    let v = match legacy {
        Some(range) => fit_to_range(v, range),
        None => v,
    };
    let v = apply_displayed_precision(precision, inp.wb, k, v);
    Ok(finish_formula(inp.wb, inp.in_pass, k, expr, v, None, true))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn eval_level(
    wb: &Workbook,
    graph: &Graph,
    keys: &[Key],
    prior: &HashMap<Key, Value>,
    spills: &HashMap<Key, std::sync::Arc<Array>>,
    now: f64,
    threads: usize,
    pending: &HashSet<Key>,
    in_pass: &HashSet<Key>,
) -> Option<EvalLevelOut> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (wb, graph, keys, prior, spills, now, threads, pending, in_pass);
        None
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        eval_level_native(wb, graph, keys, prior, spills, now, threads, pending, in_pass)
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
fn eval_level_native(
    wb: &Workbook,
    graph: &Graph,
    keys: &[Key],
    prior: &HashMap<Key, Value>,
    spills: &HashMap<Key, std::sync::Arc<Array>>,
    now: f64,
    threads: usize,
    pending: &HashSet<Key>,
    in_pass: &HashSet<Key>,
) -> Option<EvalLevelOut> {
    if keys.is_empty() {
        return Some(EvalLevelOut { values: Vec::new(), spills: HashMap::default(), deferred: Vec::new(), threads: HashMap::default() });
    }
    let spill_index = SpillIndex::build(spills);
    let spill_ref = &spill_index;
    let pieces = threads.clamp(1, keys.len());
    let width = keys.len().div_ceil(pieces);
    let slices: Vec<&[Key]> = keys.chunks(width).collect();
    let mut outs: Vec<WorkerOut> = Vec::new();
    let mut failed = false;
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in slices {
            match std::thread::Builder::new().name("gridcraft-calc".into()).spawn_scoped(scope, move || {
                // Catch inside the worker. `thread::scope` still panics on the way out if a scoped
                // thread panicked, and that would skip the host fallback below.
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut out = WorkerOut { values: Vec::new(), spills: HashMap::default(), deferred: Vec::new(), threads: HashMap::default() };
                    // One precision cache per worker: it is a local format table, not shared state.
                    let mut precision = wb.calc.precision_as_displayed.then(crate::DisplayedPrecision::new);
                    let inp = FrozenIn { wb, graph, prior, spills, spill_index: spill_ref, now, pending_parallel: pending, in_pass };
                    for &k in chunk {
                        let legacy = graph.nodes.get(&k).and_then(|n| n.legacy);
                        match eval_frozen(&inp, k, legacy, precision.as_mut()) {
                            Ok((v, sp)) => {
                                if let Some(a) = sp {
                                    out.spills.insert(k, a);
                                }
                                out.values.push((k, v));
                                #[cfg(test)]
                                out.threads.insert(k, std::thread::current().id());
                            }
                            Err(()) => out.deferred.push(k),
                        }
                    }
                    out
                }))
            }) {
                Ok(h) => handles.push(h),
                Err(_) => {
                    failed = true;
                    break;
                }
            }
        }
        // A later chunk that failed to spawn still falls back, even when earlier chunks started.
        failed |= handles.is_empty();
        for h in handles {
            match h.join() {
                Ok(Ok(out)) => outs.push(out),
                _ => failed = true,
            }
        }
    });
    if failed {
        return None;
    }
    let mut values = Vec::new();
    let mut spill_out = HashMap::default();
    let mut deferred = Vec::new();
    let mut thread_map = HashMap::default();
    for out in outs {
        values.extend(out.values);
        spill_out.extend(out.spills);
        deferred.extend(out.deferred);
        thread_map.extend(out.threads);
    }
    Some(EvalLevelOut { values, spills: spill_out, deferred, threads: thread_map })
}
