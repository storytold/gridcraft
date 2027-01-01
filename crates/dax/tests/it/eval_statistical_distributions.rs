//! Evaluation tests for the statistical distributions, their inverses and LINEST/LINESTX.

mod inner {
    use gridcraft_dax::model::{DataModel, ModelColumn, ModelTable};
    use gridcraft_dax::value::{Scalar, TableValue};
    use gridcraft_dax::{Binder, Evaluator, parse_expression};

    #[test]
    fn linest_accepts_a_boolean_variable_as_the_const_argument() {
        // `VAR flag = FALSE()` is the optional const argument, not an extra X predictor: a false
        // flag forces the intercept to zero exactly like the literal `FALSE`.
        let variable = eval("VAR flag = FALSE() RETURN SUMX(LINEST(Sales[Amount], Sales[Quantity], flag), [Intercept])").expect("LINEST");
        let literal = eval("SUMX(LINEST(Sales[Amount], Sales[Quantity], FALSE), [Intercept])").expect("LINEST literal");
        assert_eq!(variable, literal);
        assert_eq!(variable, Scalar::Decimal(0.0));
        let free = eval("SUMX(LINEST(Sales[Amount], Sales[Quantity]), [Intercept])").expect("LINEST free");
        assert_ne!(free, variable);
    }

    #[test]
    fn linestx_accepts_a_negated_boolean_variable_as_the_const_argument() {
        // A variable inside a call is still the const argument: `NOT(flag)` behaves like
        // `NOT(TRUE())` and forces the intercept to zero instead of becoming an extra predictor.
        let variable =
            eval("VAR flag = TRUE() RETURN SUMX(LINESTX(Sales, Sales[Amount], Sales[Quantity], NOT(flag)), [Intercept])").expect("LINESTX");
        let literal = eval("SUMX(LINESTX(Sales, Sales[Amount], Sales[Quantity], NOT(TRUE())), [Intercept])").expect("LINESTX literal");
        assert_eq!(variable, literal);
        assert_eq!(variable, Scalar::Decimal(0.0));
    }

    #[test]
    fn beta_inv_recovers_an_underflowed_reflected_coordinate_in_log_space() {
        // w = 0.625^2048 underflows to zero, but w * (hi - lo) is still representable.
        // The expected value sits far below `close`'s 1e-12 absolute floor, where a 1e-9 relative
        // tolerance would allow any result near zero, so this compares the ratio to 1 instead.
        close_relative(number("BETA.INV(0.375, 1, 0.00048828125, -1e308, 0)"), -9.16801933777e-111);
    }

