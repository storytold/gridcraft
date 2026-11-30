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

fn eval_error(src: &str) -> String {
    let model = model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression(src).expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    match evaluator.evaluate(&bound) {
        Ok(value) => panic!("{src} should fail, got {value:?}"),
        Err(error) => error.message,
    }
}

#[test]
fn integer_arithmetic_stays_exact_above_two_to_the_53() {
    // The f64 route loses the unit above 2^53; integer operands stay exact.
    assert_eq!(eval("9007199254740992 + 1"), Scalar::Integer(9_007_199_254_740_993));
    assert_eq!(eval("9007199254740993 - 1"), Scalar::Integer(9_007_199_254_740_992));
    assert_eq!(eval("9007199254740993 * 1"), Scalar::Integer(9_007_199_254_740_993));
}

#[test]
fn unary_minus_reports_an_integer_overflow() {
    // `0 - 2^63-1 - 1` is the smallest integer; negating it has no positive counterpart.
    let error = eval_error("-(0 - 9223372036854775807 - 1)");
    assert!(error.contains("overflow"), "{error}");
}

#[test]
fn selectedvalue_reads_the_distinct_visible_values() {
    // Two visible regions: the alternative answers, as it does for no value.
    assert_eq!(eval("SELECTEDVALUE(Sales[Region], \"none\")"), Scalar::String("none".into()));
    assert_eq!(eval("CALCULATE(SELECTEDVALUE(Sales[Region], \"none\"), Sales[Quantity] >= 3)"), Scalar::String("none".into()));
    // One visible region: that value is selected, without needing a row frame or a key filter.
    assert_eq!(eval("CALCULATE(SELECTEDVALUE(Sales[Region], \"none\"), Sales[Quantity] >= 4)"), Scalar::String("East".into()));
}

#[test]
fn error_paths_restore_the_row_stack() {
    // `TOPN` scores its key inside a row frame; a failing key that `IFERROR` recovers from must
    // not leave that frame on the stack, or the fallback reads the wrong row.
    assert_eq!(
        eval("CONCATENATEX(Sales, IFERROR(COUNTROWS(TOPN(1, Sales, ERROR(\"x\"))), Sales[Region]), \",\")"),
        Scalar::String("East,West,East".into())
    );
    // `ADDCOLUMNS` pushes its source row frame for the same reason.
    assert_eq!(
        eval("CONCATENATEX(Sales, IFERROR(COUNTROWS(ADDCOLUMNS(Sales, \"Bad\", ERROR(\"x\"))), Sales[Region]), \",\")"),
        Scalar::String("East,West,East".into())
    );
    // A failed VAR initializer must not leave earlier variables for the fallback to read.
    assert_eq!(eval("IFERROR(VAR A = 1 VAR B = ERROR(\"x\") RETURN B, VAR C = 2 RETURN C)"), Scalar::Integer(2));
}

fn eval_model(model: &DataModel, src: &str) -> Result<Scalar, String> {
    let evaluator = Evaluator::new(model).map_err(|error| error.to_string())?;
    let expr = parse_expression(src).map_err(|error| error.to_string())?;
    let bound = Binder::new(model).bind_expression(&expr).map_err(|error| error.to_string())?;
    evaluator.evaluate(&bound).map_err(|error| error.to_string())
}

/// Stores and Products both filter Sales, one row per store/product pair.
fn dimension_model() -> DataModel {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Stores".into(),
                columns: vec![ModelColumn { name: "Name".into(), data_type: Some("String".into()) }],
                rows: vec![vec![Scalar::String("S1".into())], vec![Scalar::String("S2".into())]],
            },
            ModelTable {
                name: "Products".into(),
                columns: vec![ModelColumn { name: "Name".into(), data_type: Some("String".into()) }],
                rows: vec![vec![Scalar::String("P1".into())], vec![Scalar::String("P2".into())]],
            },
            ModelTable {
                name: "Sales2".into(),
                columns: vec![
                    ModelColumn { name: "Store".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Product".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![
                    vec![Scalar::String("S1".into()), Scalar::String("P1".into()), Scalar::Integer(10)],
                    vec![Scalar::String("S1".into()), Scalar::String("P2".into()), Scalar::Integer(10)],
                    vec![Scalar::String("S2".into()), Scalar::String("P1".into()), Scalar::Integer(10)],
                    vec![Scalar::String("S2".into()), Scalar::String("P2".into()), Scalar::Integer(10)],
                ],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "Sales2".into(),
                from_column: "Store".into(),
                to_table: "Stores".into(),
                to_column: "Name".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "Sales2".into(),
                from_column: "Product".into(),
                to_table: "Products".into(),
                to_column: "Name".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![Measure { name: "Revenue".into(), formula: "SUM(Sales2[Amount])".into(), table: None, format: None, expr: None }],
    };
    model.parse_formulas().expect("model parses");
    model
}

