use crate::Arg;
use crate::util::testutil::*;
use gridcraft_core::{CellError, DateSystem, Value, date::serial_from_ymd};

fn d(y: i64, m: i64, dd: i64) -> Arg {
    n(serial_from_ymd(DateSystem::D1900, y, m, dd).unwrap())
}

#[test]
fn tvm() {
    close_tol(ev("PMT", vec![n(0.08 / 12.0), n(10.0), n(10000.0)]), -1037.032089, 1e-9);
    close_tol(ev("PMT", vec![n(0.06 / 12.0), n(216.0), n(0.0), n(50000.0)]), -129.0811609, 1e-9);
    close(ev("PMT", vec![n(0.0), n(10.0), n(1000.0)]), -100.0);
    is_err(ev("PMT", vec![n(0.1), n(0.0), n(1000.0)]), CellError::Num);
    close_tol(ev("FV", vec![n(0.06 / 12.0), n(10.0), n(-200.0), n(-500.0), n(1.0)]), 2581.403374, 1e-9);
    close_tol(ev("FV", vec![n(0.01), n(12.0), n(-1000.0)]), 12682.50301, 1e-9);
    close(ev("FV", vec![n(0.0), n(10.0), n(-100.0)]), 1000.0);
    close_tol(ev("PV", vec![n(0.08 / 12.0), n(240.0), n(500.0)]), -59777.14585, 1e-9);
    close_tol(ev("NPER", vec![n(0.01), n(-100.0), n(-1000.0), n(10000.0), n(1.0)]), 59.6738657, 1e-8);
    close_tol(ev("NPER", vec![n(0.01), n(-100.0), n(-1000.0), n(10000.0)]), 60.0821229, 1e-8);
    close_tol(ev("NPER", vec![n(0.01), n(-100.0), n(-1000.0)]), -9.57859404, 1e-8);
    close_tol(ev("IPMT", vec![n(0.1 / 12.0), n(1.0), n(36.0), n(8000.0)]), -66.66666667, 1e-9);
    close_tol(ev("IPMT", vec![n(0.1), n(3.0), n(3.0), n(8000.0)]), -292.4471299, 1e-9);
    is_err(ev("IPMT", vec![n(0.1), n(4.0), n(3.0), n(8000.0)]), CellError::Num);
    close_tol(ev("PPMT", vec![n(0.1 / 12.0), n(1.0), n(24.0), n(2000.0)]), -75.62318601, 1e-9);
    close_tol(ev("PPMT", vec![n(0.08), n(10.0), n(10.0), n(200000.0)]), -27598.05346, 1e-9);
    close_tol(ev("RATE", vec![n(48.0), n(-200.0), n(8000.0)]), 0.0077014725, 1e-7);
    close_tol(ev("CUMIPMT", vec![n(0.09 / 12.0), n(360.0), n(125000.0), n(13.0), n(24.0), n(0.0)]), -11135.23213, 1e-9);
    close_tol(ev("CUMIPMT", vec![n(0.09 / 12.0), n(360.0), n(125000.0), n(1.0), n(1.0), n(0.0)]), -937.5, 1e-9);
    close_tol(ev("CUMPRINC", vec![n(0.09 / 12.0), n(360.0), n(125000.0), n(13.0), n(24.0), n(0.0)]), -934.1071234, 1e-9);
    close_tol(ev("CUMPRINC", vec![n(0.09 / 12.0), n(360.0), n(125000.0), n(1.0), n(1.0), n(0.0)]), -68.27827118, 1e-9);
    is_err(ev("CUMIPMT", vec![n(0.0), n(360.0), n(125000.0), n(1.0), n(1.0), n(0.0)]), CellError::Num);
    is_err(ev("CUMIPMT", vec![n(0.01), n(360.0), n(125000.0), n(1.0), n(1.0), n(2.0)]), CellError::Num);
}

/// XIRR of `values` on `dates`, with an optional guess, as a number or an error.
fn xirr_of(values: &[f64], dates: &[f64], guess: Option<f64>) -> Value {
    let mut args = vec![rf(col(values)), rf(col(dates))];
    args.extend(guess.map(n));
    ev("XIRR", args)
}

#[track_caller]
fn xirr_is(values: &[f64], dates: &[f64], guess: Option<f64>, expected: f64) {
    assert_eq!(xirr_of(values, dates, guess), Value::Number(expected), "XIRR{values:?} {dates:?} {guess:?}");
}

fn irr_of(values: &[f64], guess: Option<f64>) -> Value {
    let mut args = vec![rf(col(values))];
    args.extend(guess.map(n));
    ev("IRR", args)
}

/// Expected values observed in Excel 365 with these synthetic inputs. XIRR matches bit for
/// bit: its answer is a bisection midpoint, about 1e-8 from the exact root.
#[test]
fn xirr_follows_excel_bisection() {
    let (b, y1, y2) = (43831.0, 44196.0, 44561.0);
    // Root 10%: the bracket and so the answer depend on the guess, not on the flows.
    xirr_is(&[-100.0, 110.0], &[b, y1], None, 0.099_999_994_039_535_52);
    xirr_is(&[-100.0, 121.0], &[b, y2], None, 0.099_999_994_039_535_52);
    xirr_is(&[-100.0, 110.0], &[b, y1], Some(0.0), 0.099_999_995_117_187_5);
    xirr_is(&[-100.0, 110.0], &[b, y1], Some(0.25), 0.099_999_997_764_825_82);
    xirr_is(&[-100.0, 110.0], &[b, y1], Some(5.0), 0.100_000_002_421_438_7);
    xirr_is(&[-100.0, 60.0, 60.0], &[b, y1, y2], None, 0.130_662_387_609_481_82);
    xirr_is(&[-100.0, 150.0], &[b, y1], None, 0.499_999_994_039_535_54);
    // Fractional dates are truncated.
    xirr_is(&[-100.0, 60.0, 60.0], &[b, y1 + 0.9, y2 + 0.2], None, 0.130_662_387_609_481_82);
    // Negative roots: minus the guess, then halfway to -100% each step.
    xirr_is(&[-100.0, 73.0], &[b, y1], None, -0.269_999_996_572_733);
    xirr_is(&[-100.0, 13.0], &[b, y1], None, -0.870_000_001_043_081_1);
    xirr_is(&[-100.0, 1e-29], &[b, 45658.0], None, -0.999_999_359_104_708);
    // A guess of 100% or more steps through rates below -100% (whole years only).
    xirr_is(&[-100.0, -50.0, 10.0], &[b, y1, y2], Some(2.0), -1.653_112_880_885_601);
    xirr_is(&[-100.0, -50.0, 10.0], &[b, y1, y2], Some(-0.3), -0.846_887_112_781_405_5);
    is_err(xirr_of(&[-100.0, -50.0, 10.0], &[b, y1, y2], Some(1.0)), CellError::Num);
    // One-day spans.
    xirr_is(&[-100.0, 100.01], &[b, b + 1.0], None, 0.037_172_409_892_082_23);
    xirr_is(&[-100.0, 99.99], &[b, b + 1.0], None, -0.035_843_667_387_962_34);
    xirr_is(&[-100.0, 110.0], &[b, b + 1.0], None, 1_283_305_579_426_611.5);
    // A leading zero cash flow scales the residual to 0: Excel halves the guess to a tiny
    // number whatever the flows (observed), and a negative guess is #NUM!.
    let z = [0.0, -100.0, 110.0];
    let zd = [b, y1, y2];
    xirr_is(&z, &zd, None, 2.980_232_238_769_531_4e-9);
    xirr_is(&z, &zd, Some(0.2), 2.980_232_238_769_531_4e-9);
    xirr_is(&z, &zd, Some(0.0), 4.882_812_5e-9);
    xirr_is(&z, &zd, Some(5.0), 4.656_612_873_077_392_6e-9);
    xirr_is(&[0.0, -100.0, 50.0], &zd, None, 2.980_232_238_769_531_4e-9);
    is_err(xirr_of(&z, &zd, Some(-0.5)), CellError::Num);
    // Dates before the first are allowed (time runs from the first date); in the second
    // case the search finds no sign change.
    xirr_is(&[-2416.93, 447.77, 1743.6], &[44331.0, 44498.0, 43849.0], None, -0.974_587_937_071_919_6);
    is_err(xirr_of(&[-100.0, 60.0, 60.0], &[b, b - 365.0, y2], None), CellError::Num);
    // A negative guess never reaches a positive root; a guess at or below -1 is #NUM!.
    is_err(xirr_of(&[-100.0, 110.0], &[b, y1], Some(-0.1)), CellError::Num);
    is_err(xirr_of(&[-100.0, 60.0, 60.0], &[b, y1, y2], Some(-1.0)), CellError::Num);
    // Two roots with the guess outside them; all dates the same.
    is_err(xirr_of(&[-100.0, 300.0, -210.0], &[b, y1, y2], None), CellError::Num);
    is_err(xirr_of(&[-100.0, 60.0, 60.0], &[b, b, b], None), CellError::Num);
}

/// IRR follows Excel's answers to about 1e-12 and its #NUM! cases.
#[test]
fn irr_follows_excel() {
    assert_eq!(irr_of(&[-100.0, 110.0], None), Value::Number(0.100_000_000_000_000_09));
    close_tol(irr_of(&[-0.0001, 0.0, 0.0, 0.0, 100.0], None), 30.622_776_600_497_09, 1e-9);
    let mut late = vec![-100.0];
    late.extend([0.0; 19]);
    late.push(1e-5);
    is_err(irr_of(&late, None), CellError::Num);
    // ...but from a guess just above -100% Newton creeps down to the root.
    let mut late18 = vec![-100.0];
    late18.extend([0.0; 18]);
    late18.push(1e-5);
    close_tol(irr_of(&late18, Some(-0.99)), -0.571_866_760_128_087_4, 1e-9);
    close_tol(irr_of(&[-100.0, 300.0, -210.0], Some(0.9)), 0.887_298_334_620_741_5, 1e-12);
    is_err(irr_of(&[-100.0, 60.0, 60.0], Some(-1.0)), CellError::Value);
    close_tol(irr_of(&[-100.0, 60.0, 60.0], Some(-0.999_999)), 0.130_662_386_291_807_5, 1e-12);
    // A small Newton step alone is not convergence when cancellation leaves a large scaled residual.
    close_tol(irr_of(&[-1e-9, 1.0, -1e8], None), 112_701_664.379_258_29, 1e-8);
    // An exact repeated root at the starting guess (zero slope) is the answer, as in Excel.
    assert_eq!(irr_of(&[1.0, -2.0, 1.0], Some(0.0)), Value::Number(0.0));
    assert_eq!(irr_of(&[-1.0, 3.0, -3.0, 1.0], Some(0.0)), Value::Number(0.0));
    close_tol(irr_of(&[1.0, -2.0, 1.0], None), 1.09e-7, 1e-7);
}

/// RATE with the given arguments, as a number or an error.
fn rate_of(args: &[f64]) -> Value {
    ev("RATE", args.iter().map(|x| n(*x)).collect())
}

#[track_caller]
fn rate_is(args: &[f64], expected: f64) {
    close_tol(rate_of(args), expected, 1e-15);
}

