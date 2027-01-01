//! Integration tests for the table-manipulation grouping functions: `SUMMARIZE`,
//! `SUMMARIZECOLUMNS`, `GROUPBY`, `ADDMISSINGITEMS` and the row selectors.
//!
//! Model (Sales):
//!
//! | Region | Product | Amount | Quantity |
//! |--------|---------|--------|----------|
//! | East   | Widget  |     10 |        2 |
//! | West   | Widget  |     20 |        3 |
//! | East   | Gadget  |     30 |        4 |
//! | East   | Widget  |      5 |        1 |
//! | (Blank)| Gadget  |      7 |        1 |
//! | North  | Gadget  |     50 |        5 |
//!
//! Products: Widget -> Hardware, Gadget -> Devices. Amount totals by region are East 45,
//! North 50, West 20, blank 7 (grand total 122); by product Widget 35, Gadget 87.

mod inner {
    use gridcraft_dax::model::{DataModel, Measure, ModelColumn, ModelTable, Relationship};
    use gridcraft_dax::value::{Scalar, TableValue};
    use gridcraft_dax::{Binder, Evaluator, parse_expression};

    fn column(name: &str, data_type: &str) -> ModelColumn {
        ModelColumn { name: name.into(), data_type: Some(data_type.into()) }
    }

    fn table(name: &str, columns: Vec<ModelColumn>, rows: Vec<Vec<Scalar>>) -> ModelTable {
        ModelTable { name: name.into(), columns, rows }
    }

    fn text(value: &str) -> Scalar {
        Scalar::String(value.into())
    }

    fn int(value: i64) -> Scalar {
        Scalar::Integer(value)
    }

    fn money(value: f64) -> Scalar {
        Scalar::Decimal(value)
    }

    fn model() -> DataModel {
        let mut model = DataModel {
            tables: vec![
                table(
                    "Sales",
                    vec![column("Region", "String"), column("Product", "String"), column("Amount", "Double"), column("Quantity", "Int64")],
                    vec![
                        vec![text("East"), text("Widget"), money(10.0), int(2)],
                        vec![text("West"), text("Widget"), money(20.0), int(3)],
                        vec![text("East"), text("Gadget"), money(30.0), int(4)],
                        vec![text("East"), text("Widget"), money(5.0), int(1)],
                        vec![Scalar::Blank, text("Gadget"), money(7.0), int(1)],
                        vec![text("North"), text("Gadget"), money(50.0), int(5)],
                    ],
                ),
                table(
                    "Products",
                    vec![column("Product", "String"), column("Category", "String")],
                    vec![vec![text("Widget"), text("Hardware")], vec![text("Gadget"), text("Devices")]],
                ),
                table(
                    "Items",
                    vec![column("Item", "String"), column("Rank", "Int64")],
                    vec![vec![text("A"), int(1)], vec![text("B"), int(2)], vec![text("C"), int(3)], vec![text("D"), int(4)]],
                ),
                table(
                    "Levels",
                    vec![
                        column("LevelNumber", "Int64"),
                        column("TotalColumnName", "String"),
                        column("ColumnName", "String"),
                        column("FlagOrder", "Int64"),
                    ],
                    vec![vec![int(1), text(""), text("Item"), int(1)], vec![int(1), text(""), text("Rank"), int(0)]],
                ),
                table(
                    "Nodes",
                    vec![
                        column("Unknown", "Int64"),
                        column("LevelNumber", "Int64"),
                        column("ColumnName", "String"),
                        column("ItemSelected", "String"),
                    ],
                    vec![
                        vec![int(0), int(1), text("Item"), text("A")],
                        vec![int(0), int(1), text("Item"), text("B")],
                        vec![int(0), int(1), text("Item"), text("C")],
                    ],
                ),
                table(
                    "Bounds",
                    vec![
                        column("Unknown", "Int64"),
                        column("LevelNumber", "Int64"),
                        column("ColumnName", "String"),
                        column("BoundaryItemValue", "String"),
                        column("BoundaryType", "Int64"),
                    ],
                    vec![vec![int(0), int(1), text("Item"), text("A"), int(2)], vec![int(0), int(1), text("Item"), text("C"), int(1)]],
                ),
                table(
                    "BoundsStart",
                    vec![
                        column("Unknown", "Int64"),
                        column("LevelNumber", "Int64"),
                        column("ColumnName", "String"),
                        column("BoundaryItemValue", "String"),
                        column("BoundaryType", "Int64"),
                    ],
                    vec![vec![int(0), int(1), text("Item"), text("B"), int(2)], vec![int(0), int(1), text("Item"), text("D"), int(1)]],
                ),
                table(
                    "Scores",
                    vec![column("Team", "String"), column("Score", "Int64")],
                    vec![vec![text("A"), int(10)], vec![text("B"), int(10)], vec![text("C"), int(8)], vec![text("D"), int(5)]],
                ),
            ],
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "Product".into(),
                to_table: "Products".into(),
                to_column: "Product".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: vec![
                Measure { name: "Total Sales".into(), formula: "SUM(Sales[Amount])".into(), table: Some("Sales".into()), format: None, expr: None },
                Measure {
                    name: "Total Quantity".into(),
                    formula: "SUM(Sales[Quantity])".into(),
                    table: Some("Sales".into()),
                    format: None,
                    expr: None,
                },
            ],
        };
        model.parse_formulas().expect("model parses");
        model
    }

    fn eval(source: &str) -> Result<Scalar, String> {
        let model = model();
        let evaluator = Evaluator::new(&model).map_err(|error| error.to_string())?;
        let expr = parse_expression(source).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate(&bound).map_err(|error| error.to_string())
    }

    fn eval_table(source: &str) -> Result<TableValue, String> {
        let model = model();
        let evaluator = Evaluator::new(&model).map_err(|error| error.to_string())?;
        let expr = parse_expression(source).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate_table(&bound).map_err(|error| error.to_string())
    }

    fn header(table: &TableValue) -> Vec<String> {
        table.columns.iter().map(|column| column.name.clone()).collect()
    }

    fn row(table: &TableValue, index: usize) -> Vec<Scalar> {
        table.rows.get(index).cloned().unwrap_or_else(|| panic!("row {index} is missing in {:?}", table.rows))
    }

    fn assert_columns(table: &TableValue, expected: &[&str]) {
        assert_eq!(header(table), expected.iter().map(|name| (*name).to_string()).collect::<Vec<_>>(), "column names/order");
    }

    fn error(source: &str) -> String {
        match eval_table(source) {
            Ok(table) => panic!("{source} should fail, returned {table:?}"),
            Err(message) => message,
        }
    }

    fn scalar_error(source: &str) -> String {
        match eval(source) {
            Ok(value) => panic!("{source} should fail, returned {value:?}"),
            Err(message) => message,
        }
    }

    #[test]
    fn summarize_groups_by_columns_and_evaluates_expressions() {
        let table = eval_table("SUMMARIZE(Sales, Sales[Region], \"Amount\", SUM(Sales[Amount]))").expect("summarize");
        assert_columns(&table, &["Region", "Amount"]);
        assert_eq!(
            table.rows,
            vec![vec![text("East"), money(45.0)], vec![text("North"), money(50.0)], vec![text("West"), money(20.0)], vec![Scalar::Blank, money(7.0)],]
        );
    }

    #[test]
    fn summarize_without_group_columns_returns_distinct_rows() {
        let table = eval_table("SUMMARIZE(Sales)").expect("summarize");
        assert_columns(&table, &["Region", "Product", "Amount", "Quantity"]);
        assert_eq!(table.rows.len(), 6);
        assert_eq!(table.lineage, Some(0));
    }

    #[test]
    fn summarize_rollup_adds_subtotals_and_grand_total() {
        let table = eval_table("SUMMARIZE(Sales, ROLLUP(Sales[Region], Sales[Product]), \"Amount\", SUM(Sales[Amount]))").expect("rollup");
        assert_columns(&table, &["Region", "Product", "Amount"]);
        assert_eq!(
            table.rows,
            vec![
                vec![text("East"), text("Gadget"), money(30.0)],
                vec![text("East"), text("Widget"), money(15.0)],
                vec![text("East"), Scalar::Blank, money(45.0)],
                vec![text("North"), text("Gadget"), money(50.0)],
                vec![text("North"), Scalar::Blank, money(50.0)],
                vec![text("West"), text("Widget"), money(20.0)],
                vec![text("West"), Scalar::Blank, money(20.0)],
                vec![Scalar::Blank, text("Gadget"), money(7.0)],
                vec![Scalar::Blank, Scalar::Blank, money(7.0)],
                vec![Scalar::Blank, Scalar::Blank, money(122.0)],
            ]
        );
    }

    #[test]
    fn summarize_rollupgroup_selects_its_columns_without_subtotals() {
        // The catalog validates ROLLUP arguments as plain column references, so a ROLLUPGROUP is
        // only reachable as a group-by argument of its own; it then just contributes its columns.
        let table = eval_table("SUMMARIZE(Sales, ROLLUPGROUP(Sales[Region], Sales[Product]), \"Amount\", SUM(Sales[Amount]))").expect("rollupgroup");
        assert_columns(&table, &["Region", "Product", "Amount"]);
        assert_eq!(table.rows.len(), 5, "no subtotal rows without ROLLUP");
        assert_eq!(table.rows[0], vec![text("East"), text("Gadget"), money(30.0)]);
    }

    #[test]
    fn summarize_accepts_related_table_columns() {
        let table = eval_table("SUMMARIZE(Sales, Products[Category], \"Amount\", SUM(Sales[Amount]))").expect("related grouping");
        assert_columns(&table, &["Category", "Amount"]);
        assert_eq!(table.rows, vec![vec![text("Devices"), money(87.0)], vec![text("Hardware"), money(35.0)]]);
    }

    #[test]
    fn summarize_related_columns_share_one_relationship_lookup() {
        // Both group columns hop through Sales -> Products for every source row; repeated and
        // out-of-order keys must still land in their single (Category, Product) group.
        let table = eval_table("SUMMARIZE(Sales, Products[Category], Products[Product], \"Amount\", SUM(Sales[Amount]))").expect("related columns");
        assert_columns(&table, &["Category", "Product", "Amount"]);
        assert_eq!(table.rows, vec![vec![text("Devices"), text("Gadget"), money(87.0)], vec![text("Hardware"), text("Widget"), money(35.0)]]);
    }

