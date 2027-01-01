//! Evaluator tests for the securities financial functions (coupons, prices and yields).
//!
//! Expected values come from the published Microsoft reference results for the Excel/DAX
//! equivalents (learn.microsoft.com/en-us/dax/<function>-function-dax) or are derived by hand
//! from the documented formulas.

use gridcraft_dax::model::DataModel;
use gridcraft_dax::value::Scalar;
use gridcraft_dax::{Binder, Evaluator, parse_expression};

fn model() -> DataModel {
    DataModel { tables: Vec::new(), relationships: Vec::new(), measures: Vec::new() }
}

fn eval(src: &str) -> Result<Scalar, String> {
    let model = model();
    let evaluator = Evaluator::new(&model).map_err(|error| error.to_string())?;
    let expr = parse_expression(src).map_err(|error| error.to_string())?;
    let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
    evaluator.evaluate(&bound).map_err(|error| error.to_string())
}

fn value(src: &str) -> f64 {
    match eval(src).unwrap_or_else(|error| panic!("{src}: {error}")) {
        Scalar::Decimal(value) => value,
        Scalar::Integer(value) => value as f64,
        Scalar::Currency(value) => value as f64 / 10_000.0,
        Scalar::DateTime(value) => value,
        other => panic!("{src}: expected a number, got {other:?}"),
    }
}

fn date(src: &str) -> f64 {
    match eval(src).unwrap_or_else(|error| panic!("{src}: {error}")) {
        Scalar::DateTime(value) => value,
        other => panic!("{src}: expected a date, got {other:?}"),
    }
}

fn close(actual: f64, expected: f64, tolerance: f64) {
    let scale = expected.abs().max(1.0);
    assert!(
        (actual - expected).abs() / scale <= tolerance,
        "expected {expected} but got {actual} (relative error {})",
        (actual - expected).abs() / scale
    );
}

fn fails(src: &str) {
    assert!(eval(src).is_err(), "{src} should fail");
}

// --- coupon schedule -------------------------------------------------------------------------

#[test]
fn coupncd_and_couppcd_follow_the_maturity_anchored_schedule() {
    assert_eq!(date("COUPNCD(DATE(2011,1,25), DATE(2011,11,15), 2, 1)"), date("DATE(2011,5,15)"));
    assert_eq!(date("COUPPCD(DATE(2011,1,25), DATE(2011,11,15), 2, 1)"), date("DATE(2010,11,15)"));
    // Quarterly coupons step back three months at a time.
    assert_eq!(date("COUPNCD(DATE(2011,1,25), DATE(2011,11,15), 4)"), date("DATE(2011,2,15)"));
    // A settlement exactly on a coupon date keeps that date as the previous coupon.
    assert_eq!(date("COUPPCD(DATE(2011,5,15), DATE(2011,11,15), 2)"), date("DATE(2011,5,15)"));
    assert_eq!(date("COUPNCD(DATE(2011,5,15), DATE(2011,11,15), 2)"), date("DATE(2011,11,15)"));
    // Month-end maturity clamps the derived coupon day (Aug 31 minus six months is Feb 29).
    assert_eq!(date("COUPPCD(DATE(2011,5,30), DATE(2011,8,31), 2)"), date("DATE(2011,2,28)"));
    // A month-end maturity keeps the whole schedule on month ends: Sep 30 minus six months is
    // Mar 31, not Mar 30, so a February settlement sees Mar 31 as the next coupon.
    assert_eq!(date("COUPNCD(DATE(2023,2,20), DATE(2028,9,30), 2)"), date("DATE(2023,3,31)"));
    assert_eq!(date("COUPPCD(DATE(2023,2,20), DATE(2028,9,30), 2)"), date("DATE(2022,9,30)"));
    // A leap-day maturity is also a month end, so the August coupon lands on Aug 31.
    assert_eq!(date("COUPNCD(DATE(2026,6,1), DATE(2028,2,29), 2)"), date("DATE(2026,8,31)"));
}

#[test]
fn coupon_counts_and_period_lengths() {
    assert_eq!(value("COUPNUM(DATE(2007,1,25), DATE(2008,11,15), 2)"), 4.0);
    assert_eq!(value("COUPNUM(DATE(2011,1,25), DATE(2011,11,15), 2)"), 2.0);
    assert_eq!(value("COUPNUM(DATE(2011,5,15), DATE(2011,11,15), 2)"), 1.0);
    // Actual/actual uses the real length of the coupon period, the 30/360 bases use 360/freq.
    assert_eq!(value("COUPDAYS(DATE(2011,1,25), DATE(2011,11,15), 2, 1)"), 181.0);
    assert_eq!(value("COUPDAYS(DATE(2011,1,25), DATE(2011,11,15), 2, 0)"), 180.0);
    assert_eq!(value("COUPDAYS(DATE(2011,1,25), DATE(2011,11,15), 4, 2)"), 90.0);
    assert_eq!(value("COUPDAYS(DATE(2011,1,25), DATE(2011,11,15), 2, 3)"), 182.5);
}