/// Expected values observed in Excel 365 with these synthetic inputs.
#[test]
fn rate_follows_excel_iteration() {
    // No payments and a zero future value: the answer is -100%, which the iteration
    // approaches without reaching. Excel returns the last iterate, bit for bit.
    rate_is(&[5.0, 0.0, -100.0, 0.0], -0.999_999_409_145_182_5);
    rate_is(&[3.0, 0.0, -50.0, 0.0], -0.999_999_744_782_979_9);
    rate_is(&[10.0, 0.0, -1.0, 0.0], -0.999_998_741_101_371_3);
    rate_is(&[5.0, 0.0, -100.0, 0.0, 0.0, 0.5], -0.999_999_408_783_809_4);
    rate_is(&[5.0, 0.0, -100.0, 0.0, 0.0, -0.99], -0.999_999_411_730_630_3);
    // Second starting point goes the other way when the equation is positive at the guess.
    rate_is(&[5.0, 0.0, 100.0, 0.0], -0.999_999_409_810_240_3);
    rate_is(&[5.0, 0.0, -100.0, 1e-29], -0.999_999_260_333_075_4);
    rate_is(&[5.0, 0.0, -100.0, 1e4], 1.511_886_431_510_563_3);
    rate_is(&[4.0, 0.0, -1.0, 100.0], 2.162_277_660_168_009);
    // Within 1e-7 by step but not by value: Excel keeps going.
    rate_is(&[5.0, 0.0, -1e25, 0.0], -0.999_999_628_525_605_1);
    // 200 steps without converging: the last iterate when it is within 1e-4, else #NUM!.
    rate_is(&[20.0, 0.0, -1.0, 0.0], -0.999_112_071_912_539_3);
    rate_is(&[36.0, 0.0, -1.0, 0.0, 0.0, -0.994], -0.999_875_315_309_626_9);
    is_err(rate_of(&[12.0, 0.0, -1.0, 0.0]), CellError::Num);
    is_err(rate_of(&[25.0, 0.0, -1.0, 0.0]), CellError::Num);
    is_err(rate_of(&[20.0, 0.0, -1e60, 0.0]), CellError::Num);
    // Large rates the iteration can't reach are #NUM! in Excel.
    is_err(rate_of(&[4.0, 0.0, -0.0001, 100.0]), CellError::Num);
    is_err(rate_of(&[5.0, 0.0, -100.0, 1e5]), CellError::Num);
    is_err(rate_of(&[10.0, -300.0, 1000.0]), CellError::Num);
    // ...but are found from a closer guess.
    rate_is(&[4.0, 0.0, -0.1, 100.0, 0.0, 4.0], 4.623_413_251_903_489);
    close_tol(rate_of(&[10.0, -300.0, 1000.0, 0.0, 0.0, 0.3]), 0.273_198_424_105_560_4, 1e-12);
    // Converging on a rate at or below -100% (or within 1e-7 of it) is #NUM!.
    is_err(rate_of(&[1.0, 0.0, -1.0, 0.0]), CellError::Num);
    is_err(rate_of(&[10.0, -1000.0, 1000.0]), CellError::Num);
    is_err(rate_of(&[1.0, 0.0, -100.0, 1e-5]), CellError::Num);
    rate_is(&[1.0, 0.0, -100.0, 2e-5], -0.999_999_8);
    is_err(rate_of(&[5.0, 0.0, -1e30, 0.0]), CellError::Num);
    is_err(rate_of(&[0.5, 0.0, -1.0, 0.0]), CellError::Num);
    // A value that never gets near zero is #NUM!, however small the step.
    is_err(rate_of(&[4.0, 0.0, 100.0, 100.0]), CellError::Num);
    is_err(rate_of(&[4.0, 0.0, -1e-12, 1e-6]), CellError::Num);
    rate_is(&[4.0, 0.0, -1e-14, 1e-8], 0.099_000_000_283_235_72);
    // Subnormal steps are flushed to zero.
    rate_is(&[3.0, 0.0, -1e-305, 0.0], 0.101);
    is_err(rate_of(&[4.0, 0.0, 0.0, 100.0]), CellError::Num);
    // Guess at or below -1 is #VALUE!; type is 0 or anything else (1).
    is_err(rate_of(&[10.0, -100.0, 1000.0, 0.0, 0.0, -1.0]), CellError::Value);
    is_err(rate_of(&[0.0, -100.0, 1000.0]), CellError::Num);
    // Excel does not step the second point back to -1: a fractional nper with a guess near -1 is #NUM!
    // even though a root exists at -0.99, and the same case from a guess of -0.99 finds it.
    is_err(rate_of(&[0.5, 0.0, -1.0, 0.1, 0.0, -0.9995]), CellError::Num);
    is_err(rate_of(&[0.5, 0.0, -1.0, 0.1, 0.0, -0.5]), CellError::Num);
    close_tol(rate_of(&[0.5, 0.0, -1.0, 0.1, 0.0, -0.99]), -0.99, 1e-7);
    assert_eq!(rate_of(&[10.0, -100.0, 1000.0, 0.0, 2.0]), rate_of(&[10.0, -100.0, 1000.0, 0.0, 1.0]));
    // Ordinary loans, and large amounts that can't get within 1e-7 of zero.
    close_tol(rate_of(&[360.0, -1000.0, 150000.0]), 0.005_850_253_376_759_637, 1e-11);
    close_tol(rate_of(&[360.0, -1000.0, 150000.0, 0.0, 1.0]), 0.005_898_953_457_098_463, 1e-11);
    close_tol(rate_of(&[1000.0, -1e6, 1e8]), 0.009_999_522_655_994_865, 1e-12);
    close_tol(rate_of(&[360.0, -1e9, 1.5e11]), 0.005_850_253_376_759_668, 1e-12);
    close_tol(rate_of(&[10.0, -50.0, 1000.0]), -0.109_560_293_684_682_5, 1e-14);
    // Roots at 0% come out as rounding noise in both, so only the absolute size matters.
    match rate_of(&[10.0, -100.0, 1000.0]) {
        Value::Number(x) => assert!(x.abs() < 1e-8, "{x}"),
        other => panic!("{other:?}"),
    }
}

/// PMT within about 4 ULPs of Excel's (Value2 of synthetic probes; libm differs by an ULP across
/// platforms). The old `(1 + rate)^nper` form was 25 to 91 ULPs off on these, enough to flip a loan schedule's final `IF(p - SUM(r) > 0, ...)`.
#[test]
fn pmt_matches_excel_within_a_few_ulps() {
    for (rate, nper, pv, fv, typ, excel) in [
        (0.141 / 12.0, 12.0, -4653300.0, 0.0, 0.0, 418025.37230211904),
        (0.005716666666666666, 26.0, 42678411.0, -26010.62, 0.0, -1770235.3828507778),
        (0.012164, 29.0, 16722649.0, 0.0, 1.0, -679516.0784762775),
        (0.009916666666666666, 5.0, 8590842.8, 0.0, 0.0, -1769620.32624324),
        (0.011158333333333333, 36.0, 21457108.0, 49218.26, 1.0, -720095.3912155787),
        (-0.5, 2.5, 100.0, 0.0, 0.0, -10.736861692729645),
    ] {
        let got = ev("PMT", vec![n(rate), n(nper), n(pv), n(fv), n(typ)]);
        close_tol(got, excel, 1e-15);
    }
}

/// Edge cases observed in Excel: a rate of -1 or less is #NUM!, a huge nper leaves -pv*rate, and a
/// tiny rate no longer loses its low digits in 1 + rate.
#[test]
fn pmt_edge_cases_follow_excel() {
    is_err(ev("PMT", vec![n(-2.0), n(3.0), n(100.0)]), CellError::Num);
    is_err(ev("PMT", vec![n(-1.0), n(3.0), n(100.0)]), CellError::Num);
    is_err(ev("PMT", vec![n(-2.0), n(2.5), n(100.0)]), CellError::Num);
    assert_eq!(ev("PMT", vec![n(0.1), n(10000.0), n(100.0)]), Value::Number(-10.0));
    assert_eq!(ev("PMT", vec![n(5.0), n(1000.0), n(100.0)]), Value::Number(-500.0));
    assert_eq!(ev("PMT", vec![n(1e-300), n(10.0), n(100.0)]), Value::Number(-10.0));
    close_tol(ev("PMT", vec![n(1e-12), n(10.0), n(100.0)]), -10.000000000055001, 1e-15);
    close_tol(ev("PMT", vec![n(1e-300), n(10.0), n(1e12)]), -1e11, 1e-15);
    close_tol(ev("PMT", vec![n(-0.999), n(5.0), n(100.0)]), -9.990_000_000_000_092e-14, 1e-15);
    close_tol(ev("PMT", vec![n(0.05), n(-10.0), n(100.0)]), 7.950_457_496_545_667, 1e-15);
    close_tol(ev("PMT", vec![n(-1e-17), n(1.0), n(1e18), n(-1e18)]), 10.0, 1e-9);
    close_tol(ev("PMT", vec![n(-0.5), n(60.0), n(1e18)]), -0.433_680_868_994_201_8, 1e-6);
    close_tol(ev("PMT", vec![n(0.05), n(10.0), n(100.0), n(50.0), n(1.0)]), -16.119701185541427, 1e-15);
}

#[test]
fn blank_cash_flows_follow_excel_for_xirr_and_xnpv() {
    // Each result below was observed in Excel on a synthetic workbook: five rows, the first
    // four -10000, 2750, 4250, 3250 on 39448, 39508, 39751, 39859; the last row varies.
    let dates = col(&[39448.0, 39508.0, 39751.0, 39859.0, 39904.0]);
    let gap = arr([39448.0, 39508.0, 39751.0, 39859.0].iter().map(|x| vec![nv(*x)]).chain([vec![Value::Empty]]).collect());
    let flows = |last: Value| arr([-10000.0, 2750.0, 4250.0, 3250.0].iter().map(|x| vec![nv(*x)]).chain([vec![last]]).collect());
    let rate = 0.033791377645041754;
    // XIRR: a blank value counts as 0 and a blank date is ignored when its value is blank or 0. The answer is a bisection midpoint, within about 1e-8 of the exact rate.
    close_tol(ev("XIRR", vec![rf(flows(Value::Empty)), rf(dates.clone())]), rate, 1e-7);
    close_tol(ev("XIRR", vec![rf(flows(nv(0.0))), rf(dates.clone())]), rate, 1e-7);
    close_tol(ev("XIRR", vec![rf(flows(Value::Empty)), rf(gap.clone())]), rate, 1e-7);
    close_tol(ev("XIRR", vec![rf(flows(nv(0.0))), rf(gap.clone())]), rate, 1e-7);
    is_err(ev("XIRR", vec![rf(flows(nv(2750.0))), rf(gap.clone())]), CellError::Num);
    is_err(ev("XIRR", vec![rf(flows(tv("-"))), rf(dates.clone())]), CellError::Value);
    // XNPV is strict: a blank value is #NUM! where 0 is a number.
    close_tol(ev("XNPV", vec![n(0.09), rf(flows(nv(0.0))), rf(dates.clone())]), -382.66, 1e-2);
    is_err(ev("XNPV", vec![n(0.09), rf(flows(Value::Empty)), rf(dates.clone())]), CellError::Num);
    is_err(ev("XNPV", vec![n(0.09), rf(flows(nv(0.0))), rf(gap.clone())]), CellError::Num);
    is_err(ev("XNPV", vec![n(0.09), rf(flows(Value::Empty)), rf(gap.clone())]), CellError::Num);
    is_err(ev("XNPV", vec![n(0.09), rf(flows(nv(2750.0))), rf(gap)]), CellError::Num);
    is_err(ev("XNPV", vec![n(0.09), rf(flows(tv("-"))), rf(dates.clone())]), CellError::Num);
    // In the first row a blank value or date is #VALUE! for XNPV; XIRR reads a blank date there as day 0.
    let first_row = |value: Value, date: Value| {
        let cells = |x: Value, rest: [f64; 4]| arr(std::iter::once(vec![x]).chain(rest.iter().map(|y| vec![nv(*y)])).collect());
        (rf(cells(value, [2750.0, 4250.0, 3250.0, 500.0])), rf(cells(date, [39508.0, 39751.0, 39859.0, 39904.0])))
    };
    let (v0, d0) = first_row(Value::Empty, nv(39448.0));
    is_err(ev("XNPV", vec![n(0.09), v0, d0]), CellError::Value);
    let (v0, d0) = first_row(nv(0.0), Value::Empty);
    is_err(ev("XNPV", vec![n(0.09), v0, d0]), CellError::Value);
    let (v0, d0) = first_row(nv(-10000.0), Value::Empty);
    is_err(ev("XNPV", vec![n(0.09), v0.clone(), d0.clone()]), CellError::Value);
    close_tol(ev("XIRR", vec![v0, d0]), 0.000_664_654_374_122_619_6, 1e-7);
}

