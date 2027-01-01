//! Evaluator tests for table functions outside the DATATABLE constructor.

use gridcraft_dax::model::{DataModel, Measure, ModelColumn, ModelTable, Relationship};
use gridcraft_dax::value::{Scalar, ScalarKey, TableValue};
use gridcraft_dax::{Binder, Evaluator, FilterContext, TupleFilter, parse_expression};

fn model() -> DataModel {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Products".into(),
                columns: vec![
                    ModelColumn { name: "Color".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "Price".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::String("Red".into()), Scalar::Integer(10)], vec![Scalar::String("Blue".into()), Scalar::Integer(20)]],
            },
            ModelTable {
                name: "A".into(),
                columns: vec![
                    ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(2)], vec![Scalar::Integer(2), Scalar::Integer(1)]],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(10)]],
            },
            ModelTable {
                name: "Pairs".into(),
                columns: vec![
                    ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2), Scalar::Integer(10)]],
            },
        ],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    model
}

fn eval_table(src: &str) -> Result<TableValue, String> {
    let model = model();
    let evaluator = Evaluator::new(&model).map_err(|error| error.message)?;
    let expr = parse_expression(src).map_err(|error| error.message)?;
    let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.message)?;
    evaluator.evaluate_table(&bound).map_err(|error| error.message)
}

fn eval_scalar(src: &str) -> Result<Scalar, String> {
    let model = model();
    eval_scalar_in(&model, src)
}

fn eval_scalar_in(model: &DataModel, src: &str) -> Result<Scalar, String> {
    let evaluator = Evaluator::new(model).map_err(|error| error.message)?;
    let expr = parse_expression(src).map_err(|error| error.message)?;
    let bound = Binder::new(model).bind_expression(&expr).map_err(|error| error.message)?;
    evaluator.evaluate(&bound).map_err(|error| error.message)
}

fn relationship_model() -> DataModel {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "ProductId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(10)],
                    vec![Scalar::Integer(2), Scalar::Integer(20)],
                    vec![Scalar::Integer(1), Scalar::Integer(30)],
                ],
            },
            ModelTable {
                name: "Products".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Name".into(), data_type: Some("String".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::String("A".into())], vec![Scalar::Integer(2), Scalar::String("B".into())]],
            },
            ModelTable {
                name: "Other".into(),
                columns: vec![ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)]],
            },
            ModelTable {
                name: "Ctx".into(),
                columns: vec![ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)]],
            },
            ModelTable {
                name: "Weird".into(),
                columns: vec![ModelColumn { name: "Value".into(), data_type: Some("Double".into()) }],
                rows: vec![vec![Scalar::Decimal(f64::NAN)]],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "Sales".into(),
                from_column: "ProductId".into(),
                to_table: "Products".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "Other".into(),
                from_column: "Key".into(),
                to_table: "Products".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    model
}

#[test]
fn treatas_as_a_table_function_keeps_only_values_in_the_target_domain() {
    // `Products[Color]` only contains Red; Yellow must be excluded when TREATAS is used as a table.
    let table = eval_table(r#"TREATAS({ "Red", "Yellow" }, Products[Color])"#).expect("evaluate");
    assert_eq!(table.columns.len(), 1);
    assert_eq!(table.columns[0].name, "Color");
    assert_eq!(table.rows, vec![vec![Scalar::String("Red".into())]]);
    assert_eq!(eval_scalar(r#"COUNTROWS(TREATAS({ "Red", "Yellow" }, Products[Color]))"#).expect("evaluate"), Scalar::Integer(1));
}

#[test]
fn a_treatas_projection_does_not_shadow_outer_row_columns() {
    // The inner TREATAS projection has Products lineage but only a Color slot. A referenced
    // Products[Price] must continue to the enclosing Products row instead of failing on the
    // inner frame.
    let qualified = eval_scalar(r#"SUMX(Products, SUMX(TREATAS({ "Red" }, Products[Color]), Products[Price]))"#).expect("qualified lookup");
    assert_eq!(qualified.to_number(), Some(30.0));
    let unqualified = eval_scalar(r#"SUMX(Products, SUMX(TREATAS({ "Red" }, Products[Color]), [Price]))"#).expect("unqualified lookup");
    assert_eq!(unqualified.to_number(), Some(30.0));
}

#[test]
fn mixed_table_treatas_binds_qualified_columns_in_the_iterator_row() {
    // Pairs has rows (X=1, Y=10) and (X=2, Y=10); projecting onto Pairs[X] and B[Z] (Z=10)
    // keeps both rows. Inside the iterator the qualified column from the source table and the
    // qualified column from the other target table must read the current row.
    let source = eval_scalar(r#"SUMX(TREATAS(Pairs, Pairs[X], B[Z]), Pairs[X])"#).expect("qualified source column");
    assert_eq!(source.to_number(), Some(3.0));
    let target = eval_scalar(r#"SUMX(TREATAS(Pairs, Pairs[X], B[Z]), B[Z])"#).expect("qualified target column");
    assert_eq!(target.to_number(), Some(20.0));
}

#[test]
fn mixed_table_treatas_row_preserving_operations_keep_column_bindings() {
    // FILTER, TOPN and ADDCOLUMNS rebuild the projected table; each must keep the mixed
    // Pairs[X]/B[Z] column mapping so the downstream iterator can bind Pairs[X].
    let filtered = eval_scalar(r#"SUMX(FILTER(TREATAS(Pairs, Pairs[X], B[Z]), TRUE()), Pairs[X])"#).expect("FILTER keeps lineage");
    assert_eq!(filtered.to_number(), Some(3.0));
    let topn = eval_scalar(r#"SUMX(TOPN(2, TREATAS(Pairs, Pairs[X], B[Z]), Pairs[X]), Pairs[X])"#).expect("TOPN keeps lineage");
    assert_eq!(topn.to_number(), Some(3.0));
    let added =
        eval_scalar(r#"SUMX(ADDCOLUMNS(TREATAS(Pairs, Pairs[X], B[Z]), "DoubleX", Pairs[X] * 2), Pairs[X])"#).expect("ADDCOLUMNS keeps lineage");
    assert_eq!(added.to_number(), Some(3.0));
}

#[test]
fn addcolumns_computed_alias_does_not_become_a_calculate_table_filter() {
    // ADDCOLUMNS over TREATAS(..., Products[Color]) keeps Products lineage, projects Color,
    // and appends a computed column whose name matches an existing model column (Price).
    // Only the mapped Color column may filter Products; the computed Price alias must not
    // acquire filter authority by name and drop the Red row.
    let counted = eval_scalar(r#"CALCULATE(COUNTROWS(Products), ADDCOLUMNS(TREATAS({ "Red" }, Products[Color]), "Price", 999))"#)
        .expect("evaluate CALCULATE over ADDCOLUMNS");
    assert_eq!(counted, Scalar::Integer(1));
}

fn nested_relationship_model() -> DataModel {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Stores".into(),
                columns: vec![ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
            },
            ModelTable {
                name: "Products".into(),
                columns: vec![ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)]],
            },
            ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "StoreId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "ProductId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(10)],
                    vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::Integer(20)],
                ],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "Sales".into(),
                from_column: "StoreId".into(),
                to_table: "Stores".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "Sales".into(),
                from_column: "ProductId".into(),
                to_table: "Products".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    model
}

#[test]
fn related_skips_origins_without_a_mapped_key() {
    // The frame maps Sales[Amount] (not the relationship key) and Other[Key]; only the Other
    // origin can reach Products, so RELATED must skip the Sales origin instead of erroring.
    let model = relationship_model();
    let related = eval_scalar_in(
        &model,
        r#"COUNTROWS(FILTER(TREATAS(SELECTCOLUMNS({10}, "Amount", 10, "Key", 1), Sales[Amount], Other[Key]), RELATED(Products[Name]) = "A"))"#,
    )
    .expect("RELATED skips the origin without a mapped key");
    assert_eq!(related, Scalar::Integer(1));
}

#[test]
fn relationship_navigation_rejects_two_mapped_origins() {
    // Sales[ProductId] and Other[Key] both reach Products; choosing one silently would return
    // the wrong origin's value, so the evaluator reports the ambiguity instead.
    let model = relationship_model();
    let error = eval_scalar_in(
        &model,
        r#"SUMX(TREATAS(SELECTCOLUMNS({1}, "ProductId", 1, "Key", 1), Sales[ProductId], Other[Key]), RELATED(Products[Name]))"#,
    )
    .expect_err("two mapped origins are ambiguous");
    assert!(error.contains("ambiguous"), "{error}");
}

#[test]
fn related_ignores_filters_on_the_lookup_table() {
    // CROSSFILTER(..., NONE) stops Products filters from reaching Sales, so ALL(Sales) keeps
    // every row. RELATED is a row lookup by key and must still return the filtered-out name.
    let model = relationship_model();
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(FILTER(ALL(Sales), RELATED(Products[Name]) = "A")), Products[Name] = "B", CROSSFILTER(Sales[ProductId], Products[Id], NONE))"#,
    )
    .expect("RELATED ignores the lookup table's filters");
    assert_eq!(count, Scalar::Integer(2));
}

#[test]
fn relatedtable_does_not_use_the_index_for_a_filtered_table_argument() {
    // The argument is an expression, not a plain model table: its FILTER must be evaluated
    // before the key scan, or both product-1 rows would come back instead of only amount 10.
    let model = relationship_model();
    let count = eval_scalar_in(&model, r#"SUMX(Products, COUNTROWS(RELATEDTABLE(FILTER(Sales, Sales[Amount] = 10))))"#)
        .expect("RELATEDTABLE over a filtered table expression");
    assert_eq!(count.to_number(), Some(1.0));
}

#[test]
fn relatedtable_keeps_enclosing_rows_for_a_derived_argument() {
    // The FILTER predicate reads the computed [Threshold] alias from the enclosing ADDCOLUMNS
    // iterator; the argument evaluation must keep that row frame while applying its filters.
    let model = relationship_model();
    let count =
        eval_scalar_in(&model, r#"SUMX(ADDCOLUMNS(Products, "Threshold", 10), COUNTROWS(RELATEDTABLE(FILTER(Sales, Sales[Amount] > [Threshold]))))"#)
            .expect("RELATEDTABLE keeps enclosing rows");
    assert_eq!(count.to_number(), Some(2.0));
}

#[test]
fn relatedtable_reads_the_key_by_projected_position() {
    // The same-table projection orders Sales[Amount] before Sales[ProductId]; the scan fallback
    // must find the key's output slot through column_lineage, not the model column number.
    let model = relationship_model();
    let count = eval_scalar_in(
        &model,
        r#"SUMX(Products, COUNTROWS(RELATEDTABLE(TREATAS(SELECTCOLUMNS({10}, "Amount", 10, "ProductId", 1), Sales[Amount], Sales[ProductId]))))"#,
    )
    .expect("RELATEDTABLE reads the projected key");
    assert_eq!(count.to_number(), Some(1.0));
}

#[test]
fn calculate_rejects_multi_column_same_table_tuple_filters() {
    // The target has (1, 20) but the projection only names (1, 10) and (2, 20); independent
    // per-column sets would select it, so the engine rejects instead of widening silently.
    let mut model = relationship_model();
    model.tables[0].rows.push(vec![Scalar::Integer(1), Scalar::Integer(20)]);
    let error = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(Sales), TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {2, 20}}), Sales[ProductId], Sales[Amount]))"#,
    )
    .expect_err("tuple membership is not representable");
    assert!(error.contains("tuple membership"), "{error}");
}

#[test]
fn treatas_discards_source_rows_absent_from_the_target_before_building_keys() {
    // Both source tuples are absent from Sales; they must not contribute keys or a proof, so
    // the filter is empty instead of admitting (1,10) through combined keys.
    let model = relationship_model();
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(Sales), TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 99}, {9, 10}}), Sales[ProductId], Sales[Amount]))"#,
    )
    .expect("TREATAS filters by target membership");
    assert_eq!(count.to_number(), Some(0.0));
}

