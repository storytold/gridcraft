//! Core evaluator tests over an in-memory model.

use gridcraft_dax::model::{DataModel, Measure, ModelColumn, ModelTable, Relationship};
use gridcraft_dax::value::{Scalar, TableValue};
use gridcraft_dax::{Binder, Evaluator, FilterContext, parse_expression, print_expression};

fn model() -> DataModel {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Quantity".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Flag".into(), data_type: Some("Boolean".into()) },
                ],
                rows: vec![
                    vec![Scalar::String("East".into()), Scalar::Integer(10), Scalar::Integer(2), Scalar::Boolean(true)],
                    vec![Scalar::String("West".into()), Scalar::Integer(20), Scalar::Integer(3), Scalar::Boolean(false)],
                    vec![Scalar::String("East".into()), Scalar::Integer(30), Scalar::Integer(4), Scalar::Boolean(true)],
                ],
            },
            ModelTable { name: "Date".into(), columns: vec![ModelColumn { name: "Date".into(), data_type: Some("DateTime".into()) }], rows: vec![] },
        ],
        relationships: vec![Relationship {
            from_table: "Sales".into(),
            from_column: "Region".into(),
            to_table: "Date".into(),
            to_column: "Date".into(),
            bidirectional: false,
            inactive: false,
        }],
        measures: vec![
            Measure { name: "Total Sales".into(), formula: "SUM(Sales[Amount])".into(), table: Some("Sales".into()), format: None, expr: None },
            Measure {
                name: "East Sales".into(),
                formula: "CALCULATE([Total Sales], Sales[Region] = \"East\")".into(),
                table: Some("Sales".into()),
                format: None,
                expr: None,
            },
            Measure { name: "Double Sales".into(), formula: "[Total Sales] * 2".into(), table: Some("Sales".into()), format: None, expr: None },
        ],
    };
    model.parse_formulas().expect("model parses");
    model
}

fn eval(src: &str) -> Scalar {
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression(src).expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    evaluator.evaluate(&bound).expect("evaluate")
}

#[test]
fn parenthesized_not_applies_before_a_following_binary_operator() {
    // `NOT(x)` is the function form, so its result is the left operand of `IN`.
    assert_eq!(eval("NOT(FALSE()) IN {TRUE(), FALSE()}"), Scalar::Boolean(true));
    // The prefix form keeps its documented low precedence: the `IN` is inside the negation.
    assert_eq!(eval("NOT FALSE() IN {TRUE(), FALSE()}"), Scalar::Boolean(false));
    // A prefix `NOT` over a lowered `NOT (a || b)` left operand must round-trip: the printed text
    // keeps the `IN` inside the outer negation instead of reparsing it as a function call.
    let printed = print_expression(&parse_expression("NOT NOT (TRUE || FALSE) IN {TRUE, FALSE}").expect("parse"));
    assert_eq!(printed, "NOT NOT (TRUE || FALSE) IN { TRUE, FALSE }");
    assert_eq!(eval(&printed), Scalar::Boolean(false));
}

fn eval_table(src: &str) -> TableValue {
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression(src).expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    evaluator.evaluate_table(&bound).expect("table")
}

#[test]
fn aggregates_and_measures() {
    assert_eq!(eval("SUM(Sales[Amount])"), Scalar::Decimal(60.0));
    assert_eq!(eval("AVERAGE(Sales[Amount])"), Scalar::Decimal(20.0));
    assert_eq!(eval("COUNTROWS(Sales)"), Scalar::Integer(3));
    assert_eq!(eval("SUMX(Sales, Sales[Amount] * 2)"), Scalar::Decimal(120.0));
    assert_eq!(eval("[Total Sales]"), Scalar::Decimal(60.0));
    assert_eq!(eval("[East Sales]"), Scalar::Decimal(40.0));
    assert_eq!(eval("[Double Sales]"), Scalar::Decimal(120.0));
    assert_eq!(eval("CALCULATE([Total Sales], Sales[Region] = \"West\")"), Scalar::Decimal(20.0));
}

#[test]
fn logical_and_scalar_functions() {
    assert_eq!(eval("IF([Total Sales] > 50, \"big\", \"small\")"), Scalar::String("big".into()));
    assert_eq!(eval("SWITCH(2, 1, \"one\", 2, \"two\", \"other\")"), Scalar::String("two".into()));
    assert_eq!(eval("COALESCE(BLANK(), 3)"), Scalar::Integer(3));
    assert_eq!(eval("LEFT(\"abcd\", 2)"), Scalar::String("ab".into()));
    assert_eq!(eval("ROUND(1.234, 2)"), Scalar::Decimal(1.23));
    assert_eq!(eval("DATE(2024, 1, 2)"), Scalar::DateTime(45293.0));
    assert_eq!(eval("YEAR(DATE(2024, 1, 2))"), Scalar::Integer(2024));
    assert_eq!(eval("ISBLANK(BLANK())"), Scalar::Boolean(true));
}

#[test]
fn month_shifts_leave_the_date_when_the_offset_exceeds_excel_years() {
    // `Months` reaches the shift as an `i64` cut from an `f64`, so it saturates at `i64::MAX`.
    // The month total must stay in a wider integer: wrapping it would land back inside Excel's
    // year range and silently return a different date instead of leaving the input alone.
    let start = eval("DATE(2024, 1, 15)");
    for extreme in ["9223372036854775807", "-9223372036854775807"] {
        assert_eq!(eval(&format!("EOMONTH(DATE(2024, 1, 15), {extreme})")), start, "EOMONTH with {extreme}");
        assert_eq!(eval(&format!("EDATE(DATE(2024, 1, 15), {extreme})")), start, "EDATE with {extreme}");
    }
    // `DATE` reaches the normalization directly with a month saturated at the `i64` bounds; the
    // month total must stay in `i128` here too instead of wrapping (or panicking in debug).
    for extreme in ["9.3e18", "-9.3e18"] {
        let date = eval(&format!("DATE(2024, {extreme}, 1)"));
        assert!(matches!(date, Scalar::DateTime(serial) if serial.is_finite()), "{extreme}: {date:?}");
    }
    // A shift that does fit still moves the date, so the guard is not swallowing ordinary work.
    assert_eq!(eval("EOMONTH(DATE(2024, 1, 15), 1)"), eval("DATE(2024, 2, 29)"));
    assert_eq!(eval("EDATE(DATE(2024, 1, 31), 1)"), eval("DATE(2024, 2, 29)"));
}

