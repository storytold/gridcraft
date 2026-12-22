//! Evaluator tests for the filter family: window/relation navigation, lookups and the
//! analysis-services apply/cluster forms.

use std::collections::BTreeSet;

use gridcraft_dax::eval::RowFilter;
use gridcraft_dax::model::{DataModel, Measure, ModelColumn, ModelTable, Relationship};
use gridcraft_dax::value::{Scalar, TableValue};
use gridcraft_dax::{Binder, Evaluator, FilterContext, ScalarKey, bind_formula, parse_expression};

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
            vec![Scalar::Integer(1), Scalar::String("Widget".into()), Scalar::String("Red".into()), Scalar::String("A".into()), Scalar::Integer(10)],
            vec![Scalar::Integer(2), Scalar::String("Gadget".into()), Scalar::String("Blue".into()), Scalar::String("A".into()), Scalar::Integer(20)],
            vec![
                Scalar::Integer(3),
                Scalar::String("Doohickey".into()),
                Scalar::String("Red".into()),
                Scalar::String("B".into()),
                Scalar::Integer(30),
            ],
            vec![Scalar::Integer(4), Scalar::String("Gizmo".into()), Scalar::String("Green".into()), Scalar::String("B".into()), Scalar::Integer(40)],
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
    let mut model = DataModel {
        tables: vec![products, sales, notes],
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
            Measure { name: "Price Total".into(), formula: "SUM(Products[Price])".into(), table: Some("Products".into()), format: None, expr: None },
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

fn eval_table_on(model: &DataModel, src: &str) -> Result<TableValue, String> {
    let evaluator = evaluator(model);
    let expr = parse_expression(src).map_err(|error| error.to_string())?;
    let bound = Binder::new(model).bind_expression(&expr).map_err(|error| error.to_string())?;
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

// ---------------------------------------------------------------------------------------------
// INDEX
// ---------------------------------------------------------------------------------------------

#[test]
fn window_default_order_unique_rows_and_outer_partition_coordinates() {
    let mut model = model();
    model.tables.push(ModelTable {
        name: "Simple".into(),
        columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
        rows: vec![vec![Scalar::Integer(3)], vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
    });
    model.tables.push(ModelTable {
        name: "Pair".into(),
        columns: vec![
            ModelColumn { name: "K".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "V".into(), data_type: Some("Int64".into()) },
        ],
        rows: vec![vec![Scalar::Integer(1), Scalar::Integer(20)], vec![Scalar::Integer(1), Scalar::Integer(10)]],
    });
    model.tables.push(ModelTable {
        name: "BlankLookup".into(),
        columns: vec![
            ModelColumn { name: "K".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "V".into(), data_type: Some("Int64".into()) },
        ],
        rows: vec![vec![Scalar::Blank, Scalar::Integer(7)]],
    });
    model.parse_formulas().expect("model parses");

    let default_order = eval_table_on(&model, "INDEX(1, Simple)").expect("default ordering");
    assert_eq!(column(&default_order, "K"), vec![Scalar::Integer(1)]);

    let completed_order = eval_table_on(&model, "INDEX(1, Pair, ORDERBY(Pair[K]))").expect("completed tie ordering");
    assert_eq!(column(&completed_order, "V"), vec![Scalar::Integer(10)]);

    let outer_partition = eval_table_on(
        &model,
        "ADDCOLUMNS(VALUES(Sales[Region]), \"First\", SUMX(INDEX(1, ALL(Sales), ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region])), Sales[Amount]))",
    )
    .expect("outer partition coordinates");
    assert_eq!(column(&outer_partition, "First"), vec![Scalar::Decimal(100.0), Scalar::Decimal(200.0)]);

    let blank_lookup =
        eval_table_on(&model, "ADDCOLUMNS(BlankLookup, \"Found\", LOOKUPVALUE(BlankLookup[V], BlankLookup[K], 0))").expect("blank lookup");
    assert_eq!(column(&blank_lookup, "Found"), vec![Scalar::Blank]);
}

#[test]
fn window_tie_completion_uses_smallest_sufficient_columns() {
    let mut model = model();
    model.tables.push(ModelTable {
        name: "Colors".into(),
        columns: vec![
            ModelColumn { name: "K".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
        ],
        rows: vec![
            vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(10)],
            vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(30)],
            vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(20)],
        ],
    });
    model.tables.push(ModelTable {
        name: "Signs".into(),
        columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
        rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(-1)]],
    });
    model.parse_formulas().expect("model parses");

    let no_lineage = eval_table_on(&model, "INDEX(1, {3,1,2})").expect("default ordering without lineage");
    assert_eq!(no_lineage.rows, vec![vec![Scalar::Integer(1)]]);
    let minimal = eval_table_on(&model, "INDEX(1, Colors, ORDERBY(Colors[K]))").expect("minimal tie column");
    assert_eq!(column(&minimal, "B"), vec![Scalar::Integer(10)]);
    let referenced = eval_table_on(&model, "INDEX(1, Signs, ORDERBY(ABS(Signs[K])))").expect("referenced tie column");
    assert_eq!(column(&referenced, "K"), vec![Scalar::Integer(-1)]);
}

