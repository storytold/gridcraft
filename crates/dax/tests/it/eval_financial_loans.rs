//! Integration tests for the loan, depreciation and irregular cash-flow financial functions.

use gridcraft_dax::model::{DataModel, ModelColumn, ModelTable};
use gridcraft_dax::value::Scalar;
use gridcraft_dax::{Binder, Evaluator, parse_expression};

fn model() -> DataModel {
    DataModel {
        tables: vec![
            ModelTable {
                name: "CashFlows".into(),
                columns: vec![
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Date".into(), data_type: Some("DateTime".into()) },
                ],
                rows: vec![
                    vec![Scalar::Decimal(-10000.0), Scalar::DateTime(43831.0)], // 2020-01-01
                    vec![Scalar::Decimal(2750.0), Scalar::DateTime(43922.0)],   // 2020-04-01
                    vec![Scalar::Decimal(4250.0), Scalar::DateTime(44119.0)],   // 2020-10-15
                    vec![Scalar::Decimal(3250.0), Scalar::DateTime(44197.0)],   // 2021-01-01
                ],
            },
            ModelTable {
                name: "LateCash".into(),
                columns: vec![
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Date".into(), data_type: Some("DateTime".into()) },
                ],
                rows: vec![
                    vec![Scalar::Decimal(100.0), Scalar::DateTime(44197.0)],  // 2021-01-01
                    vec![Scalar::Decimal(-100.0), Scalar::DateTime(43831.0)], // 2020-01-01 (before anchor)
                ],
            },
        ],
        relationships: Vec::new(),
        measures: Vec::new(),
    }
}

fn eval(source: &str) -> Result<Scalar, String> {
    let model = model();
    let evaluator = Evaluator::new(&model).map_err(|error| error.message.clone())?;
    let expr = parse_expression(source).map_err(|error| error.message.clone())?;
    let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.message.clone())?;
    evaluator.evaluate(&bound).map_err(|error| error.message.clone())
}

fn number(source: &str) -> f64 {
    match eval(source) {
        Ok(Scalar::Decimal(value)) => value,
        Ok(Scalar::Integer(value)) => value as f64,
        Ok(other) => panic!("expected a number from `{source}`, got {other:?}"),
        Err(error) => panic!("`{source}` failed: {error}"),
    }
}

fn assert_close(actual: f64, expected: f64, label: &str) {
    let tolerance = 1e-9 * expected.abs().max(1.0);
    assert!((actual - expected).abs() <= tolerance, "{label}: expected {expected}, got {actual}");
}

fn assert_relative_close(actual: f64, expected: f64, label: &str) {
    let tolerance = 1e-12 * expected.abs();
    assert!((actual - expected).abs() <= tolerance, "{label}: expected {expected}, got {actual}");
}

fn assert_error(source: &str) {
    match eval(source) {
        Err(_) => {}
        Ok(value) => panic!("expected an error from `{source}`, got {value:?}"),
    }
}

#[test]
fn pr3410_pmt_cancels_advance_factor_and_ipmt_keeps_discounted_fv() {
    // PMT(2, 1, 1e308, 0, 1) has one immediate payment of -1e308; cancel the advance factor
    // against the rate before multiplying the principal so no intermediate overflows.
    assert_relative_close(number("PMT(2, 1, 1e308, 0, 1)"), -1e308, "PMT advance overflow");
    assert_relative_close(number("PMT(2, 1, 1000, 0, 1)"), -1000.0, "PMT advance control");

    // A high-rate future value discounted over 1100 periods is representable (~7.36e-24); the
    // balance formula must form it without underflowing the discount factor first.
    assert_relative_close(number("IPMT(1, 2, 1100, 0, 1e308)"), 7.362151829022863e-24, "IPMT discounted future value");
    assert_relative_close(number("PPMT(1, 2, 1100, 0, 1e308)"), -1.4724303658045726e-23, "PPMT discounted future value");
    assert_relative_close(number("IPMT(1, 2, 1100, 0, 1e308, 1)"), 3.6810759145114315e-24, "IPMT advance discounted future value");
    // Ordinary ten-period values stay unchanged.
    assert_close(number("IPMT(0.1/12, 2, 36, 8000)"), -65.07107640929972, "IPMT control");
    assert_close(number("PPMT(0.1/12, 2, 36, 8000)"), -193.0664211414009, "PPMT control");
}

#[test]
fn pr3410_pmt_keeps_extreme_zero_rate_and_tiny_rate_results() {
    // The zero-rate branch scales each principal before summing so finite principals do not
    // overflow the sum: (1e308 + 1e308) / 10 is -2e307.
    assert_relative_close(number("PMT(0, 10, 1e308, 1e308)"), -2e307, "PMT zero-rate overflow");
    assert_relative_close(number("PMT(0, 10, 1e-200)"), -1e-201, "PMT zero-rate tiny control");
    // A tiny rate and principal must divide by the annuity ratio before underflowing the product.
    assert_relative_close(number("PMT(1e-200, 10, 1e-200)"), -1e-201, "PMT tiny rate underflow");
    // Opposite principals cancel before division in both branches; only same-sign sums need the
    // scaled fallback.
    assert_close(number("PMT(0, 0.5, 1e308, -1e308)"), 0.0, "PMT zero-rate cancellation");
    assert_relative_close(number("PMT(-0.5, 1, 1e308, -1e308, 1)"), 1e308, "PMT negative-rate cancellation");
    // Same-sign terms in the inverse form overflow the finite sum, so each term is scaled first.
    assert_close(number("PMT(0.01, 10, 1e308, 1e308)"), -2.011641531e307, "PMT inverse overflow");
    // DAX rounds DDB's period and DB's period/month to the nearest integer before validating.
    assert_close(number("DDB(2400, 300, 10, 1.6)"), 384.0, "DDB rounded period");
    assert_close(number("DB(1000, 100, 5, 1, 7.6)"), 246.0, "DB rounded period and month");
    // The first French depreciation charge stops at cost-salvage and later charges stop once it
    // is used up; AMORLINC requires a positive rate.
    assert_close(number("AMORLINC(1000, DATE(2023,1,1), DATE(2023,12,31), 990, 0, 0.1, 3)"), 10.0, "AMORLINC capped first");
    assert_close(number("AMORLINC(1000, DATE(2023,1,1), DATE(2023,12,31), 990, 1, 0.1, 3)"), 0.0, "AMORLINC later zero");
    assert_close(number("AMORDEGRC(1000, DATE(2023,1,1), DATE(2023,12,31), 990, 0, 0.1, 3)"), 10.0, "AMORDEGRC capped first");
    assert_close(number("AMORDEGRC(1000, DATE(2023,1,1), DATE(2023,12,31), 990, 1, 0.1, 3)"), 0.0, "AMORDEGRC later zero");
    // Exact exhaustion mid-loop: the first charge is 0, period 1 consumes the full 250 remaining,
    // and period 2 must be 0 rather than the half-cost 375.
    assert_close(number("AMORDEGRC(1000, DATE(2023,1,1), DATE(2023,1,1), 750, 1, 0.1, 3)"), 250.0, "AMORDEGRC exact exhaustion period 1");
    assert_close(number("AMORDEGRC(1000, DATE(2023,1,1), DATE(2023,1,1), 750, 2, 0.1, 3)"), 0.0, "AMORDEGRC exact exhaustion period 2");
    // Salvage above cost has a negative depreciable basis and is rejected; salvage equal to cost
    // remains valid and depreciates nothing.
    assert_error("AMORLINC(1000, DATE(2023,1,1), DATE(2023,12,31), 1100, 0, 0.1, 3)");
    assert_error("AMORDEGRC(1000, DATE(2023,1,1), DATE(2023,12,31), 1100, 0, 0.1, 3)");
    assert_close(number("AMORLINC(1000, DATE(2023,1,1), DATE(2023,1,1), 1000, 1, 0.1, 3)"), 0.0, "AMORLINC salvage equals cost");
    assert_close(number("AMORDEGRC(1000, DATE(2023,1,1), DATE(2023,1,1), 1000, 1, 0.1, 3)"), 0.0, "AMORDEGRC salvage equals cost");
    assert_error("AMORLINC(1000, DATE(2023,1,1), DATE(2023,12,31), 100, 0, 0, 3)");
}

