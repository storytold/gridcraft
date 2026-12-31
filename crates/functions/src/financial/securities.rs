use super::day_count::{
    basis_arg, coup_daybs, coup_days, coup_daysnc, coupons, date, date_in, day_count, freq_arg, shift_months, year_frac, year_length, ymd,
};
use super::{Arg, CellError, Ctx, DateSystem, R, Value, days_in_month, has, num, num_val, opt_bool};
use gridcraft_core::date::days_in_month_in;

// ---------------------------------------------------------------------------------------------
// Securities
// ---------------------------------------------------------------------------------------------

pub(super) fn accrint(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let sys = c.date_system();
    let (issue, first, settle, rate) = (date(a, 0)?, date(a, 1)?, date(a, 2)?, num(a, 3)?);
    let par = if has(a, 4) { num(a, 4)? } else { 1000.0 };
    let freq = freq_arg(a, 5)?;
    let basis = basis_arg(a, 6)?;
    // TRUE accrues from issue. FALSE accrues from the later of issue and the start of the coupon
    // period ending at first_interest, so it keeps the interest before the last coupon (#3955)
    // but drops any earlier stub. When settlement is before that start, FALSE returns the accrual
    // from settlement to that start with a minus sign (#4075); settlement on it accrues 0.
    let from_issue = opt_bool(a, 7, true)?;
    if issue >= settle || rate <= 0.0 || par <= 0.0 {
        return Err(CellError::Num);
    }
    let anchor = ymd(sys, first)?;
    let eom = anchor.2 == days_in_month(anchor.0, anchor.1);
    let step = (12.0 / freq) as i64;
    let cd = |j: i64| shift_months(sys, anchor, j * step, eom);
    // A coupon before the date system's first day has no serial, so `cd` fails for it. Such a
    // coupon is earlier than every date and only bounds the first period, so it is not an error.
    let pre_epoch = |j: i64| j < 0 && cd(j).is_err();
    // Coupon index of the period containing a date: cd(j) <= date < cd(j+1).
    let index_of = |d: f64| -> R<i64> {
        let mut j = (((d - first) / 365.25 * freq).floor() as i64).clamp(-200_000, 200_000);
        let mut guard = 0;
        while !pre_epoch(j) && cd(j)? > d {
            j -= 1;
            guard += 1;
            if guard > 400_000 {
                return Err(CellError::Num);
            }
        }
        while pre_epoch(j + 1) || cd(j + 1)? <= d {
            j += 1;
            guard += 1;
            if guard > 400_000 {
                return Err(CellError::Num);
            }
        }
        Ok(j)
    };
    let start = if from_issue { issue } else { cd(-1).map_or(issue, |p| issue.max(p)) };
    // Coupon periods accrued between two dates, each as a fraction of its period.
    let accrued = |lo: f64, hi: f64| -> R<f64> {
        let mut j = index_of(lo)?;
        let mut sum = 0.0;
        let mut guard = 0;
        loop {
            let p0 = if pre_epoch(j) { f64::NEG_INFINITY } else { cd(j)? };
            if p0 >= hi {
                break;
            }
            let p1 = cd(j + 1)?;
            let from = p0.max(lo);
            let to = p1.min(hi);
            if to > from {
                let nl = match basis {
                    // Days in the period; a period starting before the epoch is measured on the calendar.
                    1 if p0.is_finite() => p1 - p0,
                    1 => {
                        let at = |k: i64| {
                            let t = anchor.0 as i64 * 12 + (anchor.1 as i64 - 1) + k * step;
                            (t.div_euclid(12) as i32, (t.rem_euclid(12) + 1) as u32)
                        };
                        let (y1, m1) = at(j + 1);
                        let d1 = if eom { days_in_month(y1, m1) } else { anchor.2.min(days_in_month(y1, m1)) };
                        let (y0, m0) = at(j);
                        let d0 = if eom { days_in_month(y0, m0) } else { anchor.2.min(days_in_month(y0, m0)) };
                        let mut days = d1 as f64 - d0 as f64;
                        let t0 = y0 as i64 * 12 + (m0 as i64 - 1);
                        for t in t0..t0 + step {
                            days += days_in_month_in(sys, t.div_euclid(12) as i32, (t.rem_euclid(12) + 1) as u32) as f64;
                        }
                        days
                    }
                    3 => 365.0 / freq,
                    _ => 360.0 / freq,
                };
                sum += day_count(sys, from, to, basis)? / nl;
            }
            j += 1;
            guard += 1;
            if guard > 100_000 {
                return Err(CellError::Num);
            }
        }
        Ok(sum)
    };
    // Settlement before that start (FALSE only) takes the accrual from settlement to the start back.
    let sum = if start > settle { -accrued(settle, start)? } else { accrued(start, settle)? };
    num_val(par * rate / freq * sum)
}