#[test]
fn outer_partition_coordinates_resolve_mixed_table_column_identities() {
    let total = eval(
        "SUMX ( GENERATE ( VALUES ( Sales[Region] ), VALUES ( Products[Category] ) ), \
         SUMX ( INDEX ( 1, ALL ( Sales ), ORDERBY ( Sales[OrderKey] ), PARTITIONBY ( Sales[Region] ) ), Sales[Amount] ) )",
    )
    .expect("mixed-table outer frame supplies Sales[Region]");
    assert_eq!(total, Scalar::Decimal(600.0));
}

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
fn offset_outside_the_relation_needs_a_row_context() {
    let error = eval_table("OFFSET(-1, Sales, ORDERBY(Sales[OrderKey]))").expect_err("no row context");
    assert!(error.contains("row context"), "{error}");

    // An empty result is not an error: the row context exists but the delta leaves the partition.
    let table = eval_table("ADDCOLUMNS(Notes, \"Shifted\", COUNTROWS(OFFSET(5, Notes, ORDERBY(Notes[Key]))))").expect("OFFSET");
    assert_eq!(column(&table, "Shifted"), vec![Scalar::Blank, Scalar::Blank]);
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
    let expr = parse_expression("ADDCOLUMNS(Sales, \"Previous\", SUMX(Products, COUNTROWS(OFFSET(-1, ALL(Sales[Region]), ORDERBY(Sales[Region])))))")
        .expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let table = evaluator.evaluate_table(&bound).expect("nested window evaluates");
    // East is the first region, so only the West row has a previous entry; COUNTROWS of the empty
    // relation is BLANK.
    assert_eq!(column(&table, "Previous"), vec![Scalar::Blank, Scalar::Decimal(1.0), Scalar::Blank]);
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
    let table =
        eval_table("ADDCOLUMNS(Sales, \"Running\", SUMX(WINDOW(1, ABS, 0, REL, Sales, ORDERBY(Sales[OrderKey])), Sales[Amount]))").expect("WINDOW");
    assert_eq!(column(&table, "Running"), vec![Scalar::Decimal(100.0), Scalar::Decimal(300.0), Scalar::Decimal(600.0), Scalar::Decimal(1000.0)]);
}

#[test]
fn an_absolute_window_does_not_need_the_current_row() {
    // An ABS/ABS window is the same for every row: an outer iterator over VALUES(Region) does not
    // identify a Sales row, and resolving one anyway aborted the whole ADDCOLUMNS.
    let table = eval_table("ADDCOLUMNS(VALUES(Sales[Region]), \"N\", COUNTROWS(WINDOW(1, ABS, 1, ABS, Sales, ORDERBY(Sales[OrderKey]))))")
        .expect("ABS window");
    let counts = column(&table, "N");
    assert!(!counts.is_empty(), "every region yields a row");
    assert!(counts.iter().all(|value| *value == Scalar::Integer(1)), "{counts:?}");
}

#[test]
fn a_tuple_filter_projects_the_columns_it_restricts() {
    // `FILTER(Sales, Sales[Region]="East")` restricts rows as a tuple; a column-filter consumer
    // such as SELECTEDVALUE still has to read the East value, and the tuple keeps enforcing the
    // exact combinations.
    let value = eval("CALCULATE(SELECTEDVALUE(Sales[Region]), FILTER(Sales, Sales[Region]=\"East\"))").expect("SELECTEDVALUE");
    assert_eq!(value, Scalar::String("East".into()));
}

#[test]
fn window_accepts_quoted_boundary_types() {
    let keyword = eval_table("WINDOW(1, ABS, 2, ABS, Sales, ORDERBY(Sales[OrderKey]))").expect("keyword types");
    let quoted = eval_table("WINDOW(1, \"ABS\", 2, \"ABS\", Sales, ORDERBY(Sales[OrderKey]))").expect("quoted types");
    assert_eq!(quoted.rows, keyword.rows);
    // A call in the end-boundary position must not hide the quoted type: without it the quoted
    // type is read as the numeric end boundary and the call becomes the relation.
    let rows = eval_table("WINDOW(1, \"ABS\", COUNTROWS(Sales), \"ABS\", Sales, ORDERBY(Sales[OrderKey]))").expect("quoted types with a call end");
    assert_eq!(rows.rows.len(), 4);
}

#[test]
fn window_partitions_the_relation() {
    let table = eval_table("WINDOW(1, ABS, 1, ABS, Sales, ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region]))").expect("WINDOW");
    assert_eq!(column(&table, "Amount"), vec![Scalar::Integer(100), Scalar::Integer(200)]);
}