#[test]
fn pr3410_amordegrc_keeps_unrounded_book_value_and_splits_the_terminals() {
    // Only the returned charge is rounded; the book value carries the unrounded charges, so the
    // 123.287.. first charge does not shift later periods (the sibling regression in
    // crates/functions expects 164 and 92 for these inputs).
    let period = |p: i64| number(&format!("AMORDEGRC(1000, DATE(2023,1,1), DATE(2023,6,30), 0, {p}, 0.1, 1)"));
    assert_close(period(0), 123.0, "AMORDEGRC unrounded book period 0");
    assert_close(period(1), 219.0, "AMORDEGRC unrounded book period 1");
    assert_close(period(2), 164.0, "AMORDEGRC unrounded book period 2");
    assert_close(period(4), 92.0, "AMORDEGRC unrounded book period 4");
    // The declining charge (250) exceeds the remaining depreciable amount (200): the two terminal
    // periods split what is left instead of charging half the book value against the salvage floor.
    let terminal = |p: i64| number(&format!("AMORDEGRC(1000, DATE(2023,1,1), DATE(2023,1,1), 800, {p}, 0.1, 3)"));
    assert_close(terminal(1), 100.0, "AMORDEGRC terminal period 1");
    assert_close(terminal(2), 100.0, "AMORDEGRC terminal period 2");
    assert_close(terminal(3), 0.0, "AMORDEGRC after the terminal periods");
}

#[test]
fn pr3410_rate_validates_candidates_with_the_stable_growth_helper() {
    // growth(1e9 * ln1p(r)) is exactly 2 here, giving a zero residual; the former powf expression
    // disagreed with the iteration and rejected the valid supplied root.
    assert_relative_close(number("RATE(1e9, 0, 1, -2, 0, 6.931471808001718e-10)"), 6.931471808001718e-10, "RATE stable growth");
}

#[test]
fn payment_and_present_future_values() {
    // Closed forms: pmt = -(r*(pv*(1+r)^n + fv)) / ((1+r*type)*((1+r)^n - 1)).
    assert_close(number("PMT(0.05/12, 60, -10000)"), 188.7123364401099, "PMT");
    assert_close(number("PMT(0.08/12, 10, -10000, 0, 1)"), 1030.1643271779772, "PMT type=1");
    assert_close(number("FV(0.06/12, 10, -200, -500, 1)"), 2581.4033740601362, "FV");
    assert_close(number("FV(0.05, 10, -100, -1000)"), 2886.683880332326, "FV arrear");
    assert_close(number("PV(0.08/12, 12*15, -1500)"), 156960.88823487246, "PV");
    assert_close(number("PV(0.06/12, 10, -200, 0, 1)"), 1955.8127840179968, "PV type=1");
    assert_close(number("NPER(0.01, -100, 1000)"), 10.588644459423241, "NPER");
    assert_close(number("NPER(0, -100, 1000)"), 10.0, "NPER zero rate");
    assert_close(number("RATE(60, -200, 8000)"), 0.014394781000913973, "RATE");
    assert_error("PMT(-1, 10, 1000)");
    assert_error("FV(-1.5, 10, -100)");
    assert_error("NPER(0.01, 100, -20000)");
    assert_error("RATE(10, 100, 1000)");
}

#[test]
fn interest_and_principal_schedules() {
    assert_close(number("IPMT(0.1/12, 1, 36, 8000)"), -66.66666666666667, "IPMT first");
    assert_close(number("IPMT(0.1/12, 2, 36, 8000)"), -65.07107640929972, "IPMT second");
    assert_close(number("PPMT(0.1/12, 2, 36, 8000)"), -193.0664211414009, "PPMT second");
    assert_close(number("IPMT(0.1/12, 1, 36, 8000, 0, 1)"), 0.0, "IPMT advance first");
    assert_close(number("CUMPRINC(0.09/12, 360, 125000, 13, 24, 0)"), -934.1071234208848, "CUMPRINC");
    assert_error("IPMT(0.1/12, 0, 36, 8000)");
    assert_error("IPMT(0.1/12, 37, 36, 8000)");
    assert_error("CUMIPMT(0.09/12, 360, 125000, 0, 24, 0)");
    assert_error("CUMIPMT(0.09/12, 360, 125000, 13, 361, 0)");
    assert_error("CUMPRINC(0, 360, 125000, 13, 24, 0)");
    // Unlike PMT/FV, the cumulative functions accept only the documented 0 or 1 for Type.
    assert_error("CUMIPMT(0.09/12, 360, 125000, 13, 24, 2)");
    assert_error("CUMPRINC(0.09/12, 360, 125000, 13, 24, -1)");
}

#[test]
fn cumulative_schedule_sums_match_per_period_interest() {
    let expected_interest: f64 = (13..=24).map(|period| number(&format!("IPMT(0.09/12, {period}, 360, 125000)"))).sum();
    assert_close(number("CUMIPMT(0.09/12, 360, 125000, 13, 24, 0)"), expected_interest, "CUMIPMT sum");
    assert_close(number("CUMIPMT(0.09/12, 360, 125000, 13, 24, 0)"), -11135.232130750835, "CUMIPMT closed form");

    let expected_principal: f64 = (1..=4).map(|period| number(&format!("PPMT(0.1/12, {period}, 36, 8000, 0, 1)"))).sum();
    assert_close(number("CUMPRINC(0.1/12, 36, 8000, 1, 4, 1)"), expected_principal, "CUMPRINC advance sum");
}

#[test]
fn simple_interest_and_rates() {
    assert_close(number("ISPMT(0.1/12, 1, 36, 8000000)"), -64814.81481481482, "ISPMT");
    assert_close(number("EFFECT(0.0525, 4)"), 0.05354266737075819, "EFFECT");
    assert_close(number("NOMINAL(0.1, 4)"), 0.09645475633778045, "NOMINAL");
    assert_close(number("PDURATION(0.025, 2000, 2200)"), 3.859866162622648, "PDURATION");
    assert_close(number("RRI(96, 10000, 11000)"), 0.0009933073762913303, "RRI");
    assert_close(number("RRI(10, 1000, 0)"), -1.0, "RRI to zero");
    assert_error("EFFECT(0, 4)");
    assert_error("EFFECT(-0.01, 4)");
    assert_error("EFFECT(0.1, 0)");
    assert_error("NOMINAL(0, 4)");
    assert_error("PDURATION(0, 2000, 2200)");
    assert_error("RRI(0, 1000, 1100)");
    assert_error("RRI(10, 0, 1100)");
    assert_error("ISPMT(0.1, 1, 0, 1000)");
}

