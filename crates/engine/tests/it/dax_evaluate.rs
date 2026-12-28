//! `dataModel.evaluate` over relationships: an indexed join and a row-scanned join must agree on
//! the numeric keys they compare (CodeRabbit, #3412).

use gridcraft_engine::Session;
use serde_json::{Value as Json, json};

/// One fact row whose Decimal key is the exact `f64` of the dimension's large Integer id.
const MODEL: &str = r#"{
    "tables": [
        {"name":"Fact","columns":[{"name":"Key","data_type":"Decimal"},{"name":"Amount","data_type":"Double"}],"rows":[[9007199254740994.0, 10.0]]},
        {"name":"Dim","columns":[{"name":"Id","data_type":"Int64"},{"name":"Label","data_type":"String"}],"rows":[[9007199254740994, "big"]]}
    ],
    "relationships": [{"from_table":"Fact","from_column":"Key","to_table":"Dim","to_column":"Id"}],
    "measures": []
}"#;

fn total(s: &mut Session, formula: &str) -> Json {
    let result = s.execute("dataModel.evaluate", json!({"formula": formula})).unwrap_or_else(|e| panic!("{formula}: {e}"));
    result["value"].clone()
}

#[test]
fn an_exact_large_integer_joins_the_same_through_the_index_and_a_filtered_scan() {
    let mut s = Session::new();
    s.execute("dataModel.load", json!({"json": MODEL})).expect("load model");
    // A plain RELATEDTABLE uses the normalized relationship index.
    let indexed = total(&mut s, "SUMX(Fact, COUNTROWS(RELATEDTABLE(Dim)))");
    // A FILTER keeps the lineage, so the lookup scans the rows and compares with strict_eq.
    let scanned = total(&mut s, "SUMX(Fact, COUNTROWS(RELATEDTABLE(FILTER(Dim, TRUE()))))");
    assert_eq!(indexed.as_f64(), Some(1.0), "the indexed lookup finds the row");
    assert_eq!(scanned, indexed, "the scanned lookup must agree with the indexed one");
}