#[test]
fn window_error_paths() {
    let error = eval_table("WINDOW(-1, REL, 1, REL, Sales, ORDERBY(Sales[OrderKey]))").expect_err("REL without row context");
    assert!(error.contains("row context"), "{error}");

    let error = eval_table("WINDOW(1, ABS, 1, WRONG, Sales)").expect_err("bad boundary type");
    assert!(error.contains("ABS or REL") || error.contains("unknown name"), "{error}");

    let error = eval_table("WINDOW(1, 2, 3, 4, Sales)").expect_err("non-keyword boundary type");
    assert!(error.contains("ABS or REL"), "{error}");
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
fn lookupvalue_handles_duplicates_and_errors() {
    // Both rows in category A have different names, so the value is ambiguous.
    let error = eval("LOOKUPVALUE(Products[Name], Products[Category], \"A\")").expect_err("ambiguous value");
    assert!(error.contains("multiple different values"), "{error}");
    assert_eq!(eval("LOOKUPVALUE(Products[Name], Products[Category], \"A\", \"Ambiguous\")"), Ok(Scalar::String("Ambiguous".into())));

    let error = eval("LOOKUPVALUE(Sales[Amount], Products[ProductKey], 1)").expect_err("different tables");
    assert!(error.contains("result column's table"), "{error}");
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
fn lookup_accepts_the_associated_columns_behaviour_and_errors_on_misses() {
    assert_eq!(eval("LOOKUP([Total Amount], Sales[ProductKey], 1, INFERRED)"), Ok(Scalar::Decimal(300.0)));
    assert_eq!(eval("LOOKUP([Total Amount], Sales[ProductKey], 1, EXPLICIT)"), Ok(Scalar::Decimal(300.0)));

    let error = eval("LOOKUP([Total Amount], Sales[ProductKey], 99)").expect_err("no match");
    assert!(error.contains("did not match any row"), "{error}");

    let error = eval("LOOKUP([Total Amount], Sales[ProductKey], 1, SOMETHING)").expect_err("unknown behaviour");
    assert!(error.contains("EXPLICIT or INFERRED") || error.contains("unknown name"), "{error}");
}

#[test]
fn lookup_by_a_related_column_and_with_totals() {
    assert_eq!(eval("LOOKUP(Products[Name], Sales[ProductKey], 3)"), Ok(Scalar::String("Doohickey".into())));
    // Several sales that identify the same related cell still return that cell.
    assert_eq!(eval("LOOKUP(Products[Name], Sales[ProductKey], 1)"), Ok(Scalar::String("Widget".into())));
    // LOOKUPWITHTOTALS resets the non-search columns, so the outer East filter is ignored.
    assert_eq!(eval_east("LOOKUPWITHTOTALS([Total Amount], Sales[ProductKey], 1)"), Ok(Scalar::Decimal(300.0)));
}

#[test]
fn lookup_replaces_filters_on_the_searched_column() {
    assert_eq!(
        eval("CALCULATE(LOOKUP(Sales[Amount], Sales[OrderKey], 2), Sales[OrderKey] = 1)"),
        Ok(Scalar::Integer(200)),
        "the searched column's filter is replaced by the search coordinate"
    );
}

#[test]
fn lookup_rejects_distinct_related_cells_with_equal_values() {
    let mut model = model();
    model.tables[0].rows[1][1] = Scalar::String("Widget".into());
    let evaluator = evaluator(&model);
    let expr = parse_expression("LOOKUP(Products[Name], Sales[Region], \"East\")").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let error = evaluator.evaluate(&bound).expect_err("distinct cells with equal values are ambiguous");
    assert!(error.to_string().contains("more than one related row"), "{error}");
}

#[test]
fn lookup_rejects_ambiguous_related_cells_and_surviving_filters() {
    // The two East sales identify different products, so the related cell is ambiguous.
    let error = eval("LOOKUP(Products[Name], Sales[Region], \"East\")").expect_err("ambiguous related cell");
    assert!(error.contains("more than one related row"), "{error}");

    // Order 2 is a West row; the East filter must exclude it instead of returning 200.
    let error =
        eval("CALCULATE(LOOKUP(Sales[Amount], Sales[OrderKey], 2), Sales[Region] = \"East\")").expect_err("surviving filter excludes the row");
    assert!(error.contains("did not match any row"), "{error}");
    assert_eq!(eval("LOOKUP(Sales[Amount], Sales[OrderKey], 2)"), Ok(Scalar::Integer(200)));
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
    // The catalog says it never materialises a table, even through the table evaluator.
    let error = eval_table("ALLCROSSFILTERED(Sales)").expect_err("not a table expression");
    assert!(error.contains("CALCULATE"), "{error}");
}

#[test]
fn allcrossfiltered_clears_a_bidirectional_cross_filter() {
    let mut model = model();
    model.relationships[0].bidirectional = true;
    model.parse_formulas().expect("model parses");
    let evaluator = evaluator(&model);
    let eval = |src: &str| {
        let expr = parse_expression(src).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate(&bound).map_err(|error| error.to_string())
    };
    // Red products identify Sales rows 1..=3, total 700. The filter is in the outer context;
    // ALLCROSSFILTERED removes it through the bidirectional relationship and restores 1000.
    let products = model.table_index("Products").expect("Products");
    let color = model.column_index(products, "Color").expect("Color");
    let mut filters = FilterContext::default();
    filters.set(products, color, [ScalarKey::from(&Scalar::String("Red".into()))]);
    assert_eq!(eval("CALCULATE([Total Amount], Products[Color] = \"Red\")"), Ok(Scalar::Decimal(700.0)));
    let expr = parse_expression("CALCULATE([Total Amount], ALLCROSSFILTERED(Sales))").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert_eq!(evaluator.evaluate_with(&bound, filters), Ok(Scalar::Decimal(1000.0)));
}

#[test]
fn index_partition_selection_uses_the_filter_collation() {
    // The partition is keyed "East"; the filter spelling "east" still selects it.
    let table =
        eval_table("CALCULATETABLE(INDEX(1, Sales, ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region])), Sales[Region] = \"east\")").expect("INDEX");
    assert_eq!(column(&table, "OrderKey"), vec![Scalar::Integer(1)]);
}

#[test]
fn offset_anchors_inside_the_current_partition() {
    // East order 1 and West order 2 share ProductKey 1: the MATCHBY key alone is ambiguous across
    // partitions, so the anchor must also match the current row's partition.
    let table = eval_table(
        "ADDCOLUMNS(Sales, \"Anchor\", MAXX(OFFSET(0, Sales, ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region]), MATCHBY(Sales[ProductKey])), Sales[Amount]))",
    )
    .expect("ADDCOLUMNS");
    let order = column(&table, "OrderKey");
    let anchored = column(&table, "Anchor");
    assert_eq!(order, vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(3), Scalar::Integer(4)]);
    assert_eq!(anchored, vec![Scalar::Integer(100), Scalar::Integer(200), Scalar::Integer(300), Scalar::Integer(400)]);
}

#[test]
fn group_filters_intersect_with_the_group_key() {
    // ALWAYSAPPLY keeps its empty Region set active, so both groups evaluate over no rows.
    let empty = eval_table("GROUPCROSSAPPLY(Sales[Region], ALWAYSAPPLY(FILTER(VALUES(Sales[Region]), FALSE())), \"Amount\", [Total Amount])")
        .expect("GROUPCROSSAPPLY");
    assert!(empty.rows.is_empty(), "{:?}", empty.rows);

    // ALL(Sales) covers every region, so the intersection still selects each group.
    let all = eval_table("GROUPCROSSAPPLY(Sales[Region], ALL(Sales), \"Amount\", [Total Amount])").expect("GROUPCROSSAPPLY");
    assert_eq!(column(&all, "Region"), vec![Scalar::String("East".into()), Scalar::String("West".into())]);
    assert_eq!(column(&all, "Amount"), vec![Scalar::Decimal(400.0), Scalar::Decimal(600.0)]);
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
fn filtercluster_correlates_scans_with_groups() {
    let table = eval_table("FILTERCLUSTER(Sales[Region], ALL(Sales), \"\", VALUES(Sales[ProductKey]))").expect("FILTERCLUSTER");
    assert_eq!(table.rows.len(), 4);
    assert_eq!(
        column(&table, "Region"),
        vec![Scalar::String("East".into()), Scalar::String("East".into()), Scalar::String("West".into()), Scalar::String("West".into())]
    );

    let error = eval_table("FILTERCLUSTER(Sales[Region], ALL(Sales), ALL(Sales), VALUES(Sales[ProductKey]))").expect_err("missing separator");
    assert!(error.contains("separator"), "{error}");
}

#[test]
fn apply_functions_reject_cross_joins_above_the_row_limit() {
    // Three 101-row scans cross-join to 1,030,301 rows, above the 1,000,000-row ceiling every
    // row-generating table function enforces, so the scan is rejected instead of allocated.
    let cross_apply = "GROUPCROSSAPPLYTABLE(Sales[Region], ALL(Sales), \"\", GENERATESERIES(1, 101), \"\", \
                       GENERATESERIES(1, 101), \"\", GENERATESERIES(1, 101))";
    let filter_cluster = "FILTERCLUSTER(Sales[Region], ALL(Sales), \"\", GENERATESERIES(1, 101), \
                          GENERATESERIES(1, 101), GENERATESERIES(1, 101))";
    for (function, expression) in [("GROUPCROSSAPPLYTABLE", cross_apply), ("FILTERCLUSTER", filter_cluster)] {
        let error = eval_table(expression).expect_err("oversized cross join");
        assert!(error.contains("too large"), "{function}: {error}");
    }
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
}

#[test]
fn calculate_table_preserves_multi_column_filter_tuples() {
    let mut model = model();
    let sales = model.table_index("Sales").expect("Sales");
    // A row that shares a value with each selected row on every column, but whose combination is
    // not selected: independent column filters would wrongly admit it.
    model.tables[sales].rows.push(vec![
        Scalar::Integer(2),
        Scalar::Integer(1),
        Scalar::String("East".into()),
        Scalar::Integer(100),
        Scalar::DateTime(45292.0),
    ]);
    let evaluator = evaluator(&model);
    let expr = parse_expression("CALCULATETABLE(Sales, INDEX(1, Sales, ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region])))").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let table = evaluator.evaluate_table(&bound).expect("CALCULATETABLE");
    assert_eq!(column(&table, "OrderKey"), vec![Scalar::Integer(1), Scalar::Integer(2)], "only the selected (Region, OrderKey) tuples survive");
}

#[test]
fn allcrossfiltered_clears_filters_that_reach_the_table_through_a_chain() {
    // Category → Products → Sales: a Category filter reaches Sales through Products. A reader of
    // Sales follows both relationships, so clearing only the direct one left it filtered.
    let mut model = model();
    model.tables.push(ModelTable {
        name: "Categories".into(),
        columns: vec![ModelColumn { name: "Category".into(), data_type: Some("String".into()) }],
        rows: vec![vec![Scalar::String("A".into())], vec![Scalar::String("B".into())]],
    });
    model.relationships.push(Relationship {
        from_table: "Products".into(),
        from_column: "Category".into(),
        to_table: "Categories".into(),
        to_column: "Category".into(),
        bidirectional: false,
        inactive: false,
    });
    model.parse_formulas().expect("model parses");
    let evaluator = evaluator(&model);
    let eval = |src: &str| {
        let expr = parse_expression(src).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate(&bound).map_err(|error| error.to_string())
    };
    // Category A names Products 1 and 2, whose sales are 100 + 200 + 300.
    assert_eq!(eval("CALCULATE([Total Amount], Categories[Category] = \"A\")"), Ok(Scalar::Decimal(600.0)));
    // The filter sits in the outer context, which is what the modifier clears.
    let categories = model.table_index("Categories").expect("Categories");
    let category = model.column_index(categories, "Category").expect("Category");
    let mut filters = FilterContext::default();
    filters.set(categories, category, [ScalarKey::from(&Scalar::String("A".into()))]);
    let eval_with = |src: &str| {
        let expr = parse_expression(src).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate_with(&bound, filters.clone()).map_err(|error| error.to_string())
    };
    assert_eq!(eval_with("CALCULATE([Total Amount], ALLCROSSFILTERED(Sales))"), Ok(Scalar::Decimal(1000.0)));
    // A link disabled with `CROSSFILTER(..., NONE)` is not walked, so the Category filter stays.
    assert_eq!(eval_with("CALCULATE(COUNTROWS(Categories), ALLCROSSFILTERED(Sales))"), Ok(Scalar::Integer(2)));
    assert_eq!(
        eval_with("CALCULATE(COUNTROWS(Categories), CROSSFILTER(Products[Category], Categories[Category], NONE), ALLCROSSFILTERED(Sales))"),
        Ok(Scalar::Integer(1))
    );
    // A filter on a table with no path to Sales is untouched.
    assert_eq!(eval_with("CALCULATE(COUNTROWS(Notes), ALLCROSSFILTERED(Sales))"), Ok(Scalar::Integer(2)));
    // CALCULATETABLE takes the same path.
    assert_eq!(eval("CALCULATE(COUNTROWS(CALCULATETABLE(Sales, ALLCROSSFILTERED(Sales))), Categories[Category] = \"A\")"), Ok(Scalar::Integer(4)));
}

#[test]
fn offset_and_relative_window_return_empty_for_a_row_outside_the_relation() {
    // Order 1 is not part of the relation: DAX yields an empty table, and the relation's columns
    // stay so the result can still be counted.
    let offset =
        eval_table("ADDCOLUMNS(Sales, \"S\", SUMX(OFFSET(0, FILTER(Sales, Sales[OrderKey] > 1), ORDERBY(Sales[OrderKey])), Sales[OrderKey]))")
            .expect("OFFSET");
    assert_eq!(
        column(&offset, "S"),
        vec![Scalar::Blank, Scalar::Decimal(2.0), Scalar::Decimal(3.0), Scalar::Decimal(4.0)],
        "order 1 is outside the relation; the empty result still carries its columns"
    );
    let window = eval_table(
        "ADDCOLUMNS(Sales, \"S\", SUMX(WINDOW(0, REL, 0, REL, FILTER(Sales, Sales[OrderKey] > 1), ORDERBY(Sales[OrderKey])), Sales[OrderKey]))",
    )
    .expect("WINDOW");
    assert_eq!(column(&window, "S"), vec![Scalar::Blank, Scalar::Decimal(2.0), Scalar::Decimal(3.0), Scalar::Decimal(4.0)]);
    // A context that names no row at all stays an error.
    let error = eval_table("OFFSET(0, ORDERBY(Sales[OrderKey]))").expect_err("no row context");
    assert!(error.contains("identifies the current row"), "{error}");
}

#[test]
fn index_without_a_relation_keeps_the_explicit_filters() {
    // The default relation is ALLSELECTED over the ordering column, which keeps an explicit filter
    // on another column: indexing the unfiltered table returned East's order 1.
    let table = eval_table("CALCULATETABLE(INDEX(1, ORDERBY(Sales[OrderKey])), Sales[Region] = \"West\")").expect("INDEX");
    assert_eq!(column(&table, "OrderKey"), vec![Scalar::Integer(2)]);
}

#[test]
fn window_partitions_use_the_filter_collation() {
    // `East` and `east` are one partition, exactly as they are one filter member: sorting by the
    // raw spelling split them into two partitions with a false boundary between.
    let mut model = model();
    model.tables[1].rows.push(vec![
        Scalar::Integer(5),
        Scalar::Integer(3),
        Scalar::String("east".into()),
        Scalar::Integer(500),
        Scalar::DateTime(45296.0),
    ]);
    let evaluator = evaluator(&model);
    let eval_table = |src: &str| {
        let expr = parse_expression(src).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate_table(&bound).map_err(|error| error.to_string())
    };
    let first = eval_table("INDEX(1, Sales, ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region]))").expect("INDEX");
    assert_eq!(column(&first, "OrderKey"), vec![Scalar::Integer(1), Scalar::Integer(2)]);
    let last = eval_table("INDEX(-1, Sales, ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region]))").expect("INDEX");
    assert_eq!(column(&last, "OrderKey"), vec![Scalar::Integer(5), Scalar::Integer(4)]);
}

#[test]
fn nonfilter_tables_are_not_installed_as_filters() {
    // NONFILTER keeps its table out of the filter context: the order-1 table must not restrict the
    // groups to East's 100.
    let table = eval_table("GROUPCROSSAPPLY(Sales[Region], NONFILTER(FILTER(Sales, Sales[OrderKey] = 1)), \"Amount\", [Total Amount])")
        .expect("GROUPCROSSAPPLY");
    assert_eq!(column(&table, "Region"), vec![Scalar::String("East".into()), Scalar::String("West".into())]);
    assert_eq!(column(&table, "Amount"), vec![Scalar::Decimal(400.0), Scalar::Decimal(600.0)]);
    // The cluster form shares the filter-table collection.
    let clustered = eval_table("FILTERCLUSTER(Sales[Region], NONFILTER(FILTER(Sales, Sales[OrderKey] = 1)), \"\", VALUES(Sales[ProductKey]))")
        .expect("FILTERCLUSTER");
    assert_eq!(clustered.rows.len(), 4, "{:?}", clustered.rows);
}

#[test]
fn filter_tables_that_restrict_one_column_intersect() {
    // The empty ALWAYSAPPLY set must stay empty even when a later table allows every region: the
    // filter tables used to replace each other in argument order.
    for expr in [
        "GROUPCROSSAPPLY(Sales[Region], ALWAYSAPPLY(FILTER(VALUES(Sales[Region]), FALSE())), ALL(Sales), \"Amount\", [Total Amount])",
        "GROUPCROSSAPPLY(Sales[Region], ALL(Sales), ALWAYSAPPLY(FILTER(VALUES(Sales[Region]), FALSE())), \"Amount\", [Total Amount])",
        "FILTERCLUSTER(Sales[Region], ALWAYSAPPLY(FILTER(VALUES(Sales[Region]), FALSE())), ALL(Sales), \"\", VALUES(Sales[ProductKey]))",
    ] {
        let table = eval_table(expr).unwrap_or_else(|error| panic!("{expr}: {error}"));
        assert!(table.rows.is_empty(), "{expr}: {:?}", table.rows);
    }
}

#[test]
fn apply_filter_tables_preserve_multi_column_row_combinations() {
    let mut model = model();
    let sales = model.table_index("Sales").expect("Sales");
    // The rows form a diagonal: (1,1), (1,2), (2,1), (2,2). A table filter selecting the two
    // diagonal rows is a set of row combinations, not independent `OrderKey ∈ {1,2}` and
    // `ProductKey ∈ {1,2}` sets, which would also admit the off-diagonal rows.
    model.tables[sales].rows = vec![
        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::String("East".into()), Scalar::Integer(100), Scalar::DateTime(45292.0)],
        vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::String("East".into()), Scalar::Integer(200), Scalar::DateTime(45293.0)],
        vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::String("West".into()), Scalar::Integer(300), Scalar::DateTime(45294.0)],
        vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::String("West".into()), Scalar::Integer(400), Scalar::DateTime(45295.0)],
    ];
    let evaluator = evaluator(&model);
    let eval_table = |src: &str| {
        let expr = parse_expression(src).map_err(|error| error.to_string())?;
        let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.to_string())?;
        evaluator.evaluate_table(&bound).map_err(|error| error.to_string())
    };
    let grouped = eval_table("GROUPCROSSAPPLY(Sales[OrderKey], FILTER(Sales, Sales[OrderKey] = Sales[ProductKey]), \"N\", COUNTROWS(Sales))")
        .expect("GROUPCROSSAPPLY");
    assert_eq!(column(&grouped, "OrderKey"), vec![Scalar::Integer(1), Scalar::Integer(2)]);
    assert_eq!(column(&grouped, "N"), vec![Scalar::Integer(1), Scalar::Integer(1)]);

    let crossed =
        eval_table("GROUPCROSSAPPLYTABLE(Sales[OrderKey], FILTER(Sales, Sales[OrderKey] = Sales[ProductKey]), \"\", VALUES(Sales[ProductKey]))")
            .expect("GROUPCROSSAPPLYTABLE");
    assert_eq!(column(&crossed, "OrderKey"), vec![Scalar::Integer(1), Scalar::Integer(2)]);
    assert_eq!(column(&crossed, "ProductKey"), vec![Scalar::Integer(1), Scalar::Integer(2)]);

    let clustered = eval_table("FILTERCLUSTER(Sales[OrderKey], FILTER(Sales, Sales[OrderKey] = Sales[ProductKey]), \"\", VALUES(Sales[ProductKey]))")
        .expect("FILTERCLUSTER");
    assert_eq!(column(&clustered, "OrderKey"), vec![Scalar::Integer(1), Scalar::Integer(2)]);
    assert_eq!(column(&clustered, "ProductKey"), vec![Scalar::Integer(1), Scalar::Integer(2)]);

    // Two multi-column filter tables fold on their shared columns: one selects the diagonal rows
    // and the other keeps ProductKey 2, leaving only (2,2).
    let folded = eval_table(
        "GROUPCROSSAPPLYTABLE(Sales[OrderKey], FILTER(Sales, Sales[OrderKey] = Sales[ProductKey]), \
         FILTER(Sales, Sales[ProductKey] = 2), \"\", VALUES(Sales[ProductKey]))",
    )
    .expect("GROUPCROSSAPPLYTABLE folded");
    assert_eq!(column(&folded, "OrderKey"), vec![Scalar::Integer(2)]);
    assert_eq!(column(&folded, "ProductKey"), vec![Scalar::Integer(2)]);
}

