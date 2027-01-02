use super::{Arg, Array, CellError, Criterion, Ctx, R, Value, as_array, has, num_val};

// ---------------------------------------------------------------------------------------------
// Criteria aggregates

/// Bounding box of 0-based `(row, col)` blank coordinates that failed a criterion check.
#[derive(Clone, Copy, Default)]
struct BlankBox {
    bounds: Option<(usize, usize, usize, usize)>,
}

impl BlankBox {
    fn include(&mut self, r: usize, c: usize) {
        self.bounds = Some(match self.bounds {
            Some((r0, c0, r1, c1)) => (r0.min(r), c0.min(c), r1.max(r), c1.max(c)),
            None => (r, c, r, c),
        });
    }
}

/// Refreshes a scalar criterion argument if it came from a single-cell reference.
/// Multi-cell lifted criterion references are left to `call_lifted_within`'s outer retry loop.
fn refresh_scalar_criterion(ctx: &mut dyn Ctx, arg_index: usize, overrides: &mut [Option<Value>]) -> R<bool> {
    let Some(val) = ctx.refresh_range(arg_index) else {
        return Ok(false);
    };
    if ctx.exhausted() || ctx.is_suspended() {
        return Err(CellError::Calc);
    }
    if matches!(&val, Value::Array(arr) if arr.data.len() > 1) {
        return Ok(false);
    }
    if let Some(slot) = overrides.get_mut(arg_index) {
        *slot = Some(val);
    }
    Ok(true)
}

/// Refreshes the eager first criteria range and all scalar criterion references of the pairs
/// starting at `first_pair`, repeating while any refresh triggers a new spill so every eager
/// argument reflects the same settled `spill_epoch` before lazy cells are scanned.
/// Returns `true` if any argument was refreshed.
fn refresh_criteria_args(
    a: &[Arg],
    first_pair: usize,
    ctx: &mut dyn Ctx,
    overrides: &mut [Option<Value>],
    epoch: &mut u64,
    retry_cost: u64,
) -> R<bool> {
    let mut refreshed_any = false;
    let rest = a.get(first_pair..).unwrap_or(&[]);
    loop {
        let start_epoch = ctx.spill_epoch();
        *epoch = start_epoch;
        if let Some(val) = ctx.refresh_range(first_pair) {
            if ctx.exhausted() || ctx.is_suspended() {
                return Err(CellError::Calc);
            }
            if let Some(slot) = overrides.get_mut(first_pair) {
                *slot = Some(val);
            }
            refreshed_any = true;
        }
        for (pair_idx, _) in rest.chunks(2).enumerate() {
            let crit_arg = first_pair + pair_idx * 2 + 1;
            if refresh_scalar_criterion(ctx, crit_arg, overrides)? {
                refreshed_any = true;
            }
        }
        if ctx.spill_epoch() == start_epoch {
            return Ok(refreshed_any);
        }
        if !ctx.spend_work(retry_cost) {
            return Err(CellError::Calc);
        }
    }
}