#[test]
fn tables_filters_and_values() {
    let filtered = eval_table("FILTER(Sales, Sales[Amount] > 10)");
    assert_eq!(filtered.rows.len(), 2);
    let values = eval_table("VALUES(Sales[Region])");
    assert_eq!(values.rows.len(), 2);
}

#[test]
fn documented_keyword_arguments_bind() {
    let model = model();
    let binder = Binder::new(&model);
    for src in ["DATEADD('Date'[Date], -1, MONTH)", "CONVERT(1, INTEGER)"] {
        let expr = parse_expression(src).expect("parse");
        binder.bind_expression(&expr).expect("bind keyword argument");
    }
}

#[test]
fn filter_context_can_be_supplied() {
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("[Total Sales]").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let mut filters = FilterContext::default();
    filters.set(0, 0, [gridcraft_dax::ScalarKey::String("East".into())]);
    assert_eq!(evaluator.evaluate_with(&bound, filters).expect("eval"), Scalar::Decimal(40.0));
}

#[test]
fn pivot_groups_and_evaluates_measures() {
    let model = model();
    let fields = gridcraft_dax::pivot_fields(&model, &["Sales[Region]".into()]).expect("fields");
    let table = gridcraft_dax::pivot(&model, "Total Sales", &fields).expect("pivot");
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.rows[0][0], Scalar::String("East".into()));
    assert_eq!(table.rows[0][1], Scalar::Decimal(40.0));
    assert_eq!(table.rows[1][0], Scalar::String("West".into()));
    assert_eq!(table.rows[1][1], Scalar::Decimal(20.0));
}

#[test]
fn crossjoin_allows_distinct_model_columns_with_the_same_name() {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
            },
            ModelTable {
                name: "Product".into(),
                columns: vec![ModelColumn { name: "ProductKey".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
            },
            ModelTable {
                name: "Items".into(),
                columns: vec![
                    ModelColumn { name: "Item".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Rank".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::String("A".into()), Scalar::Integer(1)]],
            },
        ],
        relationships: Vec::new(),
        measures: Vec::new(),
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let run = |src: &str| {
        let bound = Binder::new(&model).bind_expression(&parse_expression(src).expect("parse")).expect("bind");
        evaluator.evaluate_table(&bound)
    };
    let table = run("CROSSJOIN(Sales, Product)").expect("distinct model columns may share a name");
    assert_eq!(table.columns.len(), 2);
    assert_eq!(table.rows.len(), 4);
    assert!(run("CROSSJOIN(VALUES(Sales[ProductKey]), VALUES(Sales[ProductKey]))").is_err(), "the same model column twice stays ambiguous");
    // A model table's columns keep resolving through its lineage, while an appended derived column
    // named like a model column stays anonymous.
    let model_table = run("CROSSJOIN(Items, ROW(\"X\", 1))").expect("model table crossjoin");
    assert_eq!(model_table.column_origin(1), Some((2, 1)), "Items[Rank] keeps its model identity");
    let appended = run("CROSSJOIN(ADDCOLUMNS(ALL(Items[Item]), \"Rank\", 99), ROW(\"X\", 1))").expect("appended rank crossjoin");
    assert!(appended.column_origin(1).is_none(), "the appended Rank column must stay derived");
    // A zero-row operand later in the fold empties the product even when an earlier intermediate
    // product exceeds the row ceiling.
    let empty = run("CROSSJOIN(SELECTCOLUMNS(GENERATESERIES(1, 1001), \"A\", [Value]), \
         SELECTCOLUMNS(GENERATESERIES(1, 1000), \"B\", [Value]), FILTER(Sales, FALSE()))")
    .expect("a later empty operand makes the product empty");
    assert!(empty.rows.is_empty());
    assert_eq!(empty.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), ["A", "B", "ProductKey"]);
}

#[test]
fn selectedvalue_prefers_a_frame_column_over_a_model_namesake() {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "OrderKey".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
            ],
            rows: vec![vec![Scalar::Integer(1), Scalar::Decimal(10.0)], vec![Scalar::Integer(2), Scalar::Decimal(20.0)]],
        }],
        ..DataModel::default()
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let run = |src: &str| {
        let bound = Binder::new(&model).bind_expression(&parse_expression(src).expect("parse")).expect("bind");
        evaluator.evaluate_table(&bound).expect("evaluates")
    };
    let derived = run("ADDCOLUMNS(ROW(\"OrderKey\", 99), \"Pick\", SELECTEDVALUE([OrderKey], -1))");
    assert_eq!(derived.rows[0][1], Scalar::Integer(99));
    let qualified = run("ADDCOLUMNS(ROW(\"OrderKey\", 99), \"Pick\", SELECTEDVALUE(Sales[OrderKey], -1))");
    assert_eq!(qualified.rows[0][1], Scalar::Integer(-1), "two model values still answer the alternate");
    let model_frame = run("ADDCOLUMNS(Sales, \"Pick\", SELECTEDVALUE([OrderKey], -1))");
    assert!(model_frame.rows.iter().all(|row| row[2] == Scalar::Integer(-1)), "a model-backed frame cell uses visible values");
    let filtered_frame = run("ADDCOLUMNS(FILTER(Sales, Sales[OrderKey] = 1), \"Pick\", SELECTEDVALUE([OrderKey], -1))");
    assert_eq!(filtered_frame.rows[0][2], Scalar::Integer(-1), "a row frame does not narrow the visible model column");
}

#[test]
fn iterators_resolve_rows_of_filtered_tables() {
    // The frame must carry the row values, not the position in the filtered table.
    assert_eq!(eval("SUMX(FILTER(Sales, Sales[Region] = \"West\"), Sales[Amount])"), Scalar::Decimal(20.0));
    // Context transition inside an iterator over a filtered table.
    assert_eq!(eval("SUMX(FILTER(Sales, Sales[Amount] > 10), [Total Sales])"), Scalar::Decimal(50.0));
}

#[test]
fn calculate_accepts_filter_table_arguments() {
    assert_eq!(eval("CALCULATE([Total Sales], FILTER(Sales, Sales[Amount] > 10))"), Scalar::Decimal(50.0));
    assert_eq!(eval("CALCULATE([Total Sales], Sales[Amount] >= 20)"), Scalar::Decimal(50.0));
    assert_eq!(eval("CALCULATE([Total Sales], 20 <= Sales[Amount])"), Scalar::Decimal(50.0));
    assert_eq!(eval("CALCULATE([Total Sales], Sales[Amount] < 20)"), Scalar::Decimal(10.0));
    assert_eq!(eval("CALCULATE([Total Sales], KEEPFILTERS(Sales[Region] = \"East\"))"), Scalar::Decimal(40.0));
}

