//! Evaluator tests for the table-manipulation join/generation family.

mod inner {
    use gridcraft_dax::model::{DataModel, Measure, ModelColumn, ModelTable, Relationship};
    use gridcraft_dax::value::{Scalar, TableValue};
    use gridcraft_dax::{Binder, Evaluator, parse_expression};

    fn model() -> DataModel {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Sales".into(),
                    columns: vec![
                        ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                        ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::String("East".into()), Scalar::Integer(10), Scalar::Integer(1)],
                        vec![Scalar::String("West".into()), Scalar::Integer(20), Scalar::Integer(2)],
                        vec![Scalar::String("East".into()), Scalar::Integer(30), Scalar::Integer(1)],
                        vec![Scalar::String("North".into()), Scalar::Integer(40), Scalar::Integer(3)],
                    ],
                },
                ModelTable {
                    name: "Product".into(),
                    columns: vec![
                        ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Category".into(), data_type: Some("String".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::String("Audio".into())],
                        vec![Scalar::Integer(2), Scalar::String("Video".into())],
                        vec![Scalar::Integer(3), Scalar::String("Audio".into())],
                    ],
                },
            ],
            relationships: Vec::new(),
            measures: vec![Measure {
                name: "Sales Amount".into(),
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
        evaluator.evaluate(&bound).map_err(|error| error.message)
    }

    fn eval_table(src: &str) -> Result<TableValue, String> {
        let model = model();
        let evaluator = Evaluator::new(&model).map_err(|error| error.to_string())?;
        let expr = parse_expression(src).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate_table(&bound).map_err(|error| error.message)
    }

    fn table(src: &str) -> TableValue {
        eval_table(src).expect("table evaluates")
    }

    fn names(value: &TableValue) -> Vec<String> {
        value.columns.iter().map(|column| column.name.clone()).collect()
    }

    fn error(src: &str) -> String {
        eval_table(src).expect_err("expression should fail")
    }

    const LEFT: &str = "UNION ( ROW ( \"K\", 1, \"A\", \"a\" ), ROW ( \"K\", 2, \"A\", \"b\" ), ROW ( \"K\", 3, \"A\", \"c\" ) )";
    const RIGHT: &str = "UNION ( ROW ( \"K\", 2, \"B\", \"B\" ), ROW ( \"K\", 3, \"B\", \"C\" ), ROW ( \"K\", 4, \"B\", \"D\" ) )";

    #[test]
    fn generate_evaluates_the_second_table_per_row() {
        let result = table("GENERATE ( Sales, ROW ( \"Tag\", Sales[Region] ) )");
        assert_eq!(names(&result), vec!["Region", "Amount", "ProductKey", "Tag"]);
        assert_eq!(result.rows.len(), 4);
        assert_eq!(result.rows[0], vec![Scalar::String("East".into()), Scalar::Integer(10), Scalar::Integer(1), Scalar::String("East".into())]);
        assert_eq!(result.rows[3], vec![Scalar::String("North".into()), Scalar::Integer(40), Scalar::Integer(3), Scalar::String("North".into())]);
    }

    #[test]
    fn generate_drops_rows_with_an_empty_second_table() {
        let result = table("GENERATE ( Sales, FILTER ( ROW ( \"X\", 1 ), Sales[Amount] > 100 ) )");
        assert_eq!(names(&result), vec!["Region", "Amount", "ProductKey", "X"]);
        assert!(result.rows.is_empty());
    }

    #[test]
    fn generateall_keeps_rows_with_blanks() {
        let result = table("GENERATEALL ( Sales, FILTER ( ROW ( \"X\", 1 ), Sales[Amount] > 100 ) )");
        assert_eq!(names(&result), vec!["Region", "Amount", "ProductKey", "X"]);
        assert_eq!(result.rows.len(), 4);
        let source = table("Sales");
        for (index, row) in result.rows.iter().enumerate() {
            let mut expected = source.rows[index].clone();
            expected.push(Scalar::Blank);
            assert_eq!(row, &expected, "every retained row is padded");
        }
    }

    #[test]
    fn generate_rejects_duplicate_column_names() {
        let message = error("GENERATE ( Sales, ROW ( \"Region\", \"x\" ) )");
        assert!(message.contains("both tables"), "{message}");
    }

    #[test]
    fn generate_fails_while_accumulating_past_the_row_limit() {
        // Two left rows evaluated against a 600,000-row second table exceed the 1,000,000-row cap,
        // so the second table's rows are never materialised into a result.
        let message = error("GENERATE ( UNION ( ROW ( \"K\", 1 ), ROW ( \"K\", 2 ) ), GENERATESERIES ( 1, 600000 ) )");
        assert!(message.contains("too large"), "{message}");
    }

    #[test]
    fn generate_keeps_source_column_origins_for_qualified_grouping() {
        let generated = table("GENERATE ( SUMMARIZECOLUMNS ( Sales[Region] ), ROW ( \"X\", 1 ) )");
        assert_eq!(generated.column_origin(0), Some((0, 0)));
        assert_eq!(generated.column_origin(1), None);
        let grouped = table("GROUPBY ( GENERATE ( SUMMARIZECOLUMNS ( Sales[Region] ), ROW ( \"X\", 1 ) ), Sales[Region] )");
        assert_eq!(names(&grouped), vec!["Region"]);
        assert_eq!(grouped.rows.len(), 3);

        let all = table("GENERATEALL ( SUMMARIZECOLUMNS ( Sales[Region] ), FILTER ( ROW ( \"X\", 1 ), FALSE () ) )");
        assert_eq!(all.column_origin(0), Some((0, 0)));
        let grouped_all =
            table("GROUPBY ( GENERATEALL ( SUMMARIZECOLUMNS ( Sales[Region] ), FILTER ( ROW ( \"X\", 1 ), FALSE () ) ), Sales[Region] )");
        assert_eq!(grouped_all.rows.len(), 3);
    }

    #[test]
    fn natural_inner_join_matches_common_columns() {
        let result = table(&format!("NATURALINNERJOIN ( {LEFT}, {RIGHT} )"));
        assert_eq!(names(&result), vec!["K", "A", "B"]);
        assert_eq!(result.rows.len(), 2);
        assert_eq!(result.rows[0], vec![Scalar::Integer(2), Scalar::String("b".into()), Scalar::String("B".into())]);
        assert_eq!(result.rows[1], vec![Scalar::Integer(3), Scalar::String("c".into()), Scalar::String("C".into())]);
    }

    #[test]
    fn natural_left_outer_join_keeps_left_rows() {
        let result = table(&format!("NATURALLEFTOUTERJOIN ( {LEFT}, {RIGHT} )"));
        assert_eq!(names(&result), vec!["K", "A", "B"]);
        assert_eq!(result.rows.len(), 3);
        assert_eq!(result.rows[0], vec![Scalar::Integer(1), Scalar::String("a".into()), Scalar::Blank]);
        assert_eq!(result.rows[1], vec![Scalar::Integer(2), Scalar::String("b".into()), Scalar::String("B".into())]);
    }

    #[test]
    fn natural_join_requires_a_common_column() {
        let message = error("NATURALINNERJOIN ( ROW ( \"A\", 1 ), ROW ( \"B\", 2 ) )");
        assert!(message.contains("matching name"), "{message}");
    }

    #[test]
    fn natural_join_uses_strict_comparison() {
        // Integer 2 and Decimal 2.0 are different types in DAX, so they do not match.
        let result = table("NATURALINNERJOIN ( ROW ( \"K\", 2 ), ROW ( \"K\", 2.0 ) )");
        assert!(result.rows.is_empty());
    }

    #[test]
    fn natural_join_rejects_keys_from_unrelated_summarized_tables() {
        // Neither summary has table lineage, but their K columns have different model origins.
        let message = error("NATURALINNERJOIN ( SUMMARIZECOLUMNS ( Sales[ProductKey] ), SUMMARIZECOLUMNS ( Product[ProductKey] ) )");
        assert!(message.contains("different lineage"), "{message}");
        // The same origin on both sides is still one join key.
        let same = table("NATURALINNERJOIN ( SUMMARIZECOLUMNS ( Sales[ProductKey] ), SUMMARIZECOLUMNS ( Sales[ProductKey] ) )");
        assert_eq!(same.column_origin(0), Some((0, 2)));
        assert_eq!(same.rows.len(), 3);
    }

    #[test]
    fn natural_join_keeps_origins_of_surviving_columns() {
        let joined = table("NATURALINNERJOIN ( SUMMARIZECOLUMNS ( Sales[Region] ), SUMMARIZECOLUMNS ( Sales[Region] ) )");
        assert_eq!(joined.column_origin(0), Some((0, 0)));
        let grouped = table("GROUPBY ( NATURALINNERJOIN ( SUMMARIZECOLUMNS ( Sales[Region] ), SUMMARIZECOLUMNS ( Sales[Region] ) ), Sales[Region] )");
        assert_eq!(grouped.rows.len(), 3);
    }

    #[test]
    fn natural_join_usage_returns_its_table() {
        assert_eq!(eval("COUNTROWS ( NATURALJOINUSAGE ( Product ) )"), Ok(Scalar::Integer(3)));
        let result = table("NATURALJOINUSAGE ( Product )");
        assert_eq!(names(&result), vec!["ProductKey", "Category"]);
        assert_eq!(result.rows.len(), 3);
    }

    #[test]
    fn generate_series_integer_and_boundaries() {
        let result = table("GENERATESERIES ( 1, 10, 2 )");
        assert_eq!(names(&result), vec!["Value"]);
        let values: Vec<Scalar> = result.rows.iter().map(|row| row[0].clone()).collect();
        assert_eq!(values, vec![Scalar::Integer(1), Scalar::Integer(3), Scalar::Integer(5), Scalar::Integer(7), Scalar::Integer(9)]);

        let single = table("GENERATESERIES ( 5, 5 )");
        assert_eq!(single.rows, vec![vec![Scalar::Integer(5)]]);

        let reversed = table("GENERATESERIES ( 10, 1 )");
        assert!(reversed.rows.is_empty());
        assert_eq!(names(&reversed), vec!["Value"]);
    }

    #[test]
    fn generate_series_integers_above_f64_precision_stay_exact() {
        // `f64` cannot hold consecutive whole numbers above 2^53, so a decimal series would repeat
        // 9007199254740992 and drop 9007199254740993.
        let result = table("GENERATESERIES ( 9007199254740992, 9007199254740994, 1 )");
        assert_eq!(names(&result), vec!["Value"]);
        let values: Vec<Scalar> = result.rows.iter().map(|row| row[0].clone()).collect();
        assert_eq!(
            values,
            vec![Scalar::Integer(9_007_199_254_740_992), Scalar::Integer(9_007_199_254_740_993), Scalar::Integer(9_007_199_254_740_994)]
        );

        // The step itself is exact too, and the top of the `i64` range does not wrap.
        let stepped = table("GENERATESERIES ( 9007199254740992, 9007199254740994, 2 )");
        assert_eq!(stepped.rows, vec![vec![Scalar::Integer(9_007_199_254_740_992)], vec![Scalar::Integer(9_007_199_254_740_994)]]);
        let top = table("GENERATESERIES ( 9223372036854775805, 9223372036854775807 )");
        assert_eq!(
            top.rows,
            vec![
                vec![Scalar::Integer(9_223_372_036_854_775_805)],
                vec![Scalar::Integer(9_223_372_036_854_775_806)],
                vec![Scalar::Integer(9_223_372_036_854_775_807)]
            ]
        );
    }

    #[test]
    fn generate_series_decimal_and_date_results() {
        let decimal = table("GENERATESERIES ( 0, 1, 0.1 )");
        assert_eq!(decimal.rows.len(), 11);
        assert!(matches!(decimal.rows[0][0], Scalar::Decimal(_)));
        let last = decimal.rows[10][0].to_number().unwrap_or(f64::NAN);
        assert!((last - 1.0).abs() < 1e-9, "{last}");

        let dates = table("GENERATESERIES ( DATE ( 2024, 1, 1 ), DATE ( 2024, 1, 3 ) )");
        assert_eq!(dates.rows, vec![vec![Scalar::DateTime(45292.0)], vec![Scalar::DateTime(45293.0)], vec![Scalar::DateTime(45294.0)]]);
    }

    #[test]
    fn generate_series_decimal_stops_at_the_end() {
        // 0.9999999999995 is below the first step, so a single value is all the series holds: the
        // step tolerance must not round it up into an extra value above `End`.
        let short = table("GENERATESERIES ( 0, 0.9999999999995, 1 )");
        assert_eq!(short.rows, vec![vec![Scalar::Decimal(0.0)]]);

        // A step that is `End` up to binary rounding is the endpoint: 3 * 0.1 is 0.30000000000000004
        // and is clamped to 0.3, and Microsoft's documented `GENERATESERIES(1.2, 2.4, 0.4)` keeps its
        // four rows with the last value at 2.4, not 2.4000000000000004.
        let tenths = table("GENERATESERIES ( 0, 0.3, 0.1 )");
        assert_eq!(tenths.rows.len(), 4);
        assert_eq!(tenths.rows[3], vec![Scalar::Decimal(0.3)]);
        let documented = table("GENERATESERIES ( 1.2, 2.4, 0.4 )");
        assert_eq!(documented.rows.len(), 4);
        assert_eq!(documented.rows[3], vec![Scalar::Decimal(2.4)]);

        // One ulp below the first step is still the endpoint: the value is clamped, never above End.
        let nearly = table("GENERATESERIES ( 0, 0.9999999999999999, 1 )");
        assert_eq!(nearly.rows, vec![vec![Scalar::Decimal(0.0)], vec![Scalar::Decimal(0.9999999999999999)]]);
    }

    #[test]
    fn generate_series_indexed_value_has_no_intermediate_overflow() {
        // `index * increment` alone overflows at index 2; the fused multiply-add keeps the
        // finite endpoint and all three rows.
        let wide = table("GENERATESERIES ( -1e308, 1e308, 1e308 )");
        assert_eq!(wide.rows.len(), 3);
        assert_eq!(wide.rows[2], vec![Scalar::Decimal(1.0e308)]);
    }

    #[test]
    fn generate_series_handles_subnormal_increment_and_indexed_precision() {
        // Dividing each endpoint by 1e-309 overflows to inf - inf; the distance is zero.
        let single = table("GENERATESERIES ( 1, 1, 1e-309 )");
        assert_eq!(single.rows, vec![vec![Scalar::Decimal(1.0)]]);

        // Repeated addition drifts past the endpoint after 10,000 steps of 0.1.
        let long = table("GENERATESERIES ( 0, 1000, 0.1 )");
        assert_eq!(long.rows.len(), 10001);
        assert_eq!(long.rows.last(), Some(&vec![Scalar::Decimal(1000.0)]));
    }

    #[test]
    fn generate_series_rejects_invalid_increments_and_huge_ranges() {
        assert!(error("GENERATESERIES ( 1, 5, 0 )").contains("positive"));
        assert!(error("GENERATESERIES ( 1, 5, -1 )").contains("positive"));
        assert!(error("GENERATESERIES ( 0, 100000000, 1 )").contains("too large"));
        // The full `i64` range is measured in `i128`, so it is rejected rather than overflowing.
        assert!(error("GENERATESERIES ( 0, 9223372036854775807, 1 )").contains("too large"));
        assert!(error("GENERATESERIES ( -9223372036854775807, 9223372036854775807 )").contains("too large"));
    }

    #[test]
    fn substitute_with_index_rejects_an_index_name_that_collides_with_a_retained_column() {
        let message = error("SUBSTITUTEWITHINDEX(ROW(\"K\", 1, \"Idx\", 99), \"Idx\", ROW(\"K\", 1), [K])");
        assert!(message.contains("collides with a retained column"), "{message}");
        // A name that only matched a removed common column is still valid.
        let allowed = table("SUBSTITUTEWITHINDEX(ROW(\"K\", 1, \"Idx\", 99), \"K\", ROW(\"K\", 1), [K])");
        assert_eq!(names(&allowed), vec!["Idx", "K"]);
    }

    #[test]
    fn generate_keeps_model_column_origins_for_qualified_grouping() {
        // A model table carries its column identity through table lineage rather than recorded
        // origins, so GENERATE must resolve the effective origin on both sides for GROUPBY to
        // name a qualified column after it.
        let left_model = table("GROUPBY ( GENERATE ( Sales, ROW ( \"X\", 1 ) ), Sales[Region] )");
        assert_eq!(names(&left_model), vec!["Region"]);
        assert_eq!(left_model.column_origin(0), Some((0, 0)));

        let right_model = table("GROUPBY ( GENERATE ( ROW ( \"K\", 1 ), Product ), Product[Category] )");
        assert_eq!(names(&right_model), vec!["Category"]);
        assert_eq!(right_model.column_origin(0), Some((1, 1)));
        assert_eq!(right_model.rows.len(), 2);
    }

    #[test]
    fn natural_inner_join_of_related_tables_joins_on_the_relationship_key() {
        // The common `ProductKey` has a different table lineage on each side, but the active
        // relationship makes it the same key, so the natural join matches instead of erroring.
        let string = |value: &str| Scalar::String(value.into());
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Sales".into(),
                    columns: vec![
                        ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Decimal(10.0)],
                        vec![Scalar::Integer(2), Scalar::Decimal(20.0)],
                        vec![Scalar::Integer(1), Scalar::Decimal(30.0)],
                    ],
                },
                ModelTable {
                    name: "Product".into(),
                    columns: vec![
                        ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Category".into(), data_type: Some("String".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(1), string("Audio")], vec![Scalar::Integer(2), string("Video")]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "ProductKey".into(),
                to_table: "Product".into(),
                to_column: "ProductKey".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("NATURALINNERJOIN(Sales, Product)").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("natural join");
        let names: Vec<&str> = table.columns.iter().map(|column| column.name.as_str()).collect();
        assert_eq!(names, vec!["ProductKey", "Amount", "Category"]);
        assert_eq!(
            table.rows,
            vec![
                vec![Scalar::Integer(1), Scalar::Decimal(10.0), string("Audio")],
                vec![Scalar::Integer(2), Scalar::Decimal(20.0), string("Video")],
                vec![Scalar::Integer(1), Scalar::Decimal(30.0), string("Audio")],
            ]
        );
    }

    #[test]
    fn natural_inner_join_rejects_a_same_named_non_key_column() {
        // `Name` exists on both tables but is not the relationship key, so the two columns keep their
        // own lineage and the natural join reports it instead of silently joining on `Name`.
        let string = |value: &str| Scalar::String(value.into());
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Sales".into(),
                    columns: vec![
                        ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Name".into(), data_type: Some("String".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(1), string("left")]],
                },
                ModelTable {
                    name: "Product".into(),
                    columns: vec![
                        ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Name".into(), data_type: Some("String".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(1), string("right")]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "ProductKey".into(),
                to_table: "Product".into(),
                to_column: "ProductKey".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("NATURALINNERJOIN(Sales, Product)").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let message = evaluator.evaluate_table(&bound).expect_err("Name is not a join key");
        assert!(message.to_string().contains("different lineage"), "{message}");
    }

    #[test]
    fn filters_and_natural_join_fold_text_like_values() {
        // Text has one collation: `FILTERS` agrees with `VALUES` on mixed-case labels, and a natural
        // join matches `east` to `East` (strict semantics means no type coercion, not case sensitivity).
        let string = |value: &str| Scalar::String(value.into());
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Labels".into(),
                    columns: vec![ModelColumn { name: "Name".into(), data_type: Some("String".into()) }],
                    rows: vec![vec![string("A")], vec![string("a")], vec![string("b")]],
                },
                ModelTable {
                    name: "Left".into(),
                    columns: vec![ModelColumn { name: "Key".into(), data_type: Some("String".into()) }],
                    rows: vec![vec![string("east")]],
                },
                ModelTable {
                    name: "Right".into(),
                    columns: vec![ModelColumn { name: "Key".into(), data_type: Some("String".into()) }],
                    rows: vec![vec![string("East")]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Left".into(),
                from_column: "Key".into(),
                to_table: "Right".into(),
                to_column: "Key".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        for (source, expected) in [
            ("COUNTROWS(FILTERS(Labels[Name]))", 2_i64),
            ("COUNTROWS(VALUES(Labels[Name]))", 2),
            ("COUNTROWS(CALCULATETABLE(FILTERS(Labels[Name]), Labels[Name] = \"A\"))", 1),
        ] {
            let expr = parse_expression(source).expect("parse");
            let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
            let value = evaluator.evaluate(&bound).expect("evaluate");
            assert_eq!(value, Scalar::Integer(expected), "{source}");
        }
        let expr = parse_expression("NATURALINNERJOIN(Left, Right)").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("natural join folds text keys");
        assert_eq!(table.rows, vec![vec![string("east")]], "`east` joins `East`");
    }

    #[test]
    fn filters_returns_direct_filter_values() {
        assert_eq!(eval("COUNTROWS ( FILTERS ( Sales[Region] ) )"), Ok(Scalar::Integer(3)));
        let direct = table("FILTERS ( Sales[Region] )");
        assert_eq!(names(&direct), vec!["Region"]);
        assert_eq!(direct.lineage, Some(0));
        assert_eq!(direct.rows[0], vec![Scalar::String("East".into())]);

        assert_eq!(eval("CALCULATE ( COUNTROWS ( FILTERS ( Sales[Region] ) ), Sales[Region] = \"East\" )"), Ok(Scalar::Integer(1)));
        // A value that does not exist in the model is not a filter.
        assert_eq!(eval("CALCULATE ( COUNTROWS ( FILTERS ( Sales[Region] ) ), Sales[Region] = \"South\" )"), Ok(Scalar::Blank));
    }

    #[test]
    fn filters_ignores_cross_filters() {
        // A filter on Amount reaches Region only as a cross filter: it removes the other three rows,
        // which VALUES reflects, but it is not a direct filter on Region, and FILTERS reports only
        // direct filters. Amount <> 15 could not show this because every row satisfies it.
        assert_eq!(eval("CALCULATE ( COUNTROWS ( FILTERS ( Sales[Region] ) ), Sales[Amount] = 40 )"), Ok(Scalar::Integer(3)));
        assert_eq!(eval("CALCULATE ( COUNTROWS ( VALUES ( Sales[Region] ) ), Sales[Amount] = 40 )"), Ok(Scalar::Integer(1)));
    }

    #[test]
    fn detail_rows_returns_the_measure_home_table() {
        assert_eq!(eval("COUNTROWS ( DETAILROWS ( [Sales Amount] ) )"), Ok(Scalar::Integer(4)));
        let result = table("DETAILROWS ( [Sales Amount] )");
        assert_eq!(names(&result), vec!["Region", "Amount", "ProductKey"]);
        assert_eq!(result.lineage, Some(0));
        assert_eq!(eval("CALCULATE ( COUNTROWS ( DETAILROWS ( [Sales Amount] ) ), Sales[Region] = \"East\" )"), Ok(Scalar::Integer(2)));
    }

    const POINTS: &str = "UNION ( \
    ROW ( \"X\", 1, \"Y\", 5 ), ROW ( \"X\", 2, \"Y\", 9 ), ROW ( \"X\", 3, \"Y\", 1 ), ROW ( \"X\", 4, \"Y\", 9 ), \
    ROW ( \"X\", 5, \"Y\", 2 ), ROW ( \"X\", 6, \"Y\", 8 ), ROW ( \"X\", 7, \"Y\", 9 ), ROW ( \"X\", 8, \"Y\", 0 ) )";

    #[test]
    fn sample_axis_preserves_local_min_max_per_bin() {
        let result = table(&format!("SAMPLEAXISWITHLOCALMINMAX ( 2, {POINTS}, [X], [Y], 1 )"));
        assert_eq!(names(&result), vec!["X", "Y"]);
        let axis: Vec<i64> = result
            .rows
            .iter()
            .filter_map(|row| match row[0] {
                Scalar::Integer(value) => Some(value),
                _ => None,
            })
            .collect();
        assert_eq!(axis, vec![2, 3, 7, 8]);
        // The selected rows keep the local minima and maxima: 9/1 in the first half, 9/0 in the second.
        let measures: Vec<i64> = result
            .rows
            .iter()
            .filter_map(|row| match row[1] {
                Scalar::Integer(value) => Some(value),
                _ => None,
            })
            .collect();
        assert_eq!(measures, vec![9, 1, 9, 0]);
    }

    #[test]
    fn sample_axis_tries_bin_counts_between_the_doubling_steps() {
        // Axis 0, 3, 5, 8 with measures 0, 1, 1, 2: one bin selects 2 rows, two bins 4, three bins 3
        // (the tied measures in the middle bin collapse to one row) and four bins 4. Only three bins
        // meets MinResolution = MaxResolution = 3, and three is not a power of two from Size = 1.
        let points = "UNION ( ROW ( \"X\", 0, \"Y\", 0 ), ROW ( \"X\", 3, \"Y\", 1 ), ROW ( \"X\", 5, \"Y\", 1 ), ROW ( \"X\", 8, \"Y\", 2 ) )";
        let result = table(&format!("SAMPLEAXISWITHLOCALMINMAX ( 1, {points}, [X], [Y], 3, \"NONE\", TRUE, 3 )"));
        assert_eq!(result.rows.len(), 3);
    }

    #[test]
    fn sample_axis_with_a_large_size_keeps_every_row() {
        let result = table(&format!("SAMPLEAXISWITHLOCALMINMAX ( 100, {POINTS}, [X], [Y], 1 )"));
        assert_eq!(result.rows.len(), 8);
    }

    #[test]
    fn sample_axis_validates_arguments() {
        assert!(error(&format!("SAMPLEAXISWITHLOCALMINMAX ( 0, {POINTS}, [X], [Y], 1 )")).contains("positive"));
        assert!(error(&format!("SAMPLEAXISWITHLOCALMINMAX ( 2, {POINTS}, [X], [Y], 0 )")).contains("MinResolution"));
        assert!(error(&format!("SAMPLEAXISWITHLOCALMINMAX ( 2, {POINTS}, [X], [Y], 5, [Y], \"ALPHABETICAL\", 1, 1 )")).contains("MaxResolution"));
    }

    #[test]
    fn sample_axis_keeps_column_origins_in_every_return_path() {
        const SUMMARY: &str = "SUMMARIZECOLUMNS ( Sales[Amount] )";
        let sampled = table(&format!("SAMPLEAXISWITHLOCALMINMAX ( 2, {SUMMARY}, Sales[Amount], 1, 1 )"));
        assert_eq!(sampled.column_origin(0), Some((0, 1)));
        let grouped = table(&format!("GROUPBY ( SAMPLEAXISWITHLOCALMINMAX ( 2, {SUMMARY}, Sales[Amount], 1, 1 ), Sales[Amount] )"));
        assert_eq!(names(&grouped), vec!["Amount"]);
        assert!(!grouped.rows.is_empty());

        let empty = table(&format!("SAMPLEAXISWITHLOCALMINMAX ( 2, FILTER ( {SUMMARY}, FALSE () ), Sales[Amount], 1, 1 )"));
        assert!(empty.rows.is_empty());
        assert_eq!(empty.column_origin(0), Some((0, 1)));
    }

    #[test]
    fn substitute_with_index_replaces_common_columns() {
        let right = "UNION ( ROW ( \"K\", 1 ), ROW ( \"K\", 2 ), ROW ( \"K\", 3 ) )";
        // The left rows are deliberately out of key order: the result keeps that order while the
        // index follows the sorted second table.
        let shuffled = "UNION ( ROW ( \"K\", 3, \"A\", \"c\" ), ROW ( \"K\", 1, \"A\", \"a\" ), ROW ( \"K\", 2, \"A\", \"b\" ) )";
        let result = table(&format!("SUBSTITUTEWITHINDEX ( {shuffled}, \"Idx\", {right}, [K], 1 )"));
        assert_eq!(names(&result), vec!["A", "Idx"]);
        assert_eq!(
            result.rows,
            vec![
                vec![Scalar::String("c".into()), Scalar::Integer(2)],
                vec![Scalar::String("a".into()), Scalar::Integer(0)],
                vec![Scalar::String("b".into()), Scalar::Integer(1)],
            ]
        );

        let descending = table(&format!("SUBSTITUTEWITHINDEX ( {shuffled}, \"Idx\", {right}, [K], 0 )"));
        assert_eq!(
            descending.rows,
            vec![
                vec![Scalar::String("c".into()), Scalar::Integer(0)],
                vec![Scalar::String("a".into()), Scalar::Integer(2)],
                vec![Scalar::String("b".into()), Scalar::Integer(1)],
            ]
        );

        // An omitted order flag sorts descending, the documented default.
        let default = table(&format!("SUBSTITUTEWITHINDEX ( {shuffled}, \"Idx\", {right}, [K] )"));
        assert_eq!(default.rows, descending.rows);
    }

    #[test]
    fn substitute_with_index_accepts_function_form_direction_flags() {
        // `TRUE()`/`FALSE()` are the function spellings of the 1/0 direction flags: they must not
        // be read as another sort expression that leaves the preceding key descending.
        let right = "UNION ( ROW ( \"K\", 1 ), ROW ( \"K\", 2 ), ROW ( \"K\", 3 ) )";
        let shuffled = "UNION ( ROW ( \"K\", 3, \"A\", \"c\" ), ROW ( \"K\", 1, \"A\", \"a\" ), ROW ( \"K\", 2, \"A\", \"b\" ) )";
        let numeric_ascending = table(&format!("SUBSTITUTEWITHINDEX ( {shuffled}, \"Idx\", {right}, [K], 1 )"));
        let call_ascending = table(&format!("SUBSTITUTEWITHINDEX ( {shuffled}, \"Idx\", {right}, [K], TRUE() )"));
        assert_eq!(call_ascending.rows, numeric_ascending.rows);
        let numeric_descending = table(&format!("SUBSTITUTEWITHINDEX ( {shuffled}, \"Idx\", {right}, [K], 0 )"));
        let call_descending = table(&format!("SUBSTITUTEWITHINDEX ( {shuffled}, \"Idx\", {right}, [K], FALSE() )"));
        assert_eq!(call_descending.rows, numeric_descending.rows);
    }

    #[test]
    fn substitute_with_index_keeps_origins_of_retained_columns() {
        const INPUT: &str = "SUMMARIZECOLUMNS ( Sales[Region], Sales[ProductKey] )";
        const INDEX: &str = "SUMMARIZECOLUMNS ( Sales[ProductKey] )";
        let substituted = table(&format!("SUBSTITUTEWITHINDEX ( {INPUT}, \"Idx\", {INDEX}, [ProductKey], 1 )"));
        assert_eq!(names(&substituted), vec!["Region", "Idx"]);
        assert_eq!(substituted.column_origin(0), Some((0, 0)));
        assert_eq!(substituted.column_origin(1), None);
        let grouped = table(&format!("GROUPBY ( SUBSTITUTEWITHINDEX ( {INPUT}, \"Idx\", {INDEX}, [ProductKey], 1 ), Sales[Region] )"));
        assert_eq!(names(&grouped), vec!["Region"]);
        assert_eq!(grouped.rows.len(), 3);
    }

    #[test]
    fn substitute_with_index_requires_common_columns() {
        let message = error("SUBSTITUTEWITHINDEX ( ROW ( \"K\", 1 ), \"Idx\", ROW ( \"J\", 2 ), [K], 1 )");
        assert!(message.contains("matching name"), "{message}");
    }

    #[test]
    fn natural_join_compares_effective_column_origins() {
        // VALUES keeps table lineage while SUMMARIZECOLUMNS records only a column origin; both name
        // the same model column, so the join key matches and the three regions survive.
        let joined = table("NATURALINNERJOIN ( VALUES ( Sales[Region] ), SUMMARIZECOLUMNS ( Sales[Region] ) )");
        assert_eq!(joined.rows.len(), 3);
        // A genuinely anonymous column is not the same key as a sourced one.
        let message = error("NATURALINNERJOIN ( ROW ( \"Region\", \"East\" ), SUMMARIZECOLUMNS ( Sales[Region] ) )");
        assert!(message.contains("natural join"), "{message}");
    }

    #[test]
    fn generate_series_currency_bounds_accept_an_explicit_integer_increment() {
        let mut model = model();
        model.tables.push(ModelTable {
            name: "Bounds".into(),
            columns: vec![
                ModelColumn { name: "Start".into(), data_type: Some("Currency".into()) },
                ModelColumn { name: "End".into(), data_type: Some("Currency".into()) },
            ],
            rows: vec![vec![Scalar::Currency(9_007_199_254_740_993), Scalar::Currency(9_007_199_254_740_992)]],
        });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = "ADDCOLUMNS ( Bounds, \"Omitted\", COUNTROWS ( GENERATESERIES ( Bounds[Start], Bounds[End] ) ), \
                      \"Explicit\", COUNTROWS ( GENERATESERIES ( Bounds[Start], Bounds[End], 1 ) ) )";
        let expr = parse_expression(source).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let result = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(result.rows[0][2], Scalar::Blank, "omitted increment keeps the descending bounds empty");
        assert_eq!(result.rows[0][3], Scalar::Blank, "explicit 1 is the same Currency step");
    }

    #[test]
    fn sample_axis_resolves_qualified_columns_by_origin() {
        let mut model = model();
        model.tables.push(ModelTable {
            name: "Twin".into(),
            columns: vec![ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) }],
            rows: vec![vec![Scalar::Integer(1)]],
        });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parse");
            let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
            evaluator.evaluate_table(&bound).map_err(|error| error.message)
        };
        // Both tables expose `Amount`, but the axis argument names Sales[Amount] on Twin.
        let message = run("SAMPLEAXISWITHLOCALMINMAX ( 2, Twin, Sales[Amount], 1, 1 )").expect_err("qualified column from the wrong table");
        assert!(message.contains("not part of the table"), "{message}");
        // The dynamic-series slot is a column argument, so a wrong table there reports the column
        // error instead of becoming an option.
        let message = run("SAMPLEAXISWITHLOCALMINMAX ( 2, Twin, Twin[Amount], 1, 1, Sales[Amount] )")
            .expect_err("qualified dynamic-series column from the wrong table");
        assert!(message.contains("not part of the table"), "{message}");
    }

    #[test]
    fn substitute_with_index_ignores_an_incompatible_common_name() {
        // ProductKey has the same origin on both sides; the computed `Region` on the right does
        // not join, but SUBSTITUTEWITHINDEX ignores that pair instead of rejecting the call.
        let result = table(
            "SUBSTITUTEWITHINDEX ( SUMMARIZECOLUMNS ( Sales[ProductKey], Sales[Region] ), \"Idx\", \
             SUMMARIZECOLUMNS ( Sales[ProductKey], \"Region\", \"ignored\" ), [ProductKey], 1 )",
        );
        assert_eq!(names(&result), vec!["Region".to_string(), "Idx".to_string()]);
        assert_eq!(result.rows.len(), 3);
        let mut indices: Vec<i64> = result
            .rows
            .iter()
            .filter_map(|row| match row.get(1) {
                Some(Scalar::Integer(value)) => Some(*value),
                _ => None,
            })
            .collect();
        indices.sort_unstable();
        assert_eq!(indices, vec![0, 1, 2]);
    }

    #[test]
    fn generate_rejects_an_output_payload_over_the_byte_ceiling() {
        let mut model = model();
        model.tables.push(ModelTable {
            name: "Big".into(),
            columns: vec![ModelColumn { name: "Payload".into(), data_type: Some("String".into()) }],
            rows: vec![vec![Scalar::String("x".repeat(1024 * 1024))]],
        });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("GENERATE(Big, GENERATESERIES(1, 257))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("payload ceiling");
        assert!(error.to_string().contains("too large"), "{error}");
    }

    #[test]
    fn generate_checks_the_payload_budget_before_retaining_right_tables() {
        // The right table's fresh 1 MiB string is charged as it is evaluated, so the byte ceiling
        // stops the loop before a later per-row error is reached (`Idx > 258`).
        let mut model = model();
        model.tables.push(ModelTable {
            name: "Many".into(),
            columns: vec![ModelColumn { name: "Idx".into(), data_type: Some("Int64".into()) }],
            rows: (1..=270).map(|index| vec![Scalar::Integer(index)]).collect(),
        });
        model.tables.push(ModelTable {
            name: "Big".into(),
            columns: vec![ModelColumn { name: "Payload".into(), data_type: Some("String".into()) }],
            rows: vec![vec![Scalar::String("x".repeat(1024 * 1024))]],
        });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = "GENERATE(Many, SELECTCOLUMNS(Big, \"Payload\", IF(Many[Idx] > 258, ERROR(\"late\"), Big[Payload])))";
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("payload ceiling");
        assert!(error.to_string().contains("too large"), "{error}");
    }

    #[test]
    fn substitute_with_index_column_type_is_row_order_independent() {
        let forward =
            table("SUBSTITUTEWITHINDEX(UNION(ROW(\"K\", 1, \"V\", 1), ROW(\"K\", 2, \"V\", \"x\")), \"Idx\", ROW(\"K\", 1, \"V\", 1), [K])");
        let reverse =
            table("SUBSTITUTEWITHINDEX(UNION(ROW(\"K\", 2, \"V\", \"x\"), ROW(\"K\", 1, \"V\", 1)), \"Idx\", ROW(\"K\", 1, \"V\", 1), [K])");
        assert_eq!(names(&forward), vec!["V".to_string(), "Idx".to_string()]);
        assert_eq!(names(&forward), names(&reverse));
        assert_eq!(forward.rows, vec![vec![Scalar::Integer(1), Scalar::Integer(0)]]);
        assert_eq!(forward.rows, reverse.rows);
    }

    #[test]
    fn substitute_with_index_ignores_a_different_type_column() {
        let result = table("SUBSTITUTEWITHINDEX(ROW(\"K\", 1, \"V\", 5), \"Idx\", ROW(\"K\", 1, \"V\", \"ignored\"), [K])");
        assert_eq!(names(&result), vec!["V".to_string(), "Idx".to_string()]);
        assert_eq!(result.rows, vec![vec![Scalar::Integer(5), Scalar::Integer(0)]]);
    }

    #[test]
    fn sample_axis_skips_binning_below_size() {
        let points = "UNION ( ROW(\"X\", 1, \"Y\", 1), ROW(\"X\", 1, \"Y\", 2), ROW(\"X\", 1, \"Y\", 3) )";
        let result = table(&format!("SAMPLEAXISWITHLOCALMINMAX ( 10, {points}, [X], [Y], 1 )"));
        assert_eq!(result.rows.len(), 3);
    }

    #[test]
    fn generate_keeps_the_right_schema_when_the_left_table_is_empty() {
        let result = table("GENERATE(FILTER(Sales, FALSE()), ROW(\"Tag\", Sales[Region]))");
        assert_eq!(names(&result), vec!["Region", "Amount", "ProductKey", "Tag"]);
        assert!(result.rows.is_empty());
        let all = table("GENERATEALL(FILTER(Sales, FALSE()), ROW(\"Tag\", Sales[Region]))");
        assert_eq!(names(&all), vec!["Region", "Amount", "ProductKey", "Tag"]);
    }

    #[test]
    fn generate_drops_empty_right_schemas_and_keeps_one_schema() {
        let mut model = model();
        let columns: Vec<ModelColumn> = (0..1000).map(|index| ModelColumn { name: format!("C{index}"), data_type: Some("Double".into()) }).collect();
        model.tables.push(ModelTable { name: "Wide".into(), columns, rows: Vec::new() });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("GENERATE(GENERATESERIES(1, 5000), FILTER(Wide, FALSE()))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let result = evaluator.evaluate_table(&bound).expect("empty schema");
        assert!(result.rows.is_empty());
        assert_eq!(result.columns.len(), 1001);
    }

    /// A model whose `Left` and `Right` tables both carry a NaN key, so the join key is a NaN.
    /// The two tables share the key column through a relationship, so `K` is one join key.
    fn nan_key_model() -> DataModel {
        let mut model = model();
        model.tables.push(ModelTable {
            name: "Left".into(),
            columns: vec![
                ModelColumn { name: "K".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "A".into(), data_type: Some("String".into()) },
            ],
            rows: vec![vec![Scalar::Decimal(f64::NAN), Scalar::String("a".into())]],
        });
        model.tables.push(ModelTable {
            name: "Right".into(),
            columns: vec![
                ModelColumn { name: "K".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "B".into(), data_type: Some("String".into()) },
            ],
            rows: vec![vec![Scalar::Decimal(f64::NAN), Scalar::String("b".into())]],
        });
        model.relationships.push(Relationship {
            from_table: "Left".into(),
            from_column: "K".into(),
            to_table: "Right".into(),
            to_column: "K".into(),
            bidirectional: false,
            inactive: false,
        });
        model.parse_formulas().expect("model parses");
        model
    }

    fn table_in(model: &DataModel, src: &str) -> Result<TableValue, String> {
        let evaluator = Evaluator::new(model).map_err(|error| error.to_string())?;
        let expr = parse_expression(src).map_err(|error| error.to_string())?;
        let bound = Binder::new(model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate_table(&bound).map_err(|error| error.message)
    }

    #[test]
    fn a_nan_key_never_joins_a_natural_join() {
        // A NaN key has no ordering and never joins, so a left row carrying the same NaN bits stays
        // unmatched: the inner join drops it and the left outer join keeps it with blanks.
        let model = nan_key_model();
        let inner = table_in(&model, "NATURALINNERJOIN(Left, Right)").expect("inner join");
        assert!(inner.rows.is_empty(), "the NaN key must not match: {:?}", inner.rows);
        let outer = table_in(&model, "NATURALLEFTOUTERJOIN(Left, Right)").expect("left outer join");
        assert_eq!(outer.rows.len(), 1, "the unmatched left row is kept: {:?}", outer.rows);
        assert_eq!(outer.rows[0][2], Scalar::Blank, "the unmatched right columns are blank: {:?}", outer.rows);
    }

    #[test]
    fn a_nan_key_receives_no_substitute_with_index_position() {
        // The NaN key is not in the index table's position map, so the row that carries it gets no
        // index and is left out of the result.
        let model = nan_key_model();
        let result = table_in(&model, "SUBSTITUTEWITHINDEX(Right, \"Idx\", Right, Right[K])").expect("substitute with index");
        assert!(result.rows.is_empty(), "the NaN key gets no index: {:?}", result.rows);
    }
    #[test]
    fn substitute_with_index_accepts_keyword_directions() {
        let right = "UNION ( ROW ( \"K\", 1 ), ROW ( \"K\", 2 ), ROW ( \"K\", 3 ) )";
        let shuffled = "UNION ( ROW ( \"K\", 3, \"A\", \"c\" ), ROW ( \"K\", 1, \"A\", \"a\" ), ROW ( \"K\", 2, \"A\", \"b\" ) )";
        let asc = table(&format!("SUBSTITUTEWITHINDEX ( {shuffled}, \"Idx\", {right}, [K], ASC )"));
        let numeric = table(&format!("SUBSTITUTEWITHINDEX ( {shuffled}, \"Idx\", {right}, [K], 1 )"));
        assert_eq!(asc.rows, numeric.rows);
        let desc = table(&format!("SUBSTITUTEWITHINDEX ( {shuffled}, \"Idx\", {right}, [K], DESC )"));
        let default = table(&format!("SUBSTITUTEWITHINDEX ( {shuffled}, \"Idx\", {right}, [K] )"));
        assert_eq!(desc.rows, default.rows);
    }
}