#[test]
fn basis_and_frequency_arguments_truncate() {
    // Excel truncates these integral arguments instead of rounding them, so a fractional coupon
    // frequency or basis picks the same schedule as the truncated integer.
    assert_eq!(value("COUPDAYS(DATE(2011,1,25), DATE(2011,11,15), 2.6, 3)"), value("COUPDAYS(DATE(2011,1,25), DATE(2011,11,15), 2, 3)"));
    assert_eq!(value("COUPDAYS(DATE(2011,1,25), DATE(2011,11,15), 2.6, 3)"), 182.5);
    assert_eq!(
        value("PRICE(DATE(2008,2,15), DATE(2017,11,15), 0.0575, 0.065, 100, 2, 0.6)"),
        value("PRICE(DATE(2008,2,15), DATE(2017,11,15), 0.0575, 0.065, 100, 2, 0)")
    );
    // A truncated basis of four stays valid; five is not a basis.
    assert!(eval("COUPDAYS(DATE(2011,1,25), DATE(2011,11,15), 2, 4.9)").is_ok());
    fails("COUPDAYS(DATE(2011,1,25), DATE(2011,11,15), 2, 5.1)");
}

#[test]
fn coupon_day_counts_around_settlement() {
    // Nov 15 2010 to Jan 25 2011 is 71 actual days.
    assert_eq!(value("COUPDAYBS(DATE(2011,1,25), DATE(2011,11,15), 2, 1)"), 71.0);
    assert_eq!(value("COUPDAYSNC(DATE(2011,1,25), DATE(2011,11,15), 2, 1)"), 110.0);
    // 30/360 counts 30 days per month: Nov 15 to Feb 15 is 90 days.
    assert_eq!(value("COUPDAYBS(DATE(2008,2,15), DATE(2017,11,15), 2, 0)"), 90.0);
    assert_eq!(value("COUPDAYSNC(DATE(2008,2,15), DATE(2017,11,15), 2, 0)"), 90.0);
    assert_eq!(value("COUPDAYBS(DATE(2011,5,15), DATE(2011,11,15), 2, 2)"), 0.0);
    // February is a normal 30-day month for 30/360 coupon counts: Feb 15 to Mar 15 is 30 days.
    assert_eq!(value("COUPDAYBS(DATE(2008,3,15), DATE(2008,8,15), 2, 0)"), 30.0);
    assert_eq!(value("COUPDAYSNC(DATE(2008,3,15), DATE(2008,8,15), 2, 0)"), 150.0);
    assert_eq!(value("COUPDAYBS(DATE(2008,3,15), DATE(2008,8,15), 2, 4)"), 30.0);
}

#[test]
fn coupon_functions_validate_arguments() {
    fails("COUPNUM(DATE(2011,11,15), DATE(2011,11,15), 2)");
    fails("COUPNUM(DATE(2012,1,1), DATE(2011,11,15), 2)");
    fails("COUPDAYS(DATE(2011,1,25), DATE(2011,11,15), 3)");
    fails("COUPDAYS(DATE(2011,1,25), DATE(2011,11,15), 2, 5)");
    fails("COUPDAYS(DATE(2011,1,25), DATE(2011,11,15), 2, -1)");
    fails("COUPNCD(DATE(2011,1,25), DATE(2011,11,15), 0)");
}

// --- accrued interest ------------------------------------------------------------------------

#[test]
fn accrint_sums_quasi_coupon_periods() {
    // Issue 2007-03-01, first interest 2008-08-31, settlement 2008-05-01, semiannual, 30/360.
    // Whole quasi periods accrue one coupon each; the stub from issue accrues 180/180 and the
    // current period 61/180, so 50 * (1 + 1 + 61/180) = 116.9444...
    close(value("ACCRINT(DATE(2007,3,1), DATE(2008,8,31), DATE(2008,5,1), 0.1, 1000, 2, 0)"), 116.944444444444, 1e-12);
    // The short-stub example accrues 60/180 of a 50 coupon.
    close(value("ACCRINT(DATE(2008,3,1), DATE(2008,8,31), DATE(2008,5,1), 0.1, 1000, 2, 0)"), 50.0 * 60.0 / 180.0, 1e-12);
    // calc_method FALSE excludes the first (issue) quasi period: one whole 50 coupon remains
    // before settlement, plus the current 61/180 stub (50 * 61/180 = 16.944...), for 66.944....
    // The exclusion applies even though settlement precedes first interest.
    close(value("ACCRINT(DATE(2007,3,1), DATE(2008,8,31), DATE(2008,5,1), 0.1, 1000, 2, 0, FALSE)"), 66.9444444444445, 1e-12);
    fails("ACCRINT(DATE(2008,5,1), DATE(2008,8,31), DATE(2008,5,1), 0.1, 1000, 2, 0)");
    fails("ACCRINT(DATE(2008,3,1), DATE(2008,8,31), DATE(2008,5,1), 0, 1000, 2, 0)");
    fails("ACCRINT(DATE(2008,3,1), DATE(2008,8,31), DATE(2008,5,1), 0.1, 0, 2, 0)");
    fails("ACCRINT(DATE(2008,3,1), DATE(2008,8,31), DATE(2008,5,1), 0.1, 1000, 3)");
}