#[test]
fn cyclic_measures_are_rejected_before_evaluation() {
    let mut model = model();
    model.measures.push(Measure { name: "Cycle A".into(), formula: "[Cycle B] + 1".into(), table: Some("Sales".into()), format: None, expr: None });
    model.measures.push(Measure { name: "Cycle B".into(), formula: "[Cycle A] + 1".into(), table: Some("Sales".into()), format: None, expr: None });
    model.parse_formulas().expect("model parses");
    let error = match Evaluator::new(&model) {
        Ok(_) => panic!("cyclic measures must be rejected"),
        Err(error) => error,
    };
    assert!(error.message.contains("Cycle"), "{error:?}");
}

#[test]
fn bidirectional_filters_do_not_recurse() {
    let mut model = model();
    model.tables.push(ModelTable {
        name: "Products".into(),
        columns: vec![ModelColumn { name: "Region".into(), data_type: Some("String".into()) }],
        rows: vec![vec![Scalar::String("East".into())], vec![Scalar::String("West".into())]],
    });
    model.relationships.push(Relationship {
        from_table: "Sales".into(),
        from_column: "Region".into(),
        to_table: "Products".into(),
        to_column: "Region".into(),
        bidirectional: true,
        inactive: false,
    });
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("CALCULATE(SUM(Sales[Amount]), Products[Region] = \"East\")").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert_eq!(evaluator.evaluate(&bound).expect("bidirectional filter"), Scalar::Decimal(40.0));

    model.relationships.last_mut().expect("relationship").inactive = true;
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert_eq!(evaluator.evaluate(&bound).expect("inactive relationship is ignored"), Scalar::Decimal(60.0));
}

#[test]
fn relatedtable_returns_rows_from_the_many_side() {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Product".into(), data_type: Some("String".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(10), Scalar::String("A".into())],
                    vec![Scalar::Integer(20), Scalar::String("A".into())],
                    vec![Scalar::Integer(30), Scalar::String("B".into())],
                ],
            },
            ModelTable {
                name: "Products".into(),
                columns: vec![ModelColumn { name: "Product".into(), data_type: Some("String".into()) }],
                rows: vec![vec![Scalar::String("A".into())], vec![Scalar::String("B".into())]],
            },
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
    let expr = parse_expression("SUMX(Products, COUNTROWS(RELATEDTABLE(Sales)))").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert_eq!(evaluator.evaluate(&bound).expect("relatedtable"), Scalar::Decimal(3.0));
}

#[test]
fn calculate_performs_context_transition() {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Product".into(), data_type: Some("String".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(10), Scalar::String("A".into())],
                    vec![Scalar::Integer(20), Scalar::String("A".into())],
                    vec![Scalar::Integer(30), Scalar::String("B".into())],
                ],
            },
            ModelTable {
                name: "Products".into(),
                columns: vec![ModelColumn { name: "Product".into(), data_type: Some("String".into()) }],
                rows: vec![vec![Scalar::String("A".into())], vec![Scalar::String("B".into())]],
            },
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
    // An explicit `CALCULATE` in a row context transitions that row, the way a measure
    // reference does: A reports its own 30 and B its 30, not the 60 grand total.
    for (formula, expected) in [("SUMX(Products, CALCULATE(SUM(Sales[Amount])))", 60.0), ("SUMX(Sales, CALCULATE(SUM(Sales[Amount])))", 60.0)] {
        let expr = parse_expression(formula).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        assert_eq!(evaluator.evaluate(&bound).expect("calculate"), Scalar::Decimal(expected), "{formula}");
    }
    let expr = parse_expression("ADDCOLUMNS(Products, \"Total\", CALCULATE(SUM(Sales[Amount])))").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let table = evaluator.evaluate_table(&bound).expect("addcolumns");
    let totals: Vec<Scalar> = table.rows.iter().map(|row| row[1].clone()).collect();
    assert_eq!(totals, vec![Scalar::Decimal(30.0), Scalar::Decimal(30.0)], "each row reports its own product, not the total");
}

#[test]
fn filters_propagate_across_several_relationships() {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Product".into(), data_type: Some("String".into()) },
                ],
                rows: vec![vec![Scalar::Integer(10), Scalar::String("A".into())], vec![Scalar::Integer(20), Scalar::String("B".into())]],
            },
            ModelTable {
                name: "Products".into(),
                columns: vec![
                    ModelColumn { name: "Product".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Category".into(), data_type: Some("String".into()) },
                ],
                rows: vec![
                    vec![Scalar::String("A".into()), Scalar::String("East".into())],
                    vec![Scalar::String("B".into()), Scalar::String("West".into())],
                ],
            },
            ModelTable {
                name: "Categories".into(),
                columns: vec![
                    ModelColumn { name: "Category".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Name".into(), data_type: Some("String".into()) },
                ],
                rows: vec![
                    vec![Scalar::String("East".into()), Scalar::String("Group East".into())],
                    vec![Scalar::String("West".into()), Scalar::String("Group West".into())],
                ],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "Sales".into(),
                from_column: "Product".into(),
                to_table: "Products".into(),
                to_column: "Product".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "Products".into(),
                from_column: "Category".into(),
                to_table: "Categories".into(),
                to_column: "Category".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![Measure { name: "Total".into(), formula: "SUM(Sales[Amount])".into(), table: Some("Sales".into()), format: None, expr: None }],
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("CALCULATE([Total], Categories[Name] = \"Group East\")").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert_eq!(evaluator.evaluate(&bound).expect("multi-hop filter"), Scalar::Decimal(10.0));
}

#[test]
fn bidirectional_filters_keep_orphan_rows() {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Product".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(10), Scalar::String("A".into()), Scalar::String("East".into())],
                    // No matching Products row: a bidirectional relationship must keep it.
                    vec![Scalar::Integer(20), Scalar::String("Orphan".into()), Scalar::String("East".into())],
                ],
            },
            ModelTable {
                name: "Products".into(),
                columns: vec![ModelColumn { name: "Product".into(), data_type: Some("String".into()) }],
                rows: vec![vec![Scalar::String("A".into())]],
            },
        ],
        relationships: vec![Relationship {
            from_table: "Sales".into(),
            from_column: "Product".into(),
            to_table: "Products".into(),
            to_column: "Product".into(),
            bidirectional: true,
            inactive: false,
        }],
        measures: vec![Measure { name: "Total".into(), formula: "SUM(Sales[Amount])".into(), table: Some("Sales".into()), format: None, expr: None }],
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("CALCULATE([Total], Sales[Region] = \"East\")").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert_eq!(evaluator.evaluate(&bound).expect("bidirectional filter"), Scalar::Decimal(30.0));
}

