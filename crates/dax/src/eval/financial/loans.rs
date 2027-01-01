//! Financial functions: loans, depreciation, cash flows and rates.
//!
//! Excel-compatible time-value-of-money, depreciation and irregular cash-flow functions.
//! Payments are made at the end of each period unless `Type` is non-zero. Rate solving uses a
//! bounded Newton iteration with a bracketing bisection fallback; interest-rate domains are
//! validated before any logarithm or fractional power so invalid input yields `EvalError`
//! rather than NaN.
#![allow(unused_imports)]

use super::support::{args, date_parts, date_serial, date_value, days_in_month, eval_all, eval_table, frame_for, is_leap_year};
use super::*;

/// Upper bound for depreciation loops: keeps hostile `Life` values from stalling evaluation.
const MAX_DEPRECIATION_PERIODS: f64 = 1_000_000.0;

pub(crate) fn call(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Option<Result<Scalar, EvalError>> {
    let upper = name.to_ascii_uppercase();
    let name = upper.as_str();
    let result = match name {
        "AMORDEGRC" => eager(ev, name, args, ctx, amordegrc),
        "AMORLINC" => eager(ev, name, args, ctx, amorlinc),
        "CUMIPMT" => eager(ev, name, args, ctx, cumipmt),
        "CUMPRINC" => eager(ev, name, args, ctx, cumprinc),
        "DB" => eager(ev, name, args, ctx, db),
        "DDB" => eager(ev, name, args, ctx, ddb),
        "DOLLARDE" => eager(ev, name, args, ctx, dollarde),
        "DOLLARFR" => eager(ev, name, args, ctx, dollarfr),
        "EFFECT" => eager(ev, name, args, ctx, effect),
        "FV" => eager(ev, name, args, ctx, fv),
        "IPMT" => eager(ev, name, args, ctx, ipmt),
        "ISPMT" => eager(ev, name, args, ctx, ispmt),
        "NOMINAL" => eager(ev, name, args, ctx, nominal),
        "NPER" => eager(ev, name, args, ctx, nper),
        "PDURATION" => eager(ev, name, args, ctx, pduration),
        "PMT" => eager(ev, name, args, ctx, pmt),
        "PPMT" => eager(ev, name, args, ctx, ppmt),
        "PV" => eager(ev, name, args, ctx, pv),
        "RATE" => eager(ev, name, args, ctx, rate),
        "RRI" => eager(ev, name, args, ctx, rri),
        "SLN" => eager(ev, name, args, ctx, sln),
        "SYD" => eager(ev, name, args, ctx, syd),
        "VDB" => eager(ev, name, args, ctx, vdb),
        "XIRR" => xirr(ev, name, args, ctx),
        "XNPV" => xnpv(ev, name, args, ctx),
        _ => return None,
    };
    Some(result)
}

pub(crate) fn call_table(_ev: &Evaluator<'_>, _name: &str, _args: &[BoundExpr], _ctx: &mut Context) -> Option<Result<TableValue, EvalError>> {
    None
}

fn eager(
    ev: &Evaluator<'_>,
    name: &str,
    args: &[BoundExpr],
    ctx: &mut Context,
    function: fn(&str, &[Scalar]) -> Result<Scalar, EvalError>,
) -> Result<Scalar, EvalError> {
    let values = eval_all(ev, args, ctx)?;
    function(name, &values)
}

fn decimal(name: &str, value: f64) -> Result<Scalar, EvalError> {
    if value.is_finite() { Ok(Scalar::Decimal(value)) } else { Err(EvalError::new(format!("{name} result is not a finite number"))) }
}

fn invalid(name: &str, message: &str) -> EvalError {
    EvalError::new(format!("{name} {message}"))
}

fn division_by_zero(name: &str) -> EvalError {
    invalid(name, "cannot divide by zero")
}

fn type_flag(value: f64) -> bool {
    value.round() != 0.0
}

/// `(1 + r)^n - 1`, evaluated without subtracting two rounded values.
///
/// At a tiny rate the growth factor rounds to `1.0` and `growth - 1` collapses to zero, while
/// `expm1(n * ln1p(r))` keeps the limit `n * r`.
fn growth_minus_one(rate: f64, nper: f64) -> f64 {
    (nper * rate.ln_1p()).exp_m1()
}

/// `(1 + rate) ^ nper` via `ln1p`/`exp`, valid only for `rate > -1`.
fn growth(rate: f64, nper: f64) -> f64 {
    (nper * rate.ln_1p()).exp()
}

/// `fv * (1 + rate)^-periods`, formed in the log domain when the discount factor underflows to
/// subnormal or zero so a representable product with a large future value survives.
fn discounted_fv(rate: f64, fv: f64, periods: f64) -> f64 {
    let discount = growth(rate, -periods);
    if discount < f64::MIN_POSITIVE && fv != 0.0 {
        discounted_term_parts(fv, periods, rate, TinyTerms::Zero).map(|(mantissa, exponent)| scale_pow2(mantissa, exponent)).unwrap_or(f64::NAN)
    } else {
        fv * discount
    }
}

fn check_rate(name: &str, rate: f64) -> Result<(), EvalError> {
    if rate <= -1.0 || !rate.is_finite() {
        return Err(invalid(name, "rate must be greater than -1"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Time value of money
// ---------------------------------------------------------------------------

fn pmt(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let rate = a.number(0)?;
    let nper = a.number(1)?;
    let pv = a.number(2)?;
    let fv = a.optional_number(3, 0.0)?;
    let advance = type_flag(a.optional_number(4, 0.0)?);
    decimal(name, payment(name, rate, nper, pv, fv, advance)?)
}

fn payment(name: &str, rate: f64, nper: f64, pv: f64, fv: f64, advance: bool) -> Result<f64, EvalError> {
    check_rate(name, rate)?;
    if rate == 0.0 {
        if nper == 0.0 {
            return Err(division_by_zero(name));
        }
        let numerator = pv + fv;
        if numerator.is_finite() {
            return Ok(-numerator / nper);
        }
        // Same-sign principals overflow the sum: scale each by `nper` first.
        return Ok(-(pv / nper + fv / nper));
    }
    let advance_factor = if advance { 1.0 + rate } else { 1.0 };
    let factor = growth(rate, nper);
    if factor <= 1.0 {
        let annuity = growth_minus_one(rate, nper);
        if annuity == 0.0 {
            return Err(division_by_zero(name));
        }
        // Divide the annuity by the rate before applying it, so a tiny rate and principal do
        // not underflow the product (`PMT(1e-200, 10, 1e-200)`) before the division. Keep the
        // combined numerator when it is finite so opposite principals cancel first.
        let annuity_ratio = annuity / rate;
        let denominator = advance_factor * annuity_ratio;
        if denominator == 0.0 || !denominator.is_finite() {
            return Err(division_by_zero(name));
        }
        // Near unit growth form the numerator as `(pv + fv) + pv * annuity` so `factor` rounding
        // to 1 does not drop the growth term of cancelling principals (`PMT(1e-17, 10, 100, -100)`).
        let stable = (pv + fv) + pv * annuity;
        let numerator = if annuity.abs() < 0.5 && stable.is_finite() { stable } else { pv * factor + fv };
        if numerator.is_finite() {
            return Ok(-numerator / denominator);
        }
        Ok(-(pv * factor) / denominator - fv / denominator)
    } else {
        // Positive accumulated growth uses the inverse (discount) form. The forward numerator
        // `pv * factor` overflows while the factor is still finite (`PMT(1, 1020, 1000)`), while
        // the discount factor underflows to zero safely instead of poisoning the quotient.
        let annuity = -growth_minus_one(rate, -nper);
        if annuity == 0.0 {
            return Err(division_by_zero(name));
        }
        // A discount factor that underflows to zero or stays subnormal keeps a representable
        // `fv * discount` product (`PMT(1, 1100, 0, 1e308)`, `PMT(1, 1074.5, 0, 1e308)`); a normal
        // discount keeps the exact direct product.
        let fv_discount = discounted_fv(rate, fv, nper);
        // Cancel the advance factor against `rate` before multiplying the principal, so
        // `PMT(2, 1, 1e308, 0, 1)` does not overflow an intermediate while the result `-1e308`
        // is finite. Keep the combined numerator when it is finite so opposite principals cancel,
        // and scale each term only when same-sign terms overflow the sum. Near unit growth form
        // the numerator as `(pv + fv) - fv * annuity` so a rounded discount keeps the growth term.
        let scale = rate / advance_factor;
        let stable = (pv + fv) - fv * annuity;
        let numerator = if annuity.abs() < 0.5 && stable.is_finite() { stable } else { pv + fv_discount };
        if numerator.is_finite() { Ok(-(scale * numerator) / annuity) } else { Ok(-(scale * pv) / annuity - (scale * fv_discount) / annuity) }
    }
}

fn fv(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let rate = a.number(0)?;
    let nper = a.number(1)?;
    let pmt = a.number(2)?;
    let pv = a.optional_number(3, 0.0)?;
    let advance = type_flag(a.optional_number(4, 0.0)?);
    decimal(name, future_value(name, rate, nper, pmt, pv, advance)?)
}

fn future_value(name: &str, rate: f64, nper: f64, pmt: f64, pv: f64, advance: bool) -> Result<f64, EvalError> {
    check_rate(name, rate)?;
    if rate == 0.0 {
        return Ok(-(pv + pmt * nper));
    }
    let factor = growth(rate, nper);
    let advance_factor = if advance { 1.0 + rate } else { 1.0 };
    let exponent = nper * rate.ln_1p();
    if exponent > 30.0 {
        // For large growth `(1 + rate)^nper - 1` rounds to `(1 + rate)^nper`, so `pv * factor`
        // and the payment's `C * factor` cancel without the constant `C`: regroup as
        // `(pv + C) * factor - C` with `C = pmt * advance_factor / rate` (a zero coefficient
        // then keeps the constant `C` alone). Small rates keep the accurate `expm1` path.
        let coefficient = pmt * advance_factor / rate;
        // A payment coefficient that underflows to zero loses the payment term in the regrouped
        // form: keep the direct expression so its representable discounted term survives.
        if coefficient != 0.0 || pmt == 0.0 {
            let result = -(pv + coefficient) * factor + coefficient;
            if result.is_finite() {
                return Ok(result);
            }
        }
    }
    Ok(-(pv * factor + pmt * advance_factor * growth_minus_one(rate, nper) / rate))
}

fn pv(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let rate = a.number(0)?;
    let nper = a.number(1)?;
    let pmt = a.number(2)?;
    let fv = a.optional_number(3, 0.0)?;
    let advance = type_flag(a.optional_number(4, 0.0)?);
    decimal(name, present_value(name, rate, nper, pmt, fv, advance)?)
}

fn present_value(name: &str, rate: f64, nper: f64, pmt: f64, fv: f64, advance: bool) -> Result<f64, EvalError> {
    check_rate(name, rate)?;
    if rate == 0.0 {
        return Ok(-(fv + pmt * nper));
    }
    // Discount with the inverse growth factor instead of forming `(1+rate)^nper` and dividing:
    // a long high-rate schedule underflows the discount to zero safely, while the forward factor
    // overflows and poisons the quotient. `expm1` keeps the annuity factor accurate near zero.
    let annuity = -growth_minus_one(rate, -nper) / rate;
    let advance_factor = if advance { 1.0 + rate } else { 1.0 };
    // A discount factor that underflows to zero or stays subnormal keeps a representable
    // `fv * discount` product (`PV(1, 1100, 0, 1e308)`); a normal discount keeps the direct product.
    let fv_discount = discounted_fv(rate, fv, nper);
    let result = -(fv_discount + pmt * advance_factor * annuity);
    if result.is_finite() {
        Ok(result)
    } else {
        // Inverse growth overflowed; fall back to the forward factor when it is finite.
        let factor = growth(rate, nper);
        if factor != 0.0 && factor.is_finite() {
            // Regroup so the constant term survives when `growth_minus_one` rounds to -1:
            // `(factor - 1) / rate == factor / rate - 1 / rate`.
            Ok(-(fv - pmt * advance_factor / rate) / factor - pmt * advance_factor / rate)
        } else {
            Ok(result)
        }
    }
}

fn nper(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let rate = a.number(0)?;
    let pmt = a.number(1)?;
    let pv = a.number(2)?;
    let fv = a.optional_number(3, 0.0)?;
    let advance = type_flag(a.optional_number(4, 0.0)?);
    check_rate(name, rate)?;
    if pv + fv == 0.0 {
        return Ok(Scalar::Decimal(0.0));
    }
    if rate == 0.0 {
        if pmt == 0.0 {
            return Err(division_by_zero(name));
        }
        return decimal(name, -(pv + fv) / pmt);
    }
    let (numerator, denominator) =
        if advance { (pmt * (1.0 + rate) - rate * fv, rate * pv + pmt * (1.0 + rate)) } else { (pmt - rate * fv, rate * pv + pmt) };
    if denominator == 0.0 {
        return Err(division_by_zero(name));
    }
    let ratio = numerator / denominator;
    if ratio <= 0.0 || !ratio.is_finite() {
        return Err(invalid(name, "has no solution for these arguments"));
    }
    // The two annuity terms are nearly equal at tiny rates and `denominator` has already been
    // rounded, so take the difference from the unrounded identity `numerator - denominator =
    // -rate*(pv+fv)`. Away from one, `ratio.ln()` avoids the cancellation entirely.
    let offset = -rate * (pv + fv) / denominator;
    let log_ratio = if (ratio - 1.0).abs() < 1e-6 { offset.ln_1p() } else { ratio.ln() };
    decimal(name, log_ratio / rate.ln_1p())
}

fn ipmt(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let rate = a.number(0)?;
    let per = a.number(1)?;
    let nper = a.number(2)?;
    let pv = a.number(3)?;
    let fv = a.optional_number(4, 0.0)?;
    let advance = type_flag(a.optional_number(5, 0.0)?);
    let (_, interest) = interest_and_payment(name, rate, per, nper, pv, fv, advance)?;
    decimal(name, interest)
}

fn ppmt(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let rate = a.number(0)?;
    let per = a.number(1)?;
    let nper = a.number(2)?;
    let pv = a.number(3)?;
    let fv = a.optional_number(4, 0.0)?;
    let advance = type_flag(a.optional_number(5, 0.0)?);
    let (pmt, interest) = interest_and_payment(name, rate, per, nper, pv, fv, advance)?;
    decimal(name, pmt - interest)
}

fn interest_and_payment(name: &str, rate: f64, per: f64, nper: f64, pv: f64, fv: f64, advance: bool) -> Result<(f64, f64), EvalError> {
    if per < 1.0 || per > nper || !per.is_finite() {
        return Err(invalid(name, "period must be between 1 and nper"));
    }
    check_rate(name, rate)?;
    let pmt = payment(name, rate, nper, pv, fv, advance)?;
    if per == 1.0 {
        // In advance the first payment is made immediately, so it accrues no interest.
        return Ok((pmt, if advance { 0.0 } else { -pv * rate }));
    }
    if rate == 0.0 {
        return Ok((pmt, 0.0));
    }
    // Derive the balance on which period `per` accrues interest from the discounted remaining
    // cash flows instead of subtracting two forward-growth terms. Forward growth still carries
    // the balance while the factor is small, but subtracting `(1+r)^nper`-scale values loses
    // the balance completely at `IPMT(1, 60, 60, 1000)`, where the exact balance is 500.
    let balance = if rate < 0.0 {
        // Negative rates make `(1+rate)^-m` overflow, so derive the balance from the forward
        // annuities, whose growth factors underflow toward zero instead of cancelling.
        if advance { -(future_value(name, rate, per - 2.0, pmt, pv, true)? - pmt) } else { -future_value(name, rate, per - 1.0, pmt, pv, false)? }
    } else if advance {
        // Interest for period `per` accrues on the balance after the payment at the start of
        // period `per - 1`, leaving `nper - per + 1` periods for the remaining payments.
        let remaining = nper - per + 1.0;
        pmt * growth_minus_one(rate, -remaining) / rate - discounted_fv(rate, fv, remaining + 1.0)
    } else {
        let remaining = nper - (per - 1.0);
        pmt * growth_minus_one(rate, -remaining) / rate - discounted_fv(rate, fv, remaining)
    };
    Ok((pmt, -balance * rate))
}

/// `CUMIPMT`/`CUMPRINC` round `type` to the nearest integer and accept only the documented 0
/// (end) or 1 (beginning); every other value is #NUM! in Excel, unlike the plain loan functions
/// where a non-zero value means "beginning".
fn checked_type(name: &str, value: f64) -> Result<bool, EvalError> {
    match value.round() {
        0.0 => Ok(false),
        1.0 => Ok(true),
        _ => Err(invalid(name, "type must be 0 or 1")),
    }
}

fn cumipmt(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let rate = a.number(0)?;
    let nper = a.number(1)?;
    let pv = a.number(2)?;
    let start = a.number(3)?;
    let end = a.number(4)?;
    let advance = checked_type(name, a.number(5)?)?;
    decimal(name, cumulative_interest(name, rate, nper, pv, start, end, advance)?)
}

fn cumprinc(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let rate = a.number(0)?;
    let nper = a.number(1)?;
    let pv = a.number(2)?;
    let start = a.number(3)?;
    let end = a.number(4)?;
    let advance = checked_type(name, a.number(5)?)?;
    let interest = cumulative_interest(name, rate, nper, pv, start, end, advance)?;
    let pmt = payment(name, rate, nper, pv, 0.0, advance)?;
    let count = end.round() - start.round() + 1.0;
    decimal(name, count * pmt - interest)
}

fn cumulative_interest(name: &str, rate: f64, nper: f64, pv: f64, start: f64, end: f64, advance: bool) -> Result<f64, EvalError> {
    let start = start.round();
    let end = end.round();
    if rate <= 0.0 || nper <= 0.0 || pv <= 0.0 {
        return Err(invalid(name, "rate, nper and pv must be positive"));
    }
    if start < 1.0 || end < start || end > nper {
        return Err(invalid(name, "start_period and end_period must lie within 1..nper"));
    }
    let pmt = payment(name, rate, nper, pv, 0.0, advance)?;
    // Closed form for the sum of IPMT over a period range; avoids a loop whose length is
    // proportional to `nper`. Both payment types share the same defect: for large rates their
    // forward-growth form subtracts two enormous annuities, so both take an inverse-growth
    // identity that never forms the forward factor.
    let (prefix_end, prefix_start) = if advance {
        (advance_interest_prefix(rate, nper, end, pv, pmt), if start > 1.0 { advance_interest_prefix(rate, nper, start - 1.0, pv, pmt) } else { 0.0 })
    } else {
        (arrear_interest_prefix(rate, nper, end, pv, pmt), if start > 1.0 { arrear_interest_prefix(rate, nper, start - 1.0, pv, pmt) } else { 0.0 })
    };
    Ok(prefix_end - prefix_start)
}

/// Sum of `IPMT` for periods `1..=end` when payments are in arrears.
fn arrear_interest_prefix(rate: f64, nper: f64, end: f64, pv: f64, pmt: f64) -> f64 {
    if end <= 0.0 {
        return 0.0;
    }
    if (rate * end).abs() < 0.01 {
        let series = growth_minus_one(rate, end) / rate;
        // `series` is close to `end` at tiny rates, so the combined form subtracts two large
        // values. Splitting it into `-pv*rate*series - pmt*(series - end)` keeps both small.
        let tail = (growth_minus_one(rate, end) - end * rate) / rate;
        return -pv * rate * series - pmt * tail;
    }
    // With `q = 1/(1+rate)`, the balance after `k` payments is
    // `pv*(1 - q^(nper-k))/(1 - q^nper)`. Summing `rate * balance(k-1)` over `1..=end` gives
    // the geometric term below without ever forming a large forward growth factor.
    let log_q = -rate.ln_1p();
    let denom = -(nper * log_q).exp_m1();
    if denom <= 0.0 || !denom.is_finite() {
        return 0.0;
    }
    let first = ((nper - end + 1.0) * log_q).exp();
    let geometric = first * (-(end * log_q).exp_m1()) / (-log_q.exp_m1());
    -rate * pv * (end - geometric) / denom
}

/// Sum of `IPMT` for periods `1..=end` when payments are in advance.
fn advance_interest_prefix(rate: f64, nper: f64, end: f64, pv: f64, pmt: f64) -> f64 {
    if end <= 1.0 {
        return 0.0;
    }
    if (rate * (end - 1.0)).abs() < 0.01 {
        let periods = end - 1.0;
        let series = growth_minus_one(rate, periods) / rate;
        // `(1+r)*series - periods = (series - periods) + ((1+r)^periods - 1)`; each part is small at
        // tiny rates, while the combined form subtracts `end`-scale values.
        let tail = (growth_minus_one(rate, periods) - periods * rate) / rate;
        return -pv * rate * series - pmt * (tail + growth_minus_one(rate, periods));
    }
    // With `q = 1/(1+rate)` the first period charges no interest and each later period charges
    // `rate` on the balance left after the payment made at its start. Summing those balances in
    // `q` coordinates closes to the expression below, which only ever evaluates powers of `q`:
    // the forward form instead subtracts two `(1+rate)^nper`-scale annuities and cancels to zero
    // for large rates (at `rate = 1` it returns `0` where the schedule charges `-29000`).
    let log_q = -rate.ln_1p();
    let denom = -(nper * log_q).exp_m1();
    if denom <= 0.0 || !denom.is_finite() {
        return 0.0;
    }
    let first = ((nper - end + 1.0) * log_q).exp();
    let q_nper = (nper * log_q).exp();
    let one_minus_q = -log_q.exp_m1();
    pv * (first - q_nper - one_minus_q * (end - 1.0)) / denom
}

fn ispmt(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let rate = a.number(0)?;
    let per = a.number(1)?;
    let nper = a.number(2)?;
    let pv = a.number(3)?;
    if nper == 0.0 {
        return Err(division_by_zero(name));
    }
    decimal(name, pv * rate * (per / nper - 1.0))
}

fn rate(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let nper = a.number(0)?;
    let pmt = a.number(1)?;
    let pv = a.number(2)?;
    let fv = a.optional_number(3, 0.0)?;
    let advance = type_flag(a.optional_number(4, 0.0)?);
    let has_guess = values.get(5).is_some_and(|value| !value.is_blank());
    let guess = a.optional_number(5, 0.1)?;
    if nper <= 0.0 {
        return Err(invalid(name, "nper must be positive"));
    }
    if let Some(found) = rate_iteration(nper, pmt, pv, fv, advance, guess) {
        return decimal(name, found);
    }
    if !has_guess {
        // Excel retries with scaled default guesses when the initial 10% guess fails.
        for step in 2..=10 {
            for factor in [step as f64, 1.0 / step as f64] {
                if let Some(found) = rate_iteration(nper, pmt, pv, fv, advance, 0.1 * factor) {
                    return decimal(name, found);
                }
            }
        }
    }
    // The documented solver also brackets when Newton leaves the domain, whether or not the
    // caller supplied an explicit guess.
    if let Some(found) = rate_bracket(nper, pmt, pv, fv, advance) {
        return decimal(name, found);
    }
    Err(invalid(name, "did not converge"))
}

/// Bounded Newton-Raphson solve of `fv + pv*(1+r)^n + pmt*((1+r)^n-1)/r = 0`.
fn rate_iteration(nper: f64, pmt: f64, mut pv: f64, mut fv: f64, advance: bool, guess: f64) -> Option<f64> {
    let pmt_value = pmt;
    let pv_original = pv;
    let fv_original = fv;
    if advance {
        fv -= pmt_value;
        pv += pmt_value;
    }
    // With one period, zero PV and an arrear payment the equation is `fv + pmt` at every rate:
    // a nonzero value has no root.
    if nper == 1.0 && pv_original == 0.0 && !advance && fv_original + pmt_value != 0.0 {
        return None;
    }
    let mut value = guess;
    if !value.is_finite() {
        return None;
    }
    if nper.fract() != 0.0 && value < -1.0 {
        value = -1.0;
    }
    for _ in 0..150 {
        if value <= -1.0 || !value.is_finite() {
            return None;
        }
        let factor = growth(value, nper);
        // Near zero both `(factor - 1) / rate` and its derivative cancel catastrophically; the
        // Taylor expansions of the annuity series stay stable there.
        let (series, derivative_series) = if value.abs() < 1e-6 {
            let n = nper;
            (
                n + n * (n - 1.0) / 2.0 * value + n * (n - 1.0) * (n - 2.0) / 6.0 * value * value,
                n * (n - 1.0) / 2.0 + n * (n - 1.0) * (n - 2.0) / 6.0 * value + n * (n - 1.0) * (n - 2.0) * (n - 3.0) / 24.0 * value * value,
            )
        } else {
            let series = growth_minus_one(value, nper) / value;
            (series, nper * (1.0 + value).powf(nper - 1.0) / value - series / value)
        };
        let term = fv + pv * factor + pmt_value * series;
        let derivative = pv * nper * (1.0 + value).powf(nper - 1.0) + pmt_value * derivative_series;
        if !term.is_finite() || !derivative.is_finite() {
            return None;
        }
        if term.abs() < 1e-14 && rate_is_solution(nper, pmt_value, pv_original, fv_original, advance, value) {
            // An absolutely tiny residual is only a solution when it is tiny relative to the
            // equation's own terms; otherwise small monetary inputs would make the initial guess
            // look converged. `rate_is_solution` also rejects the residual that vanishes only at
            // the excluded boundary `rate = -1`.
            return Some(value);
        }
        let next = if derivative == 0.0 { value + 1e-14 } else { value - term / derivative };
        if !next.is_finite() {
            return None;
        }
        if (next - value).abs() < 1e-13 {
            // A step that stops moving is only a solution when the annuity equation holds there:
            // with a zero derivative (`RATE(1, 100, 0, 0, 0, 0)` has a residual of 100 at every
            // rate) the iteration would otherwise accept an arbitrary candidate.
            return if next > -1.0 && rate_is_solution(nper, pmt_value, pv_original, fv_original, advance, next) { Some(next) } else { None };
        }
        value = next;
    }
    if value > -1.0 && value.is_finite() && rate_is_solution(nper, pmt_value, pv_original, fv_original, advance, value) { Some(value) } else { None }
}

/// The annuity residual at `rate`, or `None` when it is not finite there.
fn rate_residual(nper: f64, pmt: f64, pv: f64, fv: f64, advance: bool, rate: f64) -> Option<f64> {
    let factor = growth(rate, nper);
    let series = if rate == 0.0 { nper } else { growth_minus_one(rate, nper) / rate };
    let pmt_term = if advance { pmt * (1.0 + rate) * series } else { pmt * series };
    let residual = fv + pv * factor + pmt_term;
    residual.is_finite().then_some(residual)
}

/// Bounded bracketing fallback for a Newton step that left the domain. A root is only returned
/// when it also passes `rate_is_solution`.
fn rate_bracket(nper: f64, pmt: f64, pv: f64, fv: f64, advance: bool) -> Option<f64> {
    if nper == 1.0 && pv == 0.0 && !advance && fv + pmt != 0.0 {
        return None;
    }
    // Start at the first representable rate above -1 so roots just above the boundary are
    // bracketed; the boundary-only root is still rejected by `rate_is_solution`.
    let mut rates = vec![-1.0 + f64::EPSILON / 2.0, -1.0 + 1e-9, -0.999, -0.99, -0.9, -0.5, -0.1, 0.0];
    let mut step = 0.1;
    for _ in 0..14 {
        rates.push(step);
        rates.push(-step);
        step *= 10.0;
    }
    let mut previous: Option<(f64, f64)> = None;
    for rate in rates {
        if rate <= -1.0 {
            continue;
        }
        let Some(value) = rate_residual(nper, pmt, pv, fv, advance, rate) else { continue };
        // A tiny residual at a sampled point is not a solution unless the equation is exactly
        // zero there; otherwise a near-domain-edge sample would pass without a bracket.
        if value == 0.0 && rate_is_solution(nper, pmt, pv, fv, advance, rate) {
            return Some(rate);
        }
        if let Some((previous_rate, previous_value)) = previous
            && previous_value.signum() != value.signum()
        {
            let (mut low, mut high) = (previous_rate, rate);
            let mut low_value = previous_value;
            for _ in 0..200 {
                let middle = 0.5 * (low + high);
                if middle == low || middle == high {
                    break;
                }
                let Some(middle_value) = rate_residual(nper, pmt, pv, fv, advance, middle) else { break };
                if rate_is_solution(nper, pmt, pv, fv, advance, middle) {
                    return Some(middle);
                }
                if middle_value.signum() == low_value.signum() {
                    low = middle;
                    low_value = middle_value;
                } else {
                    high = middle;
                }
            }
        }
        previous = Some((rate, value));
    }
    None
}

/// Whether `rate` actually solves the annuity equation, at the scale of its evaluated terms.
fn rate_is_solution(nper: f64, pmt: f64, pv: f64, fv: f64, advance: bool, rate: f64) -> bool {
    if rate <= -1.0 || !rate.is_finite() {
        return false;
    }
    let series = if rate == 0.0 { nper } else { growth_minus_one(rate, nper) / rate };
    // The residual vanishes at the excluded boundary `rate = -1` when `fv + pmt == 0` (arrears)
    // or `fv == 0` (advance). A tiny residual near that boundary is then the boundary factor
    // `1 + rate`, not an interior root: `RATE(2, 1, 0, -1, 0, -1 + 2^-53)` has residual `1 + rate`
    // and its only root is -1. Factor the boundary zero out and validate the quotient instead,
    // which stays nonzero for a boundary-only equation.
    let boundary_limit = if advance { fv } else { fv + pmt };
    if boundary_limit == 0.0 && rate < 0.0 {
        // Normalize the two quotient terms by their maximum magnitude before summing them and
        // their magnitudes: an absolute sum such as 2e308 would overflow to infinity even when
        // the terms cancel to zero.
        let (first, second) = if advance {
            (pv * growth(rate, nper - 1.0), pmt * series)
        } else {
            (-fv * growth_minus_one(rate, nper - 1.0) / rate, pv * growth(rate, nper - 1.0))
        };
        let max = first.abs().max(second.abs());
        if max <= 0.0 || !max.is_finite() {
            return false;
        }
        let residual = first / max + second / max;
        let scale = first.abs() / max + second.abs() / max;
        return residual.is_finite() && scale > 0.0 && residual.abs() <= 1e-9 * scale;
    }
    // Use the same stable growth helper as the iteration: `(1 + rate).powf(nper)` disagrees with
    // it near the domain edge and would reject a root the iteration accepted.
    let factor = growth(rate, nper);
    // The residual is the sum of these three terms. A single nonzero term is not a cancellation,
    // so the scale must come from the terms themselves rather than the raw principal: at
    // `RATE(120, 0, 1000, 0, 0, -0.3)` the only term is 1000·0.7^120 ≈ 2.6e-16, which must not
    // pass just because the principal is 1000. An advance payment is one combined term
    // `pmt·(1 + rate)·series`, not separate +1 and -1 terms that widen the tolerance.
    let pv_term = pv * factor;
    let pmt_term = if advance { pmt * (1.0 + rate) * series } else { pmt * series };
    // Normalize by the largest term first: their absolute sum can overflow to infinity even
    // though each term is finite, which would make the tolerance infinite and accept a stall.
    let max = pv_term.abs().max(pmt_term.abs()).max(fv.abs());
    if max <= 0.0 || !max.is_finite() {
        return false;
    }
    let residual = fv / max + pv_term / max + pmt_term / max;
    let scale = fv.abs() / max + pv_term.abs() / max + pmt_term.abs() / max;
    residual.is_finite() && scale > 0.0 && residual.abs() <= 1e-9 * scale
}

fn pduration(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let rate = a.number(0)?;
    let pv = a.number(1)?;
    let fv = a.number(2)?;
    if rate <= 0.0 || pv <= 0.0 || fv <= 0.0 {
        return Err(invalid(name, "rate, pv and fv must be positive"));
    }
    // The log ratio is formed from the two magnitudes: `fv / pv` overflows or underflows at
    // extreme inputs (`PDURATION(0.1, 1e-300, 1e300)`), while the difference of logs stays finite.
    decimal(name, (fv.ln() - pv.ln()) / rate.ln_1p())
}

fn rri(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let nper = a.number(0)?;
    let pv = a.number(1)?;
    let fv = a.number(2)?;
    if nper <= 0.0 || pv == 0.0 {
        return Err(invalid(name, "nper must be positive and pv must not be zero"));
    }
    // The ratio `fv / pv` can overflow or underflow even when its root is representable
    // (`RRI(1000, 1e300, 1e-300)`), so the log ratio is formed from the magnitudes instead.
    if fv != 0.0 && (fv < 0.0) != (pv < 0.0) {
        return Err(invalid(name, "has no real solution"));
    }
    let log_ratio = if fv == 0.0 { f64::NEG_INFINITY } else { fv.abs().ln() - pv.abs().ln() };
    decimal(name, (log_ratio / nper).exp_m1())
}

fn effect(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let nominal = a.number(0)?;
    let periods = a.number(1)?.round();
    if periods < 1.0 || nominal <= 0.0 {
        return Err(invalid(name, "nominal_rate must be positive and npery at least 1"));
    }
    decimal(name, (periods * (nominal / periods).ln_1p()).exp_m1())
}

fn nominal(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let effective = a.number(0)?;
    let periods = a.number(1)?.round();
    if periods < 1.0 || effective <= 0.0 {
        return Err(invalid(name, "effect_rate must be positive and npery at least 1"));
    }
    decimal(name, (effective.ln_1p() / periods).exp_m1() * periods)
}

fn sln(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let cost = a.number(0)?;
    let salvage = a.number(1)?;
    let life = a.number(2)?;
    if life == 0.0 {
        return Err(division_by_zero(name));
    }
    decimal(name, (cost - salvage) / life)
}

fn syd(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let cost = a.number(0)?;
    let salvage = a.number(1)?;
    let life = a.number(2)?;
    let per = a.number(3)?;
    if life <= 0.0 || per < 1.0 || per > life {
        return Err(invalid(name, "life must be positive and per must lie within 1..life"));
    }
    decimal(name, (cost - salvage) * (life - per + 1.0) * 2.0 / (life * (life + 1.0)))
}

// ---------------------------------------------------------------------------
// Depreciation
// ---------------------------------------------------------------------------

fn ddb(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let cost = a.number(0)?;
    let salvage = a.number(1)?;
    let life = a.number(2)?;
    let period = a.number(3)?.round();
    let factor = a.optional_number(4, 2.0)?;
    if cost < 0.0 || salvage < 0.0 || factor <= 0.0 || salvage > cost || life <= 0.0 || period < 1.0 || period > life {
        return Err(invalid(name, "arguments are out of range"));
    }
    decimal(name, declining_balance(cost, salvage, life, period, factor))
}

fn declining_balance(cost: f64, salvage: f64, life: f64, period: f64, factor: f64) -> f64 {
    let mut rate = factor / life;
    let old_value;
    if rate >= 1.0 {
        rate = 1.0;
        old_value = if period == 1.0 { cost } else { 0.0 };
    } else {
        old_value = cost * (1.0 - rate).powf(period - 1.0);
    }
    let new_value = cost * (1.0 - rate).powf(period);
    let depreciation = if new_value < salvage { old_value - salvage } else { old_value - new_value };
    depreciation.max(0.0)
}

fn db(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let cost = a.number(0)?;
    let salvage = a.number(1)?;
    let life = a.number(2)?;
    let period = a.number(3)?.round();
    let months = a.optional_number(4, 12.0)?.round();
    if !(1.0..=12.0).contains(&months)
        || life > 1200.0
        || life <= 0.0
        || salvage < 0.0
        || salvage > cost
        || cost <= 0.0
        || period <= 0.0
        || period > life + 1.0
    {
        return Err(invalid(name, "arguments are out of range"));
    }
    decimal(name, fixed_declining(cost, salvage, life, period, months))
}

fn fixed_declining(cost: f64, salvage: f64, life: f64, period: f64, months: f64) -> f64 {
    let mut rate = 1.0 - (salvage / cost).powf(1.0 / life);
    rate = (rate * 1000.0 + 0.5).floor() / 1000.0;
    let first = cost * rate * months / 12.0;
    if period.floor() == 1.0 {
        return first;
    }
    let mut accumulated = first;
    let limit = if life > period { period } else { life }.floor();
    let mut depreciation = first;
    let mut i = 2.0;
    while i <= limit {
        depreciation = (cost - accumulated) * rate;
        accumulated += depreciation;
        i += 1.0;
    }
    if period > life {
        depreciation = (cost - accumulated) * rate * (12.0 - months) / 12.0;
    }
    depreciation
}

fn vdb(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let cost = a.number(0)?;
    let salvage = a.number(1)?;
    let life = a.number(2)?;
    let start = a.number(3)?;
    let end = a.number(4)?;
    let factor = a.optional_number(5, 2.0)?;
    let no_switch = a.optional_bool(6, false)?;
    if start < 0.0
        || end < start
        || end > life
        || cost < 0.0
        || salvage < 0.0
        || salvage > cost
        || life <= 0.0
        || factor <= 0.0
        || end > MAX_DEPRECIATION_PERIODS
    {
        return Err(invalid(name, "arguments are out of range"));
    }
    decimal(name, variable_declining(cost, salvage, life, start, end, factor, no_switch))
}

fn variable_declining(cost: f64, salvage: f64, life: f64, start: f64, end: f64, factor: f64, no_switch: bool) -> f64 {
    let int_start = start.floor();
    let int_end = end.ceil();
    if no_switch {
        let mut total = 0.0;
        let loop_start = int_start as i64;
        let loop_end = int_end as i64;
        let mut i = loop_start + 1;
        while i <= loop_end {
            let mut term = declining_balance(cost, salvage, life, i as f64, factor);
            if i == loop_start + 1 {
                term *= end.min(int_start + 1.0) - start;
            } else if i == loop_end {
                term *= end + 1.0 - int_end;
            }
            total += term;
            i += 1;
        }
        return total;
    }
    let mut part = 0.0;
    if start > int_start {
        let remaining_cost = cost - inter_vdb(cost, salvage, life, life, int_start, factor);
        part += (start - int_start) * inter_vdb(remaining_cost, salvage, life, life - int_start, 1.0, factor);
    }
    if end < int_end {
        let last_start = int_end - 1.0;
        let remaining_cost = cost - inter_vdb(cost, salvage, life, life, last_start, factor);
        part += (int_end - end) * inter_vdb(remaining_cost, salvage, life, life - last_start, 1.0, factor);
    }
    let remaining_cost = cost - inter_vdb(cost, salvage, life, life, int_start, factor);
    inter_vdb(remaining_cost, salvage, life, life - int_start, int_end - int_start, factor) - part
}

fn inter_vdb(cost: f64, salvage: f64, life: f64, life1: f64, period: f64, factor: f64) -> f64 {
    let int_end = period.ceil();
    let loop_end = int_end as i64;
    let mut total = 0.0;
    let mut remaining = cost - salvage;
    let mut linear = false;
    let mut straight = 0.0;
    let mut i = 1;
    while i <= loop_end {
        let term;
        if !linear {
            let declining = declining_balance(cost, salvage, life, i as f64, factor);
            straight = remaining / (life1 - (i as f64 - 1.0));
            if straight > declining {
                term = straight;
                linear = true;
            } else {
                term = declining;
                remaining -= declining;
            }
        } else {
            term = straight;
        }
        let mut term = term;
        if i == loop_end {
            term *= period + 1.0 - int_end;
        }
        total += term;
        i += 1;
    }
    total
}

// ---------------------------------------------------------------------------
// French accounting depreciation
// ---------------------------------------------------------------------------

fn amordegrc(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let cost = a.number(0)?;
    let purchased = a.date(1)?;
    let first_period = a.date(2)?;
    let salvage = a.number(3)?;
    let period = a.number(4)?.round() as i64;
    let rate = a.number(5)?;
    let basis = a.optional_number(6, 0.0)? as i64;
    validate_amor(name, cost, salvage, period, rate, (purchased, first_period), basis)?;
    // A tiny rate can make the depreciation round to zero only after hundreds of billions of
    // iterations, so the period is bounded like the depreciation loops.
    if period as f64 > MAX_DEPRECIATION_PERIODS {
        return Err(invalid(name, "period is out of range"));
    }
    if rate <= 0.0 {
        return Err(invalid(name, "rate must be positive"));
    }
    let life = 1.0 / rate;
    let coefficient = if life < 3.0 {
        return Err(invalid(name, "asset life (1/rate) is not supported"));
    } else if life <= 4.0 {
        1.5
    } else if life < 5.0 {
        return Err(invalid(name, "asset life (1/rate) is not supported"));
    } else if life <= 6.0 {
        2.0
    } else {
        2.5
    };
    let rate = rate * coefficient;
    // The first charge stops at salvage, as AMORLINC's does, and the book value carries the
    // unrounded charges: rounding each charge before it updates the book would accumulate across
    // periods, so only the returned charge is rounded.
    let first_charge = year_fraction(purchased, first_period, basis)? * rate * cost;
    let first = first_charge.min(cost - salvage);
    if period == 0 {
        return decimal(name, first_charge.round().min(cost - salvage));
    }
    let mut book = cost - first;
    let mut remaining = book - salvage;
    if remaining <= 0.0 {
        return decimal(name, 0.0);
    }
    let mut step = 0i64;
    loop {
        // Stop as soon as an earlier charge used up the depreciable amount exactly; the next
        // period has nothing left to depreciate rather than falling into the terminal split.
        if remaining <= 0.0 {
            return decimal(name, 0.0);
        }
        let charge = rate * book;
        if charge.round() == 0.0 {
            return decimal(name, 0.0);
        }
        if charge > remaining {
            // The declining charge would take the book value below salvage, so the remaining
            // depreciable amount is split over this period and the next one: the terminal charges
            // cover what is left without passing the salvage floor. `step` counts from zero while
            // `period` is one-based, so `period - step` is one for the first terminal period and
            // two for the second.
            let first_half = remaining / 2.0;
            let result = match period - step {
                1 => first_half.round(),
                2 => (remaining - first_half).round(),
                _ => 0.0,
            };
            return decimal(name, result);
        }
        remaining -= charge;
        book -= charge;
        step += 1;
        if step == period {
            return decimal(name, charge.round());
        }
    }
}

fn amorlinc(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let cost = a.number(0)?;
    let purchased = a.date(1)?;
    let first_period = a.date(2)?;
    let salvage = a.number(3)?;
    let period = a.number(4)?.round() as i64;
    let rate = a.number(5)?;
    let basis = a.optional_number(6, 0.0)? as i64;
    validate_amor(name, cost, salvage, period, rate, (purchased, first_period), basis)?;
    if rate <= 0.0 {
        return Err(invalid(name, "rate must be positive"));
    }
    let one_rate = cost * rate;
    let cost_delta = cost - salvage;
    let first_rate = (year_fraction(purchased, first_period, basis)? * rate * cost).min(cost_delta);
    if one_rate == 0.0 {
        return decimal(name, if period == 0 { first_rate } else { 0.0 });
    }
    let full_periods = ((cost_delta - first_rate) / one_rate) as i64;
    let result = if period == 0 {
        first_rate
    } else if period <= full_periods {
        one_rate
    } else if period == full_periods + 1 {
        cost_delta - one_rate * full_periods as f64 - first_rate
    } else {
        0.0
    };
    decimal(name, result)
}

fn validate_amor(name: &str, cost: f64, salvage: f64, period: i64, rate: f64, dates: (f64, f64), basis: i64) -> Result<(), EvalError> {
    let (purchased, first_period) = dates;
    if !matches!(basis, 0 | 1 | 3 | 4) {
        return Err(invalid(name, "basis must be 0, 1, 3 or 4"));
    }
    if cost < 0.0 || salvage < 0.0 || salvage > cost || period < 0 || rate < 0.0 || !purchased.is_finite() || !first_period.is_finite() {
        return Err(invalid(name, "arguments are out of range"));
    }
    if purchased > first_period {
        return Err(invalid(name, "date_purchased must be earlier than first_period"));
    }
    Ok(())
}

/// Excel `YEARFRAC` restricted to the bases AMORDEGRC/AMORLINC accept (0, 1, 3, 4).
fn year_fraction(start: f64, end: f64, basis: i64) -> Result<f64, EvalError> {
    let start = start.floor();
    let end = end.floor();
    match basis {
        0 => Ok(thirty_360(start, end)),
        1 => Ok(actual_actual(start, end)),
        3 => Ok((end - start) / 365.0),
        4 => Ok(european_360(start, end)),
        _ => Err(EvalError::new("basis must be 0, 1, 3 or 4")),
    }
}

fn thirty_360(start: f64, end: f64) -> f64 {
    let (y1, m1, d1) = date_parts(start);
    let (y2, m2, d2) = date_parts(end);
    // US (NASD) 30/360: the start day is capped at 30, but an end day of 31 is only pulled back
    // to 30 when the (adjusted) start day is 30 or 31. Excel therefore counts 2008-08-19 to
    // 2008-12-31 as 132 days, not 131. The February rules use the actual last day of February
    // (day 28 is not it in a leap year), and the end date is only adjusted when the start date is
    // that last day too; an end-February date otherwise keeps its day.
    let start_last_feb = m1 == 2 && d1 == days_in_month(y1, 2);
    let end_last_feb = m2 == 2 && d2 == days_in_month(y2, 2);
    let d1 = if start_last_feb { 30 } else { d1.min(30) };
    let d2 = if (start_last_feb && end_last_feb) || (d2 == 31 && d1 >= 30) { 30 } else { d2 };
    (360.0 * (y2 - y1) as f64 + 30.0 * (m2 - m1) as f64 + (d2 - d1) as f64) / 360.0
}

fn european_360(start: f64, end: f64) -> f64 {
    let (y1, m1, d1) = date_parts(start);
    let (y2, m2, d2) = date_parts(end);
    // European 30/360 has no February rule: only day 31 becomes day 30 on either side.
    let d1 = d1.min(30);
    let d2 = d2.min(30);
    (360.0 * (y2 - y1) as f64 + 30.0 * (m2 - m1) as f64 + (d2 - d1) as f64) / 360.0
}

fn actual_actual(start: f64, end: f64) -> f64 {
    if start == end {
        return 0.0;
    }
    if start > end {
        return -actual_actual(end, start);
    }
    let (y1, m1, d1) = date_parts(start);
    let (y2, _, _) = date_parts(end);
    let day_count = end - start;
    let plus_one = date_serial(y1 + 1, m1, d1.min(days_in_month(y1 + 1, m1)), 0, 0, 0);
    if end > plus_one {
        // More than one year: actual days divided by the average year length.
        let spanned_years = (y2 - y1 + 1) as f64;
        let first_of_start = date_serial(y1, 1, 1, 0, 0, 0);
        let first_of_after = date_serial(y2 + 1, 1, 1, 0, 0, 0);
        let average = (first_of_after - first_of_start) / spanned_years;
        return day_count / average;
    }
    let leap_start = is_leap_year(y1);
    let leap_end = is_leap_year(y2);
    let denominator = if leap_start && leap_end {
        366.0
    } else if leap_start || leap_end {
        let feb29 = if leap_start { date_serial(y1, 2, 29, 0, 0, 0) } else { date_serial(y2, 2, 29, 0, 0, 0) };
        if start <= feb29 && end >= feb29 { 366.0 } else { 365.0 }
    } else {
        365.0
    };
    day_count / denominator
}

// ---------------------------------------------------------------------------
// Fractional dollar prices
// ---------------------------------------------------------------------------

fn fractional_digits(fraction: i64) -> f64 {
    10f64.powi((fraction as f64).log10().ceil() as i32)
}

fn fraction_denominator(name: &str, fraction: f64) -> Result<i64, EvalError> {
    if fraction < 0.0 {
        return Err(invalid(name, "fraction must not be negative"));
    }
    if !fraction.is_finite() {
        return Err(invalid(name, "fraction must be finite"));
    }
    let fraction = fraction.trunc() as i64;
    if fraction < 1 {
        return Err(division_by_zero(name));
    }
    Ok(fraction)
}

fn dollarde(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let value = a.number(0)?;
    let fraction = fraction_denominator(name, a.number(1)?)?;
    let integer = value.trunc();
    let part = value - integer;
    decimal(name, integer + part * fractional_digits(fraction) / fraction as f64)
}

fn dollarfr(name: &str, values: &[Scalar]) -> Result<Scalar, EvalError> {
    let a = args(name, values);
    let value = a.number(0)?;
    let fraction = fraction_denominator(name, a.number(1)?)?;
    let integer = value.trunc();
    let part = value - integer;
    decimal(name, integer + part * fraction as f64 / fractional_digits(fraction))
}

// ---------------------------------------------------------------------------
// Irregular cash flows
// ---------------------------------------------------------------------------

struct CashFlow {
    value: f64,
    date: f64,
    offset: f64,
}

/// Neumaier compensated summation: keeps a small payment when large values on the same date
/// cancel, and when discounted terms of very different magnitudes are added.
struct Sum {
    total: f64,
    compensation: f64,
}

impl Sum {
    fn new() -> Self {
        Self { total: 0.0, compensation: 0.0 }
    }

    fn add(&mut self, value: f64) {
        let next = self.total + value;
        self.compensation += if self.total.abs() >= value.abs() { (self.total - next) + value } else { (value - next) + self.total };
        self.total = next;
    }

    fn value(&self) -> f64 {
        self.total + self.compensation
    }
}

/// Exact `2^exponent` for integer exponents, including subnormal powers. `powi` evaluates a
/// negative exponent as `1 / 2^|n|`, so a subnormal power of two underflows to zero instead.
fn pow2(exponent: i32) -> f64 {
    if exponent > 1023 {
        f64::INFINITY
    } else if exponent >= -1022 {
        f64::from_bits(((exponent + 1023) as u64) << 52)
    } else if exponent >= -1074 {
        f64::from_bits(1u64 << (exponent + 1074) as u32)
    } else {
        0.0
    }
}

/// `mantissa * 2^exponent`, folding an exponent below the smallest representable power of two
/// into the mantissa so a subnormal result rounds to `f64` rather than collapsing to zero.
fn scale_pow2(mantissa: f64, exponent: i32) -> f64 {
    if exponent >= -1074 {
        mantissa * pow2(exponent)
    } else if exponent == -1075 {
        mantissa * 0.5 * f64::from_bits(1)
    } else {
        0.0
    }
}

/// Splits a finite nonzero value into `(mantissa, exponent)` with `value == mantissa * 2^exponent`.
/// Normal values have `1 <= |mantissa| < 2`; subnormals share exponent `-1022` with a smaller
/// mantissa so the power-of-two scaling never overflows.
fn split_binary(value: f64) -> (f64, i32) {
    let exponent = value.abs().log2().floor().clamp(-1022.0, 1023.0) as i32;
    (value * pow2(-exponent), exponent)
}

/// A small exact nonnegative integer (little-endian 64-bit limbs) used to sum binary-exponent
/// buckets without losing a smaller bucket before larger buckets cancel.
#[derive(Clone, Default)]
struct BigUint {
    limbs: Vec<u64>,
}

impl BigUint {
    fn is_zero(&self) -> bool {
        self.limbs.iter().all(|&limb| limb == 0)
    }

    fn trim(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    fn significant_len(&self) -> usize {
        let mut len = self.limbs.len();
        while len > 0 && self.limbs[len - 1] == 0 {
            len -= 1;
        }
        len
    }

    fn add_shifted(&mut self, shift: usize, value: u64) {
        if value == 0 {
            return;
        }
        let word = shift / 64;
        let bit = shift % 64;
        self.add_word(word, value << bit);
        if bit != 0 {
            self.add_word(word + 1, value >> (64 - bit));
        }
    }

    fn add_word(&mut self, index: usize, value: u64) {
        if value == 0 {
            return;
        }
        if self.limbs.len() <= index {
            self.limbs.resize(index + 1, 0);
        }
        let mut carry = value;
        let mut position = index;
        while carry != 0 {
            if position == self.limbs.len() {
                self.limbs.push(0);
            }
            let (sum, overflow) = self.limbs[position].overflowing_add(carry);
            self.limbs[position] = sum;
            carry = u64::from(overflow);
            position += 1;
        }
    }

    fn shift_left(&mut self, bits: usize) {
        if bits == 0 || self.is_zero() {
            return;
        }
        let word = bits / 64;
        let bit = bits % 64;
        let mut shifted = vec![0u64; self.limbs.len() + word + usize::from(bit != 0)];
        if bit == 0 {
            shifted[word..word + self.limbs.len()].copy_from_slice(&self.limbs);
        } else {
            let mut carry = 0u64;
            for (index, &limb) in self.limbs.iter().enumerate() {
                shifted[index + word] = (limb << bit) | carry;
                carry = limb >> (64 - bit);
            }
            shifted[self.limbs.len() + word] = carry;
        }
        self.limbs = shifted;
        self.trim();
    }

    fn compare(&self, other: &Self) -> Ordering {
        let left = self.significant_len();
        let right = other.significant_len();
        if left != right {
            return left.cmp(&right);
        }
        for index in (0..left).rev() {
            match self.limbs[index].cmp(&other.limbs[index]) {
                Ordering::Equal => continue,
                ordering => return ordering,
            }
        }
        Ordering::Equal
    }

    fn sub_assign(&mut self, other: &Self) {
        let mut borrow = 0u64;
        for index in 0..self.limbs.len() {
            let rhs = other.limbs.get(index).copied().unwrap_or(0);
            let (without_rhs, first) = self.limbs[index].overflowing_sub(rhs);
            let (without_borrow, second) = without_rhs.overflowing_sub(borrow);
            self.limbs[index] = without_borrow;
            borrow = u64::from(first || second);
        }
        self.trim();
    }

    fn highest_bit(&self) -> Option<i32> {
        let len = self.significant_len();
        if len == 0 {
            return None;
        }
        Some((len - 1) as i32 * 64 + (63 - self.limbs[len - 1].leading_zeros() as i32))
    }

    fn bit(&self, index: i32) -> bool {
        if index < 0 {
            return false;
        }
        let index = index as usize;
        ((self.limbs.get(index / 64).copied().unwrap_or(0) >> (index % 64)) & 1) != 0
    }

    fn any_bit_below(&self, index: i32) -> bool {
        if index <= 0 {
            return false;
        }
        let limit = index as usize;
        for (word, &limb) in self.limbs.iter().enumerate() {
            let base = word * 64;
            if base >= limit {
                break;
            }
            if base + 64 <= limit {
                if limb != 0 {
                    return true;
                }
            } else if limb & ((1u64 << (limit - base)) - 1) != 0 {
                return true;
            }
        }
        false
    }

    fn top_bits(&self, top: i32) -> u64 {
        let start = top - 52;
        let mut value = 0u64;
        for offset in 0..53 {
            if self.bit(start + offset) {
                value |= 1u64 << offset;
            }
        }
        value
    }
}

/// A compensated sum kept in binary-exponent buckets. Opposite large payments cancel inside
/// their bucket without overflowing, and a small payment in another bucket is not scaled through
/// zero before it can contribute.
struct ExponentSum {
    bins: std::collections::BTreeMap<i32, Sum>,
}

impl ExponentSum {
    fn new() -> Self {
        Self { bins: std::collections::BTreeMap::new() }
    }

    fn add(&mut self, value: f64) {
        if value == 0.0 || !value.is_finite() {
            return;
        }
        let (mantissa, exponent) = split_binary(value);
        self.add_scaled(mantissa, exponent);
    }

    fn add_scaled(&mut self, mantissa: f64, exponent: i32) {
        if mantissa == 0.0 || !mantissa.is_finite() {
            return;
        }
        self.bins.entry(exponent).and_modify(|sum| sum.add(mantissa)).or_insert_with(|| {
            let mut sum = Sum::new();
            sum.add(mantissa);
            sum
        });
    }

    /// The total as `(mantissa, exponent)` with `1 <= |mantissa| < 2`, or `None` when the
    /// buckets cancel to zero. Buckets are summed exactly from the largest exponent down; an
    /// exact cancellation of the higher buckets resets the accumulator so smaller buckets survive
    /// independently instead of being scaled through zero.
    fn normalized(&self) -> Option<(f64, i32)> {
        let mut terms: Vec<(i32, u64, bool)> = Vec::with_capacity(self.bins.len() * 2);
        for (&exponent, sum) in &self.bins {
            // Feed the compensated sum's total and compensation separately so a compensation
            // smaller than half an ulp of the total is not rounded away before the exact merge.
            for value in [sum.total, sum.compensation] {
                if value == 0.0 || !value.is_finite() {
                    continue;
                }
                let bits = value.to_bits();
                let negative = bits >> 63 != 0;
                let raw = ((bits >> 52) & 0x7ff) as i32;
                let fraction = bits & ((1u64 << 52) - 1);
                let (significand, binary_exponent) = if raw == 0 {
                    let mut significand = fraction;
                    if significand == 0 {
                        continue;
                    }
                    let top = 63 - significand.leading_zeros() as i32;
                    let shift = 52 - top;
                    significand <<= shift;
                    (significand, exponent - 1074 - shift)
                } else {
                    (fraction | (1u64 << 52), exponent + raw - 1075)
                };
                terms.push((binary_exponent + 52, significand, negative));
            }
        }
        terms.sort_by_key(|term| std::cmp::Reverse(term.0));
        // A term more than this many bits below the current high part cannot cancel it and
        // cannot change the rounded result. The window covers every exponent difference of an
        // `f64` (about 2100 bits), so exact cancellations stay exact.
        const WINDOW: i32 = 2200;
        let mut positive = BigUint::default();
        let mut negative = BigUint::default();
        let mut base = 0i32;
        let mut top: Option<i32> = None;
        for (top_bit, significand, is_negative) in terms {
            match top {
                Some(current) if current.saturating_sub(top_bit) > WINDOW => break,
                Some(_) => {
                    let term_base = top_bit - 52;
                    if term_base < base {
                        let shift = (base - term_base) as usize;
                        positive.shift_left(shift);
                        negative.shift_left(shift);
                        base = term_base;
                    }
                    let offset = (term_base - base) as usize;
                    if is_negative {
                        negative.add_shifted(offset, significand);
                    } else {
                        positive.add_shifted(offset, significand);
                    }
                    if positive.compare(&negative) == Ordering::Equal {
                        positive = BigUint::default();
                        negative = BigUint::default();
                        base = 0;
                        top = None;
                    }
                }
                None => {
                    base = top_bit - 52;
                    if is_negative {
                        negative.add_shifted(0, significand);
                    } else {
                        positive.add_shifted(0, significand);
                    }
                    top = Some(top_bit);
                }
            }
        }
        let (is_negative, magnitude) = match positive.compare(&negative) {
            Ordering::Equal => return None,
            Ordering::Greater => {
                let mut magnitude = positive;
                magnitude.sub_assign(&negative);
                (false, magnitude)
            }
            Ordering::Less => {
                let mut magnitude = negative;
                magnitude.sub_assign(&positive);
                (true, magnitude)
            }
        };
        let highest = magnitude.highest_bit()?;
        let top_exponent = base + highest;
        // A magnitude below the smallest normal is rounded once onto the subnormal grid
        // (`2^-1074`): rounding it to 53 bits first and scaling afterwards would round a halfway
        // subnormal twice (`2^-1075 + 2^-1130` would collapse to zero).
        if top_exponent < -1022 {
            let unit = -1074 - base;
            let units: u64 = if unit <= 0 {
                let mut value = 0u64;
                for index in 0..=highest {
                    if magnitude.bit(index) {
                        let shift = index - unit;
                        if shift < 64 {
                            value |= 1u64 << shift;
                        }
                    }
                }
                value
            } else {
                let mut value = 0u64;
                for index in unit..=highest {
                    if magnitude.bit(index) {
                        value |= 1u64 << (index - unit);
                    }
                }
                let round = magnitude.bit(unit - 1);
                let sticky = magnitude.any_bit_below(unit - 1);
                if round && (sticky || value & 1 == 1) {
                    value += 1;
                }
                value
            };
            if units == 0 {
                return None;
            }
            let scaled = units as f64;
            return Some((if is_negative { -scaled } else { scaled }, -1074));
        }
        let mut exponent = top_exponent;
        let mut mantissa_bits = magnitude.top_bits(highest);
        if magnitude.bit(highest - 53) && (magnitude.any_bit_below(highest - 53) || mantissa_bits & 1 == 1) {
            mantissa_bits += 1;
            if mantissa_bits == 1u64 << 53 {
                mantissa_bits = 1u64 << 52;
                exponent += 1;
            }
        }
        let mantissa = mantissa_bits as f64 * 2f64.powi(-52);
        Some((if is_negative { -mantissa } else { mantissa }, exponent))
    }

    fn value(&self) -> f64 {
        match self.normalized() {
            Some((mantissa, exponent)) => scale_pow2(mantissa, exponent),
            None => 0.0,
        }
    }
}

fn collect_cash_flows(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Vec<CashFlow>, EvalError> {
    let table = eval_table(ev, args.first().ok_or_else(|| invalid(name, "needs a table"))?, ctx)?;
    let values = args.get(1).ok_or_else(|| invalid(name, "needs a values expression"))?;
    let dates = args.get(2).ok_or_else(|| invalid(name, "needs a dates expression"))?;
    let mut flows = Vec::with_capacity(table.rows.len().min(4096));
    for row in &table.rows {
        ctx.rows.push(frame_for(ev, &table, row));
        let value = ev.eval(values, ctx);
        let date = ev.eval(dates, ctx);
        ctx.rows.pop();
        let value = value?;
        let date = date?;
        if value.is_blank() && date.is_blank() {
            continue;
        }
        if value.is_blank() || date.is_blank() {
            return Err(invalid(name, "cash flow rows must have both a value and a date"));
        }
        let value = value.to_number().ok_or_else(|| invalid(name, "cash flow values must be numeric"))?;
        let date = date_value(&date).ok_or_else(|| invalid(name, "cash flow dates must be valid"))?;
        if !value.is_finite() || !date.is_finite() || date < 0.0 {
            return Err(invalid(name, "cash flow values and dates are out of range"));
        }
        flows.push(CashFlow { value, date, offset: 0.0 });
    }
    if flows.is_empty() {
        // An empty table has no solution; the caller decides whether that is an error (XNPV) or the
        // alternate-result branch (XIRR).
        return Ok(flows);
    }
    let anchor = flows[0].date;
    for flow in &mut flows {
        if flow.date < anchor {
            return Err(invalid(name, "all dates must be on or after the first date"));
        }
        flow.offset = (flow.date - anchor) / 365.0;
    }
    Ok(flows)
}

/// How a discounted term below half the smallest subnormal is handled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TinyTerms {
    /// Round it to zero: the caller consumes one value immediately (`payment`).
    Zero,
    /// Keep the binary-scaled term so an exponent accumulator can combine entries before
    /// rounding the final sum (`XNPV`).
    Keep,
}

/// A payment discounted to the first date as `(mantissa, exponent)`, meaning
/// `mantissa * 2^exponent`. Direct division keeps exact magnitudes whenever the discount factor
/// is representable; the log domain covers a factor that overflows or underflows without
/// requiring the raw discounted term to fit in `f64`.
fn discounted_term_parts(value: f64, offset: f64, rate: f64, tiny: TinyTerms) -> Option<(f64, i32)> {
    if value == 0.0 {
        return Some((0.0, 0));
    }
    let log_factor = offset * rate.ln_1p();
    let factor = log_factor.exp();
    // A subnormal denominator rounds the direct quotient (`XNPV` at a long negative-rate offset),
    // so only a normal factor takes the direct path; a subnormal one falls through to the scaled
    // exponential-factor decomposition below.
    if factor >= f64::MIN_POSITIVE && factor.is_finite() {
        let term = value / factor;
        if term.is_finite() && term != 0.0 && (tiny == TinyTerms::Zero || term.abs() >= f64::MIN_POSITIVE) {
            return Some(split_binary(term));
        }
        if term.is_finite() && tiny == TinyTerms::Zero {
            // Below half the smallest subnormal the rounded f64 term is zero, so a negligible
            // future value (`PMT(1, 1e10, 1000, 1)`) must not become a nonfinite error.
            return Some((0.0, 0));
        }
        if tiny == TinyTerms::Keep
            && factor >= f64::MIN_POSITIVE
            && let Some(parts) = scaled_quotient_parts(value, factor)
        {
            return Some(parts);
        }
    }
    if log_factor == f64::INFINITY {
        // The exponential factor overflows any finite f64, so the quotient is negligible.
        return Some((0.0, 0));
    }
    let log2_factor = log_factor / std::f64::consts::LN_2;
    if !log2_factor.is_finite() {
        return None;
    }
    let approximate_log2 = value.abs().log2() - log2_factor;
    if !approximate_log2.is_finite() {
        return None;
    }
    if approximate_log2 < -1075.0 && tiny == TinyTerms::Zero {
        // Below half the smallest subnormal the rounded f64 term is zero, so a negligible future
        // value (`PMT(1, 1e10, 1000, 1)`) must not become a nonfinite error.
        return Some((0.0, 0));
    }
    if approximate_log2.abs() > 1e9 {
        return None;
    }
    // Write the exponential factor as `factor_mantissa * 2^factor_exponent` from its log and
    // divide only by the normal mantissa: this keeps distinct tiny amounts apart even when the
    // factor itself is subnormal or overflows `f64`, where a rounded subnormal denominator or
    // `ln(value) - ln(factor)` would lose the difference.
    let factor_exponent = log2_factor.floor();
    let factor_mantissa = 2f64.powf(log2_factor - factor_exponent);
    let (mantissa, quotient_exponent) = scaled_quotient_parts(value, factor_mantissa)?;
    let exponent = quotient_exponent - factor_exponent as i32;
    if tiny == TinyTerms::Zero && exponent < -1075 {
        return Some((0.0, 0));
    }
    Some((mantissa, exponent))
}

/// `value / factor` as `(mantissa, exponent)` without forming the raw quotient, so a quotient
/// that underflows to zero or rounds to a subnormal in `f64` keeps its exponent for the
/// accumulator. Both operands are finite and nonzero.
fn scaled_quotient_parts(value: f64, factor: f64) -> Option<(f64, i32)> {
    let (value_mantissa, value_exponent) = split_binary(value);
    let (factor_mantissa, factor_exponent) = split_binary(factor);
    let quotient = value_mantissa / factor_mantissa;
    if quotient == 0.0 || !quotient.is_finite() {
        return None;
    }
    let (mantissa, exponent) = split_binary(quotient);
    Some((mantissa, exponent + value_exponent - factor_exponent))
}

fn xnpv(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let rate = match args.get(3) {
        Some(expr) => ev.eval(expr, ctx)?,
        None => return Err(invalid(name, "needs a rate")),
    };
    let rate = rate.to_number().ok_or_else(|| invalid(name, "rate must be numeric"))?;
    check_rate(name, rate)?;
    let flows = collect_cash_flows(ev, name, args, ctx)?;
    if flows.is_empty() {
        return Err(invalid(name, "needs at least one cash flow"));
    }
    if !flows.iter().any(|flow| flow.value > 0.0) || !flows.iter().any(|flow| flow.value < 0.0) {
        return Err(invalid(name, "cash flows need both positive and negative values"));
    }
    let mut total = ExponentSum::new();
    for flow in &flows {
        if flow.value == 0.0 {
            continue;
        }
        let (mantissa, exponent) = discounted_term_parts(flow.value, flow.offset, rate, TinyTerms::Keep)
            .ok_or_else(|| invalid(name, "rate produces an invalid discount factor"))?;
        total.add_scaled(mantissa, exponent);
    }
    decimal(name, total.value())
}

/// A consolidated same-date payment for `XIRR`: its sign and log magnitude are kept separately
/// so a tiny payment is never rounded to zero when another date has a much larger payment.
struct XirrFlow {
    sign: f64,
    log_magnitude: f64,
    offset: f64,
}

fn xirr(ev: &Evaluator<'_>, name: &str, args: &[BoundExpr], ctx: &mut Context) -> Result<Scalar, EvalError> {
    let guess = match args.get(3) {
        Some(expr) => {
            let value = ev.eval(expr, ctx)?;
            if value.is_blank() { 0.1 } else { value.to_number().ok_or_else(|| invalid(name, "guess must be numeric"))? }
        }
        None => 0.1,
    };
    let flows = collect_cash_flows(ev, name, args, ctx)?;
    let anchor = flows.first().map(|flow| flow.date).unwrap_or(0.0);
    // Payments on the same date have the same discount factor, so sum them before solving: a
    // schedule whose same-date payments cancel must not look like a root at an arbitrary guess.
    // Each date sums in exponent buckets so opposing 1e308 payments cannot overflow while being
    // added, and a much smaller net payment survives their cancellation. A date whose net
    // payment actually cancels to zero is dropped; the others keep sign and log magnitude so
    // scaling the schedule can never round a nonzero payment away.
    let mut consolidated: Vec<(f64, ExponentSum)> = Vec::with_capacity(flows.len());
    let mut index: std::collections::HashMap<u64, usize> = std::collections::HashMap::with_capacity(flows.len());
    for flow in &flows {
        // `-0.0 == 0.0` and both are accepted dates, so normalize before hashing; this keeps the
        // merge rule identical to the linear scan it replaces without rescanning for every flow.
        let date = if flow.date == 0.0 { 0.0 } else { flow.date };
        let key = date.to_bits();
        match index.get(&key) {
            Some(&position) => consolidated[position].1.add(flow.value),
            None => {
                index.insert(key, consolidated.len());
                let mut sum = ExponentSum::new();
                sum.add(flow.value);
                consolidated.push((flow.date, sum));
            }
        }
    }
    let nets: Vec<XirrFlow> = consolidated
        .into_iter()
        .filter_map(|(date, sum)| {
            sum.normalized().map(|(mantissa, exponent)| XirrFlow {
                sign: mantissa.signum(),
                log_magnitude: mantissa.abs().ln() + f64::from(exponent) * std::f64::consts::LN_2,
                offset: (date - anchor) / 365.0,
            })
        })
        .collect();
    let has_positive = nets.iter().any(|flow| flow.sign > 0.0);
    let has_negative = nets.iter().any(|flow| flow.sign < 0.0);
    let solved = if has_positive && has_negative && guess > -1.0 && guess.is_finite() { solve_xirr(&nets, guess) } else { None };
    match solved {
        Some(rate) => decimal(name, rate),
        None => {
            if let Some(alternate) = args.get(4) {
                return ev.eval(alternate, ctx);
            }
            Err(invalid(name, "did not converge; cash flows need both positive and negative values"))
        }
    }
}

fn xirr_value(flows: &[XirrFlow], rate: f64) -> (f64, f64) {
    if rate <= -1.0 || !rate.is_finite() {
        return (f64::NAN, f64::NAN);
    }
    let log_growth = rate.ln_1p();
    let mut max_log = f64::NEG_INFINITY;
    for flow in flows {
        let log_magnitude = flow.log_magnitude - flow.offset * log_growth;
        if log_magnitude > max_log {
            max_log = log_magnitude;
        }
    }
    if max_log == f64::INFINITY || max_log.is_nan() {
        return (f64::NAN, f64::NAN);
    }
    if max_log == f64::NEG_INFINITY {
        return (0.0, 0.0);
    }
    let mut value = Sum::new();
    let mut derivative = Sum::new();
    let discount = 1.0 + rate;
    for flow in flows {
        let log_magnitude = flow.log_magnitude - flow.offset * log_growth;
        let term = (log_magnitude - max_log).exp().copysign(flow.sign);
        value.add(term);
        derivative.add(-flow.offset * term / discount);
    }
    (value.value(), derivative.value())
}

/// Whether `rate` is a root at the scale of the discounted terms that make up the residual.
fn xirr_is_solution(flows: &[XirrFlow], rate: f64) -> bool {
    if rate <= -1.0 || !rate.is_finite() {
        return false;
    }
    let log_growth = rate.ln_1p();
    let mut max_log = f64::NEG_INFINITY;
    for flow in flows {
        let log_magnitude = flow.log_magnitude - flow.offset * log_growth;
        if log_magnitude > max_log {
            max_log = log_magnitude;
        }
    }
    if !max_log.is_finite() {
        return false;
    }
    let mut residual = Sum::new();
    let mut magnitude = Sum::new();
    for flow in flows {
        let log_magnitude = flow.log_magnitude - flow.offset * log_growth;
        let term = (log_magnitude - max_log).exp();
        magnitude.add(term);
        residual.add(term.copysign(flow.sign));
    }
    let residual = residual.value();
    let magnitude = magnitude.value();
    residual.is_finite() && magnitude > 0.0 && residual.abs() <= 1e-9 * magnitude
}

fn solve_xirr(flows: &[XirrFlow], guess: f64) -> Option<f64> {
    let tolerance = 1e-12 * flows.len().max(1) as f64;
    let mut value = guess;
    for _ in 0..100 {
        if value <= -1.0 || !value.is_finite() {
            break;
        }
        let (f, df) = xirr_value(flows, value);
        if !f.is_finite() || !df.is_finite() {
            break;
        }
        if f.abs() < tolerance && xirr_is_solution(flows, value) {
            return Some(value);
        }
        if df == 0.0 {
            break;
        }
        let next = value - f / df;
        if !next.is_finite() {
            break;
        }
        if (next - value).abs() < 1e-14 {
            if xirr_is_solution(flows, next) {
                return Some(next);
            }
            // A stalled step that is not a root must not skip the bracketing fallback.
            break;
        }
        value = next;
    }
    // Newton can wander out of the domain or stall; bracket the root and bisect. The residual is
    // evaluated in log space, so the lower end can approach -1 without requiring a discount factor
    // or a discounted payment to fit in `f64`.
    let max_offset = flows.iter().map(|flow| flow.offset).fold(0.0, f64::max).max(1.0);
    // Start at the first representable rate above -1 so a root very close to the boundary
    // (e.g. `-1 + 2^-40`) is still bracketed; fall back to the finite-endpoint bound when the
    // residual cannot be evaluated at that rate.
    let mut lower = -1.0 + f64::EPSILON / 2.0;
    let mut lower_value = xirr_value(flows, lower).0;
    if !lower_value.is_finite() {
        lower = (-700.0 / max_offset).exp_m1().max(-1.0 + 1e-12);
        lower_value = xirr_value(flows, lower).0;
        if !lower_value.is_finite() {
            return None;
        }
    }
    if lower_value.abs() < tolerance && xirr_is_solution(flows, lower) {
        // A root exactly at the first representable rate above -1 (`-1 + 2^-53`) cannot be
        // reached by bisection, whose midpoint rounds below the endpoint, so accept it here
        // before stepping the bracket past it.
        return Some(lower);
    }
    let mut step = 1e-6;
    let mut upper = lower;
    let mut found = false;
    while upper < 1e9 {
        upper = (lower + step).min(1e9);
        let point_value = xirr_value(flows, upper).0;
        if point_value.is_finite() && point_value.signum() != lower_value.signum() {
            found = true;
            break;
        }
        lower = upper;
        lower_value = point_value;
        step *= 10.0;
    }
    if !found {
        return None;
    }
    for _ in 0..200 {
        let middle = (lower + upper) / 2.0;
        let middle_value = xirr_value(flows, middle).0;
        if !middle_value.is_finite() {
            return None;
        }
        if middle_value.abs() < tolerance && xirr_is_solution(flows, middle) {
            return Some(middle);
        }
        if middle_value.signum() == lower_value.signum() {
            lower = middle;
            lower_value = middle_value;
        } else {
            upper = middle;
        }
    }
    let candidate = (lower + upper) / 2.0;
    if xirr_is_solution(flows, candidate) { Some(candidate) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(clippy::disallowed_methods, reason = "unit scale check is never compiled for wasm")]
    fn exponent_sum_indexes_many_distinct_bins() {
        // 100,000 daily XNPV payments at rate 1e100 touch about 91,000 distinct exponent bins.
        // A linear scan over the existing bins is quadratic (billions of comparisons); an
        // indexed bucket structure keeps the inserts logarithmic.
        let mut sum = ExponentSum::new();
        let started = std::time::Instant::now();
        for exponent in 0..100_000 {
            sum.add_scaled(1.0, exponent);
        }
        let elapsed = started.elapsed();
        assert_eq!(sum.bins.len(), 100_000);
        assert!(elapsed < std::time::Duration::from_secs(2), "100,000 distinct bins took {elapsed:?}");
    }

    #[test]
    fn exponent_sum_preserves_small_bins_after_cancellation() {
        let mut sum = ExponentSum::new();
        sum.add_scaled(1.3552527156068805, 66);
        sum.add_scaled(-1.5625, 6);
        sum.add_scaled(-1.3552527156068805, 66);
        sum.add_scaled(1.5625, 7);
        assert_eq!(sum.value(), 100.0);
    }
}