#[test]
fn basis_days_uses_the_30_360_adjustments() {
    // A day-31 start rolls back to 30, so Jan 31 → Feb 15 counts 15 days, not 14.
    close(value("ACCRINTM(DATE(2022,1,31), DATE(2022,2,15), 1, 360, 0)"), 15.0, 1e-12);
    close(value("ACCRINTM(DATE(2022,1,31), DATE(2022,2,15), 1, 360, 4)"), 15.0, 1e-12);
    // The US February rule only moves the last day of February: Feb 10 → Apr 1 counts 51 days.
    close(value("ACCRINTM(DATE(2022,2,10), DATE(2022,4,1), 1, 360, 0)"), 51.0, 1e-12);
}

#[test]
fn accrintm_uses_the_year_fraction_to_maturity() {
    // 75 actual days over 365 on a 1000 par at 10%.
    close(value("ACCRINTM(DATE(2008,4,1), DATE(2008,6,15), 0.1, 1000, 3)"), 20.5479452054795, 1e-12);
    close(value("ACCRINTM(DATE(2008,4,1), DATE(2008,6,15), 0.1, 1000, 2)"), 1000.0 * 0.1 * 75.0 / 360.0, 1e-12);
    fails("ACCRINTM(DATE(2008,6,15), DATE(2008,4,1), 0.1, 1000)");
    fails("ACCRINTM(DATE(2008,4,1), DATE(2008,6,15), 0.1, 1000, 7)");
}

// --- discount securities ---------------------------------------------------------------------

#[test]
fn discount_and_interest_rates() {
    close(value("DISC(DATE(2018,7,1), DATE(2048,1,1), 97.975, 100, 1)"), 0.000686384169121348, 1e-9);
    close(value("INTRATE(DATE(2008,2,15), DATE(2008,5,15), 1000000, 1014420, 2)"), 0.05768, 1e-9);
    close(value("RECEIVED(DATE(2008,2,15), DATE(2008,5,15), 1000000, 0.0575, 2)"), 1014584.6544071, 1e-12);
    close(value("PRICEDISC(DATE(2008,2,16), DATE(2008,3,1), 0.0525, 100, 2)"), 99.7958333333333, 1e-12);
    close(value("YIELDDISC(DATE(2008,2,16), DATE(2008,3,1), 99.795, 100, 2)"), 0.0528225719868583, 1e-9);
    fails("DISC(DATE(2008,3,1), DATE(2008,2,16), 97.975, 100, 2)");
    fails("DISC(DATE(2008,2,16), DATE(2008,3,1), 0, 100, 2)");
    fails("INTRATE(DATE(2008,2,15), DATE(2008,5,15), 0, 1014420, 2)");
    fails("RECEIVED(DATE(2008,2,15), DATE(2008,5,15), 1000000, 0, 2)");
    fails("PRICEDISC(DATE(2008,2,16), DATE(2008,3,1), 0.0525, 100, 9)");
    fails("YIELDDISC(DATE(2008,2,16), DATE(2008,3,1), 0, 100, 2)");
}

#[test]
fn price_and_yield_at_maturity() {
    // The semiannual coupon is 3.05, DIM/B = 154/360, A/B = 96/360, DSM/B = 58/360 on 30/360.
    close(value("PRICEMAT(DATE(2008,2,15), DATE(2008,4,13), DATE(2007,11,11), 0.061, 0.061, 0)"), 99.9844988755569, 1e-12);
    close(value("YIELDMAT(DATE(2008,3,15), DATE(2008,11,3), DATE(2007,11,8), 0.0625, 100.0123, 0)"), 0.0609543336915387, 1e-12);
    fails("PRICEMAT(DATE(2008,2,15), DATE(2008,2,15), DATE(2007,11,11), 0.061, 0.061, 0)");
    fails("PRICEMAT(DATE(2008,2,15), DATE(2008,4,13), DATE(2008,2,15), 0.061, 0.061, 0)");
    fails("PRICEMAT(DATE(2008,2,15), DATE(2008,4,13), DATE(2007,11,11), -0.061, 0.061, 0)");
    fails("YIELDMAT(DATE(2008,3,15), DATE(2008,11,3), DATE(2007,11,8), 0.0625, 0, 0)");
    fails("YIELDMAT(DATE(2007,11,8), DATE(2008,11,3), DATE(2007,11,8), 0.0625, 100.0123, 0)");
}

#[test]
fn treasury_bill_functions() {
    close(value("TBILLPRICE(DATE(2008,3,31), DATE(2008,6,1), 0.09)"), 98.45, 1e-12);
    close(value("TBILLYIELD(DATE(2008,3,31), DATE(2008,6,1), 98.45)"), 0.0914169629253426, 1e-9);
    close(value("TBILLEQ(DATE(2008,3,31), DATE(2008,6,1), 0.0914)"), 0.094151493565943, 1e-9);
    fails("TBILLPRICE(DATE(2008,6,1), DATE(2008,3,31), 0.09)");
    fails("TBILLPRICE(DATE(2008,3,31), DATE(2008,6,1), 0)");
    fails("TBILLPRICE(DATE(2008,3,31), DATE(2009,6,1), 0.09)");
    fails("TBILLYIELD(DATE(2008,3,31), DATE(2008,6,1), 0)");
    fails("TBILLEQ(DATE(2008,3,31), DATE(2008,6,1), -0.09)");
}