pub(super) fn accrintm(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (issue, settle, rate) = (date(a, 0)?, date(a, 1)?, num(a, 2)?);
    let par = if has(a, 3) { num(a, 3)? } else { 1000.0 };
    let basis = basis_arg(a, 4)?;
    // Excel accepts equal (whole-day) dates and accrues nothing; only issue after settlement is #NUM!.
    if issue > settle || rate <= 0.0 || par <= 0.0 {
        return Err(CellError::Num);
    }
    let frac = year_frac(c.date_system(), issue, settle, basis)?;
    let accrued = par * rate * frac;
    // par * rate can overflow even when a sub-year fraction brings the accrual back in range
    // (#4097); scale the rate first then. Finite results keep the original evaluation order.
    num_val(if accrued.is_finite() { accrued } else { par * (rate * frac) })
}

/// settlement, maturity, value, value, [basis] for discount securities. The basis is checked
/// first, and an omitted required argument (`DISC(,m,…)`) is `#N/A` rather than zero, as in Excel.
fn disc_args(a: &[Arg], sys: DateSystem) -> R<(f64, f64, f64, f64, u32)> {
    let b = basis_arg(a, 4)?;
    if (0..4).any(|i| !has(a, i)) {
        return Err(CellError::NA);
    }
    let (s, m, x, y) = (date_in(a, 0, sys)?, date_in(a, 1, sys)?, num(a, 2)?, num(a, 3)?);
    if s >= m || x <= 0.0 || y <= 0.0 {
        return Err(CellError::Num);
    }
    Ok((s, m, x, y, b))
}

pub(super) fn disc(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (s, m, pr, red, b) = disc_args(a, c.date_system())?;
    num_val((1.0 - pr / red) / year_frac(c.date_system(), s, m, b)?)
}

pub(super) fn pricedisc(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (s, m, d, red, b) = disc_args(a, c.date_system())?;
    num_val(red - d * red * year_frac(c.date_system(), s, m, b)?)
}

pub(super) fn yielddisc(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (s, m, pr, red, b) = disc_args(a, c.date_system())?;
    num_val((red / pr - 1.0) / year_frac(c.date_system(), s, m, b)?)
}

pub(super) fn intrate(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (s, m, inv, red, b) = disc_args(a, c.date_system())?;
    num_val((red - inv) / inv / year_frac(c.date_system(), s, m, b)?)
}

pub(super) fn received(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (s, m, inv, d, b) = disc_args(a, c.date_system())?;
    let sys = c.date_system();
    // Multiply before dividing: 1 - d * (days / year) can round a zero or negative
    // denominator up to a tiny positive one (#4085). Rounding is monotonic, so a
    // denominator that is not positive always has d * days >= year.
    let (discounted, year) = (d * day_count(sys, s, m, b)?, year_length(sys, s, m, b)?);
    if discounted >= year {
        return Err(CellError::Num);
    }
    num_val(inv / ((year - discounted) / year))
}

fn tbill_args(a: &[Arg], sys: DateSystem) -> R<(f64, f64)> {
    let (s, m, x) = (date(a, 0)?, date(a, 1)?, num(a, 2)?);
    if s >= m || x <= 0.0 {
        return Err(CellError::Num);
    }
    // At most one year after settlement.
    let (y, mo, d) = ymd(sys, s)?;
    let limit = shift_months(sys, (y, mo, d), 12, false)?;
    if m > limit {
        return Err(CellError::Num);
    }
    Ok((m - s, x))
}