#[test]
fn cash_flows() {
    close_tol(ev("NPV", vec![n(0.1), n(-10000.0), n(3000.0), n(4200.0), n(6800.0)]), 1188.443412, 1e-9);
    close_tol(ev("NPV", vec![n(0.08), rf(col(&[8000.0, 9200.0, 10000.0, 12000.0, 14500.0]))]), 41922.06155, 1e-9);
    is_err(ev("NPV", vec![n(-1.0), n(1.0)]), CellError::Div0);
    let flows = col(&[-70000.0, 12000.0, 15000.0, 18000.0, 21000.0]);
    close_tol(ev("IRR", vec![rf(flows)]), -0.021244848, 1e-7);
    close_tol(ev("IRR", vec![rf(col(&[-70000.0, 12000.0, 15000.0, 18000.0, 21000.0, 26000.0]))]), 0.086630948, 1e-7);
    close_tol(ev("IRR", vec![rf(col(&[-70000.0, 12000.0, 15000.0])), n(-0.1)]), -0.44350694, 1e-7);
    is_err(ev("IRR", vec![rf(col(&[1.0, 2.0]))]), CellError::Num);
    let vals = col(&[-10000.0, 2750.0, 4250.0, 3250.0, 2750.0]);
    let dates = col(&[39448.0, 39508.0, 39751.0, 39859.0, 39904.0]);
    close_tol(ev("XNPV", vec![n(0.09), rf(vals.clone()), rf(dates.clone())]), 2086.647602, 1e-9);
    close_tol(ev("XIRR", vec![rf(vals.clone()), rf(dates)]), 0.373362535, 1e-7);
    is_err(ev("XNPV", vec![n(0.09), rf(vals), rf(col(&[1.0, 2.0]))]), CellError::Num);
    let m = col(&[-120000.0, 39000.0, 30000.0, 21000.0, 37000.0, 46000.0]);
    close_tol(ev("MIRR", vec![rf(m), n(0.1), n(0.12)]), 0.1260943, 1e-6);
    close_tol(ev("MIRR", vec![rf(col(&[-120000.0, 39000.0, 30000.0, 21000.0])), n(0.1), n(0.12)]), -0.048044655, 1e-7);
    is_err(ev("MIRR", vec![rf(col(&[1.0, 2.0])), n(0.1), n(0.1)]), CellError::Div0); // Excel 365 gives -1 when every flow is negative: the positive flows are worth nothing.
    close_tol(ev("MIRR", vec![rf(col(&[-10000.0, -3400.0, -6500.0, -1000.0])), n(0.07), n(0.01)]), -1.0, 1e-12);
    close(ev("FVSCHEDULE", vec![n(1.0), av(row(&[0.09, 0.11, 0.1]))]), 1.33089);
    close(ev("EFFECT", vec![n(0.0525), n(4.0)]), 0.0535426673707584);
    is_err(ev("EFFECT", vec![n(-0.1), n(4.0)]), CellError::Num);
    close_tol(ev("NOMINAL", vec![n(0.053543), n(4.0)]), 0.052500319, 1e-8);
    close_tol(ev("ISPMT", vec![n(0.1 / 12.0), n(0.0), n(36.0), n(8000000.0)]), -66666.66667, 1e-9);
    is_err(ev("ISPMT", vec![n(0.1), n(1.0), n(0.0), n(1.0)]), CellError::Div0);
    close_tol(ev("PDURATION", vec![n(0.025), n(2000.0), n(2200.0)]), 3.859866163, 1e-9);
    is_err(ev("PDURATION", vec![n(0.0), n(2000.0), n(2200.0)]), CellError::Num);
    close_tol(ev("RRI", vec![n(96.0), n(10000.0), n(11000.0)]), 0.0009933, 1e-4);
    close(ev("DOLLARDE", vec![n(1.02), n(16.0)]), 1.125);
    close(ev("DOLLARDE", vec![n(1.1), n(32.0)]), 1.3125);
    close(ev("DOLLARFR", vec![n(1.125), n(16.0)]), 1.02);
    close(ev("DOLLARFR", vec![n(1.125), n(32.0)]), 1.04);
    is_err(ev("DOLLARDE", vec![n(1.02), n(0.0)]), CellError::Div0);
    is_err(ev("DOLLARDE", vec![n(1.02), n(-1.0)]), CellError::Num);
}

/// Excel does not read a Boolean guess as 1/0: `XIRR(..., TRUE)` and `XIRR(..., FALSE)` are
/// #VALUE!, from a literal and from a reference alike, while a numeric guess still solves (#4045).
#[test]
fn xirr_rejects_a_boolean_guess() {
    let flows = || rf(col(&[-100.0, 110.0]));
    let dates = || rf(col(&[1.0, 366.0]));
    is_err(ev("XIRR", vec![flows(), dates(), b(true)]), CellError::Value);
    is_err(ev("XIRR", vec![flows(), dates(), b(false)]), CellError::Value);
    is_err(ev("XIRR", vec![flows(), dates(), Arg::reference(Value::Bool(true))]), CellError::Value);
    is_err(ev("XIRR", vec![flows(), dates(), Arg::reference(Value::Bool(false))]), CellError::Value);
    close_tol(ev("XIRR", vec![flows(), dates(), n(0.1)]), 0.0999999, 1e-6);
}

#[test]
fn depreciation() {
    close(ev("SLN", vec![n(30000.0), n(7500.0), n(10.0)]), 2250.0);
    is_err(ev("SLN", vec![n(30000.0), n(7500.0), n(0.0)]), CellError::Div0);
    close_tol(ev("SYD", vec![n(30000.0), n(7500.0), n(10.0), n(1.0)]), 4090.909091, 1e-9);
    close_tol(ev("SYD", vec![n(30000.0), n(7500.0), n(10.0), n(10.0)]), 409.0909091, 1e-9);
    let dbv = |p: f64| ev("DB", vec![n(1000000.0), n(100000.0), n(6.0), n(p), n(7.0)]);
    close_tol(dbv(1.0), 186083.3333, 1e-9);
    close_tol(dbv(2.0), 259639.4167, 1e-9);
    close_tol(dbv(3.0), 176814.4428, 1e-9);
    close_tol(dbv(7.0), 15845.09847, 1e-9);
    is_err(dbv(8.0), CellError::Num);
    close_tol(ev("DDB", vec![n(2400.0), n(300.0), n(3650.0), n(1.0)]), 1.315068493, 1e-8);
    close(ev("DDB", vec![n(2400.0), n(300.0), n(120.0), n(1.0), n(2.0)]), 40.0);
    close(ev("DDB", vec![n(2400.0), n(300.0), n(10.0), n(1.0), n(2.0)]), 480.0);
    close_tol(ev("DDB", vec![n(2400.0), n(300.0), n(10.0), n(2.0), n(1.5)]), 306.0, 1e-12);
    close_tol(ev("DDB", vec![n(2400.0), n(300.0), n(10.0), n(10.0)]), 22.1225472, 1e-8);
    is_err(ev("DDB", vec![n(2400.0), n(300.0), n(10.0), n(11.0)]), CellError::Num);
    close_tol(ev("VDB", vec![n(2400.0), n(300.0), n(3650.0), n(0.0), n(1.0)]), 1.315068493, 1e-8);
    close(ev("VDB", vec![n(2400.0), n(300.0), n(120.0), n(0.0), n(1.0)]), 40.0);
    close(ev("VDB", vec![n(2400.0), n(300.0), n(10.0), n(0.0), n(1.0)]), 480.0);
    close_tol(ev("VDB", vec![n(2400.0), n(300.0), n(120.0), n(6.0), n(18.0)]), 396.3060533, 1e-8);
    close_tol(ev("VDB", vec![n(2400.0), n(300.0), n(120.0), n(6.0), n(18.0), n(1.5)]), 311.8089367, 1e-8);
    close(ev("VDB", vec![n(2400.0), n(300.0), n(10.0), n(0.0), n(0.875), n(1.5)]), 315.0);
    // Over the whole life the total depreciation is cost - salvage.
    close(ev("VDB", vec![n(2400.0), n(300.0), n(10.0), n(0.0), n(10.0)]), 2100.0);
    is_err(ev("VDB", vec![n(2400.0), n(300.0), n(10.0), n(5.0), n(4.0)]), CellError::Num);
    close_tol(ev("AMORLINC", vec![n(2400.0), d(2008, 8, 19), d(2008, 12, 31), n(300.0), n(1.0), n(0.15), n(1.0)]), 360.0, 1e-9);
    close(ev("AMORDEGRC", vec![n(2400.0), d(2008, 8, 19), d(2008, 12, 31), n(300.0), n(1.0), n(0.15), n(1.0)]), 776.0);
}

/// Each period's charge is rounded, but the book value carries the unrounded charges (#3963).
#[test]
fn amordegrc_does_not_accumulate_rounding() {
    let p = |period: f64| ev("AMORDEGRC", vec![n(1000.0), d(2023, 1, 1), d(2023, 6, 30), n(0.0), n(period), n(0.1), n(1.0)]);
    close(p(0.0), 123.0);
    close(p(1.0), 219.0);
    close(p(2.0), 164.0);
    close(p(4.0), 92.0);
}

#[test]
fn amordegrc_first_period_stops_at_salvage() {
    // #3964: the first charge never takes the book value below salvage.
    close(ev("AMORDEGRC", vec![n(1000.0), d(2023, 1, 1), d(2024, 1, 1), n(900.0), n(0.0), n(0.1), n(3.0)]), 100.0);
    close(ev("AMORDEGRC", vec![n(1000.0), d(2023, 1, 1), d(2023, 6, 30), n(900.0), n(0.0), n(0.1), n(1.0)]), 100.0);
    close(ev("AMORDEGRC", vec![n(1000.0), d(2023, 1, 1), d(2024, 1, 1), n(0.0), n(0.0), n(0.1), n(3.0)]), 250.0);
}

#[test]
fn amordegrc_lives_between_two_and_three_years() {
    // Measured period 1 values (#2797) for lives of 2.5 and just over 2 years.
    let p = |rate: f64| ev("AMORDEGRC", vec![n(1000.0), n(40000.0), n(40365.0), n(100.0), n(1.0), n(rate)]);
    close(p(0.4), 200.0);
    close(p(0.4999), 125.0);
}

#[test]
fn amordegrc_stops_at_the_end_of_the_asset_life() {
    // Issue #3965: a five-year asset (rate 0.2) with no salvage.
    let p = |period: f64| ev("AMORDEGRC", vec![n(1000.0), d(2023, 1, 1), d(2023, 6, 30), n(0.0), n(period), n(0.2), n(1.0)]);
    close(p(0.0), 197.0);
    close(p(1.0), 321.0);
    // The rate grows to 50% in the period before the last and to 100% in the last,
    // so the final two periods charge the rest of the book value between them.
    close(p(5.0), 0.0);
    close(p(6.0), 0.0);
    let num = |v: Value| match v {
        Value::Number(x) => x,
        other => panic!("{other:?}"),
    };
    let (third, fourth) = (num(p(3.0)), num(p(4.0)));
    assert!((third - fourth).abs() <= 1.0, "periods 3 and 4: {third}, {fourth}");
    // Nothing of the cost is left uncharged.
    let total: f64 = (0..=4).map(|period| num(p(f64::from(period)))).sum();
    assert!((total - 1000.0).abs() <= 1.0, "total {total}");
}

#[test]
fn amordegrc_rounds_the_last_scheduled_charge() {
    // With a fractional cost the final charge is the remaining book value, which
    // must be rounded like every other charge.
    let p = |period: f64| ev("AMORDEGRC", vec![n(1000.5), d(2023, 1, 1), d(2023, 6, 30), n(0.0), n(period), n(0.2), n(1.0)]);
    for period in 0..=6 {
        match p(f64::from(period)) {
            Value::Number(x) => assert_eq!(x, x.round(), "period {period}: {x}"),
            other => panic!("period {period}: {other:?}"),
        }
    }
}

