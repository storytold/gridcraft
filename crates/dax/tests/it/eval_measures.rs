//! Measure evaluation limits and shared-evaluator contracts.

use gridcraft_dax::model::{DataModel, Measure, ModelColumn, ModelTable};
use gridcraft_dax::value::Scalar;
use gridcraft_dax::{Binder, Evaluator, parse_expression};

#[test]
fn a_long_measure_chain_is_rejected_before_it_exhausts_the_stack() {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) }],
            rows: vec![vec![Scalar::Decimal(1.0)]],
        }],
        relationships: vec![],
        measures: (0..300)
            .map(|index| Measure {
                name: format!("M{index}"),
                formula: if index == 0 { "1".into() } else { format!("[M{}] + 1", index - 1) },
                table: Some("Sales".into()),
                format: None,
                expr: None,
            })
            .collect(),
    };
    model.parse_formulas().expect("model parses");
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let expr = parse_expression("[M299]").expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let error = evaluator.evaluate(&bound).expect_err("the chain exceeds the depth limit");
    assert!(error.message.contains("too deep"), "{}", error.message);
}

fn deep_measure_model() -> DataModel {
    let mut model = DataModel {
        tables: vec![ModelTable {
            name: "Sales".into(),
            columns: vec![ModelColumn { name: "Amount".into(), data_type: Some("Double".into()) }],
            rows: vec![vec![Scalar::Decimal(1.0)], vec![Scalar::Decimal(2.0)]],
        }],
        relationships: vec![],
        measures: (0..300)
            .map(|index| Measure {
                name: format!("M{index}"),
                formula: if index == 0 { "1".into() } else { format!("[M{}] + 1", index - 1) },
                table: Some("Sales".into()),
                format: None,
                expr: None,
            })
            .collect(),
    };
    model.parse_formulas().expect("model parses");
    model
}

#[test]
fn iferror_alternative_does_not_read_an_abandoned_iterator_row() {
    // A measure-depth error inside ADDCOLUMNS or TOPN must pop the row frame it owns before
    // propagating, so the IFERROR fallback reads the enclosing Sales row rather than the
    // abandoned inner row (which would make both outer iterations return 1 and sum to 2).
    let model = deep_measure_model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    for source in [
        r#"SUMX(Sales, IFERROR(SUMX(ADDCOLUMNS(Sales, "X", [M299]), [X]), Sales[Amount]))"#,
        r#"SUMX(Sales, IFERROR(SUMX(TOPN(1, Sales, [M299]), Sales[Amount]), Sales[Amount]))"#,
    ] {
        let expr = parse_expression(source).expect("parse");
        let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
        let value = evaluator.evaluate(&bound).unwrap_or_else(|error| panic!("{source}: {error}"));
        assert_eq!(value.to_number(), Some(3.0), "{source}");
    }
}

#[test]
fn iferror_alternative_does_not_read_an_abandoned_var_slot() {
    // The first initializer binds slot 0; the second fails at the measure-depth limit. The
    // VAR block must drop the abandoned slot before propagating, so the IFERROR alternative's
    // own `a` (slot 0) returns 2 rather than the failed block's 1.
    let model = deep_measure_model();
    let evaluator = Evaluator::new(&model).expect("evaluator");
    let source = r#"IFERROR(VAR a = 1 VAR b = [M299] RETURN a, VAR a = 2 RETURN a)"#;
    let expr = parse_expression(source).expect("parse");
    let bound = Binder::new(&model).bind_expression(&expr).expect("bind");
    let value = evaluator.evaluate(&bound).expect("evaluate");
    assert_eq!(value.to_number(), Some(2.0));
}

#[test]
fn the_evaluator_and_storage_stay_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Evaluator<'static>>();
    assert_send_sync::<gridcraft_dax::storage::ModelStorage>();
}
