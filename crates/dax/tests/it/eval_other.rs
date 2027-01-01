//! Integration tests for the "Other" DAX functions implemented in `eval/other.rs`.

mod inner {
    use gridcraft_dax::model::{DataModel, ModelColumn, ModelTable};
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
                        ModelColumn { name: "Quantity".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Radius".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![
                        vec![
                            Scalar::String("East".into()),
                            Scalar::Integer(10),
                            Scalar::Integer(5),
                            Scalar::Integer(0),
                            Scalar::Integer(0),
                            Scalar::Integer(1),
                        ],
                        vec![
                            Scalar::String("West".into()),
                            Scalar::Integer(30),
                            Scalar::Integer(2),
                            Scalar::Integer(0),
                            Scalar::Integer(0),
                            Scalar::Integer(2),
                        ],
                        vec![
                            Scalar::String("East".into()),
                            Scalar::Integer(20),
                            Scalar::Integer(8),
                            Scalar::Integer(1),
                            Scalar::Integer(1),
                            Scalar::Integer(3),
                        ],
                        vec![
                            Scalar::String("North".into()),
                            Scalar::Integer(40),
                            Scalar::Integer(1),
                            Scalar::Integer(2),
                            Scalar::Integer(2),
                            Scalar::Integer(4),
                        ],
                        vec![
                            Scalar::String("South".into()),
                            Scalar::Integer(20),
                            Scalar::Integer(4),
                            Scalar::Decimal(0.5),
                            Scalar::Decimal(0.5),
                            Scalar::Integer(5),
                        ],
                    ],
                },
                ModelTable {
                    name: "Points".into(),
                    columns: vec![ModelColumn { name: "Value".into(), data_type: Some("Double".into()) }],
                    rows: vec![vec![Scalar::Integer(-5)], vec![Scalar::Blank], vec![Scalar::Integer(1)]],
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

    fn scalar(src: &str) -> Scalar {
        match eval(src) {
            Ok(value) => value,
            Err(error) => panic!("{src} failed: {error}"),
        }
    }

    fn eval_table(src: &str) -> Result<TableValue, String> {
        let model = model();
        let evaluator = Evaluator::new(&model).map_err(|error| error.to_string())?;
        let expr = parse_expression(src).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate_table(&bound).map_err(|error| error.to_string())
    }

    #[test]
    fn bit_shifts_truncate_currency_without_f64_rounding() {
        // The Currency payload is the integer value * 10_000; beyond 2^53 converting to f64 first
        // rounds up, so the exact integer division is what keeps truncation toward zero.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Money".into(),
                columns: vec![ModelColumn { name: "Value".into(), data_type: Some("Currency".into()) }],
                rows: vec![vec![Scalar::Currency(10_995_116_277_769_999)], vec![Scalar::Currency(-10_995_116_277_769_999)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).expect("evaluates")
        };
        assert_eq!(run("BITLSHIFT(MAXX(Money, Money[Value]), 0)"), Scalar::Integer(1_099_511_627_776));
        assert_eq!(run("BITRSHIFT(MAXX(Money, Money[Value]), 0)"), Scalar::Integer(1_099_511_627_776));
        assert_eq!(run("BITLSHIFT(MINX(Money, Money[Value]), 0)"), Scalar::Integer(-1_099_511_627_776));
    }

    #[test]
    fn rownumber_extends_tied_order_keys_with_distinguishing_columns() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                // Relation order is (2,10) then (1,10): the tied Amount leaves them to the
                // documented extension by Id, which puts (1,10) first.
                rows: vec![vec![Scalar::Integer(2), Scalar::Integer(10)], vec![Scalar::Integer(1), Scalar::Integer(10)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(T, \"N\", ROWNUMBER(T, ORDERBY(T[Amount])))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        let numbers: Vec<Scalar> = table.rows.iter().map(|row| row[2].clone()).collect();
        assert_eq!(numbers, vec![Scalar::Integer(2), Scalar::Integer(1)]);
        // A derived relation column distinguishes rows the model identity cannot: `CROSSJOIN(T, {2,1})`
        // keeps T's model origin and adds a derived `Value`, so ROWNUMBER resolves the current row
        // through the derived value instead of reporting an ambiguity.
        {
            let cross = DataModel {
                tables: vec![ModelTable {
                    name: "T".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)]],
                }],
                relationships: Vec::new(),
                measures: Vec::new(),
            };
            let evaluator = Evaluator::new(&cross).expect("evaluator");
            let expr =
                parse_expression("ADDCOLUMNS(CROSSJOIN(T, {2, 1}), \"N\", ROWNUMBER(CROSSJOIN(T, {2, 1}), ORDERBY([Value])))").expect("parses");
            let bound = Binder::new(&cross).bind_expression(&expr).expect("binds");
            let crossed = evaluator.evaluate_table(&bound).expect("evaluates");
            let index = crossed.column_index("N").expect("N column");
            assert_eq!(crossed.rows.iter().map(|row| row[index].clone()).collect::<Vec<_>>(), vec![Scalar::Integer(2), Scalar::Integer(1)]);
        }
        // An expression key that ties gets the same distinguishing-column extension as a direct
        // column key: `Amount + 0` is [10, 10], so Id breaks the tie and numbers (1,10) first.
        let expr = parse_expression("ADDCOLUMNS(T, \"N\", ROWNUMBER(T, ORDERBY(T[Amount] + 0)))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        let numbers: Vec<Scalar> = table.rows.iter().map(|row| row[2].clone()).collect();
        assert_eq!(numbers, vec![Scalar::Integer(2), Scalar::Integer(1)]);
        // A matching RANK keeps its ties: both 10-point rows share the rank, distinct numbers.
        let expr = parse_expression("ADDCOLUMNS(T, \"R\", RANK(SKIP, T, ORDERBY(T[Amount])))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        let ranks: Vec<Scalar> = table.rows.iter().map(|row| row[2].clone()).collect();
        assert_eq!(ranks, vec![Scalar::Integer(1), Scalar::Integer(1)]);
    }

    #[test]
    fn rownumber_evaluates_an_expression_orderby_key_once() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: (1..=2000i64).map(|id| vec![Scalar::Integer(id), Scalar::Integer(1)]).collect(),
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SUMX(FILTER(T, T[Id] = 1), ROWNUMBER(T, ORDERBY(RUNNINGSUM(T[Amount]))))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let value = evaluator.evaluate(&bound).expect("one evaluation pass stays within the visual budget");
        assert_eq!(value.to_number(), Some(1.0), "Id=1 numbers first: {value:?}");
    }

    #[test]
    fn rownumber_expression_key_extension_leaves_an_already_unique_expression_unchanged() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(2), Scalar::Integer(10)], vec![Scalar::Integer(1), Scalar::Integer(20)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(T, \"N\", ROWNUMBER(T, ORDERBY(T[Amount] + 0)))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        let numbers: Vec<Scalar> = table.rows.iter().map(|row| row[2].clone()).collect();
        assert_eq!(numbers, vec![Scalar::Integer(1), Scalar::Integer(2)]);
    }

    #[test]
    fn rank_constant_ordering_key_does_not_widen_the_inferred_relation() {
        let plain = scalar("SUMX(Sales, RANK(SKIP, ORDERBY(Sales[Amount])))");
        let with_constant = scalar("SUMX(Sales, RANK(SKIP, ORDERBY(Sales[Amount], SIN(0))))");
        assert_eq!(with_constant, plain);
        // The inferred relation is the distinct Amount values (10, 20, 30, 40) ascending, so the
        // five rows rank 1, 3, 2, 4, 2: a widened relation over the five raw rows would sum to 15.
        assert_eq!(plain, Scalar::Decimal(12.0));
    }

    #[test]
    fn rank_row_frame_columns_take_precedence_over_singleton_filters() {
        // The outer Amount=10 filter is not part of the current-row identity: the ADDCOLUMNS
        // frame already carries each row's own Amount, and MATCHBY names Quantity. Adding the
        // filter for a frame column leaves four rows unmatched instead of ranking all five.
        let ranks = eval_table(
            "CALCULATETABLE(ADDCOLUMNS(ALL(Sales), \"R\", RANK(SKIP, ALL(Sales), ORDERBY(Sales[Amount]), MATCHBY(Sales[Quantity]))), Sales[Amount] = 10)",
        )
        .expect("rank");
        assert_eq!(
            ranks.rows.iter().map(|row| row[6].clone()).collect::<Vec<_>>(),
            vec![Scalar::Integer(1), Scalar::Integer(4), Scalar::Integer(2), Scalar::Integer(5), Scalar::Integer(2)]
        );
        let numbers = eval_table(
            "CALCULATETABLE(ADDCOLUMNS(ALL(Sales), \"N\", ROWNUMBER(ALL(Sales), ORDERBY(Sales[Amount]), MATCHBY(Sales[Quantity]))), Sales[Amount] = 10)",
        )
        .expect("rownumber");
        assert_eq!(
            numbers.rows.iter().map(|row| row[6].clone()).collect::<Vec<_>>(),
            vec![Scalar::Integer(1), Scalar::Integer(4), Scalar::Integer(2), Scalar::Integer(5), Scalar::Integer(3)]
        );
    }

    #[test]
    fn non_column_orderby_keys_get_relation_tie_breakers() {
        // `ORDERBY(T[Seq] + 0)` ties on Seq; with the full relation column tie-breakers appended
        // after the expression key, OFFSET returns Id=20 for either input row order.
        let run = |rows: Vec<Vec<Scalar>>| -> Option<f64> {
            let mut model = DataModel {
                tables: vec![ModelTable {
                    name: "T".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Seq".into(), data_type: Some("Int64".into()) },
                    ],
                    rows,
                }],
                relationships: Vec::new(),
                measures: Vec::new(),
            };
            model.parse_formulas().expect("model parses");
            let evaluator = Evaluator::new(&model).expect("evaluator");
            let expr = parse_expression("CALCULATE(SUMX(OFFSET(1, ALL(T), ORDERBY(T[Seq] + 0)), T[Id]), T[Id] = 10)").expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).expect("evaluates").to_number()
        };
        let forward = vec![
            vec![Scalar::Integer(10), Scalar::Integer(1)],
            vec![Scalar::Integer(20), Scalar::Integer(1)],
            vec![Scalar::Integer(30), Scalar::Integer(2)],
        ];
        let reversed = vec![
            vec![Scalar::Integer(20), Scalar::Integer(1)],
            vec![Scalar::Integer(10), Scalar::Integer(1)],
            vec![Scalar::Integer(30), Scalar::Integer(2)],
        ];
        assert_eq!(run(forward), Some(20.0));
        assert_eq!(run(reversed), Some(20.0));
    }

    #[test]
    fn expression_orderby_with_partitionby_uses_partition_identity() {
        // Rows from different partitions share their non-partition values: uniqueness must include
        // the partition key, while duplicate rows within one partition still fail.
        let run = |rows: Vec<Vec<Scalar>>| -> Result<usize, String> {
            let mut model = DataModel {
                tables: vec![ModelTable {
                    name: "T".into(),
                    columns: vec![
                        ModelColumn { name: "P".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Seq".into(), data_type: Some("Int64".into()) },
                    ],
                    rows,
                }],
                relationships: Vec::new(),
                measures: Vec::new(),
            };
            model.parse_formulas().expect("model parses");
            let evaluator = Evaluator::new(&model).expect("evaluator");
            let expr = parse_expression("INDEX(1, T, ORDERBY(T[Seq] + 0), PARTITIONBY(T[P]))").expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).map(|table| table.rows.len()).map_err(|error| error.to_string())
        };
        assert_eq!(run(vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(1)]]), Ok(2));
        let duplicate = run(vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(1), Scalar::Integer(1)]]);
        assert!(duplicate.is_err(), "duplicate rows in one partition must remain an error: {duplicate:?}");
    }

    #[test]
    fn rank_identity_falls_back_to_singleton_filters_for_columns_missing_from_frames() {
        // The ADDCOLUMNS frame pins A[Id] only; the outer B[Code]="x" filter pins the other
        // relation column, so each row identifies one cross-join row. Without the filter fallback
        // both B values match and the differing ordering keys are ambiguous.
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Code".into(), data_type: Some("String".into()) }],
                    rows: vec![vec![Scalar::String("x".into())], vec![Scalar::String("y".into())]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr =
            parse_expression("CALCULATETABLE(ADDCOLUMNS(A, \"R\", RANK(SKIP, CROSSJOIN(ALL(A), ALL(B)), ORDERBY(A[Id], B[Code]))), B[Code] = \"x\")")
                .expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        // The full cross join ordered by Id then Code ranks (1,x)=1, (1,y)=2, (2,x)=3, (2,y)=4.
        assert_eq!(table.rows.iter().map(|row| row[1].clone()).collect::<Vec<_>>(), vec![Scalar::Integer(1), Scalar::Integer(3)]);
    }

    #[test]
    fn rank_accepts_a_summarized_relation_across_model_origins() {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Code".into(), data_type: Some("String".into()) }],
                    rows: vec![vec![Scalar::String("x".into())]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).expect("evaluates")
        };
        // The relation argument clears the row's transitioned filters so it spans both model
        // origins; the current row still resolves through the ADDCOLUMNS frame's per-column origin.
        let rank = run("ADDCOLUMNS(SUMMARIZECOLUMNS(A[Id], B[Code]), \"R\", RANK(SKIP, \
            CALCULATETABLE(SUMMARIZECOLUMNS(A[Id], B[Code]), REMOVEFILTERS(A[Id], B[Code])), ORDERBY(A[Id]), MATCHBY(A[Id])))");
        assert_eq!(rank.rows.iter().map(|row| row[2].clone()).collect::<Vec<_>>(), vec![Scalar::Integer(1), Scalar::Integer(2)]);
        let number = run("ADDCOLUMNS(SUMMARIZECOLUMNS(A[Id], B[Code]), \"N\", ROWNUMBER(\
            CALCULATETABLE(SUMMARIZECOLUMNS(A[Id], B[Code]), REMOVEFILTERS(A[Id], B[Code])), ORDERBY(A[Id]), MATCHBY(A[Id])))");
        assert_eq!(number.rows.iter().map(|row| row[2].clone()).collect::<Vec<_>>(), vec![Scalar::Integer(1), Scalar::Integer(2)]);
    }

    #[test]
    fn bit_shifts_follow_two_complement_semantics() {
        assert_eq!(scalar("BITLSHIFT(4, 2)"), Scalar::Integer(16));
        assert_eq!(scalar("BITLSHIFT(128, -1)"), Scalar::Integer(64));
        assert_eq!(scalar("BITLSHIFT(1, 63)"), Scalar::Integer(i64::MIN));
        assert_eq!(scalar("BITLSHIFT(1, 64)"), Scalar::Integer(0));
        // Shift amounts are truncated to integers, like the engine's integer expressions.
        assert_eq!(scalar("BITLSHIFT(1.9, 2.9)"), Scalar::Integer(4));
        // A whole number beyond f64's exact range keeps its low bit: the operand is read as an
        // integer instead of through `f64`, which would return ...992.
        assert_eq!(scalar("BITLSHIFT(9007199254740993, 0)"), Scalar::Integer(9_007_199_254_740_993));

        assert_eq!(scalar("BITRSHIFT(8, 2)"), Scalar::Integer(2));
        assert_eq!(scalar("BITRSHIFT(4, -2)"), Scalar::Integer(16));
        // Right shift is arithmetic: the sign bit is replicated.
        assert_eq!(scalar("BITRSHIFT(-8, 1)"), Scalar::Integer(-4));
        assert_eq!(scalar("BITRSHIFT(-1, 64)"), Scalar::Integer(-1));

        assert!(eval("BITLSHIFT(\"many\", 1)").is_err());
        assert!(eval("BITRSHIFT(1e300, 1)").is_err());
    }

    #[test]
    fn earlier_reads_the_outer_row_context() {
        // Amounts [10, 30, 20, 40, 20], quantities [5, 2, 8, 1, 4]. For every outer row the inner
        // iterator sums the quantities of rows with an amount greater than or equal to the outer one:
        // 20 + 3 + 15 + 1 + 15 = 54.
        assert_eq!(scalar("SUMX(Sales, SUMX(FILTER(Sales, Sales[Amount] >= EARLIER(Sales[Amount])), Sales[Quantity]))"), Scalar::Decimal(54.0));
        // The explicit level 1 matches the default.
        assert_eq!(scalar("SUMX(Sales, SUMX(FILTER(Sales, Sales[Amount] >= EARLIER(Sales[Amount], 1)), Sales[Quantity]))"), Scalar::Decimal(54.0));
        // Every outer row repeats its amount for each of the 5 inner rows: 5 * (10+30+20+40+20).
        assert_eq!(scalar("SUMX(Sales, SUMX(Sales, EARLIEST(Sales[Amount])))"), Scalar::Decimal(600.0));
    }

    #[test]
    fn earlier_levels_count_table_scans() {
        // The two scans hold different rows, so the level decides the value: level 2 reads the outer
        // East row's quantity (5 or 8) and level 1 the middle West row's (2). With the same rows in
        // both scans an implementation that always reads level 1 would still pass.
        // Three scans: East (quantities 5, 8), West (2) and the whole table (5 rows). Level 2 reads
        // the East row, level 1 the West row, so the totals are 10 * (5 + 8) and 10 * 2.
        let east = "FILTER(Sales, Sales[Region] = \"East\")";
        let west = "FILTER(Sales, Sales[Region] = \"West\")";
        assert_eq!(scalar(&format!("SUMX({east}, SUMX({west}, SUMX(Sales, EARLIER(Sales[Quantity], 2))))")), Scalar::Decimal(65.0));
        assert_eq!(scalar(&format!("SUMX({east}, SUMX({west}, SUMX(Sales, EARLIER(Sales[Quantity], 1))))")), Scalar::Decimal(20.0));
    }

    #[test]
    fn earlier_requires_an_outer_row_context() {
        assert!(eval("SUMX(Sales, EARLIER(Sales[Amount]))").is_err());
        assert!(eval("SUMX(Sales, EARLIEST(Sales[Amount]))").is_err());
        assert!(eval("SUMX(Sales, EARLIER(Sales[Amount], 0))").is_err());
        assert!(eval("SUMX(Sales, EARLIER(Sales[Amount], 2))").is_err());
        // Outside any row context there is no frame at all.
        assert!(eval("EARLIER(Sales[Amount])").is_err());
    }

    #[test]
    fn external_measure_reports_the_missing_remote_model() {
        // Without a remote model connection the value cannot be produced; a BLANK would present
        // missing remote data as a genuine result.
        for source in ["EXTERNALMEASURE(\"Remote Sales\", \"DOUBLE\", \"RemoteModel\")", "EXTERNALMEASURE(\"Remote Sales\")"] {
            let error = eval(source).expect_err("no remote model connection");
            assert!(error.contains("remote model"), "{source}: {error}");
        }
        // No hierarchy/visual-level model exists, so the evaluator cannot answer the question:
        // it says so instead of reporting that the column is not at the level.
        for source in ["ISATLEVEL(Sales[Amount])", "ISATLEVEL([Region])"] {
            let error = eval(source).expect_err("the visual level is unknown");
            assert!(error.contains("visual level"), "{source}: {error}");
        }
    }

    fn fnv(seed: &mut u64, bytes: &[u8]) {
        for byte in bytes {
            *seed ^= u64::from(*byte);
            *seed = seed.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    /// Independent FNV-1a computation of the documented `HASH` encoding for one string argument.
    fn expected_hash(text: &str) -> i64 {
        let mut state = 0xcbf2_9ce4_8422_2325u64;
        fnv(&mut state, &[6]);
        fnv(&mut state, &(text.len() as u64).to_le_bytes());
        fnv(&mut state, text.as_bytes());
        fnv(&mut state, &[0xff]);
        state as i64
    }

    #[test]
    fn hash_is_stable_and_type_aware() {
        assert_eq!(scalar("HASH(\"abc\")"), Scalar::Integer(expected_hash("abc")));
        assert_eq!(scalar("HASH(\"abc\")"), scalar("HASH(\"abc\")"));
        assert_ne!(scalar("HASH(\"abc\")"), scalar("HASH(\"abd\")"));
        // Argument boundaries matter.
        assert_ne!(scalar("HASH(\"ab\", \"c\")"), scalar("HASH(\"a\", \"bc\")"));
        // A blank and an empty string are different values in the DAX type system.
        assert_ne!(scalar("HASH(BLANK())"), scalar("HASH(\"\")"));
        assert!(scalar("HASH(1)").to_number().is_some());
    }

    #[test]
    fn keyword_match_is_case_insensitive_and_wildcard_aware() {
        assert_eq!(scalar("KEYWORDMATCH(\"bike\", \"Mountain Bike\")"), Scalar::Boolean(true));
        assert_eq!(scalar("KEYWORDMATCH(\"BIKE\", \"mountain BIKE\")"), Scalar::Boolean(true));
        assert_eq!(scalar("KEYWORDMATCH(\"mountain*\", \"Mountain Bike\")"), Scalar::Boolean(true));
        assert_eq!(scalar("KEYWORDMATCH(\"b?ke\", \"Mountain Bike\")"), Scalar::Boolean(true));
        assert_eq!(scalar("KEYWORDMATCH(\"car\", \"Mountain Bike\")"), Scalar::Boolean(false));
        assert_eq!(scalar("KEYWORDMATCH(\"\", \"Mountain Bike\")"), Scalar::Boolean(false));
        assert_eq!(scalar("KEYWORDMATCH(\"bike\", \"\")"), Scalar::Boolean(false));
        // A literal `*` in the text does not swallow a pattern wildcard.
        assert_eq!(scalar("KEYWORDMATCH(\"b\", \"*ab\")"), Scalar::Boolean(true));
        assert_eq!(scalar("KEYWORDMATCH(\"a*c\", \"a*bc\")"), Scalar::Boolean(true));
        assert_eq!(scalar("KEYWORDMATCH(\"a?c\", \"a*c\")"), Scalar::Boolean(true));
    }

    #[test]
    fn keyword_match_bounds_retry_work() {
        // Literal patterns take the bounded substring fast path even at ten-thousand characters.
        assert_eq!(scalar("KEYWORDMATCH(REPT(\"a\", 10000) & \"b\", REPT(\"a\", 20000))"), Scalar::Boolean(false));
        assert_eq!(scalar("KEYWORDMATCH(REPT(\"a\", 10000) & \"b\", REPT(\"a\", 20000) & \"b\")"), Scalar::Boolean(true));
        // Wildcard patterns still charge the bounded DP matcher and report budget exhaustion.
        assert!(eval("KEYWORDMATCH(REPT(\"a\", 10000) & \"*b\", REPT(\"a\", 20000))").is_err());
        let message = eval("KEYWORDMATCH(REPT(\"a\", 10000) & \"*b\", REPT(\"a\", 20000) & \"b\")").expect_err("budget exhaustion");
        assert!(message.contains("budget"), "{message}");
        assert_eq!(scalar("KEYWORDMATCH(\"bike\", \"Mountain Bike\")"), Scalar::Boolean(true));
    }

    #[test]
    fn rownumber_numbers_rows_in_order() {
        // Amount order: 10, 20, 20, 30, 40. Row numbers preserve the relation's row order for ties:
        // [1, 4, 2, 5, 3] sums to 15.
        assert_eq!(scalar("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount])))"), Scalar::Decimal(15.0));
        assert_eq!(scalar("MAXX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount])))"), Scalar::Integer(5));
        assert_eq!(scalar("MINX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount])))"), Scalar::Integer(1));
        // The tied Amount=20 rows must be numbered by their own row, so a unique secondary key pins
        // the mapping: Quantity 5, 8, 2, 1, 4 orders within the fixture as 10 -> 1, 20/4 -> 2,
        // 20/8 -> 3, 30 -> 4, 40 -> 5. A sum cannot see the two tied rows swapping numbers.
        let numbered = eval_table("ADDCOLUMNS(Sales, \"N\", ROWNUMBER(Sales, ORDERBY(Sales[Amount], Sales[Quantity])))").expect("row numbers");
        assert_eq!(
            numbered.column(numbered.column_index("N").expect("number column")),
            vec![Scalar::Integer(1), Scalar::Integer(4), Scalar::Integer(3), Scalar::Integer(5), Scalar::Integer(2)],
            "each row keeps its own number: East 10 -> 1, West 30 -> 4, East 20/8 -> 3, North 40 -> 5, South 20/4 -> 2"
        );
        // Descending order reverses the numbering: [5, 2, 3, 1, 4], so the weighted sum is
        // 10*5 + 30*2 + 20*3 + 40*1 + 20*4 = 290.
        assert_eq!(scalar("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount], DESC)) * Sales[Amount])"), Scalar::Decimal(290.0));
        // The documented `0`/`1` direction spellings sort descending and ascending instead of
        // becoming an extra constant sort key.
        assert_eq!(scalar("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount], 0)) * Sales[Amount])"), Scalar::Decimal(290.0));
        assert_eq!(scalar("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount], 1)) * Sales[Amount])"), Scalar::Decimal(430.0));
    }

    #[test]
    fn function_form_boolean_directions_sort_the_preceding_key() {
        // `FALSE()`/`TRUE()` bind as calls, not literals: the direction must still apply to the
        // preceding key instead of becoming a constant sort key.
        let descending = scalar("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount], FALSE())) * Sales[Amount])");
        assert_eq!(descending, Scalar::Decimal(290.0));
        assert_eq!(descending, scalar("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount], DESC)) * Sales[Amount])"));
        let ascending = scalar("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount], TRUE())) * Sales[Amount])");
        assert_eq!(ascending, scalar("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount], 1)) * Sales[Amount])"));
        assert_eq!(
            scalar("SUMX(Sales, RANK(SKIP, Sales, ORDERBY(Sales[Amount], FALSE())) * Sales[Amount])"),
            Scalar::Decimal(270.0),
            "FALSE() ranks descending"
        );
        assert_eq!(
            scalar("SUMX(Sales, RANK(SKIP, Sales, ORDERBY(Sales[Amount], TRUE())) * Sales[Amount])"),
            Scalar::Decimal(410.0),
            "TRUE() ranks ascending"
        );
    }

    #[test]
    fn rank_and_rownumber_identify_constructor_relation_rows() {
        // A constructor relation has no model lineage: the current row is identified by the
        // relation's own `[Value]` column, so each row ranks by the value it carries (2 + 1).
        assert_eq!(scalar("SUMX({2,1}, RANK(SKIP, {2,1}, ORDERBY([Value])))"), Scalar::Decimal(3.0));
        assert_eq!(scalar("SUMX({2,1}, ROWNUMBER({2,1}, ORDERBY([Value])))"), Scalar::Decimal(3.0));
        // Without a current row that matches, the rank is blank rather than an error.
        assert_eq!(eval("RANK(SKIP, {2,1}, ORDERBY([Value]))"), Ok(Scalar::Blank));
    }

    #[test]
    fn match_by_narrows_a_constructor_relation_identity() {
        // A constructor relation has no model lineage: `MATCHBY` names the identity columns by
        // name, so the differing `Amount` must not turn the matching `Id` into a blank rank.
        let ranked = eval_table(
            "ADDCOLUMNS(ROW(\"Id\", 1, \"Amount\", 999), \"R\", RANK(SKIP, ROW(\"Id\", 1, \"Amount\", 10), ORDERBY([Amount]), MATCHBY([Id])))",
        )
        .expect("RANK with MATCHBY");
        assert_eq!(ranked.column(ranked.column_index("R").expect("R")), vec![Scalar::Integer(1)]);
        let numbered = eval_table(
            "ADDCOLUMNS(ROW(\"Id\", 1, \"Amount\", 999), \"R\", ROWNUMBER(ROW(\"Id\", 1, \"Amount\", 10), ORDERBY([Amount]), MATCHBY([Id])))",
        )
        .expect("ROWNUMBER with MATCHBY");
        assert_eq!(numbered.column(numbered.column_index("R").expect("R")), vec![Scalar::Integer(1)]);
        // Without `MATCHBY` every relation column participates, so the differing `Amount` misses.
        let fallback =
            eval_table("ADDCOLUMNS(ROW(\"Id\", 1, \"Amount\", 999), \"R\", RANK(SKIP, ROW(\"Id\", 1, \"Amount\", 10), ORDERBY([Amount])))")
                .expect("RANK without MATCHBY");
        assert_eq!(fallback.column(fallback.column_index("R").expect("R")), vec![Scalar::Blank]);
    }

    #[test]
    fn qualified_matchby_is_rejected_on_an_origin_free_relation() {
        // A nested constructor relation has no model origin: a qualified MATCHBY column must not
        // be read by bare name from an inner frame that happens to carry the same column name.
        let col = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Points".into(),
                columns: vec![col("Value"), col("Amount")],
                rows: vec![vec![Scalar::Integer(-5), Scalar::Integer(10)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let qualified = r#"ADDCOLUMNS(FILTER(Points, Points[Value] = -5), "R", RANK(SKIP, ROW("Value", 1, "Amount", 10), ORDERBY([Amount]), MATCHBY(Points[Value])))"#;
        let expr = parse_expression(qualified).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("qualified MATCHBY cannot name a row of the constructor relation");
        assert!(error.message.contains("MATCHBY column must belong to the relation table"), "{}", error.message);

        // An unqualified MATCHBY column still identifies the constructor relation row by name.
        let unqualified =
            r#"ADDCOLUMNS(FILTER(Points, Points[Value] = -5), "R", RANK(SKIP, ROW("Value", -5, "Amount", 10), ORDERBY([Amount]), MATCHBY([Value])))"#;
        let expr = parse_expression(unqualified).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("unqualified MATCHBY matches by name");
        assert_eq!(table.column(table.column_index("R").expect("R")), vec![Scalar::Integer(1)]);
    }

    #[test]
    fn match_by_reads_the_outer_row_before_the_filter_fallback() {
        let int = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Sales".into(),
                    columns: vec![int("Quantity"), int("Amount")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)]],
                },
                ModelTable { name: "Points".into(), columns: vec![int("Value")], rows: vec![vec![Scalar::Integer(1)]] },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = r#"CALCULATETABLE(ADDCOLUMNS(ALL(Sales[Quantity]), "R", RANK(SKIP, CROSSJOIN(ALL(Sales[Amount]), ALL(Points[Value])), ORDERBY(Sales[Amount]), MATCHBY(Sales[Quantity]))), Sales[Amount] = 10, Points[Value] = 1)"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("outer row supplies MATCHBY");
        assert_eq!(table.rows, vec![vec![Scalar::Integer(1), Scalar::Integer(1)]]);
    }

    #[test]
    fn match_by_ignores_unrelated_singleton_filters() {
        // Quantity=5 identifies the row; the unrelated Amount=30 singleton filter must not join
        // the identity and make the relation match nothing.
        let result =
            eval("CALCULATE(RANK(SKIP, ALL(Sales), ORDERBY(Sales[Amount]), MATCHBY(Sales[Quantity])), Sales[Quantity] = 5, Sales[Amount] = 30)");
        assert_eq!(result, Ok(Scalar::Integer(1)));
    }

    #[test]
    fn rank_defaults_to_the_ordering_columns_not_the_whole_table() {
        // Without a `Relation` argument the default relation is ALLSELECTED of the ORDERBY (and
        // PARTITIONBY) columns, so the two Amount=20 rows share one relation row and both rank 2:
        // [1, 3, 2, 4, 2]. The whole model table would number them 2 and 3 and skip to 4.
        let ranked = eval_table("ADDCOLUMNS(Sales, \"R\", RANK(ORDERBY(Sales[Amount])))").expect("default relation");
        assert_eq!(
            ranked.column(ranked.column_index("R").expect("rank column")),
            vec![Scalar::Integer(1), Scalar::Integer(3), Scalar::Integer(2), Scalar::Integer(4), Scalar::Integer(2)],
            "the default relation holds distinct amounts only"
        );
    }

    #[test]
    fn rank_infers_the_relation_past_a_computed_order_key() {
        // A computed key names no table, so the relation comes from the column key that follows.
        // The constant key ties every row, so the order of the two keys cannot change a rank.
        let ranks = |order: &str| {
            let table = eval_table(&format!("ADDCOLUMNS(Sales, \"R\", RANK(ORDERBY({order})))")).expect("ranks");
            table.column(table.column_index("R").expect("rank column"))
        };
        assert_eq!(ranks("1 + 0, ASC, Sales[Amount]"), ranks("Sales[Amount], ASC, 1 + 0"));
    }

    #[test]
    fn rank_without_a_relation_reads_the_selection_not_the_transitioned_row() {
        // Inside a measure the context transition pins every column of the current row, and inside
        // SUMMARIZECOLUMNS the filters hold the group's own value; the inferred relation must be the
        // selection the iterator or grouping started from, or every row and group ranks 1.
        let mut model = model();
        model.measures.push(gridcraft_dax::model::Measure {
            name: "R".into(),
            formula: "RANK(ORDERBY(Sales[Amount]))".into(),
            table: Some("Sales".into()),
            format: None,
            expr: None,
        });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).expect("evaluates")
        };
        let numbers = |table: &TableValue, name: &str| -> Vec<f64> {
            table.column(table.column_index(name).expect("column")).iter().map(|value| value.to_number().unwrap_or(f64::NAN)).collect()
        };
        let through_measure = run("ADDCOLUMNS(Sales, \"R\", [R])");
        assert_eq!(numbers(&through_measure, "R"), vec![1.0, 3.0, 2.0, 4.0, 2.0], "a measure ranks like the direct call");
        // Regions in group order: East, North, South, West.
        let grouped = run("SUMMARIZECOLUMNS(Sales[Region], \"R\", RANK(DENSE, ORDERBY(Sales[Region])))");
        assert_eq!(numbers(&grouped, "R"), vec![1.0, 2.0, 3.0, 4.0], "each group ranks inside the whole selection");
    }

    #[test]
    fn rank_default_keys_follow_relation_column_origins() {
        // The summary's derived Region matches Sales[Region] by name but has no model origin, so it
        // must not become a default key that the origin-aware row frame cannot read.
        assert_eq!(eval("RANK(SKIP, SUMMARIZE(Sales, Sales[Amount], \"Region\", 1))"), Ok(Scalar::Blank));
    }

    #[test]
    fn wildcard_search_has_a_bounded_work_budget() {
        // A near miss containing a wildcard retriggers the DP matcher for every token; it now
        // reports budget exhaustion instead of pretending the text was not found.
        let pattern = format!("\"{}b?\"", "a".repeat(600));
        let text = format!("\"{}\"", "a".repeat(5000));
        let message = eval(&format!("SEARCH({pattern}, {text}, 1, -1)")).expect_err("budget exhaustion");
        assert!(message.contains("budget"), "{message}");
        // Even with a match at position 1, 201 retries over 10,000 characters exhaust the cap.
        let message = eval("SEARCH(REPT(\"?\", 201), REPT(\"a\", 10000), 1, -1)").expect_err("budget exhaustion");
        assert!(message.contains("budget"), "{message}");
        // A suffix-only buffer clear keeps the match at position 32767 within budget.
        assert_eq!(eval("SEARCH(REPT(\"*\", 32767), REPT(\"a\", 32767), 32767, -1)"), Ok(Scalar::Integer(32767)));
        // Matches inside the budget still report the first character position.
        assert_eq!(eval("SEARCH(\"a*b\", \"xxayb\", 1)"), Ok(Scalar::Integer(3)));
    }

    #[test]
    fn wildcard_literals_use_the_same_case_folding_as_plain_search() {
        // `İ` folds to two units; both the literal and wildcard paths must start at character 1.
        assert_eq!(eval("SEARCH(\"İ\", \"i\u{307}x\", 1, -1)"), Ok(Scalar::Integer(1)));
        assert_eq!(eval("SEARCH(\"İ*\", \"i\u{307}x\", 1, -1)"), Ok(Scalar::Integer(1)));
    }

    #[test]
    fn a_wildcard_does_not_start_inside_a_folded_character() {
        // `İ` folds to `i` plus a combining dot; the wildcard matches an original character, so it
        // cannot consume the combining half as a character of its own.
        assert_eq!(eval("SEARCH(\"?\", \"İ\", 1, -1)"), Ok(Scalar::Integer(1)));
        assert_eq!(eval("SEARCH(\"i?\", \"ix\", 1, -1)"), Ok(Scalar::Integer(1)));
        assert_eq!(eval("SEARCH(\"i?\", \"İ\", 1, -1)"), Ok(Scalar::Integer(-1)), "one character cannot answer a two-character pattern");
    }

    #[test]
    fn rank_rejects_unsupported_reset_expressions() {
        // A computed expression in the Reset slot is not a literal zero and cannot be honored.
        let message = eval("RANK(Sales, ORDERBY(Sales[Amount]), 1 + 0)").expect_err("unsupported reset");
        assert!(message.contains("reset"), "{message}");
        assert!(eval("RANK(Sales, ORDERBY(Sales[Amount]), 1)").is_err());
        let plain = scalar("SUMX(Sales, RANK(Sales, ORDERBY(Sales[Amount])))");
        assert_eq!(scalar("SUMX(Sales, RANK(Sales, ORDERBY(Sales[Amount]), 0))"), plain);
    }

    #[test]
    fn measure_references_cannot_exhaust_evaluation_depth() {
        // Every measure is parser- and binder-valid, but the nested binary expression in each one
        // multiplies the recursion of the 200-measure reference chain.
        let mut measures = Vec::new();
        for index in 0..200 {
            let formula = if index == 0 {
                "1".to_string()
            } else {
                let mut expression = format!("[M{}]", index - 1);
                for _ in 0..120 {
                    expression.push_str(" + 1");
                }
                expression
            };
            measures.push(gridcraft_dax::model::Measure { name: format!("M{index}"), formula, table: None, format: None, expr: None });
        }
        let mut model = model();
        model.measures = measures;
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let error = evaluator.evaluate_measure("M199", gridcraft_dax::FilterContext::default()).expect_err("measure depth is bounded");
        assert!(error.to_string().contains("nested too deeply"), "{error}");
    }

    #[test]
    fn rownumber_rejects_an_identity_that_matches_several_rows() {
        // Two identical rows cannot be told apart, and ROWNUMBER numbers rows individually: picking
        // the first match would silently number both rows 1. RANK keeps the tie, where both rows rank
        // the same, so only ROWNUMBER rejects the unresolved identity.
        let scratch = ModelTable {
            name: "Scratch".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::Integer(10)],
                vec![Scalar::String("East".into()), Scalar::Integer(10)],
                vec![Scalar::String("West".into()), Scalar::Integer(20)],
            ],
        };
        let mut model = model();
        model.tables.push(scratch);
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound)
        };
        let error = run("ADDCOLUMNS(Scratch, \"N\", ROWNUMBER(Scratch, ORDERBY(Scratch[Amount])))").expect_err("ambiguous identity");
        assert!(error.to_string().contains("more than one relation row"), "{error}");

        let ranked = run("ADDCOLUMNS(Scratch, \"R\", RANK(Scratch, ORDERBY(Scratch[Amount])))").expect("a RANK tie is valid");
        assert_eq!(ranked.column(ranked.column_index("R").expect("rank column")), vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(3)]);
    }

    #[test]
    fn rank_with_a_keyword_relation_ignores_a_trailing_reset_literal() {
        // `RANK(Sales, ORDERBY(...))` names its relation through the catalog's Text position, so the
        // binder stores it as a keyword. A later positional Reset literal must not be taken as the
        // relation and evaluated as a table.
        let plain = scalar("SUMX(Sales, RANK(Sales, ORDERBY(Sales[Amount])))");
        assert_eq!(scalar("SUMX(Sales, RANK(Sales, ORDERBY(Sales[Amount]), 0))"), plain);
    }

    #[test]
    fn rank_handles_ties_and_dense_mode() {
        // Amounts [10, 30, 20, 40, 20]: SKIP ranks are [1, 4, 2, 5, 2] = 14.
        assert_eq!(scalar("SUMX(Sales, RANK(SKIP, Sales, ORDERBY(Sales[Amount])))"), Scalar::Decimal(14.0));
        // DENSE ranks are [1, 3, 2, 4, 2] = 12.
        assert_eq!(scalar("SUMX(Sales, RANK(DENSE, Sales, ORDERBY(Sales[Amount])))"), Scalar::Decimal(12.0));
        // The default is SKIP.
        assert_eq!(scalar("SUMX(Sales, RANK(Sales, ORDERBY(Sales[Amount])))"), Scalar::Decimal(14.0));
    }

    #[test]
    fn rank_and_rownumber_partition_and_order_blanks() {
        // Partitions by region: East [10 -> 1, 20 -> 2], West [30 -> 1], North [40 -> 1],
        // South [20 -> 1]; sum = 6.
        assert_eq!(scalar("SUMX(Sales, ROWNUMBER(Sales, ORDERBY(Sales[Amount]), DEFAULT, PARTITIONBY(Sales[Region])))"), Scalar::Decimal(6.0));
        // Point values are [-5, blank, 1]. DEFAULT orders the blank between -5 and 1 (position 2).
        assert_eq!(scalar("SUMX(Points, IF(Points[Value] = BLANK(), ROWNUMBER(Points, ORDERBY(Points[Value])), 0))"), Scalar::Decimal(2.0));
        // LAST puts the blank at the end, FIRST at the beginning.
        assert_eq!(scalar("SUMX(Points, IF(Points[Value] = BLANK(), ROWNUMBER(Points, ORDERBY(Points[Value]), LAST), 0))"), Scalar::Decimal(3.0));
        assert_eq!(scalar("SUMX(Points, IF(Points[Value] = BLANK(), ROWNUMBER(Points, ORDERBY(Points[Value]), FIRST), 0))"), Scalar::Decimal(1.0));
    }

    #[test]
    fn rank_partitions_text_case_insensitively() {
        // "East" and "east" form one partition under the model collation: without the folded
        // partition comparison the mixed-case spelling starts a new partition and is numbered 1
        // instead of 2. The extra spelling keeps every existing assertion's partition intact.
        let scratch = ModelTable {
            name: "Scratch".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::Integer(10)],
                vec![Scalar::String("east".into()), Scalar::Integer(20)],
                vec![Scalar::String("West".into()), Scalar::Integer(30)],
            ],
        };
        let mut model = model();
        model.tables.push(scratch);
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).expect("evaluates")
        };
        // Per-row numbers pin the folded partition rule: both spellings share one partition
        // (East rows numbered 1, 2, West numbered 1), not just the same total.
        let numbered = run("ADDCOLUMNS(Scratch, \"N\", ROWNUMBER(Scratch, ORDERBY(Scratch[Amount]), DEFAULT, PARTITIONBY(Scratch[Region])))");
        assert_eq!(
            numbered.column(numbered.column_index("N").expect("number column")),
            vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(1)],
            "East rows are numbered 1, 2 and West is 1"
        );

        // `RANK` reads the same partition comparison: split spellings would rank every row 1.
        let ranked = run("ADDCOLUMNS(Scratch, \"R\", RANK(Scratch, ORDERBY(Scratch[Amount]), PARTITIONBY(Scratch[Region])))");
        let ranks: Vec<f64> =
            ranked.column(ranked.column_index("R").expect("rank column")).iter().map(|value| value.to_number().unwrap_or(f64::NAN)).collect();
        assert_eq!(ranks, vec![1.0, 2.0, 1.0], "East rows rank 1 and 2 inside one folded partition");
    }

    #[test]
    fn rank_is_blank_when_the_current_row_is_not_in_the_relation() {
        // "If a match cannot be found then the rank is blank" (RANK docs), and ROWNUMBER's documented
        // unmatched-row result is BLANK too. The relation keeps only West rows, so the
        // East/North/South rows have no rank or number; a surrounding ADDCOLUMNS must not abort.
        let ranked = eval_table(
            "ADDCOLUMNS(Sales, \"R\", RANK(FILTER(Sales, Sales[Region] = \"West\"), ORDERBY(Sales[Amount]), MATCHBY(Sales[Amount], Sales[Region])))",
        )
        .expect("RANK with an unmatched row");
        assert_eq!(
            ranked.column(ranked.column_index("R").expect("rank column")),
            vec![Scalar::Blank, Scalar::Integer(1), Scalar::Blank, Scalar::Blank, Scalar::Blank]
        );
        let numbered = eval_table(
        "ADDCOLUMNS(Sales, \"N\", ROWNUMBER(FILTER(Sales, Sales[Region] = \"West\"), ORDERBY(Sales[Amount]), MATCHBY(Sales[Amount], Sales[Region])))",
    )
    .expect("ROWNUMBER with an unmatched row");
        assert_eq!(
            numbered.column(numbered.column_index("N").expect("number column")),
            vec![Scalar::Blank, Scalar::Integer(1), Scalar::Blank, Scalar::Blank, Scalar::Blank],
            "an unmatched row is BLANK, not an error"
        );
    }

    #[test]
    fn rank_matches_the_current_row_within_its_partition() {
        // `MATCHBY` identifies the row together with `PARTITIONBY`: ID 1 exists in both partitions,
        // and the West row must rank inside West (1), not by East's ID 1 row (2).
        let scratch = ModelTable {
            name: "Scratch".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "ID".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::Integer(1), Scalar::Integer(30)],
                vec![Scalar::String("East".into()), Scalar::Integer(2), Scalar::Integer(10)],
                vec![Scalar::String("West".into()), Scalar::Integer(1), Scalar::Integer(20)],
            ],
        };
        let mut model = model();
        model.tables.push(scratch);
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let src = "ADDCOLUMNS(Scratch, \"R\", RANK(DENSE, Scratch, ORDERBY(Scratch[Amount]), PARTITIONBY(Scratch[Region]), MATCHBY(Scratch[ID])))";
        let expr = parse_expression(src).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let ranked = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(ranked.column(ranked.column_index("R").expect("rank column")), vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::Integer(1)]);
    }

    #[test]
    fn rank_is_blank_without_a_current_row() {
        // "RANK returns a blank value for total rows": outside a row context and without a
        // single-value filter there is no row to rank. ROWNUMBER's unmatched row is BLANK too.
        assert_eq!(eval("RANK(SKIP, Sales, ORDERBY(Sales[Amount]))"), Ok(Scalar::Blank));
        assert_eq!(eval("RANK(\"SKIP\", Sales, ORDERBY(Sales[Amount]))"), Ok(Scalar::Blank));
        assert_eq!(eval("ROWNUMBER(Sales, ORDERBY(Sales[Amount]))"), Ok(Scalar::Blank));
    }

    #[test]
    fn rank_matchby_keeps_blank_distinct_from_zero() {
        // BLANK is its own identity: the BLANK-ID row must not match the ID-0 row when RANK looks up
        // the current row, or it would receive that row's rank instead of its own.
        let scratch = ModelTable {
            name: "Scratch".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "ID".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::Integer(0), Scalar::Integer(10)],
                vec![Scalar::String("East".into()), Scalar::Blank, Scalar::Integer(20)],
            ],
        };
        let mut model = model();
        model.tables.push(scratch);
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let src = "ADDCOLUMNS(Scratch, \"R\", RANK(DENSE, Scratch, ORDERBY(Scratch[Amount]), PARTITIONBY(Scratch[Region]), MATCHBY(Scratch[ID])))";
        let expr = parse_expression(src).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let ranked = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(
            ranked.column(ranked.column_index("R").expect("rank column")),
            vec![Scalar::Integer(1), Scalar::Integer(2)],
            "the BLANK-ID row ranks by its own Amount instead of matching the ID-0 row"
        );
    }

    #[test]
    fn rank_matchby_keeps_large_integers_distinct() {
        // 9007199254740992 and 9007199254740993 share an f64, so a value comparison would let the
        // second row match the first row's identity and take its rank.
        let scratch = ModelTable {
            name: "Scratch".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "ID".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::Integer(9_007_199_254_740_992), Scalar::Integer(10)],
                vec![Scalar::String("East".into()), Scalar::Integer(9_007_199_254_740_993), Scalar::Integer(20)],
            ],
        };
        let mut model = model();
        model.tables.push(scratch);
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let src = "ADDCOLUMNS(Scratch, \"R\", RANK(DENSE, Scratch, ORDERBY(Scratch[Amount]), PARTITIONBY(Scratch[Region]), MATCHBY(Scratch[ID])))";
        let expr = parse_expression(src).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let ranked = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(
            ranked.column(ranked.column_index("R").expect("rank column")),
            vec![Scalar::Integer(1), Scalar::Integer(2)],
            "the large-ID row ranks by its own Amount instead of matching the rounded identity"
        );
    }

    #[test]
    fn rank_keeps_large_integer_partitions_distinct() {
        // 9007199254740992 and 9007199254740993 share an f64, so a value comparison would treat the
        // two single-row partitions as one and number the second row 2; the exact partition keys keep
        // them apart and each row ranks 1.
        let scratch = ModelTable {
            name: "Scratch".into(),
            columns: vec![
                ModelColumn { name: "Partition".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![
                vec![Scalar::Integer(9_007_199_254_740_992), Scalar::Integer(10)],
                vec![Scalar::Integer(9_007_199_254_740_993), Scalar::Integer(20)],
            ],
        };
        let mut model = model();
        model.tables.push(scratch);
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let src = "ADDCOLUMNS(Scratch, \"R\", RANK(DENSE, Scratch, ORDERBY(Scratch[Amount]), PARTITIONBY(Scratch[Partition])))";
        let expr = parse_expression(src).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let ranked = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(
            ranked.column(ranked.column_index("R").expect("rank column")),
            vec![Scalar::Integer(1), Scalar::Integer(1)],
            "each single-row partition ranks 1"
        );
    }

    #[test]
    fn info_storage_tables_reports_that_the_statistics_are_unavailable() {
        // The storage statistics of a model are not available here. An empty table would read as a
        // model without storage tables, so the call reports that instead.
        for source in ["INFO.STORAGETABLES()", "INFO.STORAGETABLES(\"DATABASE_NAME\", \"Sales\")"] {
            let error = eval_table(source).expect_err("the storage statistics are unavailable");
            assert!(error.contains("storage statistics"), "{source}: {error}");
        }
        // A malformed restriction is still reported as such.
        assert!(eval_table("INFO.STORAGETABLES(\"DATABASE_NAME\")").is_err());
    }

    #[test]
    fn sample_cartesian_points_by_cover_drops_overlapping_points() {
        // 3x3 cell grid (Size 9) over x/y in [0, 2]: the two (0,0) points share a cell, and the
        // remaining points fall on distinct cells.
        let table = match eval_table("SAMPLECARTESIANPOINTSBYCOVER(9, Sales, Sales[X], Sales[Y])") {
            Ok(table) => table,
            Err(error) => panic!("sampling failed: {error}"),
        };
        assert_eq!(table.rows.len(), 3);
        assert_eq!(table.columns.len(), 6);
        let answers: Vec<Scalar> = table.rows.iter().filter_map(|row| row.get(3).cloned()).collect();
        assert_eq!(answers, vec![Scalar::Integer(0), Scalar::Integer(1), Scalar::Integer(2)]);

        // A 10x10 grid keeps one point per distinct coordinate, so only the exact duplicate is gone.
        let fine = eval_table("SAMPLECARTESIANPOINTSBYCOVER(100, Sales, Sales[X], Sales[Y])").expect("fine sample");
        assert_eq!(fine.rows.len(), 4);

        // Large radii cover neighbouring cells, so a single point covers the whole sample space.
        let covered = eval_table("SAMPLECARTESIANPOINTSBYCOVER(9, Sales, Sales[X], Sales[Y], Sales[Radius])").expect("radius sample");
        assert_eq!(covered.rows.len(), 1);

        // With two points far enough apart, both survive without a ratio. MaxMinRatio raises the
        // smaller radius and makes its coverage reach the first point, so the ratio changes the
        // sample rather than leaving the same answer.
        let scattered = ModelTable {
            name: "Scatter".into(),
            columns: vec![
                ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "Radius".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![
                vec![Scalar::Integer(0), Scalar::Integer(0), Scalar::Integer(6)],
                vec![Scalar::Integer(10), Scalar::Integer(0), Scalar::Integer(2)],
            ],
        };
        let mut ratio_model = model();
        ratio_model.tables.push(scattered);
        ratio_model.parse_formulas().expect("model parses");
        let ratio_evaluator = Evaluator::new(&ratio_model).expect("evaluator");
        let sample = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&ratio_model).bind_expression(&expr).expect("binds");
            ratio_evaluator.evaluate_table(&bound).expect("evaluates")
        };
        let plain = sample("SAMPLECARTESIANPOINTSBYCOVER(100, Scatter, Scatter[X], Scatter[Y], Scatter[Radius])");
        assert_eq!(plain.rows.len(), 2, "the two points are apart before the ratio is applied");
        let ratio = sample("SAMPLECARTESIANPOINTSBYCOVER(100, Scatter, Scatter[X], Scatter[Y], Scatter[Radius], 2)");
        assert_eq!(ratio.rows.len(), 1, "the raised smaller radius now overlaps the first point");

        assert!(eval_table("SAMPLECARTESIANPOINTSBYCOVER(0, Sales, Sales[X], Sales[Y])").is_err());
    }

    #[test]
    fn a_blank_coordinate_is_not_plotted_at_the_origin() {
        // A BLANK X is a missing coordinate, not zero: plotting it at the origin would let it take
        // the origin cell and displace a real point.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Scatter".into(),
                columns: vec![
                    ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![
                    vec![Scalar::Blank, Scalar::Integer(0)],
                    vec![Scalar::Integer(0), Scalar::Integer(0)],
                    vec![Scalar::Integer(5), Scalar::Integer(5)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SAMPLECARTESIANPOINTSBYCOVER(100, Scatter, Scatter[X], Scatter[Y])").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("sample");
        assert_eq!(table.rows.len(), 2, "the blank row is not a point");
        assert!(table.rows.iter().all(|row| !row[0].is_blank()), "no blank coordinate is kept: {:?}", table.rows);
    }

    #[test]
    fn the_evaluation_depth_bound_fits_a_small_thread_stack() {
        // Every counted level puts eval/eval_inner/eval_measure frames on the stack, so a caller on
        // a 1 MiB thread must get the bounded error, not a stack overflow that aborts the process.
        let mut measures = Vec::new();
        for index in 0..200 {
            let formula = if index == 0 {
                "1".to_string()
            } else {
                let mut expression = format!("[M{}]", index - 1);
                for _ in 0..120 {
                    expression.push_str(" + 1");
                }
                expression
            };
            measures.push(gridcraft_dax::model::Measure { name: format!("M{index}"), formula, table: None, format: None, expr: None });
        }
        let mut model = model();
        model.measures = measures;
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        std::thread::scope(|scope| {
            let handle = std::thread::Builder::new()
                .stack_size(1024 * 1024)
                .spawn_scoped(scope, || {
                    evaluator.evaluate_measure("M199", gridcraft_dax::FilterContext::default()).map_err(|error| error.to_string())
                })
                .expect("thread");
            let error = handle.join().expect("the bound fits the stack").expect_err("measure depth is bounded");
            assert!(error.contains("nested too deeply"), "{error}");
        });
    }

    #[test]
    fn earlier_and_rank_read_mixed_origin_outer_frames() {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2), Scalar::Integer(20)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Code".into(), data_type: Some("String".into()) }],
                    rows: vec![vec![Scalar::String("x".into())]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = "ADDCOLUMNS(SUMMARIZECOLUMNS(A[Id], B[Code]), \
            \"N\", COUNTROWS(FILTER(A, A[Id] = EARLIER(A[Id]))), \
            \"R\", RANK(SKIP, A, ORDERBY(A[Amount]), MATCHBY(A[Id])), \
            \"W\", ROWNUMBER(A, ORDERBY(A[Amount]), MATCHBY(A[Id])))";
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let result = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(result.rows.len(), 2);
        let row_for = |id: i64| result.rows.iter().find(|row| row[0] == Scalar::Integer(id)).unwrap_or_else(|| panic!("missing Id {id}"));
        assert_eq!(&row_for(1)[2..5], &[Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)]);
        assert_eq!(&row_for(2)[2..5], &[Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(2)]);
    }

    #[test]
    fn sample_radius_coverage_scales_with_an_overflowing_extent() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Scatter".into(),
                columns: vec![
                    ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Radius".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![
                    vec![Scalar::Decimal(-1e308), Scalar::Integer(0), Scalar::Decimal(1e308)],
                    vec![Scalar::Decimal(1e308), Scalar::Integer(0), Scalar::Decimal(1e308)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).expect("evaluates")
        };
        let with_radius = run("SAMPLECARTESIANPOINTSBYCOVER(4, Scatter, Scatter[X], Scatter[Y], Scatter[Radius])");
        assert_eq!(with_radius.rows.len(), 1, "the scaled radius covers the second point like the non-overflowing control");
        let without_radius = run("SAMPLECARTESIANPOINTSBYCOVER(4, Scatter, Scatter[X], Scatter[Y])");
        assert_eq!(without_radius.rows.len(), 2, "without a radius the two extreme points stay separate");
    }

    #[test]
    fn nested_calculatetable_wrappers_count_toward_the_evaluation_depth() {
        // A chain of CALCULATETABLE wrappers around a FILTER predicate referencing measures used
        // to recurse through eval_calculatetable without incrementing the shared depth counter.
        let mut measures = Vec::new();
        for index in 0..100 {
            let formula = if index == 0 { "TRUE()".to_string() } else { format!("NOT(NOT([M{}]))", index - 1) };
            measures.push(gridcraft_dax::model::Measure { name: format!("M{index}"), formula, table: None, format: None, expr: None });
        }
        let mut model = model();
        model.measures = measures;
        model.parse_formulas().expect("model parses");
        let mut source = "FILTER(Sales, [M99])".to_string();
        for _ in 0..245 {
            source = format!("CALCULATETABLE({source})");
        }
        let source = format!("SUMMARIZE({source}, Sales[Region])");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression(&source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("nested CALCULATETABLE depth is bounded");
        assert!(error.to_string().contains("nested too deeply"), "{error}");
    }

    #[test]
    fn rownumber_without_matchby_resolves_outer_identity_columns() {
        // The inner mixed frame carries only A[Amount]; the outer ADDCOLUMNS frame supplies A[Id],
        // so the current row identifies one A row instead of matching both.
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(7), Scalar::Integer(10)], vec![Scalar::Integer(8), Scalar::Integer(10)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Code".into(), data_type: Some("String".into()) }],
                    rows: vec![vec![Scalar::String("x".into())]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = "ADDCOLUMNS(A, \"N\", SUMX(SUMMARIZECOLUMNS(A[Amount], B[Code]), ROWNUMBER(A, ORDERBY(A[Id]))))";
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let result = evaluator.evaluate_table(&bound).expect("evaluates");
        let number = |value: &Scalar| match value {
            Scalar::Integer(value) => *value as f64,
            Scalar::Decimal(value) => *value,
            other => panic!("expected a number, got {other:?}"),
        };
        let mut pairs: Vec<(f64, f64)> = result.rows.iter().map(|row| (number(&row[0]), number(&row[2]))).collect();
        pairs.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
        assert_eq!(pairs, vec![(7.0, 1.0), (8.0, 2.0)]);
    }

    #[test]
    fn rank_matches_a_summarized_relation_through_column_origins() {
        // The derived `Id` column of `SUMMARIZE` has no model origin, so the outer `A[Id]`
        // identity must not translate to it by name; only the recorded `A[Amount]` origin
        // identifies the current relation row.
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(7), Scalar::Integer(10)], vec![Scalar::Integer(8), Scalar::Integer(20)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Code".into(), data_type: Some("String".into()) }],
                    rows: vec![vec![Scalar::String("x".into())]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = "ADDCOLUMNS(A, \"N\", SUMX(SUMMARIZECOLUMNS(A[Amount], B[Code]), \
            RANK(SKIP, SUMMARIZE(A, A[Amount], \"Id\", 1), ORDERBY(A[Amount]))))";
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let result = evaluator.evaluate_table(&bound).expect("evaluates");
        let ranks: Vec<&Scalar> = result.rows.iter().map(|row| &row[2]).collect();
        assert_eq!(ranks, vec![&Scalar::Decimal(1.0), &Scalar::Decimal(2.0)]);

        let source = r#"ADDCOLUMNS(A, "N", RANK(SKIP, SUMMARIZE(A, A[Amount], "Id", 1), ORDERBY(A[Amount])))"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let result = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(result.column(2), [Scalar::Integer(1), Scalar::Integer(2)]);
    }

    #[test]
    fn rank_and_rownumber_use_the_region_origin_before_the_computed_amount() {
        let relation = r#"SUMMARIZE(Sales, Sales[Region], "Amount", SUM(Sales[Amount]))"#;
        let order = "ORDERBY([Amount], DESC, Sales[Region])";
        let source = format!(r#"ADDCOLUMNS(Sales, "R", RANK(SKIP, {relation}, ORDERBY([Amount], DESC)), "N", ROWNUMBER({relation}, {order}))"#);
        let result = eval_table(&source).expect("the region identifies the summarized row");
        assert_eq!(result.column(result.column_index("R").expect("R")), [2, 2, 2, 1, 4].map(Scalar::Integer));
        assert_eq!(result.column(result.column_index("N").expect("N")), [2, 3, 2, 1, 4].map(Scalar::Integer));
    }

    #[test]
    fn rank_and_rownumber_keep_model_matches_when_derived_values_conflict() {
        let relation = r#"CROSSJOIN(Sales, UNION(ROW("Slot", 1, "Marker", 1), ROW("Slot", 2, "Marker", 2)))"#;
        for call in [format!("RANK(SKIP, {relation}, ORDERBY([Slot]))"), format!("ROWNUMBER({relation}, ORDERBY([Slot]))")] {
            let source = format!(r#"ADDCOLUMNS(CROSSJOIN(Sales, ROW("Slot", 1, "Marker", 3)), "N", {call})"#);
            let error = eval_table(&source).expect_err("neither model match has both derived values");
            assert!(error.contains("more than one relation row matches"), "{error}");
        }
    }

    #[test]
    fn keyword_match_folds_without_splitting_characters() {
        // `İ` folds to two units, but `?` still consumes the one original character.
        assert_eq!(scalar("KEYWORDMATCH(\"a?b\", \"aİb\")"), Scalar::Boolean(true));
        assert_eq!(scalar("KEYWORDMATCH(\"a~b\", \"a~b\")"), Scalar::Boolean(true));
        assert_eq!(scalar("KEYWORDMATCH(REPT(\"a\", 1500), REPT(\"a\", 1500))"), Scalar::Boolean(true));
        assert_eq!(scalar("KEYWORDMATCH(\"οσ\", \"ΟΣ\")"), Scalar::Boolean(true));
        assert_eq!(scalar("KEYWORDMATCH(\"ΟΣ\", \"ος\")"), Scalar::Boolean(true));
    }

    #[test]
    fn rank_inferred_relation_accepts_a_zero_reset() {
        let plain = scalar("SUMX(Sales, RANK(ORDERBY(Sales[Amount])))");
        assert_eq!(scalar("SUMX(Sales, RANK(ORDERBY(Sales[Amount]), 0))"), plain);
    }

    #[test]
    fn rank_text_ordering_uses_folded_ties() {
        let mut model = model();
        model.tables.push(ModelTable {
            name: "Labels".into(),
            columns: vec![
                ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "Label".into(), data_type: Some("String".into()) },
            ],
            rows: vec![vec![Scalar::Integer(1), Scalar::String("East".into())], vec![Scalar::Integer(2), Scalar::String("east".into())]],
        });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Labels, \"R\", RANK(SKIP, Labels, ORDERBY(Labels[Label]), MATCHBY(Labels[Id])))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("evaluate");
        assert_eq!(table.column(table.column_index("R").expect("R")), vec![Scalar::Integer(1), Scalar::Integer(1)]);
    }

    #[test]
    fn sampling_keeps_full_radius_coverage_when_the_ratio_overflows() {
        let mut model = model();
        model.tables.push(ModelTable {
            name: "Scatter".into(),
            columns: vec![
                ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "Radius".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![
                vec![Scalar::Integer(0), Scalar::Integer(0), Scalar::Integer(10)],
                vec![Scalar::Integer(1), Scalar::Integer(0), Scalar::Integer(1)],
            ],
        });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SAMPLECARTESIANPOINTSBYCOVER(4, Scatter, Scatter[X], Scatter[Y], Scatter[Radius], 1e-308)").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("evaluate");
        assert_eq!(table.rows.len(), 1);
    }

    #[test]
    fn rank_default_order_includes_derived_relation_columns() {
        let plain = scalar("SUMX(Sales, RANK(SKIP, Sales))");
        let derived = scalar("SUMX(Sales, RANK(SKIP, ADDCOLUMNS(Sales, \"Derived\", 1)))");
        assert_eq!(derived, plain);
    }

    #[test]
    fn rank_matchby_does_not_widen_the_default_relation() {
        // The default relation keeps the ORDERBY grain: amounts 10,20,30,40, so the two
        // Amount=20 rows tie and Amount=40 gets SKIP rank 4, not 5 (sum 1+3+2+4+2 = 12).
        assert_eq!(scalar("SUMX(Sales, RANK(SKIP, ORDERBY(Sales[Amount]), MATCHBY(Sales[Quantity])))"), Scalar::Decimal(12.0));
    }

    #[test]
    fn sampling_budget_grows_with_the_number_of_points() {
        let mut model = model();
        let double = |name: &str| ModelColumn { name: name.into(), data_type: Some("Double".into()) };
        // 100 grid cells per axis, one cell per unit. A covers cells 40..=60; every point at
        // y = 30 (rows 20..=40) overlaps it only on its last row, so each rejected query costs
        // 21 word checks and the total passes the fixed budget, yet stays far below the
        // per-point allowance.
        let mut rows = vec![vec![Scalar::Integer(50), Scalar::Integer(50), Scalar::Integer(10)]];
        rows.extend((0..100_000).map(|_| vec![Scalar::Integer(50), Scalar::Integer(30), Scalar::Integer(10)]));
        rows.push(vec![Scalar::Integer(0), Scalar::Integer(0), Scalar::Blank]);
        rows.push(vec![Scalar::Integer(100), Scalar::Integer(100), Scalar::Blank]);
        model.tables.push(ModelTable { name: "Big".into(), columns: vec![double("X"), double("Y"), double("Radius")], rows });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SAMPLECARTESIANPOINTSBYCOVER(10000, Big, Big[X], Big[Y], Big[Radius])").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("a large input is thinned, not refused");
        assert_eq!(table.rows.len(), 3);
    }

    #[test]
    fn sampling_bounds_rejected_overlap_queries() {
        let mut model = model();
        let mut rows = vec![vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Blank]];
        rows.extend((0..140).map(|_| vec![Scalar::Integer(0), Scalar::Integer(0), Scalar::Integer(1)]));
        model.tables.push(ModelTable {
            name: "Bound".into(),
            columns: vec![
                ModelColumn { name: "X".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "Y".into(), data_type: Some("Double".into()) },
                ModelColumn { name: "Radius".into(), data_type: Some("Double".into()) },
            ],
            rows,
        });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SAMPLECARTESIANPOINTSBYCOVER(1000000, Bound, Bound[X], Bound[Y], Bound[Radius])").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let error = evaluator.evaluate_table(&bound).expect_err("overlap budget");
        assert!(error.to_string().contains("work budget"), "{error}");
    }

    #[test]
    fn rank_reads_a_singleton_identity_from_a_tuple_filter() {
        assert_eq!(
            scalar(
                "CALCULATE(RANK(SKIP, ALL(Sales), ORDERBY(Sales[Amount])), TREATAS(ROW(\"Quantity\", 5, \"Amount\", 10), Sales[Quantity], Sales[Amount]))"
            ),
            Scalar::Integer(1)
        );
    }

    #[test]
    fn sample_accepts_function_form_direction_arguments() {
        let model = model();
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let rows = |direction: &str| {
            let source = format!("SAMPLE(3, Sales, Sales[Amount], {direction})");
            let bound = Binder::new(&model).bind_expression(&parse_expression(&source).expect("parse")).expect("bind");
            evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{source}: {error}")).rows
        };
        assert_eq!(rows("TRUE()"), rows("TRUE"));
    }
    #[test]
    fn rownumber_ties_expression_variants_by_the_ordering_equality() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(2), Scalar::Integer(10)], vec![Scalar::Integer(1), Scalar::Integer(10)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr =
            parse_expression("ADDCOLUMNS(T, \"N\", ROWNUMBER(T, ORDERBY(IF(T[Id] = 2, 18014398509481984, 18014398509481984.0))))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        let numbers: Vec<Scalar> = table.rows.iter().map(|row| row[2].clone()).collect();
        assert_eq!(numbers, vec![Scalar::Integer(2), Scalar::Integer(1)]);
    }

    #[test]
    fn rownumber_uses_origin_free_columns_to_break_ties() {
        let table = eval_table("ADDCOLUMNS({2, 1}, \"N\", ROWNUMBER({2, 1}, ORDERBY(1 + 0)))").expect("origin-free tie break");
        let index = table.column_index("N").expect("N column");
        let numbers: Vec<Scalar> = table.rows.iter().map(|row| row[index].clone()).collect();
        assert_eq!(numbers, vec![Scalar::Integer(2), Scalar::Integer(1)]);
    }

    #[test]
    fn sampled_cartesian_points_keep_unavailable_markers() {
        // The computed column `X` exists only for the filtered iterated row, so the axis rows
        // V = 5 and V = 1 inside RANGE(3, ...) hold a placeholder for it. The sampler keeps the
        // V = 1 row: its marker has to travel with the sampled row so reading `[X]` still reports
        // the unavailable cell.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Axis".into(),
                columns: vec![column("V"), column("W")],
                rows: vec![
                    vec![Scalar::Integer(9), Scalar::Integer(1)],
                    vec![Scalar::Integer(1), Scalar::Integer(1)],
                    vec![Scalar::Integer(5), Scalar::Integer(1)],
                    vec![Scalar::Integer(5), Scalar::Integer(1)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = r#"ADDCOLUMNS(ADDCOLUMNS(FILTER(Axis, Axis[V] = 9), "X", 1), "R", SUMX(SAMPLECARTESIANPOINTSBYCOVER(4, RANGE(3, TRUE, ROWS, ORDERBY(Axis[V], DESC)), Axis[V], Axis[W]), [X]))"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("the sampled unavailable row must keep its marker");
        assert!(error.message.contains("cannot supply computed column `[X]`"), "{}", error.message);
    }

    #[test]
    fn rank_and_rownumber_keep_the_identity_the_row_context_selects() {
        // A computed relation column only tells apart the rows the model columns leave equal: a
        // row the model identity already names keeps its identity, `MATCHBY` names the identity
        // itself, and a model column that shares the name of a computed relation column describes
        // another column.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "A".into(),
                columns: vec![column("Id"), column("Amount")],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{src}: {}", error.message))
        };
        // `MATCHBY(A[Id])` names the identity, so the relation's computed `Tag` adds no
        // constraint of its own: the row keeps its identity and the number is 1.
        let matched = run(r#"ADDCOLUMNS(ADDCOLUMNS(A, "Tag", 999), "N", ROWNUMBER(ADDCOLUMNS(A, "Tag", 10), ORDERBY(A[Id]), MATCHBY(A[Id])))"#);
        let number = matched.column_index("N").expect("N column");
        assert_eq!(matched.rows[0][number], Scalar::Integer(1));
        // The current row's `Amount` is a model column; the relation's computed `Amount` is
        // another column, so it cannot narrow the identity away.
        let named = run(r#"ADDCOLUMNS(A, "R", RANK(SKIP, ADDCOLUMNS(SUMMARIZE(A, A[Id]), "Amount", 999), ORDERBY(A[Id])))"#);
        let rank = named.column_index("R").expect("R column");
        assert_eq!(named.rows[0][rank], Scalar::Integer(1));
    }

    #[test]
    fn currentgroup_keeps_the_unavailable_markers_of_its_rows() {
        // The `X` column of the ranged axis exists only for the iterated row, so the group's rows
        // hold a placeholder for it. `CURRENTGROUP()` keeps that marker, so reading `[X]` reports
        // the unavailable cell instead of an available BLANK.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Axis".into(),
                columns: vec![column("V")],
                rows: vec![vec![Scalar::Integer(9)], vec![Scalar::Integer(1)], vec![Scalar::Integer(5)], vec![Scalar::Integer(5)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = r#"ADDCOLUMNS(ADDCOLUMNS(FILTER(Axis, Axis[V] = 9), "X", 1), "N", COUNTROWS(GROUPBY(RANGE(3, TRUE, ROWS, ORDERBY(Axis[V], DESC)), "G", 1, "N", SUMX(CURRENTGROUP(), [X]))))"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("the group's unavailable cell must be reported");
        assert!(error.message.contains("cannot supply computed column `[X]`"), "{}", error.message);
    }

    fn two_row_model() -> DataModel {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable { name: "T".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        model
    }

    #[test]
    fn sampled_available_namesake_is_read_by_position() {
        // The ranged axis marks the earlier `X` unavailable on the second row; ADDCOLUMNS appends
        // an available `X`. The name lookup selects the last matching column, so `[X]` reads 7
        // instead of rejecting the name for its unavailable namesake.
        let model = two_row_model();
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = r#"ADDCOLUMNS(ADDCOLUMNS(FILTER(T, T[K] = 1), "X", 99), "R", SUMX(SAMPLE(2, ADDCOLUMNS(RANGE(1), "X", 7), T[K], ASC), [X]))"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{source}: {}", error.message));
        let index = table.column_index("R").expect("R column");
        assert_eq!(table.rows[0][index].to_number(), Some(14.0));
    }

    #[test]
    fn natural_join_does_not_match_an_unavailable_key() {
        // The ranged axis row for K = 2 cannot supply `X`; its placeholder BLANK must not join
        // ROW("X", BLANK()), so the inner join keeps no row and COUNTROWS is BLANK.
        let model = two_row_model();
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = r#"ADDCOLUMNS(ADDCOLUMNS(FILTER(T, T[K] = 1), "X", 99), "R", COUNTROWS(NATURALINNERJOIN(ROW("X", BLANK()), RANGE(1))))"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{source}: {}", error.message));
        let index = table.column_index("R").expect("R column");
        assert_eq!(table.rows[0][index], Scalar::Blank);
    }

    #[test]
    fn sample_axis_reports_an_unavailable_axis_value() {
        // The ranged axis row for K = 2 cannot supply `X`: the sample reports the unavailable
        // axis value instead of reading the placeholder as BLANK and dropping the point.
        let model = two_row_model();
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = r#"ADDCOLUMNS(ADDCOLUMNS(FILTER(T, T[K] = 1), "X", 99), "R", COUNTROWS(SAMPLEAXISWITHLOCALMINMAX(10, RANGE(1), [X], 1, 1)))"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("the unavailable axis value must be reported");
        assert!(error.message.contains("unavailable"), "{}", error.message);
    }
}
