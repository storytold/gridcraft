//! Integration tests for the visual-calculation evaluator.
//!
//! Visual functions need a visual row; the integration surface drives them through
//! `ADDCOLUMNS`, whose row iteration provides the innermost row frame that the evaluator treats
//! as the visual row. Expected values are computed by hand from the three-row `Sales` fixture.

mod inner {
    use gridcraft_dax::model::{DataModel, Measure, ModelColumn, ModelTable, Relationship};
    use gridcraft_dax::value::{Scalar, TableValue};
    use gridcraft_dax::{Binder, Evaluator, parse_expression};

    fn model() -> DataModel {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Month".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![
                    vec![Scalar::String("Jan".into()), Scalar::Integer(10)],
                    vec![Scalar::String("Feb".into()), Scalar::Integer(20)],
                    vec![Scalar::String("Mar".into()), Scalar::Integer(30)],
                ],
            }],
            relationships: vec![],
            measures: vec![Measure {
                name: "Total Amount".into(),
                formula: "SUM(Sales[Amount])".into(),
                table: Some("Sales".into()),
                format: None,
                expr: None,
            }],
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

    /// Evaluates `ADDCOLUMNS(Sales, "<column>", <expression>)` and returns the raw values of the new
    /// column so navigation-only calls can be asserted as keywords.
    fn visual_scalars(expression: &str) -> Vec<Scalar> {
        let source = format!("ADDCOLUMNS(Sales, \"Result\", {expression})");
        let table = eval_table(&source).unwrap_or_else(|error| panic!("{source} failed: {error}"));
        let index = table.column_index("Result").expect("Result column");
        table.rows.iter().filter_map(|row| row.get(index).cloned()).collect()
    }

    /// Evaluates `ADDCOLUMNS(Sales, "<column>", <expression>)` and returns the values of the new
    /// column, using `None` for BLANK.
    fn visual_column(expression: &str) -> Vec<Option<f64>> {
        let source = format!("ADDCOLUMNS(Sales, \"Result\", {expression})");
        let table = eval_table(&source).unwrap_or_else(|error| panic!("{source} failed: {error}"));
        let index = table.column_index("Result").expect("Result column");
        table.rows.iter().map(|row| row.get(index).and_then(|value| if value.is_blank() { None } else { value.to_number() })).collect()
    }

    fn local_model(tables: Vec<ModelTable>) -> DataModel {
        let mut model = DataModel { tables, relationships: vec![], measures: vec![] };
        model.parse_formulas().expect("model parses");
        model
    }

    #[test]
    fn visual_computed_column_alignment_uses_model_identity() {
        let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
        let model = local_model(vec![ModelTable {
            name: "T".into(),
            columns: vec![column("K", "Int64")],
            rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)], vec![Scalar::Integer(3)]],
        }]);
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).expect("evaluates")
        };
        let table = run("ADDCOLUMNS(ADDCOLUMNS(TOPN(3, T, T[K], DESC), \"X\", T[K] * 10), \"R\", RUNNINGSUM([X]))");
        let index = table.column_index("R").expect("R column");
        let values: Vec<Option<f64>> = table.rows.iter().map(|row| row[index].to_number()).collect();
        assert_eq!(values, vec![Some(60.0), Some(30.0), Some(10.0)]);
    }

    #[test]
    fn visual_computed_columns_keep_duplicate_source_axis_identity() {
        let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
        let model = local_model(vec![ModelTable {
            name: "Axis".into(),
            columns: vec![column("V", "Int64")],
            rows: vec![vec![Scalar::Integer(5)], vec![Scalar::Integer(5)], vec![Scalar::Integer(9)]],
        }]);
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(ADDCOLUMNS(Axis, \"X\", 1), \"N\", NEXT([X]))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        let index = table.column_index("N").expect("N column");
        let values: Vec<Option<f64>> = table.rows.iter().map(|row| if row[index].is_blank() { None } else { row[index].to_number() }).collect();
        assert_eq!(values, vec![Some(1.0), Some(1.0), None]);
    }

    #[test]
    fn visual_computed_column_shadows_same_named_model_column() {
        let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
        let model = local_model(vec![ModelTable {
            name: "Sales".into(),
            columns: vec![column("K", "Int64"), column("V", "Int64")],
            rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2), Scalar::Integer(20)]],
        }]);
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(SUMMARIZE(Sales, Sales[K], \"V\", SUM(Sales[V]) * 10), \"N\", NEXT([V]))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        let index = table.column_index("N").expect("N column");
        let values: Vec<Option<f64>> = table.rows.iter().map(|row| if row[index].is_blank() { None } else { row[index].to_number() }).collect();
        assert_eq!(values, vec![Some(200.0), None]);
    }

    #[test]
    fn visual_selected_row_reads_its_own_computed_column() {
        let table = eval_table("ADDCOLUMNS(ADDCOLUMNS(Sales, \"X\", Sales[Amount] * 2), \"P\", PREVIOUS([X]))").expect("nested addcolumns evaluates");
        let index = table.column_index("P").expect("P column");
        let values: Vec<Option<f64>> =
            table.rows.iter().map(|row| row.get(index).and_then(|value| if value.is_blank() { None } else { value.to_number() })).collect();
        assert_eq!(values, vec![None, Some(20.0), Some(40.0)]);
    }

    #[test]
    fn running_sum_accumulates_from_the_first_row() {
        assert_eq!(visual_column("RUNNINGSUM(Sales[Amount])"), vec![Some(10.0), Some(30.0), Some(60.0)]);
    }

    #[test]
    fn running_sum_accepts_a_measure() {
        assert_eq!(visual_column("RUNNINGSUM([Total Amount])"), vec![Some(10.0), Some(30.0), Some(60.0)]);
    }

    #[test]
    fn visual_axis_includes_the_selected_virtual_blank_row() {
        // VALUES(Dim[K]) adds the dimension's virtual BLANK row under a BLANK filter because the
        // fact table has an unmatched key. The visual axis must include that row so NEXT on it
        // answers BLANK instead of aborting the table evaluation.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "Dim".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)]] },
                ModelTable { name: "Fact".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(99)]] },
            ],
            relationships: vec![Relationship {
                from_table: "Fact".into(),
                from_column: "K".into(),
                to_table: "Dim".into(),
                to_column: "K".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        for source in [
            r#"CALCULATETABLE(ADDCOLUMNS(VALUES(Dim[K]), "N", NEXT(Dim[K])), TREATAS({BLANK()}, Dim[K]))"#,
            r#"CALCULATETABLE(ADDCOLUMNS(VALUES(Dim[K]), "N", NEXT(Dim[K])), Dim[K] = BLANK())"#,
        ] {
            let expr = parse_expression(source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{source}: {error}"));
            assert_eq!(table.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), vec!["K", "N"]);
            assert_eq!(table.rows, vec![vec![Scalar::Blank, Scalar::Blank]]);
        }
    }

    #[test]
    fn moving_average_fallback_keeps_small_residual_regardless_of_order() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Double".into()) };
        let rows = |values: [f64; 5]| values.into_iter().map(|value| vec![Scalar::Decimal(value)]).collect::<Vec<_>>();
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("V")], rows: rows([1e308, 1e308, 1e-20, -1e308, -1e308]) },
                ModelTable { name: "B".into(), columns: vec![column("V")], rows: rows([1e308, 1e308, -1e308, -1e308, 1e-20]) },
            ],
            relationships: vec![],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        for source in ["ADDCOLUMNS(A, \"M\", MOVINGAVERAGE(A[V], 5))", "ADDCOLUMNS(B, \"M\", MOVINGAVERAGE(B[V], 5))"] {
            let expr = parse_expression(source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).expect("evaluates");
            let index = table.column_index("M").expect("M");
            assert_eq!(table.rows[4][index], Scalar::Decimal(2e-21), "{source}");
        }
    }

    #[test]
    fn window_aggregates_count_only_numeric_observations() {
        // Boolean and text cells are not numeric observations, as in ordinary aggregates: they
        // are ignored instead of being coerced into 1/0 or parsed from text.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Flags".into(),
                columns: vec![
                    ModelColumn { name: "K".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "V".into(), data_type: Some("Boolean".into()) },
                    ModelColumn { name: "T".into(), data_type: Some("String".into()) },
                ],
                rows: vec![
                    vec![Scalar::String("a".into()), Scalar::Boolean(true), Scalar::String("5".into())],
                    vec![Scalar::String("b".into()), Scalar::Boolean(false), Scalar::String("6".into())],
                ],
            }],
            relationships: vec![],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |source: &str| -> Vec<Option<f64>> {
            let expr = parse_expression(source).expect("parse");
            let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
            let table = evaluator.evaluate_table(&bound).expect("table");
            table
                .column(table.column_index("Result").expect("Result"))
                .into_iter()
                .map(|value| if value.is_blank() { None } else { value.to_number() })
                .collect()
        };
        assert_eq!(run("ADDCOLUMNS(Flags, \"Result\", RUNNINGSUM(Flags[V]))"), vec![None, None]);
        assert_eq!(run("ADDCOLUMNS(Flags, \"Result\", MOVINGAVERAGE(Flags[V], 2))"), vec![None, None]);
        assert_eq!(run("ADDCOLUMNS(Flags, \"Result\", RUNNINGSUM(Flags[T]))"), vec![None, None]);
    }

    #[test]
    fn first_and_last_return_the_axis_boundaries() {
        // Without ORDERBY the default order is ascending on the axis grouping columns (Month), so the
        // first axis row is Feb: FIRST returns that row's Amount, not the smallest Amount.
        assert_eq!(visual_column("FIRST(Sales[Amount])"), vec![Some(20.0), Some(20.0), Some(20.0)]);
        assert_eq!(visual_column("LAST(Sales[Amount])"), vec![Some(30.0), Some(30.0), Some(30.0)]);
        // The optional axis argument is a layout hint and does not change the result.
        assert_eq!(visual_column("FIRST(Sales[Amount], ROWS)"), vec![Some(20.0), Some(20.0), Some(20.0)]);
        assert_eq!(visual_column("LAST(Sales[Amount], ROWS)"), vec![Some(30.0), Some(30.0), Some(30.0)]);
    }

    #[test]
    fn first_and_last_default_to_the_axis_grouping_order() {
        // Axis grouped by Id: (1, 90), (2, 10). Without ORDERBY, FIRST returns the value of the first
        // axis row ordered by its grouping columns (Id) — 90 — not the smallest Amount.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Axis".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(90)], vec![Scalar::Integer(2), Scalar::Integer(10)]],
            }],
            relationships: vec![],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).expect("evaluates");
            let index = table.column_index("R").expect("R column");
            table.rows[0][index].clone()
        };
        assert_eq!(run("ADDCOLUMNS(Axis, \"R\", FIRST(Axis[Amount], ROWS))"), Scalar::Integer(90));
        assert_eq!(run("ADDCOLUMNS(Axis, \"R\", LAST(Axis[Amount], ROWS))"), Scalar::Integer(10));
        // An explicit ORDERBY still sorts by the key it names.
        assert_eq!(run("ADDCOLUMNS(Axis, \"R\", FIRST(Axis[Amount], ROWS, ORDERBY(Axis[Amount])))"), Scalar::Integer(10));
    }

    #[test]
    fn first_and_last_accept_reset_zero_and_reject_nonzero() {
        // The rows are stored out of Id order. A trailing numeric literal is the documented `reset`
        // slot (`0` means no reset), not a constant sort key: with a constant key every row ties and
        // the stable sort would return the first stored row (90) instead of the first axis row (10).
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Axis".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(2), Scalar::Integer(90)], vec![Scalar::Integer(1), Scalar::Integer(10)]],
            }],
            relationships: vec![],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).expect("evaluates");
            let index = table.column_index("R").expect("R column");
            table.rows[0][index].clone()
        };
        assert_eq!(run("ADDCOLUMNS(Axis, \"R\", FIRST(Axis[Amount], ROWS))"), Scalar::Integer(10));
        assert_eq!(run("ADDCOLUMNS(Axis, \"R\", FIRST(Axis[Amount], ROWS, 0))"), Scalar::Integer(10), "reset 0 does not change the ordering");
        // The trailing numeric reset applies to `LAST` through the same clause, so assert both
        // sides: LAST reads the last axis row (90) with and without the no-op reset.
        assert_eq!(run("ADDCOLUMNS(Axis, \"R\", LAST(Axis[Amount], ROWS))"), Scalar::Integer(90));
        assert_eq!(run("ADDCOLUMNS(Axis, \"R\", LAST(Axis[Amount], ROWS, 0))"), Scalar::Integer(90), "reset 0 does not change the ordering");
        // A nonzero reset has no flat-axis meaning; rejecting it is deterministic instead of silently
        // taking the full-axis boundary.
        for reset in ["1", "-1", "0.5"] {
            let source = format!("ADDCOLUMNS(Axis, \"R\", FIRST(Axis[Amount], ROWS, {reset}))");
            let expr = parse_expression(&source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let error = evaluator.evaluate_table(&bound).expect_err("nonzero reset is unsupported");
            assert!(error.message.contains("reset"), "{reset}: {error}");
        }
    }

    #[test]
    fn first_and_last_reject_a_partition_reset() {
        // `HIGHESTPARENT`/`LOWESTPARENT` reset at a hierarchy level. The flat axis has no hierarchy, so
        // the clause is refused instead of ranking the whole axis and returning another partition's
        // boundary row.
        for reset in ["HIGHESTPARENT", "LOWESTPARENT"] {
            for name in ["FIRST", "LAST"] {
                let source = format!("ADDCOLUMNS(Sales, \"R\", {name}(Sales[Amount], ROWS, ORDERBY(Sales[Amount]), DEFAULT, {reset}))");
                let error = eval_table(&source).expect_err("a parent reset is unsupported");
                assert!(error.contains("reset"), "{name} {reset}: {error}");
            }
        }
    }

    #[test]
    fn first_and_last_do_not_need_a_unique_current_row() {
        // Duplicate axis values only make the *position* ambiguous: FIRST/LAST need the ordered axis
        // alone, so an iterator over such a table still evaluates them.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Axis".into(),
                columns: vec![ModelColumn { name: "V".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(5)], vec![Scalar::Integer(5)], vec![Scalar::Integer(9)]],
            }],
            relationships: vec![],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SUMX(Axis, FIRST(Axis[V], ROWS))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        assert_eq!(evaluator.evaluate(&bound).expect("FIRST over a duplicate axis"), Scalar::Decimal(15.0));
    }

    #[test]
    fn previous_and_next_navigate_one_row() {
        // Row 0 has no previous row and row 2 has no next row, so they are BLANK.
        assert_eq!(visual_column("PREVIOUS(Sales[Amount])"), vec![None, Some(10.0), Some(20.0)]);
        assert_eq!(visual_column("NEXT(Sales[Amount])"), vec![Some(20.0), Some(30.0), None]);
    }

    #[test]
    fn previous_and_next_honor_steps_and_boundaries() {
        assert_eq!(visual_column("PREVIOUS(Sales[Amount], 2)"), vec![None, None, Some(10.0)]);
        assert_eq!(visual_column("NEXT(Sales[Amount], 2)"), vec![Some(30.0), None, None]);
        // Steps past either end stay BLANK rather than wrapping around the axis.
        assert_eq!(visual_column("PREVIOUS(Sales[Amount], 9)"), vec![None, None, None]);
        assert_eq!(visual_column("NEXT(Sales[Amount], 9)"), vec![None, None, None]);
    }

    #[test]
    fn navigation_functions_pass_text_values_through() {
        let jan = Scalar::String("Jan".into());
        let feb = Scalar::String("Feb".into());
        let mar = Scalar::String("Mar".into());
        // Without an ORDERBY clause the axis is ordered by its grouping column ascending, so "Feb"
        // sorts before "Jan".
        assert_eq!(visual_scalars("FIRST(Sales[Month])"), vec![feb.clone(), feb.clone(), feb.clone()]);
        assert_eq!(visual_scalars("LAST(Sales[Month])"), vec![mar.clone(), mar.clone(), mar.clone()]);
        assert_eq!(visual_scalars("PREVIOUS(Sales[Month])"), vec![Scalar::Blank, jan.clone(), feb.clone()]);
        assert_eq!(visual_scalars("NEXT(Sales[Month])"), vec![feb.clone(), mar, Scalar::Blank]);
    }

    #[test]
    fn previous_and_next_reject_non_positive_steps() {
        for expression in ["PREVIOUS(Sales[Amount], 0)", "NEXT(Sales[Amount], -1)"] {
            let error = eval_table(&format!("ADDCOLUMNS(Sales, \"Result\", {expression})")).expect_err("steps must be positive");
            assert!(error.contains("at least 1"), "{expression}: {error}");
        }
    }

    #[test]
    fn moving_average_uses_a_window_ending_at_the_current_row() {
        // Windows: [10], [10, 20], [20, 30].
        assert_eq!(visual_column("MOVINGAVERAGE(Sales[Amount], 2)"), vec![Some(10.0), Some(15.0), Some(25.0)]);
        assert_eq!(visual_column("MOVINGAVERAGE(Sales[Amount], 1)"), vec![Some(10.0), Some(20.0), Some(30.0)]);
    }

    #[test]
    fn moving_average_does_not_overflow_large_finite_values() {
        let mut model = model();
        model.tables[0].rows =
            vec![vec![Scalar::String("Jan".into()), Scalar::Decimal(1.0e308)], vec![Scalar::String("Feb".into()), Scalar::Decimal(1.0e308)]];
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Sales, \"Result\", MOVINGAVERAGE(Sales[Amount], 2))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("moving average");
        assert_eq!(table.rows[0][2], Scalar::Decimal(1.0e308));
        assert_eq!(table.rows[1][2], Scalar::Decimal(1.0e308));
    }

    #[test]
    fn moving_average_keeps_the_mean_finite_for_three_maximal_values() {
        // Three equal `f64::MAX` values overflow both the plain sum and the per-value fallback,
        // so the mean is scaled by the largest magnitude before it is added.
        let mut model = model();
        model.tables[0].rows = vec![
            vec![Scalar::String("Jan".into()), Scalar::Decimal(f64::MAX)],
            vec![Scalar::String("Feb".into()), Scalar::Decimal(f64::MAX)],
            vec![Scalar::String("Mar".into()), Scalar::Decimal(f64::MAX)],
        ];
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Sales, \"Result\", MOVINGAVERAGE(Sales[Amount], 3))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("moving average");
        assert_eq!(table.rows[2][2], Scalar::Decimal(f64::MAX), "the mean of three maximal values is maximal");
    }

    #[test]
    fn moving_average_keeps_a_small_residual_when_large_values_cancel() {
        // The plain sum of the five observations overflows; dividing each observation first keeps
        // the small value's residual, which the magnitude normalization would drop to zero.
        let mut model = model();
        model.tables[0].rows = vec![
            vec![Scalar::String("Jan".into()), Scalar::Decimal(1e308)],
            vec![Scalar::String("Feb".into()), Scalar::Decimal(1e308)],
            vec![Scalar::String("Mar".into()), Scalar::Decimal(-1e308)],
            vec![Scalar::String("Apr".into()), Scalar::Decimal(-1e308)],
            vec![Scalar::String("May".into()), Scalar::Decimal(1e-20)],
        ];
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Sales, \"Result\", MOVINGAVERAGE(Sales[Amount], 5))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("moving average");
        let mean = table.rows[4][2].to_number().expect("a number");
        assert!((mean / 2e-21 - 1.0).abs() < 1e-12, "the residual survives the cancellation: {mean}");
    }

    #[test]
    fn moving_average_keeps_a_non_finite_observation_unnormalized() {
        // An infinite observation keeps the plain result: the overflow recovery applies to finite
        // observations only.
        let mut model = model();
        model.tables[0].rows =
            vec![vec![Scalar::String("Jan".into()), Scalar::Decimal(f64::INFINITY)], vec![Scalar::String("Feb".into()), Scalar::Decimal(10.0)]];
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Sales, \"Result\", MOVINGAVERAGE(Sales[Amount], 2))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("moving average");
        match &table.rows[1][2] {
            Scalar::Decimal(value) if value.is_infinite() => {}
            other => panic!("the infinite observation is not normalized: {other:?}"),
        }
    }

    #[test]
    fn moving_average_can_exclude_the_current_row() {
        // Previous two rows only: none, [10], [10, 20].
        assert_eq!(visual_column("MOVINGAVERAGE(Sales[Amount], 2, FALSE)"), vec![None, Some(10.0), Some(15.0)]);
        // Previous three rows only: none, [10], [10, 20].
        assert_eq!(visual_column("MOVINGAVERAGE(Sales[Amount], 3, FALSE)"), vec![None, Some(10.0), Some(15.0)]);
    }

    #[test]
    fn moving_average_rejects_a_bad_window_size() {
        let error = eval_table("ADDCOLUMNS(Sales, \"Result\", MOVINGAVERAGE(Sales[Amount], 0))").expect_err("window must be positive");
        assert!(error.contains("WindowSize must be at least 1"), "{error}");
        let error = eval_table("ADDCOLUMNS(Sales, \"Result\", MOVINGAVERAGE(Sales[Amount], 2, \"nope\"))").expect_err("boolean expected");
        assert!(error.contains("Boolean"), "{error}");
    }

    #[test]
    fn range_selects_rows_after_a_non_negative_step() {
        // RANGE(1) with the default includeCurrent selects the current and following row.
        assert_eq!(visual_column("COUNTROWS(RANGE(1))"), vec![Some(2.0), Some(2.0), Some(1.0)]);
        assert_eq!(visual_column("COUNTROWS(RANGE(0))"), vec![Some(1.0), Some(1.0), Some(1.0)]);
    }

    #[test]
    fn range_selects_rows_before_a_negative_step() {
        // RANGE(-1) selects the previous row and the current row.
        assert_eq!(visual_column("COUNTROWS(RANGE(-1))"), vec![Some(1.0), Some(2.0), Some(2.0)]);
        assert_eq!(visual_column("COUNTROWS(RANGE(-2))"), vec![Some(1.0), Some(2.0), Some(3.0)]);
    }

    #[test]
    fn range_can_exclude_the_current_row() {
        // In the core evaluator COUNTROWS of an empty table is BLANK, so the out-of-range row here
        // is `None` rather than zero.
        assert_eq!(visual_column("COUNTROWS(RANGE(1, FALSE))"), vec![Some(1.0), Some(1.0), None]);
        assert_eq!(visual_column("COUNTROWS(RANGE(-1, FALSE))"), vec![None, Some(1.0), Some(1.0)]);
    }

    #[test]
    fn range_rows_carry_the_axis_values() {
        // Previous row plus current: 10, 10+20, 20+30.
        assert_eq!(visual_column("SUMX(RANGE(-1), Sales[Amount])"), vec![Some(10.0), Some(30.0), Some(50.0)]);
        assert_eq!(visual_column("SUMX(RANGE(-1, FALSE), Sales[Amount])"), vec![None, Some(10.0), Some(20.0)]);
        assert_eq!(visual_column("SUMX(RANGE(0), Sales[Amount])"), vec![Some(10.0), Some(20.0), Some(30.0)]);
    }

    #[test]
    fn range_requires_a_visual_frame_and_a_table_context() {
        let error = eval_table("RANGE(1)").expect_err("no visual frame");
        assert!(error.contains("visual frame"), "{error}");
        // In scalar position the table-returning function reports what it is instead of running.
        let error = eval("RANGE(1)").expect_err("RANGE is a table");
        assert!(error.contains("returns a table"), "{error}");
    }

    #[test]
    fn collapse_and_expand_reject_unsupported_context_changes() {
        for expression in [
            "COLLAPSE(Sales[Amount])",
            "COLLAPSE(Sales[Amount], ROWS)",
            "COLLAPSE(Sales[Amount], ROWS, 2)",
            "COLLAPSE(Sales[Amount], Sales[Month])",
            "COLLAPSEALL(Sales[Amount])",
            "COLLAPSEALL(Sales[Amount], ROWS)",
            "EXPAND(Sales[Amount])",
            "EXPAND(Sales[Amount], ROWS)",
            "EXPAND(Sales[Amount], ROWS, 2)",
            "EXPANDALL(Sales[Amount])",
            "EXPANDALL(Sales[Amount], COLUMNS)",
        ] {
            let error = eval_table(&format!("ADDCOLUMNS(Sales, \"Result\", {expression})")).expect_err("unsupported layout");
            assert!(error.contains("does not support"), "{expression}: {error}");
        }
    }

    #[test]
    fn collapse_and_expand_navigation_only_calls_reject_unsupported_context_changes() {
        for expression in ["COLLAPSE(ROWS, 1)", "COLLAPSE(COLUMNS)", "EXPAND(ROWS, 2)", "COLLAPSEALL(ROWS)", "EXPANDALL(COLUMNS)"] {
            let error = eval_table(&format!("ADDCOLUMNS(Sales, \"Result\", {expression})")).expect_err("unsupported layout");
            assert!(error.contains("does not support"), "{expression}: {error}");
        }
    }

    #[test]
    fn documented_axis_and_clause_keywords_bind() {
        let running = vec![Some(10.0), Some(30.0), Some(60.0)];
        assert_eq!(visual_column("RUNNINGSUM(Sales[Amount], ROWS)"), running);
        assert_eq!(visual_column("RUNNINGSUM(Sales[Amount], ROWS, KEEP, DEFAULT, NONE)"), running);

        let moving = vec![Some(10.0), Some(15.0), Some(25.0)];
        assert_eq!(visual_column("MOVINGAVERAGE(Sales[Amount], 2, TRUE, ROWS)"), moving);
        assert_eq!(visual_column("MOVINGAVERAGE(Sales[Amount], 2, TRUE, ROWS, KEEP, DEFAULT, NONE)"), moving);
        assert!(eval_table("ADDCOLUMNS(Sales, \"Result\", MOVINGAVERAGE(Sales[Amount], 2, TRUE, COLUMNS, KEEP, LAST, LOWESTPARENT))").is_err());

        assert_eq!(visual_column("PREVIOUS(Sales[Amount], 1, ROWS, KEEP, DEFAULT, NONE)"), vec![None, Some(10.0), Some(20.0)]);
        assert_eq!(visual_column("NEXT(Sales[Amount], 1, ROWS, KEEP, DEFAULT, NONE)"), vec![Some(20.0), Some(30.0), None]);
        assert!(eval_table("ADDCOLUMNS(Sales, \"Result\", COUNTROWS(RANGE(-1, TRUE, ROWS, KEEP, DEFAULT, LOWESTPARENT)))").is_err());
        assert_eq!(visual_column("COUNTROWS(RANGE(12, FALSE, ROWS, KEEP))"), vec![Some(2.0), Some(1.0), None]);
    }

    #[test]
    fn visual_calculations_reject_unsupported_resets() {
        let message =
            eval_table("ADDCOLUMNS(Sales, \"Result\", RUNNINGSUM(Sales[Amount], ROWS, KEEP, DEFAULT, 1))").expect_err("nonzero running reset");
        assert!(message.contains("reset"), "{message}");
        assert!(eval_table("ADDCOLUMNS(Sales, \"Result\", PREVIOUS(Sales[Amount], 1, ROWS, KEEP, DEFAULT, 1))").is_err());
        assert!(eval_table("ADDCOLUMNS(Sales, \"Result\", NEXT(Sales[Amount], 1, ROWS, KEEP, DEFAULT, LOWESTPARENT))").is_err());
        assert_eq!(visual_column("RUNNINGSUM(Sales[Amount], ROWS, KEEP, DEFAULT, 0)"), vec![Some(10.0), Some(30.0), Some(60.0)]);
        assert!(eval_table("ADDCOLUMNS(Sales, \"Result\", RUNNINGSUM(Sales[Amount], ROWS, KEEP, DEFAULT, 1 + 0))").is_err());
        assert_eq!(visual_column("MOVINGAVERAGE(Sales[Amount], 2, 1)"), vec![Some(10.0), Some(15.0), Some(25.0)]);
        assert!(eval_table("ADDCOLUMNS(Sales, \"Result\", RUNNINGSUM(Sales[Amount], ROWS, KEEP, DEFAULT, \"1\"))").is_err());
        assert!(eval_table("ADDCOLUMNS(Sales, \"Result\", RUNNINGSUM(Sales[Amount], ROWS, KEEP, DEFAULT, TRUE))").is_err());
        assert!(eval_table("ADDCOLUMNS(Sales, \"Result\", FIRST(Sales[Amount], ROWS, Sales[Month], DEFAULT, \"1\"))").is_err());
        assert!(eval_table("ADDCOLUMNS(Sales, \"Result\", LAST(Sales[Amount], ROWS, Sales[Month], DEFAULT, \"1\"))").is_err());
    }

    #[test]
    fn orderby_column_is_not_validated_as_a_reset() {
        // The bare OrderBy column precedes the Reset slot: it must not be evaluated as a reset,
        // while a nonzero Reset in that slot is still rejected. Ordering by Month sorts
        // Feb, Jan, Mar, so the model-order rows see shifted window positions.
        assert_eq!(
            visual_column("MOVINGAVERAGE(Sales[Amount], 2, TRUE, ROWS, Sales[Month], DEFAULT, NONE)"),
            vec![Some(15.0), Some(20.0), Some(20.0)]
        );
        assert_eq!(visual_column("PREVIOUS(Sales[Amount], 1, ROWS, Sales[Month], DEFAULT, NONE)"), vec![Some(20.0), None, Some(10.0)]);
        assert!(eval_table("ADDCOLUMNS(Sales, \"Result\", MOVINGAVERAGE(Sales[Amount], 2, TRUE, ROWS, Sales[Month], DEFAULT, 1))").is_err());
    }

    #[test]
    fn ordered_range_keeps_source_identity_for_nested_navigation() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Axis".into(),
                columns: vec![ModelColumn { name: "V".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(9)], vec![Scalar::Integer(1)], vec![Scalar::Integer(5)], vec![Scalar::Integer(5)]],
            }],
            relationships: vec![],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source =
            "ADDCOLUMNS(FILTER(Axis, Axis[V] = 9), \"R\", COUNTROWS(ADDCOLUMNS(RANGE(3, TRUE, ROWS, ORDERBY(Axis[V], DESC)), \"N\", NEXT(Axis[V]))))";
        let expr = parse_expression(source).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("evaluate");
        assert_eq!(table.rows.len(), 1);
        assert_eq!(table.rows[0][1].to_number(), Some(4.0));
    }

    #[test]
    fn model_iterators_carry_the_axis_identity_for_nested_navigation() {
        // Two rows share Amount=10: NEXT must distinguish them by the position of the table the
        // iterator walked rather than by matching the value.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Sales".into(),
                columns: vec![ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) }],
                rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(10)], vec![Scalar::Integer(30)]],
            }],
            relationships: vec![],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).expect("evaluates")
        };
        assert_eq!(run("SUMX(Sales, NEXT(Sales[Amount]))").to_number(), Some(40.0));
        assert_eq!(run("MEDIANX(Sales, NEXT(Sales[Amount]))").to_number(), Some(10.0));
    }

    #[test]
    fn row_selection_keeps_range_source_axis_positions_for_navigation() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Axis".into(),
                columns: vec![ModelColumn { name: "V".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(9)], vec![Scalar::Integer(1)], vec![Scalar::Integer(5)], vec![Scalar::Integer(5)]],
            }],
            relationships: vec![],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).expect("evaluates")
        };
        // The ordered range is 9, 5, 5, 1: skipping 9 and taking one row with the explicit `Equal`
        // ties returns both 5s, which NEXT distinguishes from their source-axis positions (5 then
        // blank).
        let count = run("ADDCOLUMNS(FILTER(Axis, Axis[V] = 9), \"R\", \
            COUNTROWS(ADDCOLUMNS(TOPNSKIP(1, 1, RANGE(3, TRUE, ROWS, ORDERBY(Axis[V], DESC)), Axis[V], \"Equal\"), \"N\", NEXT(Axis[V]))))");
        assert_eq!(count.rows[0][1].to_number(), Some(2.0));
        let max = run("ADDCOLUMNS(FILTER(Axis, Axis[V] = 9), \"R\", \
            MAXX(ADDCOLUMNS(TOPNSKIP(1, 1, RANGE(3, TRUE, ROWS, ORDERBY(Axis[V], DESC)), Axis[V], \"Equal\"), \"N\", NEXT(Axis[V])), [N]))");
        assert_eq!(max.rows[0][1].to_number(), Some(5.0));
    }

    #[test]
    fn sample_keeps_range_source_axis_positions_for_navigation() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Axis".into(),
                columns: vec![ModelColumn { name: "V".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(10)], vec![Scalar::Integer(30)]],
            }],
            relationships: vec![],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression(
            "ADDCOLUMNS(Axis, \"R\", \
             MAXX(ADDCOLUMNS(SAMPLE(3, RANGE(3, TRUE, ROWS, ORDERBY(Axis[V], DESC)), Axis[V]), \"N\", NEXT(Axis[V])), [N]))",
        )
        .expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("sampled rows keep their source positions");
        // The descending range is 30, 10, 10: the first 10 is followed by the second 10 and the
        // second by 30, so the largest NEXT value is 30 (without positions the 10s are ambiguous).
        assert!(table.rows.iter().all(|row| row[1].to_number() == Some(30.0)), "{:?}", table.rows);
    }

    #[test]
    fn visual_navigation_and_windows_follow_explicit_ordering() {
        assert_eq!(visual_column("RUNNINGSUM(Sales[Amount], ROWS, Sales[Month], DEFAULT, NONE)"), vec![Some(30.0), Some(20.0), Some(60.0)]);
        assert_eq!(visual_column("COUNTROWS(RANGE(-1, TRUE, ROWS, Sales[Month], DEFAULT, NONE))"), vec![Some(2.0), Some(1.0), Some(2.0)]);
        // Descending Month is Mar, Jan, Feb, so Jan's previous is Mar=30, Feb's is Jan=10 and
        // Mar is first.
        assert_eq!(visual_column("PREVIOUS(Sales[Amount], 1, ROWS, ORDERBY(Sales[Month], DESC), DEFAULT, NONE)"), vec![Some(30.0), Some(10.0), None]);
        let error = eval_table("ADDCOLUMNS(Sales, \"Result\", PREVIOUS(Sales[Amount], 1, ROWS, Sales[Month], \"MIDDLE\", NONE))")
            .expect_err("unsupported blanks clause");
        assert!(error.contains("blanks"), "{error}");
    }

    #[test]
    fn collapse_and_expand_keep_a_measure_value() {
        assert!(eval_table("ADDCOLUMNS(Sales, \"Result\", COLLAPSE([Total Amount]))").is_err());
        assert!(eval_table("ADDCOLUMNS(Sales, \"Result\", EXPANDALL([Total Amount]))").is_err());
    }

    #[test]
    fn visual_functions_require_a_visual_frame() {
        for source in [
            "RUNNINGSUM(Sales[Amount])",
            "MOVINGAVERAGE(Sales[Amount], 2)",
            "FIRST(Sales[Amount])",
            "LAST(Sales[Amount])",
            "PREVIOUS(Sales[Amount])",
            "NEXT(Sales[Amount])",
            "COLLAPSE(Sales[Amount])",
            "COLLAPSEALL(Sales[Amount])",
            "EXPAND(Sales[Amount])",
            "EXPANDALL(Sales[Amount])",
        ] {
            let error = eval(source).expect_err("no visual frame");
            assert!(error.contains("visual frame"), "{source}: {error}");
        }
        let error = eval_table("RANGE(1)").expect_err("no visual frame");
        assert!(error.contains("visual frame"), "RANGE: {error}");
    }

    #[test]
    fn visual_functions_require_a_model_row() {
        // A table constructor has no lineage, so its rows cannot provide a visual axis.
        let error = eval_table("ADDCOLUMNS({1, 2}, \"Result\", RUNNINGSUM(Sales[Amount]))").expect_err("no model row");
        assert!(error.contains("visual frame"), "{error}");
        let error = eval_table("ADDCOLUMNS({1, 2}, \"Result\", COLLAPSE(Sales[Amount]))").expect_err("no model row");
        assert!(error.contains("visual frame"), "{error}");
    }

    #[test]
    fn aggregate_windows_skip_blank_values() {
        // Replace the second row's amount with BLANK and verify the running window ignores it.
        let mut model = model();
        model.tables[0].rows[1][1] = Scalar::Blank;
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Sales, \"Result\", MOVINGAVERAGE(Sales[Amount], 2))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("table");
        let index = table.column_index("Result").expect("Result column");
        let values: Vec<Option<f64>> =
            table.rows.iter().map(|row| row.get(index).and_then(|value| if value.is_blank() { None } else { value.to_number() })).collect();
        // Row 0: [10] -> 10. Row 1: [10, BLANK] -> 10. Row 2: [BLANK, 30] -> 30.
        assert_eq!(values, vec![Some(10.0), Some(10.0), Some(30.0)]);
    }

    #[test]
    fn next_tells_duplicate_axis_rows_apart_by_identity() {
        // Every model column is the amount, so the first two rows are identical: the axis position
        // has to come from the row identity, not from the first matching values.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Sales".into(),
                columns: vec![ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) }],
                rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(10)], vec![Scalar::Integer(30)]],
            }],
            relationships: vec![],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Sales, \"Result\", NEXT(Sales[Amount]))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        let index = table.column_index("Result").expect("Result column");
        let values: Vec<Option<f64>> =
            table.rows.iter().map(|row| row.get(index).and_then(|value| if value.is_blank() { None } else { value.to_number() })).collect();
        assert_eq!(values, vec![Some(10.0), Some(30.0), None]);
    }

    #[test]
    fn a_rejected_visual_charge_stays_on_the_budget() {
        // The third row's MOVINGAVERAGE window crosses the 10M-step budget. IFERROR swallows that
        // rejection, but the charge stays recorded, so the following RUNNINGSUM cannot rescan the
        // axis with a fresh budget.
        let error = eval_table("ADDCOLUMNS(Sales, \"A\", IFERROR(MOVINGAVERAGE(Sales[Amount], 4000000), -1), \"B\", RUNNINGSUM(Sales[Amount]))")
            .expect_err("the rejected charge stays on the budget");
        assert!(error.contains("budget"), "{error}");
    }

    #[test]
    fn first_and_last_apply_each_orderby_direction() {
        // (A,1) (B,2) (A,2) (B,1): ordering by G ascending then V descending starts at (A,2) and ends
        // at (B,1); ascending on both keys would start at (A,1) and end at (B,2).
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "G".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "V".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::String("A".into()), Scalar::Integer(1)],
                    vec![Scalar::String("B".into()), Scalar::Integer(2)],
                    vec![Scalar::String("A".into()), Scalar::Integer(2)],
                    vec![Scalar::String("B".into()), Scalar::Integer(1)],
                ],
            }],
            relationships: vec![],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let table = evaluator
                .evaluate_table(&{
                    let expr = parse_expression(src).expect("parses");
                    Binder::new(&model).bind_expression(&expr).expect("binds")
                })
                .expect("evaluates");
            let index = table.column_index("R").expect("R column");
            table.rows[0][index].clone()
        };
        assert_eq!(run("ADDCOLUMNS(Sales, \"R\", FIRST(Sales[V], ROWS, ORDERBY(Sales[G], ASC, Sales[V], DESC)))"), Scalar::Integer(2));
        assert_eq!(run("ADDCOLUMNS(Sales, \"R\", LAST(Sales[V], ROWS, ORDERBY(Sales[G], ASC, Sales[V], DESC)))"), Scalar::Integer(1));
        // Read the first key itself: sorting by V alone would put a B row at each end, so these pin
        // the G-ascending ordering instead of letting the duplicate V values stand in for it.
        assert_eq!(run("ADDCOLUMNS(Sales, \"R\", FIRST(Sales[G], ROWS, ORDERBY(Sales[G], ASC, Sales[V], DESC)))"), Scalar::String("A".into()));
        assert_eq!(run("ADDCOLUMNS(Sales, \"R\", LAST(Sales[G], ROWS, ORDERBY(Sales[G], ASC, Sales[V], DESC)))"), Scalar::String("B".into()));
        // A single key with its own direction, spelled with a keyword and with the documented `1`.
        assert_eq!(run("ADDCOLUMNS(Sales, \"R\", FIRST(Sales[V], ROWS, ORDERBY(Sales[V], DESC)))"), Scalar::Integer(2));
        assert_eq!(run("ADDCOLUMNS(Sales, \"R\", FIRST(Sales[V], ROWS, ORDERBY(Sales[V], 1)))"), Scalar::Integer(1));
    }

    #[test]
    fn nested_visual_calls_keep_the_enclosing_axis_position() {
        // The axis has duplicate keys, so a nested PREVIOUS cannot match its row by value. The
        // enclosing FIRST evaluates it at a known axis position, which the frame must carry.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Axis".into(),
                columns: vec![ModelColumn { name: "V".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(5)], vec![Scalar::Integer(5)], vec![Scalar::Integer(9)]],
            }],
            relationships: vec![],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Axis, \"Result\", FIRST(Axis[V], ORDERBY(PREVIOUS(Axis[V]))))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("the duplicate axis row resolves through the enclosing position");
        let index = table.column_index("Result").expect("Result column");
        assert_eq!(
            table.rows.iter().map(|row| row[index].clone()).collect::<Vec<_>>(),
            vec![Scalar::Integer(5), Scalar::Integer(5), Scalar::Integer(5)],
            "the ordering key reads PREVIOUS at each position: blank, 5 and 5, so FIRST takes the blank row"
        );
    }

    #[test]
    fn first_and_last_apply_the_blanks_policy_without_an_order_clause() {
        // Axis values [BLANK, 5]; the LAST policy puts the blank after the value, so FIRST picks 5.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Sales".into(),
                columns: vec![ModelColumn { name: "V".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Blank], vec![Scalar::Integer(5)]],
            }],
            relationships: vec![],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).expect("evaluates");
            let index = table.column_index("R").expect("R column");
            table.rows[0][index].clone()
        };
        assert_eq!(run("ADDCOLUMNS(Sales, \"R\", FIRST(Sales[V], ROWS, \"LAST\"))"), Scalar::Integer(5));
        assert_eq!(run("ADDCOLUMNS(Sales, \"R\", FIRST(Sales[V], ROWS, \"FIRST\"))"), Scalar::Blank);
    }

    #[test]
    fn running_sum_rejects_a_hierarchy_reset() {
        // The flat axis has no column hierarchy, so a hierarchy reset is rejected instead of
        // returning the flat running sum as if no reset was asked.
        let error =
            eval_table("ADDCOLUMNS(Sales, \"R\", RUNNINGSUM(Sales[Amount], ROWS, KEEP, DEFAULT, LOWESTPARENT))").expect_err("hierarchy reset");
        assert!(error.contains("hierarchy"), "{error}");
    }

    #[test]
    fn moving_average_of_equal_values_is_exact() {
        // Summing first and dividing once keeps six equal observations exactly equal to one of
        // them; scaling each observation first adds rounding (6 * (1/6) is not 1).
        let mut model = model();
        model.tables[0].rows = (0..6).map(|index| vec![Scalar::String(format!("M{index}")), Scalar::Decimal(1.0)]).collect();
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Sales, \"R\", MOVINGAVERAGE(Sales[Amount], 6))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        let index = table.column_index("R").expect("R column");
        assert_eq!(table.rows[5][index], Scalar::Decimal(1.0));
    }

    #[test]
    fn moving_average_of_equal_overflowing_observations_is_exact() {
        // Nine 1e308 observations overflow the direct sum; dividing each observation by the count
        // first rounded the mean to `1.0000000000000002e308`, larger than every observation.
        let mut model = model();
        model.tables[0].rows = (0..9).map(|index| vec![Scalar::String(format!("M{index}")), Scalar::Decimal(1e308)]).collect();
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Sales, \"R\", MOVINGAVERAGE(Sales[Amount], 9))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        let index = table.column_index("R").expect("R column");
        for row in &table.rows {
            assert_eq!(row[index], Scalar::Decimal(1e308), "nine equal 1e308 observations average to exactly 1e308");
        }
    }

    #[test]
    fn navigation_prefers_the_validated_source_axis_over_a_sorted_position() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Axis".into(),
                columns: vec![ModelColumn { name: "V".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(5)], vec![Scalar::Integer(5)], vec![Scalar::Integer(5)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Axis, \"R\", NEXT(Axis[V], 1, ROWS, ORDERBY(COUNTROWS(RANGE(-3)), DESC)))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        let index = table.column_index("R").expect("R column");
        let values: Vec<Scalar> = table.rows.iter().map(|row| row.get(index).cloned().unwrap()).collect();
        assert_eq!(values, vec![Scalar::Blank, Scalar::Integer(5), Scalar::Integer(5)], "{values:?}");
    }

    #[test]
    fn a_row_preserving_extension_keeps_the_axis_identity() {
        // The outer ADDCOLUMNS iterates a widened table, whose fingerprint differs from the axis.
        // The row-preserving extension of the model table carries the axis mapping, so the
        // duplicate 5s still resolve by position instead of by value.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Axis".into(),
                columns: vec![ModelColumn { name: "V".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(5)], vec![Scalar::Integer(5)], vec![Scalar::Integer(9)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(ADDCOLUMNS(Axis, \"X\", 1), \"N\", NEXT(Axis[V]))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("the round-tripped axis keeps its positions");
        let index = table.column_index("N").expect("N column");
        let values: Vec<Scalar> = table.rows.iter().map(|row| row.get(index).cloned().unwrap()).collect();
        assert_eq!(values, vec![Scalar::Integer(5), Scalar::Integer(9), Scalar::Blank], "{values:?}");
    }
}
