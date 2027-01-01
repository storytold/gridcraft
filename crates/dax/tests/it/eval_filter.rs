//! Evaluator tests for the filter family: window/relation navigation, lookups and the
//! analysis-services apply/cluster forms.

mod inner {
    use gridcraft_dax::model::{DataModel, Measure, ModelColumn, ModelTable, Relationship};
    use gridcraft_dax::value::{Scalar, TableValue};
    use gridcraft_dax::{Binder, Evaluator, FilterContext, ScalarKey, bind_formula, parse_expression};

    #[test]
    fn index_disambiguates_a_fully_computed_relation_with_its_derived_columns() {
        // A relation with no model-backed column still appends its uniquely named derived columns
        // as tie-breakers: both Seq values are 0, so Id ascending selects Id=1.
        let table =
            eval_table("INDEX(1, SELECTCOLUMNS({2, 1}, \"Seq\", 0, \"Id\", [Value]), ORDERBY([Seq]))").expect("INDEX over a computed relation");
        let id = table.column_index("Id").expect("Id column");
        assert_eq!(table.rows[0][id], Scalar::Integer(1));
    }

    fn number_column(name: &str) -> ModelColumn {
        ModelColumn { name: name.into(), data_type: Some("Double".into()) }
    }

    fn model() -> DataModel {
        let products = ModelTable {
            name: "Products".into(),
            columns: vec![
                ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "Name".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Color".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Category".into(), data_type: Some("String".into()) },
                number_column("Price"),
            ],
            rows: vec![
                vec![
                    Scalar::Integer(1),
                    Scalar::String("Widget".into()),
                    Scalar::String("Red".into()),
                    Scalar::String("A".into()),
                    Scalar::Integer(10),
                ],
                vec![
                    Scalar::Integer(2),
                    Scalar::String("Gadget".into()),
                    Scalar::String("Blue".into()),
                    Scalar::String("A".into()),
                    Scalar::Integer(20),
                ],
                vec![
                    Scalar::Integer(3),
                    Scalar::String("Doohickey".into()),
                    Scalar::String("Red".into()),
                    Scalar::String("B".into()),
                    Scalar::Integer(30),
                ],
                vec![
                    Scalar::Integer(4),
                    Scalar::String("Gizmo".into()),
                    Scalar::String("Green".into()),
                    Scalar::String("B".into()),
                    Scalar::Integer(40),
                ],
            ],
        };
        let sales = ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "OrderKey".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                number_column("Amount"),
                ModelColumn { name: "OrderDate".into(), data_type: Some("DateTime".into()) },
            ],
            rows: vec![
                vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::String("East".into()), Scalar::Integer(100), Scalar::DateTime(45292.0)],
                vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::String("West".into()), Scalar::Integer(200), Scalar::DateTime(45293.0)],
                vec![Scalar::Integer(3), Scalar::Integer(2), Scalar::String("East".into()), Scalar::Integer(300), Scalar::DateTime(45294.0)],
                vec![Scalar::Integer(4), Scalar::Integer(3), Scalar::String("West".into()), Scalar::Integer(400), Scalar::DateTime(45295.0)],
            ],
        };
        let notes = ModelTable {
            name: "Notes".into(),
            columns: vec![ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) }, number_column("Score")],
            rows: vec![vec![Scalar::Integer(1), Scalar::Blank], vec![Scalar::Integer(2), Scalar::Integer(5)]],
        };
        // A table with no rows drives the empty group domain of the apply/cluster forms.
        let no_sales = ModelTable {
            name: "NoSales".into(),
            columns: vec![ModelColumn { name: "Region".into(), data_type: Some("String".into()) }],
            rows: Vec::new(),
        };
        let mut model = DataModel {
            tables: vec![products, sales, notes, no_sales],
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "ProductKey".into(),
                to_table: "Products".into(),
                to_column: "ProductKey".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: vec![
                Measure { name: "Total Amount".into(), formula: "SUM(Sales[Amount])".into(), table: Some("Sales".into()), format: None, expr: None },
                Measure {
                    name: "Price Total".into(),
                    formula: "SUM(Products[Price])".into(),
                    table: Some("Products".into()),
                    format: None,
                    expr: None,
                },
            ],
        };
        model.parse_formulas().expect("model parses");
        model
    }

    fn evaluator(model: &DataModel) -> Evaluator<'_> {
        Evaluator::new(model).expect("evaluator")
    }

    fn eval(src: &str) -> Result<Scalar, String> {
        let model = model();
        let evaluator = evaluator(&model);
        let expr = parse_expression(src).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate(&bound).map_err(|error| error.to_string())
    }

    fn eval_table(src: &str) -> Result<TableValue, String> {
        let model = model();
        let evaluator = evaluator(&model);
        let expr = parse_expression(src).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate_table(&bound).map_err(|error| error.to_string())
    }

    fn eval_east(src: &str) -> Result<Scalar, String> {
        let model = model();
        let evaluator = evaluator(&model);
        let expr = parse_expression(src).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        let filters = region_filter(&model, "East");
        evaluator.evaluate_with(&bound, filters).map_err(|error| error.to_string())
    }

    fn region_filter(model: &DataModel, region: &str) -> FilterContext {
        let mut filters = FilterContext::default();
        let table = model.table_index("Sales").expect("Sales");
        let column = model.column_index(table, "Region").expect("Region");
        filters.set(table, column, [ScalarKey::from(&Scalar::String(region.into()))]);
        filters
    }

    fn column(table: &TableValue, name: &str) -> Vec<Scalar> {
        table.column(table.column_index(name).expect("column exists"))
    }

    #[test]
    fn lookupvalue_applies_related_criteria_jointly() {
        // Dim(K, Color, Category) holds two rows with the same key: no single row has Color "Red"
        // and Category "Y", so the lookup finds no fact row instead of manufacturing a match.
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![
                        ModelColumn { name: "K".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "V".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)]],
                },
                ModelTable {
                    name: "Dim".into(),
                    columns: vec![
                        ModelColumn { name: "K".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Color".into(), data_type: Some("String".into()) },
                        ModelColumn { name: "Category".into(), data_type: Some("String".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::String("Red".into()), Scalar::String("X".into())],
                        vec![Scalar::Integer(1), Scalar::String("Blue".into()), Scalar::String("Y".into())],
                    ],
                },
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
        let evaluator = evaluator(&model);
        let run = |src: &str| -> Scalar {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).expect("evaluates")
        };
        assert_eq!(run("LOOKUPVALUE(Fact[V], Dim[Color], \"Red\", Dim[Category], \"Y\")"), Scalar::Blank);
        assert_eq!(run("LOOKUPVALUE(Fact[V], Dim[Color], \"Red\", Dim[Category], \"X\")"), Scalar::Integer(10));
    }

    // ---------------------------------------------------------------------------------------------
    // INDEX
    // ---------------------------------------------------------------------------------------------

    #[test]
    fn index_returns_the_row_at_an_absolute_position() {
        let first = eval_table("INDEX(1, Sales, ORDERBY(Sales[OrderKey]))").expect("INDEX");
        assert_eq!(column(&first, "OrderKey"), vec![Scalar::Integer(1)]);
        assert_eq!(column(&first, "Amount"), vec![Scalar::Integer(100)]);

        let last = eval_table("INDEX(-1, Sales, ORDERBY(Sales[OrderKey]))").expect("INDEX");
        assert_eq!(column(&last, "OrderKey"), vec![Scalar::Integer(4)]);

        let second_last = eval_table("INDEX(-2, Sales, ORDERBY(Sales[OrderKey]))").expect("INDEX");
        assert_eq!(column(&second_last, "OrderKey"), vec![Scalar::Integer(3)]);
    }

    #[test]
    fn index_orders_descending_and_by_expressions() {
        let highest = eval_table("INDEX(1, Sales, ORDERBY(Sales[Amount], DESC))").expect("INDEX");
        assert_eq!(column(&highest, "Amount"), vec![Scalar::Integer(400)]);

        // The documented `0` spelling sorts descending and `1` ascending.
        let numeric_desc = eval_table("INDEX(1, Sales, ORDERBY(Sales[Amount], 0))").expect("INDEX numeric desc");
        assert_eq!(column(&numeric_desc, "Amount"), vec![Scalar::Integer(400)]);
        let numeric_asc = eval_table("INDEX(1, Sales, ORDERBY(Sales[Amount], 1))").expect("INDEX numeric asc");
        assert_eq!(column(&numeric_asc, "Amount"), vec![Scalar::Integer(100)]);

        // ORDERBY over an expression, not only a column.
        let smallest = eval_table("INDEX(1, Sales, ORDERBY(Sales[Amount] * -1))").expect("INDEX");
        assert_eq!(column(&smallest, "Amount"), vec![Scalar::Integer(400)]);
    }

    #[test]
    fn index_out_of_range_positions_return_an_empty_table() {
        for source in ["INDEX(0, Sales, ORDERBY(Sales[OrderKey]))", "INDEX(9, Sales, ORDERBY(Sales[OrderKey]))", "INDEX(-9, Sales)"] {
            let table = eval_table(source).expect("INDEX");
            assert!(table.rows.is_empty(), "{source} must be empty");
            assert_eq!(table.columns.len(), 5, "{source} keeps the relation columns");
        }
    }

    #[test]
    fn index_partitions_the_relation() {
        let firsts = eval_table("INDEX(1, Sales, ORDERBY(Sales[Amount]), PARTITIONBY(Sales[Region]))").expect("INDEX");
        assert_eq!(column(&firsts, "Amount"), vec![Scalar::Integer(100), Scalar::Integer(200)]);
        assert_eq!(column(&firsts, "Region"), vec![Scalar::String("East".into()), Scalar::String("West".into())]);

        let lasts = eval_table("INDEX(-1, Sales, ORDERBY(Sales[Amount]), PARTITIONBY(Sales[Region]))").expect("INDEX");
        assert_eq!(column(&lasts, "Amount"), vec![Scalar::Integer(300), Scalar::Integer(400)]);
    }
    #[test]
    fn index_partitions_text_case_insensitively() {
        // "East" and "east" form one partition under the model collation: without the folded
        // partition keys the mixed-case spelling opens a second partition and INDEX returns one
        // row per spelling instead of a single East row. Same-shape rows keep the fold minimal.
        let scratch = ModelTable {
            name: "Scratch".into(),
            columns: vec![ModelColumn { name: "Region".into(), data_type: Some("String".into()) }, number_column("Amount")],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::Integer(100)],
                vec![Scalar::String("east".into()), Scalar::Integer(300)],
                vec![Scalar::String("West".into()), Scalar::Integer(200)],
            ],
        };
        let mut model = model();
        model.tables.push(scratch);
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).map_err(|error| error.to_string()).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string()).expect("binds");
            evaluator.evaluate_table(&bound).map_err(|error| error.to_string()).expect("evaluates")
        };
        let firsts = run("INDEX(1, Scratch, ORDERBY(Scratch[Amount]), PARTITIONBY(Scratch[Region]))");
        assert_eq!(column(&firsts, "Amount"), vec![Scalar::Integer(100), Scalar::Integer(200)], "one first row per folded region");
    }

    #[test]
    fn index_orders_whole_numbers_exactly() {
        // Two integers above 2^53 are distinct values. The sort used to round both to the same
        // `f64`, so the stable sort kept them in storage order and INDEX picked the wrong row.
        let scratch = ModelTable {
            name: "Big".into(),
            columns: vec![ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) }, number_column("Amount")],
            rows: vec![
                vec![Scalar::Integer(9_007_199_254_740_993), Scalar::Integer(1)],
                vec![Scalar::Integer(9_007_199_254_740_992), Scalar::Integer(2)],
            ],
        };
        let mut model = model();
        model.tables.push(scratch);
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).map_err(|error| error.to_string()).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string()).expect("binds");
            evaluator.evaluate_table(&bound).map_err(|error| error.to_string()).expect("evaluates")
        };
        let first = run("INDEX(1, Big, ORDERBY(Big[Id]))");
        assert_eq!(column(&first, "Id"), vec![Scalar::Integer(9_007_199_254_740_992)], "the smaller whole number sorts first");
        let last = run("INDEX(-1, Big, ORDERBY(Big[Id]))");
        assert_eq!(column(&last, "Id"), vec![Scalar::Integer(9_007_199_254_740_993)], "the larger whole number sorts last");
    }

    #[test]
    fn index_uses_the_current_row_partition_inside_an_iterator() {
        // No outer filter pins Region, so each row supplies its own partition value: the first row of
        // its own region, not the first row of the union of every partition.
        let table =
            eval_table("ADDCOLUMNS(Sales, \"First\", SUMX(INDEX(1, Sales, ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region])), Sales[Amount]))")
                .expect("INDEX in an iterator");
        assert_eq!(
            column(&table, "First"),
            vec![Scalar::Decimal(100.0), Scalar::Decimal(200.0), Scalar::Decimal(100.0), Scalar::Decimal(200.0)],
            "East rows see 100, West rows see 200"
        );
    }

    #[test]
    fn partition_by_unions_only_the_columns_without_an_outer_value() {
        // Region is pinned to East, ProductKey is not: only the East partitions take part, so the
        // first row of each East partition sums to 100 + 300. Unioning the whole clause (or dropping
        // the Region restriction because ProductKey is open) would give 1000 instead of 400.
        let value = eval(
        "CALCULATE(SUMX(INDEX(1, Sales, ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region], Sales[ProductKey])), Sales[Amount]), Sales[Region] = \"East\")",
    )
    .expect("INDEX with a two-column PARTITIONBY");
        assert_eq!(value, Scalar::Decimal(400.0));
    }

    #[test]
    fn index_uses_the_outer_partition_filter() {
        // CALCULATE pins Region to East, so INDEX only inspects the East partition.
        let value =
            eval("CALCULATE(SUMX(INDEX(1, Sales, ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region])), Sales[Amount]), Sales[Region] = \"East\")")
                .expect("INDEX in CALCULATE");
        assert_eq!(value, Scalar::Decimal(100.0));
    }

    #[test]
    fn index_orders_blanks_according_to_the_blanks_argument() {
        let default = eval_table("INDEX(1, Notes, ORDERBY(Notes[Score]))").expect("INDEX");
        assert_eq!(column(&default, "Key"), vec![Scalar::Integer(1)], "DEFAULT sorts numeric blanks just below zero");

        let last = eval_table("INDEX(1, Notes, ORDERBY(Notes[Score]), LAST)").expect("INDEX");
        assert_eq!(column(&last, "Key"), vec![Scalar::Integer(2)], "LAST moves the blank to the end");

        let first = eval_table("INDEX(-1, Notes, ORDERBY(Notes[Score]), FIRST)").expect("INDEX");
        assert_eq!(column(&first, "Key"), vec![Scalar::Integer(2)], "FIRST keeps the blank at the start");
    }

    #[test]
    fn index_defaults_the_relation_from_the_order_clause() {
        let table = eval_table("INDEX(1, ORDERBY(Sales[OrderKey]))").expect("INDEX");
        assert_eq!(table.columns.len(), 1);
        assert_eq!(column(&table, "OrderKey"), vec![Scalar::Integer(1)]);

        let error = eval_table("INDEX(1)").expect_err("INDEX without relation or ORDERBY");
        assert!(error.contains("relation or an ORDERBY"), "{error}");
    }

    #[test]
    fn index_rejects_non_integer_positions() {
        let error = eval_table("INDEX(1.5, Sales, ORDERBY(Sales[OrderKey]))").expect_err("fractional position");
        assert!(error.contains("whole number"), "{error}");
        let error = eval_table("INDEX(1, Sales, PRODUCTBY(Sales[OrderKey]))").expect_err("unknown clause");
        assert!(error.contains("unknown DAX function") || error.contains("PRODUCTBY"), "{error}");
    }

    // ---------------------------------------------------------------------------------------------
    // OFFSET
    // ---------------------------------------------------------------------------------------------

    #[test]
    fn offset_navigates_relative_to_the_current_row() {
        let table = eval_table("ADDCOLUMNS(Sales, \"Previous\", SUMX(OFFSET(-1, Sales, ORDERBY(Sales[OrderDate])), Sales[Amount]))")
            .expect("OFFSET in ADDCOLUMNS");
        assert_eq!(column(&table, "Previous"), vec![Scalar::Blank, Scalar::Decimal(100.0), Scalar::Decimal(200.0), Scalar::Decimal(300.0)]);

        let next = eval_table("ADDCOLUMNS(Sales, \"Next\", SUMX(OFFSET(1, Sales, ORDERBY(Sales[OrderDate])), Sales[Amount]))").expect("OFFSET");
        assert_eq!(column(&next, "Next"), vec![Scalar::Decimal(200.0), Scalar::Decimal(300.0), Scalar::Decimal(400.0), Scalar::Blank]);
    }

    #[test]
    fn offset_partitions_the_relation() {
        let table = eval_table(
            "ADDCOLUMNS(Sales, \"PreviousInRegion\", SUMX(OFFSET(-1, Sales, ORDERBY(Sales[OrderDate]), PARTITIONBY(Sales[Region])), Sales[Amount]))",
        )
        .expect("OFFSET");
        assert_eq!(column(&table, "PreviousInRegion"), vec![Scalar::Blank, Scalar::Blank, Scalar::Decimal(100.0), Scalar::Decimal(200.0)]);
    }

    #[test]
    fn offset_identifies_the_row_with_matchby() {
        let table =
            eval_table("ADDCOLUMNS(Sales, \"Previous\", SUMX(OFFSET(-1, Sales, ORDERBY(Sales[OrderKey]), MATCHBY(Sales[OrderKey])), Sales[Amount]))")
                .expect("OFFSET with MATCHBY");
        assert_eq!(column(&table, "Previous"), vec![Scalar::Blank, Scalar::Decimal(100.0), Scalar::Decimal(200.0), Scalar::Decimal(300.0)]);
    }

    #[test]
    fn offset_without_a_row_context_enumerates_the_parent_context() {
        // With no outer value for OrderKey, OFFSET evaluates every combination of existing values in
        // the parent context and unions the rows: rows 2..4 have a predecessor, so 1, 2 and 3 return.
        let table = eval_table("OFFSET(-1, Sales, ORDERBY(Sales[OrderKey]))").expect("OFFSET enumerates the parent context");
        assert_eq!(column(&table, "OrderKey"), vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(3)]);

        // An empty result is not an error: the row context exists but the delta leaves the partition.
        let table = eval_table("ADDCOLUMNS(Notes, \"Shifted\", COUNTROWS(OFFSET(5, Notes, ORDERBY(Notes[Key]))))").expect("OFFSET");
        assert_eq!(column(&table, "Shifted"), vec![Scalar::Blank, Scalar::Blank]);
    }

    #[test]
    fn offset_resolves_the_current_row_from_an_outer_filter() {
        // A measure context that pins `Sales[OrderKey]` names the current row without any row frame.
        let model = model();
        let evaluator = evaluator(&model);
        let sales = model.table_index("Sales").expect("Sales");
        let key = model.column_index(sales, "OrderKey").expect("OrderKey");
        let run = |src: &str, order_key: i64| {
            let mut filters = FilterContext::default();
            filters.set(sales, key, [ScalarKey::from(&Scalar::Integer(order_key))]);
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_with(&bound, filters).map_err(|error| error.message)
        };
        assert_eq!(
            run("MAXX(OFFSET(-1, ALL(Sales), ORDERBY(Sales[OrderKey])), Sales[OrderKey])", 2).expect("OFFSET from a filter"),
            Scalar::Integer(1)
        );
        // The first order has no predecessor, so the step leaves the partition.
        assert_eq!(run("MAXX(OFFSET(-1, ALL(Sales), ORDERBY(Sales[OrderKey])), Sales[OrderKey])", 1).expect("first order"), Scalar::Blank);
    }

    #[test]
    fn offset_reads_the_frame_of_the_relation_own_table() {
        // `OFFSET` runs inside `SUMX(Products, …)` while the window relation is `Sales`: the row
        // context stack is [Sales, Products] and the frame that identifies the current Sales row is
        // the outer one. A `Products` column that happens to hold "East" must not be mistaken for
        // `Sales[Region]`.
        let products = ModelTable {
            name: "Products".into(),
            columns: vec![
                ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
            ],
            rows: vec![vec![Scalar::Integer(1), Scalar::String("East".into())]],
        };
        let sales = ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "OrderKey".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                number_column("Amount"),
            ],
            rows: vec![
                vec![Scalar::Integer(1), Scalar::String("East".into()), Scalar::Integer(100)],
                vec![Scalar::Integer(2), Scalar::String("West".into()), Scalar::Integer(200)],
                vec![Scalar::Integer(3), Scalar::String("East".into()), Scalar::Integer(300)],
            ],
        };
        let model = DataModel { tables: vec![products, sales], relationships: vec![], measures: vec![] };
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr =
            parse_expression("ADDCOLUMNS(Sales, \"Previous\", SUMX(Products, COUNTROWS(OFFSET(-1, ALL(Sales[Region]), ORDERBY(Sales[Region])))))")
                .expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("nested window evaluates");
        // East is the first region, so only the West row has a previous entry; COUNTROWS of the empty
        // relation is BLANK.
        assert_eq!(column(&table, "Previous"), vec![Scalar::Blank, Scalar::Decimal(1.0), Scalar::Blank]);
    }

    #[test]
    fn filtercluster_bounds_the_payload_retained_before_an_empty_scan() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("String".into()) };
        let big = "x".repeat(16 * 1024 * 1024);
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "G".into(), columns: vec![column("K")], rows: vec![vec![Scalar::String("a".into())]] },
                ModelTable { name: "W".into(), columns: vec![column("K")], rows: vec![vec![Scalar::String(big)]] },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let scans = std::iter::repeat_n("W", 17).collect::<Vec<_>>().join(", ");
        let source = format!("FILTERCLUSTER(G[K], \"\", {scans})");
        let bound = Binder::new(&model).bind_expression(&parse_expression(&source).expect("parses")).expect("binds");
        let error = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect_err("retained scan payload cap");
        assert!(error.message.contains("too large"), "{error}");
    }

    #[test]
    fn groupcrossapplytable_bounds_the_payload_retained_before_an_empty_scan() {
        // The scans are retained until the join runs, so a wide payload repeated across scans must
        // be charged before the first table is stored.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("String".into()) };
        let big = "x".repeat(16 * 1024 * 1024);
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "G".into(), columns: vec![column("K")], rows: vec![vec![Scalar::String("a".into())]] },
                ModelTable { name: "W".into(), columns: vec![column("K")], rows: vec![vec![Scalar::String(big)]] },
                ModelTable { name: "E".into(), columns: vec![column("K")], rows: Vec::new() },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let scans = std::iter::repeat_n("W", 17).collect::<Vec<_>>().join(", \"\", ");
        let source = format!("GROUPCROSSAPPLYTABLE(G[K], \"\", {scans}, \"\", E[K])");
        let bound = Binder::new(&model).bind_expression(&parse_expression(&source).expect("parses")).expect("binds");
        let error = Evaluator::new(&model).expect("evaluator").evaluate_table(&bound).expect_err("retained scan payload cap");
        assert!(error.message.contains("too large"), "{error}");
    }

    #[test]
    fn groupcrossapply_reads_the_relation_from_the_selection_before_the_group_filter() {
        // The inferred relation restores the caller's selection, so a group expression reads the
        // whole column instead of the group's own value.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("GROUPCROSSAPPLY(T[K], \"First\", MINX(INDEX(1, ORDERBY(T[K])), T[K]))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("group cross apply");
        assert_eq!(table.rows.len(), 2, "one row per group: {:?}", table.rows);
        for row in &table.rows {
            assert_eq!(row[1], Scalar::Integer(1), "the relation reads the selection, not the group: {:?}", table.rows);
        }
    }

    #[test]
    fn offset_crossjoin_identity_resolves_columns_from_the_whole_frame_stack() {
        // `CROSSJOIN(A, B)` carries both column origins: A[K] comes from the outer frame and B[J]
        // from the inner one, so identity lookup must search the active frames by origin instead
        // of trusting only the innermost frame.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]] },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let expr = parse_expression("SUMX(A, SUMX(B, COUNTROWS(OFFSET(0, CROSSJOIN(A, B), ORDERBY(A[K], B[J])))))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let value = Evaluator::new(&model).expect("evaluator").evaluate(&bound).expect("OFFSET resolves A[K] and B[J]");
        assert_eq!(value, Scalar::Decimal(2.0));
    }

    #[test]
    fn offset_requires_a_row_context_of_the_relation_table() {
        // A `Products` row does not identify a `Sales` row, so the window cannot anchor at all; the
        // old code read a `Products` column through the `Sales` model index instead.
        let error = eval_table("ADDCOLUMNS(Products, \"x\", COUNTROWS(OFFSET(-1, ALL(Sales[Region]), ORDERBY(Sales[Region]))))")
            .expect_err("Products row context does not identify a Sales row");
        assert!(error.contains("row context"), "{error}");
    }

    // ---------------------------------------------------------------------------------------------
    // WINDOW
    // ---------------------------------------------------------------------------------------------

    #[test]
    fn window_returns_an_absolute_range() {
        let table = eval_table("WINDOW(1, ABS, 2, ABS, Sales, ORDERBY(Sales[OrderKey]))").expect("WINDOW");
        assert_eq!(column(&table, "OrderKey"), vec![Scalar::Integer(1), Scalar::Integer(2)]);

        let tail = eval_table("WINDOW(-2, ABS, -1, ABS, Sales, ORDERBY(Sales[OrderKey]))").expect("WINDOW");
        assert_eq!(column(&tail, "OrderKey"), vec![Scalar::Integer(3), Scalar::Integer(4)]);

        let whole = eval_table("WINDOW(-10, ABS, 10, ABS, Sales, ORDERBY(Sales[OrderKey]))").expect("WINDOW");
        assert_eq!(whole.rows.len(), 4, "out-of-range boundaries are clamped");

        let reversed = eval_table("WINDOW(3, ABS, 1, ABS, Sales, ORDERBY(Sales[OrderKey]))").expect("WINDOW");
        assert!(reversed.rows.is_empty(), "a start after its end is an empty window");
    }

    #[test]
    fn window_runs_relative_to_the_current_row() {
        let table = eval_table("ADDCOLUMNS(Sales, \"Running\", SUMX(WINDOW(1, ABS, 0, REL, Sales, ORDERBY(Sales[OrderKey])), Sales[Amount]))")
            .expect("WINDOW");
        assert_eq!(column(&table, "Running"), vec![Scalar::Decimal(100.0), Scalar::Decimal(300.0), Scalar::Decimal(600.0), Scalar::Decimal(1000.0)]);
    }

    #[test]
    fn window_partitions_the_relation() {
        let table = eval_table("WINDOW(1, ABS, 1, ABS, Sales, ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region]))").expect("WINDOW");
        assert_eq!(column(&table, "Amount"), vec![Scalar::Integer(100), Scalar::Integer(200)]);
    }

    #[test]
    fn window_boundary_types_are_independently_optional() {
        // `WINDOW(from[, from_type], to[, to_type]…)`: an omitted type means REL.
        let start_only = eval_table("ADDCOLUMNS(Sales, \"Running\", SUMX(WINDOW(1, ABS, 0, Sales, ORDERBY(Sales[OrderKey])), Sales[Amount]))")
            .expect("WINDOW with only the start type");
        assert_eq!(
            column(&start_only, "Running"),
            vec![Scalar::Decimal(100.0), Scalar::Decimal(300.0), Scalar::Decimal(600.0), Scalar::Decimal(1000.0)]
        );

        let end_only = eval_table("ADDCOLUMNS(Sales, \"Running\", SUMX(WINDOW(-1, 0, REL, Sales, ORDERBY(Sales[OrderKey])), Sales[Amount]))")
            .expect("WINDOW with only the end type");
        assert_eq!(
            column(&end_only, "Running"),
            vec![Scalar::Decimal(100.0), Scalar::Decimal(300.0), Scalar::Decimal(500.0), Scalar::Decimal(700.0)]
        );
    }

    #[test]
    fn treatas_rejects_an_incomplete_tuple_filter_row() {
        // The second row of the union carries one value for two columns: it cannot name a row of
        // the target table, and matching its prefix would admit rows the filter never described.
        let error = eval("CALCULATE(COUNTROWS(Sales), TREATAS(UNION(ROW(\"A\",1,\"B\",1),ROW(\"A\",2)), Sales[Region], Sales[Amount]))")
            .expect_err("the incomplete row is rejected");
        assert!(error.contains("one value per column"), "{error}");
    }

    #[test]
    fn treatas_checks_the_target_domain_not_the_current_selection() {
        // West is a member of the target column even while the outer filter selects East, so the
        // table-valued TREATAS keeps the West row.
        assert_eq!(eval("CALCULATE(COUNTROWS(TREATAS({\"West\"}, Sales[Region])), Sales[Region] = \"East\")"), Ok(Scalar::Integer(1)));
    }

    #[test]
    fn a_treatas_filter_intersects_a_sibling_filter_on_the_same_column() {
        // The two arguments are ANDed, so the order they come in must not change the result: no
        // row satisfies both.
        assert_eq!(eval("CALCULATE(COUNTROWS(Sales), Sales[Region] = \"East\", TREATAS({\"West\"}, Sales[Region]))"), Ok(Scalar::Blank));
        assert_eq!(eval("CALCULATE(COUNTROWS(Sales), TREATAS({\"West\"}, Sales[Region]), Sales[Region] = \"East\")"), Ok(Scalar::Blank));
    }

    #[test]
    fn an_inner_filter_replaces_an_inherited_tuple_column() {
        let grid = ModelTable {
            name: "Grid".into(),
            columns: vec![
                ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
            ],
            rows: vec![
                vec![Scalar::Integer(1), Scalar::Integer(10)],
                vec![Scalar::Integer(2), Scalar::Integer(10)],
                vec![Scalar::Integer(2), Scalar::Integer(20)],
            ],
        };
        let mut model = model();
        model.tables.push(grid);
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message).expect("evaluates")
        };
        // The outer TREATAS pins (A=1,B=10); the inner A=2 overrides only A, keeping B=10.
        assert_eq!(run(r#"CALCULATE(CALCULATE(COUNTROWS(Grid), Grid[A] = 2), TREATAS(ROW("X",1,"Y",10), Grid[A], Grid[B]))"#), Scalar::Integer(1));
    }

    #[test]
    fn a_general_filter_table_uses_each_columns_origin() {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(2)], vec![Scalar::Integer(3)]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message).expect("evaluates")
        };
        // FILTER keeps both target origins even though the table has no single lineage.
        assert_eq!(run(r#"CALCULATE(COUNTROWS(A), FILTER(TREATAS(ROW("X",1,"Y",2), A[K], B[K]), TRUE()))"#), Scalar::Integer(1));
        assert_eq!(run(r#"CALCULATE(COUNTROWS(B), FILTER(TREATAS(ROW("X",1,"Y",2), A[K], B[K]), TRUE()))"#), Scalar::Integer(1));
    }

    #[test]
    fn allexcept_projects_an_inherited_tuple_filter_but_not_a_sibling_argument() {
        // An inherited tuple filter on (A, B) keeps the `A = 1` restriction when only A is kept, so
        // the row (1, 2) is admitted and (2, 1) is not. A filter argument of the same call is not
        // inherited: CALCULATE applies its removal modifiers first, so the argument applies in full.
        let grid = ModelTable {
            name: "Grid".into(),
            columns: vec![
                ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
            ],
            rows: vec![
                vec![Scalar::Integer(1), Scalar::Integer(1)],
                vec![Scalar::Integer(1), Scalar::Integer(2)],
                vec![Scalar::Integer(2), Scalar::Integer(1)],
            ],
        };
        let mut model = model();
        model.tables.push(grid);
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).map_err(|error| error.to_string()).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string()).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.to_string()).expect("evaluates")
        };
        // The tuple filter keeps only the row (1, 1).
        assert_eq!(run(r#"CALCULATE(COUNTROWS(Grid), TREATAS(ROW("A",1,"B",1), Grid[A], Grid[B]))"#), Scalar::Integer(1));
        // The outer tuple filter is inherited by the inner call, which projects it onto the kept
        // column A and admits the row (1, 2).
        assert_eq!(
            run(r#"CALCULATE(CALCULATE(COUNTROWS(Grid), ALLEXCEPT(Grid, Grid[A])), TREATAS(ROW("A",1,"B",1), Grid[A], Grid[B]))"#),
            Scalar::Integer(2)
        );
        // A sibling argument of the same call is not projected onto the kept columns: both A and B
        // restrict, whichever order the two arguments come in.
        assert_eq!(run(r#"CALCULATE(COUNTROWS(Grid), ALLEXCEPT(Grid, Grid[A]), TREATAS(ROW("A",1,"B",1), Grid[A], Grid[B]))"#), Scalar::Integer(1));
        assert_eq!(run(r#"CALCULATE(COUNTROWS(Grid), TREATAS(ROW("A",1,"B",1), Grid[A], Grid[B]), ALLEXCEPT(Grid, Grid[A]))"#), Scalar::Integer(1));
    }

    #[test]
    fn window_error_paths() {
        // A `Products` frame does not identify a `Sales` row, so a relative window has no anchor.
        let error = eval_table("ADDCOLUMNS(Products, \"x\", COUNTROWS(WINDOW(-1, REL, 1, REL, Sales, ORDERBY(Sales[OrderKey]))))")
            .expect_err("a frame of another table does not identify a Sales row");
        assert!(error.contains("row context"), "{error}");

        let error = eval_table("WINDOW(1, ABS, 1, WRONG, Sales)").expect_err("bad boundary type");
        assert!(error.contains("ABS or REL") || error.contains("unknown name"), "{error}");

        let error = eval_table("WINDOW(1, ABS)").expect_err("missing end boundary after a start type");
        assert!(error.contains("end boundary"), "{error}");

        // `4` and `3` are not boundary types, so they land in the relation slots.
        let error = eval_table("WINDOW(1, 2, 3, 4, Sales)").expect_err("a stray literal is not a relation");
        assert!(error.contains("expected a table expression"), "{error}");
    }

    // ---------------------------------------------------------------------------------------------
    // LOOKUP / LOOKUPVALUE / LOOKUPWITHTOTALS
    // ---------------------------------------------------------------------------------------------

    #[test]
    fn lookupvalue_returns_one_result_per_search() {
        assert_eq!(eval("LOOKUPVALUE(Products[Name], Products[ProductKey], 2)"), Ok(Scalar::String("Gadget".into())));
        assert_eq!(eval("LOOKUPVALUE(Products[Color], Products[Category], \"B\", Products[Price], 40)"), Ok(Scalar::String("Green".into())));
        assert_eq!(eval("LOOKUPVALUE(Products[Name], Products[ProductKey], 99, \"Unknown\")"), Ok(Scalar::String("Unknown".into())));
        assert_eq!(eval("LOOKUPVALUE(Products[Name], Products[ProductKey], 99)"), Ok(Scalar::Blank));
    }

    #[test]
    fn lookupvalue_keeps_blank_distinct_from_zero() {
        // The Notes table holds a blank score and a score of 5: a search for zero must not find the
        // blank row, and a search for the blank must not find it either.
        assert_eq!(eval("LOOKUPVALUE(Notes[Key], Notes[Score], 0)"), Ok(Scalar::Blank));
        assert_eq!(eval("LOOKUPVALUE(Notes[Key], Notes[Score], BLANK())"), Ok(Scalar::Integer(1)));
        assert_eq!(eval("LOOKUPVALUE(Notes[Key], Notes[Score], 5)"), Ok(Scalar::Integer(2)));
    }

    #[test]
    fn lookupvalue_handles_duplicates_and_errors() {
        // Both rows in category A have different names, so the value is ambiguous.
        let error = eval("LOOKUPVALUE(Products[Name], Products[Category], \"A\")").expect_err("ambiguous value");
        assert!(error.contains("multiple different values"), "{error}");
        assert_eq!(eval("LOOKUPVALUE(Products[Name], Products[Category], \"A\", \"Ambiguous\")"), Ok(Scalar::String("Ambiguous".into())));

        let error = eval("LOOKUPVALUE(Sales[Amount], Products[ProductKey], 1)").expect_err("ambiguous related search value");
        assert!(error.contains("multiple different values"), "{error}");
        assert_eq!(eval("LOOKUPVALUE(Sales[Amount], Products[ProductKey], 2)"), Ok(Scalar::Integer(300)));
    }

    #[test]
    fn lookupvalue_evaluates_the_alternate_before_the_lookup() {
        // The alternate is an ordinary scalar argument, so DAX evaluates it even when the search
        // finds a match.
        let error = eval("LOOKUPVALUE(Products[Name], Products[ProductKey], 2, ERROR(\"bad alternate\"))").expect_err("alternate evaluated");
        assert!(error.contains("bad alternate"), "{error}");
        assert_eq!(eval("LOOKUPVALUE(Products[Name], Products[ProductKey], 2, \"Unknown\")"), Ok(Scalar::String("Gadget".into())));
    }

    #[test]
    fn lookupvalue_ignores_the_filter_context() {
        // The result is the unfiltered row, not the East-only aggregate.
        assert_eq!(eval_east("LOOKUPVALUE(Sales[Amount], Sales[OrderKey], 2)"), Ok(Scalar::Integer(200)));
    }

    #[test]
    fn lookup_evaluates_measures_over_the_search_coordinates() {
        // ProductKey 1 has two sales rows, and LOOKUP aggregates them under the search filter.
        assert_eq!(eval("LOOKUP([Total Amount], Sales[ProductKey], 1)"), Ok(Scalar::Decimal(300.0)));
        assert_eq!(eval("LOOKUP([Price Total], Products[ProductKey], 2)"), Ok(Scalar::Decimal(20.0)));
        // EXPLICIT keeps the outer Region filter; the search only replaces ProductKey.
        assert_eq!(eval_east("LOOKUP([Total Amount], Sales[ProductKey], 1)"), Ok(Scalar::Decimal(100.0)));
    }

    #[test]
    fn lookup_accepts_explicit_behaviour_and_errors_on_misses() {
        // INFERRED needs a visual shape to infer columns from, so it says so instead of answering
        // as EXPLICIT.
        let error = eval("LOOKUP([Total Amount], Sales[ProductKey], 1, INFERRED)").expect_err("inferred behaviour");
        assert!(error.contains("INFERRED"), "{error}");
        assert_eq!(eval("LOOKUP([Total Amount], Sales[ProductKey], 1, EXPLICIT)"), Ok(Scalar::Decimal(300.0)));

        let error = eval("LOOKUP([Total Amount], Sales[ProductKey], 99)").expect_err("no match");
        assert!(error.contains("did not match any row"), "{error}");

        let error = eval("LOOKUP([Total Amount], Sales[ProductKey], 1, SOMETHING)").expect_err("unknown behaviour");
        assert!(error.contains("EXPLICIT or INFERRED") || error.contains("unknown name"), "{error}");
    }

    #[test]
    fn lookup_by_a_related_column_and_with_totals() {
        assert_eq!(eval("LOOKUP(Products[Name], Sales[ProductKey], 3)"), Ok(Scalar::String("Doohickey".into())));
        // LOOKUPWITHTOTALS resets the non-search columns, so the outer East filter is ignored.
        assert_eq!(eval_east("LOOKUPWITHTOTALS([Total Amount], Sales[ProductKey], 1)"), Ok(Scalar::Decimal(300.0)));
    }

    // ---------------------------------------------------------------------------------------------
    // ORDERBY / PARTITIONBY / MATCHBY clauses
    // ---------------------------------------------------------------------------------------------

    #[test]
    fn clauses_are_not_scalars_and_bind_their_keywords() {
        let model = model();
        for clause in ["ORDERBY(Sales[Amount], DESC)", "PARTITIONBY(Sales[Region])", "MATCHBY(Sales[OrderKey])"] {
            let bound = bind_formula(&model, clause).expect("clause binds");
            let evaluator = evaluator(&model);
            let error = evaluator.evaluate(&bound).expect_err("clause is not a scalar");
            assert!(error.message.contains("clause"), "{clause}: {error}");
        }

        // Bare enum words bind; unknown identifiers still fail normally.
        assert!(bind_formula(&model, "INDEX(1, Sales, ORDERBY(Sales[Amount], DESC))").is_ok());
        assert!(bind_formula(&model, "INDEX(1, Sales, ORDERBY(Sales[Amount]), KEEP, PARTITIONBY(Sales[Region]))").is_ok());
        assert!(bind_formula(&model, "WINDOW(1, ABS, 1, ABS, Sales)").is_ok());
        assert!(bind_formula(&model, "ORDERBY(Sales[Amount], SIDEWAYS)").is_err());
        assert!(bind_formula(&model, "INDEX(1, Sales, ORDERBY(Unknown[Amount]))").is_err());
    }

    // ---------------------------------------------------------------------------------------------
    // ALLCROSSFILTERED and the apply/cluster forms
    // ---------------------------------------------------------------------------------------------

    #[test]
    fn allcrossfiltered_removes_the_table_filters_as_a_modifier() {
        assert_eq!(eval_east("CALCULATE([Total Amount], ALLCROSSFILTERED(Sales))"), Ok(Scalar::Decimal(1000.0)));
        let error = eval("ALLCROSSFILTERED(Sales)").expect_err("modifier only");
        assert!(error.contains("CALCULATE"), "{error}");
    }

    #[test]
    fn apply_wrappers_return_their_table_expression() {
        let colors = eval_table("ALLSELECTEDAPPLY(VALUES(Products[Color]))").expect("ALLSELECTEDAPPLY");
        assert_eq!(colors.rows.len(), 3);
        let same = eval_table("ALLSELECTEDREMOVE(VALUES(Products[Color]))").expect("ALLSELECTEDREMOVE");
        assert_eq!(same.rows.len(), 3);
        let shadow = eval_table("SHADOWCLUSTER(VALUES(Products[Color]))").expect("SHADOWCLUSTER");
        assert_eq!(shadow.rows.len(), 3);
        let nonfilter = eval_table("NONFILTER(VALUES(Products[Color]))").expect("NONFILTER");
        assert_eq!(nonfilter.rows.len(), 3);

        let empty = eval_table("ALWAYSAPPLY(FILTER(VALUES(Products[Color]), FALSE))").expect("ALWAYSAPPLY");
        assert!(empty.rows.is_empty());
    }

    #[test]
    fn dependon_matches_and_hides_the_leading_columns() {
        let table =
            eval_table("ADDCOLUMNS(VALUES(Products[ProductKey]), \"Match\", COUNTROWS(DEPENDON(Products, Products[ProductKey])))").expect("DEPENDON");
        assert_eq!(table.rows.len(), 4);
        assert_eq!(column(&table, "Match"), vec![Scalar::Integer(1); 4]);

        let dependent = eval_table("DEPENDON(Products, Products[ProductKey])").expect_err("no row context");
        assert!(dependent.contains("column reference") || dependent.contains("row"), "{dependent}");
    }

    #[test]
    fn groupcrossapply_summarises_groups_with_filter_tables() {
        let table = eval_table("GROUPCROSSAPPLY(Sales[Region], ALL(Sales), \"Amount\", [Total Amount])").expect("GROUPCROSSAPPLY");
        assert_eq!(column(&table, "Region"), vec![Scalar::String("East".into()), Scalar::String("West".into())]);
        assert_eq!(column(&table, "Amount"), vec![Scalar::Decimal(400.0), Scalar::Decimal(600.0)]);

        // Rows whose expressions are all blank are omitted.
        let dropped = eval_table("GROUPCROSSAPPLY(Sales[Region], ALL(Sales), \"Nothing\", BLANK())").expect("GROUPCROSSAPPLY");
        assert!(dropped.rows.is_empty());

        // Without expressions the call simply lists the groups.
        let groups = eval_table("GROUPCROSSAPPLY(Sales[Region], ALL(Sales))").expect("GROUPCROSSAPPLY");
        assert_eq!(groups.rows.len(), 2);
    }

    #[test]
    fn groupcrossapplytable_adds_table_expressions() {
        let table = eval_table("GROUPCROSSAPPLYTABLE(Sales[Region], ALL(Sales), \"\", VALUES(Sales[ProductKey]))").expect("GROUPCROSSAPPLYTABLE");
        // East sells products 1 and 2; West sells products 1 and 3.
        assert_eq!(
            column(&table, "Region"),
            vec![Scalar::String("East".into()), Scalar::String("East".into()), Scalar::String("West".into()), Scalar::String("West".into())]
        );
        assert_eq!(column(&table, "ProductKey"), vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(1), Scalar::Integer(3)]);
    }

    #[test]
    fn groupcrossapplytable_bounds_the_bytes_it_copies() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: None };
        let table = |name: &str, columns: Vec<ModelColumn>, rows: Vec<Vec<Scalar>>| ModelTable { name: name.into(), columns, rows };
        // One 1 MiB cell crossed with 150 rows per group: each of the two groups stays under the
        // byte ceiling, the two together do not.
        let mut model = DataModel {
            tables: vec![
                table("Ids", vec![column("Group"), column("Id")], (0..300).map(|id| vec![Scalar::Integer(id % 2), Scalar::Integer(id)]).collect()),
                table("Wide", vec![column("Text")], vec![vec![Scalar::String("x".repeat(1 << 20))]]),
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let source = "GROUPCROSSAPPLYTABLE(Ids[Group], \"\", VALUES(Ids[Id]), \"\", VALUES(Wide[Text]))";
        let bound = Binder::new(&model).bind_expression(&parse_expression(source).expect("parse")).expect("bind");
        // Only the row count of an unexpected result: its cells would flood the failure output.
        let error = evaluator(&model).evaluate_table(&bound).map(|table| table.rows.len()).expect_err("over the byte ceiling");
        assert!(error.to_string().contains("too large to materialize"), "{error}");
    }

    #[test]
    fn apply_group_domains_and_cluster_joins_bound_the_bytes_they_copy() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: None };
        let table = |name: &str, columns: Vec<ModelColumn>, rows: Vec<Vec<Scalar>>| ModelTable { name: name.into(), columns, rows };
        // 100 distinct 32 KiB texts in each of two columns: the 10,000 combined tuples are far
        // below the row ceiling but would copy about 650 MB.
        let wide = |tag: &str, id: usize| Scalar::String(format!("{tag}{id:04}{}", "x".repeat(32 * 1024)));
        let mut model = DataModel {
            tables: vec![
                table("Wide", vec![column("A"), column("B")], (0..100).map(|id| vec![wide("a", id), wide("b", id)]).collect()),
                table("Ids", vec![column("Group"), column("Id")], (0..300).map(|id| vec![Scalar::Integer(id), Scalar::Integer(id)]).collect()),
                table("One", vec![column("Text")], vec![vec![Scalar::String("x".repeat(1 << 20))]]),
                table("Empty", vec![column("Region")], Vec::new()),
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let sources = [
            // The cross product of the two group columns' domains.
            "GROUPCROSSAPPLY(Wide[A], Wide[B], ALL(Ids))",
            "GROUPCROSSAPPLYTABLE(Wide[A], Wide[B], ALL(Ids))",
            // A computed 1 MiB text repeated in each of 300 groups.
            "GROUPCROSSAPPLY(Ids[Group], \"Text\", SELECTEDVALUE(One[Text]))",
            // A natural join of two scans on `J` pairs every row with every row.
            "FILTERCLUSTER(Ids[Group], \"\", SELECTCOLUMNS(Wide, \"J\", 1, \"A\", Wide[A]), SELECTCOLUMNS(Wide, \"J\", 1, \"B\", Wide[B]))",
        ];
        for source in sources {
            let bound = Binder::new(&model).bind_expression(&parse_expression(source).expect("parse")).expect("bind");
            // Only the row count of an unexpected result: its cells would flood the failure output.
            let error = evaluator(&model).evaluate_table(&bound).map(|table| table.rows.len()).expect_err(source);
            assert!(error.to_string().contains("too large to materialize"), "{source}: {error}");
        }
        for source in ["GROUPCROSSAPPLY(Wide[A], Wide[B], Empty[Region])", "GROUPCROSSAPPLYTABLE(Wide[A], Wide[B], Empty[Region])"] {
            let bound = Binder::new(&model).bind_expression(&parse_expression(source).expect("parse")).expect("bind");
            let table = evaluator(&model).evaluate_table(&bound).expect(source);
            assert!(table.rows.is_empty(), "{source} must return no rows");
        }
    }

    #[test]
    fn filtercluster_correlates_scans_with_groups() {
        // The result is the grouped natural join: one row per group, no scan payload.
        let table = eval_table("FILTERCLUSTER(Sales[Region], ALL(Sales), \"\", VALUES(Sales[ProductKey]))").expect("FILTERCLUSTER");
        assert_eq!(table.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), vec!["Region"]);
        assert_eq!(table.rows.len(), 2);
        assert_eq!(column(&table, "Region"), vec![Scalar::String("East".into()), Scalar::String("West".into())]);

        let error = eval_table("FILTERCLUSTER(Sales[Region], ALL(Sales), ALL(Sales), VALUES(Sales[ProductKey]))").expect_err("missing separator");
        assert!(error.contains("separator"), "{error}");
    }

    #[test]
    fn filtercluster_cross_joins_group_columns_from_different_tables() {
        // `Products[Category]` and `Sales[Region]` come from different tables: each table's domain is
        // built with same-table auto-exist, then the domains are cross-joined.
        let table = eval_table("FILTERCLUSTER(Products[Category], Sales[Region], \"\", VALUES(Sales[ProductKey]))").expect("cross-table cluster");
        assert_eq!(table.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), vec!["Category", "Region"]);
        // (A, East) keeps ProductKeys 1 and 2, (A, West) keeps 1, (B, East) keeps none, (B, West)
        // keeps 3: three crossed groups have a matching scan row.
        assert_eq!(table.rows.len(), 3);
        assert_eq!(
            column(&table, "Category"),
            vec![Scalar::String("A".into()), Scalar::String("A".into()), Scalar::String("B".into())],
            "the first table's domain is crossed with the second's"
        );
        assert_eq!(
            column(&table, "Region"),
            vec![Scalar::String("East".into()), Scalar::String("West".into()), Scalar::String("West".into())],
            "the (B, East) group has no scan row"
        );
    }

    #[test]
    fn apply_functions_reject_cross_joins_above_the_row_limit() {
        // Three 101-row scans cross-join to 1,030,301 rows, above the 1,000,000-row ceiling every
        // row-generating table function enforces, so the scan is rejected instead of allocated.
        let cross_apply = "GROUPCROSSAPPLYTABLE(Sales[Region], ALL(Sales), \"\", GENERATESERIES(1, 101), \"\", \
                       GENERATESERIES(1, 101), \"\", GENERATESERIES(1, 101))";
        // FILTERCLUSTER natural-joins scans on their common columns, so the scans carry distinct
        // column names to keep them a cross join.
        let filter_cluster = "FILTERCLUSTER(Sales[Region], ALL(Sales), \"\", \
                          SELECTCOLUMNS(GENERATESERIES(1, 101), \"A\", [Value]), \
                          SELECTCOLUMNS(GENERATESERIES(1, 101), \"B\", [Value]), \
                          SELECTCOLUMNS(GENERATESERIES(1, 101), \"C\", [Value]))";
        for (function, expression) in [("GROUPCROSSAPPLYTABLE", cross_apply), ("FILTERCLUSTER", filter_cluster)] {
            let error = eval_table(expression).expect_err("oversized cross join");
            assert!(error.contains("too large"), "{function}: {error}");
        }
    }

    #[test]
    fn filtercluster_keeps_the_scan_columns_without_groups() {
        // `NoSales[Region]` has no rows, so the group product is empty; the scan still runs once so the
        // result keeps its columns (and no rows).
        let table = eval_table("FILTERCLUSTER(NoSales[Region], ALL(Sales), \"\", ROW(\"X\", 1))").expect("empty group domain");
        assert!(table.rows.is_empty());
        assert_eq!(table.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), vec!["Region"]);
    }

    #[test]
    fn relatedtable_matches_numeric_key_variants() {
        // The index and the probe share one relationship identity: an `Integer(2)` fact key finds a
        // `Decimal(2.0)` dimension key.
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "Dim".into(),
                    columns: vec![
                        ModelColumn { name: "Key".into(), data_type: Some("Double".into()) },
                        ModelColumn { name: "Name".into(), data_type: Some("String".into()) },
                    ],
                    rows: vec![vec![Scalar::Decimal(2.0), Scalar::String("Two".into())]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Fact".into(),
                from_column: "Key".into(),
                to_table: "Dim".into(),
                to_column: "Key".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let expr = parse_expression("ADDCOLUMNS(Dim, \"N\", COUNTROWS(RELATEDTABLE(Fact)))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(column(&table, "N"), vec![Scalar::Integer(1)]);
    }

    #[test]
    fn group_cross_apply_keeps_the_scan_columns_without_groups() {
        // An empty group domain must still return the scan columns, not the group columns alone.
        let table = eval_table("GROUPCROSSAPPLYTABLE(NoSales[Region], ALL(Sales), \"\", ROW(\"X\", 1))").expect("empty group domain");
        assert!(table.rows.is_empty());
        assert_eq!(table.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), vec!["Region", "X"]);
    }

    #[test]
    fn apply_functions_reject_missing_group_columns() {
        // Argument kinds are validated at bind time; a non-column group argument never reaches the
        // evaluator.
        assert!(eval_table("GROUPCROSSAPPLY(1, ALL(Sales))").is_err());
        assert!(eval_table("FILTERCLUSTER(1, ALL(Sales), \"\", VALUES(Sales[ProductKey]))").is_err());
    }

    #[test]
    fn all_removes_the_tables_own_filters_for_table_expressions() {
        // The cell's own filter hides two of the four rows.
        assert_eq!(eval_east("COUNTROWS(Sales)").expect("COUNTROWS"), Scalar::Integer(2));
        // `ALL(Sales)` is the whole table, so an aggregate over it ignores the cell's filter.
        assert_eq!(eval_east("COUNTROWS(ALL(Sales))").expect("ALL"), Scalar::Integer(4));
        assert_eq!(eval_east("SUMX(ALL(Sales), Sales[Amount])").expect("SUMX"), Scalar::Decimal(1000.0));
        // `ALL` on a column drops that column's filter but keeps the others.
        assert_eq!(eval_east("COUNTROWS(ALL(Sales[Region]))").expect("ALL(column)"), Scalar::Integer(2));
    }

    #[test]
    fn allexcept_keeps_only_the_named_columns_filters_in_calculate() {
        let model = model();
        let evaluator = evaluator(&model);
        let sales = model.table_index("Sales").expect("Sales");
        let region = model.column_index(sales, "Region").expect("Region");
        let amount = model.column_index(sales, "Amount").expect("Amount");
        let mut filters = FilterContext::default();
        filters.set(sales, region, [ScalarKey::from(&Scalar::String("East".into()))]);
        filters.set(sales, amount, [ScalarKey::from(&Scalar::Integer(100))]);
        let eval_with = |src: &str| {
            let expr = parse_expression(src).map_err(|error| error.to_string()).expect("parse");
            let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string()).expect("bind");
            evaluator.evaluate_with(&bound, filters.clone()).map_err(|error| error.to_string())
        };
        // Both filters together keep one row.
        assert_eq!(eval_with("COUNTROWS(Sales)").expect("COUNTROWS"), Scalar::Integer(1));
        // ALLEXCEPT keeps the region filter and drops the amount one: two East rows remain.
        assert_eq!(eval_with("CALCULATE(COUNTROWS(Sales), ALLEXCEPT(Sales, Sales[Region]))").expect("ALLEXCEPT"), Scalar::Integer(2));
    }

    #[test]
    fn selectcolumns_projects_only_the_named_columns() {
        let table = eval_table("SELECTCOLUMNS(Sales, \"R\", Sales[Region])").expect("SELECTCOLUMNS");
        assert_eq!(table.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), vec!["R"]);
        assert_eq!(
            column(&table, "R"),
            vec![Scalar::String("East".into()), Scalar::String("West".into()), Scalar::String("East".into()), Scalar::String("West".into())]
        );
        // ADDCOLUMNS still keeps the source columns and appends to them.
        let added = eval_table("ADDCOLUMNS(Sales, \"Double\", Sales[Amount] * 2)").expect("ADDCOLUMNS");
        assert_eq!(added.columns.len(), 6);
        assert_eq!(column(&added, "Double"), vec![Scalar::Integer(200), Scalar::Integer(400), Scalar::Integer(600), Scalar::Integer(800)]);
    }

    #[test]
    fn topn_applies_each_order_pair_and_keeps_ties() {
        let ascending = eval_table("TOPN(2, Sales, Sales[Amount], ASC)").expect("TOPN asc");
        assert_eq!(column(&ascending, "Amount"), vec![Scalar::Integer(100), Scalar::Integer(200)]);
        let descending = eval_table("TOPN(2, Sales, Sales[Amount], DESC)").expect("TOPN desc");
        assert_eq!(column(&descending, "Amount"), vec![Scalar::Integer(400), Scalar::Integer(300)]);
        // The second pair breaks the ties of the first: East rows first, larger amount first.
        let two_keys = eval_table("TOPN(2, Sales, Sales[Region], ASC, Sales[Amount], DESC)").expect("TOPN two keys");
        assert_eq!(column(&two_keys, "Amount"), vec![Scalar::Integer(300), Scalar::Integer(100)]);
        // Ties at the cutoff are all kept: both East rows come back for one requested row.
        let tie = eval_table("TOPN(1, Sales, Sales[Region], ASC)").expect("TOPN tie");
        assert_eq!(column(&tie, "Amount"), vec![Scalar::Integer(100), Scalar::Integer(300)]);
    }

    #[test]
    fn topn_ties_signed_zeros_and_blank_whatever_the_input_order() {
        // `-Z[Amount]` yields -0.0 for `0.0`, `0.0` for `-0.0` and a whole zero for BLANK: all three
        // tie, so the cutoff keeps all of them and does not depend on where each row sits.
        let amounts = [Scalar::Decimal(-0.0), Scalar::Decimal(0.0), Scalar::Blank, Scalar::Decimal(5.0)];
        let orders: [[usize; 4]; 4] = [[0, 1, 2, 3], [2, 1, 0, 3], [1, 2, 0, 3], [3, 2, 1, 0]];
        for order in orders {
            let rows = order.iter().map(|&index| vec![Scalar::Integer(index as i64), amounts[index].clone()]).collect();
            let mut model = DataModel {
                tables: vec![ModelTable {
                    name: "Z".into(),
                    columns: vec![ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) }, number_column("Amount")],
                    rows,
                }],
                relationships: Vec::new(),
                measures: Vec::new(),
            };
            model.parse_formulas().expect("model parses");
            let evaluator = evaluator(&model);
            let expr = parse_expression("TOPN(2, Z, -Z[Amount], DESC)").expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).expect("TOPN");
            let mut ids = column(&table, "Id");
            ids.sort_by_key(|id| format!("{id:?}"));
            assert_eq!(ids, vec![Scalar::Integer(0), Scalar::Integer(1), Scalar::Integer(2)], "input order {order:?}");
        }
    }

    #[test]
    fn allcrossfiltered_removes_filters_from_cross_filtering_tables() {
        // Products[Category] = "A" restricts Sales to ProductKey 1, 1 and 2: three rows.
        let model = model();
        let evaluator = evaluator(&model);
        let products = model.table_index("Products").expect("Products");
        let category = model.column_index(products, "Category").expect("Category");
        let mut filters = FilterContext::default();
        filters.set(products, category, [ScalarKey::from(&Scalar::String("A".into()))]);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_with(&bound, filters.clone()).map_err(|error| error.message)
        };
        assert_eq!(run("COUNTROWS(Sales)").expect("filtered"), Scalar::Integer(3));
        // ALLCROSSFILTERED is a modifier: it drops the Products filter that cross-filters Sales.
        assert_eq!(run("CALCULATE(COUNTROWS(Sales), ALLCROSSFILTERED(Sales))").expect("all cross filtered"), Scalar::Integer(4));
    }

    #[test]
    fn apply_table_filters_keep_their_row_combinations() {
        // T holds (1,1), (1,2), (2,1) and (2,2). The filter keeps the rows where A = B, so the
        // projected per-column sets {1,2} x {1,2} must not re-admit (1,2) and (2,1).
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Grid".into(),
                columns: vec![
                    ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(1)],
                    vec![Scalar::Integer(1), Scalar::Integer(2)],
                    vec![Scalar::Integer(2), Scalar::Integer(1)],
                    vec![Scalar::Integer(2), Scalar::Integer(2)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(run("COUNTROWS(Grid)").expect("unfiltered"), Scalar::Integer(4));
        assert_eq!(run("COUNTROWS(CALCULATETABLE(Grid, FILTER(Grid, Grid[A] = Grid[B])))").expect("tuple filter"), Scalar::Integer(2));
    }

    #[test]
    fn is_filtered_sees_tuple_backed_direct_filters() {
        assert_eq!(eval("CALCULATE(ISFILTERED(Sales[Region]), FILTER(Sales, Sales[Region] = \"East\"))"), Ok(Scalar::Boolean(true)));
        // A relation propagates the filter to Products, but does not filter its columns directly.
        assert_eq!(eval("CALCULATE(ISFILTERED(Products[Color]), FILTER(Sales, Sales[Region] = \"East\"))"), Ok(Scalar::Boolean(false)));
        // An empty tuple group still names the column it rejects.
        assert_eq!(eval("CALCULATE(ISFILTERED(Sales[Amount]), FILTER(Sales, FALSE()))"), Ok(Scalar::Boolean(true)));
    }

    #[test]
    fn window_identity_resolves_same_named_columns_by_origin() {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let expr = parse_expression("COUNTROWS(OFFSET(0, SUMMARIZECOLUMNS(A[K], B[K]), ORDERBY(B[K]), MATCHBY(B[K])))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let mut filters = FilterContext::default();
        filters.set(1, 0, [ScalarKey::Integer(10)]);
        assert_eq!(evaluator.evaluate_with(&bound, filters).expect("offset returns the pinned row"), Scalar::Integer(1));
    }

    #[test]
    fn filtered_grouped_table_resolves_qualified_columns() {
        // The summary has column origins but no table-wide lineage; the row frame must still
        // expose Sales[Region] to the qualified predicate.
        assert_eq!(eval("COUNTROWS(FILTER(SUMMARIZECOLUMNS(Sales[Region]), Sales[Region] = \"East\"))"), Ok(Scalar::Integer(1)));
        assert_eq!(eval("COUNTROWS(FILTER(SUMMARIZECOLUMNS(Sales[Region]), [Region] = \"East\"))"), Ok(Scalar::Integer(1)));
    }

    #[test]
    fn offset_matches_the_current_row_under_the_text_collation() {
        // The model collation ignores case, so the "east" row finds its own position in the relation
        // instead of failing to match "East".
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Tag".into(),
                columns: vec![ModelColumn { name: "Name".into(), data_type: Some("String".into()) }],
                rows: vec![vec![Scalar::String("East".into())], vec![Scalar::String("east".into())], vec![Scalar::String("West".into())]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let expr = parse_expression("ADDCOLUMNS(Tag, \"Next\", SUMX(OFFSET(1, ORDERBY(Tag[Name])), 1))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        // Both East spellings have the same successor; the last row has none. A frame that
        // wrongly anchored on West would make the lower-case row answer blank.
        assert_eq!(table.column(table.column_index("Next").expect("Next column")), vec![Scalar::Decimal(1.0), Scalar::Decimal(1.0), Scalar::Blank]);
    }

    #[test]
    fn calculate_filter_arguments_intersect_instead_of_replacing_each_other() {
        // Grid holds (1,1) and (2,2). The two table-filter arguments are ANDed, so the intersection
        // is empty; the second argument must not delete the tuple group the first installed.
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
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(
            run("CALCULATE(COUNTROWS(Grid), FILTER(Grid, Grid[A] = 1), FILTER(Grid, Grid[A] = 2))").expect("intersection"),
            Scalar::Blank,
            "the two sibling table filters keep an empty intersection"
        );
        assert_eq!(
            run("CALCULATE(COUNTROWS(Grid), FILTER(Grid, Grid[A] >= 1), FILTER(Grid, Grid[B] <= 2))").expect("conjunction"),
            Scalar::Integer(2),
            "both sibling groups restrict the rows"
        );
        assert_eq!(
            run("CALCULATE(COUNTROWS(Grid), Grid[A] = 1, Grid[A] = 2)").expect("scalar intersection"),
            Scalar::Blank,
            "two scalar filter arguments on one column intersect"
        );
        assert_eq!(
            run("CALCULATE(COUNTROWS(Grid), Grid[A] = 1, FILTER(Grid, Grid[B] = 1))").expect("scalar and table"),
            Scalar::Integer(1),
            "a scalar sibling and a table sibling narrow each other"
        );
    }

    #[test]
    fn keepfilters_merges_only_the_groups_its_argument_adds() {
        // The outer table filter installs one tuple group. Every `KEEPFILTERS` argument narrows by
        // its own filter and must not re-append the inherited group, which doubles the group list per
        // argument (an exponential list for the sixteen arguments below) without narrowing anything.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Grid".into(),
                columns: vec![
                    ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(1)],
                    vec![Scalar::Integer(1), Scalar::Integer(2)],
                    vec![Scalar::Integer(2), Scalar::Integer(1)],
                    vec![Scalar::Integer(2), Scalar::Integer(2)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        let arguments = vec!["KEEPFILTERS(Grid[A] = 1)"; 16].join(", ");
        let src = format!("CALCULATE(CALCULATE(COUNTROWS(Grid), {arguments}), FILTER(Grid, Grid[A] >= 1))");
        assert_eq!(run(&src).expect("nested keepfilters"), Scalar::Integer(2), "the intersection still keeps the A=1 rows");
        // A KEEPFILTERS argument that adds an empty group still rejects every row.
        assert_eq!(
            run("CALCULATE(COUNTROWS(Grid), FILTER(Grid, Grid[A] >= 1), KEEPFILTERS(FILTER(Grid, FALSE)))").expect("empty group"),
            Scalar::Blank
        );
    }

    #[test]
    fn allcrossfiltered_honours_a_userrelationship_override() {
        // The filtered dimension is reachable only over the relationship the outer USERELATIONSHIP
        // activates: the active DateKey edge goes to a different dimension. ALLCROSSFILTERED must walk
        // the activated edge (not skip it as an inactive model relationship); if it ignored the
        // override the dimension filter would stay and the sum would be 10 instead of 30.
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![
                        ModelColumn { name: "DateKey".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "AltKey".into(), data_type: Some("Int64".into()) },
                        number_column("Amount"),
                    ],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(10)],
                        vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::Integer(20)],
                    ],
                },
                ModelTable {
                    name: "DimDate".into(),
                    columns: vec![
                        ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Label".into(), data_type: Some("String".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(1), Scalar::String("One".into())], vec![Scalar::Integer(2), Scalar::String("Two".into())]],
                },
                ModelTable {
                    name: "DimAlt".into(),
                    columns: vec![
                        ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Label".into(), data_type: Some("String".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(1), Scalar::String("One".into())], vec![Scalar::Integer(2), Scalar::String("Two".into())]],
                },
            ],
            relationships: vec![
                Relationship {
                    from_table: "Fact".into(),
                    from_column: "DateKey".into(),
                    to_table: "DimDate".into(),
                    to_column: "Key".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "Fact".into(),
                    from_column: "AltKey".into(),
                    to_table: "DimAlt".into(),
                    to_column: "Key".into(),
                    bidirectional: false,
                    inactive: true,
                },
            ],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        // Only the activated edge connects DimAlt to Fact, so the filter reaches the AltKey row.
        assert_eq!(
            run("CALCULATE(SUM(Fact[Amount]), USERELATIONSHIP(Fact[AltKey], DimAlt[Key]), DimAlt[Label] = \"Two\")").expect("activated relationship"),
            Scalar::Decimal(10.0),
            "the filter reaches Fact over the activated relationship only"
        );
        assert_eq!(
            run("CALCULATE(CALCULATE(SUM(Fact[Amount]), ALLCROSSFILTERED(Fact)), \
             USERELATIONSHIP(Fact[AltKey], DimAlt[Key]), DimAlt[Label] = \"Two\")")
            .expect("allcrossfiltered over the override"),
            Scalar::Decimal(30.0),
            "ALLCROSSFILTERED removes the filter reached over the activated relationship"
        );
    }

    #[test]
    fn offset_non_column_order_key_needs_the_whole_relation_row() {
        // With no MATCHBY, a non-column ORDERBY key cannot name a row: a partition pin alone must not
        // stand in for the whole row identity, so the unpinnable key leaves the current row unknown.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Rows".into(),
                columns: vec![
                    ModelColumn { name: "Seq".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                    number_column("Value"),
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::String("East".into()), Scalar::Integer(10)],
                    vec![Scalar::Integer(2), Scalar::String("West".into()), Scalar::Integer(20)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let rows = model.table_index("Rows").expect("Rows");
        let region = model.column_index(rows, "Region").expect("Region");
        let seq = model.column_index(rows, "Seq").expect("Seq");
        let run = |src: &str| {
            let mut filters = FilterContext::default();
            filters.set(rows, region, [ScalarKey::from(&Scalar::String("East".into()))]);
            filters.set(rows, seq, [ScalarKey::from(&Scalar::Integer(99))]);
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_with(&bound, filters).map_err(|error| error.message)
        };
        // `Seq = 99` is absent from the relation, so both ORDERBY forms resolve to no current row and
        // return the documented empty relation — not a missing-row-context error.
        let plain = run("COUNTROWS(OFFSET(0, ALL(Rows), ORDERBY(Rows[Seq])))").expect("the plain-column form resolves to no row");
        let expression = run("COUNTROWS(OFFSET(0, ALL(Rows), ORDERBY(Rows[Seq] + 0), PARTITIONBY(Rows[Region])))")
            .expect("the expression form resolves to no row");
        assert_eq!(plain, Scalar::Blank);
        assert_eq!(expression, Scalar::Blank);
    }

    #[test]
    fn offset_enumerates_unpinned_identity_columns_from_the_parent_context() {
        // A non-column ORDERBY key makes the whole relation row the identity. With Seq and Region
        // pinned but Value open, the parent context holds one row (East/1/10), so OFFSET resolves it
        // instead of failing for a missing row context.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Rows".into(),
                columns: vec![
                    ModelColumn { name: "Seq".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                    number_column("Value"),
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::String("East".into()), Scalar::Integer(10)],
                    vec![Scalar::Integer(2), Scalar::String("West".into()), Scalar::Integer(20)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let rows = model.table_index("Rows").expect("Rows");
        let region = model.column_index(rows, "Region").expect("Region");
        let seq = model.column_index(rows, "Seq").expect("Seq");
        let run = |src: &str, seq_value: i64| {
            let mut filters = FilterContext::default();
            filters.set(rows, region, [ScalarKey::from(&Scalar::String("East".into()))]);
            filters.set(rows, seq, [ScalarKey::from(&Scalar::Integer(seq_value))]);
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_with(&bound, filters).map_err(|error| error.message)
        };
        assert_eq!(
            run("MAXX(OFFSET(0, ALL(Rows), ORDERBY(Rows[Seq] + 0), PARTITIONBY(Rows[Region])), Rows[Value])", 1)
                .expect("the unpinned Value column comes from the parent context"),
            Scalar::Integer(10)
        );
    }

    #[test]
    fn offset_emits_each_destination_row_once() {
        // The parent context holds Id Integer(0) and Decimal(0.0), which compare equal; the relation
        // keeps only the integer row, so both parent keys name that row and the union emits it once.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Rows".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Value".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(0), Scalar::Integer(10)], vec![Scalar::Decimal(0.0), Scalar::Integer(20)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(
            run("COUNTROWS(OFFSET(0, FILTER(Rows, Rows[Value] = 10), ORDERBY(Rows[Id]), MATCHBY(Rows[Id])))").expect("deduplicated union"),
            Scalar::Integer(1)
        );
    }

    #[test]
    fn offset_appends_relation_columns_to_a_nonunique_order_key() {
        // (Seq=1, Id=10) and (Seq=1, Id=20): ORDERBY(Seq) alone cannot identify a row, so the
        // documented fallback appends Id to the ordering and to the identity; OFFSET(0) returns both.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Rows".into(),
                columns: vec![
                    ModelColumn { name: "Seq".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Value".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(10), Scalar::Integer(100)],
                    vec![Scalar::Integer(1), Scalar::Integer(20), Scalar::Integer(200)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(run("COUNTROWS(OFFSET(0, Rows, ORDERBY(Rows[Seq])))").expect("disambiguated ordering"), Scalar::Integer(2));
    }

    #[test]
    fn offset_emits_each_identity_once_for_a_large_relation() {
        // One thousand distinct identities: every parent combination resolves to its own row and each
        // is emitted once. The assertion guards the result (no row lost or duplicated at scale); the
        // single index build is structural, so it is not measured by wall-clock time here.
        let rows: Vec<Vec<Scalar>> = (0..1_000).map(|id| vec![Scalar::Integer(id), Scalar::Integer(id * 2)]).collect();
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Big".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Value".into(), data_type: Some("Int64".into()) },
                ],
                rows,
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(run("COUNTROWS(OFFSET(0, Big, ORDERBY(Big[Id]), MATCHBY(Big[Id])))").expect("indexed identity"), Scalar::Integer(1_000));
    }

    #[test]
    fn offset_resolves_matchby_inside_the_frame_partition() {
        // Two partitions share Id=7: the row-frame lookup must include the frame's partition, or both
        // rows resolve to partition 1's row.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Rows".into(),
                columns: vec![
                    ModelColumn { name: "P".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "V".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(7), Scalar::Integer(100)],
                    vec![Scalar::Integer(2), Scalar::Integer(7), Scalar::Integer(200)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        // The filter names both partition values, so `sorted_entries` keeps both partitions: without
        // the partition comparison the second row would resolve to partition 1's row.
        let expr = parse_expression(
            "CALCULATETABLE(ADDCOLUMNS(Rows, \"R\", MAXX(OFFSET(0, Rows, PARTITIONBY(Rows[P]), MATCHBY(Rows[Id])), Rows[V])), Rows[P] IN {1, 2})",
        )
        .expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(column(&table, "R"), vec![Scalar::Integer(100), Scalar::Integer(200)]);
    }

    #[test]
    fn offset_identity_keeps_large_integers_exact() {
        // 9007199254740992 and 9007199254740993 share an f64; the identity must keep them apart.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Big".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "V".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(9_007_199_254_740_992), Scalar::Integer(10)],
                    vec![Scalar::Integer(9_007_199_254_740_993), Scalar::Integer(20)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(run("COUNTROWS(OFFSET(0, Big, ORDERBY(Big[Id]), MATCHBY(Big[Id])))").expect("indexed identity"), Scalar::Integer(2));
        let expr = parse_expression("ADDCOLUMNS(Big, \"R\", MAXX(OFFSET(0, Big, ORDERBY(Big[Id]), MATCHBY(Big[Id])), Big[V]))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(column(&table, "R"), vec![Scalar::Integer(10), Scalar::Integer(20)]);
    }

    #[test]
    fn relationship_filter_scans_fold_text_like_the_grouping_lookup() {
        // The fact key "east" and the dimension key "East" are one value under the model collation, so
        // a filter on the dimension's label must keep the fact row instead of dropping it.
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![ModelColumn { name: "Key".into(), data_type: Some("String".into()) }, number_column("Amount")],
                    rows: vec![vec![Scalar::String("east".into()), Scalar::Integer(10)]],
                },
                ModelTable {
                    name: "Dim".into(),
                    columns: vec![
                        ModelColumn { name: "Key".into(), data_type: Some("String".into()) },
                        ModelColumn { name: "Label".into(), data_type: Some("String".into()) },
                    ],
                    rows: vec![vec![Scalar::String("East".into()), Scalar::String("Retail".into())]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Fact".into(),
                from_column: "Key".into(),
                to_table: "Dim".into(),
                to_column: "Key".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(
            run("CALCULATE(SUM(Fact[Amount]), Dim[Label] = \"Retail\")").expect("folded filter scan"),
            Scalar::Decimal(10.0),
            "the case-different fact key still joins the filtered dimension row"
        );
    }

    // ---------------------------------------------------------------------------------------------
    // Default ordering, tie resolution, parent-context anchors and partitions
    // ---------------------------------------------------------------------------------------------

    #[test]
    fn index_defaults_the_ordering_to_the_relation_columns() {
        // T[K] is stored [2, 1]: an omitted ORDERBY sorts by every non-partition column of the
        // relation, not by storage order (INDEX/OFFSET/WINDOW remarks).
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(2)], vec![Scalar::Integer(1)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).map_err(|error| error.message)
        };
        let first = run("INDEX(1, T)").expect("INDEX without ORDERBY");
        assert_eq!(column(&first, "K"), vec![Scalar::Integer(1)]);
        let first_window = run("WINDOW(1, ABS, 1, ABS, T)").expect("WINDOW without ORDERBY");
        assert_eq!(column(&first_window, "K"), vec![Scalar::Integer(1)]);
        let second_window = run("WINDOW(2, ABS, 2, ABS, T)").expect("WINDOW second row without ORDERBY");
        assert_eq!(column(&second_window, "K"), vec![Scalar::Integer(2)]);
    }

    #[test]
    fn index_resolves_order_ties_with_the_remaining_relation_columns() {
        // (Seq, Id) = (1, 20), (1, 10): Seq alone ties, so Id is appended to the ordering and both
        // INDEX and WINDOW sort every partition by Seq then Id.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "Seq".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(20)], vec![Scalar::Integer(1), Scalar::Integer(10)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).map_err(|error| error.message)
        };
        let index = run("INDEX(1, T, ORDERBY(T[Seq]))").expect("INDEX tie");
        assert_eq!(column(&index, "Id"), vec![Scalar::Integer(10)], "the storage order must not break the tie");
        let window = run("WINDOW(1, ABS, 1, ABS, T, ORDERBY(T[Seq]))").expect("WINDOW tie");
        assert_eq!(column(&window, "Id"), vec![Scalar::Integer(10)], "the storage order must not break the tie");
    }

    #[test]
    fn index_rejects_an_ordering_no_relation_column_can_disambiguate() {
        // Two identical rows: no additional column can tell them apart, the documented error case.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Dup".into(),
                columns: vec![
                    ModelColumn { name: "Seq".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(1), Scalar::Integer(10)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let expr = parse_expression("INDEX(1, Dup, ORDERBY(Dup[Seq]))").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("identical rows cannot be identified");
        assert!(error.message.contains("cannot identify"), "{error}");
    }

    #[test]
    fn window_relative_boundaries_union_each_parent_anchor() {
        // No row frame and no pinned identity: every existing parent-context anchor is evaluated and
        // the rows are unioned, so the [anchor-1, anchor+1] windows cover the whole relation.
        let table = eval_table("WINDOW(-1, REL, 1, REL, Sales, ORDERBY(Sales[OrderKey]))").expect("every parent anchor");
        assert_eq!(column(&table, "OrderKey"), vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(3), Scalar::Integer(4)]);

        // A single pinned anchor keeps the single-anchor path: only orders 1..3 surround order 2.
        let pinned =
            eval("CALCULATE(COUNTROWS(WINDOW(-1, REL, 1, REL, ALL(Sales), ORDERBY(Sales[OrderKey]))), Sales[OrderKey] = 2)").expect("pinned anchor");
        assert_eq!(pinned, Scalar::Integer(3));
    }

    #[test]
    fn index_uses_the_parent_context_for_open_partitions() {
        // OrderKey = 1 exists only in the East partition, so the West partition is not enumerated even
        // though `ALL(Sales)` holds it: the open Region column takes the parent context's values.
        // `MAX` reads numbers only, so the probe is the first row's amount: 100 in East, 200 in West.
        let index =
            eval("CALCULATE(MAXX(INDEX(1, ALL(Sales), ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region])), Sales[Amount]), Sales[OrderKey] = 1)")
                .expect("INDEX open partition");
        assert_eq!(index, Scalar::Integer(100));
        let window = eval(
        "CALCULATE(MAXX(WINDOW(1, ABS, 1, ABS, ALL(Sales), ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region])), Sales[Amount]), Sales[OrderKey] = 1)",
    )
    .expect("WINDOW open partition");
        assert_eq!(window, Scalar::Integer(100));

        // Without the outer value both partitions stay.
        let both = eval("COUNTROWS(INDEX(1, ALL(Sales), ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region])))").expect("both partitions");
        assert_eq!(both, Scalar::Integer(2));
    }

    #[test]
    fn offset_returns_an_empty_table_when_the_outer_row_is_not_in_the_relation() {
        // Every Sales frame anchors a row, but only order 1 exists in the filtered relation. The
        // frames for orders 2..4 name no relation row: the documented result is an empty table, not a
        // missing row-context error.
        let table =
            eval_table("ADDCOLUMNS(Sales, \"Next\", COUNTROWS(OFFSET(1, FILTER(ALL(Sales), Sales[OrderKey] = 1), ORDERBY(Sales[OrderKey]))))")
                .expect("a frame outside the relation is not a context error");
        assert_eq!(column(&table, "Next"), vec![Scalar::Blank; 4]);
    }

    // ---------------------------------------------------------------------------------------------
    // LOOKUP / LOOKUPVALUE coordinates
    // ---------------------------------------------------------------------------------------------

    #[test]
    fn lookup_applies_the_outer_coordinates_to_direct_columns() {
        // East is the current region: order 1 is visible (100), order 2 is a West row with no cell in
        // the East coordinate combination.
        assert_eq!(eval_east("LOOKUP(Sales[Amount], Sales[OrderKey], 1)"), Ok(Scalar::Integer(100)));
        assert_eq!(eval_east("LOOKUP(Sales[Amount], Sales[OrderKey], 2)"), Ok(Scalar::Blank));
    }

    #[test]
    fn lookup_rejects_ambiguous_related_values() {
        // A single order resolves one product; a region matches several orders whose related products
        // differ, so the result is ambiguous instead of the first fact row's product.
        assert_eq!(eval("LOOKUP(Products[Name], Sales[OrderKey], 3)"), Ok(Scalar::String("Gadget".into())));
        let error = eval("LOOKUP(Products[Name], Sales[Region], \"West\")").expect_err("Widget and Doohickey");
        assert!(error.contains("more than one row"), "{error}");
    }

    #[test]
    fn lookup_honours_a_userrelationship_override() {
        // `DimAlt` is reachable only over the model-inactive AltKey edge, which `USERELATIONSHIP`
        // activates for the calculation.
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![
                        ModelColumn { name: "DateKey".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "AltKey".into(), data_type: Some("Int64".into()) },
                        number_column("Amount"),
                    ],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(10)],
                        vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::Integer(20)],
                    ],
                },
                ModelTable {
                    name: "DimAlt".into(),
                    columns: vec![
                        ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Label".into(), data_type: Some("String".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(1), Scalar::String("One".into())], vec![Scalar::Integer(2), Scalar::String("Two".into())]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Fact".into(),
                from_column: "AltKey".into(),
                to_table: "DimAlt".into(),
                to_column: "Key".into(),
                bidirectional: false,
                inactive: true,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(
            run("CALCULATE(LOOKUP(DimAlt[Label], Fact[Amount], 10), USERELATIONSHIP(Fact[AltKey], DimAlt[Key]))")
                .expect("the activated edge resolves Two"),
            Scalar::String("Two".into())
        );
        let error = run("LOOKUP(DimAlt[Label], Fact[Amount], 10)").expect_err("the inactive edge stays excluded");
        assert!(error.contains("active relationship"), "{error}");
    }

    #[test]
    fn lookupvalue_keeps_filters_that_propagate_from_other_tables() {
        // A bidirectional relationship carries the Sales filter into Products: only Product 1 is
        // visible, so Product 2 has no match and the alternate result applies. A direct filter on the
        // result table is still cleared.
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Sales".into(),
                    columns: vec![ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) }, number_column("Amount")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(100)], vec![Scalar::Integer(2), Scalar::Integer(200)]],
                },
                ModelTable {
                    name: "Products".into(),
                    columns: vec![
                        ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Name".into(), data_type: Some("String".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(1), Scalar::String("Widget".into())], vec![Scalar::Integer(2), Scalar::String("Gadget".into())]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "ProductKey".into(),
                to_table: "Products".into(),
                to_column: "ProductKey".into(),
                bidirectional: true,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let sales = model.table_index("Sales").expect("Sales");
        let products = model.table_index("Products").expect("Products");
        let key = model.column_index(sales, "ProductKey").expect("ProductKey");
        let run = |filters: FilterContext, src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_with(&bound, filters).map_err(|error| error.message)
        };
        let mut sales_only = FilterContext::default();
        sales_only.set(sales, key, [ScalarKey::from(&Scalar::Integer(1))]);
        assert_eq!(
            run(sales_only.clone(), "LOOKUPVALUE(Products[Name], Products[ProductKey], 1)").expect("visible product"),
            Scalar::String("Widget".into())
        );
        assert_eq!(
            run(sales_only, "LOOKUPVALUE(Products[Name], Products[ProductKey], 2, \"Hidden\")").expect("propagated filter"),
            Scalar::String("Hidden".into())
        );

        let mut products_only = FilterContext::default();
        let products_key = model.column_index(products, "ProductKey").expect("ProductKey");
        products_only.set(products, products_key, [ScalarKey::from(&Scalar::Integer(1))]);
        // The pinned product is not the one being looked up, so the answer proves the result
        // table's own filters were cleared.
        assert_eq!(
            run(products_only, "LOOKUPVALUE(Products[Name], Products[ProductKey], 2, \"Hidden\")").expect("result-table filters are cleared"),
            Scalar::String("Gadget".into())
        );
    }

    // ---------------------------------------------------------------------------------------------
    // Apply/cluster forms: filter tables, NONFILTER, cross-table groups, FILTERCLUSTER joins
    // ---------------------------------------------------------------------------------------------

    #[test]
    fn groupcrossapplytable_applies_filter_tables_before_groups() {
        let filtered = eval_table("GROUPCROSSAPPLYTABLE(Sales[Region], FILTER(ALL(Sales), Sales[Region] = \"East\"), \"\", ROW(\"X\", 1))")
            .expect("filtered groups");
        assert_eq!(column(&filtered, "Region"), vec![Scalar::String("East".into())]);
        assert_eq!(filtered.rows.len(), 1);

        let all = eval_table("GROUPCROSSAPPLYTABLE(Sales[Region], \"\", ROW(\"X\", 1))").expect("unfiltered groups");
        assert_eq!(all.rows.len(), 2);
    }

    #[test]
    fn groupcrossapply_keeps_nonfilter_out_of_the_filter_context() {
        // The unwrapped filter table restricts the group context; NONFILTER consumes the modifier and
        // leaves the totals unrestricted.
        let restricted = eval_table("GROUPCROSSAPPLY(Sales[Region], FILTER(Sales, Sales[ProductKey] = 1), \"Amount\", [Total Amount])")
            .expect("filter table applies");
        assert_eq!(column(&restricted, "Amount"), vec![Scalar::Decimal(100.0), Scalar::Decimal(200.0)]);

        let unmodified = eval_table("GROUPCROSSAPPLY(Sales[Region], NONFILTER(FILTER(Sales, Sales[ProductKey] = 1)), \"Amount\", [Total Amount])")
            .expect("nonfilter hides the table");
        assert_eq!(column(&unmodified, "Amount"), vec![Scalar::Decimal(400.0), Scalar::Decimal(600.0)]);
    }

    #[test]
    fn groupcrossapply_accepts_group_columns_from_different_tables() {
        let summary = eval_table("GROUPCROSSAPPLY(Products[Category], Sales[Region], \"Mark\", 1)").expect("cross-table groups");
        assert_eq!(summary.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), vec!["Category", "Region", "Mark"]);
        assert_eq!(summary.rows.len(), 4);
        assert_eq!(
            column(&summary, "Category"),
            vec![Scalar::String("A".into()), Scalar::String("A".into()), Scalar::String("B".into()), Scalar::String("B".into())]
        );

        let table =
            eval_table("GROUPCROSSAPPLYTABLE(Products[Category], Sales[Region], \"\", ROW(\"Mark\", 1))").expect("cross-table groups in table form");
        assert_eq!(table.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), vec!["Category", "Region", "Mark"]);
        assert_eq!(table.rows.len(), 4);
    }

    #[test]
    fn filtercluster_returns_distinct_group_columns() {
        // `Sales` as the only scan has two rows per region; the grouped natural join returns each
        // group once and never exposes the scan payload.
        let table = eval_table("FILTERCLUSTER(Sales[Region], ALL(Sales), \"\", Sales)").expect("grouped cluster");
        assert_eq!(table.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), vec!["Region"]);
        assert_eq!(column(&table, "Region"), vec![Scalar::String("East".into()), Scalar::String("West".into())]);
    }

    #[test]
    fn filtercluster_natural_joins_scans_on_common_columns() {
        // Compatible projections of Sales share OrderKey while carrying different payload columns:
        // the natural join pairs their rows instead of rejecting the schemas.
        let joined = eval_table(
            "FILTERCLUSTER(Sales[Region], \"\", SELECTCOLUMNS(Sales, \"OrderKey\", Sales[OrderKey], \"Amount\", Sales[Amount]), \
         SELECTCOLUMNS(Sales, \"OrderKey\", Sales[OrderKey], \"Region\", Sales[Region]))",
        )
        .expect("different payload columns");
        assert_eq!(column(&joined, "Region"), vec![Scalar::String("East".into()), Scalar::String("West".into())]);

        // Disjoint common keys do not pair: neither group has a joined row, so the result is empty
        // and keeps the group-only schema.
        let disjoint = eval_table(
            "FILTERCLUSTER(Sales[Region], \"\", SELECTCOLUMNS(FILTER(ALL(Sales), Sales[OrderKey] = 1), \"OrderKey\", Sales[OrderKey]), \
         SELECTCOLUMNS(FILTER(ALL(Sales), Sales[OrderKey] = 3), \"OrderKey\", Sales[OrderKey]))",
        )
        .expect("disjoint keys");
        assert!(disjoint.rows.is_empty());
        assert_eq!(disjoint.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), vec!["Region"]);
    }

    #[test]
    fn filtercluster_indexes_disjoint_scan_keys() {
        // Two 50,000-row scans with no common key cannot pair; the old nested scan compared
        // 2.5 billion pairs before returning no rows.
        let table =
            eval_table("FILTERCLUSTER(Sales[Region], \"\", GENERATESERIES(1, 50000), GENERATESERIES(50001, 100000))").expect("disjoint large scans");
        assert!(table.rows.is_empty());
        assert_eq!(table.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), vec!["Region"]);
    }

    #[test]
    fn filtercluster_restricts_the_outer_apply() {
        // The cluster keeps only the East group; its restriction must restrict the outer apply's group
        // domain instead of being ignored, so West is not emitted.
        let table = eval_table(
        "GROUPCROSSAPPLY(Sales[Region], FILTERCLUSTER(Sales[Region], ALL(Sales), \"\", FILTER(Sales, Sales[Region] = \"East\")), \"Amount\", [Total Amount])",
    )
    .expect("nested FILTERCLUSTER filter");
        assert_eq!(column(&table, "Region"), vec![Scalar::String("East".into())]);
        assert_eq!(column(&table, "Amount"), vec![Scalar::Decimal(400.0)]);
    }

    #[test]
    fn calculate_table_filter_keeps_filters_on_columns_it_does_not_supply() {
        // `VALUES(T[A])` supplies only A, so the inherited B filter keeps applying. A full-table
        // filter replaces the inherited filters on the columns it supplies (in a nested CALCULATE),
        // while a sibling argument's filter is still ANDed with it.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(1), Scalar::Integer(2)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(
            run("CALCULATE(COUNTROWS(T), T[B] = 1, VALUES(T[A]))").expect("the omitted column keeps its filter"),
            Scalar::Integer(1),
            "A is supplied, B is not: the inherited B filter still applies"
        );
        assert_eq!(
            run("CALCULATE(COUNTROWS(T), T[B] = 1, VALUES(T))").expect("sibling filters still intersect"),
            Scalar::Integer(1),
            "the full-table filter replaces inherited filters, but a sibling argument's filter is ANDed"
        );
        assert_eq!(
            run("CALCULATE(CALCULATE(COUNTROWS(T), ALL(T)), T[B] = 1)").expect("the supplied columns replace inherited filters"),
            Scalar::Integer(2),
            "the inner table filter replaces the outer inherited B filter with both of its rows"
        );
    }

    #[test]
    fn treatas_keeps_multi_column_pairs_of_one_target_table() {
        // Two target columns describe row pairs: `(1,1)` and `(2,2)` must not admit `(1,2)`.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Fact".into(),
                columns: vec![
                    ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(1)],
                    vec![Scalar::Integer(1), Scalar::Integer(2)],
                    vec![Scalar::Integer(2), Scalar::Integer(2)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(
            run("CALCULATE(COUNTROWS(Fact), TREATAS(UNION(ROW(\"X\", 1, \"Y\", 1), ROW(\"X\", 2, \"Y\", 2)), Fact[A], Fact[B]))")
                .expect("tuple filter"),
            Scalar::Integer(2),
            "the cross pair (1,2) is not in the source table"
        );
        assert_eq!(run("CALCULATE(COUNTROWS(Fact), TREATAS({1, 2}, Fact[A]))").expect("single-column filter"), Scalar::Integer(3));
    }

    #[test]
    fn addcolumns_keeps_source_column_origins() {
        assert_eq!(
            eval("COUNTROWS(FILTER(ADDCOLUMNS(SUMMARIZECOLUMNS(Sales[Region]), \"X\", 1), Sales[Region] = \"East\"))"),
            Ok(Scalar::Integer(1))
        );
    }

    #[test]
    fn sibling_tuple_equal_to_inherited_is_not_overridden() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Grid".into(),
                columns: vec![
                    ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(1)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let expr = parse_expression(
            r#"CALCULATETABLE(SUMMARIZECOLUMNS(Grid[A],
                TREATAS(ROW("a",1,"b",1), Grid[A], Grid[B]), TREATAS({2}, Grid[A])),
                TREATAS(ROW("a",1,"b",1), Grid[A], Grid[B]))"#,
        )
        .expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("evaluate");
        assert!(table.rows.is_empty(), "{:?}", table.rows);
    }

    #[test]
    fn a_single_column_filter_projects_out_of_a_wider_inherited_tuple() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "C".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(10), Scalar::Integer(100)],
                    vec![Scalar::Integer(2), Scalar::Integer(20), Scalar::Integer(100)],
                    vec![Scalar::Integer(2), Scalar::Integer(20), Scalar::Integer(200)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let expr = parse_expression(
            r#"CALCULATE(CALCULATE(COUNTROWS(T), TREATAS(ROW("X",2,"Y",20), T[A], T[B])),
                TREATAS(ROW("X",1,"Y",10,"Z",100), T[A], T[B], T[C]))"#,
        )
        .expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        assert_eq!(evaluator.evaluate(&bound).expect("evaluate"), Scalar::Integer(1));
    }

    #[test]
    fn a_filter_table_keeps_each_target_tables_restriction() {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(2)], vec![Scalar::Integer(3)]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        let source = r#"TREATAS(ROW("X",1,"Y",99), A[K], B[K])"#;
        assert_eq!(run(&format!("CALCULATE(COUNTROWS(A), {source})")).expect("direct"), Scalar::Integer(1));
        assert_eq!(run(&format!("CALCULATE(COUNTROWS(A), FILTER({source}, TRUE()))")).expect("table filter"), Scalar::Integer(1));
    }

    /// A three-column fixture (A, B, V) with the rows the tuple-filter tests describe.
    fn tuple_grid(rows: Vec<Vec<Scalar>>) -> DataModel {
        let mut model = model();
        model.tables.push(ModelTable {
            name: "Grid".into(),
            columns: vec![
                ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
            ],
            rows,
        });
        model.parse_formulas().expect("model parses");
        model
    }

    fn eval_in(model: &DataModel, src: &str) -> Result<Scalar, String> {
        let evaluator = evaluator(model);
        let expr = parse_expression(src).expect("parses");
        let bound = Binder::new(model).bind_expression(&expr).expect("binds");
        evaluator.evaluate(&bound).map_err(|error| error.message)
    }

    fn grid_rows() -> Vec<Vec<Scalar>> {
        vec![
            vec![Scalar::Integer(1), Scalar::Integer(1)],
            vec![Scalar::Integer(1), Scalar::Integer(2)],
            vec![Scalar::Integer(2), Scalar::Integer(1)],
            vec![Scalar::Integer(2), Scalar::Integer(2)],
        ]
    }

    #[test]
    fn all_column_clears_the_column_inside_a_tuple_filter() {
        // The outer tuple filter keeps (1, 1); ALL(Grid[A]) removes the restriction on A, including
        // its part in the tuple, so both B = 1 rows remain.
        let model = tuple_grid(grid_rows());
        let outer = r#"TREATAS(ROW("A",1,"B",1), Grid[A], Grid[B])"#;
        assert_eq!(eval_in(&model, &format!("CALCULATE(COUNTROWS(Grid), {outer})")).expect("tuple filter"), Scalar::Integer(1));
        assert_eq!(
            eval_in(&model, &format!("CALCULATE(CALCULATE(COUNTROWS(Grid), ALL(Grid[A])), {outer})")).expect("ALL(column)"),
            Scalar::Integer(2)
        );
        assert_eq!(
            eval_in(&model, &format!("CALCULATE(CALCULATE(COUNTROWS(Grid), REMOVEFILTERS(Grid[A])), {outer})")).expect("REMOVEFILTERS"),
            Scalar::Integer(2)
        );
    }

    #[test]
    fn context_transition_overrides_a_tuple_filter_on_the_transitioned_columns() {
        // Each row's own (A, B) values replace the outer tuple filter, so every row of ALL(Grid)
        // counts itself; with the tuple still in force the three rows outside it would count nothing.
        let model = tuple_grid(grid_rows());
        let outer = r#"TREATAS(ROW("A",1,"B",1), Grid[A], Grid[B])"#;
        assert_eq!(
            eval_in(&model, &format!("CALCULATE(SUMX(ALL(Grid), CALCULATE(COUNTROWS(Grid))), {outer})")).expect("transition"),
            Scalar::Decimal(4.0)
        );
    }

    #[test]
    fn sibling_filters_intersect_under_an_outer_filter_on_the_column() {
        // The outer filter restricts A to {1, 2}; the two sibling arguments are ANDed, so the
        // answer is {2}. Letting the second replace the first would answer {1, 2}.
        let mut model = model();
        model.tables.push(ModelTable {
            name: "Grid".into(),
            columns: vec![ModelColumn { name: "A".into(), data_type: Some("Int64".into()) }],
            rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)], vec![Scalar::Integer(3)]],
        });
        model.parse_formulas().expect("model parses");
        let source = "CALCULATE(CALCULATE(COUNTROWS(Grid), FILTER(Grid, Grid[A] > 1), FILTER(Grid, Grid[A] < 3)), FILTER(Grid, Grid[A] <= 2))";
        assert_eq!(eval_in(&model, source).expect("intersection"), Scalar::Integer(1));
    }

    #[test]
    fn keepfilters_keeps_sibling_provenance_when_an_equal_tuple_is_inherited() {
        // The inherited tuple filter equals the KEEPFILTERS one. The later sibling filter on A
        // must not project the sibling group as if it were inherited: the sibling group still
        // confines the rows to (1, 1), instead of narrowing to B = 1 and admitting (2, 1).
        let model = tuple_grid(grid_rows());
        let outer = r#"TREATAS(ROW("A",1,"B",1), Grid[A], Grid[B])"#;
        let source = format!("CALCULATE(CALCULATE(COUNTROWS(Grid), KEEPFILTERS({outer}), FILTER(ALL(Grid), Grid[A] >= 1)), {outer})");
        assert_eq!(eval_in(&model, &source).expect("sibling provenance"), Scalar::Integer(1));
    }

    #[test]
    fn filters_reports_the_values_a_tuple_filter_admits() {
        // The tuple filter restricts A without a per-column entry, so FILTERS(Grid[A]) reports
        // only the value it admits.
        let model = tuple_grid(grid_rows());
        let outer = r#"TREATAS(ROW("A",1,"B",1), Grid[A], Grid[B])"#;
        assert_eq!(eval_in(&model, &format!("CALCULATE(COUNTROWS(FILTERS(Grid[A])), {outer})")).expect("filters"), Scalar::Integer(1));
    }

    #[test]
    fn window_functions_reject_a_hierarchy_reset() {
        // The flat relation has no column hierarchy, so a hierarchy reset is an error rather than
        // a silently ignored clause.
        let error =
            eval_table("ADDCOLUMNS(Sales, \"x\", SUMX(OFFSET(-1, Sales, ORDERBY(Sales[OrderKey]), LOWESTPARENT), 1))").expect_err("hierarchy reset");
        assert!(error.contains("hierarchy"), "{error}");
    }

    #[test]
    fn the_default_window_relation_keeps_match_by_columns() {
        // MATCHBY names a column of the relation, so the default relation has to project it: a
        // relation without it cannot identify the row and the window function errors.
        let table = eval_table("ADDCOLUMNS(Sales, \"Prev\", SUMX(OFFSET(-1, ORDERBY(Sales[Amount]), MATCHBY(Sales[OrderKey])), Sales[Amount]))")
            .expect("default relation with MATCHBY");
        let index = table.column_index("Prev").expect("Prev column");
        assert!(table.rows.iter().any(|row| !row[index].is_blank()), "the default relation has an order to navigate");
    }

    #[test]
    fn lookupvalue_does_not_report_a_case_difference_as_ambiguous() {
        // The search folds text, so 'East' and 'east' are one result, not two different values.
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Tag".into(),
                columns: vec![
                    ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Name".into(), data_type: Some("String".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::String("East".into())], vec![Scalar::Integer(1), Scalar::String("east".into())]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let value = eval_in(&model, "LOOKUPVALUE(Tag[Name], Tag[Key], 1)").expect("one folded value");
        assert!(matches!(value, Scalar::String(_)), "{value:?}");
    }

    #[test]
    fn lookup_by_a_related_column_answers_blank_for_an_orphan_key() {
        // The relationship is active; no Products row matches the orphan key, so the result is
        // BLANK the way RELATED answers, not an error.
        let mut model = model();
        let sales = model.table_index("Sales").expect("Sales");
        model.tables[sales].rows.push(vec![
            Scalar::Integer(9),
            Scalar::Integer(999),
            Scalar::String("East".into()),
            Scalar::Integer(1),
            Scalar::DateTime(45296.0),
        ]);
        model.parse_formulas().expect("model parses");
        let value = eval_in(&model, "LOOKUP(Products[Name], Sales[ProductKey], 999)").expect("orphan answers blank");
        assert_eq!(value, Scalar::Blank);
    }

    #[test]
    fn keepfilters_keeps_scalar_provenance_through_sibling_merges() {
        // An explicit sibling filter must intersect with the KEEPFILTERS value instead of
        // replacing it, in either argument order.
        let model = tuple_grid(grid_rows());
        assert_eq!(eval_in(&model, "CALCULATE(COUNTROWS(Grid), KEEPFILTERS(Grid[A] = 1), Grid[A] = 2)").expect("sibling"), Scalar::Blank);
        assert_eq!(eval_in(&model, "CALCULATE(COUNTROWS(Grid), Grid[A] = 2, KEEPFILTERS(Grid[A] = 1))").expect("reversed"), Scalar::Blank);
        // A KEEPFILTERS argument on B must not clear the sibling mark on A.
        assert_eq!(
            eval_in(&model, "CALCULATE(COUNTROWS(Grid), Grid[A] = 1, KEEPFILTERS(Grid[B] = 1), Grid[A] = 2)").expect("unrelated sibling"),
            Scalar::Blank
        );
        assert_eq!(eval_in(&model, "CALCULATE(COUNTROWS(Grid), KEEPFILTERS(Grid[A] = 1), Grid[B] = 1)").expect("conjunction"), Scalar::Integer(1));
        // SUMMARIZECOLUMNS shares the same scalar merge.
        assert_eq!(
            eval_in(&model, "COUNTROWS(SUMMARIZECOLUMNS(Grid[A], KEEPFILTERS(Grid[A] = 1), Grid[A] = 2))").expect("summarize provenance"),
            Scalar::Blank
        );
    }

    #[test]
    fn calculate_filters_apply_to_the_saved_window_selection() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
            }],
            relationships: Vec::new(),
            measures: vec![Measure {
                name: "Pick".into(),
                formula: "CALCULATE(MINX(INDEX(1, ORDERBY(T[K])), T[K]), T[K] = 2)".into(),
                table: Some("T".into()),
                format: None,
                expr: None,
            }],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let expr = parse_expression("ADDCOLUMNS(T, \"Pick\", [Pick])").expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let result = evaluator.evaluate_table(&bound).expect("evaluates");
        let picks: Vec<Scalar> = result.rows.iter().map(|row| row[1].clone()).collect();
        assert_eq!(picks, vec![Scalar::Integer(2), Scalar::Integer(2)]);
    }

    #[test]
    fn computed_apply_columns_do_not_inherit_a_model_origin_by_name() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "K".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2), Scalar::Integer(20)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        assert_eq!(eval_in(&model, "CALCULATE(COUNTROWS(T), GROUPCROSSAPPLY(T[K], \"Amount\", 0))").expect("computed apply"), Scalar::Integer(2));
    }

    #[test]
    fn apply_prunes_tuple_projection_on_filled_columns() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "C".into(), data_type: Some("Int64".into()) },
                ],
                rows: (1..=2001).map(|value| vec![Scalar::Integer(value), Scalar::Integer(value), Scalar::Integer(1)]).collect(),
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let single_evaluator = evaluator(&model);
        let source = r#"GROUPCROSSAPPLY(T[A], T[B], T[C], FILTER(T, TRUE()), "Mark", 1)"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let result = single_evaluator.evaluate_table(&bound).expect("tuple projection prunes before the row limit");
        assert_eq!(result.rows.len(), 2001);

        let two_columns = model.tables[0].rows.iter().map(|row| row[..2].to_vec()).collect::<Vec<_>>();
        let mut pair_model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                ],
                rows: two_columns,
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        pair_model.parse_formulas().expect("model parses");
        let pair_evaluator = evaluator(&pair_model);
        let pair_source = r#"GROUPCROSSAPPLY(T[A], T[B], FILTER(T, TRUE()), "Mark", 1)"#;
        let pair_expr = parse_expression(pair_source).expect("parses");
        let pair_bound = Binder::new(&pair_model).bind_expression(&pair_expr).expect("binds");
        let pair_result = pair_evaluator.evaluate_table(&pair_bound).expect("pair projection prunes before the row limit");
        assert_eq!(pair_result.rows.len(), 2001);
    }

    #[test]
    fn correlated_apply_enforces_the_limit_after_pruning() {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: (1..=2001).map(|value| vec![Scalar::Integer(value)]).collect(),
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: (1..=2001).map(|value| vec![Scalar::Integer(value)]).collect(),
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let pairs = r#"TREATAS(ADDCOLUMNS(SELECTCOLUMNS(GENERATESERIES(1, 2001), "K", [Value]), "J", [K]), A[K], B[K])"#;
        let source = format!(r#"GROUPCROSSAPPLY(A[K], {pairs}, "N", COUNTROWS(B))"#);
        let expr = parse_expression(&source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let result = evaluator.evaluate_table(&bound).expect("correlated product fits after pruning");
        assert_eq!(result.rows.len(), 2001);
    }

    #[test]
    fn tuple_generator_intersects_the_filtered_domain() {
        const PAIRS: i64 = 2500;
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: (1..=PAIRS).map(|value| vec![Scalar::Integer(value)]).collect(),
                },
                ModelTable {
                    name: "T".into(),
                    columns: vec![
                        ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "C".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: (1..=PAIRS).map(|value| vec![Scalar::Integer(value), Scalar::Integer(value)]).collect(),
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = r#"GROUPCROSSAPPLY(A[K], T[B], FILTER(T, TRUE()), TREATAS({1}, T[B]), "Mark", 1)"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let result = evaluator.evaluate_table(&bound).expect("filtered domain intersects tuple keys");
        assert_eq!(result.rows.len(), PAIRS as usize);
    }

    #[test]
    fn correlated_two_column_groups_do_not_enumerate_the_full_product() {
        // 2500 one-to-one pairs: the full A x B product (6.25 million) exceeds the work ceiling,
        // while only the 2500 diagonal groups survive the correlation.
        const PAIRS: i64 = 2500;
        let key_table = |name: &str| ModelTable {
            name: name.into(),
            columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
            rows: (1..=PAIRS).map(|value| vec![Scalar::Integer(value)]).collect(),
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "T".into(),
                    columns: vec![
                        ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: (1..=PAIRS).map(|value| vec![Scalar::Integer(value), Scalar::Integer(value)]).collect(),
                },
                key_table("X"),
                key_table("Y"),
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let treatas = r#"TREATAS(SELECTCOLUMNS(GENERATESERIES(1, 2500), "K", [Value], "J", [Value]), X[K], Y[K])"#;
        for source in [
            r#"GROUPCROSSAPPLY(T[A], T[B], FILTER(T, TRUE()), "Mark", 1)"#.to_string(),
            format!(r#"GROUPCROSSAPPLY(X[K], Y[K], {treatas}, "Mark", 1)"#),
            format!("GROUPCROSSAPPLYTABLE(X[K], Y[K], {treatas})"),
            format!(r#"FILTERCLUSTER(X[K], Y[K], {treatas}, "", ROW("J", 1))"#),
        ] {
            let expr = parse_expression(&source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let result = evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{source}: {error:?}"));
            assert_eq!(result.rows.len(), PAIRS as usize, "{source}");
            assert!(result.rows.iter().all(|row| row[0] == row[1]), "{source}");
        }
    }

    #[test]
    fn correlated_columns_stay_together_when_restricting_a_group() {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![
                        ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Integer(10), Scalar::Integer(10)],
                        vec![Scalar::Integer(20), Scalar::Integer(20)],
                        vec![Scalar::Integer(10), Scalar::Integer(20)],
                    ],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let source = "GROUPCROSSAPPLY(A[K], TREATAS(UNION(ROW(\"K\", 1, \"X\", 10, \"Y\", 10), ROW(\"K\", 1, \"X\", 20, \"Y\", 20), \
                      ROW(\"K\", 2, \"X\", 10, \"Y\", 20)), A[K], B[X], B[Y]), \"C\", COUNTROWS(B))";
        let evaluator = evaluator(&model);
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let result = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(result.rows, vec![vec![Scalar::Integer(1), Scalar::Integer(2)], vec![Scalar::Integer(2), Scalar::Integer(1)]]);
    }

    #[test]
    fn default_order_anchors_use_the_relation_column_origins() {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "J".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let relation = "TREATAS(UNION(ROW(\"I\", 1, \"J\", 10), ROW(\"I\", 1, \"J\", 20)), A[K], B[J])";
        let source = format!("CALCULATE(SUMX(OFFSET(0, {relation}, PARTITIONBY(A[K])), A[K] * 100 + B[J]), A[K] = 1, B[J] = 10)");
        assert_eq!(eval_in(&model, &source).expect("anchored OFFSET"), Scalar::Decimal(110.0));
    }

    #[test]
    fn userrelationship_and_allcrossfiltered_resolve_in_one_calculate() {
        // The inactive Fact[Alt] -> AltDim[K] link must be activated before ALLCROSSFILTERED
        // computes which tables cross-filter Fact, so the inherited AltDim filter is cleared.
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![ModelColumn { name: "Alt".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "AltDim".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Fact".into(),
                from_column: "Alt".into(),
                to_table: "AltDim".into(),
                to_column: "K".into(),
                bidirectional: false,
                inactive: true,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let source = "CALCULATE(CALCULATE(COUNTROWS(Fact), USERELATIONSHIP(Fact[Alt], AltDim[K]), \
                      ALLCROSSFILTERED(Fact)), AltDim[K] = 1)";
        assert_eq!(eval_in(&model, source).expect("allcrossfiltered over the activated link"), Scalar::Integer(2));
        // A sibling column filter still applies after the removal pass.
        let sibling = "CALCULATE(CALCULATE(COUNTROWS(Fact), USERELATIONSHIP(Fact[Alt], AltDim[K]), \
                       ALLCROSSFILTERED(Fact), Fact[Alt] = 2), AltDim[K] = 1)";
        assert_eq!(eval_in(&model, sibling).expect("sibling filter after removal"), Scalar::Integer(1));
    }

    #[test]
    fn related_and_relatedtable_use_the_selected_lookup_relationship() {
        // The inactive AltKey link is selected even after a nested CROSSFILTER(..., NONE) stops
        // its filtering; the storage-indexed and model-row-scan paths must both honour it.
        let build = |fallback: bool| {
            let mut model = DataModel {
                tables: vec![
                    ModelTable {
                        name: "Fact".into(),
                        columns: vec![
                            ModelColumn { name: "PrimaryKey".into(), data_type: Some("Int64".into()) },
                            ModelColumn { name: "AltKey".into(), data_type: Some("Int64".into()) },
                        ],
                        rows: vec![vec![Scalar::Integer(10), Scalar::Integer(20)]],
                    },
                    ModelTable {
                        name: "Dim".into(),
                        columns: vec![
                            ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
                            ModelColumn { name: "Value".into(), data_type: Some("Int64".into()) },
                        ],
                        rows: vec![vec![Scalar::Integer(10), Scalar::Integer(10)], vec![Scalar::Integer(20), Scalar::Integer(20)]],
                    },
                ],
                relationships: vec![
                    Relationship {
                        from_table: "Fact".into(),
                        from_column: "PrimaryKey".into(),
                        to_table: "Dim".into(),
                        to_column: "Key".into(),
                        bidirectional: false,
                        inactive: false,
                    },
                    Relationship {
                        from_table: "Fact".into(),
                        from_column: "AltKey".into(),
                        to_table: "Dim".into(),
                        to_column: "Key".into(),
                        bidirectional: false,
                        inactive: true,
                    },
                ],
                measures: Vec::new(),
            };
            if fallback {
                // A relationship naming a missing table makes the storage unmaterializable, so the
                // row-scan lookup paths answer instead of the indexed ones.
                model.relationships.push(Relationship {
                    from_table: "Fact".into(),
                    from_column: "AltKey".into(),
                    to_table: "Missing".into(),
                    to_column: "Key".into(),
                    bidirectional: false,
                    inactive: true,
                });
            }
            model
        };
        for fallback in [false, true] {
            let model = build(fallback);
            let evaluator = evaluator(&model);
            let run_scalar = |src: &str| {
                let expr = parse_expression(src).expect("parses");
                let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
                evaluator.evaluate(&bound).map_err(|error| error.message)
            };
            let run_table = |src: &str| {
                let expr = parse_expression(src).expect("parses");
                let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
                evaluator.evaluate_table(&bound).map_err(|error| error.message)
            };
            let related = "CALCULATE(CALCULATE(SUMX(Fact, RELATED(Dim[Value])), \
                          CROSSFILTER(Fact[AltKey], Dim[Key], NONE)), USERELATIONSHIP(Fact[AltKey], Dim[Key]))";
            assert_eq!(run_scalar(related).expect("RELATED through the selected link"), Scalar::Decimal(20.0));
            let related_table = "CALCULATETABLE(CALCULATETABLE(ADDCOLUMNS(Dim, \"R\", COUNTROWS(RELATEDTABLE(Fact))), \
                                CROSSFILTER(Fact[AltKey], Dim[Key], NONE)), USERELATIONSHIP(Fact[AltKey], Dim[Key]))";
            let table = run_table(related_table).expect("RELATEDTABLE through the selected link");
            assert_eq!(
                table.rows,
                vec![
                    vec![Scalar::Integer(10), Scalar::Integer(10), Scalar::Blank],
                    vec![Scalar::Integer(20), Scalar::Integer(20), Scalar::Integer(1)],
                ],
                "fallback = {fallback}"
            );
            let lookup = "CALCULATE(CALCULATE(LOOKUP(Dim[Value], Fact[PrimaryKey], 10), \
                          CROSSFILTER(Fact[AltKey], Dim[Key], NONE)), USERELATIONSHIP(Fact[AltKey], Dim[Key]))";
            assert_eq!(run_scalar(lookup).expect("LOOKUP through the selected link"), Scalar::Integer(20), "fallback = {fallback}");
        }
    }

    #[test]
    fn cross_apply_correlation_keeps_raw_scalar_keys_for_direct_reads() {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![
                        ModelColumn { name: "Name".into(), data_type: Some("String".into()) },
                        ModelColumn { name: "Qty".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![vec![Scalar::String("Bikes".into()), Scalar::Integer(10)], vec![Scalar::String("Cars".into()), Scalar::Integer(20)]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |source: &str| {
            let expr = parse_expression(source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).expect("evaluates")
        };
        let treate = "TREATAS(UNION(ROW(\"K\", 1, \"Name\", \"Bikes\", \"Qty\", 10), \
                      ROW(\"K\", 2, \"Name\", \"Cars\", \"Qty\", 20)), A[K], B[Name], B[Qty])";
        let by_qty = run(&format!("GROUPCROSSAPPLY(A[K], B[Qty], {treate}, \"NameValue\", B[Name])"));
        assert_eq!(
            by_qty.rows,
            vec![
                vec![Scalar::Integer(1), Scalar::Integer(10), Scalar::String("Bikes".into())],
                vec![Scalar::Integer(2), Scalar::Integer(20), Scalar::String("Cars".into())],
            ]
        );
        let by_name = run(&format!("GROUPCROSSAPPLY(A[K], B[Name], {treate}, \"QtyValue\", B[Qty])"));
        assert_eq!(
            by_name.rows,
            vec![
                vec![Scalar::Integer(1), Scalar::String("Bikes".into()), Scalar::Integer(10)],
                vec![Scalar::Integer(2), Scalar::String("Cars".into()), Scalar::Integer(20)],
            ]
        );
    }

    #[test]
    fn cross_apply_correlation_keeps_one_raw_key_per_folded_value() {
        // `TREATAS` carries both spellings of one folded name; the correlation narrows the group's
        // column to a single raw representative so a direct read can return it.
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Name".into(), data_type: Some("String".into()) }],
                    rows: vec![vec![Scalar::String("Bikes".into())]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = "GROUPCROSSAPPLY(A[K], \
            TREATAS(UNION(ROW(\"K\", 1, \"Name\", \"Bikes\"), ROW(\"K\", 1, \"Name\", \"bikes\")), A[K], B[Name]), \
            \"NameValue\", B[Name])";
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("evaluates");
        assert_eq!(table.rows, vec![vec![Scalar::Integer(1), Scalar::String("Bikes".into())]]);
    }

    #[test]
    fn dependon_folds_text_keys_and_preserves_column_origins() {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "J".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
                },
                ModelTable {
                    name: "T".into(),
                    columns: vec![ModelColumn { name: "Label".into(), data_type: Some("String".into()) }],
                    rows: vec![vec![Scalar::String("east".into())]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let mut outer = FilterContext::default();
        outer.set(0, 0, [ScalarKey::Integer(1)]);
        let expr = parse_expression("CALCULATE(COUNTROWS(B), DEPENDON(TREATAS(ROW(\"x\", 1, \"y\", 10), A[K], B[J]), A[K]))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        assert_eq!(evaluator.evaluate_with(&bound, outer).expect("evaluate"), Scalar::Integer(1));

        let mut outer = FilterContext::default();
        outer.set(2, 0, [ScalarKey::String("east".into())]);
        let expr = parse_expression("COUNTROWS(DEPENDON(TREATAS(ROW(\"x\", \"East\"), T[Label]), T[Label]))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        assert_eq!(evaluator.evaluate_with(&bound, outer).expect("evaluate"), Scalar::Integer(1));
    }

    #[test]
    fn groupcrossapply_crosses_independent_same_table_group_columns() {
        // Sales has two regions (East, West) and three products (1, 2, 3): without auto-exist the
        // six crossed groups survive, while existing tuples alone would produce four.
        let table = eval_table("GROUPCROSSAPPLY(Sales[Region], Sales[ProductKey], \"Mark\", 1)").expect("no auto-exist");
        assert_eq!(table.rows.len(), 6);
    }

    #[test]
    fn groupcrossapply_preserves_explicit_tuple_filters() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(1)],
                    vec![Scalar::Integer(1), Scalar::Integer(2)],
                    vec![Scalar::Integer(2), Scalar::Integer(1)],
                    vec![Scalar::Integer(2), Scalar::Integer(2)],
                ],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |source: &str| {
            let expr = parse_expression(source).expect("parse");
            let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
            evaluator.evaluate_table(&bound).expect("evaluate")
        };
        let unfiltered = run("GROUPCROSSAPPLY(T[A], T[B], \"Mark\", 1)");
        assert_eq!(unfiltered.rows.len(), 4);
        assert_eq!(
            run("GROUPCROSSAPPLY(T[A], T[B], FILTER(T, T[A] = T[B]), \"Mark\", 1)").rows,
            vec![vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(1)],]
        );
        assert_eq!(run("GROUPCROSSAPPLYTABLE(T[A], T[B], FILTER(T, T[A] = T[B]), \"\", ROW(\"Mark\", 1))").rows.len(), 2);
        assert_eq!(run("CALCULATETABLE(GROUPCROSSAPPLY(T[A], T[B], \"Mark\", 1), FILTER(T, T[A] = T[B]))").rows.len(), 2);
        assert_eq!(run("GROUPCROSSAPPLY(T[A], ADDCOLUMNS(ALL(T[A]), \"B\", 0), \"Mark\", 1)").rows.len(), 2);
    }

    #[test]
    fn groupcrossapply_measures_ignore_caller_row_frames() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "K".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "V".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2), Scalar::Integer(20)]],
            }],
            relationships: Vec::new(),
            measures: vec![Measure { name: "Total".into(), formula: "SUM(T[V])".into(), table: Some("T".into()), format: None, expr: None }],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = "ADDCOLUMNS(VALUES(T[K]), \"Pick\", SUMX(GROUPCROSSAPPLY(T[K], ALL(T), \"M\", [Total]), [M]))";
        let expr = parse_expression(source).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("evaluate");
        assert_eq!(column(&table, "Pick"), vec![Scalar::Decimal(30.0), Scalar::Decimal(30.0)]);
    }

    #[test]
    fn groupcrossapplytable_checks_late_empty_scans_before_the_formula_limit() {
        let table = eval_table(
            "GROUPCROSSAPPLYTABLE(Sales[Region], \"\", GENERATESERIES(1, 1001), \"\", GENERATESERIES(1, 1000), \"\", FILTER(GENERATESERIES(1, 1), FALSE()))",
        )
        .expect("empty late scan");
        assert!(table.rows.is_empty());
    }

    #[test]
    fn dependon_rejects_nan_keys() {
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "K".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "V".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Decimal(f64::NAN), Scalar::Integer(1)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let expr = parse_expression("ADDCOLUMNS(T, \"N\", COUNTROWS(DEPENDON(T, T[K])))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let table = evaluator.evaluate_table(&bound).expect("evaluate");
        assert_eq!(column(&table, "N"), vec![Scalar::Blank]);
    }

    #[test]
    fn allselectedapply_filter_state_is_explicitly_unsupported() {
        let error = eval_table("GROUPCROSSAPPLY(Sales[Region], ALLSELECTEDAPPLY(FILTER(Sales, Sales[ProductKey] = 1)), \"Amount\", [Total Amount])")
            .expect_err("hidden state is unsupported");
        assert!(error.contains("ALLSELECTEDAPPLY") && error.contains("not support"), "{error}");
    }

    #[test]
    fn allselectedremove_filter_is_explicitly_unsupported_in_apply() {
        // `ALLSELECTEDREMOVE` names excluded columns, which the apply filter context cannot keep;
        // accepting it as an ordinary filter would silently ignore the exclusions.
        let error = eval_table("GROUPCROSSAPPLY(Sales[Region], ALLSELECTEDREMOVE(VALUES(Sales[Amount]), Sales[Amount]), \"Amount\", [Total Amount])")
            .expect_err("unsupported modifier");
        assert!(error.contains("ALLSELECTEDREMOVE") && error.contains("not support"), "{error}");
    }

    #[test]
    fn apply_domain_charges_each_distinct_tuple_before_retaining() {
        // Two group columns of one 2,100,000-row table each have 2,100,000 distinct values: the
        // second domain is rejected once the shared allowance (4,000,000) is reached, before the
        // domain is retained, while a large source table with few distinct values stays allowed.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Big".into(),
                columns: vec![column("A"), column("B")],
                rows: (0..2_100_000i64).map(|value| vec![Scalar::Integer(value), Scalar::Integer(value)]).collect(),
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = "GROUPCROSSAPPLY(Big[A], Big[B], \"N\", 1)";
        let bound = Binder::new(&model).bind_expression(&parse_expression(source).expect("parse")).expect("bind");
        match evaluator.evaluate_table(&bound).map(|table| table.rows.len()) {
            Err(error) => assert!(error.to_string().contains("too large"), "{error}"),
            Ok(count) => panic!("the distinct-domain charge must exceed the allowance, returned {count} rows"),
        }
    }

    #[test]
    fn apply_correlations_charge_the_tuples_each_group_restricts() {
        // The 40,000-row multi-source filter table is indexed by X[K]; 40 X values and 250 Y
        // values form 10,000 groups, and each group restricts its filter columns from the 1,000
        // correlation tuples carrying its X value: 10M tuples of restriction work.
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "X".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: (1..=40).map(|value| vec![Scalar::Integer(value)]).collect(),
                },
                ModelTable {
                    name: "Y".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: (1..=250).map(|value| vec![Scalar::Integer(value)]).collect(),
                },
                ModelTable {
                    name: "Z".into(),
                    columns: vec![ModelColumn { name: "L".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = "GROUPCROSSAPPLY(X[K], Y[K], \
            TREATAS(SELECTCOLUMNS(GENERATESERIES(1, 40000), \"K\", MOD([Value], 40) + 1, \"L\", 1), X[K], Z[L]), \"Mark\", 1)";
        let bound = Binder::new(&model).bind_expression(&parse_expression(source).expect("parse")).expect("bind");
        match evaluator.evaluate_table(&bound).map(|table| table.rows.len()) {
            Err(error) => assert!(error.to_string().contains("too large"), "{error}"),
            Ok(count) => panic!("the correlation restriction work must exceed the allowance, returned {count} rows"),
        }
    }

    #[test]
    fn apply_scans_charge_repeated_work_across_groups() {
        // 5000 groups x a 1000-row scan is 5M rows of materialization and join-index work even
        // though no output row survives: the work allowance must reject it in both apply callers.
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "G".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: (1..=5000).map(|value| vec![Scalar::Integer(value)]).collect(),
                },
                ModelTable {
                    name: "S".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: (5001..=6000).map(|value| vec![Scalar::Integer(value)]).collect(),
                },
                ModelTable {
                    name: "Empty".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: Vec::new(),
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        // FILTERCLUSTER joins two scans whose keys never match (no groups emitted).
        let cluster = "FILTERCLUSTER(G[K], \"\", S, SELECTCOLUMNS(S, \"K\", S[K] + 1000000000))";
        // GROUPCROSSAPPLYTABLE re-evaluates S for every group while the empty scan keeps the product empty.
        let cross = "GROUPCROSSAPPLYTABLE(G[K], \"\", S, \"\", Empty)";
        for source in [cluster, cross] {
            let bound = Binder::new(&model).bind_expression(&parse_expression(source).expect("parse")).expect("bind");
            let result = evaluator.evaluate_table(&bound).map(|table| table.rows.len());
            match result {
                Err(error) => assert!(error.to_string().contains("too large"), "{source}: {error}"),
                Ok(count) => panic!("{source} should exceed the work allowance, returned {count} rows"),
            }
        }
    }

    #[test]
    fn apply_group_domains_do_not_charge_the_source_table_size() {
        // Two group columns of one 2,000,001-row table with few distinct values: the source is
        // materialized once per column (4,000,002 rows, more than the candidate allowance), but
        // the domains hold 3 and 2 values and the result has 6 groups.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Big".into(),
                columns: vec![column("A"), column("B")],
                rows: (0..2_000_001i64).map(|value| vec![Scalar::Integer(value % 3), Scalar::Integer(value % 2)]).collect(),
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        for source in ["GROUPCROSSAPPLY(Big[A], Big[B], \"N\", 1)", "GROUPCROSSAPPLYTABLE(Big[A], Big[B], \"\", ROW(\"X\", 1))"] {
            let bound = Binder::new(&model).bind_expression(&parse_expression(source).expect("parse")).expect("bind");
            let rows = evaluator.evaluate_table(&bound).map(|table| table.rows.len()).unwrap_or_else(|error| panic!("{source}: {error}"));
            assert_eq!(rows, 6, "{source}");
        }
    }

    #[test]
    fn lookup_coordinate_overrides_iterator_row_transition() {
        for function in ["LOOKUP", "LOOKUPWITHTOTALS"] {
            let source = format!("ADDCOLUMNS(VALUES(Sales[ProductKey]), \"Pick\", {function}([Total Amount], Sales[ProductKey], 3))");
            let table = eval_table(&source).expect("lookup");
            assert_eq!(column(&table, "Pick"), vec![Scalar::Decimal(400.0), Scalar::Decimal(400.0), Scalar::Decimal(400.0)], "{function}");
        }
    }

    #[test]
    fn correlated_apply_constraints_expand_before_an_oversized_unconstrained_prefix() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "Big".into(),
                columns: vec![column("A"), column("B"), column("C")],
                rows: (1..=1001i64).map(|value| vec![Scalar::Integer(value), Scalar::Integer(value), Scalar::Integer(value)]).collect(),
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let source = "GROUPCROSSAPPLY(Big[A], Big[B], Big[C], \
             TREATAS(SELECTCOLUMNS(Big, \"A\", Big[A], \"C\", Big[C]), Big[A], Big[C]), \
             TREATAS(SELECTCOLUMNS(Big, \"B\", Big[B], \"C\", Big[C]), Big[B], Big[C]), \"Mark\", 1)";
        let bound = Binder::new(&model).bind_expression(&parse_expression(source).expect("parse")).expect("bind");
        let table = evaluator(&model).evaluate_table(&bound).unwrap_or_else(|error| panic!("{source}: {error}"));
        assert_eq!(table.rows.len(), 1001);
    }

    #[test]
    fn filtercluster_checks_for_an_empty_scan_before_joining_prefixes() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "G".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)]] },
                ModelTable { name: "X".into(), columns: vec![column("K")], rows: (1..=1001i64).map(|value| vec![Scalar::Integer(value)]).collect() },
                ModelTable { name: "Y".into(), columns: vec![column("J")], rows: (1..=1000i64).map(|value| vec![Scalar::Integer(value)]).collect() },
                ModelTable { name: "E".into(), columns: vec![column("L")], rows: Vec::new() },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let source = "FILTERCLUSTER(G[K], \"\", X, Y, E)";
        let bound = Binder::new(&model).bind_expression(&parse_expression(source).expect("parse")).expect("bind");
        let table = evaluator(&model).evaluate_table(&bound).unwrap_or_else(|error| panic!("{source}: {error}"));
        assert!(table.rows.is_empty());
    }

    #[test]
    fn a_correlated_filter_table_across_two_tables_is_refused_when_the_groups_leave_both_open() {
        // The TREATAS filter table correlates A[K] with B[J], but the group is a third table's
        // column: the per-table restrictions cannot keep the pairing, so the call is refused
        // instead of answering rows the filter never held.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "G".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)]] },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = r#"GROUPCROSSAPPLY(G[K], TREATAS(UNION(ROW("A",1,"B",1), ROW("A",2,"B",2)), A[K], B[J]), "Mark", 1)"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("the correlation cannot be preserved");
        assert!(error.message.contains("correlates columns of several tables"), "{error:?}");
        // A singleton and the full product keep the pairing when split per table, so they stay
        // accepted.
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate_table(&bound).map_err(|error| error.message).map(|table| table.rows.len())
        };
        assert_eq!(run(r#"GROUPCROSSAPPLY(G[K], TREATAS(ROW("A",1,"B",1), A[K], B[J]), "Mark", 1)"#), Ok(1), "a singleton is lossless");
        // The full product is lossless and stays accepted; the only group is G[K]'s single value.
        assert_eq!(run(r#"GROUPCROSSAPPLY(G[K], CROSSJOIN(VALUES(A[K]), VALUES(B[J])), "Mark", 1)"#), Ok(1), "the full product is lossless");
    }

    #[test]
    fn a_lossless_filter_table_across_two_tables_is_applied_when_the_groups_leave_both_open() {
        // A full product of two tables and a single combination are exact under independent
        // per-table restrictions, so only the diagonal above is refused.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "G".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)]] },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        for source in [
            r#"GROUPCROSSAPPLY(G[K], CROSSJOIN(VALUES(A[K]), VALUES(B[J])), "Mark", 1)"#,
            r#"GROUPCROSSAPPLY(G[K], TREATAS(ROW("A", 1, "B", 1), A[K], B[J]), "Mark", 1)"#,
            r#"GROUPCROSSAPPLYTABLE(G[K], CROSSJOIN(VALUES(A[K]), VALUES(B[J])))"#,
        ] {
            let expr = parse_expression(source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{source}: {error:?}"));
            assert_eq!(table.rows.len(), 1, "{source}: {:?}", table.rows);
        }
    }

    #[test]
    fn a_fact_derived_filter_table_keeps_the_fact_rows_combinations() {
        // The filter table is the fact table's own summary: it holds the combinations the fact
        // holds, so projecting its columns per table cannot widen the fact.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![column("AK"), column("BJ")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
                },
            ],
            relationships: vec![relationship("Fact", "AK", "A", "K"), relationship("Fact", "BJ", "B", "J")],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(run("CALCULATE(COUNTROWS(Fact), SUMMARIZE(Fact, A[K], B[J]))"), Ok(Scalar::Integer(2)));
        let source = "SUMMARIZE(SUMMARIZE(Fact, A[K], B[J]), A[K], \"N\", COUNTROWS(Fact))";
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("the inner summary keeps its combinations");
        assert_eq!(table.rows.len(), 2, "{:?}", table.rows);
        assert!(table.rows.iter().all(|row| row[1] == Scalar::Integer(1)), "{:?}", table.rows);
    }

    #[test]
    fn a_fact_derived_filter_table_is_checked_under_the_context_and_with_a_fact_column() {
        // Fact rows (AK, BJ, Store): (1,1,1), (2,2,1) and (1,2,2). Unfiltered, the summary of
        // (A, B) lists only two of the three pairs while a Store 2 row has an allowed value in
        // each column, but the Store filter hides that row, so the projection is exact. A filter
        // table that carries a fact column is checked against the fact's own rows.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let int = Scalar::Integer;
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![int(1)], vec![int(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![int(1)], vec![int(2)]] },
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![column("AK"), column("BJ"), column("Store")],
                    rows: vec![vec![int(1), int(1), int(1)], vec![int(2), int(2), int(1)], vec![int(1), int(2), int(2)]],
                },
            ],
            relationships: vec![relationship("Fact", "AK", "A", "K"), relationship("Fact", "BJ", "B", "J")],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(run("CALCULATE(CALCULATE(COUNTROWS(Fact), SUMMARIZE(Fact, A[K], B[J])), Fact[Store] = 1)"), Ok(Scalar::Integer(2)));
        // A summary that drops a pair the visible fact holds would admit that row: refused.
        let error = run("CALCULATE(COUNTROWS(Fact), FILTER(SUMMARIZE(Fact, A[K], B[J]), A[K] = B[J]))").expect_err("the visible fact is widened");
        assert!(error.contains("correlated cross-table filter"), "{error}");
        assert_eq!(run("CALCULATE(COUNTROWS(Fact), SUMMARIZE(Fact, Fact[AK], B[J]))"), Ok(Scalar::Integer(3)));
        // A sibling removal brings the hidden Store 2 row back, so the same summary now widens it.
        let error = run("CALCULATE(CALCULATE(COUNTROWS(Fact), SUMMARIZE(Fact, A[K], B[J]), REMOVEFILTERS(Fact[Store])), Fact[Store] = 1)")
            .expect_err("the removal restores the hidden fact row");
        assert!(error.contains("correlated cross-table filter"), "{error}");
    }

    #[test]
    fn a_correlated_filter_is_checked_without_the_filters_it_replaces() {
        // The filter table lists the diagonal of the full (A, B) grid. The outer A[K] = 1 and
        // B[J] = 1 hide every Fact row but (1, 1), yet the filter replaces both of those filters
        // with {1, 2} each, which brings (1, 2) and (2, 1) back: the call is refused.
        let model = cross_table_filter_model();
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        let diagonal = "FILTER(CROSSJOIN(ALL(A[K]), ALL(B[J])), A[K] = B[J])";
        let error = run(&format!("CALCULATE(CALCULATE(COUNTROWS(Fact), {diagonal}), A[K] = 1, B[J] = 1)"))
            .expect_err("the replaced outer filters hid the rows the projection admits");
        assert!(error.contains("correlated cross-table filter"), "{error}");
        let error = run(&format!("CALCULATE(CALCULATE(COUNTROWS(Fact), TREATAS({diagonal}, A[K], B[J])), A[K] = 1, B[J] = 1)"))
            .expect_err("the TREATAS form is refused too");
        assert!(error.contains("correlated cross-table filter"), "{error}");
    }

    /// Two disconnected dimensions and a Fact carrying all four `(A, B)` combinations.
    fn cross_table_filter_model() -> DataModel {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![column("AK"), column("BJ")],
                    rows: (1..=2i64).flat_map(|a| (1..=2i64).map(move |b| vec![Scalar::Integer(a), Scalar::Integer(b)])).collect(),
                },
            ],
            relationships: vec![relationship("Fact", "AK", "A", "K"), relationship("Fact", "BJ", "B", "J")],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        model
    }

    #[test]
    fn correlated_cross_table_filter_tables_are_rejected_not_widened() {
        let model = cross_table_filter_model();
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        // The diagonal keeps only (1,1) and (2,2): installing A[K]={1,2} and B[J]={1,2} independently
        // would admit all four Fact rows, so the correlated filter table is rejected instead.
        let diagonal = r#"FILTER(CROSSJOIN(VALUES(A[K]), VALUES(B[J])), A[K] = B[J])"#;
        for src in [format!("CALCULATE(COUNTROWS(Fact), {diagonal})"), format!("CALCULATE(COUNTROWS(Fact), TREATAS({diagonal}, A[K], B[J]))")] {
            let error = run(&src).expect_err("a correlated cross-table filter cannot be applied");
            assert!(error.contains("correlated cross-table filter"), "{src}: {error}");
        }
        // A single combination and the full product stay accepted and exact.
        assert_eq!(run("CALCULATE(COUNTROWS(Fact), FILTER(CROSSJOIN(VALUES(A[K]), VALUES(B[J])), A[K] = 1 && B[J] = 1))"), Ok(Scalar::Integer(1)));
        assert_eq!(run("CALCULATE(COUNTROWS(Fact), FILTER(CROSSJOIN(VALUES(A[K]), VALUES(B[J])), TRUE()))"), Ok(Scalar::Integer(4)));

        // SUMMARIZECOLUMNS' table filter (`apply_table_values`) and its TREATAS form reject the
        // same correlated table instead of building the four crossed groups.
        for src in [
            format!(r#"SUMMARIZECOLUMNS(A[K], B[J], {diagonal}, "N", 1)"#),
            format!(r#"SUMMARIZECOLUMNS(A[K], B[J], TREATAS({diagonal}, A[K], B[J]), "N", 1)"#),
        ] {
            let expr = parse_expression(&src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let error = evaluator.evaluate_table(&bound).expect_err("a correlated SUMMARIZECOLUMNS filter cannot be applied");
            assert!(error.message.contains("correlated cross-table filter"), "{src}: {}", error.message);
        }
    }

    /// `A`, `B` and a `Fact` whose rows carry only the diagonal pairs.
    fn diagonal_fact_model() -> DataModel {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![column("AK"), column("BJ")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
                },
            ],
            relationships: vec![relationship("Fact", "AK", "A", "K"), relationship("Fact", "BJ", "B", "J")],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        model
    }

    #[test]
    fn a_fact_derived_filter_bounds_a_crossed_grouping_domain() {
        // The filter table holds only the diagonal pairs the fact holds, so projecting it per
        // table cannot widen the fact's rows. The summary groups by both filtered tables, so its
        // crossed candidates are restricted to the pairs the filter table lists instead of being
        // refused or widened into all four combinations.
        let model = diagonal_fact_model();
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(run("CALCULATE(COUNTROWS(Fact), SUMMARIZE(Fact, A[K], B[J]))"), Ok(Scalar::Integer(2)));
        for src in [
            r#"SUMMARIZECOLUMNS(A[K], B[J], SUMMARIZE(Fact, A[K], B[J]), "N", 1)"#,
            r#"SUMMARIZECOLUMNS(A[K], B[J], SUMMARIZE(Fact, A[K], B[J]), "Rows", COUNTROWS(Fact))"#,
            r#"SUMMARIZECOLUMNS(A[K], B[J], TREATAS(UNION(ROW("X", 1, "Y", 1), ROW("X", 2, "Y", 2)), A[K], B[J]), "N", 1)"#,
        ] {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{src}: {error}"));
            assert_eq!(
                table.rows,
                vec![
                    vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)],
                    vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(1)],
                ],
                "{src}"
            );
        }
    }

    #[test]
    fn a_multi_hop_consumer_keeps_the_correlation_gate_closed() {
        // Hub carries only the diagonal pairs; OtherFact reaches A and B through the bridges X and
        // Y and holds all four, so projecting the filter per table admits two rows it never listed.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let build = |with_other: bool| {
            let mut tables = vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable {
                    name: "Hub".into(),
                    columns: vec![column("AK"), column("BJ")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "X".into(),
                    columns: vec![column("XK"), column("AK")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "Y".into(),
                    columns: vec![column("YJ"), column("BJ")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
                },
            ];
            let mut relationships = vec![
                relationship("Hub", "AK", "A", "K"),
                relationship("Hub", "BJ", "B", "J"),
                relationship("X", "AK", "A", "K"),
                relationship("Y", "BJ", "B", "J"),
            ];
            if with_other {
                tables.push(ModelTable {
                    name: "OtherFact".into(),
                    columns: vec![column("XK"), column("YJ")],
                    rows: (1..=2i64).flat_map(|x| (1..=2i64).map(move |y| vec![Scalar::Integer(x), Scalar::Integer(y)])).collect(),
                });
                relationships.push(relationship("OtherFact", "XK", "X", "XK"));
                relationships.push(relationship("OtherFact", "YJ", "Y", "YJ"));
            }
            let mut model = DataModel { tables, relationships, measures: Vec::new() };
            model.parse_formulas().expect("model parses");
            model
        };
        // With only the direct Hub fact the projection is exact.
        let model = build(false);
        let direct = evaluator(&model);
        let run = |model: &DataModel, evaluator: &Evaluator<'_>, src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(run(&model, &direct, "CALCULATE(COUNTROWS(Hub), SUMMARIZE(Hub, A[K], B[J]))"), Ok(Scalar::Integer(2)));
        // With OtherFact in the model its unlisted combinations are reachable through two hops and
        // cannot be proved exact, so the correlated filter is refused.
        let model = build(true);
        let evaluator = evaluator(&model);
        let error = run(&model, &evaluator, "CALCULATE(COUNTROWS(OtherFact), SUMMARIZE(Hub, A[K], B[J]))")
            .expect_err("the two-hop consumer holds all four combinations");
        assert!(error.contains("correlated cross-table filter"), "{error}");
    }

    #[test]
    fn a_userrelationship_override_decides_the_correlation_check() {
        // PrimaryA is the active link, whose pairs are diagonal; USERELATIONSHIP activates AltA
        // (turning PrimaryA off), and AltA pairs with B in all four combinations.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str, inactive: bool| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive,
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![column("PrimaryA"), column("AltA"), column("BJ")],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)],
                        vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::Integer(2)],
                        vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(1)],
                        vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(2)],
                    ],
                },
            ],
            relationships: vec![
                relationship("Fact", "PrimaryA", "A", "K", false),
                relationship("Fact", "AltA", "A", "K", true),
                relationship("Fact", "BJ", "B", "J", false),
            ],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        let pairs = r#"UNION(ROW("X",1,"Y",1), ROW("X",2,"Y",2))"#;
        assert_eq!(run(&format!("CALCULATE(COUNTROWS(Fact), TREATAS({pairs}, A[K], B[J]))")), Ok(Scalar::Integer(4)));
        let nested = format!("CALCULATE(CALCULATE(COUNTROWS(Fact), TREATAS({pairs}, A[K], B[J])), USERELATIONSHIP(Fact[AltA], A[K]))");
        let error = run(&nested).expect_err("the AltA link pairs all four combinations");
        assert!(error.contains("correlated cross-table filter"), "{error}");
    }

    #[test]
    fn sibling_userrelationship_arguments_validate_the_correlation() {
        // FirstFact holds only the diagonal; SecondFact holds all four over links that are inactive
        // in the model and activated by the sibling USERELATIONSHIP arguments of the same call.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str, inactive: bool| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive,
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable {
                    name: "FirstFact".into(),
                    columns: vec![column("AK"), column("BJ")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "SecondFact".into(),
                    columns: vec![column("AK"), column("BJ")],
                    rows: (1..=2i64).flat_map(|a| (1..=2i64).map(move |b| vec![Scalar::Integer(a), Scalar::Integer(b)])).collect(),
                },
            ],
            relationships: vec![
                relationship("FirstFact", "AK", "A", "K", false),
                relationship("FirstFact", "BJ", "B", "J", false),
                relationship("SecondFact", "AK", "A", "K", true),
                relationship("SecondFact", "BJ", "B", "J", true),
            ],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        let diagonal = r#"FILTER(CROSSJOIN(VALUES(A[K]), VALUES(B[J])), A[K] = B[J])"#;
        // Without the overrides SecondFact's links stay off, so FirstFact proves the projection.
        assert_eq!(run(&format!("CALCULATE(COUNTROWS(FirstFact), {diagonal})")), Ok(Scalar::Integer(2)));
        let src =
            format!("CALCULATE(COUNTROWS(SecondFact), USERELATIONSHIP(SecondFact[AK], A[K]), USERELATIONSHIP(SecondFact[BJ], B[J]), {diagonal})");
        let error = run(&src).expect_err("the activated links admit all four rows");
        assert!(error.contains("correlated cross-table filter"), "{error}");
    }

    #[test]
    fn a_fact_derived_filter_keeps_the_rows_the_context_leaves_visible() {
        // A third dimension slices the fact; another store's row carries an unlisted pair but the
        // calling context already excludes it, so the per-table projection stays exact.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "Store".into(), columns: vec![column("Key")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![column("AK"), column("BJ"), column("StoreKey")],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)],
                        vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(1)],
                        vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(2)],
                    ],
                },
            ],
            relationships: vec![
                relationship("Fact", "AK", "A", "K"),
                relationship("Fact", "BJ", "B", "J"),
                relationship("Fact", "StoreKey", "Store", "Key"),
            ],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        // Store 1's summary lists only its own pairs, and only its rows are visible.
        assert_eq!(run("CALCULATE(CALCULATE(COUNTROWS(Fact), SUMMARIZE(Fact, A[K], B[J])), Store[Key] = 1)"), Ok(Scalar::Integer(2)));
        // Store 2's summary lists only its own visible pair, so the projection stays exact.
        assert_eq!(run("CALCULATE(CALCULATE(COUNTROWS(Fact), SUMMARIZE(Fact, A[K], B[J])), Store[Key] = 2)"), Ok(Scalar::Integer(1)));
        // Without the slice, the summary lists every visible fact pair including (1, 2), so the
        // projection stays exact and all three fact rows count.
        assert_eq!(run("CALCULATE(COUNTROWS(Fact), SUMMARIZE(Fact, A[K], B[J]))"), Ok(Scalar::Integer(3)));
    }

    #[test]
    fn a_fact_derived_filter_is_checked_in_the_effective_context_only() {
        // Store 1 holds the pairs (1,1) and (2,2); Store 2 holds (1,2). Inside a grouped cell or
        // a row context on Store, the summary lists only that store's pairs and CALCULATE keeps
        // the Store filter, so the per-table projection is exact. The saved window selection
        // lacks the Store value but never decides which rows the measure counts, so scanning its
        // rows must not refuse the filter.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let int = Scalar::Integer;
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![int(1)], vec![int(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![int(1)], vec![int(2)]] },
                ModelTable { name: "Store".into(), columns: vec![column("Key")], rows: vec![vec![int(1)], vec![int(2)]] },
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![column("AK"), column("BJ"), column("StoreKey")],
                    rows: vec![vec![int(1), int(1), int(1)], vec![int(2), int(2), int(1)], vec![int(1), int(2), int(2)]],
                },
            ],
            relationships: vec![
                relationship("Fact", "AK", "A", "K"),
                relationship("Fact", "BJ", "B", "J"),
                relationship("Fact", "StoreKey", "Store", "Key"),
            ],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let summary = "CALCULATE(COUNTROWS(Fact), SUMMARIZE(Fact, A[K], B[J]))";
        let grouped = format!(r#"SUMMARIZECOLUMNS(Store[Key], "M", {summary})"#);
        let expr = parse_expression(&grouped).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{grouped}: {error}"));
        assert_eq!(table.rows, vec![vec![int(1), int(2)], vec![int(2), int(1)]], "{grouped}");
        let iterated = format!("SUMX(VALUES(Store[Key]), {summary})");
        let expr = parse_expression(&iterated).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        assert_eq!(evaluator.evaluate(&bound).unwrap_or_else(|error| panic!("{iterated}: {error}")), Scalar::Decimal(3.0));
        // The effective context still decides: the unsliced diagonal is widened by Store 2's row.
        let widened = "CALCULATE(COUNTROWS(Fact), FILTER(SUMMARIZE(Fact, A[K], B[J]), A[K] = B[J]))";
        let expr = parse_expression(widened).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate(&bound).expect_err("the visible fact is widened");
        assert!(error.message.contains("correlated cross-table filter"), "{}", error.message);
    }

    #[test]
    fn a_crossed_grouping_that_the_filter_table_cannot_check_is_refused() {
        // A and B are unrelated. The filter lists only the pairs (A[K], B[J]) = (1,1) and (2,2),
        // so a summary that groups by A[Name] (a column the filter does not name) and B[J] cannot
        // restrict its crossed candidates to those pairs: it is refused, not widened to four
        // rows. Grouping by the named column as well keeps the listed pairs.
        let column = |name: &str, kind: &str| ModelColumn { name: name.into(), data_type: Some(kind.into()) };
        let int = Scalar::Integer;
        let text = |value: &str| Scalar::String(value.into());
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![column("K", "Int64"), column("Name", "String")],
                    rows: vec![vec![int(1), text("p")], vec![int(2), text("q")]],
                },
                ModelTable { name: "B".into(), columns: vec![column("J", "Int64")], rows: vec![vec![int(1)], vec![int(2)]] },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let diagonal = r#"TREATAS(UNION(ROW("X", 1, "Y", 1), ROW("X", 2, "Y", 2)), A[K], B[J])"#;
        for src in [
            format!(r#"SUMMARIZECOLUMNS(A[Name], B[J], {diagonal}, "N", 1)"#),
            format!(r#"SUMMARIZECOLUMNS(A[Name], B[J], {diagonal})"#),
            format!(r#"SUMMARIZECOLUMNS(A[Name], B[J], {diagonal}, "N", IGNORE(1))"#),
        ] {
            let expr = parse_expression(&src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let error = evaluator.evaluate_table(&bound).expect_err("the crossed grouping cannot be checked");
            assert!(error.message.contains("correlated cross-table filter"), "{src}: {}", error.message);
        }
        let src = format!(r#"SUMMARIZECOLUMNS(A[K], A[Name], B[J], {diagonal}, "N", 1)"#);
        let expr = parse_expression(&src).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{src}: {error}"));
        assert_eq!(table.rows, vec![vec![int(1), text("p"), int(1), int(1)], vec![int(2), text("q"), int(2), int(1)]], "{src}");
        // Grouping by only one of the filtered tables is bounded by that table's projection.
        let src = format!(r#"SUMMARIZECOLUMNS(A[Name], {diagonal}, "N", 1)"#);
        let expr = parse_expression(&src).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{src}: {error}"));
        assert_eq!(table.rows.len(), 2, "{src}: {:?}", table.rows);
    }

    #[test]
    fn a_filter_table_with_a_fact_column_keeps_the_facts_own_pairs() {
        // The filter table spans the fact and a dimension: the fact resolves its own column, and
        // its pairs are exactly the ones its rows hold.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("String".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Product".into(),
                    columns: vec![ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) }, column("Color")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::String("Red".into())], vec![Scalar::Integer(2), Scalar::String("Blue".into())]],
                },
                ModelTable {
                    name: "Sales".into(),
                    columns: vec![column("Region"), ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::String("East".into()), Scalar::Integer(1)], vec![Scalar::String("West".into()), Scalar::Integer(2)]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "ProductKey".into(),
                to_table: "Product".into(),
                to_column: "Key".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(run("CALCULATE(COUNTROWS(Sales), SUMMARIZE(Sales, Sales[Region], Product[Color]))"), Ok(Scalar::Integer(2)));
    }

    #[test]
    fn an_internal_summary_filter_keeps_the_correlation_check() {
        // The aggregate-only caller and the rollup grand total install the table argument's rows
        // as filters, so a correlated table argument must be refused there too.
        let model = cross_table_filter_model();
        let evaluator = evaluator(&model);
        let diagonal = r#"FILTER(CROSSJOIN(VALUES(A[K]), VALUES(B[J])), A[K] = B[J])"#;
        for src in
            [format!(r#"SUMMARIZE({diagonal}, "N", COUNTROWS(Fact))"#), format!(r#"SUMMARIZE({diagonal}, ROLLUP(A[K]), "N", COUNTROWS(Fact))"#)]
        {
            let expr = parse_expression(&src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let error = evaluator.evaluate_table(&bound).expect_err("the internal filter widens the fact");
            assert!(error.message.contains("correlated cross-table filter"), "{src}: {}", error.message);
        }
    }

    #[test]
    fn nested_row_frames_all_transition_in_calculate() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let int = Scalar::Integer;
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![int(1)], vec![int(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![int(10)], vec![int(20)]] },
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![column("AK"), column("BJ"), column("V")],
                    rows: vec![
                        vec![int(1), int(10), int(1)],
                        vec![int(1), int(20), int(2)],
                        vec![int(2), int(10), int(4)],
                        vec![int(2), int(20), int(8)],
                    ],
                },
            ],
            relationships: vec![relationship("Fact", "AK", "A", "K"), relationship("Fact", "BJ", "B", "J")],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(run("SUMX(A, SUMX(B, CALCULATE(SUM(Fact[V]))))"), Ok(Scalar::Decimal(15.0)));
        assert_eq!(run(r#"SUMX(A, SUMX(B, SUMX(CALCULATETABLE(ROW("V", SUM(Fact[V]))), [V])))"#), Ok(Scalar::Decimal(15.0)));
    }

    #[test]
    fn an_effective_relationship_decides_a_fact_candidate_correlation() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str, inactive: bool| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive,
        };
        let int = Scalar::Integer;
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![int(1)], vec![int(2)]] },
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![column("AK"), column("BK"), column("AltBK")],
                    rows: vec![vec![int(1), int(1), int(1)], vec![int(2), int(2), int(2)], vec![int(1), int(1), int(2)]],
                },
            ],
            relationships: vec![relationship("Fact", "BK", "B", "J", false), relationship("Fact", "AltBK", "B", "J", true)],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = r#"CALCULATE(
            CALCULATE(
                COUNTROWS(Fact),
                TREATAS(UNION(ROW("A", 1, "B", 1), ROW("A", 2, "B", 2)), Fact[AK], B[J])
            ),
            USERELATIONSHIP(Fact[AltBK], B[J])
        )"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate(&bound).expect_err("the activated link admits the unlisted pair");
        assert!(error.message.contains("correlated cross-table filter"), "{}", error.message);
    }
    #[test]
    fn keepfilters_retains_inherited_restrictions_in_a_correlation_check() {
        let model = cross_table_filter_model();
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        let diagonal = r#"TREATAS(UNION(ROW("X", 1, "Y", 1), ROW("X", 2, "Y", 2)), A[K], B[J])"#;
        assert_eq!(run(&format!("CALCULATE(CALCULATE(COUNTROWS(Fact), KEEPFILTERS({diagonal})), A[K] = 1, B[J] = 1)")), Ok(Scalar::Integer(1)));
    }

    #[test]
    fn correlation_check_resolves_orphan_keys_to_the_virtual_blank_member() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)]] },
                ModelTable { name: "B".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![column("AK"), column("BK")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(99), Scalar::Integer(1)]],
                },
            ],
            relationships: vec![relationship("Fact", "AK", "A", "K"), relationship("Fact", "BK", "B", "K")],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        let diagonal = r#"UNION(ROW("X", BLANK(), "Y", 2), ROW("X", 1, "Y", 1))"#;
        let error = run(&format!("CALCULATE(COUNTROWS(Fact), TREATAS({diagonal}, A[K], B[K]))"))
            .expect_err("the orphan key maps to A's BLANK member and B=1 is not listed");
        assert!(error.contains("correlated cross-table filter"), "{error}");
        let one = r#"ROW("X", 1, "Y", 1)"#;
        assert_eq!(run(&format!("CALCULATE(COUNTROWS(Fact), TREATAS({one}, A[K], B[K]))")), Ok(Scalar::Integer(1)));
    }

    #[test]
    fn correlation_validation_sees_all_sibling_restrictions_in_either_order() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![column("AK"), column("BJ"), column("Keep")],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)],
                        vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Blank],
                        vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::Blank],
                        vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(1)],
                    ],
                },
            ],
            relationships: vec![relationship("Fact", "AK", "A", "K"), relationship("Fact", "BJ", "B", "J")],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        let diagonal = r#"TREATAS(UNION(ROW("X", 1, "Y", 1), ROW("X", 2, "Y", 2)), A[K], B[J])"#;
        assert_eq!(run(&format!("CALCULATE(COUNTROWS(Fact), Fact[Keep] = 1, {diagonal})")), Ok(Scalar::Integer(2)));
        assert_eq!(run(&format!("CALCULATE(COUNTROWS(Fact), {diagonal}, Fact[Keep] = 1)")), Ok(Scalar::Integer(2)));
    }

    #[test]
    fn offset_ignores_computed_columns_when_identifying_the_current_row() {
        let table =
            eval_table("ADDCOLUMNS(Sales, \"Prev\", MAXX(OFFSET(-1, ADDCOLUMNS(Sales, \"One\", 1), ORDERBY(Sales[OrderKey])), Sales[OrderKey]))")
                .expect("OFFSET over a relation with a computed column");
        assert_eq!(column(&table, "Prev"), vec![Scalar::Blank, Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(3)]);
    }

    #[test]
    fn lookup_coordinates_can_span_related_tables() {
        assert_eq!(eval("LOOKUP([Total Amount], Products[Category], \"A\", Sales[Region], \"East\")"), Ok(Scalar::Decimal(400.0)));
        assert_eq!(eval("LOOKUPWITHTOTALS([Total Amount], Products[Category], \"A\", Sales[Region], \"East\")"), Ok(Scalar::Decimal(400.0)));
    }

    #[test]
    fn lookup_coordinates_that_name_no_cell_answer_blank() {
        // Order 3 belongs to product 2, so the combined coordinates name no cell: the lookup
        // answers BLANK, whichever order the search pairs are written in.
        assert_eq!(eval("LOOKUP(1, Sales[OrderKey], 3, Products[ProductKey], 1)"), Ok(Scalar::Blank));
        assert_eq!(eval("LOOKUP(1, Products[ProductKey], 1, Sales[OrderKey], 3)"), Ok(Scalar::Blank));
        // A result column of another table answers BLANK for the same absent cell.
        assert_eq!(eval("LOOKUP(Products[Name], Sales[OrderKey], 3, Products[ProductKey], 1)"), Ok(Scalar::Blank));
        // A combination that names a cell keeps its answer.
        assert_eq!(eval("LOOKUP(1, Sales[OrderKey], 3, Products[ProductKey], 2)"), Ok(Scalar::Integer(1)));
        assert_eq!(eval("LOOKUP(Products[Name], Sales[OrderKey], 3, Products[ProductKey], 2)"), Ok(Scalar::String("Gadget".into())));
    }

    #[test]
    fn lookup_validates_every_coordinate_table_under_outer_filters() {
        let column = |name: &str, data_type: &str| ModelColumn { name: name.into(), data_type: Some(data_type.into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K", "Int64")], rows: vec![vec![Scalar::Integer(1)]] },
                ModelTable {
                    name: "B".into(),
                    columns: vec![column("J", "Int64"), column("Color", "String")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::String("red".into())], vec![Scalar::Integer(2), Scalar::String("blue".into())]],
                },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(run(r#"CALCULATE(LOOKUP(1, A[K], 1, B[J], 2), B[Color] = "red")"#), Ok(Scalar::Blank));
        assert_eq!(run(r#"CALCULATE(LOOKUP(1, B[J], 2, A[K], 1), B[Color] = "red")"#), Ok(Scalar::Blank));
        assert_eq!(run("LOOKUP(1, A[K], 1, B[J], 2)"), Ok(Scalar::Integer(1)));
    }

    #[test]
    fn lookup_keeps_the_selected_virtual_blank_cell() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "Fact".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(99)]] },
                ModelTable { name: "Dim".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Blank], vec![Scalar::Integer(1)]] },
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
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(run("LOOKUP(1, Fact[K], 99, Dim[K], BLANK())"), Ok(Scalar::Integer(1)));
        assert_eq!(run("LOOKUP(1, Dim[K], BLANK(), Fact[K], 99)"), Ok(Scalar::Integer(1)));
        assert_eq!(run("LOOKUPWITHTOTALS(1, Fact[K], 99, Dim[K], BLANK())"), Ok(Scalar::Integer(1)));
    }

    #[test]
    fn correlation_reachability_follows_reverse_propagation() {
        // Both relationships to Dim are bidirectional, so a filter on A (or B) restricts Dim too.
        // Dim is therefore a consumer of both filtered tables and the independent projections of
        // the TREATAS pairs admit Dim rows no listed pair corresponds to: the correlated filter
        // must be refused instead of returning the widened count.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: true,
            inactive: false,
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "Dim".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable {
                    name: "A".into(),
                    columns: vec![column("X"), column("K")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![column("Y"), column("K")],
                    rows: vec![vec![Scalar::Integer(2), Scalar::Integer(1)], vec![Scalar::Integer(1), Scalar::Integer(2)]],
                },
            ],
            relationships: vec![relationship("A", "K", "Dim", "K"), relationship("B", "K", "Dim", "K")],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let expr =
            parse_expression(r#"CALCULATE(COUNTROWS(Dim), TREATAS(UNION(ROW("X", 1, "Y", 1), ROW("X", 2, "Y", 2)), A[X], B[Y]))"#).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator(&model).evaluate(&bound).expect_err("the independent projections widen Dim");
        assert!(error.message.contains("correlated cross-table filter"), "{}", error.message);
    }

    #[test]
    fn correlation_validation_accepts_exact_reverse_flow_projections() {
        // Both relationships to Dim are bidirectional; Dim can resolve A[X] and B[Y] through the
        // reverse path. The diagonal pairs are exact on the visible Dim[K] = 1 row, so the call
        // must be accepted instead of rejected because resolving_link cannot follow the reverse.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: true,
            inactive: false,
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "Dim".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable {
                    name: "A".into(),
                    columns: vec![column("X"), column("K")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![column("Y"), column("K")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
                },
            ],
            relationships: vec![relationship("A", "K", "Dim", "K"), relationship("B", "K", "Dim", "K")],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        let exact = r#"TREATAS(UNION(ROW("X", 1, "Y", 1), ROW("X", 2, "Y", 2)), A[X], B[Y])"#;
        assert_eq!(
            run(&format!("CALCULATE(COUNTROWS(Dim), KEEPFILTERS({exact}), Dim[K] = 1)")),
            Ok(Scalar::Integer(1)),
            "exact diagonal pairs over the visible Dim row"
        );
        assert_eq!(
            run(&format!("CALCULATE(COUNTROWS(Dim), Dim[K] = 1, {exact})")),
            Ok(Scalar::Integer(1)),
            "exact diagonal pairs with the sort independent sibling restriction"
        );
    }

    #[test]
    fn nested_and_summarized_correlation_validation_sees_all_siblings() {
        // A KEEPFILTERS-nested correlated filter is validated after every sibling restriction is
        // installed, and SUMMARIZECOLUMNS validates each correlated filter against the completed
        // filter context, so the argument order cannot decide whether the call succeeds.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let relationship = |from: &str, from_column: &str, to: &str, to_column: &str| Relationship {
            from_table: from.into(),
            from_column: from_column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![column("AK"), column("BJ"), column("Keep")],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)],
                        vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Blank],
                        vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::Blank],
                        vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(1)],
                    ],
                },
            ],
            relationships: vec![relationship("Fact", "AK", "A", "K"), relationship("Fact", "BJ", "B", "J")],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        let diagonal = r#"TREATAS(UNION(ROW("X", 1, "Y", 1), ROW("X", 2, "Y", 2)), A[K], B[J])"#;
        assert_eq!(
            run(&format!("CALCULATE(COUNTROWS(Fact), KEEPFILTERS({diagonal}), Fact[Keep] = 1)")),
            Ok(Scalar::Integer(2)),
            "KEEPFILTERS before the sibling restriction"
        );
        assert_eq!(
            run(&format!("CALCULATE(COUNTROWS(Fact), Fact[Keep] = 1, KEEPFILTERS({diagonal}))")),
            Ok(Scalar::Integer(2)),
            "KEEPFILTERS after the sibling restriction"
        );
        for source in [
            format!(r#"SUMMARIZECOLUMNS({diagonal}, Fact[Keep] = 1, "N", COUNTROWS(Fact))"#),
            format!(r#"SUMMARIZECOLUMNS(Fact[Keep] = 1, {diagonal}, "N", COUNTROWS(Fact))"#),
        ] {
            let expr = parse_expression(&source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).expect("the completed sibling context is valid");
            assert_eq!(table.rows, vec![vec![Scalar::Integer(2)]], "{source}");
        }
    }

    #[test]
    fn group_cross_apply_resolves_a_grouped_column_through_its_correlation() {
        // The filter pairs A[K] with B[J]. The grouping uses A[Name], another column of A: the
        // grouped values must be resolved through the correlated A[K], so only ("p",1) and
        // ("q",2) form groups instead of the full product.
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let text = |name: &str| ModelColumn { name: name.into(), data_type: Some("String".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![column("K"), text("Name")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::String("p".into())], vec![Scalar::Integer(2), Scalar::String("q".into())]],
                },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = r#"GROUPCROSSAPPLY(A[Name], B[J], TREATAS(UNION(ROW("K", 1, "J", 1), ROW("K", 2, "J", 2)), A[K], B[J]), "Mark", 1)"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("correlated grouping");
        assert_eq!(
            table.rows,
            vec![
                vec![Scalar::String("p".into()), Scalar::Integer(1), Scalar::Integer(1)],
                vec![Scalar::String("q".into()), Scalar::Integer(2), Scalar::Integer(1)],
            ]
        );
    }

    #[test]
    fn group_cross_apply_resolves_two_correlated_columns_of_one_table_jointly() {
        // K and L must come from the same A model row: resolving them independently admits
        // ("shared", 1) from K = 1 on one row and L = 10 on another row.
        let int = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let text = |name: &str| ModelColumn { name: name.into(), data_type: Some("String".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![int("K"), int("L"), text("Name")],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(10), Scalar::String("p".into())],
                        vec![Scalar::Integer(1), Scalar::Integer(20), Scalar::String("shared".into())],
                        vec![Scalar::Integer(2), Scalar::Integer(10), Scalar::String("shared".into())],
                        vec![Scalar::Integer(2), Scalar::Integer(20), Scalar::String("q".into())],
                    ],
                },
                ModelTable { name: "B".into(), columns: vec![int("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let filter = r#"TREATAS(UNION(ROW("K", 1, "L", 10, "J", 1), ROW("K", 1, "L", 20, "J", 2), ROW("K", 2, "L", 20, "J", 2)), A[K], A[L], B[J])"#;
        let source = format!(r#"GROUPCROSSAPPLY(A[Name], B[J], {filter}, "Mark", 1)"#);
        let expr = parse_expression(&source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("correlated grouping");
        let mut groups: Vec<(String, i64)> = table
            .rows
            .iter()
            .map(|row| {
                let name = match &row[0] {
                    Scalar::String(name) => name.clone(),
                    other => panic!("unexpected name {other:?}"),
                };
                let j = match row[1] {
                    Scalar::Integer(j) => j,
                    ref other => panic!("unexpected J {other:?}"),
                };
                (name, j)
            })
            .collect();
        groups.sort();
        assert_eq!(groups, vec![("p".into(), 1), ("q".into(), 2), ("shared".into(), 2)]);
    }

    #[test]
    fn intersect_and_except_fold_text_like_model_collation() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("String".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable { name: "T".into(), columns: vec![column("Name")], rows: Vec::new() }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let intersect = parse_expression(r#"INTERSECT({"East"}, {"east"})"#).expect("parses");
        let bound = Binder::new(&model).bind_expression(&intersect).expect("binds");
        assert_eq!(evaluator.evaluate_table(&bound).expect("intersect").rows, vec![vec![Scalar::String("East".into())]]);
        let except = parse_expression(r#"EXCEPT({"East"}, {"east"})"#).expect("parses");
        let bound = Binder::new(&model).bind_expression(&except).expect("binds");
        assert!(evaluator.evaluate_table(&bound).expect("except").rows.is_empty());
        for source in [r#"EXCEPT(ROW("K", 2), ROW("K", 2.0))"#, r#"INTERSECT(ROW("K", 2), ROW("K", 2.0))"#] {
            let expr = parse_expression(source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let rows = evaluator.evaluate_table(&bound).expect("numeric types remain distinct").rows;
            if source.starts_with("EXCEPT") {
                assert_eq!(rows, vec![vec![Scalar::Integer(2)]]);
            } else {
                assert!(rows.is_empty());
            }
        }
        for source in [r#"INTERSECT({"East"}, ROW("K", "east", "X", 1))"#, r#"EXCEPT({"East"}, ROW("K", "east", "X", 1))"#] {
            let expr = parse_expression(source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let error = evaluator.evaluate_table(&bound).expect_err("column counts must match");
            assert!(error.message.contains("same number of columns"), "{}", error.message);
        }
    }

    #[test]
    fn union_drops_lineage_when_no_column_origin_is_agreed() {
        let int = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![int("A"), int("B"), int("Rank")],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10), Scalar::Integer(7)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = r#"ADDCOLUMNS(UNION(ADDCOLUMNS(ALL(T[A]), "Rank", 99), ADDCOLUMNS(ALL(T[B]), "Rank", 99)), "Pick", SELECTEDVALUE([Rank], -1))"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("union with derived columns");
        assert_eq!(table.rows.len(), 2);
        for row in &table.rows {
            assert_eq!(row.last(), Some(&Scalar::Integer(99)), "derived Rank must not resolve as T[Rank]");
        }
    }

    #[test]
    fn union_keeps_origins_only_when_all_inputs_agree_and_preserves_row_provenance() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(3)]] },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = "SUMX(UNION(VALUES(A[K]), VALUES(B[K])), CALCULATE(COUNTROWS(A)))";
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        assert_eq!(evaluator.evaluate(&bound).expect("mixed union has no origin"), Scalar::Decimal(6.0));
        let table_source = "UNION(ALL(A[K]), VALUES(A[K]))";
        let expr = parse_expression(table_source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("union table");
        let provenance = table.row_cleared_filters.expect("per-row provenance");
        assert_ne!(provenance[0], provenance[2], "ALL rows and VALUES rows keep different removals");
    }

    #[test]
    fn group_cross_apply_uses_resolved_group_values_for_correlation_rows() {
        let int = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let text = |name: &str| ModelColumn { name: name.into(), data_type: Some("String".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![int("K"), text("Name")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::String("p".into())], vec![Scalar::Integer(2), Scalar::String("q".into())]],
                },
                ModelTable { name: "B".into(), columns: vec![int("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = r#"GROUPCROSSAPPLY(A[Name], TREATAS(UNION(ROW("K", 1, "J", 1), ROW("K", 2, "J", 2)), A[K], B[J]), "N", COUNTROWS(B))"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("the grouped label resolves its correlation rows");
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[0][0], Scalar::String("p".into()));
        assert_eq!(table.rows[0][1].to_number(), Some(1.0));
        assert_eq!(table.rows[1][0], Scalar::String("q".into()));
        assert_eq!(table.rows[1][1].to_number(), Some(1.0));
    }

    #[test]
    fn offset_accepts_set_operation_relations_with_model_origins() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![column("K")],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)], vec![Scalar::Integer(3)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        for relation in
            ["EXCEPT(VALUES(T[K]), {3})", "INTERSECT(VALUES(T[K]), {1, 2})", "UNION(INTERSECT(VALUES(T[K]), {1}), EXCEPT(VALUES(T[K]), {1, 3}))"]
        {
            let source = format!(r#"ADDCOLUMNS({relation}, "Prev", MAXX(OFFSET(-1, {relation}, ORDERBY([K])), [K]))"#);
            let expr = parse_expression(&source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).expect("set operation keeps model origins");
            assert_eq!(table.rows, vec![vec![Scalar::Integer(1), Scalar::Blank], vec![Scalar::Integer(2), Scalar::Integer(1)]], "{source}");
        }
        let source = r#"OFFSET(0, UNION(VALUES(T[K]), ROW("K", 4)), ORDERBY([K]))"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("UNION operands disagree on the column's origin");
        assert!(error.message.contains("model-backed"), "{}", error.message);
    }

    #[test]
    fn index_expression_key_is_evaluated_once_per_row() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let rows: Vec<Vec<Scalar>> = (1..=2000i64).map(|value| vec![Scalar::Integer(value), Scalar::Integer(value)]).collect();
        let mut model = DataModel {
            tables: vec![ModelTable { name: "T".into(), columns: vec![column("Id"), column("Amount")], rows }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        for source in ["INDEX(1, T, ORDERBY(RUNNINGSUM(T[Amount])))", "INDEX(1, T, ORDERBY(RUNNINGSUM(T[Amount]), T[Id]))"] {
            let expr = parse_expression(source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).expect("expression key is evaluated once per row");
            assert_eq!(table.rows, vec![vec![Scalar::Integer(1), Scalar::Integer(1)]], "{source}");
        }
    }

    #[test]
    fn offset_rejects_an_all_derived_relation_before_matchby() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable { name: "T".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)]] }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = r#"CALCULATE(COUNTROWS(OFFSET(0, ROW("K", 1), ORDERBY([K]), MATCHBY(T[K]))), T[K] = 1)"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate(&bound).expect_err("an all-derived relation is refused");
        assert!(error.message.contains("model-backed"), "{}", error.message);
    }

    /// A diagonal TREATAS filter over `A[K]` and `B[J]` correlated with `Fact[AK, BJ]`: exact in the
    /// `(1, 1)` Fact row, widening in a wider selection.
    fn treatas_model() -> DataModel {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let pair = |a: i64, b: i64| vec![Scalar::Integer(a), Scalar::Integer(b)];
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![column("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "Fact".into(), columns: vec![column("AK"), column("BJ")], rows: vec![pair(1, 1), pair(1, 2), pair(2, 2)] },
            ],
            relationships: vec![
                Relationship {
                    from_table: "Fact".into(),
                    from_column: "AK".into(),
                    to_table: "A".into(),
                    to_column: "K".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "Fact".into(),
                    from_column: "BJ".into(),
                    to_table: "B".into(),
                    to_column: "J".into(),
                    bidirectional: false,
                    inactive: false,
                },
            ],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        model
    }

    #[test]
    fn a_window_relation_refuses_a_widened_saved_selection() {
        let model = treatas_model();
        let evaluator = evaluator(&model);
        // Inside the Fact row context the effective filters keep only the current row, so the
        // diagonal TREATAS projection is exact there. The saved window selection lacks the row
        // transition and admits (AK = 1, BJ = 2), which the filter table never listed; the
        // inferred INDEX relation must not read that widened set silently.
        let source = r#"ADDCOLUMNS(Fact, "Pick", CALCULATE(SUMX(INDEX(2, ORDERBY(Fact[AK], ASC, Fact[BJ], ASC)), Fact[BJ]), TREATAS(UNION(ROW("X", 1, "Y", 1), ROW("X", 2, "Y", 2)), A[K], B[J])))"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("the window relation must not read the widened selection");
        assert!(error.message.contains("correlated cross-table filter"), "{}", error.message);
    }

    #[test]
    fn lookup_retires_the_deferred_correlation_of_a_replaced_coordinate() {
        // `LOOKUP` replaces its `A[K]` coordinate, so the diagonal correlation no longer applies
        // to the saved selection it hands to the nested `INDEX`: the lookup returns the matched
        // row count instead of refusing the obsolete correlation.
        let model = treatas_model();
        let evaluator = evaluator(&model);
        let source = r#"ADDCOLUMNS(FILTER(Fact, Fact[AK] = 1 && Fact[BJ] = 1), "Pick", CALCULATE(LOOKUP(COUNTROWS(INDEX(1, ORDERBY(Fact[AK], ASC, Fact[BJ], ASC))), A[K], 1), TREATAS(UNION(ROW("X", 1, "Y", 1), ROW("X", 2, "Y", 2)), A[K], B[J])))"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{source}: {}", error.message));
        let pick = table.column_index("Pick").expect("Pick column");
        assert_eq!(table.rows[0][pick].to_number(), Some(1.0));
    }

    #[test]
    fn dependon_keeps_unavailable_column_markers() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![column("K"), column("Next")],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(2)], vec![Scalar::Integer(2), Scalar::Integer(3)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        // `X` is computed for the filtered table only, so the axis row (K = 2) inside RANGE(1)
        // cannot supply it. DEPENDON keeps that row and drops `K`: the marker has to shift with
        // the column so reading `[X]` still reports the unavailable cell.
        let source = r#"ADDCOLUMNS(ADDCOLUMNS(FILTER(T, T[K] = 1), "X", 99), "R", SUMX(DEPENDON(RANGE(1), T[Next]), [X]))"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate_table(&bound).expect_err("the unavailable computed column must be reported");
        assert!(error.message.contains("cannot supply computed column `[X]`"), "{}", error.message);
    }

    #[test]
    fn index_disambiguates_using_the_evaluated_expression_key() {
        let column = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable { name: "T".into(), columns: vec![column("K")], rows: vec![vec![Scalar::Integer(1)]] }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = r#"INDEX(1, CROSSJOIN(T, {2, 1}), ORDERBY([Value]))"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("anonymous ordering value is unique");
        assert_eq!(table.rows, vec![vec![Scalar::Integer(1), Scalar::Integer(1)]]);
    }

    #[test]
    fn nested_removal_revalidates_inherited_correlated_filters() {
        let int = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let text = |name: &str| ModelColumn { name: name.into(), data_type: Some("String".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Sales".into(),
                    columns: vec![int("Year"), text("Channel"), int("Prod")],
                    rows: vec![
                        vec![Scalar::Integer(2024), Scalar::String("A".into()), Scalar::Integer(1)],
                        vec![Scalar::Integer(2024), Scalar::String("B".into()), Scalar::Integer(2)],
                        vec![Scalar::Integer(2023), Scalar::String("B".into()), Scalar::Integer(1)],
                    ],
                },
                ModelTable {
                    name: "Product".into(),
                    columns: vec![int("Prod"), text("Color")],
                    rows: vec![vec![Scalar::Integer(1), Scalar::String("red".into())], vec![Scalar::Integer(2), Scalar::String("blue".into())]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "Prod".into(),
                to_table: "Product".into(),
                to_column: "Prod".into(),
                bidirectional: false,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let control = "CALCULATE(CALCULATE(COUNTROWS(Sales), SUMMARIZE(Sales, Sales[Channel], Product[Color])), Sales[Year] = 2024)";
        let expr = parse_expression(control).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        assert_eq!(evaluator.evaluate(&bound).expect("control is exact under Year=2024"), Scalar::Integer(2));
        let source = "CALCULATE(CALCULATE(CALCULATE(COUNTROWS(Sales), REMOVEFILTERS(Sales[Year])), SUMMARIZE(Sales, Sales[Channel], Product[Color])), Sales[Year] = 2024)";
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate(&bound).expect_err("the inner removal widens the inherited correlation");
        assert!(error.message.contains("correlated cross-table filter"), "{}", error.message);
        // ALL(Sales) clears the correlated filter's Channel and Year columns: only the exact
        // single-table Color filter remains, so nothing is left to widen.
        for removal in ["ALL(Sales)", "ALL(Sales[Year], Sales[Channel])", "ALLEXCEPT(Sales, Sales[Prod])"] {
            let source = format!(
                "CALCULATE(CALCULATE(CALCULATE(COUNTROWS(Sales), {removal}), SUMMARIZE(Sales, Sales[Channel], Product[Color])), Sales[Year] = 2024)"
            );
            let expr = parse_expression(&source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            assert_eq!(evaluator.evaluate(&bound).expect("a cleared correlation is not rechecked"), Scalar::Integer(3), "{removal}");
        }
        // A column the same call removes and filters again carries a fresh, independent filter:
        // Channel = "B" and Color in {red, blue} count both B rows, whatever the old pairs were.
        for removal in ["ALL(Sales), Sales[Channel] = \"B\"", "REMOVEFILTERS(Sales[Year]), Sales[Channel] = \"B\""] {
            let source = format!(
                "CALCULATE(CALCULATE(CALCULATE(COUNTROWS(Sales), {removal}), SUMMARIZE(Sales, Sales[Channel], Product[Color])), Sales[Year] = 2024)"
            );
            let expr = parse_expression(&source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            assert_eq!(evaluator.evaluate(&bound).expect("a replaced column is not rechecked"), Scalar::Integer(2), "{removal}");
        }
        // A later calculation that filters the removed column again must not revive the old pairs.
        let source = "CALCULATE(CALCULATE(CALCULATE(CALCULATE(COUNTROWS(Sales), Sales[Channel] = \"B\", REMOVEFILTERS(Sales[Year])), ALL(Sales)), SUMMARIZE(Sales, Sales[Channel], Product[Color])), Sales[Year] = 2024)";
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        assert_eq!(evaluator.evaluate(&bound).expect("the cleared pairs stay cleared"), Scalar::Integer(2));
        // Replacing the inherited Year filter with a wider independent filter also widens the
        // context, so the inherited correlation must be revalidated.
        let replacement = "CALCULATE(CALCULATE(CALCULATE(COUNTROWS(Sales), Sales[Year] >= 2023), SUMMARIZE(Sales, Sales[Channel], Product[Color])), Sales[Year] = 2024)";
        let expr = parse_expression(replacement).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let error = evaluator.evaluate(&bound).expect_err("a replacing filter widens the inherited correlation");
        assert!(error.message.contains("correlated cross-table filter"), "{}", error.message);
    }

    #[test]
    fn group_cross_apply_direct_selectors_cost_one_work_unit_per_filter_row() {
        // Every filter column is a group column, so each row of the correlated filter table pins one
        // group tuple: the call must not run out of its work allowance well before the tuple cap.
        const ROWS: i64 = 900_000;
        let int = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let a_rows: Vec<Vec<Scalar>> = (1..=ROWS).map(|value| vec![Scalar::Integer(value)]).collect();
        let b_rows: Vec<Vec<Scalar>> = (1..=ROWS).map(|value| vec![Scalar::Integer(value)]).collect();
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![int("K")], rows: a_rows },
                ModelTable { name: "B".into(), columns: vec![int("J")], rows: b_rows },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let filter = format!(r#"TREATAS(ADDCOLUMNS(SELECTCOLUMNS(GENERATESERIES(1, {ROWS}), "K", [Value]), "J", [K]), A[K], B[J])"#);
        let source = format!(r#"GROUPCROSSAPPLY(A[K], B[J], {filter}, "Mark", 1)"#);
        let expr = parse_expression(&source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("direct selectors stay inside the work allowance");
        assert_eq!(table.rows.len(), ROWS as usize);
    }

    #[test]
    fn a_two_way_dimension_resolves_the_fact_rows_the_context_leaves_visible() {
        // Product P1 (red) has its first sale in 2023 on channel B and a 2024 sale on channel A;
        // P2 (blue) has a 2024 sale on channel B. Under a 2024 slicer the filter lists (A, red)
        // and (B, blue) and every visible sale is listed, so the hidden 2023 sale of P1 must not
        // make the two-way Product table look widened.
        let int = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let text = |name: &str| ModelColumn { name: name.into(), data_type: Some("String".into()) };
        let s = |value: &str| Scalar::String(value.into());
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Sales".into(),
                    columns: vec![int("Prod"), text("Channel"), int("Year")],
                    rows: vec![
                        vec![Scalar::Integer(1), s("B"), Scalar::Integer(2023)],
                        vec![Scalar::Integer(1), s("A"), Scalar::Integer(2024)],
                        vec![Scalar::Integer(2), s("B"), Scalar::Integer(2024)],
                    ],
                },
                ModelTable {
                    name: "Product".into(),
                    columns: vec![int("Prod"), text("Color")],
                    rows: vec![vec![Scalar::Integer(1), s("red")], vec![Scalar::Integer(2), s("blue")]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "Sales".into(),
                from_column: "Prod".into(),
                to_table: "Product".into(),
                to_column: "Prod".into(),
                bidirectional: true,
                inactive: false,
            }],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let run = |src: &str| {
            let expr = parse_expression(src).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            evaluator.evaluate(&bound).map_err(|error| error.message)
        };
        assert_eq!(
            run("CALCULATE(CALCULATE(COUNTROWS(Sales), SUMMARIZE(Sales, Sales[Channel], Product[Color])), Sales[Year] = 2024)"),
            Ok(Scalar::Integer(2)),
            "the fact-derived filter lists every visible sale"
        );
        // Without the slicer the 2023 sale (B, red) is visible and unlisted: still refused.
        let error = run(
            r#"CALCULATE(COUNTROWS(Sales), TREATAS(UNION(ROW("C", "A", "R", "red"), ROW("C", "B", "R", "blue")), Sales[Channel], Product[Color]))"#,
        )
        .expect_err("a visible unlisted sale widens the filter");
        assert!(error.contains("correlated cross-table filter"), "{error}");
    }

    #[test]
    fn group_cross_apply_lists_only_groups_a_two_table_filter_reaches() {
        // The groups come from Fact, which the filtered tables A and B reach through
        // relationships: only the channels of fact rows with A[K] = 1 and B[J] = 1 are listed,
        // with and without expressions, as with a one-table filter.
        let int = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let text = |name: &str| ModelColumn { name: name.into(), data_type: Some("String".into()) };
        let relationship = |column: &str, to: &str, to_column: &str| Relationship {
            from_table: "Fact".into(),
            from_column: column.into(),
            to_table: to.into(),
            to_column: to_column.into(),
            bidirectional: false,
            inactive: false,
        };
        let fact_row = |channel: &str, k: i64, j: i64| vec![Scalar::String(channel.into()), Scalar::Integer(k), Scalar::Integer(j)];
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![int("K")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable { name: "B".into(), columns: vec![int("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![text("Channel"), int("AK"), int("BJ")],
                    rows: vec![fact_row("web", 1, 1), fact_row("shop", 2, 2), fact_row("phone", 1, 2)],
                },
            ],
            relationships: vec![relationship("AK", "A", "K"), relationship("BJ", "B", "J")],
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let channels = |source: &str| {
            let expr = parse_expression(source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).expect("evaluates");
            table.rows.iter().map(|row| row[0].clone()).collect::<Vec<_>>()
        };
        let web = vec![Scalar::String("web".into())];
        let filter = r#"TREATAS(ROW("K", 1, "J", 1), A[K], B[J])"#;
        assert_eq!(channels(r#"GROUPCROSSAPPLY(Fact[Channel], TREATAS({1}, A[K]), "Mark", 1)"#).len(), 2, "one-table control");
        assert_eq!(channels(&format!("GROUPCROSSAPPLY(Fact[Channel], {filter})")), web);
        assert_eq!(channels(&format!(r#"GROUPCROSSAPPLY(Fact[Channel], {filter}, "Mark", 1)"#)), web);
        assert_eq!(channels(&format!("GROUPCROSSAPPLYTABLE(Fact[Channel], {filter})")), web);
    }

    #[test]
    fn index_disambiguates_through_recorded_column_origins() {
        let int = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let mut model = DataModel {
            tables: vec![ModelTable {
                name: "T".into(),
                columns: vec![int("Seq"), int("Id")],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(20)], vec![Scalar::Integer(1), Scalar::Integer(10)]],
            }],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        for source in ["INDEX(1, T, ORDERBY(T[Seq]))", "INDEX(1, CROSSJOIN(T, ROW(\"X\", 1)), ORDERBY(T[Seq]))"] {
            let expr = parse_expression(source).expect("parses");
            let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
            let table = evaluator.evaluate_table(&bound).unwrap_or_else(|error| panic!("{source}: {error}"));
            assert_eq!(column(&table, "Id"), vec![Scalar::Integer(10)], "{source}");
        }
    }

    #[test]
    fn offset_does_not_restore_a_model_origin_for_a_computed_column() {
        let table =
            eval_table("ADDCOLUMNS(Sales, \"Prev\", MAXX(OFFSET(-1, ADDCOLUMNS(Sales, \"Amount\", 0), ORDERBY(Sales[OrderKey])), Sales[OrderKey]))")
                .expect("OFFSET over a shadowing computed column");
        assert_eq!(column(&table, "Prev"), vec![Scalar::Blank, Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(3)]);
    }

    #[test]
    fn group_cross_apply_resolves_correlated_groups_under_outer_filters() {
        let int = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let text = |name: &str| ModelColumn { name: name.into(), data_type: Some("String".into()) };
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![int("K"), text("Name"), int("Flag")],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::String("p".into()), Scalar::Integer(0)],
                        vec![Scalar::Integer(2), Scalar::String("p".into()), Scalar::Integer(1)],
                    ],
                },
                ModelTable { name: "B".into(), columns: vec![int("J")], rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]] },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let source = r#"CALCULATETABLE(GROUPCROSSAPPLY(A[Name], B[J], TREATAS(UNION(ROW("K", 1, "J", 1), ROW("K", 2, "J", 2)), A[K], B[J]), "Mark", 1), A[Flag] = 1)"#;
        let expr = parse_expression(source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("effective rows form the correlation");
        assert_eq!(table.rows, vec![vec![Scalar::String("p".into()), Scalar::Integer(2), Scalar::Integer(1)]]);
    }

    #[test]
    fn group_cross_apply_indexes_large_correlated_model_rows_once() {
        const ROWS: i64 = 100_000;
        let int = |name: &str| ModelColumn { name: name.into(), data_type: Some("Int64".into()) };
        let a_rows: Vec<Vec<Scalar>> = (1..=ROWS).map(|value| vec![Scalar::Integer(value), Scalar::Integer(value)]).collect();
        let b_rows: Vec<Vec<Scalar>> = (1..=ROWS).map(|value| vec![Scalar::Integer(value)]).collect();
        let mut model = DataModel {
            tables: vec![
                ModelTable { name: "A".into(), columns: vec![int("K"), int("Name")], rows: a_rows },
                ModelTable { name: "B".into(), columns: vec![int("J")], rows: b_rows },
            ],
            relationships: Vec::new(),
            measures: Vec::new(),
        };
        model.parse_formulas().expect("model parses");
        let evaluator = evaluator(&model);
        let filter = format!(r#"TREATAS(ADDCOLUMNS(SELECTCOLUMNS(GENERATESERIES(1, {ROWS}), "K", [Value]), "J", [K]), A[K], B[J])"#);
        let source = format!(r#"GROUPCROSSAPPLY(A[Name], B[J], {filter}, "Mark", 1)"#);
        let expr = parse_expression(&source).expect("parses");
        let bound = Binder::new(&model).bind_expression(&expr).expect("binds");
        let table = evaluator.evaluate_table(&bound).expect("large correlated groups resolve through one index");
        assert_eq!(table.rows.len(), ROWS as usize);
        assert!(table.rows.iter().all(|row| row[0] == row[1] && row[2] == Scalar::Integer(1)));
    }
}