#[test]
fn treasury_bill_day_count_is_the_actual_number_of_days() {
    // Jan 1 to Mar 1 2008 spans 60 actual days (2008 is a leap year), while 30/360 would count
    // 61. Excel's published formulas use DSM = 60:
    //   TBILLPRICE = 100 * (1 - discount * DSM / 360)          = 100 * (1 - 0.09 * 60 / 360)
    //   TBILLYIELD = (100 - price) / price * 360 / DSM          = 1.5 / 98.5 * 6
    //   TBILLEQ    = 365 * discount / (360 - discount * DSM)    = 32.85 / (360 - 5.4)
    close(value("TBILLPRICE(DATE(2008,1,1), DATE(2008,3,1), 0.09)"), 98.5, 1e-12);
    close(value("TBILLYIELD(DATE(2008,1,1), DATE(2008,3,1), 98.5)"), 9.0 / 98.5, 1e-12);
    close(value("TBILLEQ(DATE(2008,1,1), DATE(2008,3,1), 0.09)"), 32.85 / 354.6, 1e-12);
}

// --- coupon bonds ----------------------------------------------------------------------------

#[test]
fn price_of_a_semiannual_bond() {
    close(value("PRICE(DATE(2008,2,15), DATE(2017,11,15), 0.0575, 0.065, 100, 2, 0)"), 94.6343616213221, 1e-9);
    // A par bond bought exactly on a coupon date prices at its redemption value:
    // 3/1.03 + 103/1.03^2 = 100.
    close(value("PRICE(DATE(2016,11,15), DATE(2017,11,15), 0.06, 0.06, 100, 2, 0)"), 100.0, 1e-12);
    // One coupon left: 30/360 gives A = 120 days (May 15 to Sep 15) and DSR = E - A = 60 days,
    // so the price uses simple interest over one third of a coupon period.
    let single = (100.0 * 0.08 / 2.0 + 100.0) / (1.0 + 0.06 / 2.0 * (60.0 / 180.0)) - 100.0 * 0.08 / 2.0 * (120.0 / 180.0);
    close(value("PRICE(DATE(2011,9,15), DATE(2011,11,15), 0.08, 0.06, 100, 2, 0)"), single, 1e-12);
    fails("PRICE(DATE(2011,11,15), DATE(2011,11,15), 0.08, 0.06, 100, 2, 0)");
    fails("PRICE(DATE(2011,9,15), DATE(2011,11,15), -0.08, 0.06, 100, 2, 0)");
    fails("PRICE(DATE(2011,9,15), DATE(2011,11,15), 0.08, -0.06, 100, 2, 0)");
    fails("PRICE(DATE(2011,9,15), DATE(2011,11,15), 0.08, 0.06, 0, 2, 0)");
    fails("PRICE(DATE(2011,9,15), DATE(2011,11,15), 0.08, 0.06, 100, 3, 0)");
    fails("PRICE(DATE(2011,9,15), DATE(2011,11,15), 0.08, 0.06, 100, 2, 5)");
    // Basis 2's coupon period is the fixed 180 days while DSR is the actual settlement-to-maturity
    // count; PRICE and YIELD stay inverses when both use the actual `to_next` days.
    let actual_price = value("PRICE(DATE(2010,2,15), DATE(2010,5,15), 0.05, 0.04, 100, 2, 2)");
    close(value(&format!("YIELD(DATE(2010,2,15), DATE(2010,5,15), 0.05, {actual_price}, 100, 2, 2)")), 0.04, 1e-9);
}

#[test]
fn yield_inverts_price() {
    close(value("YIELD(DATE(2008,2,15), DATE(2016,11,15), 0.0575, 95.04287, 100, 2, 0)"), 0.0650000068807314, 1e-9);
    // PRICE and YIELD are inverse functions for a multi-coupon bond.
    let price = value("PRICE(DATE(2018,1,15), DATE(2028,1,15), 0.05, 0.07, 100, 2, 1)");
    let source = format!("YIELD(DATE(2018,1,15), DATE(2028,1,15), 0.05, {price}, 100, 2, 1)");
    close(value(&source), 0.07, 1e-10);
    fails("YIELD(DATE(2011,11,15), DATE(2011,11,15), 0.08, 95.0, 100, 2, 0)");
    fails("YIELD(DATE(2011,9,15), DATE(2011,11,15), -0.08, 95.0, 100, 2, 0)");
    fails("YIELD(DATE(2011,9,15), DATE(2011,11,15), 0.08, 0, 100, 2, 0)");
    fails("YIELD(DATE(2011,9,15), DATE(2011,11,15), 0.08, 95.0, 0, 2, 0)");
    fails("YIELD(DATE(2011,9,15), DATE(2011,11,15), 0.08, 95.0, 100, 2, -2)");
}