#[test]
fn userelationship_selects_the_matching_relationship_by_column() {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "OrderDate".into(), data_type: Some("DateTime".into()) },
                    ModelColumn { name: "ShipDate".into(), data_type: Some("DateTime".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(10), Scalar::DateTime(45292.0), Scalar::DateTime(45293.0)],
                    vec![Scalar::Integer(20), Scalar::DateTime(45293.0), Scalar::DateTime(45292.0)],
                ],
            },
            ModelTable {
                name: "Date".into(),
                columns: vec![ModelColumn { name: "Date".into(), data_type: Some("DateTime".into()) }],
                rows: vec![vec![Scalar::DateTime(45292.0)], vec![Scalar::DateTime(45293.0)]],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "Sales".into(),
                from_column: "OrderDate".into(),
                to_table: "Date".into(),
                to_column: "Date".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "Sales".into(),
                from_column: "ShipDate".into(),
                to_table: "Date".into(),
                to_column: "Date".into(),
                bidirectional: false,
                inactive: true,
            },
        ],
        measures: vec![Measure { name: "Total".into(), formula: "SUM(Sales[Amount])".into(), table: Some("Sales".into()), format: None, expr: None }],
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let evaluate = |src: &str| {
        let expr = parse_expression(src).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        evaluator.evaluate(&bound).expect("evaluate")
    };
    // The active OrderDate relationship sees the Jan 2 order row.
    assert_eq!(evaluate("CALCULATE([Total], Date[Date] = DATE(2024,1,2))"), Scalar::Decimal(20.0));
    // USERELATIONSHIP picks ShipDate even though OrderDate is the first relationship in the model.
    assert_eq!(evaluate("CALCULATE([Total], USERELATIONSHIP(Sales[ShipDate], Date[Date]), Date[Date] = DATE(2024,1,2))"), Scalar::Decimal(10.0));
    assert_eq!(evaluate("CALCULATE([Total], USERELATIONSHIP(Sales[ShipDate], Date[Date]), Date[Date] = DATE(2024,1,1))"), Scalar::Decimal(20.0));
    // CROSSFILTER cannot activate ShipDate: only USERELATIONSHIP may do that.
    let crossfilter = parse_expression("CALCULATE([Total], CROSSFILTER(Sales[ShipDate], Date[Date], BOTH))").expect("parse");
    let bound = Binder::new(&model).bind_expression(&crossfilter).expect("bind");
    let error = evaluator.evaluate(&bound).expect_err("CROSSFILTER must not activate an inactive relationship");
    assert!(error.message.contains("USERELATIONSHIP"), "{error}");
    // CROSSFILTER accepts both documented spellings and leaves the active relationship in place.
    assert_eq!(evaluate("CALCULATE([Total], CROSSFILTER(Sales[OrderDate], Date[Date], OneWay))"), Scalar::Decimal(30.0));
    assert_eq!(evaluate("CALCULATE([Total], CROSSFILTER(Sales[OrderDate], Date[Date], BOTH))"), Scalar::Decimal(30.0));
}

#[test]
fn calculate_filters_replace_the_target_column_and_map_by_name() {
    // The outer filter on Region must not suppress the candidates for the CALCULATE filter.
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("CALCULATE([Total Sales], Sales[Region] = \"East\")").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let mut filters = FilterContext::default();
    filters.set(0, 0, [gridcraft_dax::ScalarKey::String("West".into())]);
    assert_eq!(evaluator.evaluate_with(&bound, filters).expect("evaluate"), Scalar::Decimal(40.0));

    // VALUES(Sales[Amount]) exposes one column at position 0; it must filter Amount, not Region.
    assert_eq!(eval("CALCULATE([Total Sales], VALUES(Sales[Amount]))"), Scalar::Decimal(60.0));
}

#[test]
fn relationship_modifiers_apply_inside_calculate() {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(10), Scalar::Integer(1)], vec![Scalar::Integer(20), Scalar::Integer(2)]],
            },
            ModelTable {
                name: "Dim".into(),
                columns: vec![
                    ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Name".into(), data_type: Some("String".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::String("A".into())], vec![Scalar::Integer(2), Scalar::String("B".into())]],
            },
        ],
        relationships: vec![Relationship {
            from_table: "Sales".into(),
            from_column: "Key".into(),
            to_table: "Dim".into(),
            to_column: "Key".into(),
            bidirectional: false,
            inactive: false,
        }],
        measures: Vec::new(),
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let evaluate = |src: &str| {
        let expr = parse_expression(src).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        evaluator.evaluate(&bound).expect("evaluate")
    };
    // A Sales filter reaches Dim only when CROSSFILTER makes the relationship bidirectional.
    assert_eq!(evaluate("CALCULATE(COUNTROWS(Dim), Sales[Key] = 1)"), Scalar::Integer(2));
    assert_eq!(evaluate("CALCULATE(COUNTROWS(Dim), Sales[Key] = 1, CROSSFILTER(Sales[Key], Dim[Key], BOTH))"), Scalar::Integer(1));
    // The modifier itself is not a scalar.
    let expr = parse_expression("USERELATIONSHIP(Sales[Key], Dim[Key])").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert!(evaluator.evaluate(&bound).is_err(), "a modifier cannot be a standalone scalar");
}

#[test]
fn unbounded_scalar_functions_return_errors() {
    for formula in ["FACT(171)", "REPT(\"x\", 100000)"] {
        let model = model();
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression(formula).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        assert!(evaluator.evaluate(&bound).is_err(), "{formula} must fail");
    }
}

#[test]
fn scalar_json_round_trip_preserves_variants() {
    for value in [Scalar::Currency(123_456), Scalar::DateTime(45293.5), Scalar::Integer(7), Scalar::Decimal(1.5), Scalar::Blank] {
        let json = serde_json::to_value(&value).expect("serialize");
        let back: Scalar = serde_json::from_value(json.clone()).expect("deserialize");
        assert_eq!(back, value, "round trip through {json}");
    }
}