#[test]
fn fractional_dollar_prices() {
    assert_close(number("DOLLARDE(1.02, 16)"), 1.125, "DOLLARDE 16ths");
    assert_close(number("DOLLARDE(1.1, 32)"), 1.3125, "DOLLARDE 32nds");
    assert_close(number("DOLLARDE(-1.02, 16)"), -1.125, "DOLLARDE negative");
    assert_close(number("DOLLARFR(1.125, 16)"), 1.02, "DOLLARFR 16ths");
    assert_close(number("DOLLARFR(1.125, 32)"), 1.04, "DOLLARFR 32nds");
    assert_error("DOLLARDE(1.02, 0)");
    assert_error("DOLLARFR(1.125, -2)");
}

#[test]
fn straight_line_and_sum_of_years_depreciation() {
    assert_close(number("SLN(30000, 7500, 10)"), 2250.0, "SLN");
    assert_close(number("SYD(30000, 7500, 10, 1)"), 4090.909090909091, "SYD first");
    assert_close(number("SYD(30000, 7500, 10, 10)"), 409.09090909090907, "SYD last");
    assert_error("SLN(30000, 7500, 0)");
    assert_error("SYD(30000, 7500, 10, 11)");
}

#[test]
fn declining_balance_depreciation() {
    assert_close(number("DB(1000000, 100000, 6, 1, 7)"), 186083.33333333334, "DB first");
    assert_close(number("DB(1000000, 100000, 6, 7, 7)"), 15845.098473848071, "DB final partial");
    assert_close(number("DDB(2400, 300, 10, 1)"), 480.0, "DDB first");
    assert_close(number("DDB(2400, 300, 10, 2)"), 384.0, "DDB second");
    assert_close(number("VDB(2400, 300, 10, 0, 1)"), 480.0, "VDB first year");
    assert_close(number("VDB(2400, 300, 10, 0, 0.875, 1.5)"), 315.0, "VDB partial with factor");
    assert_close(number("VDB(2400, 300, 10, 0, 10)"), 2100.0, "VDB full life");
    assert_close(number("VDB(2400, 300, 10, 6, 10)"), 329.1456000000003, "VDB partial range");
    assert_close(number("VDB(2400, 300, 10, 0.5, 1.5)"), 432.0, "VDB fractional bounds");
    assert_error("DB(1000000, 100000, 6, 9)");
    assert_error("DDB(2400, 300, 10, 11)");
    assert_error("VDB(2400, 300, 10, 0, 11)");
}

#[test]
fn french_accounting_depreciation() {
    assert_close(number("AMORDEGRC(2400, DATE(2008,8,19), DATE(2008,12,31), 300, 1, 0.15, 1)"), 776.0, "AMORDEGRC period 1");
    assert_close(number("AMORDEGRC(2400, DATE(2008,8,19), DATE(2008,12,31), 300, 0, 0.15, 1)"), 330.0, "AMORDEGRC period 0");
    assert_close(number("AMORDEGRC(2400, DATE(2008,8,19), DATE(2008,12,31), 300, 2, 0.15, 1)"), 485.0, "AMORDEGRC period 2");
    assert_close(number("AMORLINC(2400, DATE(2008,8,19), DATE(2008,12,31), 300, 0, 0.15, 1)"), 131.8032786885246, "AMORLINC prorated");
    assert_close(number("AMORLINC(2400, DATE(2008,8,19), DATE(2008,12,31), 300, 1, 0.15, 1)"), 360.0, "AMORLINC full period");
    assert_close(number("AMORLINC(2400, DATE(2008,8,19), DATE(2008,12,31), 300, 0, 0.15, 0)"), 132.0, "AMORLINC 30/360");
    // US 30/360 February rules use the actual last day of February: Feb 28 2024 is not the last day
    // of a leap February, so it stays 28 and a 31 end day stays 31 (33 days).
    assert_close(number("AMORLINC(2400, DATE(2024,2,28), DATE(2024,3,31), 300, 0, 0.15, 0)"), 33.0, "US 30/360 leap February");
    // A last-day-of-February start becomes day 30, and an end-February date that is not also a
    // last-day-of-February start keeps its own day.
    assert_close(number("AMORLINC(2400, DATE(2023,2,28), DATE(2023,3,31), 300, 0, 0.15, 0)"), 30.0, "US 30/360 February start");
    assert_close(number("AMORLINC(2400, DATE(2023,1,15), DATE(2023,2,28), 300, 0, 0.15, 0)"), 43.0, "US 30/360 February end");
    // European 30/360 has no February special case: only day 31 becomes 30.
    assert_close(number("AMORLINC(2400, DATE(2023,1,15), DATE(2023,2,28), 300, 0, 0.15, 4)"), 43.0, "European 30/360 February");
    assert_error("AMORDEGRC(2400, DATE(2008,8,19), DATE(2008,12,31), 300, 0, 0.22, 0)");
    assert_error("AMORLINC(2400, DATE(2008,12,31), DATE(2008,8,19), 300, 0, 0.15, 0)");
    assert_error("AMORLINC(2400, DATE(2008,8,19), DATE(2008,12,31), 300, 0, 0.15, 2)");
}

#[test]
fn amordegrc_huge_period_terminates() {
    // A period past the supported bound is rejected before the loop (a user-supplied 10^15 period
    // used to hang the evaluator).
    assert_error("AMORDEGRC(2400, DATE(2008,8,19), DATE(2008,12,31), 0, 1000000000000000, 0.15, 1)");
    // Within the bound, the loop still stops once the rounded depreciation reaches zero (0.15 of
    // 2400 is exhausted long before period 500,000).
    let value = number("AMORDEGRC(2400, DATE(2008,8,19), DATE(2008,12,31), 0, 500000, 0.15, 1)");
    assert_eq!(value, 0.0);
}

#[test]
fn irregular_cash_flows() {
    assert_close(number("XNPV(CashFlows, CashFlows[Amount], CashFlows[Date], 0.09)"), -356.8911834998921, "XNPV");
    assert_close(number("XIRR(CashFlows, CashFlows[Amount], CashFlows[Date])"), 0.035365618646134966, "XIRR");
    assert_close(
        number("XIRR(FILTER(CashFlows, CashFlows[Amount] < 0 || CashFlows[Amount] >= 2750), CashFlows[Amount], CashFlows[Date])"),
        0.035365618646134966,
        "XIRR filtered",
    );
    assert_error("XIRR(FILTER(CashFlows, CashFlows[Amount] > 100000), CashFlows[Amount], CashFlows[Date])");
    assert_error("XIRR(LateCash, LateCash[Amount], LateCash[Date])");
    assert_error("XIRR(FILTER(CashFlows, CashFlows[Amount] > 0), CashFlows[Amount], CashFlows[Date])");
    assert_error("XNPV(CashFlows, CashFlows[Amount], CashFlows[Date], -1)");
    assert_error("XNPV(FILTER(CashFlows, CashFlows[Amount] > 100000), CashFlows[Amount], CashFlows[Date], 0.09)");
    assert_eq!(
        number("XIRR(FILTER(CashFlows, CashFlows[Amount] > 0), CashFlows[Amount], CashFlows[Date], 0.1, -99)"),
        -99.0,
        "XIRR alternate result"
    );
}

