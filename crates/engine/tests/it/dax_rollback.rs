//! Data-model undo groups: rolling back one document's group keeps another document's edits, and
//! the write log tracks each entity independently (CodeRabbit, #3412).

use gridcraft_engine::Session;
use serde_json::{Value as Json, json};

const SALES: &str = r#"{
    "tables": [{"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"}],
                "rows":[["East",10],["West",20]]}],
    "relationships": [],
    "measures": [{"name":"Total","formula":"SUM(Sales[Amount])","table":"Sales"}]
}"#;

fn load(s: &mut Session, model: &str) {
    s.execute("dataModel.load", json!({"json": model})).expect("load model");
}

fn status(s: &mut Session) -> Json {
    s.execute("dataModel.status", json!({})).expect("status")
}

fn measure(status: &Json, name: &str) -> Json {
    status["measures"].as_array().expect("measures").iter().find(|entry| entry["name"] == name).cloned().unwrap_or(Json::Null)
}

fn column(status: &Json, table: &str, name: &str) -> Json {
    status["tables"]
        .as_array()
        .expect("tables")
        .iter()
        .find(|entry| entry["name"] == table)
        .and_then(|entry| entry["columns"].as_array())
        .expect("columns")
        .iter()
        .find(|entry| entry["name"] == name)
        .cloned()
        .unwrap_or(Json::Null)
}

fn table_names(status: &Json) -> Vec<String> {
    status["tables"].as_array().expect("tables").iter().map(|table| table["name"].as_str().expect("name").to_string()).collect()
}

/// A later format-only edit does not take ownership of an earlier group's formula edit, and a
/// later explicit format assignment survives the older group's rollback (CodeRabbit, #3412).
#[test]
fn formula_and_format_roll_back_independently() {
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.updateMeasure", json!({"name": "Total", "formula": "1"})).expect("A edits the formula");
    s.new_workbook();
    s.execute("dataModel.setFormat", json!({"name": "Total", "format": "0.0"})).expect("B sets the format");
    s.group_rollback(a).expect("roll back A");
    let state = status(&mut s);
    assert_eq!(measure(&state, "Total")["formula"], json!("SUM(Sales[Amount])"), "A's formula edit went back");
    assert_eq!(measure(&state, "Total")["format"], json!("0.0"), "B's format-only edit stayed");

    // An explicit setFormat that stores the same format as a later command is still that command's
    // write: rolling back the earlier group must not clear it.
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.setFormat", json!({"name": "Total", "format": "0.0"})).expect("A sets the format");
    s.new_workbook();
    s.execute("dataModel.setFormat", json!({"name": "Total", "format": "0.0"})).expect("B sets the same format");
    s.group_rollback(a).expect("roll back A");
    assert_eq!(measure(&status(&mut s), "Total")["format"], json!("0.0"), "B's equal explicit format assignment survived");
}

/// Hiding a column and changing its summarization are independent metadata writes (CodeRabbit,
/// #3412).
#[test]
fn visibility_and_summarization_roll_back_independently() {
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.setColumnHidden", json!({"table": "Sales", "column": "Amount"})).expect("A hides Amount");
    s.new_workbook();
    s.execute("dataModel.setSummarizeBy", json!({"table": "Sales", "column": "Amount", "summarize_by": "Average"})).expect("B sets Average");
    s.group_rollback(a).expect("roll back A");
    let state = status(&mut s);
    assert_eq!(column(&state, "Sales", "Amount")["hidden"], json!(false), "A's hidden flag went back");
    assert_eq!(column(&state, "Sales", "Amount")["summarize_by"], json!("Average"), "B's summarization stayed");
}

/// A table's sort and its per-column filters are independent view writes (CodeRabbit, #3412).
#[test]
fn table_sort_and_filters_roll_back_independently() {
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.sortTable", json!({"table": "Sales", "column": "Amount", "descending": true})).expect("A sorts");
    s.new_workbook();
    s.execute("dataModel.setFilter", json!({"table": "Sales", "column": "Region", "values": ["East"]})).expect("B filters");
    s.group_rollback(a).expect("roll back A");
    let view = s.execute("dataModel.view", json!({"table": "Sales"})).expect("view");
    assert_eq!(view["sort"], Json::Null, "A's sort went back");
    assert_eq!(view["filters"], json!([{"column": "Region", "values": ["East"]}]), "B's filter stayed");
}

/// A later load that replaces a table keeps the earlier column-type rollback pending until the
/// load is rolled back (CodeRabbit, #3412).
#[test]
fn a_column_type_rollback_waits_for_a_later_table_replacement() {
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.setColumnType", json!({"table": "Sales", "column": "Amount", "data_type": "String"})).expect("A sets String");
    s.new_workbook();
    let b = s.group_begin("B").expect("group B");
    load(
        &mut s,
        r#"{"tables":[{"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"String"}],"rows":[["new",1]]}],"relationships":[],"measures":[]}"#,
    );
    s.group_rollback(a).expect("roll back A while B is open");
    let state = status(&mut s);
    assert_eq!(column(&state, "Sales", "Amount")["type"], json!("String"), "B's replacement table kept its String column");
    assert_eq!(state["tables"][0]["rows"], json!(1), "B's replacement rows survived A's rollback");
    s.group_rollback(b).expect("roll back B");
    let state = status(&mut s);
    assert_eq!(column(&state, "Sales", "Amount")["type"], json!("Double"), "both rollbacks leave the original Double table");
    assert_eq!(state["tables"][0]["rows"], json!(2), "the original rows returned");
}