#[test]
fn duplicate_addcolumns_and_selectcolumns_names_are_rejected() {
    // A duplicate name gave two exposed columns one model coordinate; a two-table apply filter
    // then wrote both restrictions into the same slot and left the trailing slot BLANK.
    let add = eval_table("ADDCOLUMNS(ALL(Sales), \"OrderKey\", Sales[OrderKey])").expect_err("duplicate ADDCOLUMNS name");
    assert!(add.contains("already exists"), "{add}");
    let existing = eval_table("ADDCOLUMNS(Sales, \"Region\", Sales[Region])").expect_err("duplicate existing column");
    assert!(existing.contains("already exists"), "{existing}");
    let case_insensitive = eval_table("ADDCOLUMNS(Sales, \"orderkey\", Sales[OrderKey])").expect_err("duplicates ignore case");
    assert!(case_insensitive.contains("already exists"), "{case_insensitive}");
    let select = eval_table("SELECTCOLUMNS(Sales, \"X\", Sales[OrderKey], \"X\", Sales[ProductKey])").expect_err("duplicate SELECTCOLUMNS name");
    assert!(select.contains("already exists"), "{select}");
    let ok = eval_table("ADDCOLUMNS(Sales, \"Double\", Sales[Amount] * 2)").expect("a unique name is still added");
    assert_eq!(ok.columns.len(), 6);
}