#[test]
fn a_measure_reference_respects_a_recorded_tuple_proof() {
    let mut model = relationship_model();
    model.tables[0].rows.push(vec![Scalar::Integer(1), Scalar::Integer(20)]);
    model.measures.push(Measure { name: "Rows".into(), formula: "COUNTROWS(Sales)".into(), table: Some("Sales".into()), format: None, expr: None });
    model.parse_formulas().expect("model parses");
    let error = eval_scalar_in(
        &model,
        r#"CALCULATE([Rows], TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {2, 20}}), Sales[ProductId], Sales[Amount]))"#,
    )
    .expect_err("the measure reference sees the recorded proof");
    assert!(error.contains("tuple membership"), "{error}");
}

#[test]
fn a_nested_treatas_retires_the_inherited_tuple_proof() {
    // The inner TREATAS replaces every target column, so the outer proof (1,10)/(2,20) must be
    // retired; the successor (1,30)/(2,20) is independently exact and counts 2, not an error.
    let model = relationship_model();
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(CALCULATE(COUNTROWS(Sales), TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 30}, {2, 20}}), Sales[ProductId], Sales[Amount])), TREATAS(DATATABLE("Q", INTEGER, "B", INTEGER, {{1, 10}, {2, 20}}), Sales[ProductId], Sales[Amount]))"#,
    )
    .expect("a complete replacement retires the inherited proof");
    assert_eq!(count.to_number(), Some(2.0));
}

#[test]
fn caller_set_tuple_constraints_are_validated_on_entry() {
    let mut model = relationship_model();
    model.tables[0].rows.push(vec![Scalar::Integer(1), Scalar::Integer(20)]);
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let mut filters = FilterContext::default();
    filters.set(0, 0, [ScalarKey::from(&Scalar::Integer(1)), ScalarKey::from(&Scalar::Integer(2))]);
    filters.set(0, 1, [ScalarKey::from(&Scalar::Integer(10)), ScalarKey::from(&Scalar::Integer(20))]);
    filters.tuple_filters.push(TupleFilter {
        targets: vec![(0, 0), (0, 1)],
        table: 0,
        owner_tables: [0].into_iter().collect(),
        enforced: false,
        tuples: [
            vec![ScalarKey::from(&Scalar::Integer(1)), ScalarKey::from(&Scalar::Integer(10))],
            vec![ScalarKey::from(&Scalar::Integer(2)), ScalarKey::from(&Scalar::Integer(20))],
        ]
        .into_iter()
        .collect(),
        scope: 0,
    });
    let expr = parse_expression("COUNTROWS(Sales)").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let error = evaluator.evaluate_with(&bound, filters).expect_err("caller-set constraint is validated");
    assert!(error.message.contains("tuple membership"), "{}", error.message);
}

#[test]
fn measure_transition_and_calculate_agree_after_a_row_replaces_the_tuple_columns() {
    // An outer TREATAS accepts (1,10); iterating ALL(Sales) replaces ProductId/Amount with each
    // row, which supersedes the proof on both the implicit measure and explicit CALCULATE paths.
    let model = relationship_model();
    let implicit = eval_scalar_in(
        &model,
        r#"CALCULATE(SUMX(ALL(Sales), COUNTROWS(Sales)), TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}}), Sales[ProductId], Sales[Amount]))"#,
    )
    .expect("implicit transition");
    let explicit = eval_scalar_in(
        &model,
        r#"CALCULATE(SUMX(ALL(Sales), CALCULATE(COUNTROWS(Sales))), TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}}), Sales[ProductId], Sales[Amount]))"#,
    )
    .expect("explicit transition");
    assert_eq!(implicit.to_number(), explicit.to_number());
}

#[test]
fn allexcept_keeps_a_proof_whose_columns_all_survive() {
    let model = relationship_model();
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(Sales), TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {2, 20}}), Sales[ProductId], Sales[Amount]), ALLEXCEPT(Sales, Sales[ProductId], Sales[Amount]))"#,
    )
    .expect("ALLEXCEPT retains the tuple columns");
    assert_eq!(count.to_number(), Some(2.0));
}

#[test]
fn removefilters_retires_an_inherited_tuple_constraint() {
    // The outer TREATAS accepts the correlated pairs (1,10)/(2,20), which records a real
    // tuple proof (a Cartesian-complete source would record none); the inner REMOVEFILTERS(Sales)
    // clears the table's filters and its tuple record, so the unfiltered count is 3 and the
    // (1,30) row is not rejected by a stale proof.
    let model = relationship_model();
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(CALCULATE(COUNTROWS(Sales), REMOVEFILTERS(Sales)), TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {2, 20}}), Sales[ProductId], Sales[Amount]))"#,
    )
    .expect("REMOVEFILTERS retires the tuple record");
    assert_eq!(count.to_number(), Some(3.0));
}

#[test]
fn tuple_fallback_pads_a_short_row_with_blank() {
    // The second Sales row has no Amount cell; it must be read as BLANK and excluded, not
    // admitted as a tuple outside the projection.
    let mut model = relationship_model();
    model.tables[0].rows.push(vec![Scalar::Integer(1)]);
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(Sales), TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {1, 10}}), Sales[ProductId], Sales[Amount]))"#,
    )
    .expect("short rows are BLANK-padded");
    assert_eq!(count.to_number(), Some(1.0));
}

#[test]
fn table_filters_keep_restrictions_on_unemitted_columns() {
    // VALUES(Sales[Amount]) emits only Amount; the Region = East filter must survive in either
    // argument order, so only the East rows (Amount 10 and 30) are counted.
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
            ],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::Integer(10)],
                vec![Scalar::String("West".into()), Scalar::Integer(20)],
                vec![Scalar::String("East".into()), Scalar::Integer(30)],
            ],
        }],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let first =
        eval_scalar_in(&model, r#"CALCULATE(COUNTROWS(Sales), Sales[Region] = "East", VALUES(Sales[Amount]))"#).expect("region filter survives");
    let reversed = eval_scalar_in(&model, r#"CALCULATE(COUNTROWS(Sales), VALUES(Sales[Amount]), Sales[Region] = "East")"#)
        .expect("region filter survives in either order");
    assert_eq!(first.to_number(), Some(2.0));
    assert_eq!(reversed.to_number(), Some(2.0));
}

#[test]
fn a_comparison_matching_no_value_is_an_empty_selection() {
    // The comparison selects no value anywhere; the tuple proof must be dropped rather than
    // reject the empty result.
    let model = relationship_model();
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(Sales), TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {2, 20}}), Sales[ProductId], Sales[Amount]), Sales[Amount] = 99)"#,
    )
    .expect("an empty comparison is a valid empty selection");
    assert_eq!(count.to_number(), Some(0.0));
}

#[test]
fn tuple_guard_is_order_independent_for_sibling_predicates() {
    let mut model = relationship_model();
    model.tables[0].rows.push(vec![Scalar::Integer(2), Scalar::Integer(10)]);
    for source in [
        r#"CALCULATE(COUNTROWS(Sales), TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {2, 20}}), Sales[ProductId], Sales[Amount]), Sales[ProductId] = 2, Sales[Amount] = 10)"#,
        r#"CALCULATE(COUNTROWS(Sales), Sales[ProductId] = 2, Sales[Amount] = 10, TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {2, 20}}), Sales[ProductId], Sales[Amount]))"#,
    ] {
        let error = eval_scalar_in(&model, source).expect_err("cross-pair must be refused in either order");
        assert!(error.contains("tuple membership"), "{source}: {error}");
    }
}

#[test]
fn keepfilters_allows_an_empty_disjoint_intersection() {
    // KEEPFILTERS intersects a disjoint Amount filter with the same-calculation proof; the
    // intersection is empty, which is a valid result rather than a tuple-membership error.
    let model = relationship_model();
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(Sales), TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {2, 20}}), Sales[ProductId], Sales[Amount]), KEEPFILTERS(Sales[Amount] = 99))"#,
    )
    .expect("empty intersection is valid");
    assert_eq!(count.to_number(), Some(0.0));
}

#[test]
fn calculate_allows_a_full_table_filter() {
    // FILTER(Products, TRUE()) selects every row; the per-column sets admit no extra target
    // row, so the tuple guard must not reject the filter.
    let model = model();
    let count = eval_scalar_in(&model, r#"CALCULATE(COUNTROWS(Products), FILTER(Products, TRUE()))"#).expect("full-table filter");
    assert_eq!(count, Scalar::Integer(2));
}

#[test]
fn a_later_same_column_filter_is_intersected() {
    // Two sibling predicates on Sales[Amount] intersect; the result is an empty selection,
    // not a widened one and not a tuple error.
    let mut model = relationship_model();
    model.tables[0].rows.push(vec![Scalar::Integer(1), Scalar::Integer(20)]);
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(Sales), Sales[Amount] = 10, TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {2, 20}}), Sales[ProductId], Sales[Amount]), Sales[Amount] = 20)"#,
    )
    .expect("same-column siblings intersect");
    assert!(count.is_blank(), "expected an empty selection, got {count:?}");
}

#[test]
fn keepfilters_allows_a_correlated_tuple_filter_the_context_narrows() {
    // The target has (1, 20), which the projection omits, but Sales[Amount] = 10 already
    // excludes it; KEEPFILTERS makes the effective selection exact, so the guard must allow it.
    let mut model = relationship_model();
    model.tables[0].rows.push(vec![Scalar::Integer(1), Scalar::Integer(20)]);
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(Sales), Sales[Amount] = 10, KEEPFILTERS(TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {2, 20}}), Sales[ProductId], Sales[Amount])))"#,
    )
    .expect("KEEPFILTERS narrows the tuple filter");
    assert_eq!(count.to_number(), Some(1.0));
}

#[test]
fn plain_treatas_intersects_an_earlier_sibling_column_filter() {
    // Sales[Amount] = 10 is a sibling on a TREATAS target column, so the keys intersect and
    // the unprojected (1, 20) target row is not admitted.
    let mut model = relationship_model();
    model.tables[0].rows.push(vec![Scalar::Integer(1), Scalar::Integer(20)]);
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(Sales), Sales[Amount] = 10, TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {2, 20}}), Sales[ProductId], Sales[Amount]))"#,
    )
    .expect("sibling columns intersect");
    assert_eq!(count.to_number(), Some(1.0));
}