#[test]
fn amordegrc_stops_once_depreciation_passes_salvage() {
    // Depreciation stops once the cumulative amount is greater than cost less
    // salvage. With salvage 160 the penultimate charge (about half of what
    // remains, at period 3) takes the cumulative amount past cost - salvage = 840,
    // so period 4 charges nothing instead of taking the rest.
    let p = |period: f64| ev("AMORDEGRC", vec![n(1000.0), d(2023, 1, 1), d(2023, 6, 30), n(160.0), n(period), n(0.2), n(1.0)]);
    close(p(0.0), 197.0);
    close(p(1.0), 321.0);
    close_tol(p(3.0), 144.5, 0.5);
    close(p(4.0), 0.0);
    close(p(5.0), 0.0);
    // When period 0 already takes the book below salvage (a charge of about half
    // the cost against a salvage of 800), the final periods charge nothing. The
    // period 0 charge itself stops at cost - salvage (#3964).
    let short = |period: f64| ev("AMORDEGRC", vec![n(1000.0), d(2023, 1, 1), d(2023, 12, 31), n(800.0), n(period), n(1.0 / 3.0), n(1.0)]);
    close(short(0.0), 200.0);
    close(short(1.0), 0.0);
    close(short(2.0), 0.0);
    // The same holds in the salvage-crossing ending, before the last two periods:
    // a ten-year asset whose first full-year charge of 250 is already past
    // cost - salvage = 100.
    let long = |period: f64| ev("AMORDEGRC", vec![n(1000.0), d(2023, 1, 1), d(2024, 1, 1), n(900.0), n(period), n(0.1), n(3.0)]);
    close(long(1.0), 0.0);
    close(long(2.0), 0.0);
    // When the first half of the salvage-crossing split already takes the book
    // below salvage, the second half charges nothing.
    let cross = |period: f64| ev("AMORDEGRC", vec![n(1000.0), d(2023, 1, 1), d(2023, 6, 30), n(300.0), n(period), n(0.2), n(1.0)]);
    close(cross(2.0), 241.0);
    close(cross(3.0), 0.0);
}

#[test]
fn coupons() {
    let args = |f: &str| ev(f, vec![d(2011, 1, 25), d(2011, 11, 15), n(2.0), n(1.0)]);
    close(args("COUPDAYBS"), 71.0);
    close(args("COUPDAYS"), 181.0);
    close(args("COUPDAYSNC"), 110.0);
    close(args("COUPNCD"), 40678.0);
    close(args("COUPPCD"), 40497.0);
    close(args("COUPNUM"), 2.0);
    close(ev("COUPDAYS", vec![d(2011, 1, 25), d(2011, 11, 15), n(2.0), n(0.0)]), 180.0);
    close(ev("COUPDAYS", vec![d(2011, 1, 25), d(2011, 11, 15), n(4.0), n(3.0)]), 91.25);
    close(ev("COUPNUM", vec![d(2007, 1, 25), d(2008, 11, 15), n(2.0), n(1.0)]), 4.0);
    is_err(ev("COUPNUM", vec![d(2012, 1, 25), d(2011, 11, 15), n(2.0)]), CellError::Num);
    is_err(ev("COUPNUM", vec![d(2011, 1, 25), d(2011, 11, 15), n(3.0)]), CellError::Num);
    is_err(ev("COUPNUM", vec![d(2011, 1, 25), d(2011, 11, 15), n(2.0), n(5.0)]), CellError::Num);
    // End-of-month maturity keeps month-end coupon dates.
    close(ev("COUPPCD", vec![d(2011, 3, 15), d(2011, 11, 30), n(2.0)]), serial_from_ymd(DateSystem::D1900, 2010, 11, 30).unwrap());
    close(ev("COUPNCD", vec![d(2011, 3, 15), d(2011, 11, 30), n(2.0)]), serial_from_ymd(DateSystem::D1900, 2011, 5, 31).unwrap());
}

/// An omitted required argument of DISC, INTRATE, PRICEDISC, RECEIVED or YIELDDISC is `#N/A`,
/// as in Excel, not zero. A blank cell reference still counts as zero, and an invalid basis
/// is reported ahead of an omitted argument (#4086, #4087).
#[test]
fn discount_securities_reject_omitted_required_arguments() {
    let full = || vec![d(2025, 1, 15), d(2025, 2, 14), n(0.05), n(100.0), n(2.0)];
    for f in ["DISC", "INTRATE", "PRICEDISC", "RECEIVED", "YIELDDISC"] {
        for slot in 0..4 {
            let mut args = full();
            args[slot] = empty();
            is_err(ev(f, args.clone()), CellError::NA);
            args[4] = n(9.0);
            is_err(ev(f, args.clone()), CellError::Num);
            args[4] = t("x");
            is_err(ev(f, args), CellError::Value);
        }
    }
    close_tol(ev("PRICEDISC", vec![rf(Value::Empty), d(2025, 2, 14), n(0.05), n(100.0), n(2.0)]), -534.75, 1e-9);
    // An omitted basis is still basis 0.
    let base = ev("DISC", vec![d(2025, 1, 15), d(2025, 2, 14), n(95.0), n(100.0)]);
    assert_eq!(ev("DISC", vec![d(2025, 1, 15), d(2025, 2, 14), n(95.0), n(100.0), empty()]), base);
}

#[test]
fn accrintm_scales_before_par_times_rate_overflows() {
    // #4097: par * rate (1.8E308) overflows, but the one-day accrual is finite.
    let (issue, settle) = (d(2025, 1, 15), d(2025, 1, 16));
    close(ev("ACCRINTM", vec![issue.clone(), settle.clone(), n(90.0), n(2e306), n(2.0)]), 5e305);
    close(ev("ACCRINTM", vec![issue.clone(), settle.clone(), n(90.0), n(2e306), n(3.0)]), 2e306 * (90.0 / 365.0));
    close(ev("ACCRINTM", vec![issue, settle, n(90.0), n(1e306), n(2.0)]), 2.5e305);
}

#[test]
fn yieldmat_survives_intermediate_overflow() {
    // #4099: settlement 2025-01-02, issue 2025-01-01, actual/360. The final yields fit in binary64
    // even though 1 + dim * rate (first case) or the return ratio before dividing by the
    // remaining term (second case) does not.
    let s = serial_from_ymd(DateSystem::D1900, 2025, 1, 2).unwrap();
    let (issue, settle) = (d(2025, 1, 1), n(s));
    let after = |days: f64| n(s + days);
    let (a, t, r) = (1.0 / 360.0, 7200.0 / 360.0, 1e307);
    let expected = (1.0 / r + 7201.0 / 360.0) / (1.0 / r + a) - 1.0;
    close_tol(ev("YIELDMAT", vec![settle.clone(), after(7200.0), issue.clone(), n(r), n(100.0), n(2.0)]), expected / t, 1e-12);
    close_tol(
        ev("YIELDMAT", vec![settle.clone(), after(36000.0), issue.clone(), n(0.0), n(3e-308), n(2.0)]),
        (100.0 - 3e-308) * 360.0 / (3e-308 * 36000.0),
        1e-12,
    );
    // Controls from the report that were already finite stay finite.
    close_tol(ev("YIELDMAT", vec![settle.clone(), after(7200.0), issue.clone(), n(1e306), n(100.0), n(2.0)]), 360.0, 1e-9);
    close_tol(ev("YIELDMAT", vec![settle, after(36000.0), issue, n(0.0), n(1e-305), n(2.0)]), (100.0 - 1e-305) * 360.0 / (1e-305 * 36000.0), 1e-12);
}

#[test]
fn pricemat_discounts_before_overflowing() {
    // #4095: issue 2025-01-01, settlement 30 days later, actual/360. The undiscounted redemption
    // 100 + dim * rate * 100 overflows binary64, but the discounted price fits.
    let issue = serial_from_ymd(DateSystem::D1900, 2025, 1, 1).unwrap();
    let after = |days: f64| n(issue + days);
    close_tol(ev("PRICEMAT", vec![after(30.0), after(120.0), n(issue), n(1e307), n(1e305), n(2.0)]), -8.333333333333333e307, 1e-12);
    close_tol(ev("PRICEMAT", vec![after(30.0), after(390.0), n(issue), n(2e306), n(1e307), n(2.0)]), -1.6666666666666666e307, 1e-12);
    // Actual/365: the discounted redemption (about 1.3e4) is negligible next to the accrued interest.
    close_tol(ev("PRICEMAT", vec![after(30.0), after(120.0), n(issue), n(1e307), n(1e305), n(3.0)]), -(1e307 * (3000.0 / 365.0)), 1e-12);
    // Controls from the report that were already finite stay unchanged.
    let control = 100.0 * (1.0 + 1e306 * (120.0 / 360.0)) / (1.0 + 1e305 * (90.0 / 360.0)) - 100.0 * 1e306 * (30.0 / 360.0);
    close_tol(ev("PRICEMAT", vec![after(30.0), after(120.0), n(issue), n(1e306), n(1e305), n(2.0)]), control, 1e-12);
    let control = 100.0 * (1.0 + 1e307 * (60.0 / 360.0)) / (1.0 + 1e305 * (30.0 / 360.0)) - 100.0 * 1e307 * (30.0 / 360.0);
    close_tol(ev("PRICEMAT", vec![after(30.0), after(60.0), n(issue), n(1e307), n(1e305), n(2.0)]), control, 1e-12);
}

#[test]
fn securities() {
    close_tol(ev("DISC", vec![d(2007, 1, 25), d(2007, 6, 15), n(97.975), n(100.0), n(1.0)]), 0.052420213, 1e-8);
    close_tol(ev("PRICEDISC", vec![d(2008, 2, 16), d(2008, 3, 1), n(0.0525), n(100.0), n(2.0)]), 99.79583333, 1e-9);
    close_tol(ev("YIELDDISC", vec![d(2008, 2, 16), d(2008, 3, 1), n(99.795), n(100.0), n(2.0)]), 0.052823, 1e-5);
    close_tol(ev("INTRATE", vec![d(2008, 2, 15), d(2008, 5, 15), n(1000000.0), n(1014420.0), n(2.0)]), 0.05768, 1e-9);
    close_tol(ev("RECEIVED", vec![d(2008, 2, 15), d(2008, 5, 15), n(1000000.0), n(0.0575), n(2.0)]), 1014584.654, 1e-9);
    is_err(ev("DISC", vec![d(2008, 2, 15), d(2008, 1, 15), n(97.0), n(100.0)]), CellError::Num);
    close_tol(ev("TBILLPRICE", vec![d(2008, 3, 31), d(2008, 6, 1), n(0.09)]), 98.45, 1e-12);
    close_tol(ev("TBILLYIELD", vec![d(2008, 3, 31), d(2008, 6, 1), n(98.45)]), 0.091417, 1e-6);
    close_tol(ev("TBILLEQ", vec![d(2008, 3, 31), d(2008, 6, 1), n(0.0914)]), 0.094151, 1e-6);
    is_err(ev("TBILLPRICE", vec![d(2008, 3, 31), d(2009, 6, 1), n(0.09)]), CellError::Num);
    // #4080: a discount that drives the price to zero or below is rejected on the short branch too.
    is_err(ev("TBILLEQ", vec![d(2023, 1, 1), d(2023, 7, 2), n(2.0)]), CellError::Num);
    is_err(ev("TBILLEQ", vec![d(2023, 1, 1), d(2023, 7, 1), n(2.0)]), CellError::Num);
    close_tol(ev("TBILLEQ", vec![d(2023, 1, 1), d(2023, 6, 30), n(1.0)]), 2.0277777777777777, 1e-12);
    close_tol(ev("ACCRINTM", vec![d(2008, 4, 1), d(2008, 6, 15), n(0.1), n(1000.0), n(3.0)]), 20.54794521, 1e-9);
    is_err(ev("ACCRINTM", vec![d(2008, 6, 15), d(2008, 4, 1), n(0.1)]), CellError::Num);
    // #4098: the actual/actual average year over 1900..=1901 is 365, not 365.5 (fictitious 29 Feb 1900).
    close_tol(ev("ACCRINTM", vec![d(1900, 3, 1), d(1901, 3, 2), n(0.05), n(1000.0), n(1.0)]), 50.136_986_301_369_866, 1e-9);
    close_tol(ev("ACCRINT", vec![d(2008, 3, 1), d(2008, 8, 31), d(2008, 5, 1), n(0.1), n(1000.0), n(2.0), n(0.0)]), 16.66666667, 1e-9);
    close_tol(ev("ACCRINT", vec![d(2008, 3, 5), d(2008, 8, 31), d(2008, 5, 1), n(0.1), n(1000.0), n(2.0), n(0.0), b(false)]), 15.55555556, 1e-9);
    close_tol(ev("PRICEMAT", vec![d(2008, 2, 15), d(2008, 4, 13), d(2007, 11, 11), n(0.061), n(0.061), n(0.0)]), 99.98449888, 1e-9);
    close_tol(ev("YIELDMAT", vec![d(2008, 3, 15), d(2008, 11, 3), d(2007, 11, 8), n(0.0625), n(100.0123), n(0.0)]), 0.060954, 1e-6);
    close_tol(ev("PRICE", vec![d(2008, 2, 15), d(2017, 11, 15), n(0.0575), n(0.065), n(100.0), n(2.0), n(0.0)]), 94.63436, 1e-7);
    close_tol(ev("YIELD", vec![d(2008, 2, 15), d(2016, 11, 15), n(0.0575), n(95.04287), n(100.0), n(2.0), n(0.0)]), 0.065, 1e-6);
    is_err(ev("PRICE", vec![d(2008, 2, 15), d(2017, 11, 15), n(-0.01), n(0.065), n(100.0), n(2.0)]), CellError::Num);
    close_tol(ev("DURATION", vec![d(2018, 7, 1), d(2048, 1, 1), n(0.08), n(0.09), n(2.0), n(1.0)]), 10.9191453, 1e-8);
    close_tol(ev("MDURATION", vec![d(2008, 1, 1), d(2016, 1, 1), n(0.08), n(0.09), n(2.0), n(1.0)]), 5.73567, 1e-6);
    // A one-coupon bond uses the closed form for yield; PRICE and YIELD invert each other.
    let p = ev("PRICE", vec![d(2008, 2, 15), d(2008, 6, 15), n(0.05), n(0.04), n(100.0), n(2.0)]);
    let pv = match p {
        Value::Number(x) => x,
        _ => panic!(),
    };
    close_tol(ev("YIELD", vec![d(2008, 2, 15), d(2008, 6, 15), n(0.05), n(pv), n(100.0), n(2.0)]), 0.04, 1e-9);
}