#[test]
fn rate_reports_a_non_converged_candidate() {
    // With a zero present and future value the residual is the payment at every rate, so no rate
    // solves the annuity equation and the solver must not return the value where its step stalled.
    match eval("RATE(1, 100, 0, 0, 0, 0)") {
        Ok(value) => panic!("RATE must not return {value:?} without a solution"),
        Err(message) => assert!(message.contains("did not converge"), "{message}"),
    }
}

#[test]
fn tiny_rates_keep_the_annuity_limit() {
    // `growth - 1` rounds to zero at 1e-17; the annuity factor must keep its limit of `nper`.
    assert_close(number("PMT(1e-17, 10, 100)"), -10.0, "PMT at a tiny rate");
    assert_close(number("FV(1e-17, 10, -10)"), 100.0, "FV at a tiny rate");
    assert_close(number("PV(1e-17, 10, -10)"), 100.0, "PV at a tiny rate");
}

#[test]
fn rate_rejects_a_constant_residual_at_any_scale() {
    // A zero present/future value makes the payment the residual at every rate; shrinking the
    // payment must not shrink the residual below a fixed tolerance.
    for payment in ["100", "0.0000000001"] {
        let source = format!("RATE(1, {payment}, 0, 0, 0, 0)");
        match eval(&source) {
            Ok(value) => panic!("RATE must not return {value:?} for `{source}`"),
            Err(message) => assert!(message.contains("did not converge"), "{message}"),
        }
    }
}

#[test]
fn rate_scales_the_initial_guess_check_to_the_cash_flows() {
    // The same equation in smaller units: pv 1e-16, payment -2e-16 has the solution 1, and the
    // initial guess's tiny absolute residual must not be accepted as converged at 0.1.
    assert_close(number("RATE(1, -2, 1, 0, 0, 0)"), 1.0, "RATE in major units");
    assert_close(number("RATE(1, -0.0000000000000002, 0.0000000000000001, 0, 0, 0)"), 1.0, "RATE in tiny units");
}

#[test]
fn rate_accepts_a_root_whose_terms_cancel() {
    // At 0.41 the present-value and payment terms are both near 0.084 but the inputs are ~1e-16,
    // so the tolerance must follow the evaluated terms, not the raw inputs.
    assert_close(number("RATE(100, -0.000000000000000041, 0.0000000000000001, -0.0000000000000001, 0, 0.41)"), 0.41, "RATE with cancelling terms");
    // An ordinary-scale root still converges.
    assert_close(number("RATE(1, -100, 50, 0, 0, 0.1)"), 1.0, "RATE with an ordinary root");
}

#[test]
fn xirr_uses_the_alternate_for_an_empty_cash_flow_table() {
    assert_eq!(eval("XIRR(FILTER(CashFlows, FALSE()), CashFlows[Amount], CashFlows[Date], 0.1, 42)"), Ok(Scalar::Integer(42)));
}

#[test]
fn xirr_is_independent_of_cash_flow_units() {
    let source = "XIRR(DATATABLE(\"Amount\", DOUBLE, \"Date\", DATETIME, { { -0.000000000000001, 44927.0 }, { 0.000000000000002, 45292.0 } }), [Amount], [Date])";
    assert_close(number(source), 1.0, "XIRR of a tiny schedule");
}

#[test]
fn rate_solves_a_tiny_initial_rate() {
    assert_close(number("RATE(1, -2, 1, -1, 0, 1e-17)"), 2.0, "RATE near zero");
}

#[test]
fn cumulative_interest_at_a_tiny_rate_matches_ipmt() {
    let cumulative = number("CUMIPMT(1e-20, 10, 1000, 1, 1, 0)");
    let single = number("IPMT(1e-20, 1, 10, 1000, 0, 0)");
    // Relative tolerance: an absolute tolerance would accept zero at this scale.
    assert_relative_close(cumulative, single, "CUMIPMT tiny rate vs IPMT");
}

#[test]
fn rate_rejects_a_tiny_discounted_term_with_no_root() {
    // 1000·(1+r)^120 never reaches zero for r > -1; the tiny residual at -0.3 is the only term,
    // not a cancellation.
    assert!(eval("RATE(120, 0, 1000, 0, 0, -0.3)").is_err());
}

#[test]
fn xirr_consolidates_same_date_payments_and_uses_the_alternate() {
    let source = r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -100, 44927.0 }, { 100, 44927.0 }, { 100, 45292.0 } }), [Amount], [Date], 1e12, 42)"#;
    assert_eq!(eval(source), Ok(Scalar::Integer(42)));
}

#[test]
fn rate_rejects_an_infinite_term_scale() {
    assert!(eval("RATE(1, 1e308, 0, -9e307, 0, 0)").is_err());
}

#[test]
fn xirr_keeps_small_payments_when_large_same_date_values_cancel() {
    let source = r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { 1e20, 44927.0 }, { -100, 44927.0 }, { -1e20, 44927.0 }, { 200, 45292.0 } }), [Amount], [Date], 0.1, 42)"#;
    assert_close(number(source), 1.0, "same-date cancellation");
}

#[test]
fn xirr_brackets_a_long_schedule_away_from_the_underflowing_bound() {
    let source = r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -100, 44927.0 }, { 200, 59527.0 } }), [Amount], [Date], 10, 42)"#;
    assert_close(number(source), 2f64.powf(1.0 / 40.0) - 1.0, "40-year rate");
}

#[test]
fn xnpv_requires_both_signs() {
    assert!(eval(r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { 100, 44927.0 }, { 110, 45292.0 } }), [Amount], [Date], 0)"#).is_err());
    assert_close(
        number(r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -100, 44927.0 }, { 110, 44927.0 } }), [Amount], [Date], 0)"#),
        10.0,
        "same-date XNPV",
    );
}

#[test]
fn rate_rejects_an_advance_guess_at_the_domain_edge() {
    assert!(eval("RATE(1, 1, 0, 0, 1, -1 + 1e-15)").is_err());
}

#[test]
fn xirr_scales_original_payments_before_consolidating() {
    let source = r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -1e308, 44927.0 }, { 1e308, 45292.0 }, { 1e308, 45292.0 } }), [Amount], [Date], 0.1, 42)"#;
    assert_close(number(source), 1.0, "scaled consolidation");
}

#[test]
fn xirr_ignores_a_zero_payment_with_an_overflowing_discount_factor() {
    let source =
        r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -100, 44927.0 }, { 200, 45292.0 }, { 0, 446427.0 } }), [Amount], [Date], 0.1, 42)"#;
    assert_close(number(source), 1.0, "zero far-future payment");
}

#[test]
fn xnpv_ignores_zero_and_overflowing_discount_terms() {
    assert_close(
        number(
            r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -100, 44927.0 }, { 200, 45292.0 }, { 0, 446427.0 } }), [Amount], [Date], 10)"#,
        ),
        -100.0 + 200.0 / 11.0,
        "zero far-future XNPV",
    );
    assert_close(
        number(r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -100, 44927.0 }, { 200, 446427.0 } }), [Amount], [Date], 1)"#),
        -100.0,
        "overflowing nonzero term",
    );
}

#[test]
fn rate_rejects_one_period_zero_pv_with_a_constant_residual() {
    assert!(eval("RATE(1, 1, 0, -0.999999999999999, 0, 0.1)").is_err());
}