#[test]
fn scalar_keys_sort_numerically() {
    let mut keys: Vec<gridcraft_dax::ScalarKey> =
        [-2.5, -1.0, 0.0, 1.0, 2.5].into_iter().map(|value| gridcraft_dax::ScalarKey::from(&Scalar::Decimal(value))).collect();
    keys.sort();
    let back: Vec<f64> = keys.iter().map(|key| key.to_scalar().to_number().unwrap_or_default()).collect();
    assert_eq!(back, vec![-2.5, -1.0, 0.0, 1.0, 2.5]);
    assert_eq!(gridcraft_dax::ScalarKey::from(&Scalar::Decimal(-0.0)), gridcraft_dax::ScalarKey::from(&Scalar::Decimal(0.0)));
}

#[test]
fn pivot_cross_puts_column_groups_in_columns() {
    let model = model();
    let rows = gridcraft_dax::pivot_fields(&model, &["Sales[Region]".into()]).expect("rows");
    let columns = gridcraft_dax::pivot_fields(&model, &["Sales[Flag]".into()]).expect("columns");
    let table = gridcraft_dax::pivot_cross(&model, "Total Sales", &rows, &columns).expect("pivot");
    assert_eq!(table.columns.len(), 3);
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.rows[0][0], Scalar::String("East".into()));
    // FALSE sorts before TRUE; East has TRUE rows only (10 + 30).
    assert_eq!(table.rows[0][1], Scalar::Blank);
    assert_eq!(table.rows[0][2], Scalar::Decimal(40.0));
}

#[test]
fn pivot_validates_fields_even_for_an_empty_measure_table() {
    let mut model = DataModel {
        tables: vec![
            ModelTable { name: "Empty".into(), columns: vec![ModelColumn { name: "Key".into(), data_type: Some("String".into()) }], rows: vec![] },
            ModelTable { name: "Sales".into(), columns: vec![ModelColumn { name: "Region".into(), data_type: Some("String".into()) }], rows: vec![] },
        ],
        relationships: vec![],
        measures: vec![Measure {
            name: "Empty Rows".into(),
            formula: "COUNTROWS(Empty)".into(),
            table: Some("Empty".into()),
            format: None,
            expr: None,
        }],
    };
    model.parse_formulas().expect("model parses");

    let foreign = gridcraft_dax::pivot_fields(&model, &["Sales[Region]".into()]).expect("field");
    let error = gridcraft_dax::pivot(&model, "Empty Rows", &foreign).expect_err("a field from another table is rejected");
    assert!(error.to_string().contains("must belong to the measure table"), "{error}");

    let own = gridcraft_dax::pivot_fields(&model, &["Empty[Key]".into()]).expect("field");
    let table = gridcraft_dax::pivot(&model, "Empty Rows", &own).expect("an empty grouping still renders");
    assert!(table.rows.is_empty());
    assert_eq!(table.columns.len(), 2, "the row field and the measure header");
}

#[test]
fn text_is_not_compared_with_numbers() {
    // DAX refuses to compare text with a number, so `=` answers FALSE instead of coercing "3".
    assert_eq!(eval("\"3\" = 3"), Scalar::Boolean(false));
    // The negation of an incomparable pair is TRUE: two contradictory comparisons cannot both be
    // FALSE, and the evaluator maps "no ordering" to inequality.
    assert_eq!(eval("\"3\" <> 3"), Scalar::Boolean(true));
    assert_eq!(eval("\"3\" < 3"), Scalar::Boolean(false));
    assert_eq!(eval("\"3\" = \"3\""), Scalar::Boolean(true));
    // `IN` is DAX equality rather than representation equality: numbers compare by value across
    // variants and text ignores case, while BLANK still matches only BLANK.
    assert_eq!(eval("2 IN {2.0}"), Scalar::Boolean(true));
    assert_eq!(eval("\"a\" IN {\"A\"}"), Scalar::Boolean(true));
    assert_eq!(eval("BLANK() IN {BLANK()}"), Scalar::Boolean(true));
    assert_eq!(eval("1 IN {2.0, 3.0}"), Scalar::Boolean(false));
    // A Boolean is never equal to a number, but a logical ranks above every number (the order
    // `total_order` sorts by): `=` is FALSE, `<>` is TRUE and the ordering operators follow.
    assert_eq!(eval("TRUE() = 1"), Scalar::Boolean(false));
    assert_eq!(eval("1 = TRUE()"), Scalar::Boolean(false));
    assert_eq!(eval("TRUE() <> 1"), Scalar::Boolean(true));
    assert_eq!(eval("TRUE() < 1"), Scalar::Boolean(false));
    assert_eq!(eval("TRUE() > 1"), Scalar::Boolean(true));
    assert_eq!(eval("TRUE() >= 1"), Scalar::Boolean(true));
    assert_eq!(eval("TRUE() <= 1"), Scalar::Boolean(false));
    assert_eq!(eval("FALSE() > 5"), Scalar::Boolean(true));
    assert_eq!(eval("5 < FALSE()"), Scalar::Boolean(true));
    assert_eq!(eval("TRUE() IN { 1 }"), Scalar::Boolean(false));
    assert_eq!(eval("BLANK() = FALSE()"), Scalar::Boolean(true));
    // `MAX`/`MIN` order a logical above a number instead of coercing: TRUE is not 1.
    assert_eq!(eval("MAX(TRUE(), 5)"), Scalar::Boolean(true));
    assert_eq!(eval("MIN(TRUE(), 5)"), Scalar::Integer(5));
}

#[test]
fn distinct_count_folds_text_case() {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Labels".into(),
            columns: vec![ModelColumn { name: "Name".into(), data_type: Some("String".into()) }],
            rows: vec![vec![Scalar::String("A".into())], vec![Scalar::String("a".into())], vec![Scalar::String("B".into())], vec![Scalar::Blank]],
        }],
        ..DataModel::default()
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let evaluate = |src: &str| {
        let bound = Binder::new(&model).bind_expression(&parse_expression(src).expect("parse")).expect("bind");
        evaluator.evaluate(&bound).expect("evaluate")
    };
    // The model collation is case-insensitive: A/a are one value, and BLANK counts as one more.
    assert_eq!(evaluate("DISTINCTCOUNT(Labels[Name])"), Scalar::Integer(3));
    // A filter set from that key matches every spelling, so COUNTROWS agrees with the count.
    let mut filters = FilterContext::default();
    filters.set(0, 0, [gridcraft_dax::ScalarKey::String("A".into())]);
    let bound = Binder::new(&model).bind_expression(&parse_expression("COUNTROWS(Labels)").expect("parse")).expect("bind");
    assert_eq!(evaluator.evaluate_with(&bound, filters).expect("filtered count"), Scalar::Integer(2));
    // VALUES reports the same distinct set, keeping the first spelling it saw.
    let bound = Binder::new(&model).bind_expression(&parse_expression("VALUES(Labels[Name])").expect("parse")).expect("bind");
    let table = evaluator.evaluate_table(&bound).expect("values");
    assert_eq!(table.rows, vec![vec![Scalar::String("A".into())], vec![Scalar::String("B".into())], vec![Scalar::Blank]]);
}

