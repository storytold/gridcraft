//! Evaluator tests for table functions outside the DATATABLE constructor.

use gridcraft_dax::model::{DataModel, ModelColumn, ModelTable};
use gridcraft_dax::value::{Scalar, TableValue};
use gridcraft_dax::{Binder, Evaluator, parse_expression};

fn model() -> DataModel {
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
    let evaluator = Evaluator::new(&model).map_err(|error| error.message)?;
    let expr = parse_expression(src).map_err(|error| error.message)?;
    let bound = Binder::new(&model).bind_expression(&expr).map_err(|error| error.message)?;
    evaluator.evaluate(&bound).map_err(|error| error.message)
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
