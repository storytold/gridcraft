use super::{Arg, CellError, Ctx, R, Value, array_numbers, as_array, flatten, num, num_val, numbers, opt_num, type_arg};

// ---------------------------------------------------------------------------------------------
// Time value of money
// ---------------------------------------------------------------------------------------------

/// The payment per period. `(1 + rate)^nper` comes from `nper * ln_1p(rate)` and `p - 1` from
/// `exp_m1`: rounding `1 + rate` first throws away the low bits of a small rate, which left PMT up to
/// about 1000 ULPs from Excel (observed over 400 synthetic probes; this form is within 4). A loan
/// schedule's last `IF(p - SUM(principal) > 0, ...)` turns on those bits. Excel gives #NUM! for a
/// rate of -1 or less, and -pv*rate (no divide) once `(1 + rate)^nper` overflows.
fn pmt_calc(rate: f64, nper: f64, pv: f64, fv: f64, typ: f64) -> f64 {
    if rate == 0.0 {
        return -(pv + fv) / nper;
    }
    if rate <= -1.0 {
        return f64::NAN;
    }
    let l = nper * rate.ln_1p();
    let m = l.exp_m1();
    let k = 1.0 + rate * typ;
    if m > 0.0 {
        // (fv + pv*p) / (p - 1) = pv + (pv + fv) / (p - 1), without the cancellation in p - 1.
        // rate / m (about 1 / nper for a tiny rate) is taken first so (pv + fv) / m can't overflow.
        -(pv * rate + (pv + fv) * (rate / m)) / k
    } else if m > -0.5 {
        // p near 1 from below: fv + pv*p = (pv + fv) + pv*m keeps the small terms that rounding p would drop.
        -(rate * (pv + fv + pv * m)) / (k * m)
    } else {
        // p well below 1: m nears -1 and pv*m would swallow pv + fv, so use p itself.
        -(rate * (fv + pv * l.exp())) / (k * m)
    }
}

fn fv_calc(rate: f64, nper: f64, pmt: f64, pv: f64, typ: f64) -> f64 {
    if rate == 0.0 {
        return -(pv + pmt * nper);
    }
    let p = (1.0 + rate).powf(nper);
    -(pv * p + pmt * (1.0 + rate * typ) * (p - 1.0) / rate)
}

fn pv_calc(rate: f64, nper: f64, pmt: f64, fv: f64, typ: f64) -> f64 {
    if rate == 0.0 {
        return -(fv + pmt * nper);
    }
    let p = (1.0 + rate).powf(nper);
    -(fv + pmt * (1.0 + rate * typ) * (p - 1.0) / rate) / p
}

pub(super) fn pmt(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (rate, nper, pv) = (num(a, 0)?, num(a, 1)?, num(a, 2)?);
    let (fv, typ) = (opt_num(a, 3, 0.0)?, type_arg(a, 4)?);
    if nper == 0.0 {
        return Err(CellError::Num);
    }
    num_val(pmt_calc(rate, nper, pv, fv, typ))
}

pub(super) fn fv(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (rate, nper, pmt) = (num(a, 0)?, num(a, 1)?, num(a, 2)?);
    num_val(fv_calc(rate, nper, pmt, opt_num(a, 3, 0.0)?, type_arg(a, 4)?))
}

pub(super) fn pv(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (rate, nper, pmt) = (num(a, 0)?, num(a, 1)?, num(a, 2)?);
    num_val(pv_calc(rate, nper, pmt, opt_num(a, 3, 0.0)?, type_arg(a, 4)?))
}

pub(super) fn nper(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (rate, pmt, pv) = (num(a, 0)?, num(a, 1)?, num(a, 2)?);
    let (fv, typ) = (opt_num(a, 3, 0.0)?, type_arg(a, 4)?);
    if rate == 0.0 {
        if pmt == 0.0 {
            return Err(CellError::Num);
        }
        return num_val(-(pv + fv) / pmt);
    }
    let numer = pmt * (1.0 + rate * typ) - fv * rate;
    let denom = pv * rate + pmt * (1.0 + rate * typ);
    if denom == 0.0 {
        return Err(CellError::Num);
    }
    let q = numer / denom;
    if q <= 0.0 || rate <= -1.0 {
        return Err(CellError::Num);
    }
    num_val(q.ln() / (1.0 + rate).ln())
}