    fn model() -> DataModel {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Sales".into(),
                    columns: vec![
                        ModelColumn { name: "Quantity".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Price".into(), data_type: Some("Double".into()) },
                    ],
                    // The last row has a BLANK Amount and must be skipped by the regressions.
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Decimal(3.1), Scalar::Decimal(2.0)],
                        vec![Scalar::Integer(2), Scalar::Decimal(4.9), Scalar::Decimal(1.0)],
                        vec![Scalar::Integer(3), Scalar::Decimal(7.1), Scalar::Decimal(4.0)],
                        vec![Scalar::Integer(4), Scalar::Decimal(8.9), Scalar::Decimal(3.0)],
                        vec![Scalar::Integer(5), Scalar::Blank, Scalar::Decimal(6.0)],
                    ],
                },
                ModelTable {
                    name: "Fit".into(),
                    columns: vec![
                        ModelColumn { name: "X1".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "X2".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(2.0), Scalar::Decimal(2.5)],
                        vec![Scalar::Decimal(2.0), Scalar::Decimal(1.0), Scalar::Decimal(5.0)],
                        vec![Scalar::Decimal(3.0), Scalar::Decimal(4.0), Scalar::Decimal(7.4)],
                        vec![Scalar::Decimal(4.0), Scalar::Decimal(3.0), Scalar::Decimal(9.9)],
                        vec![Scalar::Decimal(5.0), Scalar::Decimal(6.0), Scalar::Decimal(12.4)],
                        vec![Scalar::Decimal(6.0), Scalar::Decimal(5.0), Scalar::Decimal(15.2)],
                    ],
                },
                ModelTable {
                    name: "Tiny".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    // Predictor units a hundred orders of magnitude below the response: the centred
                    // cross-product is ~2e-302, which an absolute collinearity cutoff would drop.
                    rows: vec![
                        vec![Scalar::Decimal(0.0), Scalar::Decimal(0.0)],
                        vec![Scalar::Decimal(1e-151), Scalar::Decimal(1.0)],
                        vec![Scalar::Decimal(2e-151), Scalar::Decimal(2.5)],
                    ],
                },
                ModelTable {
                    name: "Mixed".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Decimal(0.0), Scalar::Decimal(1e150)],
                        vec![Scalar::Decimal(0.0), Scalar::Decimal(-1e150)],
                        vec![Scalar::Decimal(1e-100), Scalar::Decimal(1e-180)],
                        vec![Scalar::Decimal(-1e-100), Scalar::Decimal(-1e-180)],
                    ],
                },
                ModelTable {
                    name: "Steep".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Decimal(0.0), Scalar::Decimal(0.0)],
                        vec![Scalar::Decimal(1e-151), Scalar::Decimal(1e6)],
                        vec![Scalar::Decimal(2e-151), Scalar::Decimal(3e6)],
                    ],
                },
                ModelTable {
                    name: "SplitScale".into(),
                    columns: vec![
                        ModelColumn { name: "X1".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "X2".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "X3".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(1.0), Scalar::Decimal(0.0), Scalar::Decimal(3.273390607896142e150)],
                        vec![Scalar::Decimal(-1.0), Scalar::Decimal(-1.0), Scalar::Decimal(0.0), Scalar::Decimal(-3.273390607896142e150)],
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(0.0), Scalar::Decimal(-1.0), Scalar::Decimal(0.0)],
                        vec![Scalar::Decimal(-1.0), Scalar::Decimal(0.0), Scalar::Decimal(1.0), Scalar::Decimal(0.0)],
                        vec![Scalar::Decimal(0.0), Scalar::Decimal(0.0), Scalar::Decimal(1.0), Scalar::Decimal(2.409919865102884e-181)],
                        vec![Scalar::Decimal(0.0), Scalar::Decimal(0.0), Scalar::Decimal(-1.0), Scalar::Decimal(-2.409919865102884e-181)],
                    ],
                },
                ModelTable {
                    name: "SubnormalCancel".into(),
                    columns: vec![
                        ModelColumn { name: "X1".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "X2".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Decimal(-1e4), Scalar::Decimal(-10_000.1), Scalar::Decimal(-1e-315)],
                        vec![Scalar::Decimal(-1e4), Scalar::Decimal(-9_999.9), Scalar::Decimal(1e-315)],
                        vec![Scalar::Decimal(1e4), Scalar::Decimal(9_999.9), Scalar::Decimal(-1e-315)],
                        vec![Scalar::Decimal(1e4), Scalar::Decimal(10_000.1), Scalar::Decimal(1e-315)],
                    ],
                },
                ModelTable {
                    name: "SubnormalYPrecision".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Decimal(0.0), Scalar::Decimal(0.0)],
                        vec![Scalar::Decimal(1e-100), Scalar::Decimal(0.0)],
                        vec![Scalar::Decimal(2e-100), Scalar::Decimal(1.5e-323)],
                    ],
                },
                ModelTable {
                    name: "SubnormalY".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Decimal(0.0), Scalar::Decimal(0.0)],
                        vec![Scalar::Decimal(1e-100), Scalar::Decimal(0.0)],
                        vec![Scalar::Decimal(2e-100), Scalar::Decimal(5e-324)],
                    ],
                },
                ModelTable {
                    name: "SubnormalX".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Decimal(0.0), Scalar::Decimal(0.0)],
                        vec![Scalar::Decimal(1e-170), Scalar::Decimal(1.0)],
                        vec![Scalar::Decimal(2e-170), Scalar::Decimal(3.0)],
                    ],
                },
                ModelTable {
                    name: "MixedExponent".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    // The column magnitude is 1e100 while two observations are 1e-230: normalizing
                    // by the magnitude flushes them to zero, yet their products with the 1e150
                    // responses are still representable.
                    rows: vec![
                        vec![Scalar::Decimal(1e100), Scalar::Decimal(0.0)],
                        vec![Scalar::Decimal(-1e100), Scalar::Decimal(0.0)],
                        vec![Scalar::Decimal(1e-230), Scalar::Decimal(1e150)],
                        vec![Scalar::Decimal(-1e-230), Scalar::Decimal(-1e150)],
                    ],
                },
                ModelTable {
                    name: "Cancellation".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    // Responses telescope to 2^-600: repeated cancellation must not underflow the
                    // residual mantissa while the sum remains representable.
                    rows: (0..23i32)
                        .map(|index| {
                            let y = if index == 0 {
                                2f64.powi(500)
                            } else {
                                let step = index - 1;
                                let high = 2f64.powi(500 - 50 * step);
                                let low = 2f64.powi(450 - 50 * step);
                                low - high
                            };
                            vec![Scalar::Decimal(1.0), Scalar::Decimal(y)]
                        })
                        .collect(),
                },
                ModelTable {
                    name: "OrderResponseA".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(1e150)],
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(1e-180)],
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(-1e150)],
                    ],
                },
                ModelTable {
                    name: "ResidualQuotient".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    rows: [
                        -1.125 * 2f64.powi(277),
                        1.125 * 2f64.powi(224),
                        -1.5 * 2f64.powi(330),
                        -1.125 * 2f64.powi(224),
                        1.0,
                        0.0,
                        -1.5 * 2f64.powi(330),
                        1.75 * 2f64.powi(225),
                        1.5 * 2f64.powi(330),
                        0.0,
                        1.5 * 2f64.powi(330),
                        1.125 * 2f64.powi(277),
                        -1.125 * 2f64.powi(329),
                        1.125 * 2f64.powi(329),
                        -1.75 * 2f64.powi(225),
                        0.0,
                    ]
                    .into_iter()
                    .map(|y| vec![Scalar::Decimal(1.5), Scalar::Decimal(y)])
                    .collect(),
                },
                ModelTable {
                    name: "ResidualCancel".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    rows: [
                        2f64.powi(452),
                        2f64.powi(399),
                        2f64.powi(399),
                        -2f64.powi(452),
                        1.5 * 2f64.powi(453),
                        -2f64.powi(400),
                        -1.5 * 2f64.powi(453),
                        2f64.powi(-700),
                    ]
                    .into_iter()
                    .map(|y| vec![Scalar::Decimal(1.0), Scalar::Decimal(y)])
                    .collect(),
                },
                ModelTable {
                    name: "ResidualBins".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(7.0)],
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(18_014_398_509_481_984.0)],
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(1.0)],
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(-18_014_398_509_481_984.0)],
                    ],
                },
                ModelTable {
                    name: "ShiftedResidual".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    // With the Y origin at 1 the shifted responses lose ±1 to rounding; the exact
                    // fit is slope -1 and intercept 1.
                    rows: vec![
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(1e16)],
                        vec![Scalar::Decimal(0.0), Scalar::Decimal(1.0)],
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(-1e16)],
                    ],
                },
                ModelTable {
                    name: "OrderResponseB".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(1e150)],
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(-1e150)],
                        vec![Scalar::Decimal(1.0), Scalar::Decimal(1e-180)],
                    ],
                },
                ModelTable {
                    name: "SubnormalProduct".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ],
                    // `const=FALSE` normalizes the predictor by 4e-100, leaving 0.25, and
                    // 0.25 * 5e-324 underflows ordinary multiplication.
                    rows: vec![vec![Scalar::Decimal(1e-100), Scalar::Decimal(5e-324)], vec![Scalar::Decimal(4e-100), Scalar::Decimal(0.0)]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        model
    }

    fn eval(src: &str) -> Result<Scalar, String> {
        let model = model();
        let evaluator = Evaluator::new(&model).map_err(|error| error.to_string())?;
        let expr = parse_expression(src).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate(&bound).map_err(|error| error.to_string())
    }

    fn eval_table(src: &str) -> Result<TableValue, String> {
        let model = model();
        let evaluator = Evaluator::new(&model).map_err(|error| error.to_string())?;
        let expr = parse_expression(src).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate_table(&bound).map_err(|error| error.to_string())
    }

    fn number(src: &str) -> f64 {
        match eval(src) {
            Ok(Scalar::Decimal(value)) => value,
            Ok(Scalar::Integer(value)) => value as f64,
            other => panic!("{src} did not evaluate to a number: {other:?}"),
        }
    }

    fn error(src: &str) -> String {
        match eval(src) {
            Err(message) => message,
            Ok(value) => panic!("{src} should have failed, got {value:?}"),
        }
    }

    /// Excel-compatible precision: relative 1e-9, with a tiny absolute floor for values near zero.
    fn close(actual: f64, expected: f64) {
        let tolerance = 1e-9 * expected.abs().max(1e-12);
        assert!((actual - expected).abs() <= tolerance, "expected {expected}, got {actual}");
    }

    /// Relative precision without the absolute floor: for an expected value far below `close`'s
    /// 1e-12 floor, `actual / expected` must stay within 1e-9 of 1, so a collapsed 0.0 fails.
    fn close_relative(actual: f64, expected: f64) {
        let ratio = actual / expected;
        assert!((ratio - 1.0).abs() <= 1e-9, "expected {expected}, got {actual} (ratio {ratio})");
    }

    fn cell(table: &TableValue, name: &str) -> f64 {
        let index = table.column_index(name).unwrap_or_else(|| panic!("missing column {name}"));
        match table.rows.first().and_then(|row| row.get(index)) {
            Some(Scalar::Decimal(value)) => *value,
            Some(Scalar::Integer(value)) => *value as f64,
            other => panic!("column {name} is not numeric: {other:?}"),
        }
    }

    fn column_names(table: &TableValue) -> Vec<&str> {
        table.columns.iter().map(|column| column.name.as_str()).collect()
    }

    #[test]
    fn beta_distribution_and_inverse() {
        close(number("BETA.DIST(0.5, 3.51, 4.02, TRUE)"), 0.577_938_368_273_035_9);
        close(number("BETA.DIST(0.5, 3.51, 4.02, FALSE)"), 2.076_672_782_936_026_5);
        close(number("BETA.DIST(2, 2, 3, TRUE, 0, 4)"), 0.6875);
        close(number("BETA.DIST(2, 2, 3, FALSE, 0, 4)"), 0.375);
        close(number("BETA.DIST(0.2, 0.5, 0.5, TRUE)"), 0.295_167_235_300_866_5);

        close(number("BETA.INV(0.5, 3.51, 4.02)"), 0.462_986_074_283_030_57);
        close(number("BETA.INV(0.75, 3.51, 4.02, 0, 10)"), 5.892_177_968_908_989);
        close(number("BETA.INV(0.975, 2, 5)"), 0.641_234_578_997_674_8);
        // Probability 1 is documented as valid for BETA.INV and returns the upper bound.
        close(number("BETA.INV(1, 2, 5)"), 1.0);
        close(number("BETA.INV(1, 2, 5, 10, 20)"), 20.0);
    }

    #[test]
    fn beta_dist_uses_the_complementary_coordinate_when_normalization_rounds_to_one() {
        // `distance` rounds to `scale` although x is interior; the complementary coordinate
        // `(B - x) / (B - A) = 1e-16` stays representable and carries the tail and density.
        close(number("BETA.DIST(-1, 1e16, 1, TRUE, -1e16, 0)"), 0.367_879_441_171_442_3);
        close(number("BETA.DIST(-1, 1e16, 1, FALSE, -1e16, 0)"), 0.367_879_441_171_442_3);
    }

    #[test]
    fn beta_inv_keeps_a_subnormal_root_with_an_invalid_asymptotic() {
        // The solved normalized root is about 6.93e-309 and `beta * z` is near 0.69, so the small-z
        // leading term would return 0.5 instead of `ln 2` after scaling by the width.
        close(number("BETA.INV(0.5, 1, 1e308, 0, 1e308)"), std::f64::consts::LN_2);
    }

    #[test]
    fn beta_bounds_scale_without_overflow() {
        // Both endpoints are finite and far apart; the width must not overflow to infinity.
        close(number("BETA.DIST(0, 1, 1, TRUE, -1e308, 1e308)"), 0.5);
        close(number("BETA.INV(0.5, 1, 1, -1e308, 1e308)"), 0.0);
        let density = number("BETA.DIST(0, 1, 1, FALSE, -1e308, 1e308)");
        assert!(density.is_finite() && density > 0.0, "density {density}");
    }

    #[test]
    fn beta_inverse_rounds_the_midpoint_of_subnormal_bounds() {
        // The midpoint of two adjacent subnormal bounds rounds to the even upper bound; the convex
        // product rounded the lower one to zero and returned the lower bound instead.
        assert_eq!(number("BETA.INV(0.5, 1, 1, 5e-324, 1e-323)"), number("1e-323"));
        assert_eq!(number("BETA.INV(1, 1, 1, 5e-324, 1e-323)"), number("1e-323"));
        // Wide bounds keep the overflow-safe path, and probability 1 returns the exact upper bound.
        close(number("BETA.INV(0.5, 1, 1, -1e308, 1e308)"), 0.0);
        close(number("BETA.INV(1, 1, 1, -1e308, 1e308)"), 1e308);
    }

    #[test]
    fn beta_inverse_keeps_the_subtraction_residual_when_bounds_are_far_apart() {
        // The bounds are 4*2^53 + 4 apart: `hi - lo` rounds away the low 4 units, so only a
        // compensated interpolation returns the exact 1 at z = 0.25.
        assert_eq!(number("BETA.INV(0.25, 1, 1, -9007199254740992, 27021597764222980)"), 1.0);
        close(number("BETA.INV(0.75, 1, 1, -9007199254740992, 27021597764222980)"), 18014398509481985.0);
        // A subnormal interval width keeps fused rounding: the exact 1.5-ulp midpoint rounds to the
        // even upper bound instead of collapsing to the lower one.
        assert_eq!(number("BETA.INV(0.25, 1, 1, 5e-324, 1.5e-323)"), number("1e-323"));
    }

    #[test]
    fn beta_continued_fraction_scales_large_shapes_before_overflow() {
        // a = 0.5, b = 5e307: (a + step) * (sum + step) overflows before multiplying by x can
        // reduce it, so the series must form dimensionless ratios first.
        close(number("T.DIST(1, 1e308, TRUE)"), 0.841_344_746_068_542_9);
        close(number("T.DIST(1, 1e300, TRUE)"), 0.841_344_746_068_542_9);
    }

    #[test]
    fn beta_density_keeps_extreme_shape_identity() {
        // B(1, b) = 1/b, even when b is so large that 1 + b rounds to b.
        close(number("BETA.DIST(0, 1, 1e16, FALSE)"), 1e16);
        close(number("BETA.DIST(1, 1e16, 1, FALSE)"), 1e16);
        // B(2, b) = 1/(b(b+1)); a + b rounds to b, so the two huge log-gammas must not cancel.
        close(number("BETA.DIST(1e-20, 2, 1e20, FALSE)"), 3.678_794_411_7e19);
        assert_eq!(number("BETA.DIST(0.1, 1e155, 1e155, FALSE)"), 0.0);
        let beta_tiny = number("BETA.DIST(1e-301, 1000, 1000, FALSE, 0, 1e-300)");
        assert!((beta_tiny / 1.988_836_304_44e-142 - 1.0).abs() < 1e-9, "beta tiny = {beta_tiny}");
        let chisq_tiny = number("CHISQ.DIST(5e-324, 1, TRUE)");
        assert!((chisq_tiny / 1.773_504_888_6e-162 - 1.0).abs() < 1e-9, "chisq tiny = {chisq_tiny}");
        close(number("POISSON.DIST(1e16, 1e16, FALSE)"), 3.989_422_804_01e-9);
        close(number("POISSON.DIST(1e16, 10000000000000002, FALSE)"), 3.989_422_804_01e-9);
        close(number("T.DIST(0, 1e308, FALSE)"), 0.398_942_280_401_432_7);
    }

    #[test]
    fn large_shape_beta_density_near_the_mean() {
        // Shapes of 1e4 and above take the series form of ln(1+x)-x near the mean, where a wrong
        // sign in any term is multiplied by the shape. The references come from the exact integer
        // beta function in high-precision arithmetic.
        close(number("BETA.DIST(0.0104, 10000, 1000000, FALSE)"), 0.015_623_820_997_062_492);
        close(number("BETA.DIST(0.0097, 10000, 1000000, FALSE)"), 501.326_141_723_652_65);
        // Equal shapes cancel the cubic terms, so this one rests on the even terms.
        close(number("BETA.DIST(0.52, 10000, 10000, FALSE)"), 1.255_649_539_716_645_6e-5);
    }

    #[test]
    fn beta_above_the_midpoint_keeps_small_cdfs_and_large_shape_densities() {
        // A small lower-tail probability must be read directly, not as `1 - (1 - p)`.
        // I_x(a, b) for an integer b is a binomial upper tail with n = a + b - 1 trials.
        let binomial_tail = |x: f64, a: u32, b: u32| -> f64 {
            let n = a + b - 1;
            (a..=n)
                .map(|successes| {
                    let failures = n - successes;
                    let choose = (1..=failures).fold(1.0_f64, |total, step| total * f64::from(n - failures + step) / f64::from(step));
                    choose * x.powi(successes as i32) * (1.0 - x).powi(failures as i32)
                })
                .sum()
        };
        // `close` has an absolute floor of about 1e-21, which a zero result would satisfy: compare
        // these tiny values by ratio.
        let relative = |actual: f64, expected: f64| {
            assert!(expected > 0.0 && (actual / expected - 1.0).abs() < 1e-9, "expected {expected:e}, got {actual:e}");
        };
        relative(number("BETA.DIST(0.8, 200, 5, TRUE)"), binomial_tail(0.8, 200, 5));
        relative(number("BETA.DIST(0.6, 1000, 1, TRUE)"), 0.6_f64.powi(1000));
        relative(number("BETA.DIST(0.75, 200, 1, TRUE)"), 0.75_f64.powi(200));
        // Shapes above 1e6 keep the lower tail too: for beta = 1 the CDF is x^alpha, evaluated
        // from the complementary coordinate the double x leaves.
        let power = |x: f64, alpha: f64| (alpha * (-(1.0 - x)).ln_1p()).exp();
        relative(number("BETA.DIST(0.99999, 10000000, 1, TRUE)"), power(0.99999, 1.0e7));
        relative(number("BETA.DIST(0.9999954, 10000000, 1, TRUE)"), power(0.9999954, 1.0e7));
        // Upper-half densities with huge shapes are the mirror image of the lower half, which
        // evaluates without cancellation; off-centre points keep a nonzero density.
        relative(number("BETA.DIST(0.75001, 30000000000, 10000000000, FALSE)"), number("BETA.DIST(0.24999, 10000000000, 30000000000, FALSE)"));
        close(number("BETA.DIST(0.75, 30000000000, 10000000000, FALSE)"), number("BETA.DIST(0.25, 10000000000, 30000000000, FALSE)"));
        // A coordinate that rounds to one keeps its density from the complementary coordinate.
        relative(number("BETA.DIST(-15000, 1152921504606846976, 16384, FALSE, -1152921504606846976, 0)"), 4.154_248_469_310_762e-30);
    }

    #[test]
    fn large_shape_beta_cumulative_and_inverse_match_reference() {
        // Medium 138: shapes of 1e4 and up must evaluate rather than fail the cutoff.
        close(number("BETA.DIST(0.49, 10000, 10000, TRUE)"), 0.002_337_059_330_110_092);
        close(number("BETA.DIST(0.51, 10000, 10000, TRUE)"), 0.997_662_940_669_889_9);
        close(number("BETA.DIST(0.28, 20000, 50000, TRUE)"), 0.000_391_056_445_746_715_23);
        close(number("BETA.DIST(0.29, 20000, 50000, TRUE)"), 0.993_855_422_659_203_5);
        close(number("BETA.INV(0.49, 10000, 10000)"), 0.499_911_366_917_656_3);
        close(number("BETA.INV(0.51, 10000, 10000)"), 0.500_088_633_082_343_7);
        close(number("BETA.INV(0.3, 20000, 50000)"), 0.284_817_408_094_894_64);
    }

    #[test]
    fn cumulative_t_calls_accept_more_than_two_million_degrees_of_freedom() {
        // The Student-t tail pairs one large shape with 0.5; only two large shapes are cut off.
        // The normal CDF at 1.5 is 0.933192798731; at this many degrees of freedom the t value
        // differs from it by about 5e-8.
        let cdf = number("T.DIST(1.5, 3000000, TRUE)");
        assert!((cdf - 0.933_192_798_731_141_9).abs() < 1e-6, "cdf {cdf}");
        close(number("T.DIST(1.5, 3000000, TRUE)") + number("T.DIST.RT(1.5, 3000000)"), 1.0);
        close(number("T.DIST.2T(1.5, 3000000)"), 2.0 * number("T.DIST.RT(1.5, 3000000)"));
        let quantile = number("T.INV(0.95, 3000000)");
        assert!((quantile - 1.644_853_626_951_472_7).abs() < 1e-5, "quantile {quantile}");
        assert!(number("BETA.DIST(0.3, 2, 2e6, TRUE)").is_finite());
    }

    #[test]
    fn t_inverse_handles_a_far_tail_with_one_degree_of_freedom() {
        // The Cauchy quantile is tan(pi*(1/2 - p)); bisection capped at 1e60 cannot reach it.
        let value = number("T.INV(1e-80, 1)");
        assert!(value.is_finite(), "{value}");
        close(value / -3.183_098_861_837_907e79, 1.0);
    }

    #[test]
    fn t_inverse_keeps_probabilities_close_to_the_median() {
        // The probability literal is only a few ulps above 0.5, so a relative tolerance is the
        // meaningful check for the near-median quantile.
        let one = number("T.INV(0.500000000001, 1)");
        let two = number("T.INV(0.500000000001, 2)");
        assert!((one / 3.141_592_653_589_793e-12 - 1.0).abs() < 1.0e-4, "{one}");
        assert!((two / 2.828_427_124_746_46e-12 - 1.0).abs() < 1.0e-4, "{two}");
    }

    #[test]
    fn chi_squared_distribution_and_inverse() {
        close(number("CHISQ.DIST(2.5, 10, TRUE)"), 0.009_124_279_218_395_273);
        close(number("CHISQ.DIST(2.5, 10, FALSE)"), 0.014_572_387_535_613_511);
        close(number("CHISQ.DIST(2, 2, TRUE)"), 0.632_120_558_828_557_7);
        close(number("CHISQ.DIST.RT(2.5, 10)"), 0.990_875_720_781_604_7);

        close(number("CHISQ.INV(0.95, 10)"), 18.307_038_053_275_146);
        close(number("CHISQ.INV(0.6, 2)"), 1.832_581_463_748_31);
        close(number("CHISQ.INV(0, 10)"), 0.0);
        close(number("CHISQ.INV.RT(0.05, 10)"), 18.307_038_053_275_15);
        close(number("CHISQ.INV.RT(0.01, 3)"), 11.344_866_730_144_368);
        close(number("CHISQ.INV.RT(1, 10)"), 0.0);

        // DAX rounds a non-integer Deg_freedom for every CHISQ function, so 10.9 is 11 degrees of
        // freedom and the distribution pair stays consistent with the inverse.
        close(number("CHISQ.DIST(2.5, 10.9, TRUE)"), 0.004_175_834_600_147_772);
        close(number("CHISQ.DIST.RT(2.5, 10.9)"), 0.995_824_165_399_852_2);
        close(number("CHISQ.INV(0.95, 10.4)"), 18.307_038_053_275_146);
    }

    #[test]
    fn normal_distribution_and_inverse() {
        close(number("NORM.DIST(42, 40, 1.5, TRUE)"), 0.908_788_780_274_132_1);
        close(number("NORM.DIST(42, 40, 1.5, FALSE)"), 0.109_340_049_783_995_77);
        close(number("NORM.INV(0.95, 40, 1.5)"), 42.467_280_440_427_21);

        close(number("NORM.S.DIST(1.96, TRUE)"), 0.975_002_104_851_779_5);
        close(number("NORM.S.DIST(1.96, FALSE)"), 0.058_440_944_333_451_476);
        close(number("NORM.S.INV(0.975)"), 1.959_963_984_540_054);
        close(number("NORM.S.INV(0.01)"), -2.326_347_874_040_840_8);
    }

    #[test]
    fn student_t_distribution_and_inverse() {
        close(number("T.DIST(2, 10, TRUE)"), 0.963_305_982_614_629_9);
        close(number("T.DIST(2, 10, FALSE)"), 0.061_145_766_321_218_174);
        close(number("T.DIST(-2, 10, TRUE)"), 0.036_694_017_385_370_18);
        close(number("T.DIST.2T(2, 10)"), 0.073_388_034_770_740_37);
        close(number("T.DIST.2T(0, 10)"), 1.0);
        close(number("T.DIST.RT(2, 10)"), 0.036_694_017_385_370_18);
        close(number("T.DIST.RT(-2, 10)"), 0.963_305_982_614_629_9);

        close(number("T.INV(0.75, 2)"), 0.816_496_580_927_726_1);
        close(number("T.INV(0.95, 10)"), 1.812_461_122_811_675_6);
        close(number("T.INV(0.01, 7)"), -2.997_951_566_868_528_6);
        close(number("T.INV.2T(0.05, 10)"), 2.228_138_851_986_275_3);
        close(number("T.INV.2T(1, 10)"), 0.0);
        close(number("T.DIST(2, 10.9, TRUE)"), 0.963_305_982_614_629_9);
    }

    #[test]
    fn confidence_intervals_exponential_and_poisson() {
        close(number("CONFIDENCE.NORM(0.05, 2.5, 50)"), 0.692_951_912_174_838_9);
        close(number("CONFIDENCE.T(0.05, 2.5, 50)"), 0.710_492_138_739_324_6);
        close(number("CONFIDENCE.T(0.05, 1, 50)"), 0.284_196_855_495_729_87);

        // `1 - alpha / 2` rounds to 1 for a tiny alpha, so the width comes from the lower tail; the
        // normal is symmetric, which makes this the exact upper-tail quantile.
        close(number("CONFIDENCE.NORM(1e-20, 1, 1)"), -number("NORM.S.INV(1e-20 / 2)"));
        let tiny = number("CONFIDENCE.NORM(1e-20, 1, 1)");
        assert!(tiny.is_finite() && tiny > 8.0 && tiny < 10.0, "{tiny}");

        close(number("EXPON.DIST(0.2, 10, TRUE)"), 0.864_664_716_763_387_3);
        close(number("EXPON.DIST(0.2, 10, FALSE)"), 1.353_352_832_366_127);
        close(number("EXPON.DIST(0, 10, TRUE)"), 0.0);
        let density = number("EXPON.DIST(7.5e-298, 1e300, FALSE)");
        assert!(density.is_finite() && (density / 1.90168e-26 - 1.0).abs() < 1e-3, "density = {density}");
        close(number("T.DIST(0, 1e16, FALSE)"), 0.398_942_280_401_432_7);

        close(number("POISSON.DIST(2, 5, TRUE)"), 0.124_652_019_483_081_08);
        close(number("POISSON.DIST(2, 5, FALSE)"), 0.084_224_337_488_568_32);
        close(number("POISSON.DIST(0, 0, TRUE)"), 1.0);
        close(number("POISSON.DIST(2.9, 5, TRUE)"), 0.124_652_019_483_081_08);
    }

    #[test]
    fn linest_single_predictor() {
        let table = eval_table("LINEST(Sales[Amount], Sales[Quantity])").expect("LINEST evaluates");
        assert_eq!(table.rows.len(), 1);
        assert_eq!(
            column_names(&table),
            [
                "Slope1",
                "Intercept",
                "StandardErrorSlope1",
                "StandardErrorIntercept",
                "CoefficientOfDetermination",
                "StandardError",
                "FStatistic",
                "DegreesOfFreedom",
                "RegressionSumOfSquares",
                "ResidualSumOfSquares",
            ]
        );
        close(cell(&table, "Slope1"), 1.96);
        close(cell(&table, "Intercept"), 1.100_000_000_000_000_3);
        close(cell(&table, "StandardErrorSlope1"), 0.056_568_542_494_923_57);
        close(cell(&table, "StandardErrorIntercept"), 0.154_919_333_848_296_04);
        close(cell(&table, "CoefficientOfDetermination"), 0.998_336_798_336_798_3);
        close(cell(&table, "StandardError"), 0.126_491_106_406_734_67);
        close(cell(&table, "FStatistic"), 1_200.500_000_000_01);
        close(cell(&table, "DegreesOfFreedom"), 2.0);
        close(cell(&table, "RegressionSumOfSquares"), 19.208_000_000_000_002);
        close(cell(&table, "ResidualSumOfSquares"), 0.031_999_999_999_999_74);
    }

    #[test]
    fn large_shape_gamma_and_tail_inverses_converge() {
        // 1e10 degrees of freedom at x = df evaluate the gamma series at a = x = 5e9, which needs
        // about 5e5 terms: a fixed 10,000-term cap returned ~0.056 instead of the median. Summing
        // that many terms leaves a few parts per million, so the tolerance is 1e-3, not 1e-9.
        let median = number("CHISQ.DIST(1e10, 1e10, TRUE)");
        assert!((median - 0.5).abs() < 1e-3, "large-shape median, got {median}");

        // The uniform beta's quantile equals the probability, including a probability 1e-100 away
        // from the bracket start that 300 halvings of [0, 1] could not reach. Normalising by 1e-100
        // keeps the check relative: an absolute 1e-21 tolerance would accept a result of zero.
        close(number("BETA.INV(1e-100, 1, 1)") / 1e-100, 1.0);
        close(number("BETA.INV(1e-100, 1, 1, 0, 1e100)"), 1.0);
    }

    #[test]
    fn linest_keeps_a_predictor_with_tiny_units() {
        let table = eval_table("LINEST(Tiny[Y], Tiny[X])").expect("LINEST evaluates");
        let slope = cell(&table, "Slope1");
        assert!(slope.is_finite() && slope > 1.0e150, "a small-unit predictor must not be dropped, got {slope}");
    }

    #[test]
    fn linest_preserves_subnormal_response_slope() {
        let table = eval_table("LINEST(SubnormalY[Y], SubnormalY[X])").expect("LINEST evaluates");
        let slope = cell(&table, "Slope1");
        assert!(slope.is_finite() && (slope / 2.470_328_229_206_233e-224 - 1.0).abs() < 1e-9, "subnormal-response slope = {slope}");
    }

    #[test]
    fn linest_keeps_small_terms_when_large_terms_cancel() {
        let table = eval_table("LINEST(SplitScale[Y], SplitScale[X1], SplitScale[X2], SplitScale[X3])").expect("LINEST evaluates");
        let slopes: Vec<f64> = (1..=3).map(|index| cell(&table, &format!("Slope{index}"))).collect();
        let expected = [2.409_919_865_102_884e-181, 3.273_390_607_896_142e150, 2.409_919_865_102_884e-181];
        for (slope, want) in slopes.iter().zip(expected) {
            assert!(slope.is_finite() && slope > &0.0 && (slope / want - 1.0).abs() < 1e-9, "slope {slope} expected {want}; slopes = {slopes:?}");
        }
    }

    #[test]
    fn linest_preserves_subnormal_slopes_through_cancellation() {
        let table = eval_table("LINEST(SubnormalCancel[Y], SubnormalCancel[X1], SubnormalCancel[X2])").expect("LINEST evaluates");
        let first = cell(&table, "Slope1");
        let second = cell(&table, "Slope2");
        assert!(
            first.is_finite()
                && second.is_finite()
                && first < 0.0
                && second > 0.0
                && (first.abs() / 1e-314 - 1.0).abs() < 1e-5
                && (second.abs() / 1e-314 - 1.0).abs() < 1e-5,
            "subnormal cancellation slopes = {first}, {second}"
        );
    }

    #[test]
    fn linest_preserves_nonzero_subnormal_product_precision() {
        let table = eval_table("LINEST(SubnormalYPrecision[Y], SubnormalYPrecision[X])").expect("LINEST evaluates");
        let slope = cell(&table, "Slope1");
        assert!(slope.is_finite() && (slope / 7.410_984_687_62e-224 - 1.0).abs() < 1e-9, "subnormal-product slope = {slope}");
    }

    #[test]
    fn linest_preserves_mixed_magnitude_responses() {
        let table = eval_table("LINEST(Mixed[Y], Mixed[X])").expect("LINEST evaluates");
        let slope = cell(&table, "Slope1");
        assert!(slope.is_finite() && (slope / 1e-80 - 1.0).abs() < 1e-9, "mixed-magnitude slope = {slope}");
    }

    #[test]
    fn linest_preserves_small_predictor_contributions_through_normalization() {
        // The ±1e-230 predictors normalize to zero beside the 1e100 column magnitude; their
        // products with the ±1e150 responses (1e-180 each) still carry the whole slope.
        let table = eval_table("LINEST(MixedExponent[Y], MixedExponent[X])").expect("LINEST evaluates");
        let slope = cell(&table, "Slope1");
        assert!(slope.is_finite() && (slope / 1e-280 - 1.0).abs() < 1e-9, "tiny-predictor slope = {slope}");
        let linestx = eval_table("LINESTX(MixedExponent, MixedExponent[Y], MixedExponent[X])").expect("LINESTX evaluates");
        let linestx_slope = cell(&linestx, "Slope1");
        assert!(linestx_slope.is_finite() && (linestx_slope / slope - 1.0).abs() < 1e-9, "LINESTX tiny-predictor slope = {linestx_slope:e}");
    }

    #[test]
    fn linest_keeps_a_subnormal_response_product_through_unscaling() {
        // `0.25 * 5e-324` underflows ordinary multiplication; the exponent-aware sum still yields
        // the least-squares slope `sum(x * y) / sum(x^2)`.
        let table = eval_table("LINEST(SubnormalProduct[Y], SubnormalProduct[X], FALSE)").expect("LINEST evaluates");
        let slope = cell(&table, "Slope1");
        assert!(slope > 0.0 && (slope / 2.906_268_504_948_509e-225 - 1.0).abs() < 1e-9, "slope = {slope:e}");
        let linestx = eval_table("LINESTX(SubnormalProduct, SubnormalProduct[Y], SubnormalProduct[X], FALSE)").expect("LINESTX evaluates");
        let linestx_slope = cell(&linestx, "Slope1");
        assert!(linestx_slope.is_finite() && (linestx_slope / slope - 1.0).abs() < 1e-9, "LINESTX slope = {linestx_slope:e}");
    }

    #[test]
    fn linest_keeps_small_response_between_cancelling_large_responses() {
        let expected = 1e-180 / 3.0;
        for source in [
            "LINEST(OrderResponseA[Y], OrderResponseA[X], FALSE)",
            "LINEST(OrderResponseB[Y], OrderResponseB[X], FALSE)",
            "LINESTX(OrderResponseA, OrderResponseA[Y], OrderResponseA[X], FALSE)",
            "LINESTX(OrderResponseB, OrderResponseB[Y], OrderResponseB[X], FALSE)",
        ] {
            let table = eval_table(source).unwrap_or_else(|error| panic!("{source}: {error}"));
            let slope = cell(&table, "Slope1");
            assert!(slope.is_finite() && (slope / expected - 1.0).abs() < 1e-9, "{source}: slope {slope:e}");
        }
    }

    #[test]
    fn beta_and_t_keep_accurate_complementary_coordinates() {
        close(number("BETA.DIST(-2, 1e16, 1, TRUE, -1e16, 0)"), 0.135_335_283_236_613);
        close(number("BETA.DIST(-2, 1e16, 1, FALSE, -1e16, 0)"), 0.135_335_283_236_613);
        close(number("BETA.DIST(3e-20, 1, 1e20, TRUE)"), 0.950_212_931_632_136);
        close(number("T.DIST(2, 1e20, TRUE)"), 0.977_249_868_051_820_8);
        let relative = |actual: f64, expected: f64| {
            assert!(expected > 0.0 && (actual / expected - 1.0).abs() < 1e-9, "expected {expected:e}, got {actual:e}");
        };
        relative(number("BETA.DIST(0.8, 200, 5, TRUE)"), 5.044_494_705_420_838e-15);
        relative(number("BETA.DIST(0.6, 1000, 1, TRUE)"), 0.6_f64.powi(1000));
        relative(number("BETA.DIST(0.75, 200, 1, TRUE)"), 0.75_f64.powi(200));
        close(number("BETA.DIST(0.75, 3e20, 1e20, FALSE)"), 1.842_635_463_85e10);
        relative(number("BETA.DIST(-2, 1e15, 2, TRUE, -1e15, 0)"), 3.0 * (-2.0_f64).exp());
        relative(number("BETA.DIST(-4, 1e15, 2, TRUE, -1e15, 0)"), 5.0 * (-4.0_f64).exp());
        close(number("BETA.DIST(0.9, 1, 1e308, TRUE)"), 1.0);
        relative(number("BETA.DIST(5e-324, 1, 1e308, TRUE, 0, 2)"), 2.470_328_229_206_233e-16);
        let near = |actual: f64, expected: f64| {
            assert!(expected > 0.0 && (actual / expected - 1.0).abs() < 1e-7, "expected {expected:e}, got {actual:e}");
        };
        near(number("BETA.DIST(3e-10, 0.3, 1e10, TRUE)"), 0.993_509_627_303_562_6);
        near(number("BETA.DIST(3e-10, 0.3, 1e10, FALSE)"), 77_131_655.611_986_44);
        near(number("BETA.DIST(1e-13, 0.7, 1e12, TRUE)"), 0.210_824_075_753_292_15);
        near(number("BETA.DIST(1e-13, 0.7, 1e12, FALSE)"), 1_390_840_556_618.294_3);
        near(number("BETA.INV(1e-20, 100, 1)"), 0.630_957_344_480_193_2);
        near(number("BETA.INV(1e-16, 100, 1)"), 0.691_830_970_918_936_5);
        near(number("BETA.INV(1e-20, 100, 1, 10, 20)"), 16.309_573_444_801_93);
        close(number("BETA.INV(0.5625, 1, 0.5, -3641582511194111, 862017116176385)"), 1.0);
        let reflected = number("BETA.INV(0.49, 1, 0.02, -1e16, 0)");
        assert!((reflected + 23.906_103_202_819_824).abs() < 1e-4, "expected ~-23.9061, got {reflected}");
        close(number("BETA.DIST(1e-100, 1e306, 1e308, TRUE, 0, 1e300)"), 0.0);
        close(number("BETA.DIST(1e-100, 1e306, 1.79e308, TRUE, 0, 1e300)"), 0.0);
        close(number("BETA.DIST(0.5, 1e308, 1e308, FALSE)"), 2.0 * (1e308_f64 / std::f64::consts::PI).sqrt());
        close(number("BETA.DIST(0.5, 1.5e308, 1.5e308, FALSE)"), 2.0 * (1.5e308_f64 / std::f64::consts::PI).sqrt());
        close(number("BETA.DIST(1e-300, 1.5e308, 1.5e308, TRUE, 0, 1e300)"), 0.0);
        // At the mode of a huge asymmetric shape the density is sensitive to the rounding of
        // `1 - z`, so the complement residual has to be kept.
        close(number("BETA.DIST(0.1, 1e32, 9e32, FALSE)"), 3.114_264_862_333_021_8e16);
        close(number("BETA.INV(0.5, 1, 0.01, -1e16, 0)"), -7.888_609_052_210_118e-15);
    }

    #[test]
    fn linest_cancels_quotient_terms_before_converting_to_f64() {
        for source in
            ["LINEST(ResidualQuotient[Y], ResidualQuotient[X], FALSE)", "LINESTX(ResidualQuotient, ResidualQuotient[Y], ResidualQuotient[X], FALSE)"]
        {
            let table = eval_table(source).unwrap_or_else(|error| panic!("{source}: {error}"));
            let slope = cell(&table, "Slope1");
            let expected = 1.0 / 24.0;
            assert!(slope.is_finite() && (slope / expected - 1.0).abs() < 1e-9, "{source}: expected {expected:e}, got {slope:e}");
        }
    }

    #[test]
    fn linest_combines_cancelling_residual_bins_before_scaling() {
        for source in ["LINEST(ResidualCancel[Y], ResidualCancel[X], FALSE)", "LINESTX(ResidualCancel, ResidualCancel[Y], ResidualCancel[X], FALSE)"]
        {
            let table = eval_table(source).unwrap_or_else(|error| panic!("{source}: {error}"));
            let slope = cell(&table, "Slope1");
            let expected = 2f64.powi(-703);
            assert!(slope.is_finite() && (slope / expected - 1.0).abs() < 1e-9, "{source}: expected {expected:e}, got {slope:e}");
        }
    }

    #[test]
    fn linest_keeps_rounding_residual_when_merging_response_bins() {
        for source in ["LINEST(ResidualBins[Y], ResidualBins[X], FALSE)", "LINESTX(ResidualBins, ResidualBins[Y], ResidualBins[X], FALSE)"] {
            let table = eval_table(source).unwrap_or_else(|error| panic!("{source}: {error}"));
            close(cell(&table, "Slope1"), 2.0);
        }
    }

    #[test]
    fn linest_renormalizes_after_nonzero_cancellation() {
        // Twenty-three predictors equal to 1 with responses telescoping to 2^-600. Keeping the
        // historical exponent without renormalizing flushes the residual mantissa to zero.
        let expected = 2f64.powi(-600) / 23.0;
        let table = eval_table("LINEST(Cancellation[Y], Cancellation[X], FALSE)").expect("LINEST evaluates");
        let slope = cell(&table, "Slope1");
        assert!(slope.is_finite() && (slope / expected - 1.0).abs() < 1e-9, "cancellation slope = {slope:e}, expected {expected:e}");
        let linestx = eval_table("LINESTX(Cancellation, Cancellation[Y], Cancellation[X], FALSE)").expect("LINESTX evaluates");
        let linestx_slope = cell(&linestx, "Slope1");
        assert!(linestx_slope.is_finite() && (linestx_slope / expected - 1.0).abs() < 1e-9, "LINESTX cancellation slope = {linestx_slope:e}");
    }

    #[test]
    fn beta_cumulative_handles_subnormal_shapes() {
        // Equal subnormal shapes concentrate the beta distribution on the endpoints, so every
        // interior probability is 1/2: the shape normalization underflowed to zero before the
        // continued fraction and the shape division could bring the exponent back.
        close(number("BETA.DIST(0.25, 5e-324, 5e-324, TRUE)"), 0.5);
        close(number("BETA.DIST(0.75, 5e-324, 5e-324, TRUE)"), 0.5);
        close(number("BETA.DIST(0.25, 1e-310, 1e-310, TRUE)"), 0.5);
        close(number("BETA.DIST(0.75, 1e-310, 1e-310, TRUE)"), 0.5);
    }

    #[test]
    fn linest_collinear_predictor_keeps_the_f_degrees_of_freedom() {
        // The second X1 is a copy of the first, so it is dropped as collinear and the fit is the
        // single-predictor one. The F statistic must then divide by the retained column count, not
        // by `k`: the table would otherwise report a smaller F next to the single-predictor degrees
        // of freedom and standard errors.
        let single = eval_table("LINEST(Fit[Y], Fit[X1])").expect("LINEST single");
        let duplicate = eval_table("LINEST(Fit[Y], Fit[X1], Fit[X1])").expect("LINEST collinear");
        close(cell(&duplicate, "Slope1"), cell(&single, "Slope1"));
        close(cell(&duplicate, "Slope2"), 0.0);
        close(cell(&duplicate, "DegreesOfFreedom"), cell(&single, "DegreesOfFreedom"));
        close(cell(&duplicate, "StandardError"), cell(&single, "StandardError"));
        close(cell(&duplicate, "FStatistic"), cell(&single, "FStatistic"));
    }

    #[test]
    fn linest_skips_dropped_predictors_in_the_intercept_error() {
        let mut model = model();
        model.tables.push(ModelTable {
            name: "Huge".into(),
            columns: vec![
                ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![
                vec![Scalar::Decimal(1e155), Scalar::Integer(0)],
                vec![Scalar::Decimal(1e155), Scalar::Integer(1)],
                vec![Scalar::Decimal(1e155), Scalar::Integer(2)],
            ],
        });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("LINEST(Huge[Y], Huge[X])").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("LINEST evaluates");
        close(cell(&table, "StandardErrorIntercept"), (1.0f64 / 3.0).sqrt());
    }

    #[test]
    fn linest_without_intercept() {
        let table = eval_table("LINEST(Sales[Amount], Sales[Quantity], FALSE)").expect("LINEST evaluates");
        close(cell(&table, "Slope1"), 2.326_666_666_666_666_7);
        close(cell(&table, "Intercept"), 0.0);
        assert_eq!(table.rows[0][table.column_index("StandardErrorIntercept").expect("column")], Scalar::Blank);
        close(cell(&table, "CoefficientOfDetermination"), 0.994_862_370_334_068_5);
        close(cell(&table, "StandardError"), 0.528_730_134_903_956);
        close(cell(&table, "FStatistic"), 580.926_868_044_515_3);
        close(cell(&table, "DegreesOfFreedom"), 3.0);
        close(cell(&table, "RegressionSumOfSquares"), 162.401_333_333_333_35);
        close(cell(&table, "ResidualSumOfSquares"), 0.838_666_666_666_666_4);
    }

    #[test]
    fn linest_multiple_predictors() {
        let table = eval_table("LINEST(Fit[Y], Fit[X1], Fit[X2])").expect("LINEST evaluates");
        assert_eq!(column_names(&table).len(), 12);
        assert_eq!(column_names(&table)[..3], ["Slope1", "Slope2", "Intercept"]);
        close(cell(&table, "Slope1"), 2.556_249_999_999_997_7);
        close(cell(&table, "Slope2"), -0.043_749_999_999_999_956);
        close(cell(&table, "Intercept"), -0.060_416_666_666_664_83);
        close(cell(&table, "StandardErrorSlope1"), 0.055_577_252_707_546_654);
        close(cell(&table, "StandardErrorSlope2"), 0.055_577_252_707_546_67);
        close(cell(&table, "StandardErrorIntercept"), 0.125_686_770_790_929_94);
        close(cell(&table, "CoefficientOfDetermination"), 0.999_542_838_299_658_3);
        close(cell(&table, "StandardError"), 0.130_170_827_931_777_2);
        close(cell(&table, "FStatistic"), 3_279.614_754_098_379_8);
        close(cell(&table, "DegreesOfFreedom"), 3.0);
        close(cell(&table, "RegressionSumOfSquares"), 111.1425);
        close(cell(&table, "ResidualSumOfSquares"), 0.050_833_333_333_333_036);
    }

    #[test]
    fn linestx_matches_linest() {
        let from_columns = eval_table("LINEST(Sales[Amount], Sales[Quantity])").expect("LINEST");
        let from_expressions = eval_table("LINESTX(Sales, Sales[Amount], Sales[Quantity])").expect("LINESTX");
        assert_eq!(column_names(&from_columns), column_names(&from_expressions));
        for name in column_names(&from_columns) {
            let index = from_columns.column_index(name).expect("column");
            assert_eq!(from_columns.rows[0][index], from_expressions.rows[0][index], "{name}");
        }

        // A scaled X expression halves the slope but leaves the fit statistics unchanged.
        let scaled = eval_table("LINESTX(Sales, Sales[Amount], Sales[Quantity] * 2)").expect("LINESTX");
        close(cell(&scaled, "Slope1"), 0.98);
        close(cell(&scaled, "Intercept"), 1.100_000_000_000_001_2);
        close(cell(&scaled, "StandardErrorSlope1"), 0.028_284_271_247_461_815);
        close(cell(&scaled, "StandardErrorIntercept"), 0.154_919_333_848_296_2);
        close(cell(&scaled, "CoefficientOfDetermination"), 0.998_336_798_336_798_3);
        close(cell(&scaled, "FStatistic"), 1_200.500_000_000_007_3);

        let no_intercept = eval_table("LINESTX(Sales, Sales[Amount], Sales[Quantity], FALSE)").expect("LINESTX");
        close(cell(&no_intercept, "Slope1"), 2.326_666_666_666_666_7);
        close(cell(&no_intercept, "Intercept"), 0.0);
        assert_eq!(no_intercept.rows[0][no_intercept.column_index("StandardErrorIntercept").expect("column")], Scalar::Blank);
    }

    #[test]
    fn domain_errors() {
        for (src, expected) in [
            ("BETA.DIST(0.5, 0, 2, TRUE)", "Alpha and Beta must be positive"),
            ("BETA.DIST(0.5, 2, -1, TRUE)", "Alpha and Beta must be positive"),
            ("BETA.DIST(1.5, 2, 3, TRUE)", "X must lie between A and B"),
            ("BETA.DIST(0.5, 2, 3, TRUE, 1, 1)", "A must be less than B"),
            ("BETA.DIST(1e-13, 10000, 1e17, TRUE)", "non-finite"),
            ("BETA.INV(0.3, 10000, 1e17)", "large-shape beta inverse"),
            ("BETA.INV(0, 2, 3)", "Probability"),
            ("BETA.INV(1.5, 2, 3)", "Probability"),
            ("CHISQ.DIST(-1, 5, TRUE)", "X must be non-negative"),
            ("CHISQ.DIST(1, 0, TRUE)", "Deg_freedom"),
            ("CHISQ.DIST.RT(-1, 5)", "X must be non-negative"),
            ("CHISQ.INV(-0.1, 5)", "Probability"),
            ("CHISQ.INV(1, 5)", "Probability"),
            ("CHISQ.INV.RT(0, 5)", "Probability"),
            ("CONFIDENCE.NORM(0, 1, 10)", "Alpha"),
            ("CONFIDENCE.NORM(1, 1, 10)", "Alpha"),
            ("CONFIDENCE.NORM(0.05, 0, 10)", "Standard_dev"),
            ("CONFIDENCE.NORM(0.05, 1, 0)", "Size"),
            ("CONFIDENCE.T(0.05, 1, 1)", "greater than 1"),
            ("EXPON.DIST(-1, 2, TRUE)", "X must be non-negative"),
            ("EXPON.DIST(1, 0, TRUE)", "Lambda"),
            ("NORM.DIST(0, 0, 0, TRUE)", "Standard_dev"),
            ("NORM.DIST(0, 0, -1, FALSE)", "Standard_dev"),
            ("NORM.INV(0, 0, 1)", "Probability"),
            ("NORM.INV(1, 0, 1)", "Probability"),
            ("NORM.S.INV(0)", "Probability"),
            ("POISSON.DIST(-1, 5, TRUE)", "X must be non-negative"),
            ("POISSON.DIST(1, -5, TRUE)", "Mean"),
            ("T.DIST(1, 0, TRUE)", "Deg_freedom"),
            ("T.DIST.2T(-1, 5)", "X must be non-negative"),
            ("T.DIST.2T(1, 0)", "Deg_freedom"),
            ("T.INV(0, 5)", "Probability"),
            ("T.INV(1, 5)", "Probability"),
            ("T.INV.2T(0, 5)", "Probability"),
        ] {
            let message = error(src);
            assert!(message.contains(expected), "{src}: expected {expected:?} in {message:?}");
        }

        // A BLANK bound is an error, not an omitted argument.
        let message = error("BETA.DIST(0.5, 2, 3, TRUE, BLANK())");
        assert!(message.contains("BLANK"), "{message}");

        // Column references from different tables cannot be combined.
        let message = eval_table("LINEST(Sales[Amount], Fit[X1])").expect_err("mismatched tables");
        assert!(message.contains("same table"), "{message}");
    }

    #[test]
    fn linest_intercept_error_handles_large_centred_predictors() {
        let mut model = model();
        model.tables.push(ModelTable {
            name: "WideX".into(),
            columns: vec![
                ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![
                vec![Scalar::Decimal(1e155 - 1e150), Scalar::Integer(0)],
                vec![Scalar::Decimal(1e155), Scalar::Integer(1)],
                vec![Scalar::Decimal(1e155 + 1e150), Scalar::Integer(3)],
            ],
        });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("LINEST(WideX[Y], WideX[X])").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("LINEST evaluates");
        let se = cell(&table, "StandardErrorIntercept");
        close(se, 28_867.513_46);
    }

    #[test]
    fn t_inv_does_not_answer_an_unbracketed_tail_with_a_wrong_quantile() {
        // The bracket test compares signs directly: multiplying two tiny residuals underflowed to
        // zero, stopped the expansion early, and answered every extreme tail with the same wrong
        // quantile. A tail that cannot be bracketed is an error instead, and a bracketable tail
        // below 1e-100 still returns a numeric quantile with the expected sign and magnitude.
        let mut answers = Vec::new();
        for probability in ["1e-150", "1e-200", "1e-250", "1e-300"] {
            match eval(&format!("T.INV({probability}, 3)")) {
                Ok(value) => answers.push(value),
                Err(error) => assert!(error.contains("converge"), "{error}"),
            }
        }
        for pair in answers.windows(2) {
            assert_ne!(pair[0], pair[1], "distinct tail probabilities must not answer the same quantile");
        }
        let bracketable = eval("T.INV(1e-120, 3)").expect("a bracketable tail returns a quantile");
        let Scalar::Decimal(quantile) = bracketable else { panic!("expected a numeric quantile, got {bracketable:?}") };
        assert!(quantile < 0.0 && quantile.abs() > 1e30 && quantile.abs() < 1e50, "T.INV(1e-120, 3) = {quantile}");
        // The search expands past 1e60 to bracket the far tail whose quantile is still finite.
        let far = eval("T.INV(1e-300, 3)").expect("a representable far tail returns a quantile");
        let Scalar::Decimal(far_quantile) = far else { panic!("expected a numeric quantile, got {far:?}") };
        assert!(far_quantile < 0.0 && far_quantile.abs() > 1e99 && far_quantile.abs() < 1e101, "T.INV(1e-300, 3) = {far_quantile}");
        let tail = number(&format!("T.DIST.RT({:e}, 3)", -far_quantile));
        let relative = ((tail - 1e-300) / 1e-300).abs();
        assert!(relative < 1e-6, "T.INV(1e-300, 3) = {far_quantile} reproduces tail {tail:e}");
    }

    #[test]
    fn linest_scales_tiny_predictors_and_keeps_the_slope_error_finite() {
        let steep = eval_table("LINEST(Steep[Y], Steep[X])").expect("LINEST evaluates");
        let error = cell(&steep, "StandardErrorSlope1");
        let expected = 2.886_751_345_948_129e156;
        assert!(error.is_finite() && (error - expected).abs() <= expected * 1e-6, "slope error = {error}");
        let subnormal = eval_table("LINEST(SubnormalX[Y], SubnormalX[X])").expect("LINEST evaluates");
        let slope = cell(&subnormal, "Slope1");
        assert!(slope.is_finite() && (slope - 1.5e170).abs() <= 1.5e170 * 1e-6, "slope = {slope}");
        close(cell(&subnormal, "DegreesOfFreedom"), 1.0);
    }

    #[test]
    fn confidence_widths_survive_subnormal_alpha_and_two_observations() {
        let normal = number("CONFIDENCE.NORM(5e-324, 1, 1)");
        assert!(normal.is_finite() && normal > 35.0 && normal < 42.0, "CONFIDENCE.NORM subnormal alpha = {normal}");
        let cauchy = number("CONFIDENCE.T(1e-310, 1e-100, 2)");
        assert!(cauchy.is_finite() && (cauchy / 4.501_581_6e209 - 1.0).abs() < 1e-3, "CONFIDENCE.T Cauchy width = {cauchy}");
    }

    #[test]
    fn confidence_t_cauchy_tails_keep_small_angle_and_subnormal_precision() {
        close(number("CONFIDENCE.T(6.4e-9, 1, 2)"), 70_337_212.199_773_9);
        for (alpha, expected) in [("5e-324", 9.111_302_553_98e222), ("1.5e-323", 3.037_100_851_33e222)] {
            let actual = number(&format!("CONFIDENCE.T({alpha}, 1e-100, 2)"));
            let tolerance = 1e-9 * expected;
            assert!((actual - expected).abs() <= tolerance, "CONFIDENCE.T({alpha}) = {actual}, expected {expected}");
        }
        // Subnormal deviations keep their magnitude because the ratio is formed before scaling.
        close(number("CONFIDENCE.T(5e-324, 5e-324, 2)"), 0.450_158_158_078_553_1);
        close(number("CONFIDENCE.T(5e-324, 1e-323, 2)"), 0.900_316_316_157_106_2);
    }

    #[test]
    fn beta_inv_keeps_relative_accuracy_for_subnormal_roots() {
        // An absolute tolerance floor accepted a bracket ~1e-315 wide for a root of 1e-320.
        let root = number("BETA.INV(1e-320, 1, 1)");
        assert!(root.is_finite() && (root / 1e-320 - 1.0).abs() < 1e-3, "BETA.INV(1e-320) = {root:e}");
    }

    #[test]
    fn t_inv_2t_solves_subnormal_probabilities_in_log_tail_space() {
        // Halving 5e-324 underflowed to zero and returned the underflow boundary instead of the
        // quantile (about 7.64e107 for three degrees of freedom).
        let quantile = number("T.INV.2T(5e-324, 3)");
        let expected = 7.642_381_199_66e107;
        assert!(quantile.is_finite() && ((quantile / expected) - 1.0).abs() < 5e-3, "T.INV.2T(5e-324, 3) = {quantile:e}");
        let width = number("CONFIDENCE.T(5e-324, 1, 4)");
        assert!(width.is_finite() && ((width / (expected / 2.0)) - 1.0).abs() < 5e-3, "CONFIDENCE.T(5e-324, 1, 4) = {width:e}");
        // The Cauchy closed form keeps a finite subnormal quantile above the log search cap.
        let cauchy = number("T.INV.2T(1e-308, 1)");
        assert!((cauchy / 6.366_197_7e307 - 1.0).abs() < 1e-3, "T.INV.2T(1e-308, 1) = {cauchy:e}");
        // Near p = 1 the Cauchy quantile is tiny; the complementary angle keeps its precision.
        // `1 - 1e-10` is not exact in binary: the probability the function receives is the nearest
        // double, whose distance to 1 is 1.000000082740371e-10, so the quantile is
        // tan(pi * 1.000000082740371e-10 / 2), not tan(pi * 1e-10 / 2).
        close(number("T.INV.2T(1 - 1e-10, 1)"), 1.570_796_456_763_167_3e-10);
    }

    #[test]
    fn linest_preserves_the_standard_error_of_tiny_residuals() {
        // Squaring residuals around 1e-200 underflowed to zero, reporting StandardError = 0.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "TinyResidual".into(),
                columns: vec![
                    ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![
                    vec![Scalar::Decimal(0.0), Scalar::Decimal(0.0)],
                    vec![Scalar::Decimal(1.0), Scalar::Decimal(1e-200)],
                    vec![Scalar::Decimal(2.0), Scalar::Decimal(3e-200)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("LINEST(TinyResidual[Y], TinyResidual[X])").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("LINEST evaluates");
        let standard_error = cell(&table, "StandardError");
        let expected = 4.082_482_904_64e-201;
        assert!(
            standard_error.is_finite() && (standard_error / expected - 1.0).abs() < 0.05,
            "StandardError = {standard_error:e}, expected {expected:e}"
        );
        let r2 = cell(&table, "CoefficientOfDetermination");
        assert!(r2.is_finite() && (r2 - 27.0 / 28.0).abs() < 1e-6, "r2 = {r2}");
        let f = cell(&table, "FStatistic");
        assert!(f.is_finite() && (f - 27.0).abs() < 1e-6, "F = {f}");
    }

    #[test]
    fn linest_reports_zero_f_when_the_regression_explains_nothing() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Flat".into(),
                columns: vec![
                    ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![
                    vec![Scalar::Decimal(1.0), Scalar::Decimal(1.0)],
                    vec![Scalar::Decimal(2.0), Scalar::Decimal(0.0)],
                    vec![Scalar::Decimal(3.0), Scalar::Decimal(1.0)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("LINEST(Flat[Y], Flat[X])").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("LINEST evaluates");
        assert_eq!(cell(&table, "FStatistic"), 0.0);
    }

    #[test]
    fn t_inv_one_degree_subnormal_probability_keeps_the_cauchy_closed_form() {
        let left = number("T.INV(1e-308, 1)");
        let right = -number("T.INV.2T(2e-308, 1)");
        assert!(left.is_finite() && left < -1e307, "T.INV = {left}");
        assert!((left - right).abs() <= right.abs() * 1e-9, "T.INV = {left}, -T.INV.2T = {right}");
    }

    #[test]
    fn t_inv_subnormal_probability_uses_the_log_tail_inverse() {
        let left = number("T.INV(1e-323, 3)");
        let right = -number("T.INV.2T(2e-323, 3)");
        assert!(left.is_finite() && left < 0.0, "T.INV = {left}");
        assert!((left - right).abs() <= right.abs() * 1e-9, "T.INV = {left}, -T.INV.2T = {right}");
    }

    #[test]
    fn beta_distribution_reflection_takes_the_logarithms_separately() {
        // A tiny first parameter sends the reflection formula to `PI / sin(PI * x)`, whose quotient
        // overflows even though its logarithm is finite. The CDF stays at one and the density keeps
        // its subnormal value.
        let cdf = number("BETA.DIST(0.25, 1e-310, 0.5, TRUE())");
        assert!((cdf - 1.0).abs() <= 1e-9, "BETA.DIST CDF = {cdf}");
        let density = number("BETA.DIST(0.25, 1e-310, 0.5, FALSE())");
        assert!((density - 4.61880215352e-310).abs() <= 1e-320, "BETA.DIST density = {density}");
    }
    #[test]
    fn beta_keeps_interior_values_when_normalization_underflows() {
        let density = number("BETA.DIST(1e-300, 0.5, 1, FALSE, 0, 1e308)");
        assert!((density / 5e-5 - 1.0).abs() < 1e-3, "density = {density}");
        let cdf = number("BETA.DIST(1e-300, 0.5, 1, TRUE, 0, 1e308)");
        assert!((cdf / 1e-304 - 1.0).abs() < 1e-3, "cdf = {cdf}");
        let quantile = number("BETA.INV(1e-200, 0.5, 1, 0, 1e308)");
        assert!((quantile / 1e-92 - 1.0).abs() < 1e-6, "quantile = {quantile}");
    }

    #[test]
    fn linest_centers_the_values_with_their_rounding_residuals() {
        // The exact fit is slope -1 and intercept 1: the centered response is `1e16 - 1/3`, which
        // a single f64 rounds to `1e16`.
        for source in ["LINEST(ShiftedResidual[Y], ShiftedResidual[X])", "LINESTX(ShiftedResidual, ShiftedResidual[Y], ShiftedResidual[X])"] {
            let table = eval_table(source).unwrap_or_else(|error| panic!("{source}: {error}"));
            let slope = cell(&table, "Slope1");
            let intercept = cell(&table, "Intercept");
            assert!((slope + 1.0).abs() < 1e-9, "{source}: slope = {slope}");
            assert!((intercept - 1.0).abs() < 1e-9, "{source}: intercept = {intercept}");
        }
    }
}
