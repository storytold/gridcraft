//! The Power Pivot Data View's sort/filter state: `dataModel.view` and the view-state commands.
//! View state changes what the window shows, never the model, and `dataModel.load` resets it.

use gridcraft_engine::Session;
use serde_json::{Value as Json, json};

const MODEL: &str = r#"{
    "tables": [
        {"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"},{"name":"Secret","data_type":"String","hidden":true}],
         "rows":[["East",10,"x"],["West",30,"y"],["East",20,"z"]]},
        {"name":"Regions","columns":[{"name":"Region","data_type":"String"},{"name":"SortKey","data_type":"Int64"}],
         "rows":[["East",2],["West",1]]}
    ],
    "relationships": [{"from_table":"Sales","from_column":"Region","to_table":"Regions","to_column":"Region"}],
    "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
}"#;

fn load() -> Session {
    let mut s = Session::new();
    s.execute("dataModel.load", json!({"json": MODEL})).expect("load model");
    s
}

fn rows_of(s: &mut Session, params: Json) -> Json {
    s.execute("dataModel.view", params).expect("view")
}

fn amounts(view: &Json) -> Vec<f64> {
    view["rows"].as_array().expect("rows").iter().map(|row| row[1].as_f64().expect("number")).collect()
}

fn row_numbers(view: &Json) -> Vec<u64> {
    view["row_numbers"].as_array().expect("row numbers").iter().map(|row| row.as_u64().expect("index")).collect()
}

#[test]
fn view_hides_hidden_columns_and_reports_the_view_state() {
    let mut s = load();
    let view = rows_of(&mut s, json!({"table": "sales"}));
    assert_eq!(view["table"], json!("Sales"), "the reply keeps the model's spelling");
    assert_eq!(view["columns"], json!(["Region", "Amount"]), "the hidden column is out of the grid");
    assert_eq!(view["hidden"], json!(["Secret"]));
    assert_eq!(view["column_indexes"], json!([0, 1]));
    assert_eq!(view["text_rows"][1], json!(["West", "30"]), "the grid paints the model's text, not a JSON number");
    assert_eq!(row_numbers(&view), vec![0, 1, 2]);
    assert_eq!(view["sort"], Json::Null);
    assert_eq!(view["filters"], json!([]));
    assert_eq!(view["view_state"], json!(true), "the reply says it is view state, not model data");
    assert_eq!(view["total_rows"], json!(3));

    // Show Hidden is a window setting: the same query with the toggle on returns the column.
    let view = rows_of(&mut s, json!({"table": "Sales", "show_hidden": true}));
    assert_eq!(view["columns"], json!(["Region", "Amount", "Secret"]));
}

#[test]
fn header_filter_values_cover_the_whole_table_even_when_filtered() {
    let mut s = load();
    s.execute("dataModel.setFilter", json!({"table": "Sales", "column": "Region", "values": ["East"]})).expect("filter");
    let view = rows_of(&mut s, json!({"table": "Sales"}));
    assert_eq!(row_numbers(&view), vec![0, 2]);
    assert_eq!(view["filter_values"]["Region"], json!(["East", "West"]), "West is still offered after the filter hides it");
    assert_eq!(view["filter_values"]["Amount"], json!(["10", "20", "30"]), "the filtered-out value is still a candidate");
}

#[test]
fn sorting_orders_the_view_but_never_the_model() {
    let mut s = load();
    let reply = s.execute("dataModel.sortTable", json!({"table": "Sales", "column": "Amount", "descending": true})).expect("sort");
    assert_eq!(reply["view_state"], json!(true));
    assert_eq!(reply["sort"]["column"], json!("Amount"));
    assert_eq!(reply["sort"]["descending"], json!(true));
    assert_eq!(amounts(&rows_of(&mut s, json!({"table": "Sales"}))), vec![30.0, 20.0, 10.0]);
    assert_eq!(row_numbers(&rows_of(&mut s, json!({"table": "Sales"}))), vec![1, 2, 0], "the gutter keeps the model row numbers");
    assert_eq!(s.execute("dataModel.status", json!({})).expect("status")["tables"][0]["rows"], json!(3));

    // The model itself is untouched: a table expression still returns the stored row order.
    let table = s.execute("dataModel.evaluate", json!({"formula": "Sales", "table": true})).expect("table");
    assert_eq!(table["rows"][0][1], json!(10));

    s.execute("dataModel.clearSort", json!({"table": "Sales"})).expect("clear sort");
    assert_eq!(row_numbers(&rows_of(&mut s, json!({"table": "Sales"}))), vec![0, 1, 2]);
    // Clearing a sort that is not set is a no-op, not an error.
    s.execute("dataModel.clearSort", json!({"table": "Sales"})).expect("clear sort twice");
}