/// Values at the matched positions of `target` for every (range, criteria) pair.
fn criteria_mask(
    a: &[Arg],
    first_pair: usize,
    rows: usize,
    cols: usize,
    ctx: &mut dyn Ctx,
    has_outer_lazy: bool,
    overrides: &mut [Option<Value>],
) -> R<Vec<bool>> {
    let rest = a.get(first_pair..).unwrap_or(&[]);
    if rest.is_empty() || !rest.len().is_multiple_of(2) {
        return Err(CellError::Value);
    }
    // A text criterion over 255 characters is `#VALUE!` only when there is a single criteria
    // pair. With two or more pairs Excel matches its first 255 characters instead.
    let single_pair = rest.len() == 2;
    let has_lazy = rest.chunks(2).enumerate().any(|(pair_idx, _)| ctx.lazy_range_shape(first_pair + pair_idx * 2).is_some());
    let has_any_lazy = has_outer_lazy || has_lazy;
    let mut epoch = ctx.spill_epoch();
    let mut resolved_blank_epoch: Option<u64> = None;
    loop {
        let mut mask = vec![true; rows.saturating_mul(cols)];
        let mut blank_ranges: Vec<(usize, BlankBox)> = Vec::new();
        let mut check_crits: Vec<usize> = Vec::new();
        for (pair_idx, pair) in rest.chunks(2).enumerate() {
            let (Some(range), Some(crit)) = (pair.first(), pair.get(1)) else { return Err(CellError::Value) };
            let range_arg = first_pair + pair_idx * 2;
            let crit_arg = range_arg + 1;
            let crit_val = overrides.get(crit_arg).and_then(|o| o.as_ref()).unwrap_or(&crit.value);
            let scalar = crit_val.scalar();
            if has_any_lazy && (scalar.is_empty() || ctx.has_refresh_expr(crit_arg)) {
                check_crits.push(crit_arg);
            }
            if let Some((r_rows, r_cols)) = ctx.lazy_range_shape(range_arg) {
                if r_rows != rows || r_cols != cols {
                    return Err(CellError::Value);
                }
                let c = if single_pair { Criterion::parse_arg(&scalar)? } else { Criterion::parse_arg_truncated(&scalar) };
                let mut suspended = false;
                let mut blank_box = BlankBox::default();
                for r in 0..rows {
                    for col in 0..cols {
                        let Some(m) = mask.get_mut(r * cols + col) else { continue };
                        if *m {
                            let v = ctx.lazy_cell(range_arg, r, col).unwrap_or(Value::Empty);
                            if ctx.exhausted() {
                                return Err(CellError::Calc);
                            }
                            if ctx.is_suspended() {
                                suspended = true;
                            } else if !c.matches(&v) {
                                if v.is_empty() {
                                    blank_box.include(r, col);
                                }
                                *m = false;
                            }
                        }
                    }
                }
                if suspended {
                    return Err(CellError::Calc);
                }
                if blank_box.bounds.is_some() {
                    blank_ranges.push((range_arg, blank_box));
                }
                continue;
            }
            let val_ref = if pair_idx == 0 { overrides.get(range_arg).and_then(|o| o.as_ref()).unwrap_or(&range.value) } else { &range.value };
            let r = as_array(val_ref);
            if r.rows != rows || r.cols != cols {
                return Err(CellError::Value);
            }
            let c = if single_pair { Criterion::parse_arg(&scalar)? } else { Criterion::parse_arg_truncated(&scalar) };
            let mut blank_box = BlankBox::default();
            for (idx, (m, v)) in mask.iter_mut().zip(r.iter()).enumerate() {
                if *m && !c.matches(v) {
                    if has_any_lazy && v.is_empty() && cols > 0 {
                        blank_box.include(idx / cols, idx % cols);
                    }
                    *m = false;
                }
            }
            if blank_box.bounds.is_some() {
                blank_ranges.push((range_arg, blank_box));
            }
        }
        if !has_any_lazy {
            return Ok(mask);
        }
        if (!blank_ranges.is_empty() || !check_crits.is_empty()) && ctx.spill_epoch() == epoch && resolved_blank_epoch != Some(epoch) {
            resolved_blank_epoch = Some(epoch);
            for (range_arg, blank_box) in &blank_ranges {
                if let Some((r0, c0, r1, c1)) = blank_box.bounds
                    && (!ctx.resolve_blank_spills(*range_arg, r0, c0, r1, c1) || ctx.exhausted() || ctx.is_suspended())
                {
                    return Err(CellError::Calc);
                }
            }
            for &crit_arg in &check_crits {
                if !ctx.resolve_blank_spills(crit_arg, 0, 0, usize::MAX, usize::MAX) || ctx.exhausted() || ctx.is_suspended() {
                    return Err(CellError::Calc);
                }
            }
        }
        let now_epoch = ctx.spill_epoch();
        if now_epoch == epoch {
            return Ok(mask);
        }
        let retry_cost = (rows as u64).saturating_mul(cols as u64).max(1);
        if !ctx.spend_work(retry_cost) {
            return Err(CellError::Calc);
        }
        let _ = refresh_criteria_args(a, first_pair, ctx, overrides, &mut epoch, retry_cost)?;
    }
}

/// Numbers in `target` where `mask` is set (errors at matched positions propagate).
fn masked_numbers(target: &Array, mask: &[bool]) -> R<Vec<f64>> {
    let mut out = Vec::new();
    for (v, m) in target.iter().zip(mask.iter()) {
        if !*m {
            continue;
        }
        match v {
            Value::Number(n) => out.push(*n),
            Value::Error(e) => return Err(*e),
            _ => {}
        }
    }
    Ok(out)
}

