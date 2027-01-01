//! Evaluator tests for `PATHITEMREVERSE`.

mod inner {
    use gridcraft_dax::model::{DataModel, ModelColumn, ModelTable};
    use gridcraft_dax::value::Scalar;
    use gridcraft_dax::{Binder, Evaluator, parse_expression};

    fn model() -> DataModel {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Account".into(),
                columns: vec![
                    ModelColumn { name: "AccountKey".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "AccountPath".into(), data_type: Some("String".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::String("1|2|3".into())],
                    vec![Scalar::Integer(4), Scalar::String("4|5".into())],
                    vec![Scalar::Integer(7), Scalar::String("7".into())],
                ],
            }],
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

    fn value(src: &str) -> Scalar {
        match eval(src) {
            Ok(value) => value,
            Err(error) => panic!("{src} failed: {error}"),
        }
    }

    #[test]
    fn path_reuses_its_parent_map_across_rows_and_hierarchies() {
        // `ADDCOLUMNS` calls each expression once per row: the parent map is built once per
        // (table, id, parent) triple for the evaluation, and a second hierarchy in the same row must
        // not be served the first one's map.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Node".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Parent".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "GroupId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "GroupParent".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(3), Scalar::Integer(2), Scalar::Integer(30), Scalar::Integer(20)],
                    vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::Integer(20), Scalar::Integer(10)],
                    vec![Scalar::Integer(1), Scalar::Blank, Scalar::Integer(10), Scalar::Blank],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr =
            parse_expression("ADDCOLUMNS(Node, \"P\", PATH(Node[Id], Node[Parent]), \"G\", PATH(Node[GroupId], Node[GroupParent]))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("add columns");
        let paths: Vec<(Scalar, Scalar)> = table.rows.iter().map(|row| (row[4].clone(), row[5].clone())).collect();
        let expected: Vec<(Scalar, Scalar)> = vec![
            (Scalar::String("1|2|3".into()), Scalar::String("10|20|30".into())),
            (Scalar::String("1|2".into()), Scalar::String("10|20".into())),
            (Scalar::String("1".into()), Scalar::String("10".into())),
        ];
        assert_eq!(paths, expected, "both hierarchies resolve through the same evaluation");
    }