#[test]
fn context_transition_includes_every_row_frame() {
    // Both the store and the product row restrict the measure: 2 × 2 pairs of 10 sum to 40.
    assert_eq!(eval_model(&dimension_model(), "SUMX(Stores, SUMX(Products, [Revenue]))").expect("evaluate"), Scalar::Decimal(40.0));
}

#[test]
fn relatedtable_uses_the_current_context_and_effective_relationships() {
    let model = dimension_model();
    // Without a row context the call is the table in the current context.
    assert_eq!(eval_model(&model, "COUNTROWS(RELATEDTABLE(Sales2))").expect("no row context"), Scalar::Integer(4));
    assert_eq!(eval_model(&model, "SUMX(Products, COUNTROWS(RELATEDTABLE(Sales2)))").expect("iterator"), Scalar::Decimal(4.0));
    // `RELATED` reads its row by key even when the target table's row is filtered out; CROSSFILTER
    // NONE stops that filter from emptying Sales2.
    assert_eq!(
        eval_model(
            &model,
            "CALCULATE(CONCATENATEX(Sales2, RELATED(Products[Name]), \",\"), Products[Name] = \"none\", CROSSFILTER(Sales2[Product], Products[Name], NONE))"
        )
        .expect("related ignores target filters"),
        Scalar::String("P1,P2,P1,P2".into())
    );
}

#[test]
fn a_related_table_index_falls_back_to_the_row_scan_for_mixed_keys() {
    // The fact key is an Integer and the related key a Decimal: `strict_eq` matches them, but the
    // index is keyed by variant, so an empty lookup must fall back to the row scan.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Fact".into(),
                columns: vec![
                    ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)]],
            },
            ModelTable {
                name: "Dim".into(),
                columns: vec![ModelColumn { name: "Key".into(), data_type: Some("Double".into()) }],
                rows: vec![vec![Scalar::Decimal(1.0)]],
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
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    assert_eq!(eval_model(&model, "SUMX(Dim, COUNTROWS(RELATEDTABLE(Fact)))").expect("mixed key lookup"), Scalar::Decimal(1.0));
}

#[test]
fn table_constructors_accept_row_tuples_and_reject_mixed_widths() {
    assert_eq!(eval("COUNTROWS({ (1, 2), (3, 4) })"), Scalar::Integer(2));
    assert_eq!(eval("(1, 2) IN { (1, 2) }"), Scalar::Boolean(true));
    assert_eq!(eval("COUNTROWS({ 1, 2 })"), Scalar::Integer(2));
    assert!(eval_error("COUNTROWS({ (1, 2), (3) })").contains("row"));
}

#[test]
fn union_requires_matching_column_counts() {
    let error = eval_error("COUNTROWS(UNION(Sales, SELECTCOLUMNS(Sales, \"A\", Sales[Amount], \"B\", Sales[Region])))");
    assert!(error.contains("same number of columns"), "{error}");
}

#[test]
fn crossjoin_folds_every_operand() {
    let table = eval_table(
        "CROSSJOIN(DATATABLE(\"A\", INTEGER, { { 1 }, { 2 }, { 3 } }), DATATABLE(\"B\", INTEGER, { { 1 }, { 2 }, { 3 } }), DATATABLE(\"C\", INTEGER, { { 1 }, { 2 }, { 3 } }))",
    );
    assert_eq!(table.rows.len(), 27);
    assert_eq!(table.columns.len(), 3);
}

#[test]
fn crossjoin_rejects_duplicate_column_names() {
    let error = eval_error("COUNTROWS(CROSSJOIN(Sales, Sales))");
    assert!(error.contains("share the column"), "{error}");
}

#[test]
fn datatable_accepts_the_documented_brace_rows() {
    assert_eq!(eval("COUNTROWS(DATATABLE(\"Name\", STRING, \"Ordinal\", INTEGER, { { \"Small\", 1 }, { \"Large\", 3 } }))"), Scalar::Integer(2));
}

#[test]
fn values_on_a_table_keeps_duplicate_rows() {
    assert_eq!(eval("COUNTROWS(VALUES({ 1, 1 }))"), Scalar::Integer(2));
    assert_eq!(eval("COUNTROWS(DISTINCT({ 1, 1 }))"), Scalar::Integer(1));
}

#[test]
fn a_deep_acyclic_measure_chain_errors_instead_of_overflowing() {
    let mut measures = Vec::new();
    for index in 0..300 {
        let formula = if index == 0 { "1".to_string() } else { format!("[M{}]", index - 1) };
        measures.push(Measure { name: format!("M{index}"), formula, table: None, format: None, expr: None });
    }
    let mut model = DataModel { tables: vec![], relationships: vec![], measures };
    model.parse_formulas().expect("model parses");
    let error = eval_model(&model, "[M299]").expect_err("depth cap");
    assert!(error.contains("too deep"), "{error}");
}