#[test]
fn relatedtable_rejects_an_unmapped_argument_without_the_key_column() {
    // VALUES(Sales[Amount]) keeps Sales lineage but has no column map and no ProductId column;
    // positional fallback would read Amount as the key, so the evaluator rejects the argument.
    let model = relationship_model();
    let error = eval_scalar_in(&model, r#"SUMX(Products, COUNTROWS(RELATEDTABLE(VALUES(Sales[Amount]))))"#)
        .expect_err("the argument does not project the relationship key");
    assert!(error.contains("relationship key"), "{error}");
}

#[test]
fn calculate_allows_redundant_same_table_tuple_filters() {
    // Duplicate tuples and tuples varying in one column are exactly representable by
    // independent per-column sets, so the compatibility guard must not reject them.
    let model = relationship_model();
    let duplicate = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(Sales), TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {1, 10}}), Sales[ProductId], Sales[Amount]))"#,
    )
    .expect("duplicate tuples are representable");
    assert_eq!(duplicate.to_number(), Some(1.0));
    let single_varying = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(Sales), TREATAS(DATATABLE("P", INTEGER, "A", INTEGER, {{1, 10}, {2, 10}}), Sales[ProductId], Sales[Amount]))"#,
    )
    .expect("one varying column is representable");
    assert_eq!(single_varying.to_number(), Some(1.0));
}

#[test]
fn relatedtable_rejects_a_projection_without_the_key() {
    let model = relationship_model();
    let error = eval_scalar_in(&model, r#"SUMX(Products, COUNTROWS(RELATEDTABLE(TREATAS(SELECTCOLUMNS({10}, "Amount", 10), Sales[Amount]))))"#)
        .expect_err("an explicit map without the key must not fall back to the physical slot");
    assert!(error.contains("relationship key"), "{error}");
}

#[test]
fn relatedtable_row_frame_replaces_a_same_column_filter() {
    // Context transition gives the row frame precedence over a filter on the same model column:
    // Products[Id] = 2 must not intersect away the Id=1 rows supplied by the ALL iterator.
    // Replacement returns 3 (2 + 1 related Sales rows); intersection would return 0.
    let model = relationship_model();
    let count = eval_scalar_in(&model, r#"CALCULATE(SUMX(ALL(Products), COUNTROWS(RELATEDTABLE(Sales))), Products[Id] = 2)"#)
        .expect("RELATEDTABLE context transition");
    assert_eq!(count.to_number(), Some(3.0));
}

#[test]
fn relatedtable_uses_every_active_row_frame() {
    // The outer Stores frame must restrict the related Sales rows as well as the inner
    // Products frame; otherwise each store iteration counts both stores' rows (2 each, total 4).
    let model = nested_relationship_model();
    let count = eval_scalar_in(&model, r#"SUMX(Stores, SUMX(Products, COUNTROWS(RELATEDTABLE(Sales))))"#)
        .expect("RELATEDTABLE applies every active row frame");
    assert_eq!(count.to_number(), Some(2.0));
}

#[test]
fn treatas_does_not_join_nan_keys() {
    let model = relationship_model();
    let count = eval_scalar_in(&model, r#"COUNTROWS(TREATAS(Weird, Weird[Value]))"#).expect("NaN TREATAS");
    assert!(count.is_blank(), "expected an empty match, got {count:?}");
}

#[test]
fn related_and_relatedtable_navigate_from_a_mixed_table_frame() {
    // The TREATAS projection maps Sales[ProductId] and Other[Key] in one row, so the frame has
    // no single lineage. The Sales key must still drive RELATED (many-to-one to Products) and
    // RELATEDTABLE (one-to-many back to Sales).
    let model = relationship_model();
    let related = eval_scalar_in(
        &model,
        r#"COUNTROWS(FILTER(TREATAS(SELECTCOLUMNS({1}, "ProductId", 1, "Key", 1), Sales[ProductId], Ctx[Key]), RELATED(Products[Name]) = "A"))"#,
    )
    .expect("RELATED from a mixed frame");
    assert_eq!(related, Scalar::Integer(1));
    let related_table = eval_scalar_in(
        &model,
        r#"SUMX(TREATAS(SELECTCOLUMNS({1}, "Id", 1, "Key", 1), Products[Id], Ctx[Key]), SUMX(RELATEDTABLE(Sales), Sales[Amount]))"#,
    )
    .expect("RELATEDTABLE from a mixed frame");
    assert_eq!(related_table.to_number(), Some(40.0));
}

#[test]
fn mixed_table_treatas_context_transition_filters_every_mapped_column() {
    // Each projected row carries Pairs[X] and B[Z]; CALCULATE/measure context transition must
    // turn those mapped columns into filters even though the frame has no single table lineage.
    let summed = eval_scalar(r#"SUMX(TREATAS(Pairs, Pairs[X], B[Z]), CALCULATE(SUM(Pairs[X])))"#).expect("CALCULATE transition");
    assert_eq!(summed.to_number(), Some(3.0));
    let counted = eval_scalar(r#"SUMX(TREATAS(Pairs, Pairs[X], B[Z]), CALCULATE(COUNTROWS(Pairs)))"#).expect("COUNTROWS transition");
    assert_eq!(counted.to_number(), Some(2.0));
}

#[test]
fn treatas_mixed_tables_match_same_table_targets_as_a_tuple() {
    // A contains (1,2) and (2,1); B[Z] contains 10. The row (x=1, y=1, z=10) must not match
    // because no A row has the pair (1,1), even though each column's value is in its domain.
    let miss = eval_table(r#"TREATAS(ROW("x", 1, "y", 1, "z", 10), A[X], A[Y], B[Z])"#).expect("evaluate mixed TREATAS");
    assert!(miss.rows.is_empty(), "expected no match for (1,1,10), got {:?}", miss.rows);
    let hit = eval_table(r#"TREATAS(ROW("x", 1, "y", 2, "z", 10), A[X], A[Y], B[Z])"#).expect("evaluate mixed TREATAS");
    assert_eq!(hit.rows.len(), 1);
    // The other table's domain still filters independently.
    let other_miss = eval_table(r#"TREATAS(ROW("x", 1, "y", 2, "z", 11), A[X], A[Y], B[Z])"#).expect("evaluate mixed TREATAS");
    assert!(other_miss.rows.is_empty(), "expected no match for z=11, got {:?}", other_miss.rows);
}

fn region_model() -> DataModel {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
            ],
            rows: vec![
                vec![Scalar::String("East".into()), Scalar::Integer(10)],
                vec![Scalar::String("West".into()), Scalar::Integer(20)],
                vec![Scalar::String("West".into()), Scalar::Integer(30)],
            ],
        }],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    model
}

#[test]
fn keepfilters_intersects_with_the_inherited_filter_in_both_argument_orders() {
    // KEEPFILTERS keeps the filter context from before the CALCULATE call: the inherited East
    // filter intersects with the KEEPFILTERS argument, and the sibling West predicate narrows
    // the same column, so both argument orders select nothing.
    let model = region_model();
    for source in [
        r#"CALCULATE(CALCULATE(COUNTROWS(Sales), Sales[Region] = "West", KEEPFILTERS(Sales[Region] IN {"East", "West"})), Sales[Region] = "East")"#,
        r#"CALCULATE(CALCULATE(COUNTROWS(Sales), KEEPFILTERS(Sales[Region] IN {"East", "West"}), Sales[Region] = "West"), Sales[Region] = "East")"#,
    ] {
        let count = eval_scalar_in(&model, source).expect("an empty intersection is valid");
        assert!(count.is_blank(), "{source}: expected an empty selection, got {count:?}");
    }
    // Without an inherited filter both orders keep the sibling's West restriction.
    for source in [
        r#"CALCULATE(COUNTROWS(Sales), Sales[Region] = "West", KEEPFILTERS(Sales[Region] IN {"East", "West"}))"#,
        r#"CALCULATE(COUNTROWS(Sales), KEEPFILTERS(Sales[Region] IN {"East", "West"}), Sales[Region] = "West")"#,
    ] {
        let count = eval_scalar_in(&model, source).expect("the sibling restriction survives");
        assert_eq!(count.to_number(), Some(2.0), "{source}: {count:?}");
    }
}

#[test]
fn table_expression_intersects_with_an_earlier_sibling_predicate() {
    // VALUES(Sales[Region]) replaces the column filter like any table expression, but the
    // sibling predicate applied before it still narrows the result to East.
    let model = region_model();
    for source in [
        r#"CALCULATE(COUNTROWS(Sales), Sales[Region] = "East", VALUES(Sales[Region]))"#,
        r#"CALCULATE(COUNTROWS(Sales), VALUES(Sales[Region]), Sales[Region] = "East")"#,
    ] {
        let count = eval_scalar_in(&model, source).expect("the sibling restriction survives");
        assert_eq!(count.to_number(), Some(1.0), "{source}: {count:?}");
    }
}

#[test]
fn tuple_proofs_are_retired_when_their_last_coordinate_is_removed() {
    // The inherited TREATAS proof over (A, B, C) is emptied by T[A] = 3. Removing B and C then
    // leaves the proof without a coordinate, so it must be retired rather than reject the row
    // the removal exposed.
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "T".into(),
            columns: vec![
                ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                ModelColumn { name: "C".into(), data_type: Some("Int64".into()) },
            ],
            rows: vec![
                vec![Scalar::Integer(1), Scalar::Integer(10), Scalar::Integer(0)],
                vec![Scalar::Integer(2), Scalar::Integer(20), Scalar::Integer(0)],
                vec![Scalar::Integer(3), Scalar::Integer(10), Scalar::Integer(1)],
            ],
        }],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(CALCULATE(CALCULATE(COUNTROWS(T), REMOVEFILTERS(T[B], T[C])), T[A] = 3), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, "c", INTEGER, {{1, 10, 0}, {2, 20, 0}}), T[A], T[B], T[C]))"#,
    )
    .expect("removing every proof coordinate retires the proof");
    assert_eq!(count.to_number(), Some(1.0));
}

fn mixed_projection_model() -> DataModel {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "AKey".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "BKey".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(2)],
                    vec![Scalar::Integer(1), Scalar::Integer(3)],
                    vec![Scalar::Integer(2), Scalar::Integer(2)],
                    vec![Scalar::Integer(2), Scalar::Integer(3)],
                ],
            },
            ModelTable {
                name: "A".into(),
                columns: vec![ModelColumn { name: "X".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(2)], vec![Scalar::Integer(3)]],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "T".into(),
                from_column: "AKey".into(),
                to_table: "A".into(),
                to_column: "X".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "BKey".into(),
                to_table: "B".into(),
                to_column: "Y".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    model
}

#[test]
fn calculate_filters_a_mixed_table_projection_by_each_mapped_table() {
    // A mixed-table TREATAS has no single source lineage, but every column maps to its own
    // table; the table filter must be applied to both mapped tables instead of rejected.
    let model = mixed_projection_model();
    let filtered =
        eval_scalar_in(&model, r#"CALCULATE(COUNTROWS(T), FILTER(TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 2}}), A[X], B[Y]), TRUE()))"#)
            .expect("a mixed-table projection is a valid CALCULATE filter");
    assert_eq!(filtered.to_number(), Some(1.0));
    // The selected pairs are preserved: only the T rows pairing (1, 2) and (2, 3) count; the
    // unselected combinations (1, 3) and (2, 2) of the per-column keys are excluded.
    let both = eval_scalar_in(&model, r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 2}, {2, 3}}), A[X], B[Y]))"#)
        .expect("the two-table filter applies");
    assert_eq!(both.to_number(), Some(2.0));
}