#[test]
fn an_incoming_many_to_one_filter_excludes_the_virtual_blank_row() {
    for ragged in [false, true] {
        let mut bridge_columns = vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }];
        if ragged {
            bridge_columns.push(ModelColumn { name: "Extra".into(), data_type: Some("Int64".into()) });
        }
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "Fact".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(99)]],
                },
                ModelTable {
                    name: "Dim".into(),
                    columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
                ModelTable { name: "Bridge".into(), columns: bridge_columns, rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(99)]] },
            ],
            relationships: vec![
                Relationship {
                    from_table: "Fact".into(),
                    from_column: "K".into(),
                    to_table: "Dim".into(),
                    to_column: "K".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "Bridge".into(),
                    from_column: "K".into(),
                    to_table: "Dim".into(),
                    to_column: "K".into(),
                    bidirectional: true,
                    inactive: false,
                },
            ],
            measures: vec![Measure {
                name: "Fact Rows".into(),
                formula: "COUNTROWS(Fact)".into(),
                table: Some("Fact".into()),
                format: None,
                expr: None,
            }],
        };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let bound = Binder::new(&model).bind_expression(&parse_expression("[Fact Rows]").expect("parse")).expect("bind");
        let mut filters = FilterContext::default();
        filters.set(2, 0, [gridcraft_dax::ScalarKey::Integer(1)]);
        assert_eq!(
            evaluator.evaluate_with(&bound, filters).expect("evaluate"),
            Scalar::Integer(1),
            "Bridge[K]=1 must exclude the virtual Dim row and its orphan Fact key (ragged={ragged})"
        );
        let mut orphan_filter = FilterContext::default();
        orphan_filter.set(2, 0, [gridcraft_dax::ScalarKey::Integer(99)]);
        assert_eq!(
            evaluator.evaluate_with(&bound, orphan_filter).expect("evaluate"),
            Scalar::Integer(1),
            "Bridge[K]=99 is absent from Dim, so it selects the virtual Dim row and keeps Fact[99] (ragged={ragged})"
        );
        if ragged {
            assert!(evaluator.storage_stats().row_scan_fallbacks > 0, "{:?}", evaluator.storage_stats());
        }
    }
}

#[test]
fn a_long_filter_chain_evaluates_each_downstream_table_once() {
    for ragged in [false, true] {
        let tables: Vec<ModelTable> = (0..=24)
            .map(|index| {
                let mut columns = vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }];
                if ragged && index == 0 {
                    columns.push(ModelColumn { name: "Extra".into(), data_type: Some("Int64".into()) });
                }
                ModelTable { name: format!("T{index}"), columns, rows: vec![vec![Scalar::Integer(1)]] }
            })
            .collect();
        let relationships = (0..24)
            .map(|index| Relationship {
                from_table: format!("T{index}"),
                from_column: "K".into(),
                to_table: format!("T{}", index + 1),
                to_column: "K".into(),
                bidirectional: false,
                inactive: false,
            })
            .collect();
        let mut model = DataModel { tables, relationships, measures: Vec::new() };
        model.parse_formulas().expect("model parses");
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("CALCULATE(COUNTROWS(T0), TREATAS({BLANK()}, T24[K]))").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        assert_eq!(evaluator.evaluate(&bound).expect("evaluate"), Scalar::Blank, "the empty filtered chain keeps COUNTROWS blank (ragged={ragged})");
        if ragged {
            assert!(evaluator.storage_stats().row_scan_fallbacks > 0, "{:?}", evaluator.storage_stats());
        }
    }
}

#[test]
fn a_blank_dimension_member_keeps_orphan_fact_rows() {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Product".into(), data_type: Some("String".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(10), Scalar::String("A".into())],
                    // No Products row: an orphan key belongs to Products' BLANK member.
                    vec![Scalar::Integer(20), Scalar::String("Orphan".into())],
                ],
            },
            ModelTable {
                name: "Products".into(),
                columns: vec![ModelColumn { name: "Product".into(), data_type: Some("String".into()) }],
                rows: vec![vec![Scalar::String("A".into())]],
            },
        ],
        relationships: vec![Relationship {
            from_table: "Sales".into(),
            from_column: "Product".into(),
            to_table: "Products".into(),
            to_column: "Product".into(),
            bidirectional: false,
            inactive: false,
        }],
        measures: vec![Measure { name: "Total".into(), formula: "SUM(Sales[Amount])".into(), table: Some("Sales".into()), format: None, expr: None }],
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let bound = Binder::new(&model).bind_expression(&parse_expression("[Total]").expect("parse")).expect("bind");

    // A filter on Products' BLANK member selects its virtual all-BLANK row, which carries the
    // orphan fact row whose key does not join (20).
    let mut filters = FilterContext::default();
    filters.set(1, 0, [gridcraft_dax::ScalarKey::Blank]);
    assert_eq!(evaluator.evaluate_with(&bound, filters).expect("blank member"), Scalar::Decimal(20.0));

    // A concrete member still sees only its own rows: the orphan stays out of `"A"`.
    let mut filters = FilterContext::default();
    filters.set(1, 0, [gridcraft_dax::ScalarKey::String("A".into())]);
    assert_eq!(evaluator.evaluate_with(&bound, filters).expect("matched member"), Scalar::Decimal(10.0));
}

/// A fact keyed by text onto a one-side dimension, optionally with a ragged table that disables
/// the faithful storage substrate so the evaluator answers through the row scan.
fn keyed_text_model(ragged: bool) -> DataModel {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Fact".into(),
                columns: vec![
                    ModelColumn { name: "Key".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "V".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::String("east".into()), Scalar::Integer(1)]],
            },
            ModelTable {
                name: "Dim".into(),
                columns: vec![
                    ModelColumn { name: "Key".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::String("East".into()), Scalar::Integer(10)]],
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
    if ragged {
        // A ragged row disables the faithful substrate, so relationship lookups use the row scan.
        model.tables.push(ModelTable {
            name: "Ragged".into(),
            columns: vec![
                ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
            ],
            rows: vec![vec![Scalar::Integer(1)]],
        });
    }
    model.parse_formulas().expect("model parses");
    model
}