#[test]
fn duration_and_modified_duration() {
    close(value("DURATION(DATE(2018,7,1), DATE(2048,1,1), 0.08, 0.09, 2, 1)"), 10.9191452815919, 1e-9);
    close(value("MDURATION(DATE(2008,1,1), DATE(2016,1,1), 0.08, 0.09, 2, 1)"), 5.73566981391884, 1e-9);
    // Modified duration is Macaulay duration divided by (1 + yield / frequency).
    let macaulay = value("DURATION(DATE(2008,1,1), DATE(2016,1,1), 0.08, 0.09, 2, 1)");
    close(value("MDURATION(DATE(2008,1,1), DATE(2016,1,1), 0.08, 0.09, 2, 1)"), macaulay / (1.0 + 0.09 / 2.0), 1e-12);
    // A zero coupon bond's Macaulay duration equals its time to maturity in years.
    close(value("DURATION(DATE(2008,1,1), DATE(2018,1,1), 0, 0.05, 2, 0)"), 10.0, 1e-9);
    fails("DURATION(DATE(2018,1,1), DATE(2018,1,1), 0.08, 0.09, 2, 1)");
    fails("DURATION(DATE(2018,1,1), DATE(2028,1,1), -0.08, 0.09, 2, 1)");
    fails("MDURATION(DATE(2018,1,1), DATE(2028,1,1), 0.08, -0.09, 2, 1)");
    fails("MDURATION(DATE(2018,1,1), DATE(2028,1,1), 0.08, 0.09, 2, 6)");
}

// --- odd periods -----------------------------------------------------------------------------

#[test]
fn odd_last_period_price_and_yield() {
    close(value("ODDLPRICE(DATE(2008,2,7), DATE(2008,6,15), DATE(2007,10,15), 0.0375, 0.0405, 100, 2, 0)"), 99.8782860147213, 1e-9);
    close(value("ODDLYIELD(DATE(2008,4,20), DATE(2008,6,15), DATE(2007,12,24), 0.0375, 99.875, 100, 2, 0)"), 0.0451922356291692, 1e-9);
    // The two functions invert each other for the same cash flows.
    let price = value("ODDLPRICE(DATE(2008,2,7), DATE(2008,6,15), DATE(2007,10,15), 0.0375, 0.0405, 100, 2, 0)");
    let source = format!("ODDLYIELD(DATE(2008,2,7), DATE(2008,6,15), DATE(2007,10,15), 0.0375, {price}, 100, 2, 0)");
    close(value(&source), 0.0405, 1e-10);
    fails("ODDLPRICE(DATE(2008,6,15), DATE(2008,6,15), DATE(2007,10,15), 0.0375, 0.0405, 100, 2, 0)");
    fails("ODDLPRICE(DATE(2008,2,7), DATE(2008,6,15), DATE(2008,5,15), 0.0375, 0.0405, 100, 2, 0)");
    fails("ODDLPRICE(DATE(2008,2,7), DATE(2008,6,15), DATE(2007,10,15), -0.0375, 0.0405, 100, 2, 0)");
    fails("ODDLYIELD(DATE(2008,4,20), DATE(2008,6,15), DATE(2007,12,24), 0.0375, 0, 100, 2, 0)");
    fails("ODDLYIELD(DATE(2008,4,20), DATE(2008,6,15), DATE(2007,12,24), 0.0375, 99.875, 100, 4, 9)");
}

#[test]
fn odd_first_period_price_and_yield() {
    close(value("ODDFPRICE(DATE(2008,11,11), DATE(2021,3,1), DATE(2008,10,15), DATE(2009,3,1), 0.0785, 0.0625, 100, 2, 1)"), 113.597717474079, 1e-9);
    close(value("ODDFYIELD(DATE(2008,11,11), DATE(2021,3,1), DATE(2008,10,15), DATE(2009,3,1), 0.0575, 84.5, 100, 2, 0)"), 0.0772455415972989, 1e-9);
    // The short first stub accrues from the issue date, so a 30/360 hand calculation: the odd
    // coupon is 137/181 of a coupon and the accrued interest is 27/181.
    let price = value("ODDFPRICE(DATE(2008,11,11), DATE(2021,3,1), DATE(2008,10,15), DATE(2009,3,1), 0.0785, 0.0625, 100, 2, 1)");
    let source = format!("ODDFYIELD(DATE(2008,11,11), DATE(2021,3,1), DATE(2008,10,15), DATE(2009,3,1), 0.0785, {price}, 100, 2, 1)");
    close(value(&source), 0.0625, 1e-10);
    fails("ODDFPRICE(DATE(2008,11,11), DATE(2021,3,1), DATE(2008,10,15), DATE(2009,3,1), 0.0785, 0.0625, 100, 2, 7)");
    fails("ODDFPRICE(DATE(2008,11,11), DATE(2009,3,1), DATE(2008,10,15), DATE(2009,3,1), 0.0785, 0.0625, 100, 2, 1)");
    fails("ODDFPRICE(DATE(2008,11,11), DATE(2021,3,1), DATE(2008,11,11), DATE(2009,3,1), 0.0785, 0.0625, 100, 2, 1)");
    fails("ODDFYIELD(DATE(2008,11,11), DATE(2021,3,1), DATE(2008,10,15), DATE(2009,3,1), 0.0575, 0, 100, 2, 0)");
    fails("ODDFYIELD(DATE(2008,11,11), DATE(2021,3,1), DATE(2008,10,15), DATE(2009,3,1), 0.0575, 84.5, 100, 3, 0)");
}

#[test]
fn accrint_false_starts_at_first_interest_after_settlement_passes_it() {
    // Issue 2024-01-01, first interest 2025-01-01, settlement 2025-04-01: with calc_method FALSE
    // the accrual runs from first interest, so a quarter year at 10% on par 1000 is 25 — not the
    // coupon-boundary start's 75.
    close(value("ACCRINT(DATE(2024,1,1), DATE(2025,1,1), DATE(2025,4,1), 0.1, 1000, 2, 0, FALSE)"), 25.0, 1e-12);
}