/// Under US 30/360 the settlement-to-maturity interval is the issue-to-maturity count less the
/// issue-to-settlement count, so a 30th-to-31st span still counts one day (issue #4093).
#[test]
fn maturity_securities_count_us_30_360_from_issue() {
    let (s, m, i) = (d(2025, 1, 30), d(2025, 1, 31), d(2025, 1, 29));
    close_tol(ev("PRICEMAT", vec![s.clone(), m.clone(), i.clone(), n(0.0), n(3.6), n(0.0)]), 99.00990099009901, 1e-9);
    close_tol(ev("PRICEMAT", vec![s.clone(), m.clone(), i.clone(), n(0.05), n(0.04), n(0.0)]), 100.00277592613166, 1e-9);
    close_tol(ev("YIELDMAT", vec![s, m, i, n(0.05), n(100.0), n(0.0)]), 0.0499930565199356, 1e-9);
    let (s, m, i) = (d(2025, 12, 30), d(2025, 12, 31), d(2025, 12, 29));
    close_tol(ev("PRICEMAT", vec![s, m, i, n(0.0), n(3.6), n(0.0)]), 99.00990099009901, 1e-9);
    // Controls that already agreed: basis 2, and a February 1 maturity under basis 0.
    let (s, m, i) = (d(2025, 1, 30), d(2025, 1, 31), d(2025, 1, 29));
    close_tol(ev("PRICEMAT", vec![s, m, i, n(0.0), n(3.6), n(2.0)]), 99.00990099009901, 1e-9);
    let (s, m, i) = (d(2025, 1, 30), d(2025, 2, 1), d(2025, 1, 29));
    close_tol(ev("PRICEMAT", vec![s, m, i, n(0.0), n(3.6), n(0.0)]), 99.00990099009901, 1e-9);
}

/// #4094: distinct dates can have zero 30/360 days between settlement and
/// maturity; Excel returns a zero yield rather than #NUM!.
#[test]
fn yieldmat_zero_30_360_days_is_zero() {
    close_tol(ev("YIELDMAT", vec![d(2025, 1, 30), d(2025, 1, 31), d(2025, 1, 29), n(0.05), n(100.0), n(4.0)]), 0.0, 0.0);
    close_tol(ev("YIELDMAT", vec![d(2025, 1, 30), d(2025, 1, 31), d(2025, 1, 29), n(0.05), n(95.0), n(4.0)]), 0.0, 0.0);
    close_tol(ev("YIELDMAT", vec![d(2025, 5, 30), d(2025, 5, 31), d(2025, 4, 30), n(0.05), n(100.0), n(0.0)]), 0.0, 0.0);
    close_tol(ev("YIELDMAT", vec![d(2025, 5, 30), d(2025, 5, 31), d(2025, 4, 30), n(0.05), n(100.0), n(2.0)]), 0.04979253112033974, 1e-15);
    // A non-positive price and equal dates stay errors.
    is_err(ev("YIELDMAT", vec![d(2025, 1, 30), d(2025, 1, 31), d(2025, 1, 29), n(0.05), n(0.0), n(4.0)]), CellError::Num);
    is_err(ev("YIELDMAT", vec![d(2025, 1, 30), d(2025, 1, 30), d(2025, 1, 29), n(0.05), n(100.0), n(4.0)]), CellError::Num);
}

/// #4076: Excel solves YIELD and ODDFYIELD with Newton's method. Where a step lands at or next to
/// a yield of -frequency, Excel returns #NUM! even though a negative root exists. Nearby negative
/// and positive yields still solve (values observed in Excel 16.0, as reported in the issue).
#[test]
fn yield_is_num_where_newton_cannot_reach_a_negative_root() {
    let y = |red: f64| vec![d(2024, 1, 15), d(2025, 6, 30), n(0.05), n(100.0), n(red), n(2.0), n(0.0)];
    is_err(ev("YIELD", y(1.0)), CellError::Num);
    is_err(ev("YIELD", y(20.0)), CellError::Num);
    close_tol(ev("YIELD", y(50.0)), -0.3593997503048532, 1e-10);
    close_tol(ev("YIELD", y(100.0)), 0.04998309857274827, 1e-10);
    let of = |red: f64| vec![d(2023, 2, 1), d(2025, 7, 1), d(2022, 1, 1), d(2023, 7, 1), n(0.05), n(100.0), n(red), n(2.0), n(0.0)];
    is_err(ev("ODDFYIELD", of(1.0)), CellError::Num);
    is_err(ev("ODDFYIELD", of(5.0)), CellError::Num);
    close_tol(ev("ODDFYIELD", of(50.0)), -0.19890043031234195, 1e-10);
    close_tol(ev("ODDFYIELD", of(100.0)), 0.04953301837965257, 1e-10);
    // A first step to -1.999984 leaves the next slope overflowing to -infinity; the step then
    // moves nowhere and must not be read as convergence.
    is_err(ev("YIELD", vec![d(2024, 1, 1), d(2054, 1, 1), n(0.0002), n(100.0), n(1.32952106), n(2.0), n(0.0)]), CellError::Num);
}

/// Excel returns 0 at the exact zero-price discount boundary, where `discount * DSM == 360`:
/// TBILLPRICE's price and TBILLEQ's denominator both reach zero there, and neither is an error
/// (#4079). Either side of the boundary is unchanged.
#[test]
fn tbill_zero_price_discount_boundary_matches_excel() {
    let s = serial_from_ymd(DateSystem::D1900, 2023, 1, 1).unwrap();
    let at = |f: &str, discount: f64| ev(f, vec![n(s), n(s + 180.0), n(discount)]);
    close(at("TBILLPRICE", 2.0), 0.0);
    close(at("TBILLEQ", 2.0), 0.0);
    // The boundary is exact for every settlement serial, including the 1900 system's first days.
    for start in [0.0, 1.0, 59.0, 60.0] {
        close(ev("TBILLPRICE", vec![n(start), n(start + 180.0), n(2.0)]), 0.0);
        close(ev("TBILLEQ", vec![n(start), n(start + 180.0), n(2.0)]), 0.0);
    }
    // Controls: ordinary discounts on either side still give the documented results.
    close_tol(at("TBILLPRICE", 0.05), 97.5, 1e-12);
    close(at("TBILLPRICE", 1.0), 50.0);
    close_tol(at("TBILLEQ", 0.05), 0.051994301994301995, 1e-15);
    close_tol(at("TBILLEQ", 1.0), 2.0277777777777777, 1e-15);
}

fn number(v: Value) -> f64 {
    match v {
        Value::Number(x) => x,
        other => panic!("expected a number, got {other:?}"),
    }
}

/// A negative fractional basis is #NUM!, not truncation toward zero (#4058).
#[test]
fn negative_fractional_basis_is_rejected() {
    let price = |basis: f64| ev("PRICE", vec![d(2024, 1, 15), d(2025, 6, 30), n(0.05), n(0.04), n(100.0), n(2.0), n(basis)]);
    is_err(price(-0.9), CellError::Num);
    is_err(ev("COUPDAYS", vec![d(2011, 1, 25), d(2011, 11, 15), n(2.0), n(-0.9)]), CellError::Num);
    is_err(ev("PRICEMAT", vec![d(2008, 2, 15), d(2008, 4, 13), d(2007, 11, 11), n(0.061), n(0.061), n(-0.9)]), CellError::Num);
    is_err(ev("ACCRINTM", vec![d(2008, 4, 1), d(2008, 6, 15), n(0.1), n(1000.0), n(-0.5)]), CellError::Num);
    // Controls: a positive fraction still truncates to basis 0, and -1 is still #NUM!.
    close_tol(price(0.9), 101.40114791702759, 1e-9);
    close_tol(price(0.0), 101.40114791702759, 1e-9);
    close(ev("COUPDAYS", vec![d(2011, 1, 25), d(2011, 11, 15), n(2.0), n(0.9)]), 180.0);
    is_err(price(-1.0), CellError::Num);
}