#[test]
fn unicode_identifiers_are_case_insensitive() {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Données".into(),
            columns: vec![
                ModelColumn { name: "État".into(), data_type: Some("String".into()) },
                ModelColumn { name: "état".into(), data_type: Some("String".into()) },
            ],
            rows: vec![],
        }],
        relationships: vec![],
        measures: vec![],
    };
    assert!(model.parse_formulas().is_err(), "État and état are the same column");

    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Données".into(),
            columns: vec![ModelColumn { name: "État".into(), data_type: Some("String".into()) }],
            rows: vec![vec![Scalar::String("Auvergne".into())]],
        }],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("distinct names");
    assert_eq!(model.table_index("données"), Some(0));
    assert_eq!(model.column_index(0, "état"), Some(0));
}

#[test]
fn a_row_only_restriction_counts_as_a_filter_for_relationship_propagation() {
    // A public `FilterContext` can restrict a table through `row_filters` alone; the related
    // table must still be filtered through the relationship.
    let model = dimension_model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let products = model.table_index("Products").expect("products");
    let mut context = FilterContext::default();
    context.row_filters.insert(
        products,
        vec![gridcraft_dax::eval::RowConstraint {
            table: products,
            columns: vec![0],
            tuples: std::collections::BTreeSet::from([vec![gridcraft_dax::value::ScalarKey::String("p1".into())]]),
        }],
    );
    assert_eq!(evaluator.evaluate_measure("Revenue", context).expect("evaluate"), Scalar::Decimal(20.0));
}

#[test]
fn datatable_rejects_a_row_whose_width_differs_from_the_schema() {
    let error = eval_error("COUNTROWS(DATATABLE(\"A\", INTEGER, { { 1, 2 } }))");
    assert!(error.contains("width"), "{error}");
    // A matching width stays valid.
    assert_eq!(eval("COUNTROWS(DATATABLE(\"A\", INTEGER, { { 1 } }))"), Scalar::Integer(1));
}

#[test]
fn treatas_targets_in_different_tables_constrain_each_table() {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "A".into(),
                columns: vec![ModelColumn { name: "X".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
            },
        ],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    // Each table gets its own part of the mapping: A is restricted to X = 1.
    assert_eq!(eval_model(&model, "CALCULATE(COUNTROWS(A), TREATAS({ (1, 2) }, A[X], B[Y]))").expect("evaluate"), Scalar::Integer(1));
}

#[test]
fn variables_can_hold_a_table() {
    assert_eq!(eval("VAR T = { 1, 2 } RETURN COUNTROWS(T)"), Scalar::Integer(2));
    assert_eq!(eval("COUNTROWS(VAR T = { 1, 2 } RETURN T)"), Scalar::Integer(2));
    // Scalar variables keep their scope and behaviour.
    assert_eq!(eval("VAR X = 1 RETURN X + 1"), Scalar::Integer(2));
}

#[test]
fn relationship_propagation_matches_numerically_equal_key_variants() {
    // The fact key is an Integer and the dimension key a Decimal; `strict_eq` joins them, so a
    // filter on the dimension must keep the fact row.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Fact".into(),
                columns: vec![
                    ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)]],
            },
            ModelTable {
                name: "Dim".into(),
                columns: vec![
                    ModelColumn { name: "Key".into(), data_type: Some("Double".into()) },
                    ModelColumn { name: "Category".into(), data_type: Some("String".into()) },
                ],
                rows: vec![vec![Scalar::Decimal(1.0), Scalar::String("Hardware".into())]],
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
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    assert_eq!(eval_model(&model, "CALCULATE(SUM(Fact[Amount]), Dim[Category] = \"Hardware\")").expect("evaluate"), Scalar::Decimal(10.0));
}

#[test]
fn datatable_applies_the_declared_column_type() {
    let error = eval_error("COUNTROWS(DATATABLE(\"Q\", INTEGER, { { \"not a number\" } }))");
    assert!(error.contains("Integer"), "{error}");
    assert_eq!(eval_table("DATATABLE(\"Q\", INTEGER, { { 5 } })").rows.len(), 1);
    // A numeric text literal converts to the declared type.
    assert_eq!(eval_model(&model(), "SUMX(DATATABLE(\"Q\", INTEGER, { { \"5\" } }), [Q])").expect("evaluate"), Scalar::Decimal(5.0));
}

#[test]
fn topn_keeps_large_integer_keys_distinct() {
    // Both keys collapse into one f64; they must not be reported as tied at the cutoff.
    assert_eq!(eval("COUNTROWS(TOPN(1, DATATABLE(\"K\", INTEGER, { { 9007199254740993 }, { 9007199254740992 } }), [K], DESC))"), Scalar::Integer(1));
}