#[test]
fn unrelated_date_override_keeps_a_residual_proof() {
    // T[A] = 3 leaves the inherited pair with its B coordinate and an empty accepted set; a
    // time-intelligence override on an unrelated calendar must not retire that residual proof,
    // so the surviving (3, 20) row is still rejected instead of counted.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(10)],
                    vec![Scalar::Integer(2), Scalar::Integer(20)],
                    vec![Scalar::Integer(3), Scalar::Integer(20)],
                ],
            },
            ModelTable {
                name: "Calendar".into(),
                columns: vec![ModelColumn { name: "Date".into(), data_type: Some("DateTime".into()) }],
                rows: vec![vec![Scalar::DateTime(45292.0)], vec![Scalar::DateTime(45293.0)]],
            },
        ],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let error = eval_scalar_in(
        &model,
        r#"CALCULATE(CALCULATE(COUNTROWS(T), T[A] = 3, DATESYTD(Calendar[Date])), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 10}, {2, 20}}), T[A], T[B]))"#,
    )
    .expect_err("the residual proof still guards the selection");
    assert!(error.contains("tuple membership"), "{error}");
}

#[test]
fn mixed_table_projection_keeps_each_table_projection() {
    // The A[X, Y] projection of a mixed-table TREATAS keeps its own proof even though B[Z] is
    // unreachable from A, so the unselected pair (1, 2) is rejected rather than admitted by the
    // independent column keys.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "A".into(),
                columns: vec![
                    ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(1)],
                    vec![Scalar::Integer(2), Scalar::Integer(2)],
                    vec![Scalar::Integer(1), Scalar::Integer(2)],
                ],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
            },
        ],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(A), TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, "z", INTEGER, {{1, 1, 10}, {2, 2, 20}}), A[X], A[Y], B[Z]))"#,
    )
    .expect("the A projection keeps its own correlation");
    assert_eq!(count.to_number(), Some(2.0));
}

#[test]
fn cross_table_projection_counts_the_mapped_pairs() {
    // The complete cross-table filter is enforceable on T (T reaches A and B), so the per-table
    // projection of A must not reject the query: only the rows that map to an accepted pair
    // count.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "A".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)],
                    vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(2)],
                    vec![Scalar::Integer(3), Scalar::Integer(1), Scalar::Integer(2)],
                ],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
            },
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "BId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(10)],
                    vec![Scalar::Integer(2), Scalar::Integer(20)],
                    vec![Scalar::Integer(3), Scalar::Integer(20)],
                ],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "T".into(),
                from_column: "AId".into(),
                to_table: "A".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "BId".into(),
                to_table: "B".into(),
                to_column: "Z".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, "z", INTEGER, {{1, 1, 10}, {2, 2, 20}}), A[X], A[Y], B[Z]))"#,
    )
    .expect("the cross-table filter is enforceable on T");
    assert_eq!(count.to_number(), Some(2.0));
}

#[test]
fn cross_table_projection_uses_the_effective_relationship() {
    // An inactive relationship listed first must not be used to resolve A's coordinate: the
    // active T.AKey -> A[X] link pairs the rows (1, 2) and (2, 3), so both T rows count.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "AKey".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "BKey".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "AlternateAKey".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(2)],
                    vec![Scalar::Integer(2), Scalar::Integer(3), Scalar::Integer(1)],
                ],
            },
            ModelTable {
                name: "A".into(),
                columns: vec![ModelColumn { name: "X".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(2)], vec![Scalar::Integer(3)]],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "T".into(),
                from_column: "AlternateAKey".into(),
                to_table: "A".into(),
                to_column: "X".into(),
                bidirectional: false,
                inactive: true,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "AKey".into(),
                to_table: "A".into(),
                to_column: "X".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "BKey".into(),
                to_table: "B".into(),
                to_column: "Y".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let count = eval_scalar_in(&model, r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 2}, {2, 3}}), A[X], B[Y]))"#)
        .expect("the active relationship resolves the pairs");
    assert_eq!(count.to_number(), Some(2.0));
}

#[test]
fn cross_table_projection_resolves_relationship_chains() {
    // T reaches A through M, so the complete cross-table filter must follow the chain T -> M -> A
    // and exclude (101, 20): the accepted pairs are (1, 1, 10) and (2, 2, 20).
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "A".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)],
                    vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(2)],
                    vec![Scalar::Integer(3), Scalar::Integer(1), Scalar::Integer(2)],
                ],
            },
            ModelTable {
                name: "M".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(101), Scalar::Integer(1)],
                    vec![Scalar::Integer(102), Scalar::Integer(2)],
                    vec![Scalar::Integer(103), Scalar::Integer(3)],
                ],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
            },
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "MId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "BId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(101), Scalar::Integer(10)],
                    vec![Scalar::Integer(102), Scalar::Integer(20)],
                    vec![Scalar::Integer(101), Scalar::Integer(20)],
                    vec![Scalar::Integer(103), Scalar::Integer(20)],
                ],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "T".into(),
                from_column: "MId".into(),
                to_table: "M".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "M".into(),
                from_column: "AId".into(),
                to_table: "A".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "BId".into(),
                to_table: "B".into(),
                to_column: "Z".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, "z", INTEGER, {{1, 1, 10}, {2, 2, 20}}), A[X], A[Y], B[Z]))"#,
    )
    .expect("the chain resolves the complete cross-table filter");
    assert_eq!(count.to_number(), Some(2.0));
}

#[test]
fn cross_table_projection_survives_a_row_iterator() {
    // The outer TREATAS accepts (1,10) and (2,20); iterating ALL(A[X]) replaces the X coordinate
    // and must keep the remaining correlation to B[Z], while the row value 3 disjoint from the
    // proof must yield no rows rather than the widened per-column selection.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "A".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(1)],
                    vec![Scalar::Integer(2), Scalar::Integer(2)],
                    vec![Scalar::Integer(3), Scalar::Integer(3)],
                ],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
            },
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "BId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(10)],
                    vec![Scalar::Integer(1), Scalar::Integer(20)],
                    vec![Scalar::Integer(2), Scalar::Integer(20)],
                    vec![Scalar::Integer(3), Scalar::Integer(20)],
                ],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "T".into(),
                from_column: "AId".into(),
                to_table: "A".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "BId".into(),
                to_table: "B".into(),
                to_column: "Z".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(SUMX(ALL(A[X]), CALCULATE(COUNTROWS(T))), TREATAS(DATATABLE("x", INTEGER, "z", INTEGER, {{1, 10}, {2, 20}}), A[X], B[Z]))"#,
    )
    .expect("the remaining correlation survives the row value");
    assert_eq!(count.to_number(), Some(2.0));
}

#[test]
fn cross_table_projection_rejects_an_ambiguous_chain() {
    // T reaches Region over two equally short chains (T -> Customer -> Region and
    // T -> Store -> Region): neither may be chosen by declaration order.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Region".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "R".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
            },
            ModelTable {
                name: "Customer".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "RegionId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(101), Scalar::Integer(1)], vec![Scalar::Integer(102), Scalar::Integer(2)]],
            },
            ModelTable {
                name: "Store".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "RegionId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(201), Scalar::Integer(1)], vec![Scalar::Integer(202), Scalar::Integer(2)]],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
            },
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "CustomerId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "StoreId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "BId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(101), Scalar::Integer(201), Scalar::Integer(10)],
                    vec![Scalar::Integer(102), Scalar::Integer(202), Scalar::Integer(20)],
                ],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "T".into(),
                from_column: "CustomerId".into(),
                to_table: "Customer".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "Customer".into(),
                from_column: "RegionId".into(),
                to_table: "Region".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "StoreId".into(),
                to_table: "Store".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "Store".into(),
                from_column: "RegionId".into(),
                to_table: "Region".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "BId".into(),
                to_table: "B".into(),
                to_column: "Z".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let error =
        eval_scalar_in(&model, r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("r", INTEGER, "z", INTEGER, {{1, 10}, {2, 20}}), Region[R], B[Z]))"#)
            .expect_err("two equally short chains are ambiguous");
    assert!(error.contains("ambiguous"), "{error}");
}

#[test]
fn cross_table_projection_keeps_case_sensitive_join_keys() {
    // A[Id] holds both "a" and "A"; the join key must not fold them together, so the T row joining
    // "a" tens X = 1 and does not match the accepted pair (2, 20).
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "A".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::String("a".into()), Scalar::Integer(1)], vec![Scalar::String("A".into()), Scalar::Integer(2)]],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
            },
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "AId".into(), data_type: Some("String".into()) },
                    ModelColumn { name: "BId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::String("a".into()), Scalar::Integer(20)]],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "T".into(),
                from_column: "AId".into(),
                to_table: "A".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "BId".into(),
                to_table: "B".into(),
                to_column: "Z".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let count = eval_scalar_in(&model, r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("x", INTEGER, "z", INTEGER, {{1, 10}, {2, 20}}), A[X], B[Z]))"#)
        .expect("the join key stays case-sensitive");
    assert_eq!(count.to_number(), Some(0.0));
}

fn mixed_projection_model_with_observer() -> DataModel {
    let mut model = mixed_projection_model();
    model.tables.push(ModelTable {
        name: "U".into(),
        columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
        rows: vec![vec![Scalar::Integer(1)]],
    });
    model.parse_formulas().expect("model parses");
    model
}

#[test]
fn narrowed_cross_table_proof_stays_row_enforced() {
    // KEEPFILTERS(A[X] = 1) narrows the mixed proof to its B-only residual; the proof must keep
    // row-enforcing T instead of failing validation on B's other key.
    let model = mixed_projection_model();
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(CALCULATE(COUNTROWS(T), KEEPFILTERS(A[X] = 1)), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 2}, {2, 3}}), A[X], B[Y]))"#,
    )
    .expect("the narrowed proof stays row-enforced");
    assert_eq!(count.to_number(), Some(1.0));
}

#[test]
fn relationship_chain_fallback_reads_a_missing_declared_cell_as_blank() {
    // A(Id, X) rows [1] and [2, 2]: the short row forces the row-scan fallback, where the missing
    // X cell is BLANK. The accepted pairs (BLANK, 10) and (2, 20) must count both fact rows; a
    // full-width blank row exercises the storage path with the same result.
    let build = |short: bool| {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![
                        if short { vec![Scalar::Integer(1)] } else { vec![Scalar::Integer(1), Scalar::Blank] },
                        vec![Scalar::Integer(2), Scalar::Integer(2)],
                    ],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
                },
                ModelTable {
                    name: "T".into(),
                    columns: vec![
                        ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "BId".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2), Scalar::Integer(20)]],
                },
            ],
            relationships: vec![
                Relationship {
                    from_table: "T".into(),
                    from_column: "AId".into(),
                    to_table: "A".into(),
                    to_column: "Id".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "T".into(),
                    from_column: "BId".into(),
                    to_table: "B".into(),
                    to_column: "Y".into(),
                    bidirectional: false,
                    inactive: false,
                },
            ],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    for short in [true, false] {
        let count = eval_scalar_in(
            &build(short),
            r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{BLANK(), 10}, {2, 20}}), A[X], B[Y]))"#,
        )
        .unwrap_or_else(|error| panic!("short={short}: {error}"));
        assert_eq!(count.to_number(), Some(2.0), "short={short}");
    }
}