#[test]
fn rate_brackets_after_newton_leaves_the_domain_with_an_explicit_guess() {
    assert_close(number("RATE(0.5, 0, 1, -0.1, 0, 0)"), -0.99, "bracketed RATE");
}

#[test]
fn nper_keeps_the_period_count_at_a_tiny_rate() {
    // pv and payment terms differ by 1e-15; dividing them rounds to 1.0000000000000002 and `ln`
    // turns that into 22.2 periods. The difference must be taken from the terms directly.
    assert_close(number("NPER(1e-17, -10, 100)"), 10.0, "NPER at a tiny rate");
    assert_close(number("NPER(1e-17, -10, 100, 0, 1)"), 10.0, "advance NPER at a tiny rate");
}

#[test]
fn cumulative_interest_prefix_does_not_cancel_at_a_tiny_rate() {
    // Period 1 has interest -pv*rate; the combined prefix form would subtract two ~100 values and
    // lose those digits. A relative comparison also fails if CUMIPMT returns zero.
    let cumulative = number("CUMIPMT(1e-17, 10, 100, 1, 1, 0)");
    let single = number("IPMT(1e-17, 1, 10, 100, 0, 0)");
    assert_relative_close(cumulative, single, "CUMIPMT tiny-rate prefix vs IPMT");
}

#[test]
fn rate_keeps_the_advance_payment_term_at_a_tiny_root() {
    // The equation is `(1 + rate) - 2^-53 = 0`; `series + factor - 1` rounds the payment term to
    // zero, while `pmt*(1+rate)*series` keeps it.
    let expected = -1.0 + 2f64.powi(-53);
    let actual = number("RATE(1, 1, 0, -1.1102230246251565e-16, 1, -0.9999999999999999)");
    // The adjacent representable rate (-1 + 2^-52) doubles the payment term and must not pass.
    assert_eq!(1.0 + actual, 2f64.powi(-53), "RATE expected the exact root {expected}, got {actual}");
}

#[test]
fn rate_bracket_requires_a_sign_change() {
    // `1 + rate = 0` has no root above -1; a near-boundary sample with a tiny residual must not be
    // accepted as an approximate solution.
    assert_error("RATE(2, 1, 0, -1, 0, 0)");
}

#[test]
fn xnpv_keeps_compensated_summation() {
    // 1e20 and -1e20 cancel on the same date, but plain accumulation would drop the -100 between
    // them; the discounted total must remain 100.
    let source = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { 1e20, 44927.0 }, { -100, 44927.0 }, { -1e20, 44927.0 }, { 200, 45292.0 } }), [Amount], [Date], 0)"#;
    assert_close(number(source), 100.0, "compensated XNPV");
}

#[test]
fn xnpv_discounts_a_payment_whose_denominator_overflows() {
    // 2^1025 overflows f64, but 1e308/2^1025 is about 0.278, so the payment still contributes.
    let source = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -1, 44927.0 }, { 1e308, 419052.0 } }), [Amount], [Date], 1)"#;
    assert_close(number(source), -0.7218657676865742, "overflowing XNPV denominator");
}

#[test]
fn xirr_brackets_after_a_stalled_candidate_fails_validation() {
    // Newton stops one step after the initial guess, but that candidate is not a root; the
    // bracketing fallback must still run instead of returning the alternate.
    let source =
        r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -100, 44927.0 }, { 200, 45292.0 } }), [Amount], [Date], -0.999999999999999, 42)"#;
    assert_close(number(source), 1.0, "stalled XIRR candidate");
}

#[test]
fn xirr_keeps_a_candidate_whose_far_payment_discount_overflows() {
    // The payment 1100 years out has a discount factor that overflows `f64`; its contribution
    // rounds to zero, which must not reject the candidate the other two payments pin at rate 1.
    let source =
        r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -100, 44927.0 }, { 200, 45292.0 }, { 1, 446427.0 } }), [Amount], [Date], 1, 42)"#;
    assert_close(number(source), 1.0, "overflowing XIRR discount factor");
}

#[test]
fn xnpv_keeps_exact_amounts_at_a_zero_rate() {
    // A zero rate must not round the payments through `exp(ln(x))`: the two same-date flows
    // differ by exactly 2, and that difference is the answer.
    let source = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { 10000000000000002, 44927.0 }, { -10000000000000000, 44927.0 } }), [Amount], [Date], 0)"#;
    assert_close(number(source), 2.0, "exact zero-rate XNPV");
}

#[test]
fn financial_numeric_edge_cases_keep_their_documented_results() {
    // A high-rate long schedule must discount rather than overflow before dividing.
    assert_close(number("PV(1, 1100, -100)"), 100.0, "high-rate PV");
    // A ratio far from one takes ln(ratio); the offset form would round to exactly -1 here.
    assert_close(number("NPER(-0.1, 0, 1, -1e-20)"), 437.0869065356566, "far-from-one NPER");
    // Forward-growth prefixes cancel at rate=1; the balance identity keeps the amortisation.
    assert_close(number("CUMIPMT(1, 60, 1000, 1, 60, 0)"), -59000.0, "large-growth CUMIPMT");
    assert_close(number("CUMPRINC(1, 60, 1000, 1, 60, 0)"), -1000.0, "large-growth CUMPRINC");
    // The advance payment type cancels the same way: at rate=1 the full schedule charges 29000
    // of interest and returns the 1000 of principal, not a zero prefix.
    assert_close(number("CUMIPMT(1, 60, 1000, 1, 60, 1)"), -29000.0, "large-growth advance CUMIPMT");
    assert_close(number("CUMPRINC(1, 60, 1000, 1, 60, 1)"), -1000.0, "large-growth advance CUMPRINC");
    // Full-term contract for both payment types: the interest and the principal together are the
    // sum of the payments, so neither prefix may drift or cancel.
    for &advance in &[0.0, 1.0] {
        let interest = number(&format!("CUMIPMT(1, 60, 1000, 1, 60, {advance})"));
        let principal = number(&format!("CUMPRINC(1, 60, 1000, 1, 60, {advance})"));
        let payments = 60.0 * number(&format!("PMT(1, 60, 1000, 0, {advance})"));
        assert_close(interest + principal, payments, "interest + principal = payments");
    }
    // Large opposite-signed flows must cancel before the result is returned.
    let source =
        r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { 1e308, 44927.0 }, { -1e308, 44927.0 }, { 200, 45292.0 } }), [Amount], [Date], 0)"#;
    assert_close(number(source), 200.0, "large-cancellation XNPV");
    // A denominator the caller never supplied (1/0) must be rejected before the i64 cast.
    assert_error("DOLLARDE(1.5, 1/0)");
    assert_error("DOLLARFR(1.5, 1/0)");
}

#[test]
fn pmt_and_cumulative_interest_survive_large_growth() {
    // Forward growth overflows; dividing it out yields the limiting payment instead of an error.
    assert_close(number("PMT(1, 1100, 1000)"), -1000.0, "large-growth PMT");
    // Full-term interest must not cancel to zero; principal over the whole term is the loan.
    let interest = number("CUMIPMT(0.009, 10000, 1000, 1, 10000, 0)");
    let principal = number("CUMPRINC(0.009, 10000, 1000, 1, 10000, 0)");
    let payments = 10000.0 * number("PMT(0.009, 10000, 1000)");
    assert_close(interest + principal, payments, "CUMIPMT + CUMPRINC = payments");
    assert_close(principal, -1000.0, "full-term principal");
    assert_close(interest, -89000.0, "full-term interest");
}