/// The interest in period `per`: `rate` times the balance after `per - 1` periods. That balance is
/// the present value of what is still owed, `m = nper - (per - 1)` payments and `fv`, discounted by
/// `d = (1 + rate)^-m` from `exp(-m * ln_1p(rate))`, as `pmt_calc` does. Growing `pv` forward and
/// subtracting the payments made cancels digits at small rates and near the end of a long loan (#4923);
/// a zero `fv` leaves no subtraction at all here. `rate * (1 - d) / rate` is folded, so the balance is
/// never divided by a tiny rate. The forward form is kept, as before, where this one is no better:
/// period 1 (no payment made yet, so `-pv * rate` exactly); `d` above e (a negative rate over many
/// periods), where the terms grow huge and the payment can underflow; and payment and `fv` terms of
/// opposite sign (an `fv` that outweighs the loan), which would cancel each other.
fn ipmt_calc(rate: f64, per: f64, nper: f64, pv: f64, fv: f64, typ: f64) -> f64 {
    let p = pmt_calc(rate, nper, pv, fv, typ);
    if typ == 1.0 && per == 1.0 {
        return 0.0;
    }
    let neg_l = -(nper - (per - 1.0)) * rate.ln_1p();
    if per != 1.0 && neg_l <= 1.0 {
        // A payment at the start of a period is a period earlier, so typ 1 divides by 1 + rate at the end;
        // its (1 + rate) annuity factor and that division cancel on the payment term. The discount is
        // applied before `fv`, so a huge `fv` whose discounted term fits does not overflow.
        let paid = -p * neg_l.exp_m1();
        let owed = fv * (rate * neg_l.exp());
        let owed = if typ == 1.0 { owed / (1.0 + rate) } else { owed };
        let i = paid + owed;
        if (owed == 0.0 || paid.is_sign_negative() == owed.is_sign_negative()) && i.is_finite() {
            return i;
        }
    }
    let i = fv_calc(rate, per - 1.0, p, pv, typ) * rate;
    if typ == 1.0 { i / (1.0 + rate) } else { i }
}

/// IPMT/PPMT's period range. Period `per` charges interest on the balance after `per - 1` periods,
/// and Excel takes any `per` from 1 up to (not including) `nper + 1`: period 12.9 of a 12-period
/// loan, 13 of a 12.9-period one, or 1 of a 0.5-period one calculate, while period 13 of 12 and
/// any period below 1 are #NUM! (observed, #4077).
fn payment_period_ok(per: f64, np: f64) -> bool {
    np != 0.0 && per >= 1.0 && per - 1.0 < np
}

pub(super) fn ipmt(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (rate, per, np, pv) = (num(a, 0)?, num(a, 1)?, num(a, 2)?, num(a, 3)?);
    let (fv, typ) = (opt_num(a, 4, 0.0)?, type_arg(a, 5)?);
    if !payment_period_ok(per, np) {
        return Err(CellError::Num);
    }
    num_val(ipmt_calc(rate, per, np, pv, fv, typ))
}

pub(super) fn ppmt(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (rate, per, np, pv) = (num(a, 0)?, num(a, 1)?, num(a, 2)?, num(a, 3)?);
    let (fv, typ) = (opt_num(a, 4, 0.0)?, type_arg(a, 5)?);
    if !payment_period_ok(per, np) {
        return Err(CellError::Num);
    }
    num_val(pmt_calc(rate, np, pv, fv, typ) - ipmt_calc(rate, per, np, pv, fv, typ))
}

/// The validated (rate, periods, pv, start, end, type) of CUMIPMT/CUMPRINC: every check that
/// refuses a call before its period loop, shared with the lifted-call work preflight.
pub(crate) fn cumulative_args(a: &[Arg]) -> R<(f64, f64, f64, f64, f64, f64)> {
    let (rate, np, pv) = (num(a, 0)?, num(a, 1)?, num(a, 2)?);
    let (start, end, typ) = (num(a, 3)?.trunc(), num(a, 4)?.trunc(), num(a, 5)?);
    let np_i = np.trunc();
    if rate <= 0.0 || np_i <= 0.0 || pv <= 0.0 || start < 1.0 || end < start || end > np_i || (typ != 0.0 && typ != 1.0) {
        return Err(CellError::Num);
    }
    if end - start > 1e7 || np_i > 1e15 {
        return Err(CellError::Num);
    }
    Ok((rate, np_i, pv, start, end, typ))
}