fn eval_keyed(ragged: bool, src: &str) -> Scalar {
    let model = keyed_text_model(ragged);
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression(src).expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    evaluator.evaluate(&bound).expect("evaluate")
}

#[test]
fn related_matches_text_keys_on_the_index_and_scan_paths() {
    // The fact key `"east"` and the dimension key `"East"` are one value under the model
    // collation, whichever path answers the lookup.
    for ragged in [false, true] {
        assert_eq!(eval_keyed(ragged, "SUMX(Fact, RELATED(Dim[Amount]))"), Scalar::Decimal(10.0), "ragged={ragged}");
    }
}

#[test]
fn relatedtable_matches_text_keys_on_the_index_and_scan_paths() {
    for ragged in [false, true] {
        assert_eq!(eval_keyed(ragged, "SUMX(Dim, COUNTROWS(RELATEDTABLE(Fact)))"), Scalar::Decimal(1.0), "ragged={ragged}");
    }
}

#[test]
fn related_returns_blank_for_an_orphan_key() {
    let mut model = keyed_text_model(false);
    model.tables[0].rows = vec![vec![Scalar::String("missing".into()), Scalar::Integer(1)]];
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("ADDCOLUMNS(Fact, \"R\", RELATED(Dim[Amount]))").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let table = evaluator.evaluate_table(&bound).expect("evaluate");
    let index = table.column_index("R").expect("R column");
    assert_eq!(table.rows[0][index], Scalar::Blank);
}

#[test]
fn related_reads_the_dimension_row_even_when_a_filter_excludes_it() {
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
                    ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2), Scalar::Integer(20)]],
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
    let evaluator = Evaluator::new(&model).expect("evaluator");
    // `CROSSFILTER(..., NONE)` keeps the fact row visible while the dimension filter excludes its
    // matching row; `RELATED` still reads that row for the fact key.
    let src = "CALCULATE(SUMX(Fact, RELATED(Dim[Amount])), Dim[Key] = 1, CROSSFILTER(Dim[Key], Fact[Key], NONE))";
    let expr = parse_expression(src).expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert_eq!(evaluator.evaluate(&bound).expect("evaluate"), Scalar::Decimal(20.0));
}

#[test]
fn selectedvalue_uses_the_visible_distinct_value() {
    // Two visible regions: the alternate is returned.
    assert_eq!(eval("SELECTEDVALUE(Sales[Region], \"many\")"), Scalar::String("many".into()));
    // A filter on another column can still leave a single visible region.
    assert_eq!(eval("CALCULATE(SELECTEDVALUE(Sales[Region], \"many\"), Sales[Flag] = TRUE)"), Scalar::String("East".into()));
    // A direct singleton filter resolves without a row frame.
    assert_eq!(eval("CALCULATE(SELECTEDVALUE(Sales[Region], \"none\"), Sales[Region] = \"West\")"), Scalar::String("West".into()));
    // No visible rows: the alternate, not a stale scalar.
    assert_eq!(eval("CALCULATE(SELECTEDVALUE(Sales[Region], \"none\"), Sales[Region] = \"North\")"), Scalar::String("none".into()));
}

#[test]
fn removefilters_with_no_arguments_clears_the_filter_context() {
    // The outer filter selects two of the three rows; the zero-argument modifier in the inner
    // CALCULATE must clear it, so COUNTROWS sees every row.
    assert_eq!(eval("CALCULATE(CALCULATE(COUNTROWS(Sales), REMOVEFILTERS()), Sales[Region] = \"East\")"), Scalar::Integer(3));
}

#[test]
fn integer_arithmetic_is_exact_above_the_f64_limit() {
    // 2^53 + 1 is not representable in `f64`; the checked integer path must not round it.
    assert_eq!(eval("9007199254740993 + 1"), Scalar::Integer(9_007_199_254_740_994));
    assert_eq!(eval("9007199254740993 - 1"), Scalar::Integer(9_007_199_254_740_992));
    assert_eq!(eval("9007199254740993 * 2"), Scalar::Integer(18_014_398_509_481_986));
}

#[test]
fn a_failing_projection_restores_the_row_context() {
    // ADDCOLUMNS pushes the inner table's row frame; the fallback must read the outer row, or the
    // leaked frame turns the current SUMX row into a one-row filter.
    assert_eq!(eval("SUMX(Sales, IFERROR(COUNTROWS(ADDCOLUMNS(Sales, \"X\", ERROR(\"x\"))), Sales[Quantity]))"), Scalar::Decimal(9.0));
    // TOPN's sort-key frame is popped before the error propagates, so the fallback sees all rows.
    assert_eq!(eval("IFERROR(COUNTROWS(TOPN(1, Sales, ERROR(\"x\"))), CALCULATE(COUNTROWS(Sales)))"), Scalar::Integer(3));
}

#[test]
fn a_failing_initializer_does_not_leak_variable_slots() {
    // The first branch binds A before ERROR leaves its second initializer; the fallback's C must
    // not read A from slot 0.
    assert_eq!(eval("IFERROR(VAR A = 1 VAR B = ERROR(\"x\") RETURN B, VAR C = 9 RETURN C)"), Scalar::Integer(9));
}

#[test]
fn crossjoin_folds_every_input() {
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("CROSSJOIN(ROW(\"A\", 1), ROW(\"B\", 1), ROW(\"C\", 1), ROW(\"D\", 2))").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let table = evaluator.evaluate_table(&bound).expect("evaluate");
    assert_eq!(table.columns.len(), 4, "every input contributes its columns");
    assert_eq!(table.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), ["A", "B", "C", "D"]);
    // Every input holds one row, so the folded product is one row; the fold is visible in the
    // column order, which concatenates each input in turn.
    assert_eq!(table.rows.len(), 1, "the per-step products multiply to one row");
    let second = parse_expression("CROSSJOIN(ROW(\"A\", 1), ROW(\"B\", 2), ROW(\"C\", 3))").expect("parse");
    let bound = Binder::new(&model).bind_expression(&second).expect("bind");
    let table = evaluator.evaluate_table(&bound).expect("evaluate");
    assert_eq!(table.rows.len(), 1, "each single-row input still multiplies");
    assert_eq!(table.rows[0], vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(3)], "values keep their input order");
}

#[test]
fn crossjoin_builds_a_product_above_one_million_rows() {
    // 2,000 x 600 = 1.2 million rows of two integers: well inside the byte budget, so the
    // product is built instead of failing on a row ceiling.
    assert_eq!(
        eval(
            "COUNTROWS(CROSSJOIN(SELECTCOLUMNS(GENERATESERIES(1, 2000), \"A\", [Value]), \
             SELECTCOLUMNS(GENERATESERIES(1, 600), \"B\", [Value])))"
        ),
        Scalar::Integer(1_200_000)
    );
}