#[test]
fn odd_periods() {
    // The worked examples on Microsoft's function pages (results as printed there).
    let first = |x: f64, rest: &[f64]| {
        let mut a = vec![d(2008, 11, 11), d(2021, 3, 1), d(2008, 10, 15), d(2009, 3, 1), n(x)];
        a.extend(rest.iter().map(|v| n(*v)));
        a
    };
    close_tol(ev("ODDFPRICE", first(0.0785, &[0.0625, 100.0, 2.0, 1.0])), 113.60, 0.005 / 113.6);
    close_tol(ev("ODDFYIELD", first(0.0575, &[84.50, 100.0, 2.0, 0.0])), 0.0772, 0.00005);
    let lp = vec![d(2008, 2, 7), d(2008, 6, 15), d(2007, 10, 15), n(0.0375), n(0.0405), n(100.0), n(2.0), n(0.0)];
    close_tol(ev("ODDLPRICE", lp), 99.88, 0.005 / 99.88);
    let ly = vec![d(2008, 4, 20), d(2008, 6, 15), d(2007, 12, 24), n(0.0375), n(99.875), n(100.0), n(2.0), n(0.0)];
    close_tol(ev("ODDLYIELD", ly), 0.04519, 0.000005);

    // Yield → price → yield, for a short and a long odd first period and a long odd last period.
    for (issue, basis) in [(d(2008, 10, 15), 0.0), (d(2007, 1, 20), 1.0), (d(2008, 1, 31), 3.0)] {
        let args = |x: f64| vec![d(2008, 11, 11), d(2021, 3, 1), issue.clone(), d(2009, 3, 1), n(0.06), n(x), n(100.0), n(2.0), n(basis)];
        let p = number(ev("ODDFPRICE", args(0.05)));
        close_tol(ev("ODDFYIELD", args(p)), 0.05, 1e-9);
    }
    let last = |x: f64| vec![d(2009, 2, 1), d(2009, 12, 15), d(2008, 3, 15), n(0.04), n(x), n(100.0), n(4.0), n(1.0)];
    let p = number(ev("ODDLPRICE", last(0.07)));
    close_tol(ev("ODDLYIELD", last(p)), 0.07, 1e-9);

    // Argument checks: frequency, basis, date order, negative yield, non-positive price.
    is_err(ev("ODDFPRICE", first(0.0785, &[0.0625, 100.0, 3.0, 1.0])), CellError::Num);
    is_err(ev("ODDFPRICE", first(0.0785, &[0.0625, 100.0, 2.0, 5.0])), CellError::Num);
    is_err(ev("ODDFPRICE", first(0.0785, &[-0.01, 100.0, 2.0, 1.0])), CellError::Num);
    is_err(ev("ODDFYIELD", first(0.0575, &[0.0, 100.0, 2.0, 0.0])), CellError::Num);
    is_err(ev("ODDFPRICE", vec![d(2009, 4, 1), d(2021, 3, 1), d(2008, 10, 15), d(2009, 3, 1), n(0.07), n(0.06), n(100.0), n(2.0)]), CellError::Num);
    is_err(ev("ODDLPRICE", vec![d(2007, 10, 1), d(2008, 6, 15), d(2007, 10, 15), n(0.0375), n(0.0405), n(100.0), n(2.0)]), CellError::Num);
    is_err(ev("ODDLYIELD", vec![d(2008, 4, 20), d(2008, 6, 15), d(2007, 12, 24), n(0.0375), n(-1.0), n(100.0), n(2.0)]), CellError::Num);
    is_err(
        ev("ODDFPRICE", first(0.0785, &[0.0625, 100.0, 2.0, 1.0]).into_iter().take(4).chain([t("x"), n(0.06), n(100.0), n(2.0)]).collect()),
        CellError::Value,
    );
}

/// Actual/360 and actual/365 odd periods (#3959). Excel measures an odd last period's quasi-coupon
/// periods by their actual length, and counts each whole quasi-coupon period of a long odd first
/// period as one period. Expected values are Excel's, from the issue.
#[test]
fn odd_periods_on_actual_day_bases_follow_excel() {
    let last = |basis: f64| vec![d(2023, 2, 1), d(2023, 4, 1), d(2023, 1, 1), n(0.05), n(0.04), n(100.0), n(1.0), n(basis)];
    for basis in [1.0, 2.0, 3.0] {
        close_tol(ev("ODDLPRICE", last(basis)), 100.157877308959, 1e-12);
    }
    let first = |basis: f64| vec![d(2023, 2, 1), d(2025, 7, 1), d(2022, 1, 1), d(2023, 7, 1), n(0.05), n(0.04), n(100.0), n(2.0), n(basis)];
    close_tol(ev("ODDFPRICE", first(2.0)), 102.126937578431, 1e-12);
    // The basis-1 control already matched Excel and stays put.
    close_tol(ev("ODDFPRICE", first(1.0)), 102.194911009281, 1e-12);
    // The yields invert the corrected prices.
    let p = number(ev("ODDFPRICE", first(2.0)));
    let mut fy = first(2.0);
    fy[5] = n(p);
    close_tol(ev("ODDFYIELD", fy), 0.04, 1e-9);
    let mut ly = last(2.0);
    ly[4] = n(100.157877308959);
    close_tol(ev("ODDLYIELD", ly), 0.04, 1e-9);
}

#[test]
fn odd_last_rejects_a_last_interest_before_the_first_maturity_anniversary_of_1900() {
    // #4074: Excel returns #NUM! when the maturity-anchored coupon date on or before
    // last_interest would fall before 1900 (serials 1 and 61 here); serial 180 still prices.
    let price = |last: f64| ev("ODDLPRICE", vec![d(2023, 2, 1), d(2023, 4, 1), n(last), n(0.05), n(0.04), n(100.0), n(1.0), n(0.0)]);
    let yld = |last: f64| ev("ODDLYIELD", vec![d(2023, 2, 1), d(2023, 4, 1), n(last), n(0.05), n(100.0), n(100.0), n(1.0), n(0.0)]);
    for last in [1.0, 61.0] {
        is_err(price(last), CellError::Num);
        is_err(yld(last), CellError::Num);
    }
    close_tol(price(180.0), 96.10623620309059, 1e-10);
    close_tol(yld(180.0), 0.007013032552159747, 1e-10);
}

/// The #4074 coupon-date rule was observed in the 1900 date system only. In the 1904 system the
/// maturity-anchored probe can reach a year the calendar cannot represent, so a last_interest
/// early in 1904 still prices instead of returning #NUM!.
#[test]
fn odd_last_keeps_its_1904_results() {
    let d4 = |y, m, dd| n(serial_from_ymd(DateSystem::D1904, y, m, dd).unwrap());
    let ev4 = |name: &str, args: Vec<Arg>| {
        let mut ctx = TestCtx { sys: DateSystem::D1904, ..TestCtx::default() };
        crate::call(crate::lookup(name).unwrap(), &args, &mut ctx)
    };
    let args = |x: f64| vec![d4(1904, 2, 1), d4(1905, 4, 1), d4(1904, 1, 15), n(0.05), n(x), n(100.0), n(1.0), n(0.0)];
    let p = number(ev4("ODDLPRICE", args(0.04)));
    assert!(p.is_finite());
    close_tol(ev4("ODDLYIELD", args(p)), 0.04, 1e-9);
    assert!(number(ev4("ODDLYIELD", args(100.0))).is_finite());
}

#[test]
fn odd_periods_survive_hostile_input() {
    // Quarterly quasi-periods across the whole date range, huge rates and yields: a value or
    // an error, never a panic or a hang.
    let wide = |x: f64, y: f64| vec![n(2_957_000.0), n(2_958_465.0), n(400.0), n(2_957_900.0), n(x), n(y), n(1e300), n(4.0), n(1.0)];
    for (x, y) in [(0.05, 0.05), (1e300, 1e300), (0.0, 1e-300)] {
        let _ = ev("ODDFPRICE", wide(x, y));
        let _ = ev("ODDFYIELD", wide(x, y));
    }
    // The long walk itself works: settled early in an odd first period of ~32,000 quarters,
    // a small yield round-trips.
    let long = |y: f64| vec![n(500.0), n(2_958_465.0), n(400.0), n(2_957_900.0), n(0.05), n(y), n(100.0), n(4.0), n(1.0)];
    let p = number(ev("ODDFPRICE", long(0.0001)));
    close_tol(ev("ODDFYIELD", long(p)), 0.0001, 1e-9);
    let last = |x: f64, y: f64| vec![n(2_958_000.0), n(2_958_465.0), n(400.0), n(x), n(y), n(1e300), n(4.0), n(1.0)];
    for (x, y) in [(0.05, 0.05), (1e300, 1e300), (0.0, f64::MAX)] {
        let _ = ev("ODDLPRICE", last(x, y));
        let _ = ev("ODDLYIELD", last(x, y));
    }
    is_err(ev("ODDFPRICE", vec![n(-5.0), n(1e20), n(0.0), n(1e10), n(0.05), n(0.05), n(100.0), n(2.0)]), CellError::Num);
}

#[test]
fn euroconvert() {
    // The examples on Microsoft's EUROCONVERT page.
    let ec = |x: f64, s: &str, tg: &str, rest: Vec<Arg>| {
        let mut a = vec![n(x), t(s), t(tg)];
        a.extend(rest);
        ev("EUROCONVERT", a)
    };
    close(ec(1.2, "DEM", "EUR", vec![]), 0.61);
    close(ec(1.0, "FRF", "EUR", vec![b(true), n(3.0)]), 0.152);
    close(ec(1.0, "FRF", "EUR", vec![b(false), n(3.0)]), 0.15);
    close(ec(1.0, "FRF", "DEM", vec![b(true), n(3.0)]), 0.29728616);
    // Euro to a member currency rounds to the target's calculation precision (lira: 0).
    close(ec(10.0, "eur", "ITL", vec![]), 19363.0);
    close(ec(100.0, "EUR", "IEP", vec![b(true)]), 78.7564);
    // Same currency returns the number untouched.
    close(ec(1.23456, "DEM", "DEM", vec![]), 1.23456);
    // Unknown codes and a triangulation precision below 3 are #VALUE!.
    is_err(ec(1.0, "USD", "EUR", vec![]), CellError::Value);
    is_err(ec(1.0, "FRF", "DEM", vec![b(true), n(2.0)]), CellError::Value);
    // Hostile magnitudes give a number or #NUM!, never a panic.
    is_err(ec(f64::MAX, "EUR", "ITL", vec![]), CellError::Num);
    close(ec(1.0, "FRF", "DEM", vec![b(true), n(1e300)]), 1.95583 / 6.55957);
}

#[test]
fn lifting() {
    let v = ev("SLN", vec![av(row(&[100.0, 200.0])), n(0.0), n(10.0)]);
    assert_eq!(rows_of(&v), vec![vec![nv(10.0), nv(20.0)]]);
    is_err(ev("PMT", vec![t("abc"), n(1.0), n(1.0)]), CellError::Value);
    is_err(ev("PMT", vec![e(CellError::NA), n(1.0), n(1.0)]), CellError::NA);
}

#[test]
fn securities_read_dates_in_the_1904_system() {
    let d4 = |y, m, dd| n(serial_from_ymd(DateSystem::D1904, y, m, dd).unwrap());
    let ev4 = |name: &str, args: Vec<Arg>| {
        let mut ctx = TestCtx { sys: DateSystem::D1904, ..TestCtx::default() };
        crate::call(crate::lookup(name).unwrap(), &args, &mut ctx)
    };
    let (s, m) = (d4(2011, 3, 15), d4(2011, 11, 30));
    close(ev4("COUPNCD", vec![s.clone(), m.clone(), n(2.0)]), 39232.0);
    close(ev4("COUPPCD", vec![s.clone(), m.clone(), n(4.0), n(0.0)]), 39140.0);
    close(ev4("COUPDAYBS", vec![s.clone(), m.clone(), n(4.0), n(0.0)]), 15.0);
    let accrint = vec![d4(2008, 3, 1), d4(2008, 8, 31), d4(2008, 5, 1), n(0.1), n(1000.0), n(2.0), n(1.0)];
    close_tol(ev4("ACCRINT", accrint), 16.576086956522, 1e-9);
    // Results that already matched Excel keep matching.
    let semi = |name| ev4(name, vec![s.clone(), m.clone(), n(2.0), n(0.0)]);
    close(semi("COUPPCD"), 39050.0);
    close(semi("COUPDAYS"), 180.0);
    close(semi("COUPDAYBS"), 105.0);
    close(semi("COUPDAYSNC"), 75.0);
    close(semi("COUPNUM"), 2.0);
    let price = vec![s.clone(), m.clone(), n(0.0575), n(0.065), n(100.0), n(2.0), n(0.0)];
    close_tol(ev4("PRICE", price), 99.47768286339101, 1e-9);
    close_tol(ev4("DURATION", vec![s, m, n(0.08), n(0.09), n(2.0), n(0.0)]), 0.6890136809022, 1e-9);
    let odd = vec![d4(2008, 11, 11), d4(2021, 3, 1), d4(2008, 10, 15), d4(2009, 3, 1), n(0.0785), n(0.0625), n(100.0), n(2.0), n(1.0)];
    close_tol(ev4("ODDFPRICE", odd), 113.597717474079, 1e-9);
}