    #[test]
    fn summarize_groups_through_a_multi_hop_relationship_chain() {
        let mut model = DataModel {
            tables: vec![
                table(
                    "Sales",
                    vec![column("ProductKey", "Int64"), column("Amount", "Double")],
                    vec![vec![int(1), money(10.0)], vec![int(2), money(20.0)], vec![int(3), money(30.0)], vec![int(9), money(5.0)]],
                ),
                table(
                    "Product",
                    vec![column("ProductKey", "Int64"), column("CategoryKey", "Int64")],
                    vec![vec![int(1), int(10)], vec![int(2), int(20)], vec![int(3), int(10)]],
                ),
                table(
                    "Category",
                    vec![column("CategoryKey", "Int64"), column("Category", "String")],
                    vec![vec![int(10), text("Hardware")], vec![int(20), text("Devices")]],
                ),
            ],
            relationships: vec![
                Relationship {
                    from_table: "Sales".into(),
                    from_column: "ProductKey".into(),
                    to_table: "Product".into(),
                    to_column: "ProductKey".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "Product".into(),
                    from_column: "CategoryKey".into(),
                    to_table: "Category".into(),
                    to_column: "CategoryKey".into(),
                    bidirectional: false,
                    inactive: false,
                },
            ],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SUMMARIZE(Sales, Category[Category], \"Amount\", SUM(Sales[Amount]))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let result = evaluator.evaluate_table(&bound).expect("two-hop summarize");
        assert_columns(&result, &["Category", "Amount"]);
        assert_eq!(result.rows, vec![vec![text("Devices"), money(20.0)], vec![text("Hardware"), money(40.0)], vec![Scalar::Blank, money(5.0)]]);
    }

    #[test]
    fn summarize_keeps_alternative_multi_hop_relationship_chains() {
        let mut model = DataModel {
            tables: vec![
                table(
                    "Sales",
                    vec![column("LeftKey", "Int64"), column("RightKey", "Int64"), column("Amount", "Double")],
                    vec![vec![int(99), int(2), money(10.0)]],
                ),
                table("Left", vec![column("K", "Int64"), column("TargetK", "Int64")], vec![vec![int(99), int(999)]]),
                table("Right", vec![column("K", "Int64"), column("TargetK", "Int64")], vec![vec![int(2), int(20)]]),
                table("Target", vec![column("K", "Int64"), column("Label", "String")], vec![vec![int(20), text("Valid")]]),
            ],
            relationships: vec![
                Relationship {
                    from_table: "Sales".into(),
                    from_column: "LeftKey".into(),
                    to_table: "Left".into(),
                    to_column: "K".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "Left".into(),
                    from_column: "TargetK".into(),
                    to_table: "Target".into(),
                    to_column: "K".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "Sales".into(),
                    from_column: "RightKey".into(),
                    to_table: "Right".into(),
                    to_column: "K".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "Right".into(),
                    from_column: "TargetK".into(),
                    to_table: "Target".into(),
                    to_column: "K".into(),
                    bidirectional: false,
                    inactive: false,
                },
            ],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr =
            parse_expression("SUMMARIZE(Sales, Target[Label], \"Amount\", SUM(Sales[Amount]), \"S\", SELECTEDVALUE(Target[Label]))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let result = evaluator.evaluate_table(&bound).expect("alternative chains");
        assert_columns(&result, &["Label", "Amount", "S"]);
        assert_eq!(result.rows, vec![vec![text("Valid"), money(10.0), text("Valid")]]);
    }

    #[test]
    fn summarize_applies_group_rows_from_recorded_origins_without_lineage() {
        // The filtered SUMMARIZECOLUMNS input has column origins but no one table lineage; its
        // own rows must still restrict the group, so Gadget rows cannot leak into East's amount.
        let result = eval_table(
            "SUMMARIZE(FILTER(SUMMARIZECOLUMNS(Sales[Region], Sales[Product]), Sales[Product] = \"Widget\"), Sales[Region], \"A\", SUM(Sales[Amount]))",
        )
        .expect("filtered summarize");
        assert_columns(&result, &["Region", "A"]);
        assert_eq!(result.rows, vec![vec![text("East"), money(15.0)], vec![text("West"), money(20.0)]]);
    }

    #[test]
    fn summarize_columns_evaluates_a_volatile_filter_argument_once() {
        // The same TREATAS argument feeds the group and measure contexts; evaluating RANDBETWEEN
        // twice could select different Other values and produce an empty group.
        let mut model = DataModel {
            tables: vec![table("T", vec![column("Flag", "Int64"), column("Other", "Int64")], vec![vec![int(1), int(1)], vec![int(2), int(2)]])],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SUMMARIZECOLUMNS(T[Flag], TREATAS({RANDBETWEEN(1, 2)}, T[Other]), \"N\", COUNTROWS(T))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        for run in 0..32 {
            let result = evaluator.evaluate_table(&bound).expect("evaluates");
            assert_eq!(result.rows.len(), 1, "run {run}: {:?}", result.rows);
            assert_eq!(result.rows[0][1], Scalar::Integer(1), "run {run}: {:?}", result.rows);
        }
    }

    #[test]
    fn summarize_rejects_malformed_argument_lists() {
        assert!(error("SUMMARIZE(Sales, Sales[Region], \"Amount\")").contains("needs an expression"));
        assert!(error("SUMMARIZE(Sales, \"Amount\", SUM(Sales[Amount]), Sales[Region])").contains("must come before"));
        assert!(error("SUMMARIZE(Sales, ROLLUP(Sales[Region]), ROLLUP(Sales[Product]))").contains("single ROLLUP"));
        assert!(error("SUMMARIZE(Sales, 1)").contains("must be a column reference"));
    }

    #[test]
    fn summarize_columns_cross_joins_groups_and_drops_blank_rows() {
        let table = eval_table("SUMMARIZECOLUMNS(Sales[Product], Sales[Region], \"Amount\", SUM(Sales[Amount]))").expect("summarize columns");
        assert_columns(&table, &["Product", "Region", "Amount"]);
        assert_eq!(
            table.rows,
            vec![
                vec![text("Gadget"), text("East"), money(30.0)],
                vec![text("Gadget"), text("North"), money(50.0)],
                vec![text("Gadget"), Scalar::Blank, money(7.0)],
                vec![text("Widget"), text("East"), money(15.0)],
                vec![text("Widget"), text("West"), money(20.0)],
            ],
            "combinations with a blank measure are dropped"
        );
    }

    #[test]
    fn summarize_columns_requires_a_group_column() {
        assert!(error("SUMMARIZECOLUMNS()").contains("at least one group-by column"));
        assert!(error("SUMMARIZECOLUMNS(Sales[Region], Sales[Region])").contains("more than once"));
        assert!(error("SUMMARIZECOLUMNS(Sales[Region], \"Amount\")").contains("needs an expression"));
    }

    #[test]
    fn summarize_columns_ignore_keeps_rows_only_for_other_expressions() {
        // A conditional expression is blank outside its own product group, so the blank-row test
        // decides which product rows survive.
        let plain = eval_table(
            "SUMMARIZECOLUMNS(Sales[Product], \"Widget\", IF(Sales[Product] = \"Widget\", SUM(Sales[Amount])), \
         \"Gadget\", IF(Sales[Product] = \"Gadget\", SUM(Sales[Amount])))",
        )
        .expect("plain");
        assert_eq!(
            plain.rows,
            vec![vec![text("Gadget"), Scalar::Blank, money(87.0)], vec![text("Widget"), money(35.0), Scalar::Blank],],
            "both products have a non-blank measure"
        );

        let ignored = eval_table(
            "SUMMARIZECOLUMNS(Sales[Product], \"Widget\", IF(Sales[Product] = \"Widget\", SUM(Sales[Amount])), \
         \"Gadget\", IGNORE(IF(Sales[Product] = \"Gadget\", SUM(Sales[Amount]))))",
        )
        .expect("ignored");
        assert_columns(&ignored, &["Product", "Widget", "Gadget"]);
        assert_eq!(ignored.rows, vec![vec![text("Widget"), money(35.0), Scalar::Blank]], "IGNORE does not keep the Gadget row");
    }

    #[test]
    fn summarize_columns_nonvisual_filter_does_not_restrict_measures() {
        let filter = "FILTER(VALUES(Sales[Product]), Sales[Product] = \"Widget\")";
        let visual = eval_table(&format!("SUMMARIZECOLUMNS(Sales[Region], {filter}, \"Amount\", SUM(Sales[Amount]))")).expect("visual");
        assert_eq!(visual.rows, vec![vec![text("East"), money(15.0)], vec![text("West"), money(20.0)]]);

        let non_visual =
            eval_table(&format!("SUMMARIZECOLUMNS(Sales[Region], NONVISUAL({filter}), \"Amount\", SUM(Sales[Amount]))")).expect("nonvisual");
        assert_eq!(non_visual.rows, vec![vec![text("East"), money(45.0)], vec![text("West"), money(20.0)]]);
    }

    #[test]
    fn summarize_columns_table_filter_restricts_the_group_column_domain() {
        let table = eval_table(
            "SUMMARIZECOLUMNS(Sales[Region], FILTER(VALUES(Sales[Product]), Sales[Product] = \"Widget\"), \"Amount\", SUM(Sales[Amount]))",
        )
        .expect("filtered");
        assert_columns(&table, &["Region", "Amount"]);
        assert_eq!(table.rows, vec![vec![text("East"), money(15.0)], vec![text("West"), money(20.0)]]);
    }

    #[test]
    fn summarize_columns_filter_matches_with_dax_equality_semantics() {
        // `Amount` is stored as Decimal; the integer literal must still select the 10.0 rows.
        let numeric = eval_table("SUMMARIZECOLUMNS(Sales[Region], Sales[Amount] = 10, \"Amount\", SUM(Sales[Amount]))").expect("numeric filter");
        assert_columns(&numeric, &["Region", "Amount"]);
        assert_eq!(numeric.rows, vec![vec![text("East"), money(10.0)]]);

        // Text compares ignoring case: `"east"` selects the stored `"East"` value.
        let textual = eval_table("SUMMARIZECOLUMNS(Sales[Region], Sales[Region] = \"east\", \"Amount\", SUM(Sales[Amount]))").expect("text filter");
        assert_columns(&textual, &["Region", "Amount"]);
        assert_eq!(textual.rows, vec![vec![text("East"), money(45.0)]]);
    }

    #[test]
    fn summarize_columns_accepts_treatas_and_multi_filter_forms() {
        let table = eval_table("SUMMARIZECOLUMNS(Sales[Region], TREATAS({\"East\", \"West\"}, Sales[Region]), \"Amount\", SUM(Sales[Amount]))")
            .expect("treatas");
        assert_eq!(table.rows, vec![vec![text("East"), money(45.0)], vec![text("West"), money(20.0)]]);

        let non_visual = eval_table("SUMMARIZECOLUMNS(Sales[Region], NONVISUAL(TREATAS({\"East\"}, Sales[Region])), \"Amount\", SUM(Sales[Amount]))")
            .expect("nonvisual treatas");
        assert_eq!(non_visual.rows, vec![vec![text("East"), money(45.0)]]);
    }

    #[test]
    fn summarize_columns_intersects_sibling_single_column_filters() {
        // Both arguments restrict Sales[Region]; ANDing them admits no row in either order.
        let east_then_west =
            eval_table("SUMMARIZECOLUMNS(Sales[Region], Sales[Region] = \"East\", TREATAS({\"West\"}, Sales[Region]))").expect("east then west");
        let west_then_east =
            eval_table("SUMMARIZECOLUMNS(Sales[Region], TREATAS({\"West\"}, Sales[Region]), Sales[Region] = \"East\")").expect("west then east");
        assert!(east_then_west.rows.is_empty(), "{:?}", east_then_west.rows);
        assert_eq!(west_then_east.rows, east_then_west.rows);
    }

    #[test]
    fn summarize_columns_rollup_adds_subtotal_rows_with_flags() {
        let table = eval_table("SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(Sales[Region], \"RegionTotal\"), \"Amount\", SUM(Sales[Amount]))")
            .expect("rollupaddissubtotal");
        assert_columns(&table, &["Region", "RegionTotal", "Amount"]);
        assert_eq!(
            table.rows,
            vec![
                vec![text("East"), Scalar::Boolean(false), money(45.0)],
                vec![text("North"), Scalar::Boolean(false), money(50.0)],
                vec![text("West"), Scalar::Boolean(false), money(20.0)],
                vec![Scalar::Blank, Scalar::Boolean(false), money(7.0)],
                vec![Scalar::Blank, Scalar::Boolean(true), money(122.0)],
            ]
        );
    }

    #[test]
    fn summarize_columns_rollup_multiple_levels_and_dimensions() {
        // The catalog's variadic overload only accepts more than one (column, name) pair when a
        // leading table filter is present, so the no-op grand-total filter is spelled out here.
        let table = eval_table(
            "SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(VALUES(Sales[Region]), Sales[Region], \"RegionTotal\", Sales[Product], \"ProductTotal\"), \
         \"Amount\", SUM(Sales[Amount]))",
        )
        .expect("two levels");
        assert_columns(&table, &["Region", "Product", "RegionTotal", "ProductTotal", "Amount"]);
        assert_eq!(table.rows.len(), 10);
        assert_eq!(
            row(&table, 2),
            vec![text("East"), Scalar::Blank, Scalar::Boolean(false), Scalar::Boolean(true), money(45.0)],
            "per-region subtotal: only the product level is rolled up"
        );
        assert_eq!(row(&table, 9), vec![Scalar::Blank, Scalar::Blank, Scalar::Boolean(true), Scalar::Boolean(true), money(122.0)], "grand total");

        let independent = eval_table(
            "SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(Sales[Region], \"RegionTotal\"), ROLLUPADDISSUBTOTAL(Sales[Product], \"ProductTotal\"), \
         \"Amount\", SUM(Sales[Amount]))",
        )
        .expect("two dimensions");
        assert_columns(&independent, &["Region", "Product", "RegionTotal", "ProductTotal", "Amount"]);
        assert_eq!(independent.rows.len(), 12, "detail rows plus both partial subtotals and the grand total");
        assert!(
            independent.rows.iter().any(|row| row[3] == Scalar::Boolean(true) && row[2] == Scalar::Boolean(false)),
            "product subtotals keep the region level"
        );
        assert!(independent.rows.iter().any(|row| row[2] == Scalar::Boolean(true) && row[3] == Scalar::Boolean(false)));
        assert_eq!(row(&independent, 11), vec![Scalar::Blank, Scalar::Blank, Scalar::Boolean(true), Scalar::Boolean(true), money(122.0)]);
    }

    #[test]
    fn summarize_columns_allows_an_aggregate_only_call() {
        // No group-by column: one candidate row, kept when the aggregate is nonblank.
        let table = eval_table("SUMMARIZECOLUMNS(\"Total\", SUM(Sales[Amount]))").expect("aggregate-only");
        assert_columns(&table, &["Total"]);
        assert_eq!(table.rows, vec![vec![money(122.0)]]);

        let blank = eval_table("SUMMARIZECOLUMNS(\"Total\", CALCULATE(SUM(Sales[Amount]), Sales[Region] = \"Nowhere\"))").expect("blank aggregate");
        assert!(blank.rows.is_empty(), "a blank aggregate returns no row");
    }

    #[test]
    fn groupby_groups_a_derived_input_column() {
        // The input table adds a column the model does not have; the unqualified group reference
        // resolves against the input table, not the model scope.
        let table = eval_table(
            "GROUPBY(SUMMARIZECOLUMNS(Sales[Region], \"Widget\", CALCULATE(SUM(Sales[Amount]), Sales[Product] = \"Widget\")), \
         [Widget], \"Rows\", COUNTROWS(CURRENTGROUP()))",
        )
        .expect("groupby a derived column");
        assert_columns(&table, &["Widget", "Rows"]);
        assert_eq!(table.rows, vec![vec![money(15.0), Scalar::Integer(1)], vec![money(20.0), Scalar::Integer(1)]]);
    }

    #[test]
    fn groupby_unqualified_column_keeps_the_input_origin() {
        let grouped = eval_table("GROUPBY(SUMMARIZECOLUMNS(Sales[Region]), [Region], \"Rows\", COUNTROWS(CURRENTGROUP()))")
            .expect("unqualified group over a summary");
        assert_eq!(grouped.column_origin(grouped.column_index("Region").expect("Region column")), Some((0, 0)));
        let outer =
            eval_table("GROUPBY(GROUPBY(SUMMARIZECOLUMNS(Sales[Region]), [Region]), Sales[Region])").expect("qualified group over the derived group");
        assert_eq!(outer.rows.len(), 4);
    }

    #[test]
    fn groupby_groups_a_summarized_result_by_its_source_column() {
        // The intermediate table keeps the source column names but no lineage; the documented pattern
        // groups it by the qualified source column.
        let table = eval_table(
            "GROUPBY(SUMMARIZECOLUMNS(Sales[Region], \"Amount\", SUM(Sales[Amount])), Sales[Region], \"Rows\", COUNTROWS(CURRENTGROUP()))",
        )
        .expect("groupby a summarized input by its source column");
        assert_columns(&table, &["Region", "Rows"]);
        assert_eq!(
            table.column(table.column_index("Region").expect("Region column")),
            vec![text("East"), text("North"), text("West"), Scalar::Blank],
            "the summary keeps the Sales regions, including the blank group"
        );
        // The summary keeps the Sales identity, so a qualified column of another table is rejected
        // even though the intermediate table has no lineage.
        let error = eval_table(
            "GROUPBY(SUMMARIZECOLUMNS(Products[Category], \"Amount\", SUM(Sales[Amount])), Sales[Region], \"Rows\", COUNTROWS(CURRENTGROUP()))",
        )
        .expect_err("unrelated qualified column");
        assert!(error.contains("not available"), "{error}");

        // Same-name control: an unrelated column spelled exactly like the summarized source column must
        // still be rejected, so a return to the name-only lookup would fail this.
        let mut model = model();
        model.tables.push(ModelTable { name: "Other".into(), columns: vec![column("Region", "String")], rows: vec![vec![text("Elsewhere")]] });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression(
            "GROUPBY(SUMMARIZECOLUMNS(Sales[Region], \"Amount\", SUM(Sales[Amount])), Other[Region], \"Rows\", COUNTROWS(CURRENTGROUP()))",
        )
        .expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("a same-named unrelated column is not the summarized source");
        assert!(error.message.contains("not available"), "{error}");
    }

    #[test]
    fn summarize_rejects_a_qualified_column_of_an_unrelated_table() {
        // `Other[Region]` shares its name with `Sales[Region]` but has no relationship to the
        // summarized table, so it must not borrow the Sales column.
        let mut model = model();
        model.tables.push(ModelTable { name: "Other".into(), columns: vec![column("Region", "String")], rows: vec![vec![text("Elsewhere")]] });
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SUMMARIZE(Sales, Other[Region])").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("unrelated qualified column");
        assert!(error.message.contains("not available"), "{error}");
    }

    #[test]
    fn summarize_columns_rollupgroup_contributes_its_columns() {
        let table = eval_table("SUMMARIZECOLUMNS(ROLLUPGROUP(Sales[Region], Sales[Product]), \"Amount\", SUM(Sales[Amount]))").expect("rollupgroup");
        assert_columns(&table, &["Region", "Product", "Amount"]);
        assert_eq!(table.rows.len(), 5, "one row per non-blank region/product combination");
        assert_eq!(table.rows[0], vec![text("East"), text("Gadget"), money(30.0)]);
    }

    #[test]
    fn groupby_aggregates_the_current_group() {
        let table = eval_table("GROUPBY(Sales, Sales[Region], \"Amount\", SUMX(CURRENTGROUP(), Sales[Amount]))").expect("groupby");
        assert_columns(&table, &["Region", "Amount"]);
        assert_eq!(
            table.rows,
            vec![vec![text("East"), money(45.0)], vec![text("North"), money(50.0)], vec![text("West"), money(20.0)], vec![Scalar::Blank, money(7.0)],]
        );

        let counted = eval_table("GROUPBY(Sales, Sales[Product], \"Rows\", COUNTROWS(CURRENTGROUP()))").expect("countrows");
        assert_eq!(counted.rows, vec![vec![text("Gadget"), int(3)], vec![text("Widget"), int(3)]]);

        let distinct = eval_table("GROUPBY(Sales)").expect("distinct rows");
        assert_eq!(distinct.rows.len(), 6, "GROUPBY without group columns returns the distinct rows");
    }

    #[test]
    fn summarize_columns_performs_context_transition() {
        // Inside the row context of Sales each row filters all its columns, so only its own product
        // remains in a nested SUMMARIZECOLUMNS. Without context transition every row would see two.
        assert_eq!(eval("MAXX(Sales, COUNTROWS(SUMMARIZECOLUMNS(Sales[Product])))"), Ok(int(1)));
    }

    #[test]
    fn currentgroup_is_only_valid_inside_groupby() {
        assert!(error("CURRENTGROUP()").contains("only valid inside GROUPBY"));
        assert!(scalar_error("GROUPBY(Sales, Sales[Region])").contains("returns a table"));
        assert!(
            error("GROUPBY(Sales, ROLLUP(Sales[Region]))").contains("column reference"),
            "the catalog rejects ROLLUP as a GROUPBY column before evaluation"
        );
    }

    #[test]
    fn addmissingitems_adds_rows_for_missing_combinations() {
        let table = eval_table(
            "ADDMISSINGITEMS(Sales[Region], SUMMARIZECOLUMNS(Sales[Region], \"Amount\", \
         CALCULATE(SUM(Sales[Amount]), Sales[Product] = \"Widget\")), Sales[Region])",
        )
        .expect("addmissingitems");
        assert_columns(&table, &["Region", "Amount"]);
        assert_eq!(
            table.rows,
            vec![
                vec![text("East"), money(15.0)],
                vec![text("West"), money(20.0)],
                vec![text("North"), Scalar::Blank],
                vec![Scalar::Blank, Scalar::Blank],
            ]
        );
    }

    #[test]
    fn addmissingitems_restores_the_missing_grand_total() {
        let table = eval_table(
            "ADDMISSINGITEMS(Sales[Region], SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(Sales[Region], \"GT\"), \"Amount\", BLANK()), \
         ROLLUPISSUBTOTAL(Sales[Region], [GT]))",
        )
        .expect("missing grand total");
        assert!(table.rows.iter().any(|row| row[0].is_blank() && row[1] == Scalar::Boolean(true)), "{:?}", table.rows);
    }

    #[test]
    fn rollup_subtotal_grand_filter_does_not_restrict_detail_restore() {
        let table = eval_table(
            "ADDMISSINGITEMS(Sales[Region], SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(Sales[Region], \"IsRegionTotal\"), \"Amount\", \
         CALCULATE(SUM(Sales[Amount]), Sales[Product] = \"Widget\")), \
         ROLLUPISSUBTOTAL(TREATAS({\"East\"}, Sales[Region]), Sales[Region], [IsRegionTotal]))",
        )
        .expect("grand filter scope");
        assert!(table.rows.iter().any(|row| row[0] == text("North") && row[1] == Scalar::Boolean(false)), "{:?}", table.rows);
        assert!(
            table.rows.iter().any(|row| row[0].is_blank() && row[1] == Scalar::Boolean(false)),
            "the real blank detail member is restored: {:?}",
            table.rows
        );
    }

    #[test]
    fn addmissingitems_restores_independent_rollup_dimension_subtotals() {
        let table = eval_table(
            "ADDMISSINGITEMS(Sales[Region], Sales[Product], \
             SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(Sales[Region], \"R\"), ROLLUPADDISSUBTOTAL(Sales[Product], \"P\"), \"Amount\", BLANK()), \
             ROLLUPISSUBTOTAL(Sales[Region], [R]), ROLLUPISSUBTOTAL(Sales[Product], [P]))",
        )
        .expect("independent rollup subtotals");
        assert!(
            table
                .rows
                .iter()
                .any(|row| row[0].is_blank() && row[1] == text("Widget") && row[2] == Scalar::Boolean(true) && row[3] == Scalar::Boolean(false)),
            "the Product-only subtotal must be restored: {:?}",
            table.rows
        );
    }

    #[test]
    fn addmissingitems_marks_rollup_subtotal_columns() {
        let table = eval_table(
            "ADDMISSINGITEMS(Sales[Region], SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(Sales[Region], \"IsRegionTotal\"), \"Amount\", \
         CALCULATE(SUM(Sales[Amount]), Sales[Product] = \"Widget\")), ROLLUPISSUBTOTAL(Sales[Region], [IsRegionTotal]))",
        )
        .expect("addmissingitems subtotals");
        assert_columns(&table, &["Region", "IsRegionTotal", "Amount"]);
        assert_eq!(
            table.rows,
            vec![
                vec![text("East"), Scalar::Boolean(false), money(15.0)],
                vec![text("West"), Scalar::Boolean(false), money(20.0)],
                vec![Scalar::Blank, Scalar::Boolean(true), money(35.0)],
                vec![text("North"), Scalar::Boolean(false), Scalar::Blank],
                // The subtotal row's blank Region does not hide the real blank member, and an added
                // missing item is a detail row, so its flag is FALSE.
                vec![Scalar::Blank, Scalar::Boolean(false), Scalar::Blank],
            ]
        );
    }

    #[test]
    fn ignore_and_nonvisual_pass_their_argument_through() {
        let plain = eval_table("VALUES(Sales[Region])").expect("values");
        let ignored = eval_table("IGNORE(VALUES(Sales[Region]))").expect("ignore");
        assert_eq!(ignored, plain);
        let non_visual = eval_table("NONVISUAL(Sales)").expect("nonvisual");
        assert_eq!(non_visual.rows.len(), 6);
        assert_eq!(eval("IGNORE(1 + 2)"), Ok(int(3)));
    }

    #[test]
    fn rollup_companions_are_rejected_outside_their_host() {
        assert!(error("ROLLUP(Sales[Region])").contains("only valid as a SUMMARIZE"));
        assert!(error("ROLLUPGROUP(Sales[Region])").contains("only valid inside ROLLUP"));
        assert!(scalar_error("ROLLUPADDISSUBTOTAL(Sales[Region], \"X\")").contains("only valid inside SUMMARIZECOLUMNS"));
        assert!(scalar_error("ROLLUPISSUBTOTAL(Sales[Region], [Total])").contains("only valid inside ADDMISSINGITEMS"));
        assert!(scalar_error("SUMMARIZECOLUMNS(Sales[Region])").contains("returns a table"));
    }

    #[test]
    fn topnskip_skips_then_takes_ordered_rows() {
        let table = eval_table("TOPNSKIP(2, 1, Sales, Sales[Amount], 0)").expect("topnskip");
        assert_columns(&table, &["Region", "Product", "Amount", "Quantity"]);
        assert_eq!(
            table.rows.iter().map(|row| row[2].clone()).collect::<Vec<_>>(),
            vec![money(30.0), money(20.0)],
            "descending by Amount: 50 is skipped, then 30 and 20"
        );

        let ascending = eval_table("TOPNSKIP(2, 1, Sales, Sales[Amount], 1)").expect("ascending");
        assert_eq!(ascending.rows.iter().map(|row| row[2].clone()).collect::<Vec<_>>(), vec![money(7.0), money(10.0)]);

        // A bare `ASC`/`DESC` binds as a keyword; it is an order argument, not a sort key, so the
        // selection is the same as with the numeric spelling.
        let keyword_ascending = eval_table("TOPNSKIP(2, 1, Sales, Sales[Amount], ASC)").expect("keyword ascending");
        assert_eq!(keyword_ascending.rows, ascending.rows);
        let keyword_descending = eval_table("TOPNSKIP(2, 1, Sales, Sales[Amount], DESC)").expect("keyword descending");
        assert_eq!(keyword_descending.rows, table.rows);
    }

    #[test]
    fn topnskip_accepts_function_form_direction_flags() {
        // `TRUE()`/`FALSE()` in the direction slot are order flags, not another sort key.
        let ascending = eval_table("TOPNSKIP(2, 1, Sales, Sales[Amount], 1)").expect("numeric ascending");
        let call_ascending = eval_table("TOPNSKIP(2, 1, Sales, Sales[Amount], TRUE())").expect("function ascending");
        assert_eq!(call_ascending.rows, ascending.rows);
        let descending = eval_table("TOPNSKIP(2, 1, Sales, Sales[Amount], 0)").expect("numeric descending");
        let call_descending = eval_table("TOPNSKIP(2, 1, Sales, Sales[Amount], FALSE())").expect("function descending");
        assert_eq!(call_descending.rows, descending.rows);
    }

    #[test]
    fn topnskip_returns_exactly_the_requested_rows() {
        let empty = eval_table("TOPNSKIP(0, 0, Scores, Scores[Score], 0)").expect("zero rows");
        assert!(empty.rows.is_empty());
        assert_eq!(header(&empty), vec!["Team".to_string(), "Score".to_string()]);

        // Equal keys do not expand the result by default: a one-row request returns one row even
        // though two rows tie at 10.
        let first = eval_table("TOPNSKIP(1, 0, Scores, Scores[Score], 0)").expect("first row");
        assert_eq!(first.rows, vec![vec![text("A"), int(10)]]);

        // Only an explicit `Equal` returns every row tied at the N-th row.
        let equal = eval_table("TOPNSKIP(1, 0, Scores, Scores[Score], 0, \"Equal\")").expect("equal mode");
        assert_eq!(equal.rows, vec![vec![text("A"), int(10)], vec![text("B"), int(10)]]);

        // An explicit `Skip` counts rows, so only A is returned.
        let exact = eval_table("TOPNSKIP(1, 0, Scores, Scores[Score], 0, \"Skip\")").expect("rows mode");
        assert_eq!(exact.rows, vec![vec![text("A"), int(10)]]);

        let skip = eval_table("TOPNSKIP(1, 2, Scores, Scores[Score], 0)").expect("skip rows");
        assert_eq!(skip.rows, vec![vec![text("C"), int(8)]]);
    }

    #[test]
    fn topnskip_skips_grouped_inputs_without_lineage() {
        // `SUMMARIZE` records its column origins but no table-wide lineage. Skipping rows from a
        // grouped result is still well-defined, and the extension `[Total]` is the documented sort
        // key for such a table, so the skip must not be rejected for the missing lineage.
        let table =
            eval_table("TOPNSKIP(1, 1, SUMMARIZE(Sales, Sales[Region], \"Total\", SUM(Sales[Amount])), [Total], 0)").expect("grouped topnskip");
        assert_columns(&table, &["Region", "Total"]);
        assert_eq!(table.rows, vec![vec![text("East"), money(45.0)]], "totals descending: 50 is skipped, then 45");
    }

    #[test]
    fn topnperlevel_returns_rows_per_level_with_restart_indicators() {
        let table = eval_table("TOPNPERLEVEL(2, Items, Levels, Nodes, Bounds, \"Restart\")").expect("topnperlevel");
        assert_columns(&table, &["Item", "Rank", "Restart"]);
        assert_eq!(table.rows, vec![vec![text("A"), int(1), Scalar::Blank], vec![text("B"), int(2), int(2)]]);

        let started = eval_table("TOPNPERLEVEL(5, Items, Levels, Nodes, BoundsStart, \"Restart\")").expect("bounded start");
        assert_eq!(started.rows, vec![vec![text("B"), int(2), int(1)], vec![text("C"), int(3), Scalar::Blank]]);
    }

    #[test]
    fn topnperlevel_restart_column_stays_derived_in_groupby() {
        let table = eval_table("GROUPBY(TOPNPERLEVEL(2, ALL(Items[Item]), Levels, Nodes, Bounds, \"Rank\"), [Rank])").expect("groupby topnperlevel");
        assert_columns(&table, &["Rank"]);
        assert!(table.column_origin(0).is_none(), "the restart indicator is derived, not Items[Rank]");
        let qualified = eval_table("GROUPBY(TOPNPERLEVEL(2, ALL(Items[Item]), Levels, Nodes, Bounds, \"Rank\"), Items[Rank])")
            .expect("groupby topnperlevel qualified");
        assert_columns(&qualified, &["Rank"]);
        assert!(qualified.column_origin(0).is_none(), "a qualified reference must keep the derived slot derived");
    }

    #[test]
    fn topnskip_literal_in_an_order_expression_slot_is_a_sort_key() {
        // The literal `1` after the direction is a constant sort key, not a direction for `[Score]`:
        // Score still sorts descending (A and B tie at 10, A first); reading it as ASC would return D (5).
        let table = eval_table("TOPNSKIP(1, 0, Scores, Scores[Score], DESC, 1, ASC)").expect("topnskip pair sequence");
        assert_eq!(table.rows, vec![vec![text("A"), int(10)]]);
    }

    #[test]
    fn rollupgroup_inside_rollupissubtotal_rolls_one_shared_level() {
        let table = eval_table(
            "ADDMISSINGITEMS(Sales[Region], Sales[Product], \
             SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(ROLLUPGROUP(Sales[Region], Sales[Product]), \"GT\"), \"Amount\", BLANK()), \
             ROLLUPISSUBTOTAL(ROLLUPGROUP(Sales[Region], Sales[Product]), [GT]))",
        )
        .expect("ROLLUPGROUP subtotal level");
        assert_columns(&table, &["Region", "Product", "GT", "Amount"]);
        // The grouped level has one shared flag: its grand total row is present and no partial
        // subtotal exists between Region and Product.
        assert!(
            table.rows.iter().any(|row| row[0].is_blank() && row[1].is_blank() && row[2] == Scalar::Boolean(true)),
            "the grouped level's grand total is restored: {:?}",
            table.rows
        );
        assert!(
            table.rows.iter().all(|row| row[2] == Scalar::Boolean(false) || (row[0].is_blank() && row[1].is_blank())),
            "no subtotal is introduced between grouped columns: {:?}",
            table.rows
        );
    }

    #[test]
    fn groupby_prefers_the_exact_model_origin_over_a_derived_namesake() {
        let table = eval_table("GROUPBY(CROSSJOIN(SUMMARIZE(Sales, \"Region\", 1), SUMMARIZE(Sales, Sales[Region])), Sales[Region])")
            .expect("qualified model origin");
        assert_eq!(table.rows.len(), 4);
    }

    #[test]
    fn keyed_summarize_replaces_the_inherited_source_filter() {
        let table = eval_table(
            "CALCULATETABLE(SUMMARIZE(FILTER(ALL(Sales), Sales[Amount] = 20), Sales[Region], \"N\", COUNTROWS(Sales)), Sales[Amount] = 10)",
        )
        .expect("keyed summarize");
        assert_eq!(table.rows, vec![vec![text("West"), int(1)]]);
    }

    #[test]
    fn aggregate_only_summarize_replaces_the_inherited_filter() {
        let aggregate =
            eval_table("CALCULATETABLE(SUMMARIZE(FILTER(ALL(Sales), Sales[Region] = \"West\"), \"N\", COUNTROWS(Sales)), Sales[Region] = \"East\")")
                .expect("aggregate-only summarize");
        assert_eq!(aggregate.rows, vec![vec![int(1)]]);
    }

    #[test]
    fn topnperlevel_validates_its_arguments() {
        assert!(scalar_error("TOPNPERLEVEL(2, Items, Levels, Nodes, Bounds)").contains("expects 6"));
        assert!(error("TOPNPERLEVEL(2, Items, Levels, Nodes, Bounds, \"Rank\")").contains("already exists"));
        assert!(error("TOPNPERLEVEL(2, Items, Items, Nodes, Bounds, \"Restart\")").contains("level number"));
    }

    #[test]
    fn summarize_evaluates_expressions_over_the_table_arguments_rows() {
        // `FILTER` narrows the table argument; East's 10 and 30 rows survive (Amount > 5 removes only
        // the 5), so East sums 10 + 30 = 40. Without the table rows in the group context the removed
        // row would be counted too.
        let table = eval_table("SUMMARIZE(FILTER(Sales, Sales[Amount] > 5), Sales[Region], \"Amount\", SUM(Sales[Amount]))").expect("summarize");
        assert_eq!(
            table.rows,
            vec![vec![text("East"), money(40.0)], vec![text("North"), money(50.0)], vec![text("West"), money(20.0)], vec![Scalar::Blank, money(7.0)]]
        );
    }

    #[test]
    fn summarize_columns_without_expressions_keeps_only_existing_combinations() {
        // East never sells Hardware? Products map Widget -> Hardware; East sells Widget and Gadget, so
        // East × Hardware exists, West × Devices does not: only real Region/Product pairs survive.
        let table = eval_table("SUMMARIZECOLUMNS(Sales[Region], Sales[Product])").expect("summarize columns");
        assert_columns(&table, &["Region", "Product"]);
        assert!(!table.rows.iter().any(|row| row == &vec![text("West"), text("Gadget")]), "no invented pair: {:?}", table.rows);
        assert!(table.rows.iter().any(|row| row == &vec![text("East"), text("Widget")]));
        assert_eq!(table.rows.len(), 5, "one row per existing pair: {:?}", table.rows);
    }

    #[test]
    fn summarize_columns_auto_exists_before_evaluating_extensions() {
        // Grid holds only the diagonal pairs (1,1) and (2,2). Same-table auto-exist applies to the
        // group columns before any extension, so the constant `N` must not keep the nonexistent
        // (1,2) and (2,1) pairs that the cross product of the independent domains would produce.
        let mut model = DataModel {
            tables: vec![table("Grid", vec![column("A", "Int64"), column("B", "Int64")], vec![vec![int(1), int(1)], vec![int(2), int(2)]])],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expression = parse_expression("SUMMARIZECOLUMNS(Grid[A], Grid[B], \"N\", 1)").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expression).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("summarize columns");
        assert_eq!(
            table.rows,
            vec![vec![int(1), int(1), int(1)], vec![int(2), int(2), int(1)]],
            "the constant extension cannot invent a pair the table does not hold"
        );
    }

    #[test]
    fn summarize_columns_caps_existing_pairs_not_the_cross_product() {
        // 501 diagonal (A,B) pairs: the independent domains multiply to 251001, over the 250000 row
        // cap, while only 501 tuples exist. The cap must count the same-table auto-exist result.
        let rows = (0..501).map(|value| vec![int(value), int(value)]).collect();
        let mut model = DataModel {
            tables: vec![
                table("Grid", vec![column("A", "Int64"), column("B", "Int64")], rows),
                table("One", vec![column("K", "Int64")], vec![vec![int(1)]]),
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expression = parse_expression("SUMMARIZECOLUMNS(Grid[A], Grid[B], One[K])").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expression).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("summarize columns");
        assert_eq!(table.rows.len(), 501, "one row per existing diagonal pair");
        assert!(table.rows.iter().all(|row| row[0] == row[1]), "every emitted row is a real pair");
    }

    #[test]
    fn summarize_accepts_projected_table_arguments_that_keep_lineage() {
        // `VALUES` keeps the source lineage while dropping duplicate rows, so the group owns fewer
        // rows than the lineage has under the group's filters. That is not a leak: every lineage row
        // the filters admit still carries a region the group owns.
        let table = eval_table("SUMMARIZE(VALUES(Sales[Region]), Sales[Region], \"T\", SUM(Sales[Amount]))").expect("summarize values");
        assert_columns(&table, &["Region", "T"]);
        assert_eq!(
            table.rows,
            vec![vec![text("East"), money(45.0)], vec![text("North"), money(50.0)], vec![text("West"), money(20.0)], vec![Scalar::Blank, money(7.0)]]
        );
    }

    #[test]
    fn groupby_accepts_projected_table_arguments_that_keep_lineage() {
        // `DISTINCT`/`VALUES` deduplicate, so `COUNTROWS(CURRENTGROUP())` is 1 per group; the guard
        // must compare identities rather than counts and let the evaluation through.
        let table = eval_table("GROUPBY(VALUES(Sales[Region]), Sales[Region], \"Rows\", COUNTROWS(CURRENTGROUP()))").expect("groupby values");
        assert_columns(&table, &["Region", "Rows"]);
        assert_eq!(table.rows.len(), 4);
        assert!(table.rows.iter().all(|row| row[1] == int(1)), "one source row per region: {:?}", table.rows);
    }

    #[test]
    fn topnskip_orders_mixed_type_keys_without_losing_stability() {
        // A key column that mixes text, numbers and a blank has pairs `Scalar::compare` cannot order.
        // A total order keeps the sort stable and makes the ascending result the exact reverse of the
        // descending one. NaN is avoided here only because `Scalar` equality is not reflexive for it.
        let mut model = DataModel {
            tables: vec![table(
                "Mix",
                vec![column("Key", "Variant")],
                vec![vec![text("b")], vec![int(5)], vec![int(10)], vec![Scalar::Blank], vec![text("A")], vec![money(-2.5)]],
            )],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |source: &str| -> Vec<Vec<Scalar>> {
            let expression = parse_expression(source).expect("parse");
            let bound = Binder::new(&model).bind_expression(&expression).expect("bind");
            evaluator.evaluate_table(&bound).expect(source).rows
        };
        let descending = run("TOPNSKIP(6, 0, Mix, Mix[Key], 0)");
        let ascending = run("TOPNSKIP(6, 0, Mix, Mix[Key], 1)");
        assert_eq!(descending.len(), 6);
        let mut reversed = ascending.clone();
        reversed.reverse();
        assert_eq!(reversed, descending, "ascending {ascending:?} is not the reverse of descending {descending:?}");
    }

    #[test]
    fn summarize_rejects_cross_column_table_filters_that_leak_rows() {
        // The predicate compares two columns, so one value set per column cannot rebuild the group:
        // East keeps (Amount 5, Cost 3) and (9, 8), while the removed (5, 8) matches the Amount set
        // {5, 9} and the Cost set {3, 8}. Aggregating that row would return 19 instead of 14, so the
        // evaluation has to fail rather than answer with rows the filter removed.
        let mut model = DataModel {
            tables: vec![table(
                "Sales",
                vec![column("Region", "String"), column("Amount", "Double"), column("Cost", "Double")],
                vec![
                    vec![text("East"), money(5.0), money(3.0)],
                    vec![text("East"), money(9.0), money(8.0)],
                    vec![text("East"), money(5.0), money(8.0)],
                ],
            )],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expression =
            parse_expression("SUMMARIZE(FILTER(Sales, Sales[Amount] > Sales[Cost]), Sales[Region], \"T\", SUM(Sales[Amount]))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expression).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("cross-column filter evaluates");
        // The filter's rows stay together as tuples, so East keeps only (5, 3) and (9, 8): 14, not the
        // 19 the independent column sets {5, 9} x {3, 8} would leak.
        assert_eq!(table.rows, vec![vec![Scalar::String("East".into()), Scalar::Decimal(14.0)]]);
    }

    #[test]
    fn summarize_groups_text_case_insensitively() {
        // The model collation ignores case, so `"East"` and `"east"` are one group value, exactly as
        // `VALUES`, `DISTINCTCOUNT` and the filter sets already treat them. Grouping on the raw key
        // made `SUMMARIZE` fail its own leak check and `SUMMARIZECOLUMNS` count the total twice.
        let mut model = DataModel {
            tables: vec![table(
                "Sales",
                vec![column("Region", "String"), column("Product", "String"), column("Amount", "Double")],
                vec![
                    vec![text("East"), text("Widget"), money(10.0)],
                    vec![text("east"), text("Gadget"), money(5.0)],
                    vec![text("West"), text("Widget"), money(20.0)],
                ],
            )],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |source: &str| -> TableValue {
            let expression = parse_expression(source).expect("parse");
            let bound = Binder::new(&model).bind_expression(&expression).expect("bind");
            evaluator.evaluate_table(&bound).expect(source)
        };
        let summarized = run("SUMMARIZE(Sales, Sales[Region], \"T\", SUM(Sales[Amount]))");
        assert_eq!(summarized.rows, vec![vec![text("East"), money(15.0)], vec![text("West"), money(20.0)]], "one group per spelling");
        let columns = run("SUMMARIZECOLUMNS(Sales[Region], \"T\", SUM(Sales[Amount]))");
        assert_eq!(columns.rows, vec![vec![text("East"), money(15.0)], vec![text("West"), money(20.0)]], "one row per spelling");
        // Auto-exist consults the same folded projection set for multi-column layouts: with
        // ("east", "Widget") and ("East", "Gadget") both present, ("east", "Gadget") exists.
        let both = run("SUMMARIZECOLUMNS(Sales[Region], Sales[Product])");
        assert_eq!(
            both.rows,
            vec![vec![text("East"), text("Gadget")], vec![text("East"), text("Widget")], vec![text("West"), text("Widget")]],
            "mixed-case pairs exist case-insensitively"
        );
    }

    #[test]
    fn summarize_keeps_the_leak_check_when_a_group_set_overrides_an_outer_filter() {
        // `SUMMARIZE(ALL(Sales), ...)` under `Sales[Region] = "East"` groups a region the outer filter
        // removed. Setting the group's value replaces that outer filter, so the leak check must still
        // see the West lineage rows: narrowing the East-only base rows would compare an empty set and
        // miss `(2, 5)`, the row the cross-column predicate removed.
        let mut model = DataModel {
            tables: vec![table(
                "Sales",
                vec![column("Region", "String"), column("Amount", "Double"), column("Cost", "Double")],
                vec![
                    vec![text("East"), money(5.0), money(3.0)],
                    vec![text("East"), money(9.0), money(8.0)],
                    vec![text("West"), money(2.0), money(1.0)],
                    vec![text("West"), money(7.0), money(5.0)],
                    vec![text("West"), money(2.0), money(5.0)],
                ],
            )],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expression = parse_expression(
        "CALCULATETABLE(SUMMARIZE(FILTER(ALL(Sales), Sales[Amount] > Sales[Cost]), Sales[Region], \"T\", SUM(Sales[Amount])), Sales[Region] = \"East\")",
    )
    .expect("parse");
        let bound = Binder::new(&model).bind_expression(&expression).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("overriding the outer filter evaluates");
        // West is outside the outer East filter and still keeps only the rows its predicate admits:
        // East 5 + 9 = 14, West 2 + 7 = 9 (the (2, 5) row stays out).
        assert_eq!(
            table.rows,
            vec![vec![Scalar::String("East".into()), Scalar::Decimal(14.0)], vec![Scalar::String("West".into()), Scalar::Decimal(9.0)]]
        );
    }

    #[test]
    fn summarize_keeps_the_related_column_filter_for_extension_expressions() {
        let table = eval_table("SUMMARIZE(Sales, Products[Category], \"C\", SELECTEDVALUE(Products[Category]))").expect("related selectedvalue");
        assert_columns(&table, &["Category", "C"]);
        assert_eq!(table.rows, vec![vec![text("Devices"), text("Devices")], vec![text("Hardware"), text("Hardware")]]);
        let counts = eval_table("SUMMARIZE(Sales, Products[Category], \"N\", COUNTROWS(Products))").expect("related countrows");
        assert_columns(&counts, &["Category", "N"]);
        assert_eq!(counts.rows, vec![vec![text("Devices"), int(1)], vec![text("Hardware"), int(1)]]);
    }

    #[test]
    fn summarize_groups_an_orphan_foreign_key_under_the_related_tables_blank_member() {
        // A fact row no relationship matches belongs to the related table's blank member, and the
        // blank group still covers that row's measure.
        let mut model = DataModel {
            tables: vec![
                table(
                    "Sales",
                    vec![column("ProductKey", "Int64"), column("Amount", "Double")],
                    vec![vec![int(1), money(10.0)], vec![int(99), money(50.0)]],
                ),
                table("Product", vec![column("ProductKey", "Int64"), column("Category", "String")], vec![vec![int(1), text("Audio")]]),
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
        let expr = parse_expression("SUMMARIZE(Sales, Product[Category], \"Amount\", SUM(Sales[Amount]))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("summarize over an orphan key");
        assert_columns(&table, &["Category", "Amount"]);
        assert_eq!(
            table.rows,
            vec![vec![text("Audio"), money(10.0)], vec![Scalar::Blank, money(50.0)]],
            "the orphan key groups as BLANK and keeps its measure"
        );
    }

    #[test]
    fn summarize_groups_an_orphan_under_a_group_column_named_like_a_fact_column() {
        // `Sales[Product]` and `Products[Product]` share a name, but the group column is still the
        // dimension's own: the orphan fact row must land in the BLANK group with its measure, not be
        // filtered away by a `Products[Product] = BLANK` filter.
        let mut model = DataModel {
            tables: vec![
                table(
                    "Sales",
                    vec![column("Product", "String"), column("Amount", "Double")],
                    vec![vec![text("Widget"), money(10.0)], vec![text("Gadget"), money(50.0)]],
                ),
                table("Products", vec![column("Product", "String"), column("Category", "String")], vec![vec![text("Widget"), text("Hardware")]]),
            ],
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "Product".into(),
                to_table: "Products".into(),
                to_column: "Product".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("SUMMARIZE(Sales, Products[Product], \"Amount\", SUM(Sales[Amount]))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("summarize over an orphan key");
        assert_eq!(
            table.rows,
            vec![vec![text("Widget"), money(10.0)], vec![Scalar::Blank, money(50.0)]],
            "the orphan groups as BLANK and keeps its measure"
        );
    }

    #[test]
    fn summarize_without_expressions_skips_the_group_filter_context() {
        // A group-only SUMMARIZE aggregates nothing, so a cross-column table argument must not hit
        // the group filter leak check that only matters for measures.
        let table = eval_table("SUMMARIZE(FILTER(Sales, Sales[Amount] > Sales[Quantity]), Sales[Region])").expect("group-only summarize");
        assert_columns(&table, &["Region"]);
        assert_eq!(table.rows.len(), 4, "East, West, North and the blank region");
    }

    #[test]
    fn groupby_extension_columns_see_the_outer_filter_context() {
        // `GROUPBY` performs no implicit CALCULATE for its extension columns; they read
        // `CURRENTGROUP()`, so a cross-column table argument must not raise the group filter leak.
        let table = eval_table("GROUPBY(FILTER(Sales, Sales[Amount] > Sales[Quantity]), Sales[Region], \"T\", SUMX(CURRENTGROUP(), Sales[Amount]))")
            .expect("groupby with an extension column");
        let mut rows = table.rows.clone();
        rows.sort_by(|left, right| format!("{left:?}").cmp(&format!("{right:?}")));
        assert_eq!(
            rows,
            vec![vec![Scalar::Blank, money(7.0)], vec![text("East"), money(45.0)], vec![text("North"), money(50.0)], vec![text("West"), money(20.0)],]
        );

        // An outer filter on a disconnected table must still reach the extension: add one that
        // reads that table and compare it with the same call under a filter that selects no row.
        let mut model = model();
        model.tables.push(super::inner::table("Flag", vec![column("Value", "Int64")], vec![vec![int(1)]]));
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).expect("evaluates")
        };
        let source = "GROUPBY(Sales, Sales[Region], \"Flag\", MAX(Flag[Value]))";
        let plain = run(source);
        assert!(plain.rows.iter().all(|row| row[1] == int(1)), "the disconnected table is visible");
        let filtered = run(&format!("CALCULATETABLE({source}, Flag[Value] = 2)"));
        // The filter must leave every Sales group intact with a BLANK extension, not drop the rows.
        assert_eq!(filtered.rows.len(), plain.rows.len(), "the disconnected filter preserves the groups");
        let mut plain_keys: Vec<String> = plain.rows.iter().map(|row| row[0].to_text()).collect();
        let mut filtered_keys: Vec<String> = filtered.rows.iter().map(|row| row[0].to_text()).collect();
        plain_keys.sort();
        filtered_keys.sort();
        assert_eq!(filtered_keys, plain_keys, "the same group keys survive the filter");
        assert!(filtered.rows.iter().all(|row| row[1] == Scalar::Blank), "the outer filter reaches the extension");
    }

    #[test]
    fn issue_subtotal_marks_only_the_rolled_up_rows() {
        let table = eval_table("SUMMARIZE(Sales, ROLLUP(Sales[Region]), \"IsSubtotal\", ISSUBTOTAL(Sales[Region]))").expect("issue subtotal");
        assert_columns(&table, &["Region", "IsSubtotal"]);
        assert_eq!(table.rows.len(), 5, "four regions plus the grand total");
        // Detail rows are FALSE — not BLANK — including the real blank region; the blank-region
        // grand total is the only subtotal row.
        for detail in &table.rows[..table.rows.len() - 1] {
            assert_eq!(detail[1], Scalar::Boolean(false), "a detail row must carry FALSE: {detail:?}");
        }
        assert_eq!(table.rows.last().expect("grand total")[1], Scalar::Boolean(true));
    }

    #[test]
    fn issue_subtotal_outside_summarize_reports_the_missing_context() {
        // `ISSUBTOTAL` is only meaningful on a `SUMMARIZE`/`ROLLUP*` subtotal row; anywhere else it
        // reports the missing context instead of a silent FALSE.
        let model = model();
        let evaluator = Evaluator::new(&model).expect("evaluator");
        for source in ["ISSUBTOTAL(Sales[Region])", "SUMX(Sales, ISSUBTOTAL(Sales[Region]))"] {
            let expr = parse_expression(source).expect("parse");
            let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
            let error = evaluator.evaluate(&bound).expect_err("no SUMMARIZE context");
            assert!(error.message.contains("SUMMARIZE"), "{source}: {}", error.message);
        }
    }

    #[test]
    fn addmissingitems_defaults_to_all_columns_when_the_list_is_omitted() {
        // "If not specified, all columns are returned": Region drives the restore even without an
        // explicit show-all list, so North and the blank member come back with a blank amount.
        let table = eval_table(
            "ADDMISSINGITEMS(SUMMARIZECOLUMNS(Sales[Region], \"Amount\", \
         CALCULATE(SUM(Sales[Amount]), Sales[Product] = \"Widget\")), Sales[Region])",
        )
        .expect("addmissingitems default");
        assert_columns(&table, &["Region", "Amount"]);
        assert_eq!(
            table.rows,
            vec![
                vec![text("East"), money(15.0)],
                vec![text("West"), money(20.0)],
                vec![text("North"), Scalar::Blank],
                vec![Scalar::Blank, Scalar::Blank],
            ]
        );
    }

    #[test]
    fn summarize_columns_rollup_filter_restricts_only_its_level() {
        // A `groupLevelFilter` after the Region level restricts the level it follows — for a single
        // level that is the detail rows — and never the grand total, matching the documented
        // Category/Subcategory example where the Subcategory filter restricts the detail rows.
        let table = eval_table(
            "SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(Sales[Region], \"RegionTotal\", TREATAS({\"East\"}, Sales[Region])), \
         \"Amount\", SUM(Sales[Amount]))",
        )
        .expect("rollup filter");
        let total = table.rows.iter().find(|row| row[1] == Scalar::Boolean(true)).expect("grand total row");
        assert_eq!(total[2], money(122.0), "the grand total is not restricted by a groupLevelFilter");
        let details: Vec<(Scalar, Scalar)> =
            table.rows.iter().filter(|row| row[1] == Scalar::Boolean(false)).map(|row| (row[0].clone(), row[2].clone())).collect();
        assert_eq!(details, vec![(text("East"), money(45.0))], "only the East detail row keeps a value");
    }

    #[test]
    fn summarize_columns_rollup_applies_each_group_level_filter_at_its_level() {
        // The documented two-level example: the filter after Region restricts the Region subtotals,
        // the filter after Product restricts the detail rows, and neither restricts the grand total.
        let table = eval_table(
            "SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(Sales[Region], \"RegionTotal\", TREATAS({\"East\"}, Sales[Region]), \
         Sales[Product], \"ProductTotal\", TREATAS({\"Widget\"}, Sales[Product])), \
         \"Amount\", SUM(Sales[Amount]))",
        )
        .expect("two-level rollup filters");
        assert_columns(&table, &["Region", "Product", "RegionTotal", "ProductTotal", "Amount"]);
        assert_eq!(
            table.rows,
            vec![
                vec![text("East"), text("Widget"), Scalar::Boolean(false), Scalar::Boolean(false), money(15.0)],
                vec![text("East"), Scalar::Blank, Scalar::Boolean(false), Scalar::Boolean(true), money(45.0)],
                vec![text("West"), text("Widget"), Scalar::Boolean(false), Scalar::Boolean(false), money(20.0)],
                vec![Scalar::Blank, Scalar::Blank, Scalar::Boolean(true), Scalar::Boolean(true), money(122.0)],
            ],
            "the Product filter keeps the detail rows, the Region filter the Region subtotals, the grand total stays whole"
        );
    }

    #[test]
    fn summarize_columns_keepfilters_merges_only_new_tuple_groups() {
        // The outer table filter installs one tuple group on Sales. Every KEEPFILTERS argument narrows
        // by its own filter instead of re-appending the inherited group, which doubles the group list
        // per argument without narrowing anything; sixteen arguments must still give the intersection.
        let arguments = vec!["KEEPFILTERS(Sales[Product] = \"Widget\")"; 16].join(", ");
        let table = eval_table(&format!(
            "CALCULATETABLE(SUMMARIZECOLUMNS(Sales[Region], {arguments}, \"Rows\", COUNTROWS(Sales)), \
         FILTER(Sales, Sales[Product] = \"Widget\"))"
        ))
        .expect("summarizecolumns with keepfilters");
        assert_eq!(table.rows, vec![vec![text("East"), Scalar::Integer(2)], vec![text("West"), Scalar::Integer(1)]]);
    }

    #[test]
    fn summarize_columns_rollup_level_filter_builds_its_own_auto_exist_projection() {
        // Rows (East, Widget, active), (West, Gadget, active), (East, Gadget, inactive). The level
        // filter after Product keeps only active rows for the detail level: (East, Gadget) still has
        // both values in the unfiltered table, but no active row holds them together, so the
        // combination must not be emitted — and its expression must not run: `N` would abort the query
        // if the nonexistent group were evaluated before the existence check.
        let scratch = ModelTable {
            name: "Scratch".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Product".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Active".into(), data_type: Some("Int64".into()) },
            ],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::String("Widget".into()), Scalar::Integer(1)],
                vec![Scalar::String("West".into()), Scalar::String("Gadget".into()), Scalar::Integer(1)],
                vec![Scalar::String("East".into()), Scalar::String("Gadget".into()), Scalar::Integer(0)],
            ],
        };
        let mut model = model();
        model.tables.push(scratch);
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let src = "SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(Scratch[Region], \"RegionTotal\", Scratch[Product], \"ProductTotal\", Scratch[Active] = 1), \
               \"N\", IGNORE(IF(ISBLANK(COUNTROWS(Scratch)), ERROR(\"no group\"), 1)))";
        let expr = parse_expression(src).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(
            table.rows,
            vec![
                vec![
                    Scalar::String("East".into()),
                    Scalar::String("Widget".into()),
                    Scalar::Boolean(false),
                    Scalar::Boolean(false),
                    Scalar::Integer(1)
                ],
                vec![Scalar::String("East".into()), Scalar::Blank, Scalar::Boolean(false), Scalar::Boolean(true), Scalar::Integer(1)],
                vec![
                    Scalar::String("West".into()),
                    Scalar::String("Gadget".into()),
                    Scalar::Boolean(false),
                    Scalar::Boolean(false),
                    Scalar::Integer(1)
                ],
                vec![Scalar::String("West".into()), Scalar::Blank, Scalar::Boolean(false), Scalar::Boolean(true), Scalar::Integer(1)],
                vec![Scalar::Blank, Scalar::Blank, Scalar::Boolean(true), Scalar::Boolean(true), Scalar::Integer(1)],
            ],
            "the inactive (East, Gadget) row must not reappear as a detail combination or run its expression"
        );
    }

    #[test]
    fn summarize_columns_validates_sibling_correlation_per_rollup_selection() {
        // Off-diagonal Fact rows have Keep = BLANK; the diagonal TREATAS filter is exact once
        // each selection's level filter Fact[Keep] = 1 is installed. Validating before the level
        // filters would see the off-diagonal rows and refuse the call.
        let col = |name: &str| column(name, "Int64");
        let relationship = |from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: "Fact".into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let mut model = DataModel {
            tables: vec![
                table("A", vec![col("K")], vec![vec![int(1)], vec![int(2)]]),
                table("B", vec![col("J")], vec![vec![int(1)], vec![int(2)]]),
                table(
                    "Fact",
                    vec![col("AK"), col("BJ"), col("Keep")],
                    vec![
                        vec![int(1), int(1), int(1)],
                        vec![int(1), int(2), Scalar::Blank],
                        vec![int(2), int(1), Scalar::Blank],
                        vec![int(2), int(2), int(1)],
                    ],
                ),
            ],
            relationships: vec![relationship("AK", "A", "K"), relationship("BJ", "B", "J")],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let diagonal = r#"TREATAS(UNION(ROW("X", 1, "Y", 1), ROW("X", 2, "Y", 2)), A[K], B[J])"#;
        for source in [
            format!(r#"SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(Fact[Keep] = 1, A[K], "AKTotal", Fact[Keep] = 1), {diagonal}, "N", COUNTROWS(Fact))"#),
            format!(r#"SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(A[K], "AKTotal"), {diagonal}, Fact[Keep] = 1, "N", COUNTROWS(Fact))"#),
        ] {
            let expr = parse_expression(&source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{source}: {error}"));
            let details: Vec<(Scalar, Scalar)> =
                table.rows.iter().filter(|row| row[1] == Scalar::Boolean(false)).map(|row| (row[0].clone(), row[2].clone())).collect();
            assert_eq!(details, vec![(int(1), int(1)), (int(2), int(1))], "{source}");
            let total = table.rows.iter().find(|row| row[1] == Scalar::Boolean(true)).expect("grand total row");
            assert_eq!(total[2], int(2), "{source}");
        }
    }

    #[test]
    fn summarize_columns_rollup_nonvisual_level_filter_does_not_restrict_measures() {
        // A NONVISUAL level filter restricts the group domain only: only regions with Widget rows keep
        // a detail row, but East still reports its full 45 rather than its Widget-only 15.
        let table = eval_table(
            "SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(Sales[Region], \"RegionTotal\", NONVISUAL(TREATAS({\"Widget\"}, Sales[Product]))), \
         \"Amount\", SUM(Sales[Amount]))",
        )
        .expect("nonvisual level filter");
        let details: Vec<(Scalar, Scalar)> =
            table.rows.iter().filter(|row| row[1] == Scalar::Boolean(false)).map(|row| (row[0].clone(), row[2].clone())).collect();
        assert_eq!(details, vec![(text("East"), money(45.0)), (text("West"), money(20.0))]);
        let total = table.rows.iter().find(|row| row[1] == Scalar::Boolean(true)).expect("grand total row");
        assert_eq!(total[2], money(122.0), "a level filter never restricts the grand total");
    }

    #[test]
    fn summarize_columns_rollup_applies_a_leading_grandtotal_filter_only_to_the_grand_total() {
        // A leading `grandtotalFilter` restricts the grand total and leaves the detail rows alone:
        // East 10 and West 20, so the details keep both rows and the grand total is East's 10.
        let table = eval_table(
            "SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(TREATAS({\"East\"}, Sales[Region]), Sales[Region], \"RegionTotal\"), \
         \"Amount\", SUM(Sales[Amount]))",
        )
        .expect("grand total filter");
        let total = table.rows.iter().find(|row| row[1] == Scalar::Boolean(true)).expect("grand total row");
        assert_eq!(total[2], money(45.0), "the grand total is restricted to East");
        let details: Vec<(Scalar, Scalar)> =
            table.rows.iter().filter(|row| row[1] == Scalar::Boolean(false)).map(|row| (row[0].clone(), row[2].clone())).collect();
        assert_eq!(
            details,
            vec![(text("East"), money(45.0)), (text("North"), money(50.0)), (text("West"), money(20.0)), (Scalar::Blank, money(7.0))],
            "every region keeps its detail row"
        );
    }

    #[test]
    fn summarize_columns_auto_exist_uses_the_group_filters() {
        // The outer East filter and NONVISUAL's West replace it for the grouping, so West exists as a
        // group; the projection that decides visibility has to read the same filters or West vanishes.
        let table =
            eval_table("CALCULATETABLE(SUMMARIZECOLUMNS(Sales[Region], NONVISUAL(TREATAS({\"West\"}, Sales[Region]))), Sales[Region] = \"East\")")
                .expect("auto-exist with nonvisual");
        assert_eq!(table.rows, vec![vec![text("West")]]);
    }

    #[test]
    fn summarize_without_group_columns_still_evaluates_its_expressions() {
        // With no group-by column the whole table is one group, so the name/expression pair is
        // evaluated once instead of being dropped with the source rows.
        let table = eval_table("SUMMARIZE(Sales, \"Total\", SUM(Sales[Amount]))").expect("one row");
        assert_eq!(table.rows, vec![vec![money(122.0)]]);
        assert!(table.column_index("Total").is_some(), "the name/expression pair becomes a column");
    }

    #[test]
    fn groupby_without_group_columns_still_evaluates_its_expressions() {
        let table = eval_table("GROUPBY(Sales, \"Total\", SUMX(CURRENTGROUP(), Sales[Amount]))").expect("one row");
        assert_eq!(table.rows, vec![vec![money(122.0)]]);
    }

    #[test]
    fn summarize_columns_rejects_a_filter_table_with_no_model_column() {
        // The filter table maps no column to a model column, so it would install nothing and the
        // level would answer over the unfiltered domain: the call says so instead.
        let error = eval_table(
            "SUMMARIZECOLUMNS(ROLLUPADDISSUBTOTAL(Sales[Region], \"RegionTotal\", FILTER(ROW(\"Nope\", 1), TRUE())), \"Amount\", SUM(Sales[Amount]))",
        )
        .expect_err("no source table");
        assert!(error.contains("no source table"), "{error}");
    }

    #[test]
    fn summarize_window_selection_uses_the_evaluated_input_rows() {
        // The input has one row and the outer-filtered table has one row, yet they are different
        // selections: the window relation must come from the evaluated input, K = 2.
        let mut model = DataModel {
            tables: vec![table("T", vec![column("K", "Int64")], vec![vec![int(1)], vec![int(2)]])],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = "CALCULATETABLE(SUMMARIZE(FILTER(ALL(T), T[K] = 2), T[K], \"R\", MAXX(INDEX(1, ORDERBY(T[K])), T[K])), T[K] = 1)";
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let result = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(result.rows, vec![vec![int(2), int(2)]]);
    }

    #[test]
    fn summarize_window_selection_replaces_overridden_input_filters() {
        // The outer K = 1 filter must not be intersected with the input's K = 2 rows: the K = 2
        // group's window relation holds K = 2.
        let mut model = DataModel {
            tables: vec![table(
                "T",
                vec![column("K", "Int64"), column("V", "Int64")],
                vec![vec![int(1), int(10)], vec![int(1), int(11)], vec![int(2), int(20)]],
            )],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = "CALCULATETABLE(SUMMARIZE(FILTER(ALL(T), T[K] = 2), T[K], \"R\", MAXX(INDEX(1, ORDERBY(T[K])), T[K])), T[K] = 1)";
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let result = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(result.rows, vec![vec![int(2), int(2)]]);
    }

    #[test]
    fn related_grouping_follows_an_active_link_under_crossfilter_none() {
        // CROSSFILTER(..., NONE) stops filter propagation, not row lookup: grouping through an
        // active relationship still resolves the related category.
        let summarize = eval_table(
            "CALCULATETABLE(SUMMARIZE(Sales, Products[Category], \"Amount\", SUM(Sales[Amount])), \
             CROSSFILTER(Sales[Product], Products[Product], NONE))",
        )
        .expect("SUMMARIZE related grouping");
        assert_eq!(summarize.rows, vec![vec![text("Devices"), money(87.0)], vec![text("Hardware"), money(35.0)]]);
        let grouped = eval_table(
            "CALCULATETABLE(GROUPBY(Sales, Products[Category], \"Amount\", SUMX(CURRENTGROUP(), Sales[Amount])), \
             CROSSFILTER(Sales[Product], Products[Product], NONE))",
        )
        .expect("GROUPBY related grouping");
        assert_eq!(grouped.rows, vec![vec![text("Devices"), money(87.0)], vec![text("Hardware"), money(35.0)]]);
    }

    #[test]
    fn summarize_calculatetable_keeps_the_pre_transition_window_selection() {
        // The CALCULATETABLE source is evaluated inside ADDCOLUMNS' U row context. Its returned
        // selection must be the saved pre-transition selection, not the transitioned filters that
        // restrict the inferred INDEX relation to the current U row.
        let mut model = DataModel {
            tables: vec![
                table("T", vec![column("V", "Int64")], vec![vec![int(1)]]),
                table("U", vec![column("K", "Int64")], vec![vec![int(1)], vec![int(2)]]),
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        for source in [
            "ADDCOLUMNS(U, \"R\", SUMX(SUMMARIZE(T, T[V], \"Ext\", COUNTROWS(INDEX(2, ORDERBY(U[K])))), [Ext]))",
            "ADDCOLUMNS(U, \"R\", SUMX(SUMMARIZE(CALCULATETABLE(T), T[V], \"Ext\", COUNTROWS(INDEX(2, ORDERBY(U[K])))), [Ext]))",
        ] {
            let expr = parse_expression(source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let result = evaluator.evaluate_table(&bound).expect("evaluates");
            assert_eq!(result.rows, vec![vec![int(1), money(1.0)], vec![int(2), money(1.0)]], "{source}");
        }
    }

    #[test]
    fn summarize_window_selection_keeps_a_cross_table_removefilters() {
        // Removing the Dim filter in CALCULATETABLE(Fact, ...) must stay removed for the inferred
        // window relation: the evaluated input holds Fact keys 1 and 2, so the first key is 1.
        let mut model = DataModel {
            tables: vec![
                table("Fact", vec![column("K", "Int64")], vec![vec![int(1)], vec![int(2)]]),
                table("Dim", vec![column("K", "Int64")], vec![vec![int(1)], vec![int(2)]]),
            ],
            relationships: vec![Relationship {
                from_table: "Fact".into(),
                from_column: "K".into(),
                to_table: "Dim".into(),
                to_column: "K".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let source = "CALCULATETABLE(SUMMARIZE(CALCULATETABLE(Fact, REMOVEFILTERS(Dim)), Fact[K], \
                      \"First\", MAXX(INDEX(1, ORDERBY(Fact[K])), Fact[K])), Dim[K] = 2)";
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let result = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(result.rows, vec![vec![int(1), int(1)], vec![int(2), int(1)]]);
    }

    #[test]
    fn summarize_keeps_a_selected_lookup_under_a_nested_crossfilter_none() {
        // Outer USERELATIONSHIP selects the inactive Alt link; an inner CROSSFILTER(Alt, NONE)
        // stops its filtering without restoring the default Ship lookup. A standalone
        // CROSSFILTER(Ship, NONE) also keeps the model-active Ship link as the lookup.
        let mut model = DataModel {
            tables: vec![
                table(
                    "Fact",
                    vec![column("Ship", "Int64"), column("Alt", "Int64"), column("Amount", "Double")],
                    vec![vec![int(1), int(2), money(10.0)], vec![int(2), int(1), money(20.0)]],
                ),
                table("Dim", vec![column("Key", "Int64"), column("Label", "String")], vec![vec![int(1), text("Ship")], vec![int(2), text("Alt")]]),
            ],
            relationships: vec![
                Relationship {
                    from_table: "Fact".into(),
                    from_column: "Ship".into(),
                    to_table: "Dim".into(),
                    to_column: "Key".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "Fact".into(),
                    from_column: "Alt".into(),
                    to_table: "Dim".into(),
                    to_column: "Key".into(),
                    bidirectional: false,
                    inactive: true,
                },
            ],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let run = |source: &str| {
            let expr = parse_expression(source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).expect("evaluates")
        };
        let nested = run("CALCULATETABLE(CALCULATETABLE(SUMMARIZE(Fact, Dim[Label], \"Amount\", SUM(Fact[Amount])), \
             CROSSFILTER(Fact[Alt], Dim[Key], NONE)), USERELATIONSHIP(Fact[Alt], Dim[Key]))");
        assert_eq!(nested.rows, vec![vec![text("Alt"), money(10.0)], vec![text("Ship"), money(20.0)]]);
        let ship_only = run("CALCULATETABLE(SUMMARIZE(Fact, Dim[Label], \"Amount\", SUM(Fact[Amount])), \
             CROSSFILTER(Fact[Ship], Dim[Key], NONE))");
        assert_eq!(ship_only.rows, vec![vec![text("Alt"), money(20.0)], vec![text("Ship"), money(10.0)]]);
    }

    #[test]
    fn summarize_columns_removefilters_removes_only_the_inherited_filter() {
        let removed = eval_table(
            "CALCULATETABLE(SUMMARIZECOLUMNS(Sales[Region], REMOVEFILTERS(Sales[Region]), \"N\", COUNTROWS(Sales)), \
             Sales[Region] = \"East\")",
        )
        .expect("REMOVEFILTERS filter argument");
        assert_eq!(removed.rows.len(), 4, "the inherited East filter no longer restricts the groups: {:?}", removed.rows);

        // A sibling filter argument on the same column is not inherited: REMOVEFILTERS must leave
        // it in place whichever order the arguments appear in.
        let sibling = eval_table(
            "CALCULATETABLE(SUMMARIZECOLUMNS(Sales[Region], REMOVEFILTERS(Sales[Region]), Sales[Region] = \"East\", \"N\", COUNTROWS(Sales)), \
             Sales[Region] = \"West\")",
        )
        .expect("sibling filter survives REMOVEFILTERS");
        assert_eq!(sibling.rows, vec![vec![text("East"), int(3)]]);
        let ordered = eval_table(
            "CALCULATETABLE(SUMMARIZECOLUMNS(Sales[Region], Sales[Region] = \"East\", REMOVEFILTERS(Sales[Region]), \"N\", COUNTROWS(Sales)), \
             Sales[Region] = \"West\")",
        )
        .expect("sibling filter before REMOVEFILTERS survives");
        assert_eq!(ordered.rows, vec![vec![text("East"), int(3)]]);

        // A sibling TREATAS tuple group is not inherited: REMOVEFILTERS must keep its restriction
        // even though the tuple group has no per-column sibling mark.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let grid_model = |rows: Vec<Vec<Scalar>>| {
            let mut model =
                DataModel { tables: vec![table("Grid", vec![column("A"), column("B")], rows)], relationships: Vec::new(), measures: Vec::new() };
            model.parse_formulas().expect("model parses");
            model
        };
        let run = |model: &DataModel, source: &str| {
            let bound = Binder::new(model).bind_expression(&parse_expression(source).expect("parses")).expect("binds");
            Evaluator::new(model).expect("evaluator").evaluate_table(&bound).expect("evaluates")
        };
        let model = grid_model(vec![vec![int(1), int(1)], vec![int(2), int(2)]]);
        let groups = run(
            &model,
            "SUMMARIZECOLUMNS(Grid[A], Grid[B], TREATAS(ROW(\"A\", 1, \"B\", 1), Grid[A], Grid[B]), REMOVEFILTERS(Grid), \"N\", COUNTROWS(Grid))",
        );
        assert_eq!(groups.rows, vec![vec![int(1), int(1), int(1)]], "REMOVEFILTERS(Grid) keeps a sibling TREATAS tuple group");
        let model = grid_model(vec![vec![int(1), int(1)], vec![int(2), int(1)]]);
        let values = run(
            &model,
            "SUMMARIZECOLUMNS(Grid[A], TREATAS(ROW(\"A\", 1, \"B\", 1), Grid[A], Grid[B]), REMOVEFILTERS(Grid[A]), \"N\", COUNTROWS(Grid))",
        );
        assert_eq!(values.rows, vec![vec![int(1), int(1)]], "REMOVEFILTERS(Grid[A]) keeps a sibling TREATAS tuple group");
    }

    #[test]
    fn summarize_columns_applies_removal_modifiers_before_other_filters() {
        let table = eval_table(
            "CALCULATETABLE(SUMMARIZECOLUMNS(Sales[Region], KEEPFILTERS(TREATAS({\"West\"}, Sales[Region])), \
             REMOVEFILTERS(Sales[Region]), \"N\", COUNTROWS(Sales)), Sales[Region] = \"East\")",
        )
        .expect("removal before keepfilters");
        assert_eq!(table.rows, vec![vec![text("West"), int(1)]], "REMOVEFILTERS runs before the KEEPFILTERS intersection: {:?}", table.rows);
    }

    #[test]
    fn summarize_columns_skips_an_empty_projection_before_counting_products() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![
                table("X", vec![column("K")], (1..=501i64).map(|value| vec![int(value)]).collect()),
                table("Y", vec![column("K")], (1..=501i64).map(|value| vec![int(value)]).collect()),
                table("Z", vec![column("K")], Vec::new()),
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let expr = parse_expression("SUMMARIZECOLUMNS(X[K], Y[K], Z[K])").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect("empty selection");
        assert!(table.rows.is_empty());
    }

    #[test]
    fn summarize_columns_charges_the_retained_payload_budget() {
        let payload = "x".repeat(1024 * 1024);
        let mut model = DataModel {
            tables: vec![table(
                "Big",
                vec![column("K", "Int64"), column("Payload", "String")],
                (0..70i64).map(|value| vec![int(value), Scalar::String(payload.clone())]).collect(),
            )],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let expr = parse_expression("SUMMARIZECOLUMNS(Big[K], \"Payload\", Big[Payload])").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect_err("payload budget");
        assert!(error.to_string().contains("too large to materialize"), "{error}");
        // Table-only early returns are charged too: SUMMARIZE(Big) and GROUPBY(Big) copy the 70 MiB.
        let bound = Binder::new(&model).bind_expression(&parse_expression("SUMMARIZE(Big)").expect("parses")).expect("binds");
        let error = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect_err("SUMMARIZE(Big) payload budget");
        assert!(error.to_string().contains("too large to materialize"), "{error}");
        let bound = Binder::new(&model).bind_expression(&parse_expression("GROUPBY(Big)").expect("parses")).expect("binds");
        let error = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect_err("GROUPBY(Big) payload budget");
        assert!(error.to_string().contains("too large to materialize"), "{error}");
        // An aggregate-only SUMMARIZE returning one row with 65 one-MiB strings exceeds 64 MiB too.
        let mut small = DataModel {
            tables: vec![table("Big", vec![column("K", "Int64"), column("Payload", "String")], vec![vec![int(0), Scalar::String(payload.clone())]])],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        small.parse_formulas().expect("model parses");
        let mut source = String::from("SUMMARIZE(Big");
        for index in 0..65 {
            source.push_str(&format!(", \"E{index}\", MAXX(Big, Big[Payload])"));
        }
        source.push(')');
        let bound = Binder::new(&small).bind_expression(&parse_expression(&source).expect("parses")).expect("binds");
        let error = Evaluator::new(&small).expect("evaluator").evaluate_table(&bound).expect_err("aggregate-only payload budget");
        assert!(error.to_string().contains("too large to materialize"), "{error}");
    }

    #[test]
    fn group_building_accepts_length_expanding_folded_keys_within_the_output_budget() {
        // Each 2,008-byte key is 1,000 U+0130 characters (two UTF-8 bytes, lowercasing to three)
        // plus a unique suffix. The 27,000-row output is 54.9 MB, under the 64 MiB output cap,
        // while the folded keys take 81.9 MB; holding both against one 128 MiB allowance would
        // refuse the call even though the result fits.
        let rows: Vec<Vec<Scalar>> = (0..27_000i64)
            .map(|value| {
                let mut payload = String::with_capacity(2_008);
                for _ in 0..1_000 {
                    payload.push('\u{0130}');
                }
                payload.push_str(&format!("{value:08}"));
                vec![Scalar::String(payload)]
            })
            .collect();
        let mut model =
            DataModel { tables: vec![table("Big", vec![column("Payload", "String")], rows)], relationships: Vec::new(), measures: Vec::new() };
        model.parse_formulas().expect("model parses");
        for source in ["SUMMARIZE(Big, Big[Payload])", "GROUPBY(Big, Big[Payload])"] {
            let bound = Binder::new(&model).bind_expression(&parse_expression(source).expect("parses")).expect("binds");
            let table = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect(source);
            assert_eq!(table.rows.len(), 27_000, "{source}");
        }
    }

    #[test]
    fn rollup_releases_temporary_bucket_key_charges_between_depths() {
        let mut payload = String::with_capacity(3_145_728);
        for _ in 0..1_572_864 {
            payload.push('\u{0130}');
        }
        let mut row = vec![Scalar::String(payload)];
        for _ in 0..15 {
            row.push(int(1));
        }
        let mut columns = vec![column("Payload", "String")];
        for index in 0..15 {
            columns.push(column(&format!("C{index}"), "Int64"));
        }
        let mut model = DataModel { tables: vec![table("T", columns, vec![row])], relationships: Vec::new(), measures: Vec::new() };
        model.parse_formulas().expect("model parses");
        let rollup = (0..15).map(|index| format!("T[C{index}]")).collect::<Vec<_>>().join(", ");
        let source = format!("SUMMARIZE(T, T[Payload], ROLLUP({rollup}))");
        let expr = parse_expression(&source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect("rollup fits");
        assert_eq!(table.rows.len(), 16);
    }

    #[test]
    fn group_building_accepts_a_grouping_whose_output_fits_the_budget() {
        // 40 distinct 1 MiB group values are 40 MiB of output, under the 64 MiB budget; the group
        // keys mirror them, so values plus keys must not be held to the output budget alone.
        let rows: Vec<Vec<Scalar>> =
            (0..40i64).map(|value| vec![int(value), Scalar::String(format!("{value:04}{}", "x".repeat(1024 * 1024)))]).collect();
        let mut model = DataModel {
            tables: vec![table("Big", vec![column("K", "Int64"), column("Payload", "String")], rows)],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        for source in ["SUMMARIZE(Big, Big[Payload])", "GROUPBY(Big, Big[Payload])"] {
            let bound = Binder::new(&model).bind_expression(&parse_expression(source).expect("parses")).expect("binds");
            let table = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect(source);
            assert_eq!(table.rows.len(), 40, "{source}");
        }
    }

    #[test]
    fn summarize_and_groupby_charge_group_payload_while_building_groups() {
        // A related 1 MiB payload cloned into each of 1000 groups would retain about 2 GiB before
        // the output-row loop; group construction enforces the budget as it inserts groups.
        let payload = "x".repeat(1024 * 1024);
        let mut model = DataModel {
            tables: vec![
                table("Fact", vec![column("Id", "Int64"), column("ProductKey", "Int64")], (1..=1000).map(|id| vec![int(id), int(1)]).collect()),
                table("Product", vec![column("ProductKey", "Int64"), column("Payload", "String")], vec![vec![int(1), Scalar::String(payload)]]),
            ],
            relationships: vec![Relationship {
                from_table: "Fact".into(),
                from_column: "ProductKey".into(),
                to_table: "Product".into(),
                to_column: "ProductKey".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        for source in
            ["SUMMARIZE(Fact, Fact[Id], Product[Payload], \"N\", 1)", "GROUPBY(Fact, Fact[Id], Product[Payload], \"N\", COUNTROWS(CURRENTGROUP()))"]
        {
            let bound = Binder::new(&model).bind_expression(&parse_expression(source).expect("parses")).expect("binds");
            let error = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect_err("group payload budget");
            assert!(error.to_string().contains("too large to materialize"), "{source}: {error}");
        }
    }

    #[test]
    fn summarize_columns_charges_every_candidate_before_it_is_cloned() {
        // One wide value crossed with many values of a second column clones the wide payload once
        // per candidate, so the candidates are charged against the budget as they are built.
        let payload = "x".repeat(1024 * 1024);
        let mut model = DataModel {
            tables: vec![
                table("Wide", vec![column("Payload", "String")], vec![vec![Scalar::String(payload.clone())]]),
                table("Keys", vec![column("K", "Int64")], (0..1000i64).map(|value| vec![int(value)]).collect()),
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let expr = parse_expression("SUMMARIZECOLUMNS(Wide[Payload], Keys[K])").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect_err("candidate payload budget");
        assert!(error.to_string().contains("too large to materialize"), "{error}");
    }

    #[test]
    fn summarize_columns_releases_the_charge_of_a_discarded_stage() {
        // A hundred disconnected tables each hold one 16 KiB value: the result is a single row of
        // about 1.6 MiB, so the charge of the discarded candidate stages must not accumulate.
        let payload = "x".repeat(16 * 1024);
        let mut model = DataModel {
            tables: (0..100).map(|index| table(&format!("T{index}"), vec![column("V", "String")], vec![vec![text(&payload)]])).collect(),
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let columns = (0..100).map(|index| format!("T{index}[V]")).collect::<Vec<_>>().join(", ");
        let expr = parse_expression(&format!("SUMMARIZECOLUMNS({columns})")).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect("one staged row");
        assert_eq!(table.rows.len(), 1, "{:?}", table.rows.len());
        assert_eq!(table.columns.len(), 100, "{:?}", table.columns.len());
    }

    #[test]
    fn add_missing_items_refuses_the_restoration_product_before_it_is_retained() {
        // The inner summary is empty, so every combination of the wide value and the thousand
        // keys is missing and has to be restored: each restored row is charged before it is kept,
        // so the product is refused part-way through instead of being retained.
        let payload = "x".repeat(1024 * 1024);
        let mut model = DataModel {
            tables: vec![
                table("Wide", vec![column("Payload", "String")], vec![vec![text(&payload)]]),
                table("Keys", vec![column("K", "Int64")], (0..1000i64).map(|value| vec![int(value)]).collect()),
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let expr = parse_expression(
            "ADDMISSINGITEMS(Wide[Payload], Keys[K], SUMMARIZECOLUMNS(Wide[Payload], Keys[K], TREATAS({0}, Keys[K]), \"N\", BLANK()))",
        )
        .expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect_err("restoration product budget");
        assert!(error.to_string().contains("too large to materialize"), "{error}");
    }

    #[test]
    fn add_missing_items_restores_a_product_of_small_domains() {
        // 365 dates by 20 stores are 7,300 small combinations: the restored rows hold well under
        // the payload budget, so the call returns them instead of refusing the product.
        let mut model = DataModel {
            tables: vec![
                table("Dates", vec![column("D", "Int64")], (0..365i64).map(|value| vec![int(value)]).collect()),
                table("Stores", vec![column("S", "Int64")], (0..20i64).map(|value| vec![int(value)]).collect()),
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let expr =
            parse_expression("ADDMISSINGITEMS(Dates[D], Stores[S], SUMMARIZECOLUMNS(Dates[D], Stores[S], TREATAS({0}, Stores[S]), \"N\", BLANK()))")
                .expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect("the small product is restored");
        assert_eq!(table.rows.len(), 365 * 20, "{}", table.rows.len());
    }

    #[test]
    fn add_missing_items_charges_the_restored_rows() {
        // The restored rows join the retained ones, so a wide table whose restored rows push the
        // result past the budget is refused before the rows are retained.
        let payload = "x".repeat(1024 * 1024);
        let mut model = DataModel {
            tables: vec![table(
                "Big",
                vec![column("K", "Int64"), column("Payload", "String")],
                (0..70i64).map(|value| vec![int(value), Scalar::String(payload.clone())]).collect(),
            )],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let expr = parse_expression("ADDMISSINGITEMS(Big[K], Big)").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect_err("restored payload budget");
        assert!(error.to_string().contains("too large to materialize"), "{error}");
    }

    #[test]
    fn add_missing_items_restores_many_small_combinations() {
        // A 2,000-key domain restores 1,999 small rows: the product estimate over the whole domain
        // must not refuse a payload that is far below the budget.
        let mut model = DataModel {
            tables: vec![table("Keys", vec![column("K", "Int64")], (0..2000i64).map(|value| vec![int(value)]).collect())],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let expr = parse_expression("ADDMISSINGITEMS(Keys[K], SUMMARIZECOLUMNS(Keys[K], TREATAS({1}, Keys[K])))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect("restores the missing keys");
        assert_eq!(table.rows.len(), 2000, "the summary held one key and the domain holds 2,000");
    }

    #[test]
    fn topnperlevel_charges_the_rows_it_retains() {
        // 300 levels each retaining a 1 MiB row would hold 300 MiB; the payload budget refuses the
        // result before the copied strings accumulate.
        let payload = "x".repeat(1024 * 1024);
        let levels: Vec<Vec<Scalar>> = (1..=300i64).map(|level| vec![int(level), text(""), text("Item"), int(1)]).collect();
        let nodes: Vec<Vec<Scalar>> = (1..=300i64).map(|level| vec![int(0), int(level), text("Item"), Scalar::String(payload.clone())]).collect();
        let mut model = DataModel {
            tables: vec![
                table("Items", vec![column("Item", "String"), column("Rank", "Int64")], vec![vec![Scalar::String(payload.clone()), int(1)]]),
                table(
                    "Levels",
                    vec![
                        column("LevelNumber", "Int64"),
                        column("TotalColumnName", "String"),
                        column("ColumnName", "String"),
                        column("FlagOrder", "Int64"),
                    ],
                    levels,
                ),
                table(
                    "Nodes",
                    vec![
                        column("Unknown", "Int64"),
                        column("LevelNumber", "Int64"),
                        column("ColumnName", "String"),
                        column("ItemSelected", "String"),
                    ],
                    nodes,
                ),
                table(
                    "Bounds",
                    vec![
                        column("Unknown", "Int64"),
                        column("LevelNumber", "Int64"),
                        column("ColumnName", "String"),
                        column("BoundaryItemValue", "String"),
                        column("BoundaryType", "Int64"),
                    ],
                    Vec::new(),
                ),
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let expr = parse_expression("TOPNPERLEVEL(1, Items, Levels, Nodes, Bounds, \"Restart\")").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect_err("retained payload budget");
        assert!(error.to_string().contains("too large to materialize"), "{error}");
    }
    #[test]
    fn addmissingitems_preserves_same_table_auto_exist() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Grid".into(),
                columns: vec![
                    ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression(r#"ADDMISSINGITEMS(Grid[A], Grid[B], SUMMARIZECOLUMNS(Grid[A], Grid[B], "N", BLANK()), Grid[A], Grid[B])"#)
            .expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("restores missing items");
        assert_eq!(
            table.rows,
            vec![vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Blank], vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Blank],]
        );
    }

    #[test]
    fn rollup_columns_lose_model_lineage() {
        assert!(eval_table("NATURALINNERJOIN(SUMMARIZE(Sales, ROLLUP(Sales[Region])), VALUES(Sales[Region]))").is_err());
        let plain = eval_table("SUMMARIZE(Sales, Sales[Region])").expect("plain summarize");
        assert!(plain.column_origin(0).is_some());
    }
}