#[test]
fn the_upper_date_limit_ignores_the_time_of_day() {
    // 9999-12-31 at noon has serial 2958465.5; the whole day is the documented upper limit.
    let count = value("COUPNUM(DATE(2024,1,1), DATE(9999,12,31) + 0.5, 1)");
    assert!(count > 0.0, "{count}");
}

#[test]
fn coupon_days_to_next_is_never_negative() {
    let days = value("COUPDAYSNC(DATE(2023,8,30), DATE(2023,8,31), 2, 4)");
    assert!(days >= 0.0, "{days}");
}

#[test]
fn basis_two_accrual_does_not_fall_at_the_coupon_date() {
    let before = value("ACCRINT(DATE(2023,3,1), DATE(2023,9,1), DATE(2023,8,31), 0.1, 1000, 2, 2, TRUE)");
    let at = value("ACCRINT(DATE(2023,3,1), DATE(2023,9,1), DATE(2023,9,1), 0.1, 1000, 2, 2, TRUE)");
    assert!(at >= before, "accrual fell from {before} to {at}");
}

#[test]
fn yield_approaches_the_negative_pricing_bound() {
    // The annual zero-coupon price is 100 / (1 + yield)^2; the root is -0.9, inside the domain.
    close(value("YIELD(DATE(2024,1,1), DATE(2026,1,1), 0, 10000, 100, 1, 0)"), -0.9, 1e-6);
}

#[test]
fn basis_four_accrual_does_not_fall_at_the_coupon_date() {
    let before = value("ACCRINT(DATE(2023,2,28), DATE(2023,8,31), DATE(2023,8,29), 0.1, 1000, 2, 4)");
    let at = value("ACCRINT(DATE(2023,2,28), DATE(2023,8,31), DATE(2023,8,31), 0.1, 1000, 2, 4)");
    assert!(at >= before, "accrual fell from {before} to {at}");
}

#[test]
fn basis_three_accrual_does_not_fall_at_the_coupon_date() {
    let before = value("ACCRINT(DATE(2023,3,1), DATE(2023,9,1), DATE(2023,8,31), 0.1, 1000, 2, 3)");
    let at = value("ACCRINT(DATE(2023,3,1), DATE(2023,9,1), DATE(2023,9,1), 0.1, 1000, 2, 3)");
    assert!(at >= before, "accrual fell from {before} to {at}");
}

#[test]
fn yield_uses_a_relative_price_residual() {
    close(value("YIELD(DATE(2024,1,1), DATE(2074,1,1), 0, 100/POWER(3,50), 100, 1, 0)"), 2.0, 1e-6);
}

#[test]
fn tbill_accepts_a_calendar_year_anniversary_in_a_leap_year() {
    close(value("TBILLPRICE(DATE(2023,3,1), DATE(2024,3,1), 0.09)"), 100.0 * (1.0 - 0.09 * 366.0 / 360.0), 1e-12);
    fails("TBILLPRICE(DATE(2023,3,1), DATE(2024,3,2), 0.09)");
}

#[test]
fn pr3410_tbill_limit_uses_the_calendar_anniversary() {
    // Feb 28, 2023 + one calendar year is Feb 28, 2024, not Feb 29: the leap-day maturity is
    // one day past the one-year limit, while the Feb 28 anniversary is allowed.
    fails("TBILLPRICE(DATE(2023,2,28), DATE(2024,2,29), 0.09)");
    fails("TBILLYIELD(DATE(2023,2,28), DATE(2024,2,29), 98.0)");
    fails("TBILLEQ(DATE(2023,2,28), DATE(2024,2,29), 0.09)");
    let days = date("DATE(2024,2,28)") - date("DATE(2023,2,28)");
    close(value("TBILLPRICE(DATE(2023,2,28), DATE(2024,2,28), 0.09)"), 100.0 * (1.0 - 0.09 * days / 360.0), 1e-12);
}

#[test]
fn price_and_oddfprice_scale_an_overflowing_discount_power() {
    // The discount power is about 1e310 (inf in f64), but the quotient 1e300 / 1e310 is ~1e-10.
    let expected = (1e300_f64.ln() - 2.0 * 1e155_f64.ln()).exp();
    let price = value("PRICE(DATE(2024,1,1), DATE(2026,1,1), 0, 1e155, 1e300, 1, 0)");
    assert!((price - expected).abs() <= 1e-9 * expected, "PRICE scaled discount: {price} vs {expected}");
    let odd = value("ODDFPRICE(DATE(2024,1,1), DATE(2026,1,1), DATE(2023,12,1), DATE(2025,1,1), 0, 1e155, 1e300, 1, 0)");
    assert!((odd - expected).abs() <= 1e-9 * expected, "ODDFPRICE scaled discount: {odd} vs {expected}");
}

#[test]
fn oddfyield_discounts_the_prorated_first_coupon_as_one_amount() {
    // At a tiny yield the discount power is subnormal: dividing 1.0 by it overflows while the
    // small prorated coupon divided by the same power stays finite. The solver must still
    // recover the ~-0.505 yield instead of returning its bracket midpoint.
    let recovered = value("ODDFYIELD(DATE(2024,1,1), DATE(3049,1,1), DATE(2023,1,1), DATE(3048,1,1), 1e-310, 54433194.35997368, 1e-310, 1, 0)");
    close(recovered, -0.505, 1e-3);
}

