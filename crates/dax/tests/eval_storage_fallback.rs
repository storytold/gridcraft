//! Non-faithful and unmaterializable models: storage must step aside, never change a result.
//!
//! `ModelStorage` is lossless only when every table is rectangular and every stored value equals
//! the model scalar. These tests cover the three ways that can fail — ragged rows, a promoted
//! column representation, and a model [`ModelStorage::from_model`] rejects outright — and assert
//! that evaluation keeps its original (row-scan) DAX results and reports the fallback.

use gridcraft_dax::model::{DataModel, ModelColumn, ModelTable, Relationship};
use gridcraft_dax::storage::StorageError;
use gridcraft_dax::value::Scalar;
use gridcraft_dax::{Binder, Evaluator, parse_expression};

fn eval(model: &DataModel, formula: &str) -> Scalar {
    let evaluator = Evaluator::new(model).expect("evaluator");
    let expr = parse_expression(formula).expect("parse");
    let bound = Binder::new(model).bind_expression(&expr).expect("bind");
    evaluator.evaluate(&bound).expect("evaluate")
}

fn single_table(name: &str, columns: &[(&str, &str)], rows: Vec<Vec<Scalar>>) -> DataModel {
    DataModel {
        tables: vec![ModelTable {
            name: name.into(),
            columns: columns.iter().map(|(name, kind)| ModelColumn { name: (*name).into(), data_type: Some((*kind).into()) }).collect(),
            rows,
        }],
        ..DataModel::default()
    }
}

#[test]
fn ragged_rows_keep_the_row_scan_semantics() {
    // Row 0 only supplies A; the missing B cell is padded to BLANK, the same value the columnar
    // copy and the integrity check read, so both paths agree.
    let model =
        single_table("Sales", &[("A", "Int64"), ("B", "Int64")], vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(3)]]);
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let storage = evaluator.storage().expect("the ragged model still materializes");
    assert!(!storage.is_faithful(), "a ragged row cannot round-trip");

    let expr = parse_expression("SUM(Sales[B])").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    // BLANK contributes nothing to SUM, so only row 1 counts.
    assert_eq!(evaluator.evaluate(&bound).expect("evaluate"), Scalar::Decimal(3.0));
    assert_eq!(eval(&model, "COUNTROWS(Sales)"), Scalar::Integer(2));
    // The padded cell is a real BLANK for the filter and for `VALUES`, instead of vanishing.
    assert_eq!(eval(&model, "CALCULATE(COUNTROWS(Sales), Sales[B] = 3)"), Scalar::Integer(1));
    assert_eq!(eval(&model, "COUNTROWS(VALUES(Sales[B]))"), Scalar::Integer(2));
    assert!(evaluator.storage_stats().row_scan_fallbacks > 0, "{:?}", evaluator.storage_stats());
}