/// A same-layout load restores its rows without taking back a later document's column type
/// (CodeRabbit, #3412).
#[test]
fn a_same_layout_load_restores_rows_under_a_later_column_type() {
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    let a = s.group_begin("A").expect("group A");
    load(
        &mut s,
        r#"{"tables":[{"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"}],"rows":[["North",30]]}],"relationships":[],"measures":[]}"#,
    );
    s.new_workbook();
    s.execute("dataModel.setColumnType", json!({"table": "Sales", "column": "Amount", "data_type": "Decimal"})).expect("B sets Decimal");
    s.group_rollback(a).expect("roll back A");
    let state = status(&mut s);
    assert_eq!(state["tables"][0]["rows"], json!(2), "A's load put its original rows back");
    assert_eq!(column(&state, "Sales", "Amount")["type"], json!("Decimal"), "B's later column type stayed");
}

/// A layout-changing load invalidates every entity-level inverse of the model it replaced
/// (CodeRabbit, #3412).
#[test]
fn a_layout_changing_load_invalidates_older_formula_inverses() {
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.updateMeasure", json!({"name": "Total", "formula": "2"})).expect("A sets the formula");
    s.new_workbook();
    load(
        &mut s,
        r#"{"tables":[{"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"},{"name":"Extra","data_type":"String"}],"rows":[["East",10,"x"]]}],"relationships":[],"measures":[{"name":"Total","formula":"9","table":"Sales"}]}"#,
    );
    s.group_rollback(a).expect("roll back A");
    assert_eq!(measure(&status(&mut s), "Total")["formula"], json!("9"), "the replacement model's formula survived the older rollback");
}

/// Rolling an older group back before the layout load that parked its stamp keeps the request
/// pending until the load is rolled back (CodeRabbit, #3412).
#[test]
fn an_older_rollback_waits_for_the_layout_load_that_parks_its_stamp() {
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.updateMeasure", json!({"name": "Total", "formula": "2"})).expect("A sets the formula");
    s.new_workbook();
    let b = s.group_begin("B").expect("group B");
    load(
        &mut s,
        r#"{"tables":[{"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"},{"name":"Extra","data_type":"String"}],"rows":[["East",10,"x"]]}],"relationships":[],"measures":[{"name":"Total","formula":"9","table":"Sales"}]}"#,
    );
    s.group_rollback(a).expect("roll back A while B's load is open");
    s.group_rollback(b).expect("roll back B");
    assert_eq!(measure(&status(&mut s), "Total")["formula"], json!("SUM(Sales[Amount])"), "both rollbacks restore the original formula");
}

/// A load's rollback does not delete a table a surviving relationship still references, and a
/// later load of an equal model owns the model write (CodeRabbit, #3412).
#[test]
fn a_load_rollback_waits_for_relationships_and_equal_reloads() {
    let base = r#"{"tables":[{"name":"S","columns":[{"name":"K","data_type":"Int64"}],"rows":[[1]]}],"relationships":[],"measures":[]}"#;
    let with_t = r#"{"tables":[{"name":"S","columns":[{"name":"K","data_type":"Int64"}],"rows":[[1]]},{"name":"T","columns":[{"name":"K","data_type":"Int64"}],"rows":[[1]]}],"relationships":[],"measures":[]}"#;
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, base);
    let a = s.group_begin("A").expect("group A");
    load(&mut s, with_t);
    s.new_workbook();
    let b = s.group_begin("B").expect("group B");
    s.execute("dataModel.addRelationship", json!({"from_table": "S", "from_column": "K", "to_table": "T", "to_column": "K"}))
        .expect("B adds a relationship to T");
    s.group_rollback(a).expect("roll back A while B is open");
    let state = status(&mut s);
    assert!(table_names(&state).contains(&"T".to_string()), "T stays while B's relationship references it");
    assert_eq!(state["relationships"].as_array().expect("relationships").len(), 1);
    s.group_rollback(b).expect("roll back B");
    let state = status(&mut s);
    assert!(!table_names(&state).contains(&"T".to_string()), "T goes once the relationship is rolled back");

    // With no surviving dependents the table is removed immediately.
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, base);
    let a = s.group_begin("A").expect("group A");
    load(&mut s, with_t);
    s.group_rollback(a).expect("roll back A");
    assert!(!table_names(&status(&mut s)).contains(&"T".to_string()), "an unreferenced table is removed by the rollback");
}

/// A later document's successful load of the same JSON owns the model and metadata writes, so an
/// earlier group's rollback does not unload the model (CodeRabbit, #3412).
#[test]
fn an_equal_later_load_is_not_undone_by_an_earlier_rollback() {
    let mut s = Session::new();
    s.new_workbook();
    let a = s.group_begin("A").expect("group A");
    load(&mut s, SALES);
    s.new_workbook();
    load(&mut s, SALES);
    s.group_rollback(a).expect("roll back A");
    let state = status(&mut s);
    assert_eq!(state["loaded"], json!(true), "B's successful load remains available");
    assert_eq!(s.execute("dataModel.evaluate", json!({"measure": "Total"})).expect("evaluate")["value"], json!(30.0));
}

/// Rolling back a group that added the model waits for later live child writes instead of
/// removing the model out from under their inverses (CodeRabbit, #3412).
#[test]
fn a_model_rollback_waits_for_live_child_writes() {
    let mut s = Session::new();
    s.new_workbook();
    let a = s.group_begin("A").expect("group A");
    load(&mut s, SALES);
    s.new_workbook();
    let b = s.group_begin("B").expect("group B");
    s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1"})).expect("B adds Extra");
    s.new_workbook();
    let c = s.group_begin("C").expect("group C");
    s.execute("dataModel.deleteMeasure", json!({"name": "Extra"})).expect("C deletes Extra");

    s.group_rollback(a).expect("roll back A");
    assert_eq!(status(&mut s)["loaded"], json!(true), "A's rollback waited for C's live inverse");
    s.group_rollback(c).expect("roll back C");
    let state = status(&mut s);
    assert!(state["measures"].as_array().expect("measures").iter().any(|measure| measure["name"] == "Extra"), "C's rollback restores B's Extra");
    s.group_rollback(b).expect("roll back B");
    assert_eq!(status(&mut s)["loaded"], json!(false), "after every child write is gone the load rolls back too");
}