#[test]
fn zero_coordinate_mixed_proof_keeps_matching_rows_in_both_row_contexts() {
    // Sibling predicates A[X] = 1, B[Y] = 2 project both coordinates of the mixed proof away and
    // leave its accepted empty tuple; matching rows must be kept, with or without a row iterator
    // over the unrelated U table.
    let model = mixed_projection_model_with_observer();
    let direct = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 2}, {2, 3}}), A[X], B[Y]), A[X] = 1, B[Y] = 2)"#,
    )
    .expect("direct evaluation");
    let nested = eval_scalar_in(
        &model,
        r#"CALCULATE(SUMX(U, CALCULATE(COUNTROWS(T))), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 2}, {2, 3}}), A[X], B[Y]), A[X] = 1, B[Y] = 2)"#,
    )
    .expect("nested evaluation");
    let exact = eval_scalar_in(
        &model,
        r#"CALCULATE(CALCULATE(COUNTROWS(T), A[X] = 1, B[Y] = 2), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 2}, {2, 3}}), A[X], B[Y]))"#,
    )
    .expect("exact nested form");
    assert_eq!(direct.to_number(), Some(1.0));
    assert_eq!(nested.to_number(), Some(1.0));
    assert_eq!(exact.to_number(), Some(1.0));
}

#[test]
fn unsatisfied_zero_coordinate_proof_leaves_an_unrelated_table_intact() {
    // Sibling predicates A[X] = 2 and B[Y] = 2 project both coordinates of the mixed proof away and
    // leave no accepted tuple: the tables the proof owned (A, B) and the fact table T that reaches
    // them are rejected, while the unrelated observer U keeps its single row.
    let model = mixed_projection_model_with_observer();
    let source = |table: &str| {
        format!(
            r#"CALCULATE(COUNTROWS({table}), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{{{1, 2}}, {{2, 3}}}}), A[X], B[Y]), A[X] = 2, B[Y] = 2)"#
        )
    };
    let observer = eval_scalar_in(&model, &source("U")).expect("observer evaluation");
    assert_eq!(observer.to_number(), Some(1.0), "the unrelated table keeps its rows");
    for table in ["A", "B", "T"] {
        let affected = eval_scalar_in(&model, &source(table)).unwrap_or_else(|error| panic!("{table}: {error}"));
        assert_eq!(affected.to_number(), Some(0.0), "{table} is still rejected");
    }
}

#[test]
fn unrelated_row_transition_keeps_an_unsatisfied_zero_coordinate_proof() {
    // Sibling predicates A[X] = 2, B[Y] = 2 leave the mixed proof with no accepted tuple; a row
    // transition over the unrelated U iterator must not delete that proof and admit (2, 2).
    let model = mixed_projection_model_with_observer();
    for source in [
        r#"CALCULATE(CALCULATE(COUNTROWS(T)), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 2}, {2, 3}}), A[X], B[Y]), A[X] = 2, B[Y] = 2)"#,
        r#"CALCULATE(SUMX(U, CALCULATE(COUNTROWS(T))), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 2}, {2, 3}}), A[X], B[Y]), A[X] = 2, B[Y] = 2)"#,
    ] {
        let count = eval_scalar_in(&model, source).unwrap_or_else(|error| panic!("{source}: {error}"));
        assert_eq!(count.to_number(), Some(0.0), "{source}");
    }
}

#[test]
fn inherited_replacements_supersede_the_whole_pair_in_both_forms() {
    // T[A] = 3 and T[B] = 10 are predicates of the inner CALCULATE: they replace every column of
    // the inherited TREATAS pair, so the pair no longer constrains the selection whether or not
    // the expression is nested inside an unrelated row iterator.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "C".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(10), Scalar::Integer(0)],
                    vec![Scalar::Integer(2), Scalar::Integer(20), Scalar::Integer(0)],
                    vec![Scalar::Integer(3), Scalar::Integer(10), Scalar::Integer(1)],
                ],
            },
            ModelTable {
                name: "U".into(),
                columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)]],
            },
        ],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let direct = eval_scalar_in(
        &model,
        r#"CALCULATE(CALCULATE(COUNTROWS(T), T[A] = 3, T[B] = 10, T[C] = 1), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 10}, {2, 20}}), T[A], T[B]))"#,
    )
    .expect("inherited replacement predicates supersede the pair");
    let nested = eval_scalar_in(
        &model,
        r#"CALCULATE(SUMX(U, CALCULATE(COUNTROWS(T), T[A] = 3, T[B] = 10, T[C] = 1)), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 10}, {2, 20}}), T[A], T[B]))"#,
    )
    .expect("the row iterator agrees");
    assert_eq!(direct.to_number(), Some(1.0));
    assert_eq!(nested.to_number(), Some(1.0));
}

#[test]
fn complete_reachability_precedes_ambiguity_rejection() {
    // T reaches Region over two equally short chains but cannot reach the unrelated B[Z]; the
    // complete proof therefore does not constrain T, and target order must not turn that into an
    // ambiguity error.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Region".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "R".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
            },
            ModelTable {
                name: "Customer".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "RegionId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(101), Scalar::Integer(1)], vec![Scalar::Integer(102), Scalar::Integer(2)]],
            },
            ModelTable {
                name: "Store".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "RegionId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(201), Scalar::Integer(1)], vec![Scalar::Integer(202), Scalar::Integer(2)]],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
            },
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "CustomerId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "StoreId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(101), Scalar::Integer(201)], vec![Scalar::Integer(102), Scalar::Integer(202)]],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "T".into(),
                from_column: "CustomerId".into(),
                to_table: "Customer".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "Customer".into(),
                from_column: "RegionId".into(),
                to_table: "Region".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "StoreId".into(),
                to_table: "Store".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "Store".into(),
                from_column: "RegionId".into(),
                to_table: "Region".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    for source in [
        r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("r", INTEGER, "z", INTEGER, {{1, 10}, {2, 20}}), Region[R], B[Z]))"#,
        r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("z", INTEGER, "r", INTEGER, {{10, 1}, {20, 2}}), B[Z], Region[R]))"#,
    ] {
        let count = eval_scalar_in(&model, source).unwrap_or_else(|error| panic!("{source}: {error}"));
        assert_eq!(count.to_number(), Some(2.0), "{source}");
    }
    // With T → B present, T reaches every target and the two equally short chains stay ambiguous.
    model.relationships.push(Relationship {
        from_table: "T".into(),
        from_column: "StoreId".into(),
        to_table: "B".into(),
        to_column: "Z".into(),
        bidirectional: false,
        inactive: false,
    });
    model.parse_formulas().expect("model parses");
    let error =
        eval_scalar_in(&model, r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("r", INTEGER, "z", INTEGER, {{1, 10}, {2, 20}}), Region[R], B[Z]))"#)
            .expect_err("ambiguous when every target is reachable");
    assert!(error.contains("ambiguous"), "{error}");
}

#[test]
fn relationship_chain_frontier_stays_bounded_by_tables() {
    // Two tables per level, each linking to both tables of the next level: the number of paths
    // doubles per level while the table count grows linearly. Resolving an unreachable target
    // must stay bounded by the table count instead of expanding every path.
    let levels = 17;
    let mut tables = vec![ModelTable {
        name: "T".into(),
        columns: vec![ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) }],
        rows: vec![vec![Scalar::Integer(1)]],
    }];
    let mut relationships = Vec::new();
    for level in 1..=levels {
        for branch in 0..2 {
            tables.push(ModelTable {
                name: format!("L{level}_{branch}"),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Key".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)]],
            });
        }
    }
    for branch in 0..2 {
        relationships.push(Relationship {
            from_table: "T".into(),
            from_column: "Key".into(),
            to_table: format!("L1_{branch}"),
            to_column: "Id".into(),
            bidirectional: false,
            inactive: false,
        });
    }
    for level in 1..levels {
        for from_branch in 0..2 {
            for to_branch in 0..2 {
                relationships.push(Relationship {
                    from_table: format!("L{level}_{from_branch}"),
                    from_column: "Key".into(),
                    to_table: format!("L{}_{to_branch}", level + 1),
                    to_column: "Id".into(),
                    bidirectional: false,
                    inactive: false,
                });
            }
        }
    }
    for target in 0..2 {
        tables.push(ModelTable {
            name: format!("Target{target}"),
            columns: vec![ModelColumn { name: "V".into(), data_type: Some("Int64".into()) }],
            rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
        });
    }
    let mut model = DataModel { tables, relationships, measures: vec![] };
    model.parse_formulas().expect("model parses");
    // Two non-Cartesian tuples record the enforced proof whose unreachable targets drive the
    // chain search from every model table.
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 1}, {2, 2}}), Target0[V], Target1[V]))"#,
    )
    .expect("an unreachable target must not explode the search");
    assert_eq!(count.to_number(), Some(1.0));
}

#[test]
fn duplicate_one_side_keys_match_complete_related_rows() {
    // A.Id = 1 repeats with (X, Y) = (1, 2) and (2, 1); the accepted tuples for Z = 10 contain
    // (1, 1) and (2, 2) — present for Id = 2, not for Id = 1 — so the fact row keyed to Id = 1
    // must not match through a coordinate-wise union of Id = 1's rows. The short-row variant
    // forces the row-scan fallback.
    let build = |short: bool| {
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(2)],
                        vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(1)],
                        vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::Integer(1)],
                        vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(2)],
                    ],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
                },
                ModelTable {
                    name: "T".into(),
                    columns: vec![
                        ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "BId".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: if short {
                        vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2)]]
                    } else {
                        vec![vec![Scalar::Integer(1), Scalar::Integer(10)]]
                    },
                },
            ],
            relationships: vec![
                Relationship {
                    from_table: "T".into(),
                    from_column: "AId".into(),
                    to_table: "A".into(),
                    to_column: "Id".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "T".into(),
                    from_column: "BId".into(),
                    to_table: "B".into(),
                    to_column: "Z".into(),
                    bidirectional: false,
                    inactive: false,
                },
            ],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    for short in [false, true] {
        let count = eval_scalar_in(
            &build(short),
            r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, "z", INTEGER, {{1, 1, 10}, {2, 2, 10}, {1, 2, 20}, {2, 1, 20}}), A[X], A[Y], B[Z]))"#,
        )
        .unwrap_or_else(|error| panic!("short={short}: {error}"));
        assert_eq!(count.to_number(), Some(0.0), "short={short}");
    }
}

#[test]
fn reachable_cross_table_projection_survives_an_unreachable_target() {
    // T reaches A[X] and C[W] uniquely but cannot reach Unrelated[Z]; the accepted triples
    // project onto (A[X], C[W]) = {(1, 10), (2, 20)}, so the cross pair (1, 20) must be
    // rejected in either target order instead of the whole proof being dropped.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "A".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
            },
            ModelTable {
                name: "C".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "W".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2), Scalar::Integer(20)]],
            },
            ModelTable {
                name: "Unrelated".into(),
                columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(100)], vec![Scalar::Integer(200)]],
            },
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "CId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(1)],
                    vec![Scalar::Integer(1), Scalar::Integer(2)],
                    vec![Scalar::Integer(2), Scalar::Integer(2)],
                ],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "T".into(),
                from_column: "AId".into(),
                to_table: "A".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "CId".into(),
                to_table: "C".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    for source in [
        r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("x", INTEGER, "w", INTEGER, "z", INTEGER, {{1, 10, 100}, {2, 20, 200}}), A[X], C[W], Unrelated[Z]))"#,
        r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("z", INTEGER, "x", INTEGER, "w", INTEGER, {{100, 1, 10}, {200, 2, 20}}), Unrelated[Z], A[X], C[W]))"#,
    ] {
        let count = eval_scalar_in(&model, source).unwrap_or_else(|error| panic!("{source}: {error}"));
        assert_eq!(count.to_number(), Some(2.0), "{source}");
    }
}

