use super::{
    Arg, CellError, Ctx, DateSystem, R, Value, datetime_from_serial, days_in_month, is_leap, max_serial, num, num_val, opt_num, serial_from_ymd,
};

// ---------------------------------------------------------------------------------------------
// Dates and day counts
// ---------------------------------------------------------------------------------------------

pub(super) fn date(a: &[Arg], i: usize) -> R<f64> {
    let d = num(a, i)?.trunc();
    if !(0.0..=2_958_465.0).contains(&d) {
        return Err(CellError::Num);
    }
    Ok(d)
}

pub(super) fn ymd(sys: DateSystem, s: f64) -> R<(i32, u32, u32)> {
    let dt = datetime_from_serial(sys, s.trunc()).ok_or(CellError::Num)?;
    Ok((dt.year, dt.month, dt.day.max(1)))
}

fn serial(sys: DateSystem, y: i32, m: u32, d: u32) -> R<f64> {
    serial_from_ymd(sys, y as i64, m as i64, d as i64).ok_or(CellError::Num)
}

pub(super) fn basis_arg(a: &[Arg], i: usize) -> R<u32> {
    let raw = opt_num(a, i, 0.0)?;
    // Excel rejects any negative basis before truncation: -0.9 would truncate to -0.0 and slip through.
    if raw < 0.0 {
        return Err(CellError::Num);
    }
    let b = raw.trunc();
    if !(0.0..=4.0).contains(&b) {
        return Err(CellError::Num);
    }
    Ok(b as u32)
}

pub(super) fn freq_arg(a: &[Arg], i: usize) -> R<f64> {
    let f = num(a, i)?.trunc();
    if f != 1.0 && f != 2.0 && f != 4.0 {
        return Err(CellError::Num);
    }
    Ok(f)
}

/// 30/360 day count (US/NASD when `us`, European otherwise).
fn days360(sys: DateSystem, s1: f64, s2: f64, us: bool) -> R<f64> {
    Ok(days360_ymd(ymd(sys, s1)?, ymd(sys, s2)?, us))
}

/// [`days360`] of two calendar dates.
fn days360_ymd((y1, m1, mut d1): (i32, u32, u32), (y2, m2, mut d2): (i32, u32, u32), us: bool) -> f64 {
    if us {
        let feb_end1 = m1 == 2 && d1 >= days_in_month(y1, 2);
        let feb_end2 = m2 == 2 && d2 >= days_in_month(y2, 2);
        if feb_end1 && feb_end2 {
            d2 = 30;
        }
        if feb_end1 {
            d1 = 30;
        }
        if d2 == 31 && d1 >= 30 {
            d2 = 30;
        }
        if d1 == 31 {
            d1 = 30;
        }
    } else {
        d1 = d1.min(30);
        d2 = d2.min(30);
    }
    (y2 - y1) as f64 * 360.0 + (m2 as f64 - m1 as f64) * 30.0 + (d2 as f64 - d1 as f64)
}

/// Days between two dates under a basis.
pub(super) fn day_count(sys: DateSystem, s1: f64, s2: f64, basis: u32) -> R<f64> {
    match basis {
        0 => days360(sys, s1, s2, true),
        4 => days360(sys, s1, s2, false),
        _ => Ok(s2 - s1),
    }
}

/// Year fraction between two dates under a basis (YEARFRAC semantics).
pub(super) fn year_frac(sys: DateSystem, s1: f64, s2: f64, basis: u32) -> R<f64> {
    let (s1, s2) = if s1 <= s2 { (s1, s2) } else { (s2, s1) };
    match basis {
        0 => Ok(days360(sys, s1, s2, true)? / 360.0),
        2 => Ok((s2 - s1) / 360.0),
        3 => Ok((s2 - s1) / 365.0),
        4 => Ok(days360(sys, s1, s2, false)? / 360.0),
        _ => {
            let (y1, m1, d1) = ymd(sys, s1)?;
            let (y2, m2, d2) = ymd(sys, s2)?;
            let days = s2 - s1;
            if y1 == y2 {
                return Ok(days / if is_leap(y1) { 366.0 } else { 365.0 });
            }
            let within_year = y2 == y1 + 1 && (m2 < m1 || (m2 == m1 && d2 <= d1));
            if within_year {
                let feb29_1 = is_leap(y1) && (m1 < 2 || (m1 == 2 && d1 <= 29));
                let feb29_2 = is_leap(y2) && (m2 > 2 || (m2 == 2 && d2 == 29));
                let denom = if feb29_1 || feb29_2 { 366.0 } else { 365.0 };
                return Ok(days / denom);
            }
            let start = serial(sys, y1, 1, 1)?;
            let end = serial(sys, y2 + 1, 1, 1).unwrap_or(max_serial(sys) as f64 + 1.0);
            let avg = (end - start) / (y2 - y1 + 1) as f64;
            Ok(days / avg)
        }
    }
}

/// Days in a year for discount securities.
pub(super) fn year_basis(sys: DateSystem, basis: u32, s: f64) -> R<f64> {
    Ok(match basis {
        0 | 2 | 4 => 360.0,
        3 => 365.0,
        _ => {
            if is_leap(ymd(sys, s)?.0) {
                366.0
            } else {
                365.0
            }
        }
    })
}

/// Date `months` months before/after an anchor date, keeping end-of-month alignment.
pub(super) fn shift_months(sys: DateSystem, anchor: (i32, u32, u32), months: i64, eom: bool) -> R<f64> {
    let (y, m, d) = anchor;
    let total = y as i64 * 12 + (m as i64 - 1) + months;
    let ny = total.div_euclid(12);
    let nm = (total.rem_euclid(12) + 1) as u32;
    if !(1900..=9999).contains(&ny) {
        return Err(CellError::Num);
    }
    let dim = days_in_month(ny as i32, nm);
    let nd = if eom { dim } else { d.min(dim) };
    serial(sys, ny as i32, nm, nd)
}