fn cumulative(a: &[Arg], principal: bool) -> R<Value> {
    let (rate, np_i, pv, start, end, typ) = cumulative_args(a)?;
    let p = pmt_calc(rate, np_i, pv, 0.0, typ);
    let mut sum = 0.0;
    let mut per = start;
    while per <= end {
        let i = ipmt_calc(rate, per, np_i, pv, 0.0, typ);
        sum += if principal { p - i } else { i };
        per += 1.0;
    }
    num_val(sum)
}

pub(super) fn cumipmt(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    cumulative(a, false)
}

pub(super) fn cumprinc(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    cumulative(a, true)
}

/// RATE's equation at rate `r`: the loan and the payments grown to the end of the term, plus
/// `fv`. RATE returns the rate where it is zero. The second value is the size of its terms, to
/// judge how close to zero the first can get in floating point.
fn rate_equation(r: f64, np: f64, pmt: f64, pv: f64, fv: f64, typ: f64) -> (f64, f64) {
    if r == 0.0 {
        return (pv + pmt * np + fv, pv.abs() + (pmt * np).abs() + fv.abs());
    }
    let p = (1.0 + r).powf(np);
    let (a, b) = (pv * p, pmt * (1.0 / r + typ) * (p - 1.0));
    (a + b + fv, a.abs() + b.abs() + fv.abs())
}

/// Excel works with subnormal numbers flushed to zero: a secant step that underflows doesn't
/// move. Observed with RATE(3,0,-1E-305,0), which is 0.101 (the second starting point).
fn flush_subnormal(x: f64) -> f64 {
    if x.abs() < f64::MIN_POSITIVE { 0.0 } else { x }
}

/// Excel's RATE solver, reconstructed by observing Excel with synthetic inputs (not from its
/// code; its documentation says only "iteration", 20 steps and 0.0000001):
///
/// - A secant iteration starting at the guess and at the guess moved 0.001 toward a larger
///   value of the equation, for at most 200 steps.
/// - It stops at the first iterate that moved less than 1e-7 and where the equation is within
///   1e-7 of zero (or as close as its terms allow, for very large amounts). Excel returns that
///   iterate, not the exact root, so a slowly converging case such as no payments and a zero
///   future value (exact answer -100%) gives a rate just above -1.
/// - The result must be above -1 by more than the tolerance; otherwise it is #NUM!.
/// - After 200 steps without that, Excel still returns the last iterate if it is within a
///   looser 1e-4 (step, equation value and distance above -1); otherwise #NUM!. So a root the
///   iteration can't reach (a very large rate) is #NUM! even though it exists.
fn rate_solve(f: impl Fn(f64) -> (f64, f64), guess: f64) -> R<f64> {
    const STEPS: usize = 200;
    const TOL: f64 = 1e-7;
    const LOOSE: f64 = 1e-4;
    let eval = |x: f64| {
        let (y, size) = f(x);
        if y.is_finite() { Ok((y, size)) } else { Err(CellError::Num) }
    };
    let near_zero = |y: f64, size: f64| y.abs() < TOL || y.abs() <= 1e-12 * size;
    let (mut x0, (mut f0, _)) = (guess, eval(guess)?);
    let mut x1 = if f0 < 0.0 { guess + 0.001 } else { guess - 0.001 };
    let (mut f1, mut size1) = eval(x1)?;
    for _ in 0..STEPS {
        let den = flush_subnormal(f1 - f0);
        if den == 0.0 {
            // The secant is flat: done if the iteration had already settled.
            if (x1 - x0).abs() < TOL && near_zero(f1, size1) && x1 - TOL > -1.0 {
                return Ok(x1);
            }
            return Err(CellError::Num);
        }
        let x2 = x1 - flush_subnormal(f1 * (x1 - x0)) / den;
        if !x2.is_finite() {
            return Err(CellError::Num);
        }
        let (f2, size2) = eval(x2)?;
        if (x2 - x1).abs() < TOL && near_zero(f2, size2) {
            return if x2 - TOL > -1.0 { Ok(x2) } else { Err(CellError::Num) };
        }
        (x0, f0, x1, f1, size1) = (x1, f1, x2, f2, size2);
    }
    if (x1 - x0).abs() < LOOSE && f1.abs() < LOOSE && x1 - LOOSE > -1.0 {
        return Ok(x1);
    }
    Err(CellError::Num)
}