#[test]
fn multi_chain_candidates_are_matched_without_cartesian_expansion() {
    // Two independent duplicate-key one-side chains each contribute N candidates for one fact
    // row; a Cartesian candidate expansion would visit N^2 combinations per row. The indexed
    // matcher intersects accepted-tuple indexes instead, so the row is rejected in O(N) work.
    let n: i64 = 250;
    let build = |short: bool| {
        let side_rows = || -> Vec<Vec<Scalar>> {
            // N candidate rows join the fact row (Id=1); N extra rows keep the off-diagonal
            // accepted tuples valid in the target domains without joining the fact row.
            let mut rows: Vec<Vec<Scalar>> = (1..=n).map(|value| vec![Scalar::Integer(1), Scalar::Integer(value)]).collect();
            rows.extend((1..=n).map(|value| vec![Scalar::Integer(2), Scalar::Integer(n + value)]));
            rows
        };
        let mut t_rows = vec![vec![Scalar::Integer(1), Scalar::Integer(1)]];
        if short {
            t_rows.push(vec![Scalar::Integer(2)]);
        }
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: side_rows(),
                },
                ModelTable {
                    name: "C".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "W".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: side_rows(),
                },
                ModelTable {
                    name: "T".into(),
                    columns: vec![
                        ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "CId".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: t_rows,
                },
            ],
            relationships: vec![
                Relationship {
                    from_table: "T".into(),
                    from_column: "AId".into(),
                    to_table: "A".into(),
                    to_column: "Id".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "T".into(),
                    from_column: "CId".into(),
                    to_table: "C".into(),
                    to_column: "Id".into(),
                    bidirectional: false,
                    inactive: false,
                },
            ],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    // Each accepted tuple pairs a candidate value with an extra value, so no accepted tuple is a
    // candidate X×W pair; the N candidates survive the marginal filters until tuple matching.
    let mut tuples = Vec::with_capacity(2 * n as usize);
    for value in 1..=n {
        let extra = n + value;
        tuples.push(format!("{{{value}, {extra}}}"));
        tuples.push(format!("{{{extra}, {value}}}"));
    }
    let source = format!(r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("x", INTEGER, "w", INTEGER, {{{}}}), A[X], C[W]))"#, tuples.join(", "));
    for short in [false, true] {
        let count = eval_scalar_in(&build(short), &source).unwrap_or_else(|error| panic!("short={short}: {error}"));
        assert_eq!(count.to_number(), Some(0.0), "short={short}");
    }
}

#[test]
fn multiple_ambiguous_targets_still_report_ambiguity() {
    // T reaches A[X] over two equally short chains (T -> L1/L2 -> A) and B[Y] over two equally
    // short chains (T -> R1/R2 -> B). Every reachable target is ambiguous, so the correlated
    // proof must be refused instead of dropped.
    let side = |name: &str, ids: (i64, i64), parents: (i64, i64)| ModelTable {
        name: name.into(),
        columns: vec![
            ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "ParentId".into(), data_type: Some("Int64".into()) },
        ],
        rows: vec![vec![Scalar::Integer(ids.0), Scalar::Integer(parents.0)], vec![Scalar::Integer(ids.1), Scalar::Integer(parents.1)]],
    };
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "A".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2), Scalar::Integer(20)]],
            },
            side("L1", (11, 12), (1, 2)),
            side("L2", (21, 22), (1, 2)),
            side("R1", (31, 32), (1, 2)),
            side("R2", (41, 42), (1, 2)),
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "L1Key".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "L2Key".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "R1Key".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "R2Key".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(11), Scalar::Integer(21), Scalar::Integer(31), Scalar::Integer(41)],
                    vec![Scalar::Integer(12), Scalar::Integer(22), Scalar::Integer(32), Scalar::Integer(42)],
                ],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "T".into(),
                from_column: "L1Key".into(),
                to_table: "L1".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "L2Key".into(),
                to_table: "L2".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "L1".into(),
                from_column: "ParentId".into(),
                to_table: "A".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "L2".into(),
                from_column: "ParentId".into(),
                to_table: "A".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "R1Key".into(),
                to_table: "R1".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "R2Key".into(),
                to_table: "R2".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "R1".into(),
                from_column: "ParentId".into(),
                to_table: "B".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "R2".into(),
                from_column: "ParentId".into(),
                to_table: "B".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let error = eval_scalar_in(&model, r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, {{1, 10}, {2, 20}}), A[X], B[Y]))"#)
        .expect_err("two ambiguous reachable targets must be refused");
    assert!(error.contains("ambiguous"), "{error}");
}

#[test]
fn cartesian_complete_ambiguous_projection_is_not_rejected() {
    // T reaches A[X] and A[Y] through two equally short chains (T -> L1/L2 -> A), while B[Z]
    // is unrelated. The accepted tuples project onto A(X,Y) as the full Cartesian product of
    // {1,2}x{1,2}, which the per-column filters already represent, so ambiguity must not error.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "A".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)],
                    vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(2)],
                    vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(1)],
                    vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(2)],
                ],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
            },
            ModelTable {
                name: "L1".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "ParentId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(11), Scalar::Integer(1)]],
            },
            ModelTable {
                name: "L2".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "ParentId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(21), Scalar::Integer(1)]],
            },
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "L1Key".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "L2Key".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(11), Scalar::Integer(21)], vec![Scalar::Integer(11), Scalar::Integer(21)]],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "T".into(),
                from_column: "L1Key".into(),
                to_table: "L1".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "L2Key".into(),
                to_table: "L2".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "L1".into(),
                from_column: "ParentId".into(),
                to_table: "A".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "L2".into(),
                from_column: "ParentId".into(),
                to_table: "A".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, "z", INTEGER, {{1, 1, 10}, {1, 2, 10}, {2, 1, 20}, {2, 2, 20}}), A[X], A[Y], B[Z]))"#,
    )
    .expect("a Cartesian-complete reachable projection has no correlation to lose");
    assert_eq!(count.to_number(), Some(2.0));

    // The four full tuples project onto only the diagonal pairs (1,1)/(2,2); counting full
    // tuples instead of distinct reachable projections would wrongly treat that as complete.
    let error = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, "z", INTEGER, {{1, 1, 10}, {1, 1, 20}, {2, 2, 10}, {2, 2, 20}}), A[X], A[Y], B[Z]))"#,
    )
    .expect_err("correlated reachable projections must still be refused");
    assert!(error.contains("ambiguous"), "{error}");
}

#[test]
fn time_intelligence_predicate_does_not_override_outer_filters() {
    // A date call inside a FILTER predicate is not a date-window table filter: the emitted Date
    // column must not trigger the date-dimension override that drops the inherited Channel
    // filter on the same table. Only the web rows should count.
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Facts".into(),
            columns: vec![
                ModelColumn { name: "Channel".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Date".into(), data_type: Some("DateTime".into()) },
            ],
            rows: vec![
                vec![Scalar::String("web".into()), Scalar::DateTime(45293.0)],
                vec![Scalar::String("store".into()), Scalar::DateTime(45293.0)],
                vec![Scalar::String("web".into()), Scalar::DateTime(45294.0)],
            ],
        }],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(CALCULATE(COUNTROWS(Facts), FILTER(VALUES(Facts[Date]), COUNTROWS(DATESMTD(Facts[Date])) > 0)), Facts[Channel] = "web")"#,
    )
    .expect("the predicate date call is not a table date override");
    assert_eq!(count.to_number(), Some(2.0));
}

#[test]
fn duplicate_full_tuples_do_not_hide_correlated_ambiguous_projection() {
    // Two ambiguous diamonds reach A[X] and B[Y] while C[Z] is unrelated. Four full tuples
    // project onto only (1,10) and (2,20), so removing projection deduplication would compare
    // 4 full tuples against 4 Cartesian combinations and wrongly skip the ambiguity error.
    let side = |name: &str, ids: (i64, i64), parents: (i64, i64)| ModelTable {
        name: name.into(),
        columns: vec![
            ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "ParentId".into(), data_type: Some("Int64".into()) },
        ],
        rows: vec![vec![Scalar::Integer(ids.0), Scalar::Integer(parents.0)], vec![Scalar::Integer(ids.1), Scalar::Integer(parents.1)]],
    };
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "A".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![
                    ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(10)], vec![Scalar::Integer(2), Scalar::Integer(20)]],
            },
            ModelTable {
                name: "C".into(),
                columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(0)], vec![Scalar::Integer(1)]],
            },
            side("L1", (11, 12), (1, 2)),
            side("L2", (21, 22), (1, 2)),
            side("R1", (31, 32), (1, 2)),
            side("R2", (41, 42), (1, 2)),
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "L1Key".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "L2Key".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "R1Key".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "R2Key".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(11), Scalar::Integer(21), Scalar::Integer(31), Scalar::Integer(41)],
                    vec![Scalar::Integer(12), Scalar::Integer(22), Scalar::Integer(32), Scalar::Integer(42)],
                ],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "T".into(),
                from_column: "L1Key".into(),
                to_table: "L1".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "L2Key".into(),
                to_table: "L2".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "L1".into(),
                from_column: "ParentId".into(),
                to_table: "A".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "L2".into(),
                from_column: "ParentId".into(),
                to_table: "A".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "R1Key".into(),
                to_table: "R1".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "R2Key".into(),
                to_table: "R2".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "R1".into(),
                from_column: "ParentId".into(),
                to_table: "B".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "R2".into(),
                from_column: "ParentId".into(),
                to_table: "B".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let error = eval_scalar_in(
        &model,
        r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, "z", INTEGER, {{1, 10, 0}, {1, 10, 1}, {2, 20, 0}, {2, 20, 1}}), A[X], B[Y], C[Z]))"#,
    )
    .expect_err("duplicate full tuples must not hide the correlated projection");
    assert!(error.contains("ambiguous"), "{error}");
}

#[test]
fn chain_lookup_uses_rows_retained_by_the_filter_context() {
    // A(Id,X,Keep) = (1,1,0),(1,2,1): A[Keep] = 1 excludes the row that supplies X = 1, so the
    // accepted pair (1,1) must not match T's (AId=1,BId=1) through the excluded row. Covered in
    // the storage and row-scan paths, both filter argument orders, and the physically reduced
    // model.
    let build = |short: bool, reduced: bool| {
        let mut a_rows = Vec::new();
        if !reduced {
            a_rows.push(vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(0)]);
        }
        a_rows.push(vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(1)]);
        if short {
            a_rows.push(vec![Scalar::Integer(3)]);
        }
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Keep".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: a_rows,
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "T".into(),
                    columns: vec![
                        ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "BId".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)]],
                },
            ],
            relationships: vec![
                Relationship {
                    from_table: "T".into(),
                    from_column: "AId".into(),
                    to_table: "A".into(),
                    to_column: "Id".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "T".into(),
                    from_column: "BId".into(),
                    to_table: "B".into(),
                    to_column: "Y".into(),
                    bidirectional: false,
                    inactive: false,
                },
            ],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    for short in [false, true] {
        for reduced in [false, true] {
            let model = build(short, reduced);
            for source in [
                r#"CALCULATE(COUNTROWS(T), A[Keep] = 1, TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, {{1, 1}, {2, 2}}), A[X], B[Y]))"#,
                r#"CALCULATE(COUNTROWS(T), TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, {{1, 1}, {2, 2}}), A[X], B[Y]), A[Keep] = 1)"#,
            ] {
                let count = eval_scalar_in(&model, source).unwrap_or_else(|error| panic!("short={short} reduced={reduced} {source}: {error}"));
                assert_eq!(count.to_number(), Some(0.0), "short={short} reduced={reduced} {source}");
            }
        }
    }
}