#[test]
fn zero_coupon_yield_and_duration_survive_underflow() {
    // Negative-yield probes discount a zero coupon through an underflowing factor; skipping the
    // zero cash flow avoids 0/0 while redemption keeps the price bracket.
    close(value("YIELD(DATE(2024,1,1), DATE(4024,1,1), 0, 400, 100, 1, 0)"), 0.25f64.powf(1.0 / 2000.0) - 1.0, 1e-9);
    // ODDFYIELD also probes negative yields, so oddfprice_value's zero coupons must not be NaN.
    let expected = (100.0 / 120.0f64).powf(1.0 / 2000.5) - 1.0;
    close(value("ODDFYIELD(DATE(2024,1,1), DATE(4024,1,1), DATE(2023,6,1), DATE(2024,7,1), 0, 120, 100, 1, 0)"), expected, 1e-5);
    // A zero-coupon bond's duration is its time to maturity even when discounting underflows.
    close(value("DURATION(DATE(2024,1,1), DATE(4024,1,1), 0, 1, 1, 0)"), 2000.0, 1e-9);
    close(value("MDURATION(DATE(2024,1,1), DATE(4024,1,1), 0, 1, 1, 0)"), 1000.0, 1e-9);
}

#[test]
fn pr3410_yield_reaches_a_root_next_to_the_negative_boundary() {
    // The annual zero-coupon price 100 / (1 + yield)^2 at yield -1 + 2^-40 is 100 * 2^80; the
    // negative-yield search must start at the first representable value above the domain boundary
    // so a root that close to -1 stays reachable.
    let target = 100.0 * 2f64.powi(80);
    let recovered = value(&format!("YIELD(DATE(2024,1,1), DATE(2026,1,1), 0, {target:e}, 100, 1, 0)"));
    let expected = 2f64.powi(-40);
    assert!(recovered > -1.0, "yield must stay above the -1 boundary, got {recovered}");
    let distance = 1.0 + recovered;
    assert!((distance - expected).abs() <= expected * 1e-9, "distance from -1 should be {expected}, got {distance}");
}

#[test]
fn pr3410_duration_normalizes_extreme_cash_flow_weights() {
    // Coupon 1e-310 at yield 1e308: both discounted weights underflow to zero while the weighted
    // average of exponents 1 and 2 stays (1 + 2*100) / (1 + 100) ~ 1.9900990099.
    let expected = 201.0 / 101.0;
    close(value("DURATION(DATE(2024,1,1), DATE(2026,1,1), 1e-310, 1e308, 1, 0)"), expected, 1e-9);
    // MDURATION shares the calculation and scales the same ratio by 1 + yield/frequency.
    let modified = value("MDURATION(DATE(2024,1,1), DATE(2026,1,1), 1e-310, 1e308, 1, 0)");
    close(modified * 1e308, expected, 1e-9);
}

#[test]
fn pr3410_duration_normalizes_extreme_coupon_magnitudes() {
    // Coupon 1e306 at yield 1: the raw discounted weights 1e308 and 5e307 overflow the weighted
    // sum, but the duration ratio is still (1 + 2/2) / (1 + 1/2) = 4/3 and its modified variant
    // divides by 1 + yield/frequency = 2.
    let expected = 4.0 / 3.0;
    close(value("DURATION(DATE(2024,1,1), DATE(2026,1,1), 1e306, 1, 1, 0)"), expected, 1e-9);
    close(value("MDURATION(DATE(2024,1,1), DATE(2026,1,1), 1e306, 1, 1, 0)"), expected / 2.0, 1e-9);
}

#[test]
fn pr3410_duration_keeps_weights_when_discount_power_overflows() {
    // Three annual coupons at yield 1e155: factor^2 overflows, so a direct quotient drops the
    // redemption weight and returns 1 instead of the 2-year weighted average. The yield-1e154
    // control keeps the power finite and gives (1 + 300) / (1 + 100) = 301/101.
    close(value("DURATION(DATE(2024,1,1), DATE(2027,1,1), 1e-310, 1e155, 1, 0)"), 2.0, 1e-9);
    let modified = value("MDURATION(DATE(2024,1,1), DATE(2027,1,1), 1e-310, 1e155, 1, 0)");
    close(modified * 1e155, 2.0, 1e-9);
    close(value("DURATION(DATE(2024,1,1), DATE(2027,1,1), 1e-310, 1e154, 1, 0)"), 301.0 / 101.0, 1e-9);
}