#[test]
fn a_table_variable_can_alias_another_table_variable() {
    assert_eq!(eval("VAR T = { 1, 2 } VAR U = T RETURN COUNTROWS(U)"), Scalar::Integer(2));
}

#[test]
fn nested_var_declarations_resolve_their_aliases_in_scope() {
    assert_eq!(eval("VAR U = (VAR T = { 1, 2 } VAR V = T RETURN V) RETURN COUNTROWS(U)"), Scalar::Integer(2));
}

#[test]
fn relatedtable_uses_every_active_row_frame() {
    // Each (store, product) pair has one sale; both store and product rows restrict the result.
    assert_eq!(
        eval_model(&dimension_model(), "SUMX(Stores, SUMX(Products, COUNTROWS(RELATEDTABLE(Sales2))))").expect("evaluate"),
        Scalar::Decimal(4.0)
    );
}

#[test]
fn treatas_as_a_table_function_keeps_only_values_in_the_target_domain() {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Products".into(),
            columns: vec![ModelColumn { name: "Color".into(), data_type: Some("String".into()) }],
            rows: vec![vec![Scalar::String("Red".into())]],
        }],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    assert_eq!(eval_model(&model, "COUNTROWS(TREATAS({ \"Red\", \"Yellow\" }, Products[Color]))").expect("evaluate"), Scalar::Integer(1));
}

#[test]
fn the_evaluator_and_storage_stay_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Evaluator<'static>>();
    assert_send_sync::<gridcraft_dax::storage::ModelStorage>();
}

#[test]
fn integer_addition_overflow_is_an_error() {
    assert!(eval_error("9223372036854775807 + 1").contains("overflow"));
}

#[test]
fn except_and_intersect_keep_the_left_lineage() {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
            },
            ModelTable {
                name: "SalesArchive".into(),
                columns: vec![ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(2)]],
            },
        ],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    assert_eq!(eval_model(&model, "CALCULATE(COUNTROWS(Sales), EXCEPT(Sales, SalesArchive))").expect("evaluate"), Scalar::Integer(1));
    assert_eq!(eval_model(&model, "CALCULATE(COUNTROWS(Sales), INTERSECT(Sales, SalesArchive))").expect("evaluate"), Scalar::Integer(1));
}

#[test]
fn strict_equality_is_a_boolean_calculate_filter() {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) }],
            rows: vec![vec![Scalar::Blank], vec![Scalar::Integer(0)]],
        }],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    assert_eq!(eval_model(&model, "CALCULATE(COUNTROWS(Sales), Sales[Amount] == 0)").expect("evaluate"), Scalar::Integer(1));
}

#[test]
fn all_projects_every_requested_column() {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
            ],
            rows: vec![vec![Scalar::String("East".into()), Scalar::Integer(1)], vec![Scalar::String("East".into()), Scalar::Integer(2)]],
        }],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    assert_eq!(eval_model(&model, "COUNTROWS(ALL(Sales[Region]))").expect("evaluate"), Scalar::Integer(1));
    assert_eq!(eval_model(&model, "COUNTROWS(ALL(Sales[Region], Sales[Amount]))").expect("evaluate"), Scalar::Integer(2));
}

#[test]
fn pivot_cross_leaves_missing_combinations_blank() {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Category".into(), data_type: Some("String".into()) },
            ],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::String("Widget".into())],
                vec![Scalar::String("West".into()), Scalar::String("Gadget".into())],
            ],
        }],
        relationships: vec![],
        measures: vec![Measure { name: "One".into(), formula: "1".into(), table: Some("Sales".into()), format: None, expr: None }],
    };
    model.parse_formulas().expect("model parses");
    let rows = gridcraft_dax::pivot::pivot_fields(&model, &["Sales[Region]".to_string()]).expect("row fields");
    let columns = gridcraft_dax::pivot::pivot_fields(&model, &["Sales[Category]".to_string()]).expect("column fields");
    let table = gridcraft_dax::pivot_cross(&model, "One", &rows, &columns).expect("pivot");
    // Rows are East, West; columns are Gadget, Widget. East×Gadget and West×Widget are missing.
    assert_eq!(table.rows[0][1], Scalar::Blank);
    assert_eq!(table.rows[1][2], Scalar::Blank);
}

#[test]
fn union_preserves_lineage_when_the_inputs_agree() {
    assert_eq!(eval("CALCULATE(COUNTROWS(Sales), UNION(VALUES(Sales[Region]), VALUES(Sales[Region])))"), Scalar::Integer(3));
}

#[test]
fn table_filters_use_the_explicit_computed_column_mapping() {
    assert_eq!(eval("CALCULATE(COUNTROWS(Sales), ADDCOLUMNS(VALUES(Sales[Region]), \"Amount\", 99))"), Scalar::Integer(3));
}