#[test]
fn effect_and_nominal_preserve_tiny_rates() {
    assert_relative_close(number("EFFECT(1e-17, 4)"), 1e-17, "EFFECT tiny rate");
    assert_relative_close(number("NOMINAL(1e-17, 4)"), 1e-17, "NOMINAL tiny rate");
}

#[test]
fn xirr_keeps_a_tiny_net_payment_after_large_same_date_cancellation() {
    // The 1e308 pair cancels on the first date; the 1e-100 net must survive consolidation so the
    // root is 1 rather than the alternate.
    let source = r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { 1e308, 44927.0 }, { -1e308, 44927.0 }, { -1e-100, 44927.0 }, { 2e-100, 45292.0 } }), [Amount], [Date], 0.1, 42)"#;
    assert_close(number(source), 1.0, "tiny net XIRR");
}

#[test]
fn xnpv_keeps_a_tiny_payment_after_large_same_date_cancellation() {
    let source = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { 1e308, 44927.0 }, { -1e308, 44927.0 }, { 1e-100, 44927.0 } }), [Amount], [Date], 0)"#;
    assert_relative_close(number(source), 1e-100, "tiny net XNPV");
}

#[test]
fn xirr_brackets_a_long_schedule_below_the_representable_bound() {
    // The root is about -0.477, below the old `exp(-700 / max_offset) - 1` lower bound; the
    // log-scaled residual keeps the search finite near -1.
    let source = r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -1, 44927.0 }, { 1e-310, 446427.0 } }), [Amount], [Date], 0.1, 42)"#;
    let expected = 1e-310_f64.powf(1.0 / 1100.0) - 1.0;
    assert_close(number(source), expected, "long schedule XIRR");
}

#[test]
fn pmt_uses_the_inverse_growth_form_before_the_numerator_overflows() {
    // The forward growth factor 2^1020 is finite, but multiplying it by the principal overflows;
    // the inverse form returns the limiting payment.
    assert_close(number("PMT(1, 1020, 1000)"), -1000.0, "PMT at finite large growth");
    assert_close(number("PMT(1, 1020, 1000, 0, 1)"), -500.0, "advance PMT at finite large growth");
}

#[test]
fn late_period_interest_comes_from_the_discounted_balance() {
    // The final payment of `PMT(1, 60, 60, 1000)` is about -1000; the balance just before the
    // last period is 500, so the split is about -500 interest and -500 principal. Forward
    // growth subtracts two ~5.8e20 terms and cannot retain that balance.
    assert_close(number("IPMT(1, 60, 60, 1000)"), -500.0, "late arrears interest");
    assert_close(number("PPMT(1, 60, 60, 1000)"), -500.0, "late arrears principal");
    let interest = number("IPMT(1, 60, 60, 1000)");
    let principal = number("PPMT(1, 60, 60, 1000)");
    assert_close(interest + principal, number("PMT(1, 60, 1000)"), "arrears split sums to payment");
    // Advance payments: the final payment is about -500 and the balance is 250.
    assert_close(number("IPMT(1, 60, 60, 1000, 0, 1)"), -250.0, "late advance interest");
    assert_close(number("PPMT(1, 60, 60, 1000, 0, 1)"), -250.0, "late advance principal");
    let interest = number("IPMT(1, 60, 60, 1000, 0, 1)");
    let principal = number("PPMT(1, 60, 60, 1000, 0, 1)");
    assert_close(interest + principal, number("PMT(1, 60, 1000, 0, 1)"), "advance split sums to payment");
}

#[test]
fn rate_rejects_a_boundary_only_root_at_the_newton_guess() {
    // The equation reduces to `1 + rate = 0`; its only root is the excluded boundary -1. At the
    // supplied guess the residual is tiny, but Newton would step to -1.
    assert_error("RATE(2, 1, 0, -1, 0, -0.9999999999999999)");
}

#[test]
fn xnpv_keeps_small_bins_after_cross_bin_cancellation() {
    // 2^1023 - 2^1022 - 2^1022 cancels exactly across exponent bins; scaling the 2^-100 bin by
    // 2^-1123 would zero it before the cancellation.
    let source = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { 8.98846567431158e307, 44927.0 }, { -4.49423283715579e307, 44927.0 }, { -4.49423283715579e307, 44927.0 }, { 7.888609052210118e-31, 44927.0 } }), [Amount], [Date], 0)"#;
    assert_relative_close(number(source), 2f64.powi(-100), "cross-bin XNPV residual");
}

#[test]
fn xirr_keeps_a_tiny_net_payment_after_cross_bin_cancellation() {
    // The two large bins cancel on the first date; the -2^-100 net must survive consolidation so
    // the +2^-99 payment one year later gives a root of 1 instead of the alternate.
    let source = r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { 8.98846567431158e307, 44927.0 }, { -4.49423283715579e307, 44927.0 }, { -4.49423283715579e307, 44927.0 }, { -7.888609052210118e-31, 44927.0 }, { 1.5777218104420236e-30, 45292.0 } }), [Amount], [Date], 0.1, 42)"#;
    assert_close(number(source), 1.0, "cross-bin XIRR tiny net");
}

#[test]
fn xirr_keeps_a_tiny_payment_next_to_a_huge_one() {
    // -1e-100 at the first date and 1e308 1100 years later: scaling the schedule to the huge
    // payment rounded the first one to zero and dropped it, so the solver saw one sign only.
    let source = r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -1e-100, 44927.0 }, { 1e308, 446427.0 } }), [Amount], [Date], 0.1, 42)"#;
    let expected = 10f64.powf(408.0 / 1100.0) - 1.0;
    assert_close(number(source), expected, "tiny payment beside a huge one");
}

#[test]
fn pmt_scales_the_future_value_when_the_discount_underflows() {
    // 2^-1100 underflows to zero alone, but 1e308 * 2^-1100 is still representable.
    let expected = -(1e308_f64 * f64::from_bits(1) * 2f64.powi(-26));
    assert_relative_close(number("PMT(1, 1100, 0, 1e308)"), expected, "PMT with an underflowing discount");
    assert_eq!(number("PMT(1, 1100, 0, 0)"), 0.0, "zero future value stays zero");
    // At 1074.5 periods the standalone discount is subnormal (rounded to 2^-1074 instead of
    // 2^-1074.5), so multiplying it directly overstates the payment by ~41%; scale in the log
    // domain instead.
    let expected = -((1e308_f64.ln() - 1074.5 * std::f64::consts::LN_2).exp());
    assert_relative_close(number("PMT(1, 1074.5, 0, 1e308)"), expected, "PMT with a subnormal discount");
    // A future value discounted below half the smallest subnormal is negligible, not an error.
    assert_close(number("PMT(1, 1e10, 1000, 1)"), -1000.0, "PMT with a negligible future value");
    assert_close(number("IPMT(1, 1, 1e10, 1000, 1)"), -1000.0, "IPMT with a negligible future value");
    assert_close(number("PPMT(1, 1, 1e10, 1000, 1)"), 0.0, "PPMT with a negligible future value");
}