#[test]
fn independent_tuple_filter_tables_are_kept_separate_and_both_enforced() {
    let mut model = model();
    let sales = model.table_index("Sales").expect("Sales");
    model.tables[sales].rows = vec![
        // Passes both tuples: (OrderKey,ProductKey) = (1,1), (Amount,Region) = (100,East).
        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::String("East".into()), Scalar::Integer(100), Scalar::DateTime(45292.0)],
        // Passes both tuples: (2,2) and (200,West).
        vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::String("West".into()), Scalar::Integer(200), Scalar::DateTime(45293.0)],
        // Passes every column projection but violates the first tuple: (2,1), (100,East).
        vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::String("East".into()), Scalar::Integer(100), Scalar::DateTime(45294.0)],
        // Passes every column projection but violates the second tuple: (1,1), (200,East).
        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::String("East".into()), Scalar::Integer(200), Scalar::DateTime(45295.0)],
    ];
    // Two diagonal filters on disjoint column pairs: neither may be Cartesian-joined. Omitting
    // `Sales` from both windows exposes only each ordering/partition pair, so the column
    // projections keep all four rows; only the tuples drop the row violating each restriction.
    // Ignoring the first tuple gives [1, 2], ignoring the second gives [2, 1], and ignoring both
    // gives [2, 2].
    let table = eval_table_on(
        &model,
        "GROUPCROSSAPPLY(Sales[OrderKey], \
         WINDOW(1, ABS, 1, ABS, ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[ProductKey])), \
         WINDOW(1, ABS, 1, ABS, ORDERBY(Sales[Amount]), PARTITIONBY(Sales[Region])), \
         \"N\", COALESCE(COUNTROWS(Sales), 0))",
    )
    .expect("independent tuple filters");
    assert_eq!(column(&table, "OrderKey"), vec![Scalar::Integer(1), Scalar::Integer(2)]);
    assert_eq!(column(&table, "N"), vec![Scalar::Integer(1), Scalar::Integer(1)]);
}