#[test]
fn relatedtable_without_a_row_frame_reads_the_current_filter_context() {
    assert_eq!(eval("COUNTROWS(RELATEDTABLE(Sales))"), Scalar::Integer(3));
    assert_eq!(eval("CALCULATE(COUNTROWS(RELATEDTABLE(Sales)), Sales[Region] = \"East\")"), Scalar::Integer(2));
}

#[test]
fn treatas_as_a_table_keeps_target_values_and_lineage() {
    // A value the target column never holds filters nothing, so the returned table has no rows,
    // and COUNTROWS of an empty table is BLANK (the same rule the direct table path applies).
    assert_eq!(eval("COUNTROWS(TREATAS({\"Missing\"}, Sales[Region]))"), Scalar::Blank);
    // 40 never occurs in Sales[Amount], so only the 10 and 20 rows survive the mapping; the
    // lookup runs on the target column index, so Amount (column 1) matches even though the
    // argument sits at position 0 of the target list.
    assert_eq!(eval("COUNTROWS(TREATAS({\"East\"}, Sales[Region]))"), Scalar::Integer(1));
    // A consumer of the table-valued result resolves its lineage as a CALCULATE table filter:
    // without that lineage the call has no source table.
    // The model has two East rows: a consumer of the table-valued result resolves its lineage as
    // a CALCULATE table filter instead of failing with "no source table".
    assert_eq!(eval("CALCULATE(COUNTROWS(Sales), FILTER(TREATAS({\"East\"}, Sales[Region]), TRUE()))"), Scalar::Integer(2));
    assert_eq!(eval("COUNTROWS(TREATAS({10.0, 20.0, 40.0}, Sales[Amount]))"), Scalar::Integer(2));
    // Two targets on one table, both non-leading columns: only the (Amount, Quantity) pairs the
    // table actually holds survive, so the cross-pair (10, 3) drops out even though each half of
    // it exists somewhere, and the surviving row is the constructor's (20, 3) under the target
    // columns' names.
    let mapped = eval_table("TREATAS(UNION(ROW(\"A\", 10, \"B\", 3), ROW(\"A\", 20, \"B\", 3)), Sales[Amount], Sales[Quantity])");
    assert_eq!(mapped.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), ["Amount", "Quantity"]);
    assert_eq!(mapped.rows, vec![vec![Scalar::Integer(20), Scalar::Integer(3)]]);
}

#[test]
fn search_interprets_wildcards_and_escapes() {
    assert_eq!(eval("SEARCH(\"cell*s100\", \"GridCraft Cell S100 Blue\", 1, BLANK())"), Scalar::Integer(11));
    assert_eq!(eval("SEARCH(\"S?00\", \"Cell S100\")"), Scalar::Integer(6));
    // `FIND` stays literal; `~*` in `SEARCH` matches a literal asterisk.
    assert_eq!(eval("FIND(\"*\", \"a*b\")"), Scalar::Integer(2));
    assert_eq!(eval("SEARCH(\"~*\", \"a*b\")"), Scalar::Integer(2));
    assert_eq!(eval("SEARCH(\"x*\", \"abc\", 1, -1)"), Scalar::Integer(-1));
}

#[test]
fn min_and_max_answer_the_text_extremum_of_a_text_column() {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Products".into(),
            columns: vec![ModelColumn { name: "Color".into(), data_type: Some("String".into()) }],
            rows: vec![
                vec![Scalar::String("Red".into())],
                vec![Scalar::String("blue".into())],
                vec![Scalar::String("Green".into())],
                vec![Scalar::Blank],
            ],
        }],
        ..DataModel::default()
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let evaluate = |src: &str| {
        let bound = Binder::new(&model).bind_expression(&parse_expression(src).expect("parse")).expect("bind");
        evaluator.evaluate(&bound).expect("evaluate")
    };
    // Text compares alphabetically and case-insensitively; BLANK is not an observation.
    assert_eq!(evaluate("MIN(Products[Color])"), Scalar::String("blue".into()));
    assert_eq!(evaluate("MAX(Products[Color])"), Scalar::String("Red".into()));
}

#[test]
fn a_singleton_column_value_comes_from_the_visible_column() {
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let evaluate = |src: &str, filters: FilterContext| {
        let bound = Binder::new(&model).bind_expression(&parse_expression(src).expect("parse")).expect("bind");
        evaluator.evaluate_with(&bound, filters)
    };
    // A filter that names a value the column does not hold must not become the column's value.
    let mut filters = FilterContext::default();
    filters.set(1, 0, [gridcraft_dax::ScalarKey::String("missing".into())]);
    assert_eq!(evaluate("SELECTEDVALUE(Date[Date])", filters).expect("selected"), Scalar::Blank);
    // Two spellings of one value are one value under the `VALUES` collation, so it is a singleton.
    let mut filters = FilterContext::default();
    filters.set(0, 0, [gridcraft_dax::ScalarKey::String("East".into()), gridcraft_dax::ScalarKey::String("east".into())]);
    assert_eq!(evaluate("SELECTEDVALUE(Sales[Region])", filters).expect("selected"), Scalar::String("East".into()));
}

#[test]
fn selectedvalue_searches_outer_frames_for_a_derived_column() {
    assert_eq!(eval("SUMX(ROW(\"OrderKey\", 99), SUMX(ROW(\"X\", 1), SELECTEDVALUE([OrderKey], -1)))"), Scalar::Decimal(99.0));
}

#[test]
fn nested_addcolumns_keeps_derived_column_origins() {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Items".into(),
            columns: vec![
                ModelColumn { name: "Item".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Rank".into(), data_type: Some("Int64".into()) },
            ],
            rows: vec![vec![Scalar::String("A".into()), Scalar::Integer(1)], vec![Scalar::String("B".into()), Scalar::Integer(2)]],
        }],
        relationships: Vec::new(),
        measures: Vec::new(),
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("ADDCOLUMNS(ADDCOLUMNS(ALL(Items[Item]), \"Rank\", 99), \"Pick\", SELECTEDVALUE([Rank], -1))").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let table = evaluator.evaluate_table(&bound).expect("evaluate");
    let pick = table.column_index("Pick").expect("Pick column");
    assert!(table.rows.iter().all(|row| row[pick] == Scalar::Integer(99)), "{:?}", table.rows);
}