#[test]
fn filters_keep_the_allowed_values_per_column() {
    let mut s = load();
    s.execute("dataModel.setFilter", json!({"table": "Sales", "column": "Region", "values": ["East"]})).expect("filter");
    let filtered = rows_of(&mut s, json!({"table": "Sales"}));
    assert_eq!(row_numbers(&filtered), vec![0, 2]);
    assert_eq!(filtered["filters"], json!([{"column": "Region", "values": ["East"]}]));
    assert_eq!(filtered["visible_rows"], json!(2));

    // A second column's filter is ANDed with the first.
    s.execute("dataModel.setFilter", json!({"table": "Sales", "column": "Amount", "values": ["20"]})).expect("filter amount");
    assert_eq!(row_numbers(&rows_of(&mut s, json!({"table": "Sales"}))), vec![2]);

    // An empty value list clears that column's filter.
    s.execute("dataModel.setFilter", json!({"table": "Sales", "column": "Amount", "values": []})).expect("clear column filter");
    assert_eq!(row_numbers(&rows_of(&mut s, json!({"table": "Sales"}))), vec![0, 2]);

    s.execute("dataModel.clearFilters", json!({"table": "Sales"})).expect("clear filters");
    let all = rows_of(&mut s, json!({"table": "Sales"}));
    assert_eq!(row_numbers(&all), vec![0, 1, 2]);
    assert_eq!(all["filters"], json!([]));

    // Filter values are the text the grid paints, so a number filter matches its painted text.
    s.execute("dataModel.setFilter", json!({"table": "Sales", "column": "Amount", "values": ["30"]})).expect("numeric text filter");
    assert_eq!(row_numbers(&rows_of(&mut s, json!({"table": "Sales"}))), vec![1]);
}

#[test]
fn sort_by_column_orders_through_a_relationship() {
    let mut s = load();
    let reply = s
        .execute("dataModel.sortByColumn", json!({"table": "sales", "by_table": "regions", "by_column": "sortkey", "descending": false}))
        .expect("sort by column");
    assert_eq!(reply["sort"]["column"], json!("Region"), "the key column is resolved from the relationship");
    assert_eq!(reply["sort"]["by_table"], json!("Regions"));
    assert_eq!(reply["sort"]["by_column"], json!("SortKey"));
    // West sorts first (SortKey 1), then the two East rows in their stored order.
    assert_eq!(row_numbers(&rows_of(&mut s, json!({"table": "Sales"}))), vec![1, 0, 2]);
    // Descending reverses it; the equal East rows keep their relative order (stable sort).
    s.execute("dataModel.sortByColumn", json!({"table": "Sales", "by_table": "Regions", "by_column": "SortKey", "descending": true}))
        .expect("descending");
    assert_eq!(row_numbers(&rows_of(&mut s, json!({"table": "Sales"}))), vec![0, 2, 1]);
}