#[test]
fn negative_rate_schedules_use_forward_balances() {
    // Backward discounting overflows at a negative rate; the forward balances keep the split.
    assert_close(number("IPMT(-0.5, 2, 60, 1000, -1000)"), 500.0, "negative-rate IPMT");
    assert_close(number("PPMT(-0.5, 2, 60, 1000, -1000)"), 0.0, "negative-rate PPMT");
    assert_close(number("IPMT(-0.5, 2, 60, 1000, -1000, 1)"), 1000.0, "negative-rate advance IPMT");
    assert_close(number("PPMT(-0.5, 2, 60, 1000, -1000, 1)"), 0.0, "negative-rate advance PPMT");
}

#[test]
fn rate_normalizes_the_boundary_quotient_before_summing_magnitudes() {
    // The two quotient terms are -1e308 and 1e308; their absolute sum overflows but they cancel
    // to zero at rate -0.75.
    assert_close(number("RATE(0.5, 1.5e308, -5e307, 0, 1, -0.75)"), -0.75, "RATE with large quotient terms");
}

#[test]
fn xnpv_and_xirr_keep_the_bin_compensation() {
    // The bin holds total 2 and compensation 2^-52; rounding the pair to 2 before merging would
    // cancel it against -2.
    let source = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { 1, 44927.0 }, { 1.0000000000000002, 44927.0 }, { -2, 44927.0 } }), [Amount], [Date], 0)"#;
    assert_relative_close(number(source), 2f64.powi(-52), "XNPV bin compensation");
    // With the signs reversed the first-date net is -2^-52, so +2^-51 one year later gives rate 1.
    let source = r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -1, 44927.0 }, { -1.0000000000000002, 44927.0 }, { 2, 44927.0 }, { 4.440892098500626e-16, 45292.0 } }), [Amount], [Date], 0.1, 42)"#;
    assert_close(number(source), 1.0, "XIRR bin compensation");
}

#[test]
fn xirr_brackets_a_root_close_to_the_negative_boundary() {
    // The root is -1 + 2^-40, below the old -1 + 1e-12 fallback start. Compare the distance
    // from -1: an absolute tolerance on the rate would accept the first representable rate
    // -1 + 2^-53, which sits within 1e-9 of the expected -1 + 2^-40.
    let source =
        r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -1, 44927.0 }, { 9.094947017729282e-13, 45292.0 } }), [Amount], [Date], 0.1, 42)"#;
    let rate = number(source);
    let distance = 1.0 + rate;
    assert!((distance - 2f64.powi(-40)).abs() <= 2f64.powi(-52), "XIRR near -1: expected 1 + rate ≈ 2^-40, got {rate}");
}

#[test]
fn xnpv_keeps_tiny_scaled_terms_until_the_sum() {
    // -2^-1074 at the first date and eight payments of 1 at +1076 years: each later term is
    // 2^-1076, below half the smallest subnormal. Rounding each term to zero individually loses
    // the net +2^-1074; XNPV's exponent sum combines them before rounding the final result.
    let split = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -4.9406564584124654e-324, 44927.0 }, { 1, 437667.0 }, { 1, 437667.0 }, { 1, 437667.0 }, { 1, 437667.0 }, { 1, 437667.0 }, { 1, 437667.0 }, { 1, 437667.0 }, { 1, 437667.0 } }), [Amount], [Date], 1)"#;
    assert_eq!(number(split), f64::from_bits(1), "eight tiny terms combine into the minimum subnormal");
    // Merging the eight same-date payments is equivalent and keeps the same sum.
    let merged =
        r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -4.9406564584124654e-324, 44927.0 }, { 8, 437667.0 } }), [Amount], [Date], 1)"#;
    assert_eq!(number(merged), f64::from_bits(1), "merged tiny payment");
}

#[test]
fn xnpv_rounds_a_sum_near_half_the_smallest_subnormal_upward() {
    // -2^-1074 at the first date and seven payments of 1 at +1076 years: each later term is
    // 2^-1076, so the exact sum is 3 * 2^-1076 = 1.5 * 2^-1075, which rounds to 2^-1074.
    // normalized() keeps that as (1.5, -1075); scaling through pow2(-1075) would return zero.
    let source = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -4.9406564584124654e-324, 44927.0 }, { 1, 437667.0 }, { 1, 437667.0 }, { 1, 437667.0 }, { 1, 437667.0 }, { 1, 437667.0 }, { 1, 437667.0 }, { 1, 437667.0 } }), [Amount], [Date], 1)"#;
    assert_eq!(number(source), f64::from_bits(1), "seven tiny terms round up to the minimum subnormal");
}

#[test]
fn xnpv_keeps_tiny_terms_under_a_finite_discount_factor() {
    // Rate 1 over 1000 years has the finite discount factor 2^1000. A later payment of 2^-76
    // becomes 2^-1076, which direct division underflows to zero. Eight such terms plus
    // -2^-1074 at the first date give +2^-1074, so the tiny terms must be kept scaled.
    let source = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -4.9406564584124654e-324, 44927.0 }, { 1.3234889800848443e-23, 409927.0 }, { 1.3234889800848443e-23, 409927.0 }, { 1.3234889800848443e-23, 409927.0 }, { 1.3234889800848443e-23, 409927.0 }, { 1.3234889800848443e-23, 409927.0 }, { 1.3234889800848443e-23, 409927.0 }, { 1.3234889800848443e-23, 409927.0 }, { 1.3234889800848443e-23, 409927.0 } }), [Amount], [Date], 1)"#;
    assert_eq!(number(source), f64::from_bits(1), "tiny terms under a finite factor combine into the minimum subnormal");
}

#[test]
fn xnpv_errors_when_subnormal_denominators_keep_distinct_log_magnitudes() {
    // Rate -0.5 at 1074 years has the minimum-subnormal denominator 2^-1074; 182 days later
    // the true denominator is 2^-1074.5, which also rounds to the same subnormal. The
    // overflowing quotients must keep their distinct log-domain magnitudes instead of
    // cancelling two equal scaled terms back to -1; the discounted sum is not finite.
    let source = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -1, 0.0 }, { 1, 392010.0 }, { -1, 392192.0 } }), [Amount], [Date], -0.5)"#;
    assert_error(source);
}

#[test]
fn xnpv_keeps_the_difference_of_tiny_same_date_payments_under_a_subnormal_factor() {
    // Rate -0.5 at 1074 years is the subnormal factor 2^-1074. Two same-date payments that
    // differ by one ulp (about 2^-102 relative) scale to near 1e308 and their difference,
    // about 3.99e292, must survive the log-domain path instead of cancelling to -1.
    let source = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -1, 0.0 }, { 1e-15, 392010.0 }, { -9.999999999999999e-16, 392010.0 } }), [Amount], [Date], -0.5)"#;
    let expected = (1e-15_f64 - 9.999999999999999e-16) / f64::from_bits(1);
    assert_relative_close(number(source), expected, "same-date tiny payments under a subnormal factor");
}

#[test]
fn xirr_accepts_a_root_at_the_first_representable_rate() {
    // -1 up front and 2^-53 exactly 365 days later: the exact root is -1 + 2^-53, the first
    // representable rate above -1. The fallback must validate that lower endpoint instead of
    // stepping past it, where the next representable neighbor fails the residual check.
    let source =
        r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -1, 44927.0 }, { 1.1102230246251565e-16, 45292.0 } }), [Amount], [Date], 0.1, 42)"#;
    assert_eq!(number(source), -1.0 + 2f64.powi(-53), "XIRR at the first representable rate");
}