#[test]
fn malformed_tuple_filter_keys_are_rejected_during_projection() {
    let model = model();
    let sales = model.table_index("Sales").expect("Sales");
    let mut filters = FilterContext::default();
    filters.tuples.insert(sales, vec![RowFilter { columns: vec![0, 1], rows: BTreeSet::from([vec![ScalarKey::Integer(1)]]) }]);
    let evaluator = evaluator(&model);
    for src in ["CALCULATE(COUNTROWS(Sales), ALLEXCEPT(Sales, Sales[ProductKey]))", "CALCULATE(COUNTROWS(Sales), REMOVEFILTERS(Sales[OrderKey]))"] {
        let expr = parse_expression(src).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let error = evaluator.evaluate_with(&bound, filters.clone()).expect_err("malformed key width must be rejected");
        assert!(error.to_string().contains("width"), "{error}");
    }
    // A well-formed empty restriction is not a malformed key; it stays and matches no row.
    let mut empty = FilterContext::default();
    empty.tuples.insert(sales, vec![RowFilter { columns: vec![0, 1], rows: BTreeSet::new() }]);
    let expr = parse_expression("COALESCE(COUNTROWS(Sales), 0)").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert_eq!(evaluator.evaluate_with(&bound, empty).expect("well-formed empty restriction"), Scalar::Integer(0));
}