/// A measure another group's measure depends on is not removed by the older rollback until the
/// dependent is gone; independent measures still roll back (CodeRabbit, #3412).
#[test]
fn a_measure_rollback_waits_for_a_dependent_measure() {
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.addMeasure", json!({"name": "Base", "formula": "1"})).expect("A adds Base");
    s.new_workbook();
    let b = s.group_begin("B").expect("group B");
    s.execute("dataModel.addMeasure", json!({"name": "Derived", "formula": "[Base] + 1"})).expect("B adds Derived");
    s.group_rollback(a).expect("roll back A while B is open");
    let state = status(&mut s);
    assert!(state["measures"].as_array().expect("measures").iter().any(|measure| measure["name"] == "Base"), "Base stays while Derived needs it");
    assert!(state["measures"].as_array().expect("measures").iter().any(|measure| measure["name"] == "Derived"));
    s.group_rollback(b).expect("roll back B");
    let state = status(&mut s);
    assert!(
        !state["measures"].as_array().expect("measures").iter().any(|measure| measure["name"] == "Base"),
        "Base goes once Derived is rolled back"
    );

    // A measure with no dependent rolls back immediately and leaves another group's measure alone.
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.addMeasure", json!({"name": "Base", "formula": "1"})).expect("A adds Base");
    s.new_workbook();
    let b = s.group_begin("B").expect("group B");
    s.execute("dataModel.addMeasure", json!({"name": "Other", "formula": "1"})).expect("B adds Other");
    s.group_rollback(a).expect("roll back A");
    let state = status(&mut s);
    assert!(!state["measures"].as_array().expect("measures").iter().any(|measure| measure["name"] == "Base"), "Base went back");
    assert!(state["measures"].as_array().expect("measures").iter().any(|measure| measure["name"] == "Other"), "Other stayed");
    s.group_rollback(b).expect("roll back B");
}

/// A date-table mark is not restored onto a column whose type became non-date; when the later
/// type change rolls back, the pending mark is restored (CodeRabbit, #3412).
#[test]
fn a_date_mark_rollback_waits_for_a_compatible_column_type() {
    let model = r#"{
        "tables": [{"name":"Calendar","columns":[{"name":"Date","data_type":"DateTime"}],"rows":[["2024-01-01"],["2024-01-02"]],"date_column":"Date"}],
        "relationships": [], "measures": []
    }"#;
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, model);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.unmarkDateTable", json!({"table": "Calendar"})).expect("A unmarks");
    s.new_workbook();
    let b = s.group_begin("B").expect("group B");
    s.execute("dataModel.setColumnType", json!({"table": "Calendar", "column": "Date", "data_type": "String"})).expect("B sets String");
    s.group_rollback(a).expect("roll back A while B is open");
    let state = status(&mut s);
    assert!(state["tables"][0]["date_column"].is_null(), "A's mark is not restored onto a String column");
    s.group_rollback(b).expect("roll back B");
    let state = status(&mut s);
    assert_eq!(state["tables"][0]["date_column"], json!("Date"), "when the column is DateTime again the pending mark returns");
}

/// Loaded metadata waits with a deferred model rollback, so hidden columns are not exposed while
/// the model another group keeps loaded stays (CodeRabbit, #3412).
#[test]
fn loaded_metadata_rolls_back_with_the_model() {
    let model = r#"{
        "tables": [{"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Secret","data_type":"String","hidden":true}],"rows":[["East","x"]]}],
        "relationships": [], "measures": []
    }"#;
    let mut s = Session::new();
    s.new_workbook();
    let a = s.group_begin("A").expect("group A");
    load(&mut s, model);
    s.new_workbook();
    let b = s.group_begin("B").expect("group B");
    s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1"})).expect("B adds a measure");
    s.group_rollback(a).expect("roll back A while B is open");
    let state = status(&mut s);
    assert_eq!(state["loaded"], json!(true), "B's measure kept the model loaded");
    assert_eq!(column(&state, "Sales", "Secret")["hidden"], json!(true), "the loaded metadata stayed with the model");
    s.group_rollback(b).expect("roll back B");
    assert_eq!(status(&mut s)["loaded"], json!(false), "the model goes once B's measure is gone");
}

/// A measure formula that introduces a cycle is refused before it commits, while an imported
/// cyclic model can still be repaired or have its measures removed (CodeRabbit, #3412).
#[test]
fn measure_cycles_are_rejected_and_imported_cycles_repaired() {
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    let error = s.execute("dataModel.addMeasure", json!({"name": "Selfie", "formula": "[Selfie]"})).expect_err("self-reference is a cycle");
    assert!(error.to_string().contains("circular"), "{error}");
    assert!(
        status(&mut s)["measures"].as_array().expect("measures").iter().all(|measure| measure["name"] != "Selfie"),
        "the refused add left no measure"
    );
    let error = s.execute("dataModel.updateMeasure", json!({"name": "Total", "formula": "[Total] + 1"})).expect_err("self-reference update");
    assert!(error.to_string().contains("circular"), "{error}");
    assert_eq!(measure(&status(&mut s), "Total")["formula"], json!("SUM(Sales[Amount])"), "the refused update left the formula");

    // An imported cycle loads (the store validates syntax, not dependencies) and can be repaired.
    let cyclic = r#"{
        "tables": [{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[1]]}],
        "relationships": [],
        "measures": [
            {"name":"A","formula":"[B]","table":"Sales"},
            {"name":"B","formula":"[A]","table":"Sales"}
        ]
    }"#;
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, cyclic);
    s.execute("dataModel.updateMeasure", json!({"name": "A", "formula": "1"})).expect("repair A");
    assert_eq!(measure(&status(&mut s), "A")["formula"], json!("1"));
    s.execute("dataModel.deleteMeasure", json!({"name": "B"})).expect("remove the other half of the broken pair");
}