    #[test]
    fn path_keeps_answers_across_more_hierarchies_than_the_cache_retains() {
        // Six hierarchies share one evaluation: the evaluation-scoped scratch cache holds every
        // hierarchy used, so each map is built once and every row gets its own hierarchy's path.
        let mut columns = Vec::new();
        for chain in 1..=6 {
            columns.push(ModelColumn { name: format!("Id{chain}"), data_type: Some("Int64".into()) });
            columns.push(ModelColumn { name: format!("Parent{chain}"), data_type: Some("Int64".into()) });
        }
        let mut parent_row = Vec::new();
        let mut child_row = Vec::new();
        for chain in 1..=6 {
            parent_row.extend([Scalar::Integer(chain * 10 - 1), Scalar::Blank]);
            child_row.extend([Scalar::Integer(chain * 10), Scalar::Integer(chain * 10 - 1)]);
        }
        let mut model = DataModel {
            tables: vec![ModelTable { name: "Node".into(), columns, rows: vec![parent_row, child_row] }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let mut expression = String::from("ADDCOLUMNS(Node");
        for chain in 1..=6 {
            expression.push_str(&format!(", \"P{chain}\", PATH(Node[Id{chain}], Node[Parent{chain}])"));
        }
        expression.push(')');
        let expr = parse_expression(&expression).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("add columns");
        for (row_index, row) in table.rows.iter().enumerate() {
            for chain in 1..=6 {
                let expected = if row_index == 0 { (chain * 10 - 1).to_string() } else { format!("{}|{}", chain * 10 - 1, chain * 10) };
                assert_eq!(row[12 + chain - 1], Scalar::String(expected), "row {row_index}, chain {chain}");
            }
        }
    }

    #[test]
    fn counts_backwards_from_the_last_item() {
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789|764\", 1)"), Scalar::String("764".into()));
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789|764\", 2)"), Scalar::String("789".into()));
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789|764\", 3)"), Scalar::String("456".into()));
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789|764\", 4)"), Scalar::String("123".into()));
        // `PATHITEM 1` is the opposite end of the same path.
        assert_eq!(value("PATHITEM(\"123|456|789|764\", 1)"), Scalar::String("123".into()));
    }

    #[test]
    fn a_single_item_path_has_one_position() {
        assert_eq!(value("PATHITEMREVERSE(\"42\", 1)"), Scalar::String("42".into()));
        assert_eq!(value("PATHITEMREVERSE(\"42\", 2)"), Scalar::Blank);
    }

    #[test]
    fn a_blank_path_stays_blank_in_both_modes() {
        // `PATH` of a blank ID is BLANK; text conversion must not turn it into one empty item.
        assert_eq!(value("PATHITEMREVERSE(BLANK(), 1)"), Scalar::Blank);
        assert_eq!(value("PATHITEMREVERSE(BLANK(), 1, 1)"), Scalar::Blank);
        assert_eq!(value("PATHITEMREVERSE(\"42\", 1)"), Scalar::String("42".into()));
    }

    #[test]
    fn blank_path_still_validates_the_type_argument() {
        assert!(eval("PATHITEMREVERSE(BLANK(), 1, 2)").is_err());
        assert_eq!(value("IFERROR(PATHITEMREVERSE(BLANK(), 1, 2), 99)"), Scalar::Integer(99));
        assert_eq!(value("PATHITEMREVERSE(BLANK(), 1, \"INTEGER\")"), Scalar::Blank);
    }

    #[test]
    fn out_of_range_positions_are_blank() {
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789|764\", 5)"), Scalar::Blank);
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789|764\", 100)"), Scalar::Blank);
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789|764\", 0)"), Scalar::Blank);
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789|764\", -2)"), Scalar::Blank);
        // BLANK coerces to 0, which is below the first reverse position.
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789|764\", BLANK())"), Scalar::Blank);
    }

    #[test]
    fn the_optional_type_selects_text_or_integer() {
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789\", 1, 0)"), Scalar::String("789".into()));
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789\", 1, 1)"), Scalar::Integer(789));
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789\", 3, 1)"), Scalar::Integer(123));
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789\", 1, \"TEXT\")"), Scalar::String("789".into()));
        assert_eq!(value("PATHITEMREVERSE(\"123|456|789\", 2, \"INTEGER\")"), Scalar::Integer(456));
    }

    #[test]
    fn an_invalid_type_or_non_numeric_item_is_an_error() {
        assert!(eval("PATHITEMREVERSE(\"123|456|789\", 1, 2)").is_err());
        assert!(eval("PATHITEMREVERSE(\"a|b\", 1, 1)").is_err());
        // The out-of-range item is BLANK before any integer conversion happens.
        assert_eq!(value("PATHITEMREVERSE(\"a|b\", 9, 1)"), Scalar::Blank);
    }

    #[test]
    fn resolves_a_path_column_in_row_context() {
        // The right-most AccountKey of every path: 3, 5 and 7.
        assert_eq!(value("MAXX(Account, PATHITEMREVERSE(Account[AccountPath], 1, 1))"), Scalar::Integer(7));
        assert_eq!(value("SUMX(Account, PATHITEMREVERSE(Account[AccountPath], 1, 1))"), Scalar::Decimal(15.0));
    }

    /// A hierarchy table: id / parent, with the root's parent blank. Rows are appended by each test.
    fn hierarchy_typed(rows: Vec<Vec<Scalar>>, data_type: &str) -> DataModel {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Account".into(),
                columns: vec![
                    ModelColumn { name: "AccountKey".into(), data_type: Some(data_type.into()) },
                    ModelColumn { name: "ParentAccountKey".into(), data_type: Some(data_type.into()) },
                ],
                rows,
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        model
    }

    /// Evaluates `src` with `Account[AccountKey] = key`, which gives the row context `PATH` needs.
    fn path_of(rows: Vec<Vec<Scalar>>, key: Scalar) -> Result<Scalar, String> {
        path_of_typed(rows, key, "Int64")
    }

    /// The same lookup with an explicit column type, for inputs whose only defect is their value.
    fn path_of_typed(rows: Vec<Vec<Scalar>>, key: Scalar, data_type: &str) -> Result<Scalar, String> {
        let model = hierarchy_typed(rows, data_type);
        let evaluator = Evaluator::new(&model).map_err(|error| error.to_string())?;
        let expr = parse_expression("PATH(Account[AccountKey], Account[ParentAccountKey])").map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        let mut filters = gridcraft_dax::FilterContext::default();
        filters.set(0, 0, [gridcraft_dax::ScalarKey::from(&key)]);
        evaluator.evaluate_with(&bound, filters).map_err(|error| error.to_string())
    }

    /// 1 (root) -> 2 -> 3.
    fn chain() -> Vec<Vec<Scalar>> {
        vec![vec![Scalar::Integer(1), Scalar::Blank], vec![Scalar::Integer(2), Scalar::Integer(1)], vec![Scalar::Integer(3), Scalar::Integer(2)]]
    }

    #[test]
    fn path_walks_the_parent_column_from_the_root_down() {
        assert_eq!(path_of(chain(), Scalar::Integer(3)), Ok(Scalar::String("1|2|3".into())));
        assert_eq!(path_of(chain(), Scalar::Integer(2)), Ok(Scalar::String("1|2".into())));
        // A blank parent ends the chain: the root's path is its own ID.
        assert_eq!(path_of(chain(), Scalar::Integer(1)), Ok(Scalar::String("1".into())));
        // A blank ID is BLANK: a row whose ID is blank gives the column that value.
        let mut with_blank = chain();
        with_blank.push(vec![Scalar::Blank, Scalar::Blank]);
        assert_eq!(path_of(with_blank, Scalar::Blank), Ok(Scalar::Blank));
    }

    #[test]
    fn path_rejects_broken_hierarchies() {
        // A cycle: 5 -> 6 -> 5.
        let cycle = vec![vec![Scalar::Integer(5), Scalar::Integer(6)], vec![Scalar::Integer(6), Scalar::Integer(5)]];
        assert!(path_of(cycle, Scalar::Integer(5)).expect_err("a cycle is an error").contains("cycle"));

        // A parent that is not an ID of the column.
        let orphan = vec![vec![Scalar::Integer(5), Scalar::Integer(9)]];
        assert!(path_of(orphan, Scalar::Integer(5)).expect_err("an unknown parent is an error").contains("not an ID"));

        // An ID containing the separator cannot be represented in a path.
        let separated = vec![vec![Scalar::String("a|b".into()), Scalar::Blank]];
        // A string hierarchy makes the separator the only invalid input, independent of the order
        // in which type validation and the separator check happen.
        assert!(
            path_of_typed(separated, Scalar::String("a|b".into()), "String").expect_err("a separator in an ID is an error").contains("separator")
        );

        // One ID with two different parents is ambiguous.
        let duplicate = vec![
            vec![Scalar::Integer(5), Scalar::Integer(6)],
            vec![Scalar::Integer(5), Scalar::Integer(7)],
            vec![Scalar::Integer(6), Scalar::Blank],
            vec![Scalar::Integer(7), Scalar::Blank],
        ];
        assert!(path_of(duplicate, Scalar::Integer(5)).expect_err("two parents is an error").contains("more than one parent"));
    }

    /// Evaluates `PATH` for every row of a fresh hierarchy and returns the row paths.
    fn build_paths(rows: Vec<Vec<Scalar>>, id_type: &str, parent_type: &str) -> Vec<Scalar> {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Node".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some(id_type.into()) },
                    ModelColumn { name: "Parent".into(), data_type: Some(parent_type.into()) },
                ],
                rows,
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Node, \"P\", PATH(Node[Id], Node[Parent]))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        table.rows.iter().map(|row| row[2].clone()).collect()
    }

    #[test]
    fn path_rejects_ids_and_parents_that_are_not_text_or_integers() {
        let table = |rows: Vec<Vec<Scalar>>, id_type: &str, parent_type: &str| {
            let mut model = DataModel {
                tables: vec![ModelTable {
                    name: "Node".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some(id_type.into()) },
                        ModelColumn { name: "Parent".into(), data_type: Some(parent_type.into()) },
                    ],
                    rows,
                }],
                relationships: Vec::new(),
                measures: Vec::new(),
            };
            model.parse_formulas().expect("model parses");
            let evaluator = Evaluator::new(&model).expect("evaluator");
            let expr = parse_expression("MAXX(Node, PATH(Node[Id], Node[Parent]))").expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };

        // A decimal ID is not a hierarchy key.
        let error = table(vec![vec![Scalar::Decimal(1.5), Scalar::Blank]], "Double", "Double").expect_err("decimal ID");
        assert!(error.contains("text or an integer"), "{error}");
        // A parent of a different type than its ID is rejected as well.
        let error = table(vec![vec![Scalar::Integer(1), Scalar::String("root".into())]], "Int64", "String").expect_err("mixed types");
        assert!(error.contains("integer like the ID"), "{error}");
        let error = table(vec![vec![Scalar::String("1".into()), Scalar::Integer(1)]], "String", "Int64").expect_err("mixed types");
        assert!(error.contains("text like the ID"), "{error}");
        // The declared column types must agree even when every parent is BLANK.
        let error = table(vec![vec![Scalar::Integer(1), Scalar::Blank]], "Int64", "String").expect_err("mismatched declared types");
        assert!(error.contains("like the ID"), "{error}");
        // An explicitly declared unsupported type is rejected even with a BLANK parent.
        let error = table(vec![vec![Scalar::Integer(1), Scalar::Blank]], "Int64", "Double").expect_err("unsupported declared type");
        assert!(error.contains("text or an integer"), "{error}");
        // Text hierarchies stay valid.
        let paths = build_paths(
            vec![vec![Scalar::String("child".into()), Scalar::String("root".into())], vec![Scalar::String("root".into()), Scalar::Blank]],
            "String",
            "String",
        );
        assert_eq!(paths, vec![Scalar::String("root|child".into()), Scalar::String("root".into())]);
    }

    #[test]
    fn pathcontains_follows_the_model_text_collation() {
        // PATH emits the stored ID spelling; PATHCONTAINS compares its items case-insensitively.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Node".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Parent".into(), data_type: Some("String".into()) },
                ],
                rows: vec![vec![Scalar::String("root".into()), Scalar::Blank], vec![Scalar::String("child".into()), Scalar::String("ROOT".into())]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Node, \"C\", PATHCONTAINS(PATH(Node[Id], Node[Parent]), Node[Parent]))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(table.rows[0][2], Scalar::Boolean(false));
        assert_eq!(table.rows[1][2], Scalar::Boolean(true));
    }

    #[test]
    fn path_reports_a_failed_hierarchy_once_per_row() {
        // A hierarchy with an unknown parent fails the same way for every row: `IFERROR` catches each
        // row's error and the cached validation must not turn into a different failure.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Node".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Parent".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(9)], vec![Scalar::Integer(2), Scalar::Blank]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("ADDCOLUMNS(Node, \"P\", IFERROR(LEN(PATH(Node[Id], Node[Parent])), 0))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        let values: Vec<Scalar> = table.rows.iter().map(|row| row[2].clone()).collect();
        assert_eq!(values, vec![Scalar::Integer(0), Scalar::Integer(0)]);
    }

    #[test]
    fn path_accepts_unqualified_row_context_columns() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Account".into(),
                columns: vec![
                    ModelColumn { name: "AccountKey".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "ParentAccountKey".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Blank], vec![Scalar::Integer(2), Scalar::Integer(1)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SUMX(Account, LEN(PATH([AccountKey], [ParentAccountKey])))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        assert_eq!(evaluator.evaluate(&bound).expect("evaluate"), Scalar::Decimal(4.0));
    }

    #[test]
    fn path_stops_at_an_inner_derived_column_name() {
        let model = DataModel {
            tables: vec![ModelTable {
                name: "Account".into(),
                columns: vec![
                    ModelColumn { name: "AccountKey".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "ParentAccountKey".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Blank], vec![Scalar::Integer(2), Scalar::Integer(1)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        let mut model = model;
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression(
            "SUMX(Account, SUMX(ROW(\"AccountKey\", 99, \"ParentAccountKey\", BLANK()), IFERROR(LEN(PATH([AccountKey], [ParentAccountKey])), 0)))",
        )
        .expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        assert_eq!(evaluator.evaluate(&bound).expect("evaluate").to_number(), Some(0.0));
    }
}