#[test]
fn tuple_proof_chain_lookup_respects_other_enforced_proofs() {
    // A(Id,X,Y,V) = (1,1,1,1),(1,1,2,2),(1,2,1,2); B(Y) = 1,2; C(Z) = 10,20; T(AId,BId) = (1,1).
    // The first TREATAS enforces A(X,Y) = {(1,2),(2,1)}, excluding A's first row. The second
    // proof's chain lookup for A[V] must not read V = 1 from that excluded row, so T is empty,
    // matching the model with A's first row physically removed. Covered in the storage and scan
    // paths, both argument orders, and the physically reduced model.
    let build = |short: bool, reduced: bool| {
        let mut a_rows = Vec::new();
        if !reduced {
            a_rows.push(vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)]);
        }
        a_rows.push(vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(2)]);
        a_rows.push(vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(1), Scalar::Integer(2)]);
        if short {
            a_rows.push(vec![Scalar::Integer(9)]);
        }
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "V".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: a_rows,
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "C".into(),
                    columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
                },
                ModelTable {
                    name: "T".into(),
                    columns: vec![
                        ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "BId".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)]],
                },
            ],
            relationships: vec![
                Relationship {
                    from_table: "T".into(),
                    from_column: "AId".into(),
                    to_table: "A".into(),
                    to_column: "Id".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "T".into(),
                    from_column: "BId".into(),
                    to_table: "B".into(),
                    to_column: "Y".into(),
                    bidirectional: false,
                    inactive: false,
                },
            ],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    let first = r#"TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, "z", INTEGER, {{1, 2, 10}, {2, 1, 20}}), A[X], A[Y], C[Z])"#;
    let second = r#"TREATAS(DATATABLE("v", INTEGER, "y", INTEGER, {{1, 1}, {2, 2}}), A[V], B[Y])"#;
    for short in [false, true] {
        for reduced in [false, true] {
            let model = build(short, reduced);
            for source in [format!("CALCULATE(COUNTROWS(T), {first}, {second})"), format!("CALCULATE(COUNTROWS(T), {second}, {first})")] {
                let count = eval_scalar_in(&model, &source).unwrap_or_else(|error| panic!("short={short} reduced={reduced} {source}: {error}"));
                assert_eq!(count.to_number(), Some(0.0), "short={short} reduced={reduced} {source}");
            }
        }
    }
}

#[test]
fn bidirectional_reverse_flow_applies_proof_filter() {
    // A(Id) = 1,2; T(AId,X,BId) = (1,1,1),(2,2,1); B(Y) = 1,2; T[AId] -> A[Id] is bidirectional.
    // TREATAS {(1,1),(2,2)} on T[X],B[Y] removes T's second row (B.Y=1 does not pair with X=2)
    // although the marginal filters T[X]={1,2} and B[Y]={1,2} keep it. The surviving T key AId=1
    // must propagate back to A, so COUNTROWS(A)=1, in the storage and ragged scan paths.
    let build = |short: bool| {
        let mut t_rows =
            vec![vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(1)]];
        if short {
            t_rows.push(vec![Scalar::Integer(9)]);
        }
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
                },
                ModelTable {
                    name: "T".into(),
                    columns: vec![
                        ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "BId".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: t_rows,
                },
            ],
            relationships: vec![
                Relationship {
                    from_table: "T".into(),
                    from_column: "AId".into(),
                    to_table: "A".into(),
                    to_column: "Id".into(),
                    bidirectional: true,
                    inactive: false,
                },
                Relationship {
                    from_table: "T".into(),
                    from_column: "BId".into(),
                    to_table: "B".into(),
                    to_column: "Y".into(),
                    bidirectional: false,
                    inactive: false,
                },
            ],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    let filter = r#"TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, {{1, 1}, {2, 2}}), T[X], B[Y])"#;
    for short in [false, true] {
        let model = build(short);
        for (source, expected) in [
            (format!("CALCULATE(COUNTROWS(T), {filter})"), 1.0),
            (format!("CALCULATE(COUNTROWS(A), {filter})"), 1.0),
            (format!("CALCULATE(COUNTROWS(B), {filter})"), 2.0),
        ] {
            let count = eval_scalar_in(&model, &source).unwrap_or_else(|error| panic!("short={short} {source}: {error}"));
            assert_eq!(count.to_number(), Some(expected), "short={short} {source}");
        }
    }
}

#[test]
fn context_transition_applies_every_active_row_frame_to_measures() {
    // Four store/product sales rows of 10 each. Both the measure reference and RELATEDTABLE must
    // apply the outer Stores and inner Products row frames, so each store/product pair counts its
    // own row: 4 * 10 = 40 rather than 80 for the innermost frame alone.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Stores".into(),
                columns: vec![ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
            },
            ModelTable {
                name: "Products".into(),
                columns: vec![ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
            },
            ModelTable {
                name: "Sales".into(),
                columns: vec![
                    ModelColumn { name: "StoreId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "ProductId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![
                    vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(10)],
                    vec![Scalar::Integer(1), Scalar::Integer(2), Scalar::Integer(10)],
                    vec![Scalar::Integer(2), Scalar::Integer(1), Scalar::Integer(10)],
                    vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(10)],
                ],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "Sales".into(),
                from_column: "StoreId".into(),
                to_table: "Stores".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "Sales".into(),
                from_column: "ProductId".into(),
                to_table: "Products".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![Measure {
            name: "Revenue".into(),
            formula: "SUM(Sales[Amount])".into(),
            table: Some("Sales".into()),
            format: None,
            expr: None,
        }],
    };
    model.parse_formulas().expect("model parses");
    let measure = eval_scalar_in(&model, r#"SUMX(Stores, SUMX(Products, [Revenue]))"#).expect("measure context transition");
    assert_eq!(measure.to_number(), Some(40.0));
    let related_table =
        eval_scalar_in(&model, r#"SUMX(Stores, SUMX(Products, SUMX(RELATEDTABLE(Sales), Sales[Amount])))"#).expect("RELATEDTABLE transition");
    assert_eq!(related_table.to_number(), Some(40.0));
}

#[test]
fn proof_filtered_rows_propagate_over_bidirectional_reverse_flow() {
    // A(Id,X,Y) = (1,1,1),(2,2,2),(3,1,2); F(AId,DId) = (1,1),(2,2),(3,3); D(Id,Pad) = 1,2,3;
    // F[AId] -> A[Id] default and F[DId] <-> D[Id] bidirectional. TREATAS {(1,1),(2,2)} on
    // A[X],A[Y] (with unrelated B[Z]) excludes A's third row, then F's third row, then D's third
    // row through the reverse bidirectional edge: COUNTROWS(D) = 2 in both the short-row scan
    // fallback and the explicitly padded storage path.
    let build = |padded: bool| {
        let d_rows = if padded {
            vec![vec![Scalar::Integer(1), Scalar::Blank], vec![Scalar::Integer(2), Scalar::Blank], vec![Scalar::Integer(3), Scalar::Blank]]
        } else {
            vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)], vec![Scalar::Integer(3)]]
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)],
                        vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(2)],
                        vec![Scalar::Integer(3), Scalar::Integer(1), Scalar::Integer(2)],
                    ],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
                },
                ModelTable {
                    name: "F".into(),
                    columns: vec![
                        ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "DId".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(1)],
                        vec![Scalar::Integer(2), Scalar::Integer(2)],
                        vec![Scalar::Integer(3), Scalar::Integer(3)],
                    ],
                },
                ModelTable {
                    name: "D".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Pad".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: d_rows,
                },
            ],
            relationships: vec![
                Relationship {
                    from_table: "F".into(),
                    from_column: "AId".into(),
                    to_table: "A".into(),
                    to_column: "Id".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "F".into(),
                    from_column: "DId".into(),
                    to_table: "D".into(),
                    to_column: "Id".into(),
                    bidirectional: true,
                    inactive: false,
                },
            ],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    let source =
        r#"CALCULATE(COUNTROWS(D), TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, "z", INTEGER, {{1, 1, 10}, {2, 2, 20}}), A[X], A[Y], B[Z]))"#;
    for padded in [false, true] {
        let model = build(padded);
        let count = eval_scalar_in(&model, source).unwrap_or_else(|error| panic!("padded={padded}: {error}"));
        assert_eq!(count.to_number(), Some(2.0), "padded={padded}");
    }
}

#[test]
fn context_transition_resolves_overlapping_frame_values_before_proof_projection() {
    // A[X]={1,2}, B[Y]={2,3}, T(AKey,BKey)={(1,2),(2,3)} with TREATAS pairs (1,2),(2,3)
    // inherited. Both row frames map A[X]; the inner A[X]=2 must replace the outer A[X]=1 before
    // the proof is projected, so B[Y]=3 survives and the (2,3) row counts as 1 instead of BLANK.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "T".into(),
                columns: vec![
                    ModelColumn { name: "AKey".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "BKey".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(2)], vec![Scalar::Integer(2), Scalar::Integer(3)]],
            },
            ModelTable {
                name: "A".into(),
                columns: vec![ModelColumn { name: "X".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)]],
            },
            ModelTable {
                name: "B".into(),
                columns: vec![ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(2)], vec![Scalar::Integer(3)]],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "T".into(),
                from_column: "AKey".into(),
                to_table: "A".into(),
                to_column: "X".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "T".into(),
                from_column: "BKey".into(),
                to_table: "B".into(),
                to_column: "Y".into(),
                bidirectional: false,
                inactive: false,
            },
        ],
        measures: vec![Measure { name: "N".into(), formula: "COUNTROWS(T)".into(), table: Some("T".into()), format: None, expr: None }],
    };
    model.parse_formulas().expect("model parses");
    let count = eval_scalar_in(
        &model,
        r#"CALCULATE(SUMX(TREATAS({1}, A[X]), SUMX(TREATAS({2}, A[X]), [N])), TREATAS(DATATABLE("a", INTEGER, "b", INTEGER, {{1, 2}, {2, 3}}), A[X], B[Y]))"#,
    )
    .expect("overlapping row frames");
    assert_eq!(count.to_number(), Some(1.0));
}