#[test]
fn sort_by_column_needs_a_relationship_and_disambiguates_its_key() {
    let mut s = load();
    let error = s
        .execute("dataModel.sortByColumn", json!({"table": "Sales", "by_table": "Sales", "by_column": "Amount"}))
        .expect_err("a table cannot sort by itself");
    assert!(error.to_string().contains("related table"), "{error}");
    let error = s
        .execute("dataModel.sortByColumn", json!({"table": "Regions", "by_table": "Sales", "by_column": "Amount", "column": "SortKey"}))
        .expect_err("no relationship joins Regions and Sales on SortKey");
    assert!(error.to_string().contains("no relationship"), "{error}");
    // With `column` omitted the single existing relationship is used in the other direction too.
    s.execute("dataModel.sortByColumn", json!({"table": "Regions", "by_table": "Sales", "by_column": "Amount"})).expect("reverse direction sort");

    // Two relationships between the same tables need `column` to choose the key.
    let two_links = r#"{
        "tables": [
            {"name":"A","columns":[{"name":"K1"},{"name":"K2"}],"rows":[[1,10],[2,20]]},
            {"name":"B","columns":[{"name":"K1"},{"name":"K2"},{"name":"Label"}],"rows":[[1,20,"a"],[2,10,"b"]]}
        ],
        "relationships": [
            {"from_table":"A","from_column":"K1","to_table":"B","to_column":"K1"},
            {"from_table":"A","from_column":"K2","to_table":"B","to_column":"K2"}
        ],
        "measures": []
    }"#;
    let mut s = Session::new();
    s.execute("dataModel.load", json!({"json": two_links})).expect("load");
    let error = s.execute("dataModel.sortByColumn", json!({"table": "A", "by_table": "B", "by_column": "Label"})).expect_err("ambiguous key");
    assert!(error.to_string().contains("more than one relationship"), "{error}");
    s.execute("dataModel.sortByColumn", json!({"table": "A", "by_table": "B", "by_column": "Label", "column": "K2"})).expect("chosen key");
    // K2 maps A row 0 (10) to "b" and row 1 (20) to "a", so the chosen key orders row 1 first;
    // ignoring `column` and using K1 would leave [0, 1].
    assert_eq!(row_numbers(&rows_of(&mut s, json!({"table": "A"}))), vec![1, 0]);
}

#[test]
fn a_date_column_paints_and_filters_as_iso_text() {
    // Serial 45292 is 2024-01-01; the second column carries a time of day.
    let model = r#"{
        "tables": [{"name":"Calendar","columns":[{"name":"Date","data_type":"DateTime"},{"name":"Stamp","data_type":"DateTime"}],
                    "rows":[[{"$dateTime":45292},{"$dateTime":45292.5}],[{"$dateTime":45293},{"$dateTime":45293.75}]]}],
        "relationships": [],
        "measures": []
    }"#;
    let mut s = Session::new();
    s.execute("dataModel.load", json!({"json": model})).expect("load");
    let view = rows_of(&mut s, json!({"table": "Calendar"}));
    assert_eq!(view["text_rows"][0], json!(["2024-01-01", "2024-01-01 12:00:00"]), "a date paints as a date, not as its serial: {view}");
    assert_eq!(view["text_rows"][1], json!(["2024-01-02", "2024-01-02 18:00:00"]));
    // The serial itself stays exact in `rows`.
    assert_eq!(view["rows"][0][0], json!({"$dateTime": 45292.0}));

    // Filter values are the painted text, so the ISO date the grid shows is the value a filter keeps.
    s.execute("dataModel.setFilter", json!({"table": "Calendar", "column": "Date", "values": ["2024-01-02"]})).expect("date filter");
    let filtered = rows_of(&mut s, json!({"table": "Calendar"}));
    assert_eq!(row_numbers(&filtered), vec![1], "{filtered}");
}

#[test]
fn loading_a_model_resets_the_view_state() {
    let mut s = load();
    s.execute("dataModel.sortTable", json!({"table": "Sales", "column": "Amount", "descending": true})).expect("sort");
    s.execute("dataModel.setFilter", json!({"table": "Sales", "column": "Region", "values": ["East"]})).expect("filter");
    s.execute("dataModel.load", json!({"json": MODEL})).expect("reload");
    let fresh = rows_of(&mut s, json!({"table": "Sales"}));
    assert_eq!(fresh["sort"], Json::Null, "a new model starts unsorted");
    assert_eq!(fresh["filters"], json!([]), "a new model starts unfiltered");
    assert_eq!(row_numbers(&fresh), vec![0, 1, 2]);
}