#[test]
fn pr3410_pmt_preserves_cancelling_principal_growth() {
    // factor rounds to 1 at rate 1e-17, so the direct numerator pv*factor + fv cancels to zero;
    // the stable form keeps pv * growth_minus_one = ~1e-14 and returns the interest-only payment.
    assert_relative_close(number("PMT(1e-17, 10, 100, -100)"), -1e-15, "PMT cancelling principal growth");
    // The inverse form keeps the same growth term when the tiny rate grows slightly above one.
    assert_relative_close(number("PMT(1e-15, 10, 100, -100)"), -1e-13, "PMT inverse cancelling principal growth");
}

#[test]
fn pr3410_rounds_fractional_type_periods_and_npery() {
    // PMT rounds Type: 0.1 -> 0 end-of-period, 0.6 -> 1 advance.
    assert_close(number("PMT(0.1, 10, 1000, 0, 0.1)"), number("PMT(0.1, 10, 1000, 0, 0)"), "PMT fractional type rounds to 0");
    assert_close(number("PMT(0.1, 10, 1000, 0, 0.6)"), number("PMT(0.1, 10, 1000, 0, 1)"), "PMT fractional type rounds to 1");
    // Cumulative bounds round before validation and count: 1..1.6 is 1..2.
    assert_close(number("CUMIPMT(0.1, 10, 1000, 1, 1.6, 0)"), number("CUMIPMT(0.1, 10, 1000, 1, 2, 0)"), "CUMIPMT rounded end period");
    assert_close(number("CUMPRINC(0.1, 10, 1000, 1, 1.6, 0)"), number("CUMPRINC(0.1, 10, 1000, 1, 2, 0)"), "CUMPRINC rounded bounds");
    assert_close(number("CUMIPMT(0.1, 10, 1000, 1, 2, 0.4)"), number("CUMIPMT(0.1, 10, 1000, 1, 2, 0)"), "CUMIPMT fractional type rounds to 0");
    assert_close(number("CUMIPMT(0.1, 10, 1000, 1, 2, 0.6)"), number("CUMIPMT(0.1, 10, 1000, 1, 2, 1)"), "CUMIPMT fractional type rounds to 1");
    assert_error("CUMIPMT(0.1, 10, 1000, 1, 2, 1.6)");
    // EFFECT/NOMINAL round Npery: 1.6 -> 2.
    assert_close(number("EFFECT(0.1, 1.6)"), 0.1025, "EFFECT rounded npery");
    assert_close(number("NOMINAL(0.1025, 1.6)"), 0.1, "NOMINAL rounded npery");
    // AMORDEGRC/AMORLINC round Period before conversion and validation: 0.6 -> 1.
    assert_close(number("AMORDEGRC(1000, DATE(2023,1,1), DATE(2023,1,1), 0, 0.6, 0.1, 3)"), 250.0, "AMORDEGRC rounded period");
    assert_close(number("AMORLINC(1000, DATE(2023,1,1), DATE(2023,1,1), 0, 0.6, 0.1, 3)"), 100.0, "AMORLINC rounded period");
    // Fractional Basis truncates before validation: 2.6 -> 2 is rejected, 3.7 -> 3 is actual/365.
    assert_error("AMORLINC(1000, DATE(2023,1,1), DATE(2023,2,1), 0, 0, 0.1, 2.6)");
    assert_close(
        number("AMORLINC(1000, DATE(2023,1,1), DATE(2023,2,1), 0, 0, 0.1, 3.7)"),
        31.0 / 365.0 * 100.0,
        "AMORLINC truncated basis selects actual/365",
    );
}

#[test]
fn pr3410_coderabbit_edge_cases() {
    assert_error("TIME(32768, 0, 0)");
    assert_close(number("PV(-0.5, 1050, 0, 1e-300)"), -1.2064114410120882e16, "PV overflow fallback");
    assert_close(number("PV(-0.5, 1050, 1, -2)"), 2.0, "PV fallback constant term");
    let source = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { 1.7976931348623157e308, 44927.0 }, { -1.7976931348623157e308, 44927.0 } }), [Amount], [Date], 0)"#;
    assert_close(number(source), 0.0, "large-magnitude XNPV cancellation");
    let source =
        r#"XIRR(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -100, 44927.0 }, { 50, 45292.0 }, { 100, 446427.0 } }), [Amount], [Date], -0.5)"#;
    // The overflowing payment makes -0.5 an invalid root, so it must not be returned verbatim.
    if let Ok(Scalar::Decimal(value)) = eval(source) {
        assert!((value + 0.5).abs() > 1e-9, "XIRR incorrectly accepted -0.5: {value}");
    }
}

#[test]
fn pr3410_boundary_amounts_survive_underflow_and_subnormals() {
    // PV: the discount factor rounds to zero at rate 1 / nper 1100, but `1e308 * 2^-1100` is
    // representable; the scaled product keeps it.
    assert_relative_close(number("PV(1, 1100, 0, 1e308)"), -7.362151829022863e-24, "PV underflowing discount");
    // A long schedule discards the negligible future value instead of failing on its exponent.
    assert_close(number("PV(1, 1e10, 1000, 1)"), -1000.0, "PV long schedule");
    // FV: at a large growth factor the two large products cancel and must keep the constant.
    assert_close(number("FV(1, 60, -1000, 1000)"), -1000.0, "FV constant balance");
    // A payment coefficient that underflows must keep the direct discounted payment term.
    assert_relative_close(number("FV(1e100, 3, 1e-300, 0)"), -1e-100, "FV underflowing coefficient");
    // RATE: the fallback bracket starts at the first representable rate above -1.
    let near_boundary = number("RATE(0.5, 0, 1, -0.00000095367431640625, 0, 0)");
    // The root is -1 + 2^-40; the tolerance rejects the lower endpoint -1 + 2^-53.
    assert!((1.0 + near_boundary - 2f64.powi(-40)).abs() <= 2f64.powi(-52), "RATE expected -1 + 2^-40, got {near_boundary}");
    // RRI and PDURATION: `fv / pv` underflows/overflows, while the log ratio stays finite.
    assert_close(number("RRI(1000, 1e300, 1e-300)"), -0.7488113568, "RRI underflowing ratio");
    assert_close(number("PDURATION(0.1, 1e-300, 1e300)"), 14495.31476, "PDURATION overflowing ratio");
    // XNPV: the discount denominator is subnormal; the direct quotient would round the
    // denominator to the minimum subnormal instead of the scaled exponential factor.
    let subnormal = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -1, 0.0 }, { 1e-320, 392192.0 } }), [Amount], [Date], -0.5)"#;
    assert_relative_close(number(subnormal), 2858.65167375042, "XNPV subnormal denominator");
    // XIRR/XNPV: `2^-1075 + 2^-1130` rounds to `2^-1074`; rounding the sum to 53 bits before
    // the subnormal scaling would round the halfway value to zero.
    let tiny = r#"XNPV(DATATABLE("Amount", DOUBLE, "Date", DATETIME, { { -4.9406564584124654e-324, 0.0 }, { 3, 392375.0 }, { 1, 412450.0 } }), [Amount], [Date], 1)"#;
    assert_eq!(number(tiny), f64::from_bits(1), "a halfway subnormal sum must round to the smallest subnormal");
}