/// Closing a document discards its group and retires its steps, but a step another workbook ran
/// inside the still-open closure is not that group's step; a post-close DAX edit with playback
/// document 0 still is (CodeRabbit, #3412).
#[test]
fn a_closed_groups_recording_owner_is_only_the_steps_it_owns() {
    let mut s = Session::new();
    s.new_workbook(); // A
    s.new_workbook(); // B, active
    s.start_recording();
    let failed: Result<(), gridcraft_engine::EngineError> = s.grouped("Doomed", |s| {
        s.execute("file.close", json!({"force": true, "document": true}))?;
        s.execute("cell.set", json!({"sheet": 0, "cell": "A1", "value": "other workbook"}))?;
        Err(gridcraft_engine::EngineError::Other("the step after the edit failed".into()))
    });
    assert!(failed.is_err());
    let recorded: Vec<String> = s.stop_recording().expect("recording").steps.iter().map(|step| step.id.clone()).collect();
    assert!(recorded.iter().any(|id| id == "cell.set"), "the other workbook's step must stay in the recording: {recorded:?}");

    // A post-close DAX edit has no playback document (0) and belongs to the closed group, so its
    // step leaves the recording with the rollback.
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    s.start_recording();
    let failed: Result<(), gridcraft_engine::EngineError> = s.grouped("Doomed", |s| {
        s.execute("file.close", json!({"force": true, "document": true}))?;
        s.execute("dataModel.addMeasure", json!({"name": "AfterClose", "formula": "1"}))?;
        Err(gridcraft_engine::EngineError::Other("the step after the edit failed".into()))
    });
    let failed = failed.expect_err("the deliberate post-close failure");
    assert!(failed.to_string().contains("the step after the edit failed"), "{failed}");
    let recorded: Vec<String> = s.stop_recording().expect("recording").steps.iter().map(|step| step.id.clone()).collect();
    assert!(recorded.is_empty(), "the rolled-back group's post-close DAX step left the recording: {recorded:?}");
    assert!(s.documents().is_empty());
    assert!(!status(&mut s)["measures"].as_array().expect("measures").iter().any(|measure| measure["name"] == "AfterClose"));
}

/// Rows wider than the table's columns — which `dataModel.load` accepts — come back on rollback
/// instead of blocking the row inverse (CodeRabbit, #3412).
#[test]
fn a_load_rollback_restores_rows_wider_than_the_columns() {
    let wide = r#"{"tables":[{"name":"K","columns":[{"name":"C","data_type":"Int64"}],"rows":[[1,99]]}],"relationships":[],"measures":[]}"#;
    let narrow = r#"{"tables":[{"name":"K","columns":[{"name":"C","data_type":"Int64"}],"rows":[[2]]}],"relationships":[],"measures":[]}"#;
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, wide);
    let a = s.group_begin("A").expect("group A");
    load(&mut s, narrow);
    s.group_rollback(a).expect("roll back A");
    let sum = s.execute("dataModel.evaluate", json!({"formula": "SUM(K[C])"})).expect("evaluate");
    assert_eq!(sum["value"].as_f64(), Some(1.0), "the loader-accepted row came back: {sum}");
}

/// A same-layout load that replaces rows and moves the date mark together rolls back as a pair
/// even when each inverse is invalid while waiting for the other (CodeRabbit, #3412).
#[test]
fn a_load_rollback_restores_rows_and_date_mark_that_validate_each_other() {
    let mut s = Session::new();
    s.new_workbook();
    load(
        &mut s,
        r#"{"tables":[{"name":"T","columns":[{"name":"A","data_type":"DateTime"},{"name":"B","data_type":"DateTime"},{"name":"N","data_type":"Int64"}],"rows":[[{"$dateTime":45292},{"$dateTime":45292},1],[{"$dateTime":45293},{"$dateTime":45294},1]]}],"relationships":[],"measures":[]}"#,
    );
    s.execute("dataModel.markDateTable", json!({"table": "T", "column": "A"})).expect("mark A");
    let g = s.group_begin("G").expect("group G");
    load(
        &mut s,
        r#"{"tables":[{"name":"T","columns":[{"name":"A","data_type":"DateTime"},{"name":"B","data_type":"DateTime"},{"name":"N","data_type":"Int64"}],"date_column":"B","rows":[[{"$dateTime":45292},{"$dateTime":45292},5],[{"$dateTime":45294},{"$dateTime":45293},5]]}],"relationships":[],"measures":[]}"#,
    );
    s.group_rollback(g).expect("roll back G");
    let state = status(&mut s);
    assert_eq!(state["tables"][0]["date_column"], json!("A"), "the original date mark came back: {state}");
    let total = s.execute("dataModel.evaluate", json!({"formula": "SUM(T[N])"})).expect("evaluate").clone();
    assert_eq!(total["value"].as_f64(), Some(2.0), "the original rows came back: {total}");
}