pub(super) fn rate(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (np, pmt, pv) = (num(a, 0)?, num(a, 1)?, num(a, 2)?);
    let (fv, typ, guess) = (opt_num(a, 3, 0.0)?, type_arg(a, 4)?, opt_num(a, 5, 0.1)?);
    if np <= 0.0 {
        return Err(CellError::Num);
    }
    // Excel: a guess at or below -100% is #VALUE!, not #NUM!.
    if guess <= -1.0 {
        return Err(CellError::Value);
    }
    num_val(rate_solve(|r| rate_equation(r, np, pmt, pv, fv, typ), guess)?)
}

pub(super) fn npv(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let rate = num(a, 0)?;
    if rate == -1.0 {
        return Err(CellError::Div0);
    }
    let vals = numbers(a.get(1..).unwrap_or(&[]))?;
    let mut sum = 0.0;
    let mut d = 1.0;
    for v in vals {
        d *= 1.0 + rate;
        sum += v / d;
    }
    num_val(sum)
}

/// Values and dates for XNPV/XIRR: both must be numeric and of equal length. XNPV rejects a
/// date before the first; XIRR (`lenient`) takes it, as Excel does.
///
/// Blank cells follow what Excel returns (observed on synthetic workbooks). With `lenient` (XIRR)
/// a blank value counts as 0 and a blank date is ignored when its value is blank or 0; a nonzero
/// value without a date is `#NUM!`, except in the first row, where the date is read as day 0.
/// XNPV is strict: a blank (or text) value or a blank date is `#NUM!`, except in the first row,
/// where it is `#VALUE!`.
fn dated_flows(values: &Value, dates: &Value, lenient: bool) -> R<(Vec<f64>, Vec<f64>)> {
    let va = as_array(values);
    let da = as_array(dates);
    if va.data.len() != da.data.len() {
        return Err(CellError::Num);
    }
    let mut v = Vec::with_capacity(va.data.len());
    let mut d = Vec::with_capacity(da.data.len());
    for (i, (x, y)) in va.data.iter().zip(da.data.iter()).enumerate() {
        // Excel (XNPV): a blank or text value or a blank date is #NUM!, except in the first row,
        // where it is #VALUE!.
        let strict_err = if i == 0 { CellError::Value } else { CellError::Num };
        let value = match x {
            Value::Number(n) => *n,
            Value::Empty if lenient => 0.0,
            Value::Empty => return Err(strict_err),
            Value::Error(e) => return Err(*e),
            _ if lenient => return Err(CellError::Value),
            _ => return Err(strict_err),
        };
        match y {
            Value::Number(n) => d.push(n.trunc()),
            Value::Error(e) => return Err(*e),
            Value::Text(_) => d.push(y.to_number()?.trunc()),
            Value::Empty if !lenient => return Err(strict_err),
            // XIRR skips a blank date next to a 0 flow and reads one in the first row as day 0.
            Value::Empty if value == 0.0 => continue,
            Value::Empty if i == 0 => d.push(0.0),
            Value::Empty => return Err(CellError::Num),
            _ => return Err(CellError::Value),
        }
        v.push(value);
    }
    let d0 = *d.first().ok_or(CellError::Num)?;
    if d.iter().any(|&x| (x < d0 && !lenient) || x < 0.0) {
        return Err(CellError::Num);
    }
    Ok((v, d))
}

fn xnpv_calc(rate: f64, v: &[f64], d: &[f64]) -> f64 {
    let d0 = d.first().copied().unwrap_or(0.0);
    v.iter().zip(d).map(|(x, t)| x / (1.0 + rate).powf((t - d0) / 365.0)).sum()
}

pub(super) fn xnpv(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let rate = num(a, 0)?;
    if rate <= -1.0 {
        return Err(CellError::Num);
    }
    let (v, d) = dated_flows(&a.get(1).ok_or(CellError::Value)?.value, &a.get(2).ok_or(CellError::Value)?.value, false)?;
    num_val(xnpv_calc(rate, &v, &d))
}