pub(super) fn tbillprice(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (dsm, d) = tbill_args(a, c.date_system())?;
    let p = 100.0 * (1.0 - d * dsm / 360.0);
    // Excel returns 0 at the exact zero-price boundary (`discount * DSM == 360`), not #NUM!.
    if p < 0.0 {
        return Err(CellError::Num);
    }
    num_val(p)
}

pub(super) fn tbillyield(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (dsm, pr) = tbill_args(a, c.date_system())?;
    num_val((100.0 - pr) / pr * 360.0 / dsm)
}

pub(super) fn tbilleq(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (dsm, d) = tbill_args(a, c.date_system())?;
    // At the exact zero-price boundary (`discount * DSM == 360`) Excel returns 0, not #NUM! (#4079).
    if dsm <= 182.0 && d * dsm == 360.0 {
        return num_val(0.0);
    }
    // A discount that leaves no positive price has no equivalent yield, on either branch.
    let price = 100.0 * (1.0 - d * dsm / 360.0);
    if price <= 0.0 {
        return Err(CellError::Num);
    }
    if dsm <= 182.0 {
        return num_val(365.0 * d / (360.0 - d * dsm));
    }
    let year_days = if dsm > 365.0 { 366.0 } else { 365.0 };
    let t = dsm / year_days;
    let disc = t * t - (2.0 * t - 1.0) * (1.0 - 100.0 / price);
    if disc < 0.0 {
        return Err(CellError::Num);
    }
    num_val((-t + disc.sqrt()) / (t - 0.5))
}

/// settlement, maturity, issue, rate, value, [basis].
fn mat_terms(a: &[Arg], sys: DateSystem) -> R<(f64, f64, f64, f64, f64)> {
    let (s, m, issue, rate, x, b) = (date(a, 0)?, date(a, 1)?, date(a, 2)?, num(a, 3)?, num(a, 4)?, basis_arg(a, 5)?);
    if s >= m || issue >= s || rate < 0.0 || x < 0.0 {
        return Err(CellError::Num);
    }
    let dim = year_frac(sys, issue, m, b)?;
    let ai = year_frac(sys, issue, s, b)?;
    // US 30/360 is not additive (Jan 30 to Jan 31 counts zero days on its own), so the
    // settlement-to-maturity interval is the issue-to-maturity count less issue-to-settlement.
    let dsm = if b == 0 { (day_count(sys, issue, m, b)? - day_count(sys, issue, s, b)?) / 360.0 } else { year_frac(sys, s, m, b)? };
    Ok((dim, dsm, ai, rate, x))
}

pub(super) fn pricemat(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (dim, dsm, ai, rate, yld) = mat_terms(a, c.date_system())?;
    let den = 1.0 + dsm * yld;
    let direct = (100.0 + dim * rate * 100.0) / den - ai * rate * 100.0;
    if direct.is_finite() {
        return num_val(direct);
    }
    // A huge coupon can overflow the undiscounted redemption 100 + dim * rate * 100 even though
    // the discounted price fits (#4095). Discount first (den >= 1), then factor out the rate.
    num_val(100.0 / den + rate * (100.0 * (dim / den) - 100.0 * ai))
}

pub(super) fn yieldmat(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (dim, dsm, ai, rate, pr) = mat_terms(a, c.date_system())?;
    if pr <= 0.0 {
        return Err(CellError::Num);
    }
    // Distinct dates can still have zero 30/360 days left (Jan 30 to Jan 31
    // under basis 4). Excel returns a zero yield there instead of dividing
    // by zero (#4094).
    if dsm == 0.0 {
        return num_val(0.0);
    }
    let base = pr / 100.0 + ai * rate;
    let direct = ((1.0 + dim * rate) - base) / base / dsm;
    if direct.is_finite() {
        return num_val(direct);
    }
    // Extreme inputs can overflow an intermediate while the yield itself fits (#4099): a huge
    // coupon overflows 1 + dim * rate, and a tiny price overflows the return ratio before the
    // remaining term scales it down. Normalise by the coupon rate and divide by the term first.
    let k = rate.max(1.0);
    let base_k = pr / 100.0 / k + ai * (rate / k);
    let gain_k = (1.0 / k + dim * (rate / k)) - base_k;
    let scaled = gain_k / base_k / dsm;
    num_val(if scaled.is_finite() { scaled } else { gain_k / dsm / base_k })
}