pub(super) struct Coupon {
    pcd: f64,
    ncd: f64,
    pub(super) num: f64,
}

pub(super) fn coupons(sys: DateSystem, settle: f64, mat: f64, freq: f64) -> R<Coupon> {
    coupon_schedule(sys, settle, mat, freq, false)
}

/// The coupon period around `settle`. With `day_zero` and a settlement from serial 1, a coupon
/// date of 31 December 1899 in the 1900 date system is serial 0 (the day before serial 1) instead
/// of an error; settlement 0 is not covered and stays an error. Observed in Excel
/// for COUPDAYBS, COUPDAYS, COUPDAYSNC, COUPNCD and COUPPCD: `COUPPCD(1,DATE(2025,6,30),2,0)` is 0
/// and `COUPDAYBS(1,DATE(2025,6,30),2,0)` is 1, while COUPNUM of the same arguments is #NUM!.
fn coupon_schedule(sys: DateSystem, settle: f64, mat: f64, freq: f64, day_zero: bool) -> R<Coupon> {
    if settle >= mat {
        return Err(CellError::Num);
    }
    let anchor = ymd(sys, mat)?;
    let eom = anchor.2 == days_in_month(anchor.0, anchor.1);
    let step = (12.0 / freq) as i64;
    let back = |k: i64| match shift_months(sys, anchor, -k * step, eom) {
        Err(_) if day_zero && sys == DateSystem::D1900 && settle >= 1.0 && is_1899_12_31(anchor, -k * step, eom) => Ok(0.0),
        r => r,
    };
    // Estimate the count from the span, then adjust.
    let mut k = (((mat - settle) / 365.25 * freq).floor() as i64).max(1);
    while k > 1 && back(k - 1)? <= settle {
        k -= 1;
    }
    let mut guard = 0;
    while back(k)? > settle {
        k += 1;
        guard += 1;
        if guard > 100_000 {
            return Err(CellError::Num);
        }
    }
    Ok(Coupon { pcd: back(k)?, ncd: back(k - 1)?, num: k as f64 })
}

/// Whether [`shift_months`] of these arguments falls on 31 December 1899.
fn is_1899_12_31(anchor: (i32, u32, u32), months: i64, eom: bool) -> bool {
    let (y, m, d) = anchor;
    let total = y as i64 * 12 + (m as i64 - 1) + months;
    total == 1899 * 12 + 11 && (eom || d >= 31)
}

pub(super) fn coup_days(c: &Coupon, freq: f64, basis: u32) -> f64 {
    match basis {
        1 => c.ncd - c.pcd,
        3 => 365.0 / freq,
        _ => 360.0 / freq,
    }
}

pub(super) fn coup_daybs(sys: DateSystem, c: &Coupon, settle: f64, basis: u32) -> R<f64> {
    if sys == DateSystem::D1900 && c.pcd == 0.0 {
        // A previous coupon date of serial 0 ([`coupon_schedule`]) is 31 December 1899, but
        // [`ymd`] reads it as 1900-01-01. 30/360 counts from the 31st, so settlement on
        // 31 January 1900 is 30 days after it, not 31.
        return match basis {
            0 | 4 => Ok(days360_ymd((1899, 12, 31), ymd(sys, settle)?, basis == 0)),
            _ => Ok(settle),
        };
    }
    day_count(sys, c.pcd, settle, basis)
}

pub(super) fn coup_daysnc(sys: DateSystem, c: &Coupon, settle: f64, freq: f64, basis: u32) -> R<f64> {
    match basis {
        0 | 4 => Ok(coup_days(c, freq, basis) - coup_daybs(sys, c, settle, basis)?),
        _ => Ok(c.ncd - settle),
    }
}

/// settlement, maturity, frequency, basis at positions 0..=3 for the COUP* functions;
/// `day_zero` as in [`coupon_schedule`].
fn coup_args(a: &[Arg], sys: DateSystem, day_zero: bool) -> R<(f64, f64, f64, u32, Coupon)> {
    let (s, m, f, b) = (date(a, 0)?, date(a, 1)?, freq_arg(a, 2)?, basis_arg(a, 3)?);
    let c = coupon_schedule(sys, s, m, f, day_zero)?;
    Ok((s, m, f, b, c))
}

pub(super) fn coupdaybs(a: &[Arg], cx: &mut dyn Ctx) -> R<Value> {
    let (s, _, _, b, c) = coup_args(a, cx.date_system(), true)?;
    num_val(coup_daybs(cx.date_system(), &c, s, b)?)
}

pub(super) fn coupdays(a: &[Arg], cx: &mut dyn Ctx) -> R<Value> {
    let (_, _, f, b, c) = coup_args(a, cx.date_system(), true)?;
    num_val(coup_days(&c, f, b))
}

pub(super) fn coupdaysnc(a: &[Arg], cx: &mut dyn Ctx) -> R<Value> {
    let (s, _, f, b, c) = coup_args(a, cx.date_system(), true)?;
    num_val(coup_daysnc(cx.date_system(), &c, s, f, b)?)
}

pub(super) fn coupncd(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    num_val(coup_args(a, c.date_system(), true)?.4.ncd)
}

pub(super) fn couppcd(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    num_val(coup_args(a, c.date_system(), true)?.4.pcd)
}

pub(super) fn coupnum(a: &[Arg], c: &mut dyn Ctx) -> R<Value> {
    num_val(coup_args(a, c.date_system(), false)?.4.num)
}