/// Excel's XIRR solver, reconstructed by observing Excel with synthetic inputs (not from its
/// code; its documentation says only "iteration", 100 tries and 0.000001 percent). It looks
/// only at the sign of XNPV until the end, so its answer is the root to about 1e-8, not to the
/// last digit:
///
/// - Bracket the root from the guess (0 counts as 1e-5): double the rate while XNPV keeps the
///   sign it has at the guess and that sign differs from the first nonzero value (the root is higher).
///   Otherwise the root is lower: bisect towards 0 if XNPV changes sign there; halve the rate
///   towards 0 if XNPV is larger in size at 0 than at the guess; otherwise try minus the guess
///   and then step halfway to -100% each time. A negative guess only moves towards 0 (root
///   higher) or towards -100% (root lower).
/// - Bisect the bracket, taking the midpoint from the upper end, until half the bracket is
///   under 1e-8 * (|rate| + 0.5) and |XNPV| is under 2e-8 * |first nonzero value|; return that
///   midpoint. A zero XNPV counts as the upper side.
/// - Halving towards 0 that gets within that tolerance of 0 without a sign change goes on with
///   the negative side; at most 100 XNPV evaluations in all; a rate of -100% or an XNPV that
///   can't be computed (a negative base for fractional years) is #NUM!.
struct XirrSolver<'a> {
    values: &'a [f64],
    /// First nonzero value: sets the search direction and the residual scale.
    first: f64,
    years: Vec<f64>,
    evals: usize,
    /// XNPV must be within this of 0 at the answer.
    residual: f64,
}

impl XirrSolver<'_> {
    const MAX_EVALS: usize = 100;

    fn tol(rate: f64) -> f64 {
        1e-8 * (rate.abs() + 0.5)
    }

    fn same_sign(a: f64, b: f64) -> bool {
        a * b > 0.0
    }

    fn f(&mut self, rate: f64) -> R<f64> {
        self.evals += 1;
        if self.evals > Self::MAX_EVALS {
            return Err(CellError::Num);
        }
        let base = 1.0 + rate;
        if base == 0.0 {
            return Err(CellError::Num);
        }
        let mut sum = 0.0;
        for (x, t) in self.values.iter().zip(&self.years) {
            sum += x / base.powf(*t);
        }
        if sum.is_finite() { Ok(sum) } else { Err(CellError::Num) }
    }

    fn solve(&mut self, guess: f64) -> R<f64> {
        let g = if guess == 0.0 { 1e-5 } else { guess };
        let fg = self.f(g)?;
        let higher = fg * self.first < 0.0;
        if g > 0.0 {
            if higher {
                return self.double(g, fg);
            }
            let f0 = self.f(0.0)?;
            if !Self::same_sign(f0, fg) {
                return self.bisect(g, fg, 0.0, f0);
            }
            if f0.abs() > fg.abs() {
                return self.halve(g, fg, g, fg);
            }
            return self.negative_side(g, fg);
        }
        if higher { self.halve(g, fg, g, fg) } else { self.towards_minus_one(g, fg) }
    }

    fn double(&mut self, mut x: f64, mut fx: f64) -> R<f64> {
        loop {
            let next = 2.0 * x;
            let fnext = self.f(next)?;
            if !Self::same_sign(fnext, fx) {
                return self.bisect(x, fx, next, fnext);
            }
            (x, fx) = (next, fnext);
        }
    }

    fn halve(&mut self, mut x: f64, mut fx: f64, g: f64, fg: f64) -> R<f64> {
        loop {
            let step = -x / 2.0;
            let next = x + step;
            let fnext = self.f(next)?;
            if !Self::same_sign(fnext, fx) {
                return self.bisect(x, fx, next, fnext);
            }
            if step.abs() < Self::tol(next) {
                if next < 0.0 {
                    return Err(CellError::Num);
                }
                return self.negative_side(g, fg);
            }
            (x, fx) = (next, fnext);
        }
    }

    fn negative_side(&mut self, g: f64, fg: f64) -> R<f64> {
        let fm = self.f(-g)?;
        if !Self::same_sign(fm, fg) {
            return self.bisect(g, fg, -g, fm);
        }
        self.towards_minus_one(-g, fm)
    }

    fn towards_minus_one(&mut self, mut x: f64, mut fx: f64) -> R<f64> {
        loop {
            let next = x + (-1.0 - x) / 2.0;
            let fnext = self.f(next)?;
            if !Self::same_sign(fnext, fx) {
                return self.bisect(x, fx, next, fnext);
            }
            (x, fx) = (next, fnext);
        }
    }

    fn bisect(&mut self, a: f64, fa: f64, b: f64, fb: f64) -> R<f64> {
        let (mut lo, mut flo, mut hi) = if a < b { (a, fa, b) } else { (b, fb, a) };
        loop {
            let mid = hi - (hi - lo) / 2.0;
            let fm = self.f(mid)?;
            if (hi - lo) / 2.0 < Self::tol(mid) && fm.abs() < self.residual {
                return Ok(mid);
            }
            if Self::same_sign(fm, flo) {
                (lo, flo) = (mid, fm);
            } else {
                hi = mid;
            }
        }
    }
}