struct Bond {
    n: f64,
    e: f64,
    a: f64,
    dsc: f64,
    freq: f64,
}

fn bond(sys: DateSystem, settle: f64, mat: f64, freq: f64, basis: u32) -> R<Bond> {
    let c = coupons(sys, settle, mat, freq)?;
    let e = coup_days(&c, freq, basis);
    let a = coup_daybs(sys, &c, settle, basis)?;
    // The days left are the rest of the period, so A + DSC = E on every basis (#4053). Late in a
    // period with more actual days than E none are left; the yield of the last period divides by
    // them, so there the actual days are counted.
    let dsc = if c.num == 1.0 && a >= e { coup_daysnc(sys, &c, settle, freq, basis)? } else { e - a };
    if e <= 0.0 {
        return Err(CellError::Num);
    }
    Ok(Bond { n: c.num, e, a, dsc, freq })
}

fn bond_price(b: &Bond, rate: f64, yld: f64, red: f64) -> f64 {
    let f = b.freq;
    let coupon = 100.0 * rate / f;
    let accrued = coupon * b.a / b.e;
    if b.n == 1.0 {
        return (red + coupon) / (1.0 + b.dsc / b.e * yld / f) - accrued;
    }
    let base = 1.0 + yld / f;
    let frac = b.dsc / b.e;
    let mut sum = red / base.powf(b.n - 1.0 + frac);
    let mut k = 1.0;
    while k <= b.n {
        sum += coupon / base.powf(k - 1.0 + frac);
        k += 1.0;
    }
    sum - accrued
}

/// Whether a Newton solve for a yield, the method Microsoft documents for YIELD (up to 100
/// iterations on the price formula), fails to reach the root of `g` (price at a yield minus
/// the target price). Price is convex and falling in the yield, so for a negative root the
/// first step from 0 can overshoot to a yield of `-freq` or below, where `1 + yld / freq <= 0`
/// and the price is undefined, or land so close to it that the next step cannot be taken.
/// Excel returns #NUM! there although a root exists (#4076). Callers keep their own root.
/// A step whose slope is not finite counts as a failure: the division yields no movement, and
/// the convergence test would otherwise accept the yield it started from.
fn newton_fails(g: impl Fn(f64) -> f64, freq: f64) -> bool {
    let h = 1e-6;
    let mut y = 0.0;
    for _ in 0..100 {
        let slope = (g(y + h) - g(y - h)) / (2.0 * h);
        // A price at the edge of the domain can overflow one side of the difference to infinity,
        // leaving the step a no-op that the convergence test below would read as success.
        if !slope.is_finite() {
            return true;
        }
        let next = y - g(y) / slope;
        // NaN fails the comparison too.
        if !(next > -freq && next.is_finite()) {
            return true;
        }
        if (next - y).abs() < 1e-10 {
            return false;
        }
        y = next;
    }
    true
}

pub(super) fn price(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (s, m, rate, yld, red) = (date(a, 0)?, date(a, 1)?, num(a, 2)?, num(a, 3)?, num(a, 4)?);
    let (f, basis) = (freq_arg(a, 5)?, basis_arg(a, 6)?);
    if rate < 0.0 || yld < 0.0 || red <= 0.0 {
        return Err(CellError::Num);
    }
    let b = bond(c.date_system(), s, m, f, basis)?;
    num_val(bond_price(&b, rate, yld, red))
}