pub(super) fn countifs(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let first = as_array(&crate::util::arg(a, 0)?.value);
    let mut overrides: Vec<Option<Value>> = vec![None; a.len()];
    let mask = criteria_mask(a, 0, first.rows, first.cols, c, false, &mut overrides)?;
    num_val(mask.iter().filter(|m| **m).count() as f64)
}

/// The values of the `*IFS` target range with the mask from its pairs.
fn ifs_numbers(a: &[Arg], c: &mut dyn Ctx) -> R<Vec<f64>> {
    if let Some((rows, cols)) = c.lazy_range_shape(0) {
        let mut overrides: Vec<Option<Value>> = vec![None; a.len()];
        let mut mask = criteria_mask(a, 1, rows, cols, c, true, &mut overrides)?;
        let has_lazy_criteria = a.get(1..).unwrap_or(&[]).chunks(2).enumerate().any(|(pair_idx, _)| c.lazy_range_shape(1 + pair_idx * 2).is_some());
        let mut epoch = c.spill_epoch();
        loop {
            let mut out = Vec::new();
            let mut suspended = false;
            let mut first_err = None;
            for r in 0..rows {
                for col in 0..cols {
                    if !mask.get(r * cols + col).copied().unwrap_or(false) {
                        continue;
                    }
                    let val = c.lazy_cell(0, r, col);
                    if c.exhausted() {
                        return Err(CellError::Calc);
                    }
                    if c.is_suspended() {
                        suspended = true;
                        continue;
                    }
                    if first_err.is_none() && !suspended {
                        match val {
                            Some(Value::Number(n)) => out.push(n),
                            Some(Value::Error(e)) => first_err = Some(e),
                            _ => {}
                        }
                    }
                }
            }
            if suspended || c.exhausted() {
                return Err(CellError::Calc);
            }
            let now_epoch = c.spill_epoch();
            if now_epoch == epoch {
                if let Some(e) = first_err {
                    return Err(e);
                }
                return Ok(out);
            }
            let retry_cost = (rows as u64).saturating_mul(cols as u64).max(1);
            if !c.spend_work(retry_cost) {
                return Err(CellError::Calc);
            }
            let refreshed_any = refresh_criteria_args(a, 1, c, &mut overrides, &mut epoch, retry_cost)?;
            if has_lazy_criteria || refreshed_any {
                mask = criteria_mask(a, 1, rows, cols, c, true, &mut overrides)?;
                epoch = c.spill_epoch();
            }
        }
    }
    let target = as_array(&crate::util::arg(a, 0)?.value);
    let mut overrides: Vec<Option<Value>> = vec![None; a.len()];
    let mask = criteria_mask(a, 1, target.rows, target.cols, c, false, &mut overrides)?;
    masked_numbers(&target, &mask)
}

pub(super) fn sumifs(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    num_val(ifs_numbers(a, c)?.iter().sum())
}

pub(super) fn averageifs(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let v = ifs_numbers(a, c)?;
    if v.is_empty() {
        return Err(CellError::Div0);
    }
    num_val(v.iter().sum::<f64>() / v.len() as f64)
}

pub(super) fn maxifs(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let v = ifs_numbers(a, c)?;
    num_val(v.iter().copied().reduce(f64::max).unwrap_or(0.0))
}

pub(super) fn minifs(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let v = ifs_numbers(a, c)?;
    num_val(v.iter().copied().reduce(f64::min).unwrap_or(0.0))
}

pub(super) fn countif(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let range = as_array(&crate::util::arg(a, 0)?.value);
    let c = Criterion::parse_arg(&crate::util::arg(a, 1)?.value.scalar())?;
    num_val(range.iter().filter(|v| c.matches(v)).count() as f64)
}