pub(super) fn xirr(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (v, d) = dated_flows(&a.first().ok_or(CellError::Value)?.value, &a.get(1).ok_or(CellError::Value)?.value, true)?;
    // A Boolean guess is #VALUE!: Excel does not read TRUE/FALSE as 1/0 here, while `opt_num`
    // would. Every other coercion (a numeric guess, numeric text, an empty literal) stays.
    let guess = match a.get(2).map(|g| g.value.scalar()) {
        None => 0.1,
        Some(Value::Bool(_)) => return Err(CellError::Value),
        Some(_) => opt_num(a, 2, 0.1)?,
    };
    if guess <= -1.0 || !v.iter().any(|x| *x > 0.0) || !v.iter().any(|x| *x < 0.0) {
        return Err(CellError::Num);
    }
    if v.first() == Some(&0.0) {
        // Excel with a 0 (or blank) first flow: the residual scale is 0, so the search just
        // halves the guess towards 0 until the step is under the tolerance; a negative guess is #NUM!.
        if guess < 0.0 {
            return Err(CellError::Num);
        }
        let mut x = if guess == 0.0 { 1e-5 } else { guess };
        // Bounded: a huge guess halves to the tolerance within about 1100 steps.
        for _ in 0..1100 {
            if x / 2.0 < XirrSolver::tol(x / 2.0) {
                break;
            }
            x /= 2.0;
        }
        return num_val(x / 2.0);
    }
    let d0 = d.first().copied().unwrap_or(0.0);
    let first = v.iter().copied().find(|x| *x != 0.0).unwrap_or(0.0);
    let mut solver = XirrSolver { values: &v, first, years: d.iter().map(|t| (t - d0) / 365.0).collect(), evals: 0, residual: 2e-8 * first.abs() };
    num_val(solver.solve(guess)?)
}

/// Excel's IRR solver, approximated from observation (Excel's documentation says 20 tries and
/// 0.00001 percent): Newton's method on the discount factor 1/(1+rate), where the cash flows
/// are a polynomial, from 1/(1+guess) until a step moves less than 1e-8, for at most 100 steps.
/// Excel's answers agree with it to about 1e-12 on ordinary flows (the last digits differ) and
/// on which flows have no answer, apart from a few far from any guess.
fn irr_solve(v: &[f64], guess: f64) -> R<f64> {
    let mut x = 1.0 / (1.0 + guess);
    for _ in 0..100 {
        let (mut s, mut ds, mut scale) = (0.0, 0.0, 0.0);
        for c in v.iter().rev() {
            ds = ds * x + s;
            s = s * x + c;
            scale = scale * x.abs() + c.abs();
        }
        if ds == 0.0 {
            // An exact root with a zero slope (a repeated root such as {1,-2,1} at guess 0) is
            // still the answer: Excel returns 0 there.
            return if s == 0.0 && x > 0.0 { Ok(1.0 / x - 1.0) } else { Err(CellError::Num) };
        }
        let next = x - s / ds;
        if !next.is_finite() {
            return Err(CellError::Num);
        }
        if (next - x).abs() < 1e-8 && scale.is_finite() && s.abs() <= 1e-12 * scale {
            return if next > 0.0 { Ok(1.0 / next - 1.0) } else { Err(CellError::Num) };
        }
        x = next;
    }
    Err(CellError::Num)
}