#[test]
fn view_commands_reject_unknown_tables_columns_and_bad_values() {
    let mut s = load();
    assert!(s.execute("dataModel.view", json!({"table": "Missing"})).is_err());
    assert!(s.execute("dataModel.sortTable", json!({"table": "Sales", "column": "Missing"})).is_err());
    assert!(s.execute("dataModel.setFilter", json!({"table": "Sales", "column": "Missing", "values": ["East"]})).is_err());
    let error = s.execute("dataModel.setFilter", json!({"table": "Sales", "column": "Region", "values": [1, 2]})).expect_err("values are text");
    assert!(error.to_string().contains("array of strings"), "{error}");
    assert!(s.execute("dataModel.clearFilters", json!({"table": "Missing"})).is_err());

    // A model-less session has the commands disabled, not merely failing at run time.
    let mut empty = Session::new();
    assert!(empty.execute("dataModel.view", json!({"table": "Sales"})).is_err());
    assert!(empty.commands().iter().any(|command| command.id == "dataModel.view" && !command.enabled));
    assert!(empty.commands().iter().any(|command| command.id == "dataModel.sortTable" && !command.enabled));
    assert!(s.commands().iter().any(|command| command.id == "dataModel.view" && command.enabled));
}

#[test]
fn sorting_compares_numbers_across_variants_and_is_stable() {
    let model = r#"{
        "tables": [{"name":"Numbers","columns":[{"name":"Value"}],"rows":[[2],[1.5],[2.0]]}],
        "relationships": [], "measures": []
    }"#;
    let mut s = Session::new();
    s.execute("dataModel.load", json!({"json": model})).expect("load");
    s.execute("dataModel.sortTable", json!({"table": "Numbers", "column": "Value"})).expect("sort");
    let view = rows_of(&mut s, json!({"table": "Numbers"}));
    assert_eq!(row_numbers(&view), vec![1, 0, 2], "1.5 first, then the equal 2 and 2.0 in stored order: {view}");
    let values: Vec<f64> = view["rows"].as_array().expect("rows").iter().map(|row| row[0].as_f64().expect("number")).collect();
    assert_eq!(values, vec![1.5, 2.0, 2.0]);
}

#[test]
fn sort_by_column_matches_relationship_keys_across_numeric_variants() {
    let model = r#"{
        "tables": [
            {"name":"Fact","columns":[{"name":"Key"},{"name":"Val"}],"rows":[[2,1],[1,2]]},
            {"name":"Dim","columns":[{"name":"Key"},{"name":"Label"}],"rows":[[1.0,"A"],[2.0,"Z"]]}
        ],
        "relationships": [{"from_table":"Fact","from_column":"Key","to_table":"Dim","to_column":"Key"}],
        "measures": []
    }"#;
    let mut s = Session::new();
    s.execute("dataModel.load", json!({"json": model})).expect("load");
    s.execute("dataModel.sortByColumn", json!({"table": "Fact", "by_table": "Dim", "by_column": "Label"})).expect("related sort");
    let view = rows_of(&mut s, json!({"table": "Fact"}));
    assert_eq!(row_numbers(&view), vec![1, 0], "Integer 1/2 keys match the Decimal 1.0/2.0 dimension keys: {view}");
}