#[test]
fn independent_large_tuple_filter_tables_do_not_materialize_a_cartesian_product() {
    let mut model = model();
    let sales = model.table_index("Sales").expect("Sales");
    model.tables[sales].rows = (1..=1001)
        .map(|i| {
            vec![Scalar::Integer(i), Scalar::Integer(i), Scalar::String(format!("R{i}")), Scalar::Integer(i), Scalar::DateTime(45292.0 + i as f64)]
        })
        .collect();
    // 1,001 tuples in each of two disjoint restrictions: joining them would reach 1,002,001
    // combinations and exceed the apply row limit before evaluating any group.
    let table = eval_table_on(
        &model,
        "GROUPCROSSAPPLY(Sales[OrderKey], \
         WINDOW(1, ABS, -1, ABS, ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[ProductKey])), \
         WINDOW(1, ABS, -1, ABS, ORDERBY(Sales[Region]), PARTITIONBY(Sales[Amount])), \
         \"N\", 1)",
    )
    .expect("independent tuple restrictions stay separate");
    assert_eq!(table.rows.len(), 1001);
    assert_eq!(column(&table, "N"), vec![Scalar::Integer(1); 1001]);
}

#[test]
fn allexcept_projects_tuple_restrictions_onto_kept_columns() {
    let mut model = model();
    let sales = model.table_index("Sales").expect("Sales");
    model.tables[sales].rows = vec![
        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::String("East".into()), Scalar::Integer(100), Scalar::DateTime(45292.0)],
        vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::String("East".into()), Scalar::Integer(200), Scalar::DateTime(45293.0)],
        vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::String("West".into()), Scalar::Integer(300), Scalar::DateTime(45294.0)],
        vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::String("West".into()), Scalar::Integer(400), Scalar::DateTime(45295.0)],
    ];
    let calculated = eval_table_on(
        &model,
        "GROUPCROSSAPPLY(Sales[OrderKey], FILTER(Sales, Sales[OrderKey] = Sales[ProductKey]), \
         \"N\", CALCULATE(COUNTROWS(Sales), ALLEXCEPT(Sales, Sales[OrderKey])))",
    )
    .expect("CALCULATE ALLEXCEPT");
    assert_eq!(column(&calculated, "OrderKey"), vec![Scalar::Integer(1), Scalar::Integer(2)]);
    assert_eq!(column(&calculated, "N"), vec![Scalar::Integer(2), Scalar::Integer(2)], "the cleared ProductKey no longer restricts the tuple");

    let all_column = eval_table_on(
        &model,
        "GROUPCROSSAPPLY(Sales[OrderKey], \
         WINDOW(1, ABS, 1, ABS, ORDERBY(Sales[ProductKey]), PARTITIONBY(Sales[OrderKey])), \
         \"N\", CALCULATE(COUNTROWS(Sales), ALL(Sales[ProductKey])))",
    )
    .expect("CALCULATE ALL column");
    assert_eq!(column(&all_column, "N"), vec![Scalar::Integer(2), Scalar::Integer(2)], "ALL(column) drops that column from the tuple");

    let scan = eval_table_on(
        &model,
        "GROUPCROSSAPPLYTABLE(Sales[OrderKey], FILTER(Sales, Sales[OrderKey] = Sales[ProductKey]), \
         \"\", ALLEXCEPT(Sales, Sales[OrderKey]))",
    )
    .expect("standalone ALLEXCEPT scan");
    assert_eq!(scan.rows.len(), 4, "both ProductKey rows survive for each OrderKey");
    assert_eq!(column(&scan, "ProductKey"), vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(1), Scalar::Integer(2)]);
}