pub(super) fn irr(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let v = array_numbers(&a.first().ok_or(CellError::Value)?.value)?;
    let guess = opt_num(a, 1, 0.1)?;
    // Excel: a guess at or below -100% is #VALUE! for IRR (#NUM! for XIRR).
    if guess <= -1.0 {
        return Err(CellError::Value);
    }
    if !v.iter().any(|x| *x > 0.0) || !v.iter().any(|x| *x < 0.0) {
        return Err(CellError::Num);
    }
    num_val(irr_solve(&v, guess)?)
}

pub(super) fn mirr(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let v = array_numbers(&a.first().ok_or(CellError::Value)?.value)?;
    let (fr, rr) = (num(a, 1)?, num(a, 2)?);
    let n = v.len() as f64;
    if v.len() < 2 {
        return Err(CellError::Div0);
    }
    let (mut pos, mut neg) = (0.0, 0.0);
    for (i, x) in v.iter().enumerate() {
        if *x > 0.0 {
            pos += x / (1.0 + rr).powi(i as i32);
        } else if *x < 0.0 {
            neg += x / (1.0 + fr).powi(i as i32);
        }
    }
    // No positive flow is not an error in Excel: the formula below gives -1.
    if neg == 0.0 {
        return Err(CellError::Div0);
    }
    let r = (-pos * (1.0 + rr).powf(n - 1.0) / neg).powf(1.0 / (n - 1.0)) - 1.0;
    num_val(r)
}

pub(super) fn fvschedule(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let mut p = num(a, 0)?;
    for v in flatten(a.get(1..2).unwrap_or(&[])) {
        let r = match v {
            Value::Number(n) => n,
            Value::Empty => 0.0,
            Value::Error(e) => return Err(e),
            _ => return Err(CellError::Value),
        };
        p *= 1.0 + r;
    }
    num_val(p)
}

pub(super) fn effect(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (nom, n) = (num(a, 0)?, num(a, 1)?.trunc());
    if nom <= 0.0 || n < 1.0 {
        return Err(CellError::Num);
    }
    num_val((1.0 + nom / n).powf(n) - 1.0)
}

pub(super) fn nominal(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (eff, n) = (num(a, 0)?, num(a, 1)?.trunc());
    if eff <= 0.0 || n < 1.0 {
        return Err(CellError::Num);
    }
    num_val(n * ((1.0 + eff).powf(1.0 / n) - 1.0))
}

pub(super) fn ispmt(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (rate, per, np, pv) = (num(a, 0)?, num(a, 1)?, num(a, 2)?, num(a, 3)?);
    if np == 0.0 {
        return Err(CellError::Div0);
    }
    num_val(pv * rate * (per / np - 1.0))
}

pub(super) fn pduration(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (rate, pv, fv) = (num(a, 0)?, num(a, 1)?, num(a, 2)?);
    if rate <= 0.0 || pv <= 0.0 || fv <= 0.0 {
        return Err(CellError::Num);
    }
    num_val((fv.ln() - pv.ln()) / (1.0 + rate).ln())
}

pub(super) fn rri(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (np, pv, fv) = (num(a, 0)?, num(a, 1)?, num(a, 2)?);
    if np <= 0.0 || pv == 0.0 {
        return Err(CellError::Num);
    }
    num_val((fv / pv).powf(1.0 / np) - 1.0)
}

fn dollar_digits(fraction: f64) -> R<f64> {
    if fraction < 0.0 {
        return Err(CellError::Num);
    }
    if fraction < 1.0 {
        return Err(CellError::Div0);
    }
    Ok(10f64.powf(fraction.log10().ceil()))
}

pub(super) fn dollarde(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (x, f) = (num(a, 0)?, num(a, 1)?.trunc());
    let p = dollar_digits(f)?;
    let int = x.trunc();
    num_val(int + (x - int) * p / f)
}

pub(super) fn dollarfr(a: &[Arg], _c: &mut dyn Ctx) -> R<Value> {
    let (x, f) = (num(a, 0)?, num(a, 1)?.trunc());
    let p = dollar_digits(f)?;
    let int = x.trunc();
    num_val(int + (x - int) * f / p)
}