#[test]
fn proof_only_filter_context_propagates_over_bidirectional_reverse_flow() {
    // A public FilterContext can carry an enforced A[X,Y]={(1,1),(2,2)} proof without per-column
    // keys. The fixed point still filters A and F, and F counts as a filter source so the
    // bidirectional F <-> D edge propagates the surviving keys: COUNTROWS(D)=2 in both paths.
    let build = |padded: bool| {
        let d_rows = if padded {
            vec![vec![Scalar::Integer(1), Scalar::Blank], vec![Scalar::Integer(2), Scalar::Blank], vec![Scalar::Integer(3), Scalar::Blank]]
        } else {
            vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)], vec![Scalar::Integer(3)]]
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)],
                        vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(2)],
                        vec![Scalar::Integer(3), Scalar::Integer(1), Scalar::Integer(2)],
                    ],
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Z".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
                },
                ModelTable {
                    name: "F".into(),
                    columns: vec![
                        ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "DId".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(1)],
                        vec![Scalar::Integer(2), Scalar::Integer(2)],
                        vec![Scalar::Integer(3), Scalar::Integer(3)],
                    ],
                },
                ModelTable {
                    name: "D".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Pad".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: d_rows,
                },
            ],
            relationships: vec![
                Relationship {
                    from_table: "F".into(),
                    from_column: "AId".into(),
                    to_table: "A".into(),
                    to_column: "Id".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "F".into(),
                    from_column: "DId".into(),
                    to_table: "D".into(),
                    to_column: "Id".into(),
                    bidirectional: true,
                    inactive: false,
                },
            ],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    for padded in [false, true] {
        let model = build(padded);
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("COUNTROWS(D)").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let mut filters = FilterContext::default();
        filters.tuple_filters.push(TupleFilter {
            targets: vec![(0, 1), (0, 2)],
            table: 0,
            owner_tables: [0].into_iter().collect(),
            enforced: true,
            tuples: [
                vec![ScalarKey::from(&Scalar::Integer(1)), ScalarKey::from(&Scalar::Integer(1))],
                vec![ScalarKey::from(&Scalar::Integer(2)), ScalarKey::from(&Scalar::Integer(2))],
            ]
            .into_iter()
            .collect(),
            scope: 0,
        });
        let count = evaluator.evaluate_with(&bound, filters).expect("proof-only context");
        assert_eq!(count.to_number(), Some(2.0), "padded={padded}");
    }
}

#[test]
fn unsatisfied_zero_coordinate_proof_propagates_from_its_owner() {
    // A(Id)={1}, F(AId,DId)={(1,1)}, D(Id)={1}, U(K)={1}; F->A default flow and F<->D
    // bidirectional. An enforced zero-coordinate proof with no accepted tuple and owner A
    // rejects A and F; the emptied F selection must propagate across the bidirectional edge so
    // D is rejected too, while the unrelated U keeps its row.
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "A".into(),
                columns: vec![ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)]],
            },
            ModelTable {
                name: "F".into(),
                columns: vec![
                    ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                    ModelColumn { name: "DId".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![Scalar::Integer(1), Scalar::Integer(1)]],
            },
            ModelTable {
                name: "D".into(),
                columns: vec![ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)]],
            },
            ModelTable {
                name: "U".into(),
                columns: vec![ModelColumn { name: "K".into(), data_type: Some("Int64".into()) }],
                rows: vec![vec![Scalar::Integer(1)]],
            },
        ],
        relationships: vec![
            Relationship {
                from_table: "F".into(),
                from_column: "AId".into(),
                to_table: "A".into(),
                to_column: "Id".into(),
                bidirectional: false,
                inactive: false,
            },
            Relationship {
                from_table: "F".into(),
                from_column: "DId".into(),
                to_table: "D".into(),
                to_column: "Id".into(),
                bidirectional: true,
                inactive: false,
            },
        ],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    for (table, expected) in [("A", 0.0), ("F", 0.0), ("D", 0.0), ("U", 1.0)] {
        let expr = parse_expression(&format!("COUNTROWS({table})")).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let mut filters = FilterContext::default();
        filters.tuple_filters.push(TupleFilter {
            targets: Vec::new(),
            table: 0,
            owner_tables: [0].into_iter().collect(),
            enforced: true,
            tuples: std::collections::BTreeSet::new(),
            scope: 0,
        });
        let count = evaluator.evaluate_with(&bound, filters).expect("zero-coordinate proof context");
        assert_eq!(count.to_number(), Some(expected), "{table}");
    }
}

#[test]
fn projected_proof_does_not_scan_a_former_owner() {
    // A[X]={1} stays filtered after an inherited A[X],B[Y] proof projects onto B[Y]={(2)} only.
    // A is unrelated to B, so the B-only residual must not materialize or scan A's rows.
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
                rows: vec![vec![Scalar::Integer(2)], vec![Scalar::Integer(3)]],
            },
        ],
        relationships: vec![],
        measures: vec![],
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("COUNTROWS(B)").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let mut filters = FilterContext::default();
    filters.set(0, 0, [ScalarKey::from(&Scalar::Integer(1))]);
    filters.tuple_filters.push(TupleFilter {
        targets: vec![(1, 0)],
        table: 1,
        owner_tables: [0, 1].into_iter().collect(),
        enforced: true,
        tuples: [vec![ScalarKey::from(&Scalar::Integer(2))]].into_iter().collect(),
        scope: 0,
    });
    let count = evaluator.evaluate_with(&bound, filters).expect("residual proof context");
    assert_eq!(count.to_number(), Some(1.0));
    let stats = evaluator.storage_stats();
    assert_eq!(stats.filter_scans, 0, "the former owner's column filter must not be rescanned: {stats:?}");
}

#[test]
fn proof_source_does_not_feed_back_through_bidirectional_cycle() {
    // A(Id,X) = (1,1),(2,2), B(Y) = 10,20, F(AId) = 1, with bidirectional F[AId] <-> A[Id].
    // TREATAS {(1,10),(2,20)} selects both A rows, but F only carries key 1. F's proof-derived
    // filter must not propagate back into A and drop the selected key 2: COUNTROWS(A)=2 in both
    // the padded storage path and the short-row scan fallback.
    let build = |short: bool| {
        let a_rows = if short {
            vec![vec![Scalar::Integer(1), Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(2)]]
        } else {
            vec![vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Blank], vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Blank]]
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Pad".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: a_rows,
                },
                ModelTable {
                    name: "B".into(),
                    columns: vec![ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(10)], vec![Scalar::Integer(20)]],
                },
                ModelTable {
                    name: "F".into(),
                    columns: vec![ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) }],
                    rows: vec![vec![Scalar::Integer(1)]],
                },
            ],
            relationships: vec![Relationship {
                from_table: "F".into(),
                from_column: "AId".into(),
                to_table: "A".into(),
                to_column: "Id".into(),
                bidirectional: true,
                inactive: false,
            }],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    let source = r#"CALCULATE(COUNTROWS(A), TREATAS(DATATABLE("x", INTEGER, "y", INTEGER, {{1, 10}, {2, 20}}), A[X], B[Y]))"#;
    for short in [false, true] {
        let model = build(short);
        let count = eval_scalar_in(&model, source).unwrap_or_else(|error| panic!("short={short}: {error}"));
        assert_eq!(count.to_number(), Some(2.0), "short={short}");
    }
}

#[test]
fn proof_only_filter_context_propagates_through_a_chain() {
    // A(Id,X,Y) = (1,1,1),(2,2,2),(3,3,3); F(AId,DId) = (1,1),(2,2),(3,3); D(Id) = 1,2,3;
    // G(DId,Val) = (1,10),(2,20),(3,30); F[AId] -> A[Id], F[DId] <-> D[Id], G[DId] -> D[Id].
    // A proof-only A[X,Y]={(1,1),(2,2)} filter reduces A, then F, then D, then G, matching the
    // equivalent A[X]={1,2}, A[Y]={1,2} column-key context: COUNTROWS(G)=2 in both paths.
    let build = |padded: bool| {
        let d_rows = if padded {
            vec![vec![Scalar::Integer(1), Scalar::Blank], vec![Scalar::Integer(2), Scalar::Blank], vec![Scalar::Integer(3), Scalar::Blank]]
        } else {
            vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2)], vec![Scalar::Integer(3)]]
        };
        let mut model = DataModel {
            tables: vec![
                ModelTable {
                    name: "A".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "X".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Y".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(1), Scalar::Integer(1)],
                        vec![Scalar::Integer(2), Scalar::Integer(2), Scalar::Integer(2)],
                        vec![Scalar::Integer(3), Scalar::Integer(3), Scalar::Integer(3)],
                    ],
                },
                ModelTable {
                    name: "F".into(),
                    columns: vec![
                        ModelColumn { name: "AId".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "DId".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(1)],
                        vec![Scalar::Integer(2), Scalar::Integer(2)],
                        vec![Scalar::Integer(3), Scalar::Integer(3)],
                    ],
                },
                ModelTable {
                    name: "D".into(),
                    columns: vec![
                        ModelColumn { name: "Id".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Pad".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: d_rows,
                },
                ModelTable {
                    name: "G".into(),
                    columns: vec![
                        ModelColumn { name: "DId".into(), data_type: Some("Int64".into()) },
                        ModelColumn { name: "Val".into(), data_type: Some("Int64".into()) },
                    ],
                    rows: vec![
                        vec![Scalar::Integer(1), Scalar::Integer(10)],
                        vec![Scalar::Integer(2), Scalar::Integer(20)],
                        vec![Scalar::Integer(3), Scalar::Integer(30)],
                    ],
                },
            ],
            relationships: vec![
                Relationship {
                    from_table: "F".into(),
                    from_column: "AId".into(),
                    to_table: "A".into(),
                    to_column: "Id".into(),
                    bidirectional: false,
                    inactive: false,
                },
                Relationship {
                    from_table: "F".into(),
                    from_column: "DId".into(),
                    to_table: "D".into(),
                    to_column: "Id".into(),
                    bidirectional: true,
                    inactive: false,
                },
                Relationship {
                    from_table: "G".into(),
                    from_column: "DId".into(),
                    to_table: "D".into(),
                    to_column: "Id".into(),
                    bidirectional: false,
                    inactive: false,
                },
            ],
            measures: vec![],
        };
        model.parse_formulas().expect("model parses");
        model
    };
    for padded in [false, true] {
        let model = build(padded);
        let evaluator = Evaluator::new(&model).expect("evaluator");
        let expr = parse_expression("COUNTROWS(G)").expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let mut proof_filters = FilterContext::default();
        proof_filters.tuple_filters.push(TupleFilter {
            targets: vec![(0, 1), (0, 2)],
            table: 0,
            owner_tables: [0].into_iter().collect(),
            enforced: true,
            tuples: [
                vec![ScalarKey::from(&Scalar::Integer(1)), ScalarKey::from(&Scalar::Integer(1))],
                vec![ScalarKey::from(&Scalar::Integer(2)), ScalarKey::from(&Scalar::Integer(2))],
            ]
            .into_iter()
            .collect(),
            scope: 0,
        });
        let proof_count = evaluator.evaluate_with(&bound, proof_filters).expect("proof-only context");
        assert_eq!(proof_count.to_number(), Some(2.0), "proof-only padded={padded}");
        let mut key_filters = FilterContext::default();
        key_filters.set(0, 1, [ScalarKey::from(&Scalar::Integer(1)), ScalarKey::from(&Scalar::Integer(2))]);
        key_filters.set(0, 2, [ScalarKey::from(&Scalar::Integer(1)), ScalarKey::from(&Scalar::Integer(2))]);
        let key_count = evaluator.evaluate_with(&bound, key_filters).expect("column-key context");
        assert_eq!(key_count.to_number(), Some(2.0), "column-key padded={padded}");
    }
}