/// A load that swaps two columns' declared types and moves the date mark rolls back even though
/// the rows, the column type and the mark each wait on the next (CodeRabbit, #3412).
#[test]
fn a_load_rollback_breaks_a_three_way_type_rows_and_mark_wait() {
    let mut s = Session::new();
    s.new_workbook();
    load(
        &mut s,
        r#"{"tables":[{"name":"T","columns":[{"name":"A","data_type":"String"},{"name":"B","data_type":"DateTime"},{"name":"N","data_type":"Int64"}],"date_column":"B","rows":[["bad",{"$dateTime":45292},1],["worse",{"$dateTime":45293},1]]}],"relationships":[],"measures":[]}"#,
    );
    let g = s.group_begin("G").expect("group G");
    load(
        &mut s,
        r#"{"tables":[{"name":"T","columns":[{"name":"A","data_type":"DateTime"},{"name":"B","data_type":"String"},{"name":"N","data_type":"Int64"}],"date_column":"A","rows":[[{"$dateTime":45292},"x",5],[{"$dateTime":45293},"y",5]]}],"relationships":[],"measures":[]}"#,
    );
    s.group_rollback(g).expect("roll back G");
    let state = status(&mut s);
    assert_eq!(state["tables"][0]["date_column"], json!("B"), "the original mark came back: {state}");
    assert_eq!(state["tables"][0]["columns"][0]["type"], json!("String"), "column A's type came back: {state}");
    assert_eq!(state["tables"][0]["columns"][1]["type"], json!("DateTime"), "column B's type came back: {state}");
    let total = s.execute("dataModel.evaluate", json!({"formula": "SUM(T[N])"})).expect("evaluate").clone();
    assert_eq!(total["value"].as_f64(), Some(2.0), "the original rows came back: {total}");
}

/// An equal-name `updateMeasure` claim leaves an earlier group's formula rollback alone, while it
/// still keeps that group's rename rollback from undoing the name (CodeRabbit, #3412).
#[test]
fn an_equal_name_measure_claim_blocks_a_rename_but_not_a_formula_rollback() {
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.updateMeasure", json!({"name": "Total", "formula": "1"})).expect("A edits the formula");
    s.new_workbook();
    s.execute("dataModel.updateMeasure", json!({"name": "Total", "new_name": "Total"})).expect("B claims the name");
    s.group_rollback(a).expect("roll back A");
    let state = status(&mut s);
    assert_eq!(measure(&state, "Total")["formula"], json!("SUM(Sales[Amount])"), "A's formula edit went back");

    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, SALES);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.updateMeasure", json!({"name": "Total", "new_name": "Grand"})).expect("A renames");
    s.new_workbook();
    s.execute("dataModel.updateMeasure", json!({"name": "Grand", "new_name": "Grand"})).expect("B claims the name");
    s.group_rollback(a).expect("roll back A");
    let state = status(&mut s);
    assert_eq!(measure(&state, "Grand")["name"], json!("Grand"), "B's name claim kept the rename: {state}");
    assert_eq!(measure(&state, "Total"), Json::Null, "the old name did not come back: {state}");
}

/// A later independent measure at a deleted measure's position is not a rename: restoring the
/// deleted measure must not be blocked by an equal-name claim on the new measure.
#[test]
fn an_independent_measure_at_a_deleted_measures_position_does_not_block_its_restore() {
    let one = r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]}],"relationships":[],"measures":[{"name":"M","formula":"1","table":"Sales"}]}"#;
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, one);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.deleteMeasure", json!({"name": "M"})).expect("A deletes M");
    s.new_workbook();
    s.execute("dataModel.addMeasure", json!({"name": "N", "formula": "1", "table": "Sales"})).expect("B adds N");
    s.execute("dataModel.updateMeasure", json!({"name": "N", "new_name": "N"})).expect("B claims N");
    s.group_rollback(a).expect("roll back A");
    let state = status(&mut s);
    assert_eq!(measure(&state, "M")["formula"], json!("1"), "the deleted measure came back: {state}");
    assert_eq!(measure(&state, "N")["formula"], json!("1"), "the independent measure stayed: {state}");
}

/// A name-claim inverse cannot overwrite a formula a later document assigned (CodeRabbit, #3412).
#[test]
fn a_name_claim_rollback_does_not_restore_the_claimed_measures_formula() {
    let one = r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]}],"relationships":[],"measures":[{"name":"M","formula":"0","table":"Sales"}]}"#;
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, one);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.updateMeasure", json!({"name": "M", "new_name": "M", "formula": "1"})).expect("A claims M and edits its formula");
    s.new_workbook();
    s.execute("dataModel.updateMeasure", json!({"name": "M", "formula": "1"})).expect("B assigns the same formula");
    s.group_rollback(a).expect("roll back A");
    let state = status(&mut s);
    assert_eq!(measure(&state, "M")["formula"], json!("1"), "the later formula stands: {state}");
    assert_eq!(measure(&state, "M")["name"], json!("M"), "the name stayed claimed: {state}");
}