/// SUMIF / AVERAGEIF: matched numbers from the sum range, read at the criteria range's positions.
/// Excel sizes a sum range reference like the criteria range, anchored at its own top-left cell;
/// the evaluator does that resizing (it has the references), so cells line up one to one here.
fn if_numbers(a: &[Arg], ctx: &mut dyn Ctx) -> R<Vec<f64>> {
    let first_arg = crate::util::arg(a, 0)?;
    let crit_arg = crate::util::arg(a, 1)?;
    let lazy_sum = if has(a, 2) { ctx.lazy_range_shape(2) } else { None };
    if let Some((sum_rows, sum_cols)) = lazy_sum {
        let mut overrides: Vec<Option<Value>> = vec![None; a.len()];
        let mut epoch = ctx.spill_epoch();
        let mut resolved_blank_epoch: Option<u64> = None;
        loop {
            let range = as_array(overrides.first().and_then(|o| o.as_ref()).unwrap_or(&first_arg.value));
            let crit_scalar = overrides.get(1).and_then(|o| o.as_ref()).unwrap_or(&crit_arg.value).scalar();
            let c = Criterion::parse_arg(&crit_scalar)?;
            let mut out = Vec::new();
            let mut suspended = false;
            let mut first_err = None;
            let mut blank_box = BlankBox::default();
            for r in 0..range.rows {
                for col in 0..range.cols {
                    let Some(v) = range.get(r, col) else { continue };
                    if !c.matches(v) {
                        if v.is_empty() {
                            blank_box.include(r, col);
                        }
                        continue;
                    }
                    if r < sum_rows && col < sum_cols {
                        let val = ctx.lazy_cell(2, r, col);
                        if ctx.exhausted() {
                            return Err(CellError::Calc);
                        }
                        if ctx.is_suspended() {
                            suspended = true;
                            continue;
                        }
                        if first_err.is_none() && !suspended {
                            match val {
                                Some(Value::Number(n)) => out.push(n),
                                Some(Value::Error(e)) => first_err = Some(e),
                                _ => {}
                            }
                        }
                    }
                }
            }
            if suspended || ctx.exhausted() {
                return Err(CellError::Calc);
            }
            let check_crit = crit_scalar.is_empty() || ctx.has_refresh_expr(1);
            if (blank_box.bounds.is_some() || check_crit) && ctx.spill_epoch() == epoch && resolved_blank_epoch != Some(epoch) {
                resolved_blank_epoch = Some(epoch);
                if let Some((r0, c0, r1, c1)) = blank_box.bounds
                    && (!ctx.resolve_blank_spills(0, r0, c0, r1, c1) || ctx.exhausted() || ctx.is_suspended())
                {
                    return Err(CellError::Calc);
                }
                if check_crit && (!ctx.resolve_blank_spills(1, 0, 0, usize::MAX, usize::MAX) || ctx.exhausted() || ctx.is_suspended()) {
                    return Err(CellError::Calc);
                }
            }
            let now_epoch = ctx.spill_epoch();
            if now_epoch == epoch {
                if let Some(e) = first_err {
                    return Err(e);
                }
                return Ok(out);
            }
            let retry_cost = (range.rows as u64).saturating_mul(range.cols as u64).max(1);
            loop {
                if !ctx.spend_work(retry_cost) {
                    return Err(CellError::Calc);
                }
                let start_epoch = ctx.spill_epoch();
                epoch = start_epoch;
                if let Some(refreshed) = ctx.refresh_range(0) {
                    if ctx.exhausted() || ctx.is_suspended() {
                        return Err(CellError::Calc);
                    }
                    if let Some(slot) = overrides.get_mut(0) {
                        *slot = Some(refreshed);
                    }
                }
                let _ = refresh_scalar_criterion(ctx, 1, &mut overrides)?;
                if ctx.spill_epoch() == start_epoch {
                    break;
                }
            }
        }
    }
    let c = Criterion::parse_arg(&crit_arg.value.scalar())?;
    let range = as_array(&first_arg.value);
    let sum_range = if has(a, 2) { Some(as_array(&crate::util::arg(a, 2)?.value)) } else { None };
    let mut out = Vec::new();
    for r in 0..range.rows {
        for col in 0..range.cols {
            let Some(v) = range.get(r, col) else { continue };
            if !c.matches(v) {
                continue;
            }
            let target = match &sum_range {
                Some(s) => s.get(r, col),
                None => Some(v),
            };
            match target {
                Some(Value::Number(n)) => out.push(*n),
                Some(Value::Error(e)) => return Err(*e),
                _ => {}
            }
        }
    }
    Ok(out)
}

pub(super) fn sumif(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    num_val(if_numbers(a, c)?.iter().sum())
}

pub(super) fn averageif(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let v = if_numbers(a, c)?;
    if v.is_empty() {
        return Err(CellError::Div0);
    }
    num_val(v.iter().sum::<f64>() / v.len() as f64)
}