#[test]
fn accrint_false_before_a_distant_first_interest_starts_at_the_period_before_it() {
    // #4075: issue more than a coupon period before first_interest, settlement before it.
    let a = |iy, fy, sy, flag: Arg| ev("ACCRINT", vec![d(iy, 1, 1), d(fy, 7, 1), d(sy, 2, 1), n(0.05), n(1000.0), n(2.0), n(0.0), flag]);
    close_tol(a(2022, 2023, 2023, b(false)), 4.166666666666666, 1e-10);
    close_tol(a(2022, 2023, 2023, n(0.0)), 4.166666666666666, 1e-10);
    close_tol(a(2021, 2024, 2023, b(false)), -45.83333333333333, 1e-10);
    close_tol(a(2021, 2024, 2023, n(0.0)), -45.83333333333333, 1e-10);
    // Controls: TRUE keeps issue-to-settlement accrual; an ordinary first period is unchanged.
    close_tol(a(2022, 2023, 2023, b(true)), 54.16666666666667, 1e-10);
    close_tol(a(2021, 2024, 2023, n(1.0)), 104.16666666666667, 1e-10);
    close_tol(a(2023, 2023, 2023, b(false)), 4.166666666666666, 1e-10);
    close_tol(a(2023, 2023, 2023, b(true)), 4.166666666666666, 1e-10);
}

#[test]
fn accrint_false_after_first_interest_accrues_from_issue() {
    // #3955: FALSE still accrues from issue to settlement once settlement passes first_interest.
    let call = |settle: Arg, flag: Arg| ev("ACCRINT", vec![d(2023, 1, 1), d(2023, 7, 1), settle, n(0.1), n(1000.0), n(2.0), n(0.0), flag]);
    close_tol(call(d(2023, 10, 1), b(false)), 75.0, 1e-10);
    close_tol(call(d(2023, 10, 1), n(0.0)), 75.0, 1e-10);
    close_tol(call(d(2023, 10, 1), b(true)), 75.0, 1e-10);
    // Multi-period settlement after first_interest also accrues from issue.
    close_tol(call(d(2024, 4, 1), b(false)), 125.0, 1e-10);
    close_tol(call(d(2024, 4, 1), b(true)), 125.0, 1e-10);
    // Invalid calc_method is still checked even when settlement follows first_interest.
    is_err(call(d(2023, 10, 1), t("bad")), CellError::Value);
}

#[test]
fn accrint_false_after_a_distant_first_interest_starts_at_the_period_before_it() {
    // FALSE keeps the start one period before first_interest on and after that coupon (Excel: 37.5).
    let call = |settle: Arg, flag: Arg| ev("ACCRINT", vec![d(2022, 1, 1), d(2023, 7, 1), settle, n(0.05), n(1000.0), n(2.0), n(0.0), flag]);
    close_tol(call(d(2023, 7, 1), b(false)), 25.0, 1e-10);
    close_tol(call(d(2023, 10, 1), b(false)), 37.5, 1e-10);
    close_tol(call(d(2023, 10, 1), b(true)), 87.5, 1e-10);
}

#[test]
fn accrint_false_with_issue_on_an_early_first_interest_accrues_from_issue() {
    // Issue on first_interest in March 1900: the period before it (September 1899) is never looked up.
    let r = ev("ACCRINT", vec![d(1900, 3, 1), d(1900, 3, 1), d(1900, 6, 1), n(0.05), n(1000.0), n(2.0), n(0.0), b(false)]);
    close_tol(r, 12.5, 1e-10);
}

#[test]
fn accrint_rejects_a_first_interest_that_truncates_to_zero() {
    // #4073
    for first in [0.0, 0.5, 0.999] {
        is_err(ev("ACCRINT", vec![d(2023, 1, 1), n(first), d(2023, 2, 1), n(0.05), n(1000.0), n(2.0), n(0.0)]), CellError::Num);
    }
}

/// In the 1904 date system serial 0 is 1904-01-01, a real date, so a first_interest of 0 is used.
#[test]
fn accrint_accepts_a_first_interest_of_serial_zero_in_the_1904_system() {
    let d4 = |y, m, dd| n(serial_from_ymd(DateSystem::D1904, y, m, dd).unwrap());
    let mut ctx = TestCtx { sys: DateSystem::D1904, ..TestCtx::default() };
    for first in [0.0, 0.5] {
        let args = vec![d4(1904, 2, 1), n(first), d4(1904, 4, 1), n(0.06), n(1000.0), n(2.0), n(0.0)];
        close_tol(crate::call(crate::lookup("ACCRINT").unwrap(), &args, &mut ctx), 10.0, 1e-9);
    }
}

/// Issue #3955: with calc_method FALSE and settlement after the first interest date, Excel still
/// accrues from issue (75, the same as TRUE), not just from the coupon date before settlement (25).
#[test]
fn accrint_calc_method_false_keeps_accrual_before_the_last_coupon() {
    let args = |m: bool| vec![d(2023, 1, 1), d(2023, 7, 1), d(2023, 10, 1), n(0.1), n(1000.0), n(2.0), n(0.0), b(m)];
    close_tol(ev("ACCRINT", args(true)), 75.0, 1e-9);
    close_tol(ev("ACCRINT", args(false)), 75.0, 1e-9);
}

/// With an issue date well before first_interest, FALSE starts one coupon period before
/// first_interest (37.5 in Excel), not at issue (87.5) or the last coupon (12.5).
#[test]
fn accrint_calc_method_false_starts_one_period_before_first_interest() {
    let args = |m: bool| vec![d(2022, 1, 1), d(2023, 7, 1), d(2023, 10, 1), n(0.05), n(1000.0), n(2.0), n(0.0), b(m)];
    close_tol(ev("ACCRINT", args(false)), 37.5, 1e-9);
    close_tol(ev("ACCRINT", args(true)), 87.5, 1e-9);
}

/// Settlement before the coupon one period before first_interest: FALSE returns the accrual from
/// settlement to that coupon with a minus sign, as Excel does (#4075), where TRUE accrues from
/// issue; settlement on that coupon gives 0. (The test name predates this rule: FALSE no longer
/// matches TRUE here.)
#[test]
fn accrint_calc_method_false_settling_before_the_start_matches_true() {
    let args = |s: i64, m: bool| vec![d(2022, 1, 1), d(2023, 7, 1), d(2022, s, 1), n(0.05), n(1000.0), n(2.0), n(0.0), b(m)];
    // Start 2023-01-01, settlement 2022-10-01: three months back.
    close_tol(ev("ACCRINT", args(10, false)), -12.5, 1e-9);
    close_tol(ev("ACCRINT", args(10, true)), 37.5, 1e-9);
    // Settlement exactly on the start (2023-01-01).
    let on_start = |m: bool| vec![d(2022, 1, 1), d(2023, 7, 1), d(2023, 1, 1), n(0.05), n(1000.0), n(2.0), n(0.0), b(m)];
    close_tol(ev("ACCRINT", on_start(false)), 0.0, 1e-9);
    close_tol(ev("ACCRINT", on_start(true)), 50.0, 1e-9);
    // The #4075 report: issue far before first_interest, settlement 11 months before the start.
    let far = |m: bool| vec![d(2021, 1, 1), d(2024, 7, 1), d(2023, 2, 1), n(0.05), n(1000.0), n(2.0), n(0.0), b(m)];
    close_tol(ev("ACCRINT", far(false)), -45.833333333333336, 1e-9);
    close_tol(ev("ACCRINT", far(true)), 104.16666666666667, 1e-9);
}

/// The next coupon is only needed while accruing: settlement before the last representable coupon
/// date is not an error because the following coupon falls after 9999-12-31.
#[test]
fn accrint_does_not_look_past_the_last_coupon_needed() {
    for m in [true, false] {
        let args = vec![d(9999, 1, 1), d(9999, 6, 1), d(9999, 3, 1), n(0.05), n(1000.0), n(2.0), n(0.0), b(m)];
        close_tol(ev("ACCRINT", args), 1000.0 * 0.05 / 2.0 * (60.0 / 180.0), 1e-9);
    }
}

/// A coupon before the date system's first day has no serial. FALSE must not turn that into #NUM!
/// when the accrual starts after it, in the 1900 system (issue on the first day) and in the 1904
/// system (the period before the first coupon is measured on the calendar for basis 1).
#[test]
fn accrint_calc_method_false_with_the_preceding_coupon_before_the_epoch() {
    let args = |m: bool| vec![d(1900, 1, 1), d(1900, 7, 31), d(1901, 10, 1), n(0.1), n(1000.0), n(2.0), n(0.0), b(m)];
    close_tol(ev("ACCRINT", args(false)), 50.0 * (3.0 + 61.0 / 180.0), 1e-9);

    let d4 = |y, m, dd| n(serial_from_ymd(DateSystem::D1904, y, m, dd).unwrap());
    let call4 = |basis: f64, m: bool| {
        let args = vec![d4(1904, 1, 1), d4(1904, 3, 1), d4(1904, 9, 1), n(0.1), n(1000.0), n(2.0), n(basis), b(m)];
        let mut ctx = TestCtx { sys: DateSystem::D1904, ..TestCtx::default() };
        crate::call(crate::lookup("ACCRINT").unwrap(), &args, &mut ctx)
    };
    // The 1900 system counts the fictitious 1900-02-29, so the period before 1900-03-01 has 182 days.
    let feb = vec![d(1900, 1, 1), d(1900, 3, 1), d(1900, 9, 1), n(0.1), n(1000.0), n(2.0), n(1.0), b(false)];
    close_tol(ev("ACCRINT", feb), 50.0 * (60.0 / 182.0 + 1.0), 1e-9);
    // 1903-09-01 to 1904-03-01 is 182 days; the accrual covers the last 60 of them, then a full period.
    close_tol(call4(1.0, false), 50.0 * (60.0 / 182.0 + 1.0), 1e-9);
    close_tol(call4(1.0, true), 50.0 * (60.0 / 182.0 + 1.0), 1e-9);
    close_tol(call4(0.0, false), 50.0 * (2.0 / 6.0 + 1.0), 1e-9);
}

#[test]
fn received_errors_at_a_non_positive_denominator() {
    // #4085: 1 - discount * days / 365 is zero or below here. Dividing days by the year first
    // rounded it to a tiny positive number and returned about 9.007E18 instead of #NUM!.
    let rec = |days: i64, disc: f64, basis: f64| ev("RECEIVED", vec![d(2000, 1, 1), d(2000, 1, 1 + days), n(1000.0), n(disc), n(basis)]);
    is_err(rec(3, 365.0 / 3.0, 3.0), CellError::Num);
    is_err(rec(48, 365.0 / 48.0, 3.0), CellError::Num);
    is_err(rec(3, 365.0 / 3.0 * (1.0 + 2e-15), 3.0), CellError::Num);
    // Exact zero denominator: 360 days, Actual/360, discount 1.
    is_err(rec(360, 1.0, 2.0), CellError::Num);
    // Just below the limit stays a positive redemption.
    let x = number(rec(3, 365.0 / 3.0 * 0.999999, 3.0));
    assert!(x > 0.0 && x.is_finite(), "{x}");
    close_tol(Value::Number(x), 1000.0 / 1e-6, 1e-6);
}

#[test]
fn tbilleq_366_day_leap_year_matches_excel() {
    // 366-day bills spanning leap day use a 366-day year (t = 1.0), matching Excel.
    for (y0, y1) in [(2019, 2020), (2023, 2024), (2027, 2028)] {
        close_tol(ev("TBILLEQ", vec![d(y0, 3, 1), d(y1, 3, 1), n(0.05)]), 0.0528572777068281, 1e-12);
    }
    // 365-day bills (non-leap and leap-spanning) and 183-day bills still use dsm / 365.
    close_tol(ev("TBILLEQ", vec![d(2022, 3, 1), d(2023, 3, 1), n(0.05)]), 0.05270709977197674, 1e-12);
    close_tol(ev("TBILLEQ", vec![d(2023, 3, 2), d(2024, 3, 1), n(0.05)]), 0.05270709977197674, 1e-12);
    close_tol(ev("TBILLEQ", vec![d(2023, 9, 1), d(2024, 3, 2), n(0.05)]), 0.0520128354682795, 1e-12);
    close_tol(ev("TBILLEQ", vec![d(2022, 9, 1), d(2023, 3, 3), n(0.05)]), 0.0520128354682795, 1e-12);
}