/// A joint restore must not put string values under a column type a later document declared
/// (CodeRabbit, #3412).
#[test]
fn a_joint_restore_keeps_a_surviving_column_type_constraint() {
    let mut s = Session::new();
    s.new_workbook();
    load(
        &mut s,
        r#"{"tables":[{"name":"T","columns":[{"name":"A","data_type":"String"},{"name":"B","data_type":"DateTime"},{"name":"C","data_type":"String"}],"date_column":"B","rows":[["bad",{"$dateTime":45292},"bad"],["worse",{"$dateTime":45293},"bad"]]}],"relationships":[],"measures":[]}"#,
    );
    let g = s.group_begin("G").expect("group G");
    load(
        &mut s,
        r#"{"tables":[{"name":"T","columns":[{"name":"A","data_type":"DateTime"},{"name":"B","data_type":"String"},{"name":"C","data_type":"String"}],"date_column":"A","rows":[[{"$dateTime":45292},"x",1],[{"$dateTime":45293},"y",2]]}],"relationships":[],"measures":[]}"#,
    );
    s.new_workbook();
    s.execute("dataModel.setColumnType", json!({"table": "T", "column": "C", "data_type": "Int64"})).expect("C becomes Int64");
    s.group_rollback(g).expect("roll back G");
    let state = status(&mut s);
    assert_eq!(column(&state, "T", "C")["type"], json!("Int64"), "the later type stands: {state}");
    let sum = s.execute("dataModel.evaluate", json!({"formula": "SUM(T[C])"})).expect("evaluate").clone();
    assert_eq!(sum["value"].as_f64(), Some(3.0), "the numeric C values stayed: {sum}");
}

/// A pre-existing accepted row snapshot does not supersede a type rollback, while a later
/// conflicting row write still does (CodeRabbit, #3412).
#[test]
fn an_older_permanent_row_snapshot_does_not_block_a_type_restore() {
    let typed = r#"{"tables":[{"name":"T","columns":[{"name":"K","data_type":"Int64"}],"rows":[[1]]}],"relationships":[],"measures":[]}"#;
    let accepted = r#"{"tables":[{"name":"T","columns":[{"name":"K","data_type":"Int64"}],"rows":[["bad"]]}],"relationships":[],"measures":[]}"#;
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, typed);
    load(&mut s, accepted);
    let g = s.group_begin("G").expect("group G");
    s.execute("dataModel.setColumnType", json!({"table": "T", "column": "K", "data_type": "String"})).expect("K becomes String");
    s.group_rollback(g).expect("roll back G");
    let state = status(&mut s);
    assert_eq!(column(&state, "T", "K")["type"], json!("Int64"), "the type came back: {state}");
}

/// A rename association finds the renamed measure by its target name even after another document
/// deleted a sibling and shifted its index (CodeRabbit, #3412).
#[test]
fn a_rename_claim_finds_the_renamed_measure_by_name_after_a_sibling_is_deleted() {
    let two = r#"{"tables":[{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]}],"relationships":[],"measures":[{"name":"P","formula":"1","table":"Sales"},{"name":"M","formula":"1","table":"Sales"}]}"#;
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, two);
    let a = s.group_begin("A").expect("group A");
    s.execute("dataModel.updateMeasure", json!({"name": "M", "new_name": "N"})).expect("A renames M to N");
    s.new_workbook();
    s.execute("dataModel.deleteMeasure", json!({"name": "P"})).expect("B deletes P");
    s.execute("dataModel.updateMeasure", json!({"name": "N", "new_name": "N"})).expect("B claims N");
    s.group_rollback(a).expect("roll back A");
    let state = status(&mut s);
    assert_eq!(measure(&state, "N")["formula"], json!("1"), "the renamed measure stayed: {state}");
    assert_eq!(measure(&state, "M"), Json::Null, "the old name did not come back: {state}");
    assert_eq!(measure(&state, "P"), Json::Null, "the deleted sibling stayed deleted: {state}");
}

/// A joint restore whose cycle restores an accepted type/row pair succeeds even when the loader
/// accepted a row that the original declared type rejects (CodeRabbit, #3412).
#[test]
fn a_joint_restore_accepts_a_cycle_restored_type_for_an_accepted_row() {
    let mut s = Session::new();
    s.new_workbook();
    load(
        &mut s,
        r#"{"tables":[{"name":"T","columns":[{"name":"A","data_type":"Int64"},{"name":"B","data_type":"DateTime"},{"name":"N","data_type":"Int64"}],"date_column":"B","rows":[["bad",{"$dateTime":45292},1],["worse",{"$dateTime":45293},1]]}],"relationships":[],"measures":[]}"#,
    );
    let g = s.group_begin("G").expect("group G");
    load(
        &mut s,
        r#"{"tables":[{"name":"T","columns":[{"name":"A","data_type":"DateTime"},{"name":"B","data_type":"String"},{"name":"N","data_type":"Int64"}],"date_column":"A","rows":[[{"$dateTime":45292},"x",5],[{"$dateTime":45293},"y",5]]}],"relationships":[],"measures":[]}"#,
    );
    s.group_rollback(g).expect("roll back G");
    let state = status(&mut s);
    assert_eq!(state["tables"][0]["date_column"], json!("B"), "the original mark came back: {state}");
    assert_eq!(state["tables"][0]["columns"][0]["type"], json!("Int64"), "column A's original type came back: {state}");
    assert_eq!(state["tables"][0]["columns"][1]["type"], json!("DateTime"), "column B's original type came back: {state}");
    let total = s.execute("dataModel.evaluate", json!({"formula": "SUM(T[N])"})).expect("evaluate").clone();
    assert_eq!(total["value"].as_f64(), Some(2.0), "the original rows came back: {total}");
}

