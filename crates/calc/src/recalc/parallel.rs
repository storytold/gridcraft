//! Parallel formula evaluation on native builds (WASM stays on the caller thread).

use super::graph::{Graph, HashMap, HashSet, Key};
use crate::spill_index::SpillIndex;
use gridcraft_core::{Array, Value};
use gridcraft_model::Workbook;
use std::thread::ThreadId;

#[cfg(not(target_arch = "wasm32"))]
use super::pass_host::{apply_displayed_precision, finish_formula, fit_to_range, spill_cells_in_range};
#[cfg(not(target_arch = "wasm32"))]
use crate::eval::{Evaluator, Host, MAX_CELLS, binary_values};
#[cfg(not(target_arch = "wasm32"))]
use gridcraft_core::{CellError, CellRef, RangeRef};
#[cfg(not(target_arch = "wasm32"))]
use gridcraft_formula::{BinOp, Expr, SheetSel, UnOp};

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
struct FrozenHost<'a> {
    wb: &'a Workbook,
    prior: &'a HashMap<Key, Value>,
    spills: &'a HashMap<Key, std::sync::Arc<Array>>,
    /// The pass's spill index. A point read asks one block, then picks the winning anchor.
    spill_index: &'a SpillIndex,
    now: f64,
    at: Key,
    used: HashMap<usize, Option<RangeRef>>,
    /// Formulas of this level that are not in `prior` yet, including those the caller thread
    /// still has to run. A worker that reads one defers instead of taking the stored value.
    pending_parallel: &'a HashSet<Key>,
    deferred: bool,
}