pub(super) fn yield_(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (s, m, rate, pr, red) = (date(a, 0)?, date(a, 1)?, num(a, 2)?, num(a, 3)?, num(a, 4)?);
    let (f, basis) = (freq_arg(a, 5)?, basis_arg(a, 6)?);
    if rate < 0.0 || pr <= 0.0 || red <= 0.0 {
        return Err(CellError::Num);
    }
    let b = bond(c.date_system(), s, m, f, basis)?;
    if b.n == 1.0 {
        let base = pr / 100.0 + b.a / b.e * rate / f;
        return num_val(((red / 100.0 + rate / f) - base) / base * f * b.e / b.dsc);
    }
    // Price is decreasing in yield: bisect on [0, hi].
    let g = |y: f64| bond_price(&b, rate, y, red) - pr;
    let (mut lo, mut hi) = (-0.999_999 * f, 1.0);
    let mut guard = 0;
    while g(hi) > 0.0 && guard < 60 {
        hi *= 2.0;
        guard += 1;
    }
    if !(g(lo) >= 0.0 && g(hi) <= 0.0) {
        return Err(CellError::Num);
    }
    if g(0.0) < 0.0 && newton_fails(g, f) {
        return Err(CellError::Num);
    }
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if g(mid) > 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    num_val(0.5 * (lo + hi))
}

fn duration_calc(a: &[Arg], sys: DateSystem) -> R<(f64, f64, f64)> {
    let (s, m, coupon, yld) = (date(a, 0)?, date(a, 1)?, num(a, 2)?, num(a, 3)?);
    let (f, basis) = (freq_arg(a, 4)?, basis_arg(a, 5)?);
    if coupon < 0.0 || yld < 0.0 {
        return Err(CellError::Num);
    }
    let b = bond(sys, s, m, f, basis)?;
    let c = coupon * 100.0 / f;
    let y = 1.0 + yld / f;
    let frac = b.dsc / b.e;
    let (mut wsum, mut psum) = (0.0, 0.0);
    let mut k = 1.0;
    while k <= b.n {
        let t = k - 1.0 + frac;
        let cf = if k == b.n { c + 100.0 } else { c };
        let pv = cf / y.powf(t);
        wsum += t * pv;
        psum += pv;
        k += 1.0;
    }
    if psum == 0.0 {
        return Err(CellError::Num);
    }
    Ok((wsum / psum / f, yld, f))
}

pub(super) fn duration(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    num_val(duration_calc(a, c.date_system())?.0)
}

pub(super) fn mduration(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (d, y, f) = duration_calc(a, c.date_system())?;
    num_val(d / (1.0 + y / f))
}

// ---------------------------------------------------------------------------------------------
// Odd first and last coupon periods
// ---------------------------------------------------------------------------------------------
//
// An odd period is split into quasi-coupon periods: the regular coupon periods the security
// would have had, counted back from the first coupon (ODDF*) or forward from the last interest
// date (ODDL*). For quasi-period i, NL is its normal length, DC the days of it inside the odd
// period, A the accrued days of it before settlement and DSC the days of it from settlement on.

/// Most quasi-coupon periods an odd period may span (the date range allows ~32,400 quarters).
const MAX_QUASI: i64 = 40_000;

/// Normal length of the coupon period `[start, end]` under a basis (COUPDAYS semantics).
fn normal_length(start: f64, end: f64, freq: f64, basis: u32) -> f64 {
    match basis {
        1 => end - start,
        3 => 365.0 / freq,
        _ => 360.0 / freq,
    }
}

/// Days of `[from, to]` under a basis, or 0 when the span is empty.
fn span(sys: DateSystem, from: f64, to: f64, basis: u32) -> R<f64> {
    if to > from { day_count(sys, from, to, basis) } else { Ok(0.0) }
}

/// The odd-first-period terms that ODDFPRICE and ODDFYIELD share.
struct OddFirst {
    /// Coupons after the first coupon up to maturity.
    n: f64,
    /// Whole quasi-coupon periods between settlement and the first coupon.
    nq: f64,
    /// DSC / NL of the quasi-period holding settlement.
    frac: f64,
    /// Σ DCi / NLi over the odd period.
    dc: f64,
    /// Σ Ai / NLi over the odd period.
    acc: f64,
    freq: f64,
}

