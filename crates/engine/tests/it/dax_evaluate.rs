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

/// The journal keeps the command, not the inline model rows it loaded or the path it read
/// (CodeRabbit, #3412): replaying the entry cannot load a different model from the file.
#[test]
fn the_journal_does_not_retain_inline_model_rows() {
    let path = std::env::temp_dir().join(format!("gridcraft-3412-model-{}.json", std::process::id()));
    std::fs::write(&path, r#"{"tables":[],"relationships":[],"measures":[]}"#).expect("write other model");
    let mut s = Session::new();
    s.execute("dataModel.load", json!({"json": MODEL, "path": path.to_string_lossy()})).expect("load model");
    let (id, params) = s.journal.iter().rev().find(|(id, _)| id == "dataModel.load").cloned().expect("the load is journaled");
    assert_eq!(id, "dataModel.load");
    assert!(
        params.get("json").is_none() && params.get("model").is_none() && params.get("path").is_none(),
        "the model sources stay out of the journal: {params}"
    );
    assert!(!gridcraft_engine::cmd::journal_replayable(&id, &params), "an exported replay stream omits the redacted load");
    assert!(gridcraft_engine::cmd::journal_replayable("cell.set", &json!({"cell": "A1"})));
    let replay = s.execute(&id, params).expect_err("the redacted journal entry cannot load a file");
    assert!(replay.to_string().contains("needs `path`, `json` or `model`"), "{replay}");
    let _ = std::fs::remove_file(&path);
}

/// Measure formula edits that the binder cannot resolve are rejected before commit, while
/// format-only edits and repairing an imported invalid model still work (CodeRabbit, #3412).
#[test]
fn measure_formula_edits_reject_binding_errors_and_can_repair_imported_models() {
    let valid = r#"{"tables":[{"name":"T","columns":[{"name":"K","data_type":"Int64"}],"rows":[[1]]}],"relationships":[],"measures":[{"name":"Good","formula":"1","table":"T"}]}"#;
    let mut s = Session::new();
    s.new_workbook();
    s.execute("dataModel.load", json!({"json": valid})).expect("load valid model");
    assert!(
        s.execute("dataModel.addMeasure", json!({"name": "Bad", "formula": "NOPE(1)", "table": "T"})).is_err(),
        "an unknown function is rejected on add"
    );
    assert!(s.execute("dataModel.evaluate", json!({"measure": "Good"})).is_ok(), "the rejected add left Good evaluable");
    assert!(
        s.execute("dataModel.updateMeasure", json!({"name": "Good", "formula": "NOPE(1)"})).is_err(),
        "an unknown function is rejected on update"
    );
    assert_eq!(s.execute("dataModel.evaluate", json!({"measure": "Good"})).expect("evaluate after rejected update")["value"], json!(1));
    // An imported model whose formula the binder rejects can still be edited and repaired.
    let imported = r#"{"tables":[{"name":"T","columns":[{"name":"K","data_type":"Int64"}],"rows":[[1]]}],"relationships":[],"measures":[{"name":"Good","formula":"1","table":"T"},{"name":"Bad","formula":"NOPE(1)","table":"T"}]}"#;
    let mut s = Session::new();
    s.new_workbook();
    s.execute("dataModel.load", json!({"json": imported})).expect("load imported model");
    s.execute("dataModel.updateMeasure", json!({"name": "Good", "format": "0.0"})).expect("format-only edit of a valid measure");
    s.execute("dataModel.updateMeasure", json!({"name": "Bad", "format": "0.0"})).expect("format-only edit of an invalid measure");
    s.execute("dataModel.updateMeasure", json!({"name": "Bad", "formula": "2"})).expect("repair the invalid formula");
    let state = s.execute("dataModel.status", json!({})).expect("status");
    assert_eq!(state["measures"].as_array().expect("measures").iter().find(|m| m["name"] == "Bad").expect("Bad")["formula"], json!("2"));
    assert_eq!(s.execute("dataModel.evaluate", json!({"measure": "Bad"})).expect("evaluate repaired")["value"], json!(2));
}

/// A recorded inline model load loses its payload in the journal filter; it must not become a
/// macro step that fails on playback (CodeRabbit, #3412).
#[test]
fn a_redacted_inline_model_load_is_skipped_by_the_recorder() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("macro.record", json!({})).expect("start recording");
    s.execute("dataModel.load", json!({"json": MODEL})).expect("load model");
    let stopped = s.execute("macro.record", json!({"stop": true, "name": "Clean"})).expect("stop recording");
    assert_eq!(stopped["steps"], json!(0), "the redacted load is not a playable step: {stopped}");
    assert!(
        stopped["skipped"].as_array().is_some_and(|items| items.iter().any(|item| item == "dataModel.load")),
        "the redacted load is reported in skipped: {stopped}"
    );
}