/// Value a spill covers at `c`, if any. The anchor cell itself is the formula's own result.
/// Overlapping areas: the anchor later in reading order wins. Candidate lookup stays in the
/// spatial index; this only compares the anchors that cover `c`.
#[cfg(not(target_arch = "wasm32"))]
fn spill_value(index: &SpillIndex, spills: &HashMap<Key, std::sync::Arc<Array>>, sheet: usize, c: CellRef) -> Option<Value> {
    let mut best: Option<CellRef> = None;
    index.candidates_at(sheet, c, &mut |anchor| {
        if anchor != c {
            best = match best {
                None => Some(anchor),
                Some(b) if (anchor.row, anchor.col) > (b.row, b.col) => Some(anchor),
                other => other,
            };
        }
        true
    });
    let anchor = best?;
    let arr = spills.get(&(sheet, anchor))?;
    let dr = (c.row - anchor.row) as usize;
    let dc = (c.col - anchor.col) as usize;
    arr.get(dr, dc).cloned()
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
        if let Some(v) = spill_value(self.spill_index, self.spills, sheet, c) {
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
            // A Python cell has no formula. Its kept result is in `prior` once the caller has
            // laid it out, and still pending when this level has not.
            let value = if cell.formula.is_some() || cell.py.is_some() { self.cell_value(sheet, c) } else { cell.value.clone() };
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
        for (anchor, arr) in super::pass_host::spills_in_reading_order(self.spills, sheet) {
            super::pass_host::each_spill_cell_in(anchor.1, arr, range, |c, dr, dc| {
                let i = (c.row - range.start.row) as usize * w + (c.col - range.start.col) as usize;
                if let Some(slot) = out.get_mut(i) {
                    *slot = arr.get(dr, dc).cloned().unwrap_or_default();
                }
            });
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
                if cell.formula.is_some() || cell.py.is_some() || n >= vals.len() {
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
            let go = if cell.formula.is_some() || cell.py.is_some() {
                if i < extras.len() && extras[i].0 == c {
                    i += 1;
                }
                let v = self.cell_value(sheet, c);
                f(&v)
            } else if i < extras.len() && extras[i].0 == c {
                // A stored constant is written first. A leftover spill fills the address only
                // when that constant is empty, and is not emitted as well.
                if cell.value.is_empty() {
                    let v = extras[i].1.clone();
                    i += 1;
                    f(&v)
                } else {
                    i += 1;
                    f(&cell.value)
                }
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

/// One stored cell already read in this chunk. The workbook does not change while the chunk runs,
/// so the next formula that reads the same cell skips the sheet lookup. A miss, a deferral and a
/// value taken from `prior` are not stored: those are not the sheet's value.
#[cfg(not(target_arch = "wasm32"))]
struct CachedCell {
    sheet: usize,
    cell: CellRef,
    value: Value,
}

#[cfg(not(target_arch = "wasm32"))]
struct FlatEnv<'a> {
    wb: &'a Workbook,
    prior: &'a HashMap<Key, Value>,
    pending_parallel: &'a HashSet<Key>,
    cache: &'a mut Option<CachedCell>,
    /// `spend_flat` ran out of `EVAL_WORK`. Distinct from "not a flat formula".
    over_budget: bool,
}

#[cfg(not(target_arch = "wasm32"))]
fn eval_flat_scalar(env: &mut FlatEnv<'_>, sheet: usize, expr: &Expr, budget: &mut u64) -> Option<Value> {
    eval_flat_scalar_at(env, sheet, expr, 0, budget)
}

/// `false` when `n` does not fit in the caller's aggregate work budget.
/// A failed spend sets `over_budget` so the host runs the formula instead of `FrozenHost`.
#[cfg(not(target_arch = "wasm32"))]
fn spend_flat(env: &mut FlatEnv<'_>, budget: &mut u64, n: u64) -> bool {
    match budget.checked_sub(n) {
        Some(left) => {
            *budget = left;
            true
        }
        None => {
            env.over_budget = true;
            false
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn eval_flat_scalar_at(env: &mut FlatEnv<'_>, sheet: usize, expr: &Expr, depth: u32, budget: &mut u64) -> Option<Value> {
    if depth > 64 {
        return None;
    }
    // One unit per expression, as `Evaluator::enter` charges, plus each aggregate range below.
    if !spend_flat(env, budget, 1) {
        return None;
    }
    let next = depth + 1;
    match expr {
        Expr::Paren(e) => eval_flat_scalar_at(env, sheet, e, next, budget),
        Expr::Number(n) => Some(Value::number(*n)),
        Expr::Bool(b) => Some(Value::Bool(*b)),
        Expr::Text(t) => Some(Value::Text(std::sync::Arc::clone(t))),
        Expr::Error(e) => Some(Value::Error(*e)),
        Expr::Unary(op, e) => {
            let Value::Number(n) = eval_flat_scalar_at(env, sheet, e, next, budget)? else {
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
            if env.pending_parallel.contains(&key) && !env.prior.contains_key(&key) {
                return None;
            }
            if let Some(v) = env.prior.get(&key) {
                return Some(v.clone());
            }
            if let Some(hit) = env.cache.as_ref()
                && hit.sheet == sheet
                && hit.cell == range.start
            {
                return Some(hit.value.clone());
            }
            let value = env.wb.sheet(sheet)?.value(range.start);
            *env.cache = Some(CachedCell { sheet, cell: range.start, value: value.clone() });
            Some(value)
        }
        Expr::Binary(op, a, b) if !matches!(op, BinOp::Range | BinOp::Union | BinOp::Intersect) => {
            let x = eval_flat_scalar_at(env, sheet, a, next, budget)?;
            let y = eval_flat_scalar_at(env, sheet, b, next, budget)?;
            Some(binary_values(*op, &x, &y, env.wb.date_system))
        }
        Expr::Call(name, args) if matches!(name.as_str(), "SUM" | "COUNT" | "AVERAGE") => eval_flat_agg(env, sheet, name, args, next, budget),
        _ => None,
    }
}

/// A root `+` or `-` snaps, and only when both sides are numbers. Anything else (an array, a
/// blank, text, an error, a budget miss) returns `None` so `value_root` runs instead. The root
/// node is charged before its children, matching `Evaluator::enter`.
#[cfg(not(target_arch = "wasm32"))]
fn eval_root_snapped(env: &mut FlatEnv<'_>, sheet: usize, op: BinOp, a: &Expr, b: &Expr, budget: &mut u64) -> Option<Value> {
    if !spend_flat(env, budget, 1) {
        return None;
    }
    let x = eval_flat_scalar_at(env, sheet, a, 1, budget)?;
    let y = eval_flat_scalar_at(env, sheet, b, 1, budget)?;
    match (op, x, y) {
        (BinOp::Add, Value::Number(x), Value::Number(y)) => Some(Value::number(gridcraft_core::arith::snap_add(x, y))),
        (BinOp::Sub, Value::Number(x), Value::Number(y)) => Some(Value::number(gridcraft_core::arith::snap_add(x, -y))),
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

/// Running total of a flat `SUM`, `COUNT` or `AVERAGE`.
#[cfg(not(target_arch = "wasm32"))]
struct FlatFold {
    sum: f64,
    last: Option<f64>,
    count: u64,
    error: Option<CellError>,
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn fold_stored_ref(
    wb: &Workbook,
    sheet: usize,
    range: RangeRef,
    fold: &mut FlatFold,
    prior: &HashMap<Key, Value>,
    pending_parallel: &HashSet<Key>,
) -> bool {
    let Some(sh) = wb.sheet(sheet) else { return false };
    if !sh.spill.is_empty() || !sh.spill_ranges.is_empty() {
        return false;
    }
    let mut accept = |cell: &gridcraft_model::Cell, c: CellRef| -> bool {
        // A formula or a Python cell already calculated (or still to be) is not the stored
        // value. Python cells have no formula; their kept result lives in the pass.
        if (cell.formula.is_some() || cell.py.is_some()) && (prior.contains_key(&(sheet, c)) || pending_parallel.contains(&(sheet, c))) {
            return false;
        }
        match &cell.value {
            Value::Number(n) => {
                acc_add(&mut fold.sum, &mut fold.last, *n);
                fold.count = fold.count.saturating_add(1);
                true
            }
            Value::Error(e) => {
                if fold.error.is_none() {
                    fold.error = Some(*e);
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
fn eval_flat_agg(env: &mut FlatEnv<'_>, sheet: usize, name: &str, args: &[Expr], depth: u32, budget: &mut u64) -> Option<Value> {
    if depth > 64 {
        return None;
    }
    if args.is_empty() {
        return Some(Value::Error(CellError::Value));
    }
    let mut fold = FlatFold { sum: 0.0, last: None, count: 0, error: None };
    for a in args {
        match a {
            Expr::Paren(e) => match eval_flat_scalar_at(env, sheet, e, depth + 1, budget)? {
                Value::Number(n) => {
                    acc_add(&mut fold.sum, &mut fold.last, n);
                    fold.count = fold.count.saturating_add(1);
                }
                Value::Error(e) => {
                    if fold.error.is_none() {
                        fold.error = Some(e);
                    }
                }
                Value::Bool(_) | Value::Text(_) | Value::Empty | Value::Array(_) => return None,
            },
            Expr::Number(n) => match Value::number(*n) {
                Value::Number(n) => {
                    acc_add(&mut fold.sum, &mut fold.last, n);
                    fold.count = fold.count.saturating_add(1);
                }
                Value::Error(e) => {
                    if fold.error.is_none() {
                        fold.error = Some(e);
                    }
                }
                _ => return None,
            },
            Expr::Ref(r) if matches!(r.sheet, SheetSel::Current) => {
                // The reference node, then the cells the caller would charge for the walked block.
                // COUNT reuses the host's constant-block count and does not charge the rectangle.
                let range = r.range();
                if !spend_flat(env, budget, 1) {
                    return None;
                }
                if name != "COUNT" && !spend_flat(env, budget, crate::eval::aggregate_ref_charge(env.wb, sheet, range)) {
                    return None;
                }
                if !fold_stored_ref(env.wb, sheet, range, &mut fold, env.prior, env.pending_parallel) {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let plain = fold.sum + fold.last.unwrap_or(0.0);
    let value = if name != "COUNT"
        && let Some(e) = fold.error
    {
        Value::Error(e)
    } else if name == "COUNT" {
        Value::number(fold.count as f64)
    } else if name == "AVERAGE" {
        if fold.count == 0 { Value::Error(CellError::Div0) } else { Value::number(plain / fold.count as f64) }
    } else {
        Value::number(fold.last.map_or(fold.sum, |l| gridcraft_core::arith::snap_add(fold.sum, l)))
    };
    Some(value)
}

#[cfg(not(target_arch = "wasm32"))]
fn eval_frozen(
    inp: &FrozenIn<'_>,
    k: Key,
    legacy: Option<RangeRef>,
    precision: Option<&mut crate::DisplayedPrecision>,
    spills_live: bool,
    cache: &mut Option<CachedCell>,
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
    // The flat path reads stored cells, not spills. A spill still only in this pass, or already
    // on a sheet, has to go through `FrozenHost`. `(A1-B1)` is a Paren: it takes the flat path
    // and does not snap. A bare root `+` or `-` snaps when both sides are numbers.
    if !spills_live && legacy.is_none() {
        let mut work = crate::eval::EVAL_WORK;
        let mut env = FlatEnv { wb: inp.wb, prior: inp.prior, pending_parallel: inp.pending_parallel, cache, over_budget: false };
        let flat = match expr.as_ref() {
            Expr::Binary(op @ (BinOp::Add | BinOp::Sub), a, b) => eval_root_snapped(&mut env, k.0, *op, a, b, &mut work),
            _ => eval_flat_scalar(&mut env, k.0, expr, &mut work),
        };
        // A flat formula that ran out of work is finished on the host. `PassHost` does not
        // charge a constant block for COUNT; `FrozenHost` would publish `#CALC!`.
        if env.over_budget {
            return Err(());
        }
        if let Some(v) = flat
            && !v.is_empty()
            && !matches!(v, Value::Array(_))
        {
            // Round before returning: this path never reaches `finish_formula`.
            return Ok((apply_displayed_precision(precision, inp.wb, k, v), None));
        }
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

/// One level handed to the workers. One value so the call is not a long argument list.
pub(super) struct LevelIn<'a> {
    pub(super) wb: &'a Workbook,
    pub(super) graph: &'a Graph,
    pub(super) keys: &'a [Key],
    pub(super) prior: &'a HashMap<Key, Value>,
    pub(super) spills: &'a HashMap<Key, std::sync::Arc<Array>>,
    pub(super) spill_index: &'a SpillIndex,
    pub(super) now: f64,
    pub(super) threads: usize,
    pub(super) pending: &'a HashSet<Key>,
    pub(super) in_pass: &'a HashSet<Key>,
}

pub(super) fn eval_level(inp: &LevelIn<'_>) -> Option<EvalLevelOut> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (inp.wb, inp.graph, inp.keys, inp.prior, inp.spills, inp.spill_index, inp.now, inp.threads, inp.pending, inp.in_pass);
        None
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        eval_level_native(inp)
    }
}

/// A chunk thinner than this costs more to spawn than the formulas save. 512 formulas and a cap
/// of 64 would otherwise be 64 chunks of 8.
#[cfg(not(target_arch = "wasm32"))]
const MIN_FORMULAS_PER_CHUNK: usize = 32;

/// How many chunks `keys.chunks(n.div_ceil(pieces))` may use. The last chunk stays at least
/// [`MIN_FORMULAS_PER_CHUNK`] long, unless the whole level is shorter than that. `threads == 1`
/// and an empty level stay one piece so the caller never divides by zero.
#[cfg(not(target_arch = "wasm32"))]
fn chunk_pieces(n: usize, threads: usize) -> usize {
    if n == 0 || threads <= 1 {
        return 1;
    }
    let mut pieces = threads.min(n);
    while pieces > 1 {
        let width = n.div_ceil(pieces);
        let remainder = n % width;
        let last = if remainder == 0 { width } else { remainder };
        if last >= MIN_FORMULAS_PER_CHUNK {
            return pieces;
        }
        pieces -= 1;
    }
    1
}

#[cfg(not(target_arch = "wasm32"))]
fn eval_level_native(inp: &LevelIn<'_>) -> Option<EvalLevelOut> {
    if inp.keys.is_empty() {
        return Some(EvalLevelOut { values: Vec::new(), spills: HashMap::default(), deferred: Vec::new(), threads: HashMap::default() });
    }
    let spill_ref = inp.spill_index;
    // Once per level: workers only read these maps, and the sheets do not change until write-back.
    let spills_live = !inp.spills.is_empty() || inp.wb.sheets.iter().any(|sheet| !sheet.spill.is_empty() || !sheet.spill_ranges.is_empty());
    let pieces = chunk_pieces(inp.keys.len(), inp.threads);
    let width = inp.keys.len().div_ceil(pieces);
    let slices: Vec<&[Key]> = inp.keys.chunks(width).collect();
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
                    let mut precision = inp.wb.calc.precision_as_displayed.then(crate::DisplayedPrecision::new);
                    let mut cache = None;
                    let frozen = FrozenIn {
                        wb: inp.wb,
                        graph: inp.graph,
                        prior: inp.prior,
                        spills: inp.spills,
                        spill_index: spill_ref,
                        now: inp.now,
                        pending_parallel: inp.pending,
                        in_pass: inp.in_pass,
                    };
                    for &k in chunk {
                        let legacy = inp.graph.nodes.get(&k).and_then(|n| n.legacy);
                        match eval_frozen(&frozen, k, legacy, precision.as_mut(), spills_live, &mut cache) {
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{MIN_FORMULAS_PER_CHUNK, chunk_pieces};

    #[test]
    fn every_chunk_meets_the_floor_when_the_level_does() {
        let ns = [512usize, 513, 1000, 1057, 100_000];
        let threads = [2usize, 31, 33, 48, 64];
        for n in ns {
            for t in threads {
                let pieces = chunk_pieces(n, t);
                let width = n.div_ceil(pieces);
                let mut left = n;
                while left > 0 {
                    let take = width.min(left);
                    assert!(take >= MIN_FORMULAS_PER_CHUNK, "n={n} threads={t} pieces={pieces} width={width} take={take}");
                    left -= take;
                }
                if n == 512 && t >= 16 {
                    assert_eq!(pieces, 16, "threads={t}");
                    assert_eq!(width, 32, "threads={t}");
                }
            }
        }
        assert_eq!(chunk_pieces(0, 64), 1);
        assert_eq!(chunk_pieces(512, 1), 1);
    }
}