/// A joint restore does not overwrite a summarization rule a later document assigned
/// (CodeRabbit, #3412).
#[test]
fn a_joint_restore_keeps_a_later_summarization_rule() {
    let mut s = Session::new();
    s.new_workbook();
    load(
        &mut s,
        r#"{"tables":[{"name":"T","columns":[{"name":"A","data_type":"String"},{"name":"B","data_type":"DateTime"},{"name":"N","data_type":"Int64"}],"date_column":"B","rows":[["bad",{"$dateTime":45292},1],["worse",{"$dateTime":45293},1]]}],"relationships":[],"measures":[]}"#,
    );
    let g = s.group_begin("G").expect("group G");
    load(
        &mut s,
        r#"{"tables":[{"name":"T","columns":[{"name":"A","data_type":"DateTime"},{"name":"B","data_type":"String"},{"name":"N","data_type":"Int64"}],"date_column":"A","rows":[[{"$dateTime":45292},"x",5],[{"$dateTime":45293},"y",5]]}],"relationships":[],"measures":[]}"#,
    );
    s.new_workbook();
    s.execute("dataModel.setSummarizeBy", json!({"table": "T", "column": "N", "summarize_by": "Average"})).expect("N summarizes Average");
    s.group_rollback(g).expect("roll back G");
    let state = status(&mut s);
    assert_eq!(column(&state, "T", "N")["summarize_by"], json!("Average"), "the later summarization stayed: {state}");
    assert_eq!(state["tables"][0]["date_column"], json!("B"), "the original mark came back: {state}");
    assert_eq!(state["tables"][0]["columns"][0]["type"], json!("String"), "column A's type came back: {state}");
    assert_eq!(state["tables"][0]["columns"][1]["type"], json!("DateTime"), "column B's type came back: {state}");
    let total = s.execute("dataModel.evaluate", json!({"formula": "SUM(T[N])"})).expect("evaluate").clone();
    assert_eq!(total["value"].as_f64(), Some(2.0), "the original rows came back: {total}");
}

/// Two groups whose row and type inverses wait through each other's whole-model load marker
/// both roll back together, in either order (CodeRabbit, #3412).
#[test]
fn two_group_row_and_type_rollbacks_resolve_together() {
    let base = r#"{"tables":[{"name":"T","columns":[{"name":"K","data_type":"Int64"}],"rows":[[1]]}],"relationships":[],"measures":[]}"#;
    let accepted = r#"{"tables":[{"name":"T","columns":[{"name":"K","data_type":"Int64"}],"rows":[["bad"]]}],"relationships":[],"measures":[]}"#;
    for reverse in [false, true] {
        let mut s = Session::new();
        s.new_workbook();
        load(&mut s, base);
        let a = s.group_begin("A").expect("group A");
        load(&mut s, accepted);
        s.new_workbook();
        let b = s.group_begin("B").expect("group B");
        load(&mut s, accepted);
        s.execute("dataModel.setColumnType", json!({"table": "T", "column": "K", "data_type": "String"})).expect("B sets String");
        if reverse {
            s.group_rollback(b).expect("roll back B first");
            s.group_rollback(a).expect("roll back A second");
        } else {
            s.group_rollback(a).expect("roll back A first");
            s.group_rollback(b).expect("roll back B second");
        }
        let state = status(&mut s);
        assert_eq!(column(&state, "T", "K")["type"], json!("Int64"), "the original type came back (reverse={reverse}): {state}");
        let sum = s.execute("dataModel.evaluate", json!({"formula": "SUM(T[K])"})).expect("evaluate").clone();
        assert_eq!(sum["value"].as_f64(), Some(1.0), "the original row came back (reverse={reverse}): {sum}");
    }
    // Without B's reload, rolling back A alone restores the original type and row.
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, base);
    let a = s.group_begin("A").expect("group A");
    load(&mut s, accepted);
    s.group_rollback(a).expect("roll back A");
    let state = status(&mut s);
    assert_eq!(column(&state, "T", "K")["type"], json!("Int64"));
    let sum = s.execute("dataModel.evaluate", json!({"formula": "SUM(T[K])"})).expect("evaluate").clone();
    assert_eq!(sum["value"].as_f64(), Some(1.0));
}

/// A stale deferred type inverse left waiting on a rows write cannot overwrite a later permanent
/// type assignment during a joint restore (CodeRabbit, #3412).
#[test]
fn a_stale_deferred_type_inverse_does_not_overwrite_a_permanent_type() {
    let baseline = r#"{"tables":[{"name":"T","columns":[{"name":"A","data_type":"String"},{"name":"B","data_type":"DateTime"},{"name":"C","data_type":"Int64"}],"date_column":"B","rows":[["bad",{"$dateTime":45292},"bad"],["worse",{"$dateTime":45293},"bad"]]}],"relationships":[],"measures":[]}"#;
    let replacement = r#"{"tables":[{"name":"T","columns":[{"name":"A","data_type":"String"},{"name":"B","data_type":"DateTime"},{"name":"C","data_type":"Int64"}],"date_column":"B","rows":[["x",{"$dateTime":45292},{"$dateTime":45292}],["y",{"$dateTime":45293},{"$dateTime":45293}]]}],"relationships":[],"measures":[]}"#;
    let run = |permanent: bool| -> Json {
        let mut s = Session::new();
        s.new_workbook();
        load(&mut s, baseline);
        let g = s.group_begin("G").expect("group G");
        load(&mut s, replacement);
        s.new_workbook();
        let h = s.group_begin("H").expect("group H");
        s.execute("dataModel.setColumnType", json!({"table": "T", "column": "C", "data_type": "DateTime"})).expect("H sets DateTime");
        s.group_rollback(h).expect("roll back H");
        if permanent {
            s.new_workbook();
            s.execute("dataModel.setColumnType", json!({"table": "T", "column": "C", "data_type": "String"})).expect("P sets String");
        }
        s.group_rollback(g).expect("roll back G");
        status(&mut s)
    };
    let with_permanent = run(true);
    assert_eq!(column(&with_permanent, "T", "C")["type"], json!("String"), "the permanent String stays: {with_permanent}");
    let control = run(false);
    assert_eq!(column(&control, "T", "C")["type"], json!("Int64"), "without the permanent write C comes back: {control}");
}

