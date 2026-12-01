//! Core evaluator tests over an in-memory model.

use gridcraft_dax::model::{DataModel, Measure, ModelColumn, ModelTable, Relationship};
use gridcraft_dax::value::{Scalar, TableValue};
use gridcraft_dax::{Binder, Evaluator, FilterContext, parse_expression};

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

fn eval_error(src: &str) -> String {
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression(src).expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    evaluator.evaluate(&bound).expect_err("the expression must fail").to_string()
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
fn month_shifts_outside_excel_years_error_instead_of_wrapping() {
    // `Months` reaches the shift as an `i64` cut from an `f64`, so it saturates at `i64::MAX`.
    // The month total must stay in a wider integer: wrapping it would land back inside Excel's
    // year range and silently return a different date. A shift that leaves the calendar is an
    // error, not the input date echoed back.
    for extreme in ["9223372036854775807", "-9223372036854775807"] {
        for function in ["EOMONTH", "EDATE"] {
            let error = eval_error(&format!("{function}(DATE(2024, 1, 15), {extreme})"));
            assert!(error.contains("outside the dates Excel can represent"), "{function} with {extreme}: {error}");
        }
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
fn iterators_resolve_rows_of_filtered_tables() {
    // The frame must carry the row values, not the position in the filtered table.
    assert_eq!(eval("SUMX(FILTER(Sales, Sales[Region] = \"West\"), Sales[Amount])"), Scalar::Decimal(20.0));
    // Context transition inside an iterator over a filtered table.
    assert_eq!(eval("SUMX(FILTER(Sales, Sales[Amount] > 10), [Total Sales])"), Scalar::Decimal(50.0));
}

#[test]
fn pathitem_is_blank_below_one_and_honors_the_result_type() {
    // Positions are 1-based: below 1, blank or past the end is BLANK, never the first item.
    assert_eq!(eval("PATHITEM(\"123|456\", 0)"), Scalar::Blank);
    assert_eq!(eval("PATHITEM(\"123|456\", -1)"), Scalar::Blank);
    assert_eq!(eval("PATHITEM(\"123|456\", 3)"), Scalar::Blank);
    assert_eq!(eval("PATHITEM(\"123|456\", 1)"), Scalar::String("123".into()));
    assert_eq!(eval("PATHITEM(\"123|456\", 2)"), Scalar::String("456".into()));
    // The optional third argument picks TEXT (0, the default) or INTEGER (1), by keyword or number.
    assert_eq!(eval("PATHITEM(\"123|456\", 2, TEXT)"), Scalar::String("456".into()));
    assert_eq!(eval("PATHITEM(\"123|456\", 2, INTEGER)"), Scalar::Integer(456));
    assert_eq!(eval("PATHITEM(\"123|456\", 2, 0)"), Scalar::String("456".into()));
    assert_eq!(eval("PATHITEM(\"123|456\", 2, 1)"), Scalar::Integer(456));
    // Excel asks for an integer and refuses a value that is not one.
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let evaluate = |src: &str| {
        let expr = parse_expression(src).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        evaluator.evaluate(&bound)
    };
    assert!(evaluate("PATHITEM(\"abc|456\", 1, INTEGER)").is_err(), "text is not an integer");
    assert!(evaluate("PATHITEM(\"123|456\", 2, 5)").is_err(), "5 is no result type");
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
    // Once an outer modifier has activated the relationship, an inner CROSSFILTER may redirect
    // its flow: the check reads the current flow, not the model's `inactive` flag.
    assert_eq!(
        evaluate("CALCULATE([Total], USERELATIONSHIP(Sales[ShipDate], Date[Date]), CROSSFILTER(Sales[ShipDate], Date[Date], BOTH))"),
        Scalar::Decimal(30.0)
    );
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
fn related_and_relatedtable_follow_the_userelationship_activation() {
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
                    vec![Scalar::Integer(10), Scalar::DateTime(45292.0), Scalar::DateTime(45292.0)],
                    vec![Scalar::Integer(20), Scalar::DateTime(45292.0), Scalar::DateTime(45293.0)],
                    vec![Scalar::Integer(30), Scalar::DateTime(45293.0), Scalar::DateTime(45293.0)],
                ],
            },
            ModelTable {
                name: "Move".into(),
                columns: vec![ModelColumn { name: "Date".into(), data_type: Some("DateTime".into()) }],
                rows: vec![vec![Scalar::DateTime(45292.0)], vec![Scalar::DateTime(45293.0)]],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "Sales".into(),
                from_column: "OrderDate".into(),
                to_table: "Move".into(),
                to_column: "Date".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "Sales".into(),
                from_column: "ShipDate".into(),
                to_table: "Move".into(),
                to_column: "Date".into(),
                bidirectional: false,
                inactive: true,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let evaluate = |src: &str| {
        let expr = parse_expression(src).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        evaluator.evaluate(&bound).expect("evaluate")
    };
    // Jan 2 sees one ordered sale but two shipped ones; Jan 1 sees two ordered and one shipped, so
    // a lookup that reads the stored flag cannot answer like the override.
    let shipped_on_jan2 = "SUMX('Move', IF('Move'[Date] = DATE(2024,1,2), COUNTROWS(RELATEDTABLE(Sales)), 0))";
    assert_eq!(evaluate(shipped_on_jan2), Scalar::Decimal(1.0));
    assert_eq!(evaluate(&format!("CALCULATE({shipped_on_jan2}, USERELATIONSHIP(Sales[ShipDate], 'Move'[Date]))")), Scalar::Decimal(2.0));
    // RELATED reads the same flow from a Sales row.
    let ordered_on_jan1 = "SUMX(Sales, IF(RELATED('Move'[Date]) = DATE(2024,1,1), 1, 0))";
    assert_eq!(evaluate(ordered_on_jan1), Scalar::Decimal(2.0));
    assert_eq!(evaluate(&format!("CALCULATE({ordered_on_jan1}, USERELATIONSHIP(Sales[ShipDate], 'Move'[Date]))")), Scalar::Decimal(1.0));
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
    // A Boolean never compares with a number: `TRUE() = 1` is FALSE, `<>` is TRUE, and
    // ordering answers FALSE — the same incomparable-pair rule text-with-number follows.
    assert_eq!(eval("TRUE() = 1"), Scalar::Boolean(false));
    assert_eq!(eval("1 = TRUE()"), Scalar::Boolean(false));
    assert_eq!(eval("TRUE() <> 1"), Scalar::Boolean(true));
    assert_eq!(eval("TRUE() < 1"), Scalar::Boolean(false));
    assert_eq!(eval("TRUE() IN { 1 }"), Scalar::Boolean(false));
    assert_eq!(eval("BLANK() = FALSE()"), Scalar::Boolean(true));
    // `MAX`/`MIN` report the incomparable pair instead of coercing: TRUE is not 1.
    let bound = Binder::new(&model()).bind_expression(&parse_expression("MAX(TRUE(), 5)").expect("parse")).expect("bind");
    let error = Evaluator::new(&model()).expect("evaluator").evaluate(&bound).expect_err("MAX cannot compare a Boolean with a number");
    assert!(error.message.contains("cannot compare"), "{error:?}");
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
fn a_blank_dimension_member_drops_orphan_fact_rows() {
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

    // A filter on Products' BLANK member keeps no orphan fact rows: an orphan key does not join,
    // so `SUM` over the empty set is BLANK (the model's inner-join semantics).
    let mut filters = FilterContext::default();
    filters.set(1, 0, [gridcraft_dax::ScalarKey::Blank]);
    assert_eq!(evaluator.evaluate_with(&bound, filters).expect("blank member"), Scalar::Blank);

    // A concrete member still sees only its own rows: the orphan stays out of `"A"`.
    let mut filters = FilterContext::default();
    filters.set(1, 0, [gridcraft_dax::ScalarKey::String("A".into())]);
    assert_eq!(evaluator.evaluate_with(&bound, filters).expect("matched member"), Scalar::Decimal(10.0));
}

#[test]
fn in_filters_compare_like_equality_operators() {
    // `IN` is `=` membership: text ignores case, so a lower-case member keeps the East rows.
    assert_eq!(eval("CALCULATE([Total Sales], Sales[Region] IN {\"east\"})"), Scalar::Decimal(40.0));
    assert_eq!(eval("CALCULATE([Total Sales], Sales[Region] IN {\"EAST\", \"nowhere\"})"), Scalar::Decimal(40.0));
}

#[test]
fn removefilters_without_arguments_clears_every_filter() {
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("CALCULATE([Total Sales], REMOVEFILTERS())").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let mut filters = FilterContext::default();
    filters.set(0, 0, [gridcraft_dax::ScalarKey::String("West".into())]);
    assert_eq!(evaluator.evaluate_with(&bound, filters).expect("evaluate"), Scalar::Decimal(60.0));
}

#[test]
fn whole_number_arithmetic_is_exact_and_saturating_free() {
    let mut model = model();
    model.tables.push(ModelTable {
        name: "Numbers".into(),
        columns: vec![ModelColumn { name: "N".into(), data_type: Some("Int64".into()) }],
        rows: vec![vec![Scalar::Integer(9_007_199_254_740_993)], vec![Scalar::Integer(i64::MIN)]],
    });
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let evaluate = |src: &str| {
        let expr = parse_expression(src).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        evaluator.evaluate(&bound)
    };
    // 2^53 + 1 survives: an f64 intermediate would round it to 2^53 and then to 2^53 again.
    assert!(evaluate("FILTER(Numbers, Numbers[N] > 0)").is_ok());
    assert_eq!(evaluate("MAXX(FILTER(Numbers, Numbers[N] > 0), Numbers[N]) + 1"), Ok(Scalar::Integer(9_007_199_254_740_994)));
    // The columnar MAX reads the same exact value the row path would.
    assert_eq!(evaluate("CALCULATE(MAX(Numbers[N]), Numbers[N] > 0)"), Ok(Scalar::Integer(9_007_199_254_740_993)));
    // Negating i64::MIN has no representable result: an error, not an overflow panic.
    assert!(evaluate("-CALCULATE(MIN(Numbers[N]), Numbers[N] < 0)").is_err());
}

#[test]
fn a_table_constructor_holds_tuple_rows() {
    let table = eval_table("{ (1, 2), (3, 4) }");
    assert_eq!(table.columns.len(), 2);
    assert_eq!(table.rows, vec![vec![Scalar::Integer(1), Scalar::Integer(2)], vec![Scalar::Integer(3), Scalar::Integer(4)]]);
    // Rows of different widths are refused instead of being read as one column.
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("{ (1, 2), 3 }").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert!(evaluator.evaluate_table(&bound).is_err());
}

#[test]
fn values_of_a_table_keeps_duplicate_rows() {
    let mut model = model();
    model.tables.push(ModelTable {
        name: "Dup".into(),
        columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
        rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
    });
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let evaluate = |src: &str| {
        let expr = parse_expression(src).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        evaluator.evaluate(&bound).expect("evaluate")
    };
    // VALUES(table) is the table (duplicates included); DISTINCT is the one that removes them.
    assert_eq!(evaluate("COUNTROWS(VALUES(Dup))"), Scalar::Integer(3));
    assert_eq!(evaluate("COUNTROWS(DISTINCT(Dup))"), Scalar::Integer(2));
}

#[test]
fn a_failed_iterator_row_does_not_leak_its_frame() {
    // IFERROR swallows the failure. A leaked row frame would then turn the measure into a context
    // transition on one row (its amount) instead of the whole table.
    // COUNTROWS evaluates its argument as a table, so the ADDCOLUMNS/TOPN branches really run.
    assert_eq!(eval("IFERROR(COUNTROWS(ADDCOLUMNS(Sales, \"x\", ERROR(\"boom\"))), 0) + [Total Sales]"), Scalar::Decimal(60.0));
    assert_eq!(eval("IFERROR(COUNTROWS(TOPN(1, Sales, ERROR(\"boom\"))), 0) + [Total Sales]"), Scalar::Decimal(60.0));
}

#[test]
fn add_columns_refuses_a_column_name_the_table_already_has() {
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let evaluate = |src: &str| {
        let expr = parse_expression(src).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        evaluator.evaluate_table(&bound)
    };
    // A shadowing name would make the row frame resolve the model column to the computed value.
    assert!(evaluate("ADDCOLUMNS(Sales, \"Amount\", 1)").is_err());
    assert!(evaluate("ADDCOLUMNS(Sales, \"Twice\", Sales[Amount] * 2)").is_ok());
    // SELECTCOLUMNS projects new columns and loses the lineage, so a model column's name is fine
    // there; the projected names still have to be unique.
    assert!(evaluate("SELECTCOLUMNS(Sales, \"Amount\", 1)").is_ok());
    assert!(evaluate("SELECTCOLUMNS(Sales, \"A\", 1, \"a\", 2)").is_err());
}

#[test]
fn selectedvalue_uses_the_visible_distinct_values() {
    let mut model = model();
    model.tables[0].rows.push(vec![Scalar::Blank, Scalar::Integer(0), Scalar::Integer(0), Scalar::Boolean(false)]);
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let run = |src: &str, filters: FilterContext| {
        let expr = parse_expression(src).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        evaluator.evaluate_with(&bound, filters).expect("evaluate")
    };
    let one = |value: &str| {
        let mut filters = FilterContext::default();
        filters.set(0, 0, [gridcraft_dax::ScalarKey::String(value.into())]);
        filters
    };
    // One visible value (BLANK included) is the selection; several or none take the alternative.
    assert_eq!(run("SELECTEDVALUE(Sales[Region])", one("East")), Scalar::String("East".into()));
    let mut blank = FilterContext::default();
    blank.set(0, 0, [gridcraft_dax::ScalarKey::from(&Scalar::Blank)]);
    assert_eq!(run("SELECTEDVALUE(Sales[Region], \"alt\")", blank), Scalar::Blank, "a selected BLANK is the selection");
    assert_eq!(run("SELECTEDVALUE(Sales[Region], \"many\")", FilterContext::default()), Scalar::String("many".into()));
    assert_eq!(run("SELECTEDVALUE(Sales[Region])", FilterContext::default()), Scalar::Blank);
}

#[test]
fn treatas_refuses_more_than_one_column() {
    // Per-column key sets would accept every cross-column combination, which is not the filter
    // TREATAS means; it is refused rather than returning a broader result.
    // One column works: the source table passes through, and as a CALCULATE filter it narrows.
    assert_eq!(eval("COUNTROWS(TREATAS({\"East\"}, Sales[Region]))"), Scalar::Integer(1));
    assert_eq!(eval("CALCULATE([Total Sales], TREATAS({\"East\"}, Sales[Region]))"), Scalar::Decimal(40.0));
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("CALCULATE([Total Sales], TREATAS({1}, Sales[Region], Sales[Amount]))").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert!(evaluator.evaluate(&bound).is_err());
}

#[test]
fn a_pivot_cell_with_no_source_rows_is_blank_without_evaluating_the_measure() {
    let mut model = model();
    // A constant measure would answer 1 in a cell that no source row backs; the pivot must not ask
    // it for such a cell at all.
    model.measures.push(Measure { name: "One".into(), formula: "1".into(), table: Some("Sales".into()), format: None, expr: None });
    model.parse_formulas().expect("model parses");
    let rows = gridcraft_dax::pivot_fields(&model, &["Sales[Region]".into()]).expect("rows");
    let columns = gridcraft_dax::pivot_fields(&model, &["Sales[Flag]".into()]).expect("columns");
    let table = gridcraft_dax::pivot_cross(&model, "One", &rows, &columns).expect("pivot");
    let row_of = |region: &str| table.rows.iter().position(|row| row[0] == Scalar::String(region.into())).expect(region);
    let (east, west) = (row_of("East"), row_of("West"));
    // East has TRUE rows only, West FALSE rows only: the other two cells are absent combinations.
    assert_eq!(table.rows[east][1], Scalar::Blank);
    assert_eq!(table.rows[east][2], Scalar::Integer(1));
    assert_eq!(table.rows[west][1], Scalar::Integer(1));
    assert_eq!(table.rows[west][2], Scalar::Blank);
}

#[test]
fn constructed_columns_are_coerced_to_one_type() {
    // DAX gives each constructed column a single type: a text value makes the whole column text.
    let table = eval_table("{(1, \"a\"), (\"2\", \"b\")}");
    assert_eq!(
        table.rows,
        vec![vec![Scalar::String("1".into()), Scalar::String("a".into())], vec![Scalar::String("2".into()), Scalar::String("b".into())]]
    );
    // Homogeneous integer columns stay integers.
    let numbers = eval_table("{1, 2}");
    assert_eq!(numbers.rows, vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]]);
}

#[test]
fn in_filters_keep_exact_integer_identity() {
    let mut model = model();
    model.tables.push(ModelTable {
        name: "Numbers".into(),
        columns: vec![ModelColumn { name: "N".into(), data_type: Some("Int64".into()) }],
        rows: vec![vec![Scalar::Integer(9_007_199_254_740_992)], vec![Scalar::Integer(9_007_199_254_740_993)]],
    });
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let run = |src: &str| {
        let expr = parse_expression(src).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        evaluator.evaluate(&bound).expect("evaluate")
    };
    // 2^53 and 2^53 + 1 are distinct i64s; an f64 comparison would select both.
    assert_eq!(run("CALCULATE(COUNTROWS(Numbers), Numbers[N] IN {9007199254740992})"), Scalar::Integer(1));
    assert_eq!(run("CALCULATE(COUNTROWS(Numbers), Numbers[N] IN {9007199254740993})"), Scalar::Integer(1));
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

/// A model whose only relationship joins `Sales[Product]` to `Products[Product]`, with a blank
/// key on both sides: the blank row the model adds to a dimension must not join a blank fact key.
fn blank_key_model() -> DataModel {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "Product".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![vec![Scalar::Blank, Scalar::Integer(10)], vec![Scalar::String("Widget".into()), Scalar::Integer(20)]],
            },
            ModelTable {
                name: "Products".into(),
                columns: vec![ModelColumn { name: "Product".into(), data_type: Some("String".into()) }],
                rows: vec![vec![Scalar::Blank], vec![Scalar::String("Widget".into())]],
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
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    model
}

#[test]
fn blank_keys_are_orphans_in_related_and_relatedtable() {
    let model = blank_key_model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let evaluate = |src: &str| {
        let bound = Binder::new(&model).bind_expression(&parse_expression(src).expect("parse")).expect("bind");
        evaluator.evaluate(&bound)
    };
    // The Products blank row sees only the Widget sale; the blank sale joins nothing.
    assert_eq!(evaluate("SUMX(Products, COUNTROWS(RELATEDTABLE(Sales)))").expect("sumx"), Scalar::Decimal(1.0));
    assert_eq!(evaluate("SUMX(Products, SUMX(RELATEDTABLE(Sales), Sales[Amount]))").expect("sum"), Scalar::Decimal(20.0));
    // RELATED from the blank fact row has no related row, so it answers BLANK instead of joining
    // the dimension's blank row.
    assert_eq!(evaluate("SUMX(Sales, IF(ISBLANK(RELATED(Products[Product])), 1, 0))").expect("related"), Scalar::Decimal(1.0));
    // A non-blank key still resolves, so the guard only rejects the orphan key.
    assert_eq!(evaluate("COUNTROWS(FILTER(Sales, RELATED(Products[Product]) = \"Widget\"))").expect("related"), Scalar::Integer(1));
}

#[test]
fn all_projects_every_named_column() {
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let table = |src: &str| {
        let bound = Binder::new(&model).bind_expression(&parse_expression(src).expect("parse")).expect("bind");
        evaluator.evaluate_table(&bound).expect("table")
    };
    // One column removes that column's filter and projects its distinct values.
    assert_eq!(table("ALL(Sales[Region])").rows.len(), 2);
    // Two columns project the distinct combinations: East has two amounts, so the pair is not the
    // first column's two values.
    let pairs = table("ALL(Sales[Region], Sales[Amount])");
    assert_eq!(pairs.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(), ["Region", "Amount"]);
    assert_eq!(
        pairs.rows,
        vec![
            vec![Scalar::String("East".into()), Scalar::Integer(10)],
            vec![Scalar::String("West".into()), Scalar::Integer(20)],
            vec![Scalar::String("East".into()), Scalar::Integer(30)],
        ]
    );
    // ALLNOBLANKROW drops the all-blank tuple, which for one column is the blank row.
    assert_eq!(table("ALLNOBLANKROW(Sales[Region])").rows.len(), 2);
}

#[test]
fn var_blocks_can_bind_tables() {
    assert_eq!(eval("COUNTROWS(VAR t = {1, 2} RETURN t)"), Scalar::Integer(2));
    assert_eq!(eval("VAR t = VALUES(Sales[Region]) RETURN COUNTROWS(t)"), Scalar::Integer(2));
    // The table-returning block body is a table expression, and the scalar form still works.
    assert_eq!(eval("COUNTROWS(VAR x = 1 RETURN {x})"), Scalar::Integer(1));
    assert_eq!(eval("VAR x = 1 RETURN COUNTROWS({x})"), Scalar::Integer(1));
    // A table binding used where a scalar is required is an error, not a silent conversion.
    let error = eval_error("VAR t = {1, 2} RETURN t + 1");
    assert!(error.contains("table variable"), "{error}");
}

#[test]
fn a_long_measure_chain_errors_instead_of_overflowing_the_stack() {
    const CHAIN: usize = 600;
    let mut model = model();
    for index in 0..CHAIN {
        let formula = if index + 1 == CHAIN { "1".to_string() } else { format!("[M{}]", index + 1) };
        model.measures.push(Measure { name: format!("M{index}"), formula, table: None, format: None, expr: None });
    }
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let evaluate = |src: &str| {
        let bound = Binder::new(&model).bind_expression(&parse_expression(src).expect("parse")).expect("bind");
        evaluator.evaluate(&bound)
    };
    let error = evaluate("[M0]").expect_err("the chain must stop at the depth bound");
    assert!(error.message.contains("nested more than"), "{error}");
    // A chain inside the bound still evaluates, so the guard does not reject ordinary measures.
    assert_eq!(evaluate(&format!("[M{}]", CHAIN - 2)).expect("short chain"), Scalar::Integer(1));
}

#[test]
fn customdata_is_empty_in_a_workbook() {
    assert_eq!(eval("CUSTOMDATA()"), Scalar::String(String::new()));
}