#[test]
fn deleting_an_unrelated_relationship_keeps_a_related_sort() {
    let model = r#"{
        "tables": [
            {"name":"Sales","columns":[{"name":"Region"},{"name":"Amount"}],"rows":[["East",10],["West",20],["East",30]]},
            {"name":"Regions","columns":[{"name":"Region"},{"name":"SortKey"}],"rows":[["East",2],["West",1]]},
            {"name":"Left","columns":[{"name":"K"},{"name":"Label"}],"rows":[[1,"a"]]},
            {"name":"Right","columns":[{"name":"K"},{"name":"Label"}],"rows":[[1,"b"]]}
        ],
        "relationships": [
            {"from_table":"Sales","from_column":"Region","to_table":"Regions","to_column":"Region"},
            {"from_table":"Left","from_column":"K","to_table":"Right","to_column":"K"}
        ],
        "measures": []
    }"#;
    let mut s = Session::new();
    s.execute("dataModel.load", json!({"json": model})).expect("load");
    let reply = s.execute("dataModel.sortByColumn", json!({"table": "Sales", "by_table": "Regions", "by_column": "SortKey"})).expect("related sort");
    assert_eq!(reply["sort"]["by_column"], json!("SortKey"));
    assert_eq!(row_numbers(&rows_of(&mut s, json!({"table": "Sales"}))), vec![1, 0, 2]);
    // The reverse direction validates through the same key-column check.
    s.execute("dataModel.sortByColumn", json!({"table": "Regions", "by_table": "Sales", "by_column": "Amount"})).expect("reverse related sort");
    // Deleting a relationship that neither sort follows leaves both sorts in place.
    s.execute("dataModel.deleteRelationship", json!({"from_table": "Left", "from_column": "K", "to_table": "Right", "to_column": "K"}))
        .expect("delete unrelated");
    let view = rows_of(&mut s, json!({"table": "Sales"}));
    assert_eq!(view["sort"]["by_column"], json!("SortKey"), "an unrelated relationship's deletion keeps the sort: {view}");
    assert_eq!(row_numbers(&view), vec![1, 0, 2]);
    let reverse = rows_of(&mut s, json!({"table": "Regions"}));
    assert_eq!(reverse["sort"]["by_column"], json!("Amount"), "the reverse sort also survives: {reverse}");
    // Deleting the relationship the sorts follow clears them.
    s.execute("dataModel.deleteRelationship", json!({"from_table": "Sales", "from_column": "Region", "to_table": "Regions", "to_column": "Region"}))
        .expect("delete sort relationship");
    let view = rows_of(&mut s, json!({"table": "Sales"}));
    assert!(view["sort"].is_null(), "the deleted sort relationship clears the sort: {view}");
    assert_eq!(row_numbers(&view), vec![0, 1, 2]);
    let reverse = rows_of(&mut s, json!({"table": "Regions"}));
    assert!(reverse["sort"].is_null(), "the reverse sort is cleared too: {reverse}");
}

#[test]
fn date_serial_60_paints_and_filters_in_the_dax_calendar() {
    let model = r#"{
        "tables": [{"name":"Calendar","columns":[{"name":"Date","data_type":"DateTime"}],"rows":[[{"$dateTime":60}],[{"$dateTime":61}]]}],
        "relationships": [], "measures": []
    }"#;
    let mut s = Session::new();
    s.execute("dataModel.load", json!({"json": model})).expect("load");
    let view = rows_of(&mut s, json!({"table": "Calendar"}));
    assert_eq!(view["text_rows"], json!([["1900-02-28"], ["1900-03-01"]]), "serial 60 is 1900-02-28 in the DAX calendar: {view}");
    assert_eq!(view["rows"][0][0], json!({"$dateTime": 60.0}), "the raw serial stays in rows");
    s.execute("dataModel.setFilter", json!({"table": "Calendar", "column": "Date", "values": ["1900-02-28"]})).expect("filter");
    assert_eq!(row_numbers(&rows_of(&mut s, json!({"table": "Calendar"}))), vec![0]);
    let found = s.execute("dataModel.find", json!({"query": "1900-02-28", "table": "Calendar"})).expect("find");
    assert_eq!(found["matches"][0]["row"], json!(0), "{found}");
}

/// Find can report a row past the grid's first page. The view query pages around an explicit
/// anchor so the caller can display and scroll to the row it selected.
#[test]
fn a_view_can_page_to_a_row_beyond_the_first_page() {
    let rows: Vec<Json> = (0..5100).map(|n| json!([n])).collect();
    let model = json!({
        "tables": [{"name":"Big","columns":[{"name":"N"}],"rows":rows}],
        "relationships": [],"measures": []
    });
    let mut s = Session::new();
    s.execute("dataModel.load", json!({"json": model.to_string()})).expect("load");
    let first = rows_of(&mut s, json!({"table": "Big"}));
    assert_eq!(row_numbers(&first).first(), Some(&0));
    assert!(row_numbers(&first).len() < 5100, "the view only returns one page");

    let paged = rows_of(&mut s, json!({"table": "Big", "row": 4900}));
    let numbers = row_numbers(&paged);
    assert!(numbers.iter().position(|number| *number == 4900).unwrap() < 200, "the anchor is painted: {numbers:?}");
    assert!(numbers.first().unwrap() > &0, "the page was actually moved");
    assert_eq!(paged["truncated"], json!(true), "leading rows omitted by the anchor are reported");
}