fn odd_first(sys: DateSystem, settle: f64, mat: f64, issue: f64, first: f64, freq: f64, basis: u32) -> R<OddFirst> {
    if !(mat > first && first > settle && settle > issue) {
        return Err(CellError::Num);
    }
    let anchor = ymd(sys, first)?;
    let eom = anchor.2 == days_in_month(anchor.0, anchor.1);
    let step = (12.0 / freq) as i64;
    let quasi = |k: i64| shift_months(sys, anchor, -k * step, eom);
    let (mut dc, mut acc) = (0.0, 0.0);
    let (mut nq, mut frac) = (None, 0.0);
    // Walk back from the first coupon: period k runs from quasi(k + 1) to quasi(k).
    let mut k = 0;
    loop {
        if k >= MAX_QUASI {
            return Err(CellError::Num);
        }
        let (end, start) = (quasi(k)?, quasi(k + 1)?);
        let nl = normal_length(start, end, freq, basis);
        if nl <= 0.0 {
            return Err(CellError::Num);
        }
        let from = start.max(issue);
        // Under actual/360 and actual/365 Excel counts a whole quasi-coupon period after the
        // one holding the issue date as NL days, i.e. exactly one period (#3959).
        let days = if start > issue && matches!(basis, 2 | 3) { nl } else { span(sys, from, end, basis)? };
        dc += days / nl;
        acc += span(sys, from, settle.min(end), basis)? / nl;
        if start <= settle && settle < end {
            nq = Some(k as f64);
            frac = span(sys, settle, end, basis)? / nl;
        }
        if start <= issue {
            break;
        }
        k += 1;
    }
    let nq = nq.ok_or(CellError::Num)?;
    let n = coupons(sys, first, mat, freq)?.num;
    Ok(OddFirst { n, nq, frac, dc, acc, freq })
}

fn odd_first_price(t: &OddFirst, rate: f64, yld: f64, red: f64) -> f64 {
    let coupon = 100.0 * rate / t.freq;
    let base = 1.0 + yld / t.freq;
    let lead = t.nq + t.frac;
    let mut p = red / base.powf(t.n + lead) + coupon * t.dc / base.powf(lead);
    let mut k = 1.0;
    while k <= t.n {
        p += coupon / base.powf(k + lead);
        k += 1.0;
    }
    p - coupon * t.acc
}

/// settlement, maturity, issue, first_coupon, rate, yld/pr, redemption, frequency, [basis].
fn odd_first_args(a: &[Arg], sys: DateSystem) -> R<(OddFirst, f64, f64, f64)> {
    let (s, m, issue, first) = (date(a, 0)?, date(a, 1)?, date(a, 2)?, date(a, 3)?);
    let (rate, x, red) = (num(a, 4)?, num(a, 5)?, num(a, 6)?);
    let (f, basis) = (freq_arg(a, 7)?, basis_arg(a, 8)?);
    if rate < 0.0 || red <= 0.0 {
        return Err(CellError::Num);
    }
    Ok((odd_first(sys, s, m, issue, first, f, basis)?, rate, x, red))
}

pub(super) fn oddfprice(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (t, rate, yld, red) = odd_first_args(a, c.date_system())?;
    if yld < 0.0 {
        return Err(CellError::Num);
    }
    num_val(odd_first_price(&t, rate, yld, red))
}

pub(super) fn oddfyield(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let (t, rate, pr, red) = odd_first_args(a, c.date_system())?;
    if pr <= 0.0 {
        return Err(CellError::Num);
    }
    // The price falls as the yield rises: bracket the root, then bisect.
    let g = |y: f64| odd_first_price(&t, rate, y, red) - pr;
    let (mut lo, mut hi) = (-0.999_999 * t.freq, 1.0);
    let mut guard = 0;
    while g(hi) > 0.0 && guard < 60 {
        hi *= 2.0;
        guard += 1;
    }
    // NaN fails both comparisons.
    if !(g(lo) >= 0.0 && g(hi) <= 0.0) {
        return Err(CellError::Num);
    }
    if g(0.0) < 0.0 && newton_fails(g, t.freq) {
        return Err(CellError::Num);
    }
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if g(mid) > 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    num_val(0.5 * (lo + hi))
}

