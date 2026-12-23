//! `[y]` in a LAMBDA's parameter list declares a parameter; anywhere else it is a table column.
//! Edits that rewrite table references and names, and files, tell the two apart.

use gridcraft_engine::Session;
use serde_json::{Value as Json, json};

fn run(s: &mut Session, command: &str, params: Json) -> Json {
    s.execute(command, params).unwrap_or_else(|e| panic!("{command}: {e}"))
}

fn read(s: &mut Session, cell: &str, formulas: bool) -> Json {
    run(s, "sheet.read", json!({"range": cell, "formulas": formulas}))["values"][0][0].clone()
}

fn assert_cell(s: &mut Session, cell: &str, formula: &str, value: f64) {
    assert_eq!(read(s, cell, true), json!(formula), "{cell}");
    assert_eq!(read(s, cell, false), json!(value), "{cell}");
}

/// A table `Orders` with a column `y`, and in D2, inside the table, a LAMBDA with a parameter `y`.
fn table_with_a_column_named_like_the_parameter() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    run(&mut s, "range.setValues", json!({"range": "A1", "values": [["Item", "y", "Out"], ["a", 10, 0], ["b", 20, 0]]}));
    run(&mut s, "insert.table", json!({"range": "A1:C3", "header": true, "name": "Orders"}));
    run(&mut s, "cell.set", json!({"cell": "C2", "input": "=LAMBDA(x,[y],IF(ISOMITTED(y),x,y))([@y])+SUM([y])"}));
    run(&mut s, "cell.set", json!({"cell": "E1", "input": "=LAMBDA([y],IF(ISOMITTED(y),SUM(Orders[y]),y))()"}));
    s
}

#[test]
fn renaming_a_column_leaves_the_parameter_alone() {
    let mut s = table_with_a_column_named_like_the_parameter();
    assert_cell(&mut s, "C2", "=LAMBDA(x,[y],IF(ISOMITTED(y),x,y))([@y])+SUM([y])", 40.0);
    run(&mut s, "cell.set", json!({"cell": "B1", "input": "qty"}));
    assert_cell(&mut s, "C2", "=LAMBDA(x,[y],IF(ISOMITTED(y),x,y))([@qty])+SUM([qty])", 40.0);
    assert_cell(&mut s, "E1", "=LAMBDA([y],IF(ISOMITTED(y),SUM(Orders[qty]),y))()", 30.0);
}

#[test]
fn converting_the_table_to_a_range_leaves_the_parameter_alone() {
    let mut s = table_with_a_column_named_like_the_parameter();
    run(&mut s, "cell.set", json!({"cell": "E2", "input": "=LAMBDA([Orders],ISOMITTED(Orders)+0)()"}));
    run(&mut s, "table.convertToRange", json!({"table": "Orders"}));
    assert_cell(&mut s, "C2", "=LAMBDA(x,[y],IF(ISOMITTED(y),x,y))($B2)+SUM($B$2:$B$3)", 40.0);
    assert_cell(&mut s, "E1", "=LAMBDA([y],IF(ISOMITTED(y),SUM($B$2:$B$3),y))()", 30.0);
    assert_cell(&mut s, "E2", "=LAMBDA([Orders],ISOMITTED(Orders)+0)()", 1.0);
}

#[test]
fn renaming_a_table_keeps_a_parameter_of_its_name_with_its_uses() {
    let mut s = table_with_a_column_named_like_the_parameter();
    run(&mut s, "cell.set", json!({"cell": "E2", "input": "=LAMBDA(x,[Orders],IF(ISOMITTED(Orders),x,Orders))(2,7)"}));
    run(&mut s, "cell.set", json!({"cell": "E3", "input": "=LAMBDA([orders],ISOMITTED(orders)+0)()"}));
    run(&mut s, "table.rename", json!({"table": "Orders", "name": "Sales"}));
    assert_cell(&mut s, "E2", "=LAMBDA(x,[Sales],IF(ISOMITTED(Sales),x,Sales))(2,7)", 7.0);
    assert_cell(&mut s, "E3", "=LAMBDA([Sales],ISOMITTED(Sales)+0)()", 1.0);
}

#[test]
fn renaming_a_defined_name_leaves_the_parameter_alone() {
    let mut s = Session::new();
    s.new_workbook();
    run(&mut s, "formulas.defineName", json!({"name": "rate", "refersTo": "=7"}));
    run(&mut s, "cell.set", json!({"cell": "A1", "input": "=LAMBDA(x,[rate],IF(ISOMITTED(rate),x,rate))(2)+rate"}));
    run(&mut s, "formulas.defineName", json!({"name": "fee", "oldName": "rate", "refersTo": "=8"}));
    assert_cell(&mut s, "A1", "=LAMBDA(x,[rate],IF(ISOMITTED(rate),x,rate))(2)+fee", 10.0);
    // A new name the parameter would hide is refused, as for a required parameter.
    run(&mut s, "cell.set", json!({"cell": "A1", "input": "=LAMBDA([x],fee)()"}));
    assert!(s.execute("formulas.defineName", json!({"name": "x", "oldName": "fee", "refersTo": "=8"})).is_err());
}

#[test]
fn formulas_survive_row_inserts_and_files() {
    let mut s = Session::new();
    s.new_workbook();
    run(&mut s, "formulas.defineName", json!({"name": "Pick", "refersTo": "=LAMBDA(x,[y],IF(ISOMITTED(y),x,y))"}));
    run(&mut s, "cell.set", json!({"cell": "A5", "input": "3"}));
    run(&mut s, "cell.set", json!({"cell": "B1", "input": "=LAMBDA(x,[y],IF(ISOMITTED(y),x,y))(A5)"}));
    run(&mut s, "cell.set", json!({"cell": "C1", "input": "=Pick(A5)+Pick(A5,1)"}));
    run(&mut s, "home.insertRows", json!({"rows": "3"}));
    for format in ["xlsx", "json"] {
        let saved = run(&mut s, "file.saveBytes", json!({"format": format}));
        run(&mut s, "file.open", json!({"name": format!("optional.{format}"), "base64": saved["base64"]}));
        run(&mut s, "cell.set", json!({"cell": "A6", "input": "4"}));
        assert_cell(&mut s, "B1", "=LAMBDA(x,[y],IF(ISOMITTED(y),x,y))(A6)", 4.0);
        assert_cell(&mut s, "C1", "=Pick(A6)+Pick(A6,1)", 5.0);
    }
}