#[test]
fn window_dedup_and_partition_selection_use_the_filter_collation() {
    let mut model = model();
    let sales = model.table_index("Sales").expect("Sales");
    model.tables[sales].rows = vec![
        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::String("East".into()), Scalar::Integer(100), Scalar::DateTime(45292.0)],
        vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::String("east".into()), Scalar::Integer(200), Scalar::DateTime(45293.0)],
        vec![Scalar::Integer(3), Scalar::Integer(2), Scalar::String("West".into()), Scalar::Integer(300), Scalar::DateTime(45294.0)],
    ];
    let indexed = eval_table_on(&model, "INDEX(2, ORDERBY(Sales[Region]))").expect("INDEX with folded dedup");
    assert_eq!(column(&indexed, "Region"), vec![Scalar::String("West".into())]);
    let grouped = eval_table_on(&model, "GROUPCROSSAPPLY(Sales[Region], ALL(Sales), \"N\", COUNTROWS(Sales))").expect("grouped collation");
    assert_eq!(column(&grouped, "Region"), vec![Scalar::String("East".into()), Scalar::String("West".into())]);
    assert_eq!(column(&grouped, "N"), vec![Scalar::Integer(2), Scalar::Integer(1)]);
    model.tables[sales].rows.push(vec![
        Scalar::Integer(4),
        Scalar::Integer(2),
        Scalar::String("East".into()),
        Scalar::Integer(400),
        Scalar::DateTime(45295.0),
    ]);

    let selected = eval_table_on(
        &model,
        "CALCULATETABLE(INDEX(1, ALL(Sales), ORDERBY(Sales[OrderKey]), PARTITIONBY(Sales[Region], Sales[ProductKey])), \
         Sales[Region] = \"East\")",
    )
    .expect("known partition coordinate");
    assert_eq!(column(&selected, "OrderKey"), vec![Scalar::Integer(1), Scalar::Integer(4)]);
}

#[test]
fn windows_preserve_model_row_origins() {
    let mut model = model();
    let sales = model.table_index("Sales").expect("Sales");
    model.tables[sales].rows = vec![
        vec![Scalar::Integer(3), Scalar::Integer(1), Scalar::String("East".into()), Scalar::Integer(30), Scalar::DateTime(45292.0)],
        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::String("East".into()), Scalar::Integer(10), Scalar::DateTime(45293.0)],
        vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::String("East".into()), Scalar::Integer(10), Scalar::DateTime(45294.0)],
    ];
    let window = eval_table_on(&model, "WINDOW(1, ABS, -1, ABS, Sales, ORDERBY(Sales[Amount]))").expect("WINDOW origins");
    assert_eq!(window.row_origins, Some(vec![1, 2, 0]));
    let indexed = eval_table_on(&model, "INDEX(1, Sales, ORDERBY(Sales[Amount]))").expect("INDEX origins");
    assert_eq!(indexed.row_origins, Some(vec![1]));
}

#[test]
fn lookup_measure_keeps_search_coordinates_in_a_row_context() {
    for function in ["LOOKUP", "LOOKUPWITHTOTALS"] {
        let source = format!("ADDCOLUMNS(Sales, \"Other\", {function}([Total Amount], Sales[OrderKey], 2))");
        let table = eval_table(&source).unwrap_or_else(|error| panic!("{source}: {error}"));
        assert_eq!(column(&table, "Other"), vec![Scalar::Decimal(200.0); 4], "{function}");
    }
}

#[test]
fn orderby_accepts_numeric_and_boolean_directions() {
    for direction in ["0", "FALSE"] {
        let source = format!("INDEX(2, Sales, ORDERBY(Sales[Amount], {direction}))");
        let table = eval_table(&source).unwrap_or_else(|error| panic!("{source}: {error}"));
        assert_eq!(column(&table, "Amount"), vec![Scalar::Integer(300)], "{source}");
    }
}
