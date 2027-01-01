use super::{Arg, Array, CellError, Criterion, Ctx, R, Value, as_array, has, num_val};

// ---------------------------------------------------------------------------------------------
// Criteria aggregates

/// Values at the matched positions of `target` for every (range, criteria) pair.
fn criteria_mask(a: &[Arg], first_pair: usize, rows: usize, cols: usize, ctx: &mut dyn Ctx, mut first_override: Option<Value>) -> R<Vec<bool>> {
    let rest = a.get(first_pair..).unwrap_or(&[]);
    if rest.is_empty() || !rest.len().is_multiple_of(2) {
        return Err(CellError::Value);
    }
    // A text criterion over 255 characters is `#VALUE!` only when there is a single criteria
    // pair. With two or more pairs Excel matches its first 255 characters instead.
    let single_pair = rest.len() == 2;
    let has_lazy = rest.chunks(2).enumerate().any(|(pair_idx, _)| ctx.lazy_range_shape(first_pair + pair_idx * 2).is_some());
    let mut epoch = ctx.spill_epoch();
    loop {
        let mut mask = vec![true; rows.saturating_mul(cols)];
        for (pair_idx, pair) in rest.chunks(2).enumerate() {
            let (Some(range), Some(crit)) = (pair.first(), pair.get(1)) else { return Err(CellError::Value) };
            let range_arg = first_pair + pair_idx * 2;
            if let Some((r_rows, r_cols)) = ctx.lazy_range_shape(range_arg) {
                if r_rows != rows || r_cols != cols {
                    return Err(CellError::Value);
                }
                let scalar = crit.value.scalar();
                let c = if single_pair { Criterion::parse_arg(&scalar)? } else { Criterion::parse_arg_truncated(&scalar) };
                let mut suspended = false;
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
                                *m = false;
                            }
                        }
                    }
                }
                if suspended {
                    return Err(CellError::Calc);
                }
                continue;
            }
            let val_ref = if pair_idx == 0 { first_override.as_ref().unwrap_or(&range.value) } else { &range.value };
            let r = as_array(val_ref);
            if r.rows != rows || r.cols != cols {
                return Err(CellError::Value);
            }
            let scalar = crit.value.scalar();
            let c = if single_pair { Criterion::parse_arg(&scalar)? } else { Criterion::parse_arg_truncated(&scalar) };
            for (m, v) in mask.iter_mut().zip(r.iter()) {
                if *m && !c.matches(v) {
                    *m = false;
                }
            }
        }
        if !has_lazy {
            return Ok(mask);
        }
        let now_epoch = ctx.spill_epoch();
        if now_epoch == epoch {
            return Ok(mask);
        }
        if !ctx.spend_work((rows as u64).saturating_mul(cols as u64).max(1)) {
            return Err(CellError::Calc);
        }
        if let Some(refreshed) = ctx.refresh_range(first_pair) {
            if ctx.exhausted() || ctx.is_suspended() {
                return Err(CellError::Calc);
            }
            first_override = Some(refreshed);
        }
        epoch = ctx.spill_epoch();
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
    let mask = criteria_mask(a, 0, first.rows, first.cols, c, None)?;
    num_val(mask.iter().filter(|m| **m).count() as f64)
}

/// The values of the `*IFS` target range with the mask from its pairs.
fn ifs_numbers(a: &[Arg], c: &mut dyn Ctx) -> R<Vec<f64>> {
    if let Some((rows, cols)) = c.lazy_range_shape(0) {
        let mut mask = criteria_mask(a, 1, rows, cols, c, None)?;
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
            if !c.spend_work((rows as u64).saturating_mul(cols as u64).max(1)) {
                return Err(CellError::Calc);
            }
            let refreshed_first = match c.refresh_range(1) {
                Some(val) => {
                    if c.exhausted() || c.is_suspended() {
                        return Err(CellError::Calc);
                    }
                    Some(val)
                }
                None => None,
            };
            if has_lazy_criteria || refreshed_first.is_some() {
                mask = criteria_mask(a, 1, rows, cols, c, refreshed_first)?;
            }
            epoch = c.spill_epoch();
        }
    }
    let target = as_array(&crate::util::arg(a, 0)?.value);
    let mask = criteria_mask(a, 1, target.rows, target.cols, c, None)?;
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
    let c = Criterion::parse_arg(&crate::util::arg(a, 1)?.value.scalar())?;
    let lazy_sum = if has(a, 2) { ctx.lazy_range_shape(2) } else { None };
    if let Some((sum_rows, sum_cols)) = lazy_sum {
        let mut refreshed_first: Option<Value> = None;
        let mut epoch = ctx.spill_epoch();
        loop {
            let range = as_array(refreshed_first.as_ref().unwrap_or(&first_arg.value));
            let mut out = Vec::new();
            let mut suspended = false;
            let mut first_err = None;
            for r in 0..range.rows {
                for col in 0..range.cols {
                    let Some(v) = range.get(r, col) else { continue };
                    if !c.matches(v) {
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
            let now_epoch = ctx.spill_epoch();
            if now_epoch == epoch {
                if let Some(e) = first_err {
                    return Err(e);
                }
                return Ok(out);
            }
            if !ctx.spend_work((range.rows as u64).saturating_mul(range.cols as u64).max(1)) {
                return Err(CellError::Calc);
            }
            if let Some(refreshed) = ctx.refresh_range(0) {
                if ctx.exhausted() || ctx.is_suspended() {
                    return Err(CellError::Calc);
                }
                refreshed_first = Some(refreshed);
            }
            epoch = ctx.spill_epoch();
        }
    }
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
