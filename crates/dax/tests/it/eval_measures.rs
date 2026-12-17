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

#[test]
fn the_evaluator_and_storage_stay_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Evaluator<'static>>();
    assert_send_sync::<gridcraft_dax::storage::ModelStorage>();
}