/// Counts the `Fact` rows whose key joins one `Dim` row, evaluated first through the faithful
/// storage index and then through the row scan an unrelated ragged table forces. `COUNTROWS`
/// returns BLANK for an empty table, so a key with no match yields BLANK in both paths.
fn related_row_count(fact_key: Scalar, fact_type: &str, dim_key: Scalar, dim_type: &str) -> (Scalar, Scalar) {
    let mut model = DataModel {
        tables: vec![
            ModelTable {
                name: "Fact".into(),
                columns: vec![
                    ModelColumn { name: "Key".into(), data_type: Some(fact_type.into()) },
                    ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![fact_key, Scalar::Integer(4)]],
            },
            ModelTable {
                name: "Dim".into(),
                columns: vec![
                    ModelColumn { name: "Key".into(), data_type: Some(dim_type.into()) },
                    ModelColumn { name: "Score".into(), data_type: Some("Int64".into()) },
                ],
                rows: vec![vec![dim_key, Scalar::Integer(7)]],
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
        ..DataModel::default()
    };
    let formula = "COUNTROWS(FILTER(Fact, COUNTROWS(RELATEDTABLE(Dim)) > 0))";
    let indexed = Evaluator::new(&model).expect("evaluator");
    assert!(indexed.storage().expect("storage").is_faithful());
    let expr = parse_expression(formula).expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let indexed_count = indexed.evaluate(&bound).expect("indexed evaluate");
    assert_eq!(indexed.storage_stats().row_scan_fallbacks, 0);

    // An unrelated ragged table makes the storage unfaithful, so `RELATEDTABLE` takes the row scan.
    model.tables.push(ModelTable {
        name: "Notes".into(),
        columns: vec![
            ModelColumn { name: "A".into(), data_type: Some("Int64".into()) },
            ModelColumn { name: "B".into(), data_type: Some("Int64".into()) },
        ],
        rows: vec![vec![Scalar::Integer(1)], vec![Scalar::Integer(2), Scalar::Integer(3)]],
    });
    let scan = Evaluator::new(&model).expect("evaluator");
    assert!(!scan.storage().expect("storage").is_faithful(), "the ragged table must force the row scan");
    let expr = parse_expression(formula).expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let scan_count = scan.evaluate(&bound).expect("row-scan evaluate");
    assert!(scan.storage_stats().row_scan_fallbacks > 0, "{:?}", scan.storage_stats());
    (indexed_count, scan_count)
}

#[test]
fn related_large_numeric_keys_agree_between_the_index_and_the_row_scan() {
    // A fractional Currency whose exact value is a float joins its Decimal in both paths:
    // Currency(10_000_000_000_005_000) is exactly Decimal(1_000_000_000_000.5).
    let joined = (Scalar::Integer(1), Scalar::Integer(1));
    // `COUNTROWS` returns BLANK for an empty table, so a rejected join is BLANK in both paths.
    let unmatched = (Scalar::Blank, Scalar::Blank);
    assert_eq!(related_row_count(Scalar::Currency(10_000_000_000_005_000), "Currency", Scalar::Decimal(1_000_000_000_000.5), "Double"), joined);
    // A large Currency that only rounds onto its neighbour (900719925474098.9952 against
    // 900719925474099.0) stays unmatched against that Decimal and its equal Integer in both paths.
    assert_eq!(
        related_row_count(Scalar::Currency(9_007_199_254_740_989_952), "Currency", Scalar::Decimal(900_719_925_474_099.0), "Double"),
        unmatched
    );
    assert_eq!(related_row_count(Scalar::Currency(9_007_199_254_740_989_952), "Currency", Scalar::Integer(900_719_925_474_099), "Int64"), unmatched);
    // An Integer above 2^53 that a float holds exactly joins its Decimal in both paths...
    assert_eq!(related_row_count(Scalar::Integer(18_014_398_509_481_984), "Int64", Scalar::Decimal(18_014_398_509_481_984.0), "Double"), joined);
    // ...while 2^53 + 1, which shares a float with 2^53, stays unmatched in both.
    assert_eq!(related_row_count(Scalar::Integer(9_007_199_254_740_993), "Int64", Scalar::Decimal(9_007_199_254_740_992.0), "Double"), unmatched);
}

#[test]
fn promoted_columns_keep_the_row_scan_semantics() {
    // Booleans mixed with an integer are promoted to dictionary-encoded text by the storage
    // inference; DAX's SUM ignores logicals (only numbers are aggregated), so storage must not
    // answer and the row-scan path must agree.
    let model = single_table("Mixed", &[("Value", "Boolean")], vec![vec![Scalar::Boolean(true)], vec![Scalar::Integer(2)], vec![Scalar::Blank]]);
    let evaluator = Evaluator::new(&model).expect("evaluator");
    assert!(!evaluator.storage().expect("storage").is_faithful());

    let expr = parse_expression("SUM(Mixed[Value])").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert_eq!(evaluator.evaluate(&bound).expect("evaluate"), Scalar::Decimal(2.0));
    assert_eq!(eval(&model, "COUNT(Mixed[Value])"), Scalar::Integer(1), "COUNT ignores booleans");
    assert_eq!(eval(&model, "COUNTA(Mixed[Value])"), Scalar::Integer(2));
    assert!(evaluator.storage_stats().row_scan_fallbacks > 0, "{:?}", evaluator.storage_stats());
}

#[test]
fn unmaterializable_models_still_evaluate() {
    // A relationship naming a missing table makes `ModelStorage::from_model` fail. That is not an
    // evaluation error: the row-scan path is the documented fallback and the reason is reported.
    let mut model = single_table("Sales", &[("Amount", "Int64")], vec![vec![Scalar::Integer(4)], vec![Scalar::Integer(6)]]);
    model.relationships.push(Relationship {
        from_table: "Sales".into(),
        from_column: "Amount".into(),
        to_table: "Ghost".into(),
        to_column: "Amount".into(),
        bidirectional: false,
        inactive: false,
    });
    let evaluator = Evaluator::new(&model).expect("evaluator still builds");
    assert!(evaluator.storage().is_none());
    assert_eq!(evaluator.storage_error(), Some(&StorageError::UnknownTable { table: "Ghost".into() }));

    let expr = parse_expression("SUM(Sales[Amount])").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    assert_eq!(evaluator.evaluate(&bound).expect("evaluate"), Scalar::Decimal(10.0));
    assert!(evaluator.storage_stats().row_scan_fallbacks > 0);
}

#[test]
fn countblank_counts_empty_text_in_both_paths() {
    // DAX COUNTBLANK counts an empty string as blank. The storage fast path reads that from the
    // string dictionary, so pin it against the documented row-path rule.
    let model = single_table(
        "Notes",
        &[("Text", "String")],
        vec![vec![Scalar::String(String::new())], vec![Scalar::String("x".into())], vec![Scalar::Blank]],
    );
    let evaluator = Evaluator::new(&model).expect("evaluator");
    assert!(evaluator.storage().expect("storage").is_faithful());
    assert_eq!(eval(&model, "COUNTBLANK(Notes[Text])"), Scalar::Integer(2));
    assert_eq!(eval(&model, "COUNTA(Notes[Text])"), Scalar::Integer(2));
    assert_eq!(eval(&model, "DISTINCTCOUNT(Notes[Text])"), Scalar::Integer(3));
}

#[test]
fn mixed_numeric_columns_promote_but_keep_their_sum() {
    // Integers and decimals mix into one decimal column, which cannot round-trip. The sum is the
    // same either way, so this pins the value while the fallback keeps the representation honest.
    let model = single_table(
        "Money",
        &[("Amount", "Double")],
        vec![vec![Scalar::Integer(1)], vec![Scalar::Decimal(0.5)], vec![Scalar::Blank], vec![Scalar::Integer(3)]],
    );
    let evaluator = Evaluator::new(&model).expect("evaluator");
    assert!(!evaluator.storage().expect("storage").is_faithful());
    assert_eq!(eval(&model, "SUM(Money[Amount])"), Scalar::Decimal(4.5));
    assert_eq!(eval(&model, "COUNT(Money[Amount])"), Scalar::Integer(3));
    assert_eq!(eval(&model, "COUNTBLANK(Money[Amount])"), Scalar::Integer(1));
}

#[test]
fn pivot_over_a_non_faithful_model_groups_rows() {
    // Row 1 has no Amount cell, so the model cannot be stored faithfully and the pivot must go
    // back to grouping model rows. The blank amount makes the West cell BLANK, not zero.
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![
                ModelColumn { name: "Region".into(), data_type: Some("String".into()) },
                ModelColumn { name: "Amount".into(), data_type: Some("Int64".into()) },
            ],
            rows: vec![vec![Scalar::String("East".into()), Scalar::Integer(10)], vec![Scalar::String("West".into())]],
        }],
        measures: vec![gridcraft_dax::Measure {
            name: "Total".into(),
            formula: "SUM(Sales[Amount])".into(),
            table: Some("Sales".into()),
            format: None,
            expr: None,
        }],
        ..DataModel::default()
    };
    model.parse_formulas().expect("model parses");

    let pivot = gridcraft_dax::pivot_table::PivotTable::new("By region", "Total")
        .with_row_fields(vec!["Sales[Region]".into()])
        .with_grand_totals(true)
        .with_layout(gridcraft_dax::pivot_table::PivotLayout::Tabular);
    let (table, stats) = pivot.render_with_stats(&model).expect("render");

    assert_eq!(table.rows.len(), 3);
    assert_eq!(table.rows[0], vec![Scalar::String("East".into()), Scalar::Decimal(10.0)]);
    assert_eq!(table.rows[1], vec![Scalar::String("West".into()), Scalar::Blank]);
    assert_eq!(table.rows[2], vec![Scalar::String("Grand Total".into()), Scalar::Decimal(10.0)]);
    assert_eq!(stats.pivot_group_rows, 0, "grouping fell back to the model rows: {stats:?}");
    assert!(stats.row_scan_fallbacks > 0);
}