/// A whole-model joint rollback keeps a measure another document added permanently
/// (CodeRabbit, #3412).
#[test]
fn a_joint_model_restore_keeps_a_later_permanent_measure() {
    let base = r#"{"tables":[{"name":"T","columns":[{"name":"K","data_type":"Int64"}],"rows":[[1]]}],"relationships":[],"measures":[{"name":"Base","formula":"1","table":"T"}]}"#;
    let accepted = r#"{"tables":[{"name":"T","columns":[{"name":"K","data_type":"Int64"}],"rows":[["bad"]]}],"relationships":[],"measures":[{"name":"Base","formula":"1","table":"T"}]}"#;
    for reverse in [false, true] {
        let mut s = Session::new();
        s.new_workbook();
        load(&mut s, base);
        let a = s.group_begin("A").expect("group A");
        load(&mut s, accepted);
        s.new_workbook();
        let b = s.group_begin("B").expect("group B");
        load(&mut s, accepted);
        s.execute("dataModel.setColumnType", json!({"table": "T", "column": "K", "data_type": "String"})).expect("B sets String");
        s.new_workbook();
        s.execute("dataModel.addMeasure", json!({"name": "Extra", "formula": "1", "table": "T"})).expect("permanent Extra measure");
        s.execute("dataModel.addMeasure", json!({"name": "Later", "formula": "1", "table": "T"})).expect("permanent Later measure");
        if reverse {
            s.group_rollback(b).expect("roll back B first");
            s.group_rollback(a).expect("roll back A second");
        } else {
            s.group_rollback(a).expect("roll back A first");
            s.group_rollback(b).expect("roll back B second");
        }
        let state = status(&mut s);
        assert_eq!(column(&state, "T", "K")["type"], json!("Int64"), "the original type came back (reverse={reverse}): {state}");
        let sum = s.execute("dataModel.evaluate", json!({"formula": "SUM(T[K])"})).expect("evaluate").clone();
        assert_eq!(sum["value"].as_f64(), Some(1.0), "the original row came back (reverse={reverse}): {sum}");
        let names: Vec<&str> = state["measures"].as_array().expect("measures").iter().map(|m| m["name"].as_str().expect("name")).collect();
        assert_eq!(names, ["Base", "Extra", "Later"], "the surviving measure order is preserved (reverse={reverse}): {state}");
    }
}

/// A rollback snapshot does not drop a dependent measure another document added permanently
/// (CodeRabbit, #3412).
#[test]
fn a_joint_model_restore_keeps_a_dependent_measure_with_its_prerequisite() {
    let base = r#"{"tables":[{"name":"T","columns":[{"name":"K","data_type":"Int64"}],"rows":[[1]]}],"relationships":[],"measures":[{"name":"M","formula":"1","table":"T"}]}"#;
    let changed = r#"{"tables":[{"name":"T","columns":[{"name":"K","data_type":"Int64"}],"rows":[["bad"]]}],"relationships":[],"measures":[{"name":"M","formula":"1","table":"T"}]}"#;
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, base);
    let g = s.group_begin("G").expect("group G");
    load(&mut s, changed);
    s.new_workbook();
    s.execute("dataModel.addMeasure", json!({"name": "Derived", "formula": "[M]", "table": "T"})).expect("permanent Derived measure");
    assert_eq!(measure(&status(&mut s), "Derived")["formula"], json!("[M]"), "Derived exists before rollback");
    s.group_rollback(g).expect("roll back G");
    let state = status(&mut s);
    assert_eq!(measure(&state, "M")["formula"], json!("1"), "the prerequisite stayed: {state}");
    assert_eq!(measure(&state, "Derived")["formula"], json!("[M]"), "the dependent measure stayed: {state}");
    assert_eq!(s.execute("dataModel.evaluate", json!({"measure": "Derived"})).expect("evaluate Derived")["value"], json!(1));
}

/// A cycle-restored formula that already referenced an absent name in the accepted snapshot is
/// not rejected as a new dependency failure (CodeRabbit, #3412).
#[test]
fn a_joint_restore_allows_an_accepted_missing_reference_in_a_restored_formula() {
    let base = r#"{"tables":[{"name":"T","columns":[{"name":"K","data_type":"Int64"}],"rows":[[1]]}],"relationships":[],"measures":[{"name":"M","formula":"[Missing]","table":"T"}]}"#;
    let changed = r#"{"tables":[{"name":"T","columns":[{"name":"K","data_type":"Int64"}],"rows":[["bad"]]}],"relationships":[],"measures":[{"name":"M","formula":"1","table":"T"}]}"#;
    let mut s = Session::new();
    s.new_workbook();
    load(&mut s, base);
    let a = s.group_begin("A").expect("group A");
    load(&mut s, changed);
    s.new_workbook();
    let b = s.group_begin("B").expect("group B");
    load(&mut s, changed);
    s.execute("dataModel.setColumnType", json!({"table": "T", "column": "K", "data_type": "String"})).expect("B sets String");
    s.group_rollback(a).expect("roll back A");
    s.group_rollback(b).expect("roll back B");
    let state = status(&mut s);
    assert_eq!(measure(&state, "M")["formula"], json!("[Missing]"), "the accepted missing-reference formula came back: {state}");
    assert_eq!(column(&state, "T", "K")["type"], json!("Int64"), "the type came back: {state}");
    let sum = s.execute("dataModel.evaluate", json!({"formula": "SUM(T[K])"})).expect("evaluate").clone();
    assert_eq!(sum["value"].as_f64(), Some(1.0), "the original row came back: {sum}");
}