/// Σ DCi/NLi, Σ Ai/NLi and Σ DSCi/NLi over an odd last period.
fn odd_last(sys: DateSystem, settle: f64, mat: f64, last: f64, freq: f64, basis: u32) -> R<(f64, f64, f64)> {
    if !(mat > settle && settle > last) {
        return Err(CellError::Num);
    }
    // Excel needs the maturity-anchored coupon date on or before last_interest: a last_interest
    // in 1900 ahead of that year's maturity anniversary has none on or after 1900-01-01 (#4074).
    // Only the 1900 system was observed; in the 1904 system the backward probe can reach a year
    // the calendar cannot represent, so that system keeps the walk-forward behaviour.
    if sys == DateSystem::D1900 {
        coupons(sys, last, mat, freq)?;
    }
    let anchor = ymd(sys, last)?;
    let eom = anchor.2 == days_in_month(anchor.0, anchor.1);
    let step = (12.0 / freq) as i64;
    let (mut dc, mut acc, mut dsc) = (0.0, 0.0, 0.0);
    // Walk forward from the last interest date: period k runs from quasi(k - 1) to quasi(k).
    let mut start = last;
    let mut k = 1;
    loop {
        if k > MAX_QUASI {
            return Err(CellError::Num);
        }
        let end = shift_months(sys, anchor, k * step, eom)?;
        // Excel measures an odd last period's quasi-coupon periods by their actual length under
        // every actual-day basis, not 360/frequency or 365/frequency (#3959).
        let nl = if matches!(basis, 2 | 3) { end - start } else { normal_length(start, end, freq, basis) };
        if nl <= 0.0 {
            return Err(CellError::Num);
        }
        let stop = end.min(mat);
        dc += span(sys, start, stop, basis)? / nl;
        acc += span(sys, start, settle.min(stop), basis)? / nl;
        dsc += span(sys, settle.max(start), stop, basis)? / nl;
        if end >= mat {
            break;
        }
        start = end;
        k += 1;
    }
    Ok((dc, acc, dsc))
}

/// settlement, maturity, last_interest, rate, yld/pr, redemption, frequency, [basis].
/// `((dc, acc, dsc), rate, yield-or-price, redemption, frequency)` of an odd-last-period call.
type OddLastArgs = ((f64, f64, f64), f64, f64, f64, f64);

fn odd_last_args(a: &[Arg], sys: DateSystem) -> R<OddLastArgs> {
    let (s, m, last) = (date(a, 0)?, date(a, 1)?, date(a, 2)?);
    let (rate, x, red) = (num(a, 3)?, num(a, 4)?, num(a, 5)?);
    let (f, basis) = (freq_arg(a, 6)?, basis_arg(a, 7)?);
    if rate < 0.0 || red <= 0.0 {
        return Err(CellError::Num);
    }
    Ok((odd_last(sys, s, m, last, f, basis)?, rate, x, red, f))
}

pub(super) fn oddlprice(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let ((dc, acc, dsc), rate, yld, red, f) = odd_last_args(a, c.date_system())?;
    if yld < 0.0 {
        return Err(CellError::Num);
    }
    let coupon = 100.0 * rate / f;
    num_val((red + dc * coupon) / (1.0 + dsc * yld / f) - acc * coupon)
}

pub(super) fn oddlyield(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    let ((dc, acc, dsc), rate, pr, red, f) = odd_last_args(a, c.date_system())?;
    if pr <= 0.0 {
        return Err(CellError::Num);
    }
    let coupon = 100.0 * rate / f;
    let paid = pr + acc * coupon;
    if paid <= 0.0 || dsc <= 0.0 {
        return Err(CellError::Num);
    }
    num_val((red + dc * coupon - paid) / paid * f / dsc)
}