#[test]
fn pr3410_yield_bracket_and_maturity_price_fractions() {
    // PRICEMAT/YIELDMAT basis 1: one shared year length B = 366 for the issue-to-maturity span
    // (2023-07-01 to 2024-07-01 spans a leap day), so DIM = 366/366, A = 184/366, DSM = 182/366.
    let expected = (1.0 + 0.05) / (1.0 + 182.0 / 366.0 * 0.06) - 184.0 / 366.0 * 0.05;
    let price = value("PRICEMAT(DATE(2024,1,1), DATE(2024,7,1), DATE(2023,7,1), 0.05, 0.06, 1)");
    close(price, expected * 100.0, 1e-9);
    close(value(&format!("YIELDMAT(DATE(2024,1,1), DATE(2024,7,1), DATE(2023,7,1), 0.05, {price:e}, 1)")), 0.06, 1e-9);

    // YIELD must bracket a root beyond the old 1e7 ceiling: a zero-coupon 2-year bond at yield
    // 1e8 prices at ~1e-14, and feeding that price back must recover the yield.
    let tiny_price = value("PRICE(DATE(2024,1,1), DATE(2026,1,1), 0, 1e8, 100, 1, 0)");
    assert!(tiny_price > 0.0 && tiny_price < 1e-13, "unexpected price {tiny_price}");
    let recovered = value(&format!("YIELD(DATE(2024,1,1), DATE(2026,1,1), 0, {tiny_price:e}, 100, 1, 0)"));
    close(recovered, 1e8, 1e-6);

    // ODDFPRICE with a zero rate and the same single redemption flow discounts for three whole
    // coupon periods, matching PRICE (basis 0 and 4).
    for basis in [0, 4] {
        let plain = value(&format!("PRICE(DATE(2024,2,29), DATE(2025,8,31), 0, 0.1, 100, 2, {basis})"));
        let odd = value(&format!("ODDFPRICE(DATE(2024,2,29), DATE(2025,8,31), DATE(2023,1,1), DATE(2024,8,31), 0, 0.1, 100, 2, {basis})"));
        close(odd, plain, 1e-9);
        let yld = value(&format!("ODDFYIELD(DATE(2024,2,29), DATE(2025,8,31), DATE(2023,1,1), DATE(2024,8,31), 0, {odd:e}, 100, 2, {basis})"));
        close(yld, 0.1, 1e-6);
    }

    // Actual-day bases weight a whole quasi-coupon period by its actual days over the normal
    // length, so settling one day later does not make the price jump down.
    let settled_first = value("ODDFPRICE(DATE(2024,1,1), DATE(2026,1,1), DATE(2023,1,1), DATE(2025,1,1), 0, 0.1, 100, 1, 2)");
    let settled_next = value("ODDFPRICE(DATE(2024,1,2), DATE(2026,1,1), DATE(2023,1,1), DATE(2025,1,1), 0, 0.1, 100, 1, 2)");
    close(settled_first, 100.0 / 1.1_f64.powf(366.0 / 360.0 + 1.0), 1e-9);
    close(settled_next, 100.0 / 1.1_f64.powf(365.0 / 360.0 + 1.0), 1e-9);
    assert!(settled_next > settled_first, "settling a day later must not lower the price: {settled_first} -> {settled_next}");

    // Basis 4 around a February month end: the partial interval from settlement to the next
    // coupon is positive (1/180), not 180 - 181.
    let near_coupon = value("ODDFPRICE(DATE(2023,8,29), DATE(2024,2,29), DATE(2023,2,28), DATE(2023,8,31), 0, 0.1, 100, 2, 4)");
    close(near_coupon, 100.0 / 1.05_f64.powf(1.0 + 1.0 / 180.0), 1e-9);

    // A yield that no representable candidate matches to the required residual is an error, not
    // the invalid midpoint of a converged bracket.
    assert!(eval("YIELD(DATE(2024,1,1), DATE(2026,1,1), 0, 1e22, 100, 1, 0)").is_err(), "an unrepresentable yield must fail");

    // The single-coupon closed form rounds the yield to -1, whose coupon denominator vanishes;
    // no representable yield reproduces the price 1e22, so evaluation must error.
    fails("YIELD(DATE(2024,1,1), DATE(2025,1,1), 0, 1e22, 100, 1, 0)");

    // A single-coupon bond near a huge yield cancels the discounted cash flow against the
    // accrued coupon; the closed-form yield must still be accepted when the repricing residual
    // is dominated by that cancellation.
    let cancelled = value("PRICE(DATE(2024,2,1), DATE(2025,1,1), 0.05, 273.8, 100, 1, 0)");
    close(value(&format!("YIELD(DATE(2024,2,1), DATE(2025,1,1), 0.05, {cancelled:e}, 100, 1, 0)")), 273.8, 1e-12);

    // An overflowing coupon makes the repriced value NaN or infinite; the residual check must
    // reject those results instead of accepting them through a NaN comparison.
    fails("YIELD(DATE(2024,2,1), DATE(2025,1,1), 1e307, 100, 100, 1, 0)");
    fails("YIELD(DATE(2024,2,1), DATE(2025,1,1), 1e306, 100, 1.7e308, 1, 0)");

    // A subnormal discount power goes through the scaled fallback instead of a rounded quotient.
    close(value("YIELD(DATE(2024,1,1), DATE(3098,1,1), 0, 1e13, 1e-310, 1, 0)"), -0.4996716395, 1e-6);
}

#[test]
fn pr3410_single_coupon_yield_below_negative_frequency() {
    // A single coupon priced with simple interest admits a yield below -frequency when its
    // denominator stays positive; the compound factor guard must not reject it during repricing.
    close(value("YIELD(DATE(2024,12,1), DATE(2025,1,1), 0, 110, 100, 1, 0)"), -1.0909090909090908, 1e-9);
}