#[test]
fn disc_basis_1_across_years_matches_excel() {
    let (s, m) = (d(2024, 3, 1), d(2025, 3, 1));
    close_tol(ev("DISC", vec![s.clone(), m.clone(), n(95.0), n(100.0), n(1.0)]), 0.05, 1e-12);
    close_tol(ev("INTRATE", vec![s.clone(), m.clone(), n(95.0), n(100.0), n(1.0)]), 0.05263157894736842, 1e-12);
    close_tol(ev("PRICEDISC", vec![s.clone(), m.clone(), n(0.05), n(100.0), n(1.0)]), 95.0, 1e-12);
    close_tol(ev("RECEIVED", vec![s.clone(), m.clone(), n(1000.0), n(0.05), n(1.0)]), 1052.6315789473684, 1e-10);
    close_tol(ev("YIELDDISC", vec![s, m, n(95.0), n(100.0), n(1.0)]), 0.05263157894736842, 1e-12);

    // Multi-year span (2023-01-31 to 2024-03-31): 425 actual days, average year 365.5.
    let (s2, m2) = (d(2023, 1, 31), d(2024, 3, 31));
    close_tol(ev("DISC", vec![s2.clone(), m2.clone(), n(95.0), n(100.0), n(1.0)]), 0.043, 1e-12);
    close_tol(ev("PRICEDISC", vec![s2, m2, n(0.05), n(100.0), n(1.0)]), 100.0 - 5.0 * (425.0 / 365.5), 1e-12);
}

#[test]
fn discount_securities_read_iso_date_text_in_the_1904_system() {
    // #4084: date text resolves in the workbook's date system, as DATEVALUE does.
    let d4 = |y, m, dd| n(serial_from_ymd(DateSystem::D1904, y, m, dd).unwrap());
    let ev4 = |name: &str, args: Vec<Arg>| {
        let mut ctx = TestCtx { sys: DateSystem::D1904, ..TestCtx::default() };
        crate::call(crate::lookup(name).unwrap(), &args, &mut ctx)
    };
    let disc = |name: &str, x: f64, y: f64| ev4(name, vec![t("2025-01-15"), d4(2025, 2, 14), n(x), n(y), n(2.0)]);
    close_tol(disc("DISC", 95.0, 100.0), 0.6000000000000005, 1e-12);
    close_tol(disc("INTRATE", 95.0, 100.0), 0.631578947368421, 1e-12);
    close_tol(disc("PRICEDISC", 0.05, 100.0), 99.58333333333333, 1e-12);
    close_tol(disc("RECEIVED", 1000.0, 0.05), 1004.18410041841, 1e-9);
    close_tol(disc("YIELDDISC", 95.0, 100.0), 0.631578947368421, 1e-12);
    // Maturity given as text gives the same result as the serial.
    let text_maturity = vec![d4(2025, 1, 15), t("2025-02-14"), n(0.05), n(100.0), n(3.0)];
    close_tol(ev4("PRICEDISC", text_maturity), 99.58904109589041, 1e-12);
}

/// Serial 0 is 1900-01-00 in Excel's 1900 calendar: 30/360 counts it as day 0, a day before
/// serial 1 (#4071). Serials 59, 60 (the fictitious 1900-02-29) and 61 stay as observed.
/// Values are Excel 16.0 (build 20527) results from the issue.
#[test]
fn thirty_360_counts_serial_0_as_day_0() {
    let m = d(2025, 6, 30);
    let s = d(2024, 1, 15);
    for (serial, disc, intrate, pricedisc, accrintm, pricemat, yieldmat) in [
        (0.0, 0.00039840637450199237, 0.0004193751310547284, -527.5, 6275.0, 67.19324146981614, 0.006942435637836217),
        (1.0, 0.00039841519289935626, 0.00041938441357826936, -527.4861111111111, 6274.861111111111, 67.19400699912501, 0.0069425695221197415),
        (59.0, 0.0003989184876556894, 0.0004199141975323042, -526.6944444444445, 6266.944444444444, 67.2376421697287, 0.006950209471590961),
        (60.0, 0.00039892732873828186, 0.0004199235039350332, -526.6805555555555, 6266.805555555556, 67.23840769903757, 0.006950343655880791),
        (61.0, 0.00039894501207916877, 0.000419942117978072, -526.6527777777778, 6266.527777777777, 67.23993875765541, 0.006950612040004662),
    ] {
        close_tol(ev("DISC", vec![n(serial), m.clone(), n(95.0), n(100.0), n(4.0)]), disc, 1e-10);
        close_tol(ev("INTRATE", vec![n(serial), m.clone(), n(95.0), n(100.0), n(4.0)]), intrate, 1e-10);
        close_tol(ev("YIELDDISC", vec![n(serial), m.clone(), n(95.0), n(100.0), n(4.0)]), intrate, 1e-10);
        close_tol(ev("PRICEDISC", vec![n(serial), m.clone(), n(0.05), n(100.0), n(4.0)]), pricedisc, 1e-10);
        close_tol(ev("ACCRINTM", vec![n(serial), m.clone(), n(0.05), n(1000.0), n(4.0)]), accrintm, 1e-10);
        close_tol(ev("PRICEMAT", vec![s.clone(), m.clone(), n(serial), n(0.05), n(0.04), n(4.0)]), pricemat, 1e-10);
        close_tol(ev("YIELDMAT", vec![s.clone(), m.clone(), n(serial), n(0.05), n(100.0), n(4.0)]), yieldmat, 1e-10);
    }
}

/// US/NASD 30/360 (basis 0) treats 1900-02-28 (serial 59) as the end of February but not the
/// fictitious 1900-02-29 (serial 60), which counts as day 29 (#4072). Values are Excel 16.0
/// (build 20527) results from the issue.
#[test]
fn us_30_360_does_not_end_february_on_serial_60() {
    let m = d(2025, 6, 30);
    let s = d(2024, 1, 15);
    for (serial, disc, intrate, pricedisc, accrintm, pricemat, yieldmat) in [
        (59.0, 0.00039893617021276626, 0.0004199328107502799, -526.6666666666666, 6266.666666666666, 67.23917322834643, 0.00695047784535181),
        (60.0, 0.00039892732873828186, 0.0004199235039350332, -526.6805555555555, 6266.805555555556, 67.23840769903757, 0.006950343655880791),
        (61.0, 0.00039894501207916877, 0.000419942117978072, -526.6527777777778, 6266.527777777777, 67.23993875765541, 0.006950612040004662),
    ] {
        close_tol(ev("DISC", vec![n(serial), m.clone(), n(95.0), n(100.0), n(0.0)]), disc, 1e-10);
        close_tol(ev("INTRATE", vec![n(serial), m.clone(), n(95.0), n(100.0), n(0.0)]), intrate, 1e-10);
        close_tol(ev("YIELDDISC", vec![n(serial), m.clone(), n(95.0), n(100.0), n(0.0)]), intrate, 1e-10);
        close_tol(ev("PRICEDISC", vec![n(serial), m.clone(), n(0.05), n(100.0), n(0.0)]), pricedisc, 1e-10);
        close_tol(ev("ACCRINTM", vec![n(serial), m.clone(), n(0.05), n(1000.0), n(0.0)]), accrintm, 1e-10);
        close_tol(ev("PRICEMAT", vec![s.clone(), m.clone(), n(serial), n(0.05), n(0.04), n(0.0)]), pricemat, 1e-10);
        close_tol(ev("YIELDMAT", vec![s.clone(), m.clone(), n(serial), n(0.05), n(100.0), n(0.0)]), yieldmat, 1e-10);
    }
}

/// Excel truncates ACCRINTM's dates to whole days and accrues nothing when issue equals
/// settlement, in every basis and both date systems; only issue after settlement is #NUM! (#4096).
#[test]
fn accrintm_equal_dates_accrue_zero() {
    let day = serial_from_ymd(DateSystem::D1900, 2025, 1, 15).unwrap();
    for basis in 0..=4 {
        close(ev("ACCRINTM", vec![n(day), n(day), n(0.05), n(1000.0), n(f64::from(basis))]), 0.0);
    }
    // Distinct times on the same day truncate to equal dates.
    close(ev("ACCRINTM", vec![n(day + 0.1), n(day + 0.9), n(0.05), n(1000.0), n(2.0)]), 0.0);
    close_tol(ev("ACCRINTM", vec![n(day), n(day + 1.0), n(0.05), n(1000.0), n(2.0)]), 0.1388888888888889, 1e-15);
    is_err(ev("ACCRINTM", vec![n(day + 1.0), n(day), n(0.05), n(1000.0), n(2.0)]), CellError::Num);
    // Equal dates do not excuse a zero rate or par, or an invalid basis.
    is_err(ev("ACCRINTM", vec![n(day), n(day), n(0.0), n(1000.0), n(2.0)]), CellError::Num);
    is_err(ev("ACCRINTM", vec![n(day), n(day), n(0.05), n(0.0), n(2.0)]), CellError::Num);
    is_err(ev("ACCRINTM", vec![n(day), n(day), n(0.05), n(1000.0), n(5.0)]), CellError::Num);

    let day4 = serial_from_ymd(DateSystem::D1904, 2025, 1, 15).unwrap();
    for basis in 0..=4 {
        let mut ctx = TestCtx { sys: DateSystem::D1904, ..TestCtx::default() };
        let args = vec![n(day4), n(day4), n(0.05), n(1000.0), n(f64::from(basis))];
        close(crate::call(crate::lookup("ACCRINTM").unwrap(), &args, &mut ctx), 0.0);
    }
}

/// #4077: IPMT/PPMT take a period up to (not including) nper + 1, so the last part-period of a
/// fractional term and a sub-period term both calculate; a period below 1 stays #NUM!.
#[test]
fn ipmt_ppmt_terminal_period() {
    let call = |f: &str, per: f64, np: f64, typ: f64| ev(f, vec![n(0.05), n(per), n(np), n(1000.0), n(0.0), n(typ)]);
    for f in ["IPMT", "PPMT"] {
        is_err(call(f, 0.9, 12.0, 0.0), CellError::Num);
        is_err(call(f, 13.0, 12.0, 0.0), CellError::Num);
    }
    close_tol(call("IPMT", 1.0, 12.0, 1.0), 0.0, 1e-10);
    close_tol(call("IPMT", 12.0, 12.0, 0.0), -5.372638572419783, 1e-10);
    close_tol(call("IPMT", 12.1, 12.0, 0.0), -4.847093708006867, 1e-10);
    close_tol(call("IPMT", 12.9, 12.0, 1.0), -0.522986967476363, 1e-10);
    close_tol(call("IPMT", 13.0, 12.9, 0.0), -4.5988441332562395, 1e-10);
    close_tol(call("IPMT", 1.0, 0.5, 0.0), -50.0, 1e-10);
    close_tol(call("IPMT", 1.0, 0.5, 1.0), 0.0, 1e-10);
    close_tol(call("IPMT", 1.1, 12.0, 0.0), -49.69272480229204, 1e-10);
    close_tol(call("PPMT", 1.0, 12.0, 1.0), -107.45277144839562, 1e-10);
    close_tol(call("PPMT", 12.0, 12.0, 0.0), -107.45277144839564, 1e-10);
    close_tol(call("PPMT", 12.1, 12.0, 0.0), -107.97831631280856, 1e-10);
    close_tol(call("PPMT", 12.9, 12.0, 1.0), -106.92978448091925, 1e-10);
    close_tol(call("PPMT", 13.0, 12.9, 0.0), -102.44808052168624, 1e-10);
    close_tol(call("PPMT", 1.0, 0.5, 0.0), -2024.695076595959, 1e-10);
    close_tol(call("PPMT", 1.0, 0.5, 1.0), -1975.9000729485324, 1e-10);
    close_tol(call("PPMT", 1.1, 12.0, 0.0), -63.13268521852336, 1e-10);
}
