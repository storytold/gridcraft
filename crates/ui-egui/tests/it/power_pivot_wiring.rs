//! Power Pivot window wiring: every command the window offers runs through its `dataModel.*`
//! engine command, and the window's controls reflect the engine's real state.

use egui::accesskit::Role;
use egui::{Event, Key};
use egui_kittest::kittest::NodeT as _;
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::SheetApp;
use serde_json::{Value as Json, json};

type Harness = egui_kittest::Harness<'static, SheetApp>;

const MODEL: &str = r#"{
    "tables": [
        {"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"},{"name":"Secret","data_type":"String","hidden":true}],
         "rows":[["East",10,"x"],["West",30,"y"],["East",20,"z"]]},
        {"name":"Regions","columns":[{"name":"Region","data_type":"String"},{"name":"SortKey","data_type":"Int64"}],
         "rows":[["East",2],["West",1]]},
        {"name":"Calendar","columns":[{"name":"Date","data_type":"DateTime"}],"rows":[["2024-01-01"],["2024-01-02"],["2024-01-03"]]}
    ],
    "relationships": [{"from_table":"Sales","from_column":"Region","to_table":"Regions","to_column":"Region"}],
    "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
}"#;

fn open_with(model: &str) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    session.run("dataModel.load", json!({"json": model})).expect("load model");
    let mut h = crate::support::harness(session, 4);
    h.state_mut().open_dialog("powerPivot", json!({}));
    h.run_steps(3);
    h
}

fn open() -> Harness {
    open_with(MODEL)
}

fn values(h: &Harness) -> Json {
    let d = h.state().dialog.as_ref().expect("the Power Pivot dialog is open");
    Json::Object(d.values.clone())
}

fn seen(h: &Harness, label: &str) -> bool {
    h.query_all_by_label(label).next().is_some()
}

/// Clicks the last button with this label: the dialog paints over the sheet's ribbon, so labels
/// such as "Home" exist twice and the window's copy comes later.
fn click(h: &mut Harness, label: &str) -> bool {
    let Some(node) = h.query_all_by_role_and_label(Role::Button, label).last() else {
        return false;
    };
    node.click_accesskit();
    h.run_steps(2);
    true
}

/// Clicks the last node with this label whatever its role (combo box options are not buttons).
fn click_any(h: &mut Harness, label: &str) -> bool {
    let Some(node) = h.query_all_by_label(label).last() else {
        return false;
    };
    node.click_accesskit();
    h.run_steps(2);
    true
}

fn click_first(h: &mut Harness, label: &str) -> bool {
    let Some(node) = h.query_all_by_role_and_label(Role::Button, label).next() else {
        return false;
    };
    node.click_accesskit();
    h.run_steps(2);
    true
}

fn set_value(h: &mut Harness, key: &str, value: Json) {
    h.state_mut().dialog.as_mut().expect("dialog").values.insert(key.into(), value);
    h.run_steps(1);
}

/// Types a DAX formula into the Data View formula bar and commits it with Enter, as Excel's
/// formula bar does (the Formatting field is an earlier text input, so the bar's is the last).
fn enter_formula(h: &mut Harness, formula: &str) {
    set_value(h, "formula", json!(formula));
    let field = h.query_all_by_role(Role::TextInput).last().expect("the formula bar has a text field").rect();
    h.query_all_by_role(Role::TextInput).find(|node| node.rect() == field).expect("formula field").focus();
    h.run_steps(1);
    h.key_press(Key::Enter);
    h.run_steps(3);
}

/// Types into the focused field, one character per frame.
fn type_text(h: &mut Harness, text: &str) {
    for c in text.chars() {
        h.input_mut().events.push(Event::Text(c.to_string()));
        h.run_steps(1);
    }
}

#[test]
fn formatting_group_formats_the_selected_measure_through_the_engine() {
    let mut h = open();
    // Select the measure in the Calculation Area: the Formatting group wakes up.
    assert!(click(&mut h, "Total Sales"), "the Calculation Area lists the measure");
    assert_eq!(values(&h)["measureIndex"], json!(0));

    assert!(click(&mut h, "Currency format"), "the currency icon is live with a measure selected");
    {
        let model = values(&h)["model"].clone();
        assert_eq!(model["measures"][0]["format"], json!("$#,##0.00"));
        assert_eq!(values(&h)["error"], json!(""));
        assert_eq!(values(&h)["formatInput"], json!("$#,##0.00"), "the format field shows what the measure now carries");
        assert_eq!(values(&h)["measureIndex"], json!(0), "the revision refresh keeps the selected measure");
        assert_eq!(values(&h)["column"], json!(""), "the revision refresh does not select a column under a measure");
        assert_eq!(values(&h)["columnIndex"], json!(-1));
    }

    // The format field is the text input holding the field's value (the formula bar's holds a DAX
    // expression, and the app's own inputs come earlier in the tree).
    set_value(&mut h, "formatInput", json!("0.0"));
    let field = h.query_all_by_role(Role::TextInput).find(|node| node.value().as_deref() == Some("0.0")).expect("the Formatting format field").rect();
    h.query_all_by_role(Role::TextInput).find(|node| node.rect() == field).expect("format field").focus();
    h.run_steps(1);
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert_eq!(values(&h)["model"]["measures"][0]["format"], json!("0.0"), "the field applies on Enter");

    assert!(click(&mut h, "Increase Decimal"), "increase decimals is live");
    assert_eq!(values(&h)["model"]["measures"][0]["format"], json!("0.00"));
    assert_eq!(values(&h)["formatInput"], json!("0.00"), "the format field follows the decimals buttons too");
    assert!(click(&mut h, "Decrease Decimal"), "decrease decimals is live");
    assert_eq!(values(&h)["model"]["measures"][0]["format"], json!("0.0"));
    assert!(click(&mut h, "Percent format"));
    assert_eq!(values(&h)["model"]["measures"][0]["format"], json!("0.00%"));
    assert_eq!(values(&h)["formatInput"], json!("0.00%"), "the format field shows the preset the engine stored");

    // The formatted value is what the formula bar shows.
    set_value(&mut h, "implicitMeasure", json!(""));
    enter_formula(&mut h, "[Total Sales]");
    assert_eq!(values(&h)["resultKind"], json!("Measure"));
    assert_eq!(values(&h)["resultText"], json!("6000.00%"), "evaluate returns the formatted display");
}

#[test]
fn delete_measure_rejects_a_replaced_model_with_the_same_measure_name() {
    let mut h = open();
    assert!(click(&mut h, "Total Sales"), "the Calculation Area lists the measure");
    assert_eq!(values(&h)["measureIndex"], json!(0));
    let selected_revision = values(&h)["model"]["revision"].as_u64().expect("the window holds the status revision");
    // Automation replaces the session model with one whose status schema looks the same: same
    // tables, columns and measure name, different rows. The open window still shows the old list.
    let replacement = r#"{
        "tables": [
            {"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"},{"name":"Secret","data_type":"String","hidden":true}],
             "rows":[["North",40,"q"],["South",60,"r"],["North",80,"s"]]},
            {"name":"Regions","columns":[{"name":"Region","data_type":"String"},{"name":"SortKey","data_type":"Int64"}],
             "rows":[["North",2],["South",1]]},
            {"name":"Calendar","columns":[{"name":"Date","data_type":"DateTime"}],"rows":[["2024-01-01"],["2024-01-02"],["2024-01-03"]]}
        ],
        "relationships": [{"from_table":"Sales","from_column":"Region","to_table":"Regions","to_column":"Region"}],
        "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
    }"#;
    h.state_mut().session.run("dataModel.load", json!({"json": replacement})).expect("replace the model");
    h.run_steps(1);
    assert!(click(&mut h, "Delete"), "Delete Measure is live with the measure selected");
    let error = {
        let d = h.state().dialog.as_ref().expect("the window stays open after the refusal");
        d.values.get("error").and_then(|e| e.as_str()).unwrap_or("").to_string()
    };
    assert!(error.contains("changed since this measure was listed"), "{error}");
    let status = h.state_mut().session.run("dataModel.status", json!({})).unwrap();
    assert_eq!(status["measures"][0]["name"], json!("Total Sales"), "the replacement model's measure is untouched");
    assert_ne!(status["revision"].as_u64(), Some(selected_revision), "loading the replacement bumped the revision");
    let value = h.state_mut().session.run("dataModel.evaluate", json!({"measure": "Total Sales"})).unwrap();
    assert_eq!(value["value"], json!(180.0), "the replacement model's rows are untouched");
}

#[test]
fn formatting_rejects_a_replaced_model_with_the_same_measure_name() {
    let mut h = open();
    assert!(click(&mut h, "Total Sales"), "the Calculation Area lists the measure");
    let opened_revision = values(&h)["model"]["revision"].as_u64().expect("revision");
    let replacement = r#"{
        "tables": [
            {"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"},{"name":"Secret","data_type":"String","hidden":true}],
             "rows":[["North",40,"q"],["South",60,"r"],["North",80,"s"]]},
            {"name":"Regions","columns":[{"name":"Region","data_type":"String"},{"name":"SortKey","data_type":"Int64"}],
             "rows":[["North",2],["South",1]]},
            {"name":"Calendar","columns":[{"name":"Date","data_type":"DateTime"}],"rows":[["2024-01-01"],["2024-01-02"],["2024-01-03"]]}
        ],
        "relationships": [{"from_table":"Sales","from_column":"Region","to_table":"Regions","to_column":"Region"}],
        "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
    }"#;
    h.state_mut().session.run("dataModel.load", json!({"json": replacement})).expect("replace the model");
    h.run_steps(1);
    assert!(click(&mut h, "Currency format"), "the formatting control is live with the measure selected");
    let error = {
        let d = h.state().dialog.as_ref().expect("the window stays open after the refusal");
        d.values.get("error").and_then(|e| e.as_str()).unwrap_or("").to_string()
    };
    assert!(error.contains("changed since this selection was made"), "{error}");
    let status = h.state_mut().session.run("dataModel.status", json!({})).unwrap();
    assert!(status["measures"][0]["format"].is_null(), "the replacement model's measure is untouched");
    assert_ne!(status["revision"].as_u64(), Some(opened_revision), "loading the replacement bumped the revision");
}

#[test]
fn data_type_and_summarize_by_controls_edit_model_metadata() {
    let mut h = open();
    assert!(click(&mut h, "Amount"), "select the Amount column in the grid");
    assert!(click(&mut h, "Double"), "the Data Type control shows the column's type");
    assert!(click_any(&mut h, "Decimal"), "choose a new model type");
    assert_eq!(values(&h)["model"]["tables"][0]["columns"][1]["type"], json!("Decimal"), "the data type is stored in the model");

    // A rejected type change keeps the old type and shows the engine's reason.
    assert!(click(&mut h, "Region"), "select the text column");
    assert!(click(&mut h, "String"), "the Data Type control follows the selection");
    assert!(click_any(&mut h, "Int64"), "text cannot become a whole number");
    let error = values(&h)["error"].as_str().unwrap_or_default().to_string();
    assert!(error.contains("East") && error.contains("not a valid Int64"), "the conversion reason is kept: {error}");
    assert!(seen(&h, &error), "the accessibility tree shows the conversion error");
    assert_eq!(values(&h)["model"]["tables"][0]["columns"][0]["type"], json!("String"), "a rejected change leaves the type");

    // Summarize By is model metadata for the selected column.
    assert!(click(&mut h, "Amount"));
    assert!(click(&mut h, "Advanced"));
    assert!(click(&mut h, "Default"), "the Summarize By control shows the type default");
    assert!(click_any(&mut h, "Average"));
    assert_eq!(values(&h)["model"]["tables"][0]["columns"][1]["summarize_by"], json!("Average"));

    // Show Implicit Measures exposes the derived measures and evaluates them.
    assert!(click(&mut h, "Show Implicit Measures"));
    assert_eq!(values(&h)["showImplicit"], json!(true));
    assert!(seen(&h, "Sales · Average of Amount"), "the Calculation Area lists the implicit measure with its table");
    set_value(&mut h, "implicitMeasure", json!("Average of Amount"));
    enter_formula(&mut h, "[Average of Amount]");
    assert_eq!(values(&h)["resultText"], json!("20"));
}

#[test]
fn sort_wires_the_data_view_to_engine_commands() {
    let mut h = open();
    assert!(click(&mut h, "Region"), "select the Region column");
    assert!(click(&mut h, "Sort Z to A"), "the ribbon sorts the view");
    {
        let data = values(&h)["tableData"].clone();
        assert_eq!(data["rows"][0][0], json!("West"), "descending puts West first: {data}");
        assert_eq!(data["sort"]["column"], json!("Region"));
    }
    assert!(click(&mut h, "Clear Sort"));
    assert_eq!(values(&h)["tableData"]["rows"][0][0], json!("East"));
}

#[test]
fn filter_wires_the_header_menu_to_engine_commands() {
    let mut h = open();
    assert!(click(&mut h, "Region"), "select the Region column");
    // The header menu filters through `dataModel.setFilter`; Clear All Filters clears it.
    assert!(click_first(&mut h, "▾"), "the first header filter menu opens");
    assert!(click(&mut h, "West"), "choose one allowed value");
    {
        let data = values(&h)["tableData"].clone();
        assert_eq!(data["visible_rows"], json!(1), "{data}");
        assert_eq!(data["rows"][0][0], json!("West"));
        assert_eq!(data["filters"], json!([{"column": "Region", "values": ["West"]}]));
    }
    assert!(click(&mut h, "Clear All Filters"));
    assert_eq!(values(&h)["tableData"]["visible_rows"], json!(3));
}

#[test]
fn find_wires_the_model_search_to_the_grid() {
    let mut h = open();
    // Find searches the model and jumps the grid to the row it found, switching a Diagram view
    // back to Data View.
    set_value(&mut h, "view", json!("Diagram"));
    assert!(click(&mut h, "Find"), "the Find command opens its overlay");
    set_value(&mut h, "findQuery", json!("West"));
    assert!(click(&mut h, "Find"), "the overlay's Find runs dataModel.find");
    assert!(seen(&h, "Sales · Region · row 2 · West"), "the match names table, column and row");
    assert!(click(&mut h, "Sales · Region · row 2 · West"));
    {
        let v = values(&h);
        assert_eq!(v["overlay"], json!(""));
        assert_eq!(v["view"], json!("Data"), "navigating to a hit shows the Data View");
        assert_eq!(v["findRow"], json!(1));
        assert_eq!(v["findColumnIndex"], json!(0));
    }

    // A hit in a hidden column keeps Find open and explains how to see it.
    assert!(click(&mut h, "Find"));
    set_value(&mut h, "findQuery", json!("y"));
    assert!(click(&mut h, "Find"));
    assert!(click(&mut h, "Sales · Secret · row 2 · y"));
    {
        let v = values(&h);
        assert_eq!(v["overlay"], json!("find"), "Find stays open when the matched cell cannot be shown");
        assert!(v["error"].as_str().is_some_and(|error| error.contains("hidden")), "{v}");
    }
    assert!(click(&mut h, "Close"));
    assert_eq!(values(&h)["overlay"], json!(""));
}

#[test]
fn column_visibility_wires_the_view_and_model_hidden_flags() {
    let mut h = open();
    // Show Hidden re-reads the grid with the hidden column visible.
    assert_eq!(values(&h)["tableData"]["columns"], json!(["Region", "Amount"]), "the hidden column is not in the grid");
    assert!(click(&mut h, "Show Hidden"));
    assert_eq!(values(&h)["showHidden"], json!(true));
    assert_eq!(values(&h)["tableData"]["columns"], json!(["Region", "Amount", "Secret"]));
    assert!(seen(&h, "Secret"), "the grid now paints the hidden column");

    // Design ▸ Columns hides and shows the selected column (`dataModel.setColumnHidden`). The
    // model already marks Secret hidden, so the control offers Unhide; Show Hidden was a view
    // setting and did not change the metadata.
    assert!(click(&mut h, "Secret"), "select the now-visible column");
    assert!(click(&mut h, "Design"));
    assert!(click(&mut h, "Unhide Column"), "the control follows the model's hidden flag");
    assert_eq!(values(&h)["model"]["tables"][0]["columns"][2]["hidden"], json!(false), "unhide is model metadata");
    assert!(seen(&h, "Hide Column"), "the control flips once the column is visible");
    assert!(click(&mut h, "Hide Column"));
    assert_eq!(values(&h)["model"]["tables"][0]["columns"][2]["hidden"], json!(true));
}

#[test]
fn date_table_and_sort_by_column_wire_relationships_and_validation() {
    let mut h = open();
    // Mark the Calendar table's Date column as its date table.
    assert!(click(&mut h, "Calendar"), "select the Calendar table tab");
    assert!(click(&mut h, "Date"), "select the date column");
    assert!(click(&mut h, "Design"));
    // Validate runs `dataModel.validate` and reports the counts over the fixture model.
    assert!(click(&mut h, "Validate"), "the Relationships group offers Validate");
    assert_eq!(values(&h)["validateReport"]["findings"], json!([]), "the fixture model is clean: {:?}", values(&h)["validateReport"]);
    assert!(seen(&h, "Validate: 0 error(s), 0 warning(s)"), "the window shows what the engine found");
    assert!(seen(&h, "No integrity problems found."));
    assert!(click(&mut h, "Mark as Date Table"), "the mark is live for a DateTime column");
    assert_eq!(values(&h)["model"]["tables"][2]["date_column"], json!("Date"));
    assert!(seen(&h, "Date column: Date"));
    assert!(click(&mut h, "Unmark"));
    assert!(values(&h)["model"]["tables"][2]["date_column"].is_null());

    // A text column cannot be marked: the control is present but disabled, so the table stays
    // unmarked (the engine command's own refusal is covered by the engine tests).
    assert!(click(&mut h, "Home"));
    assert!(click(&mut h, "Sales"));
    assert!(click(&mut h, "Region"));
    assert!(click(&mut h, "Design"));
    assert!(seen(&h, "Mark as Date Table") || seen(&h, "Mark as\nDate Table"), "the disabled control is still shown");
    assert!(h.get_all_by_label_contains("Mark as").any(|node| node.accesskit_node().is_disabled()), "the invalid mark is disabled");
    assert!(values(&h)["model"]["tables"][0]["date_column"].is_null(), "Sales was not marked");

    // Sort by Column goes through the Sales↔Regions relationship: West (SortKey 1) comes first.
    assert!(click(&mut h, "Home"));
    assert!(click(&mut h, "Sort by Column"), "the relationship makes Sort by Column available");
    assert!(click(&mut h, "Sort"));
    {
        let v = values(&h);
        assert_eq!(v["overlay"], json!(""), "Sort closes the dialog on success");
        let data = v["tableData"].clone();
        assert_eq!(data["sort"]["by_table"], json!("Regions"));
        assert_eq!(data["sort"]["by_column"], json!("SortKey"));
        assert_eq!(data["rows"][0][0], json!("West"));
    }

    assert_autosum_selects_new_measure(&mut h);
}

/// AutoSum adds a real SUM measure for the selected numeric column and selects it, clearing the
/// column selection so formatting and Update target the new measure.
fn assert_autosum_selects_new_measure(h: &mut Harness) {
    assert!(click(h, "Amount"));
    assert!(click(h, "AutoSum"));
    let measures = values(h)["model"]["measures"].as_array().cloned().unwrap_or_default();
    let added = measures.iter().find(|measure| measure["name"] == json!("Sum of Amount")).expect("AutoSum added a measure");
    assert_eq!(added["formula"], json!("SUM(Sales[Amount])"));
    let v = values(h);
    let selected = v["measureIndex"].as_i64().and_then(|index| measures.get(usize::try_from(index).ok()?));
    assert_eq!(
        selected.and_then(|measure| measure["name"].as_str()),
        Some("Sum of Amount"),
        "AutoSum selects the newly added measure, not an earlier one: {v}"
    );
    assert_eq!(v["column"], json!(""), "AutoSum clears the column selection: {v}");
    assert_eq!(v["columnIndex"], json!(-1), "AutoSum clears the selected column index: {v}");
}

#[test]
fn escape_dismisses_the_function_picker_without_closing_the_measure_draft() {
    let mut h = open();
    set_value(&mut h, "overlay", json!("addMeasure"));
    set_value(&mut h, "newMeasureName", json!("Draft"));
    set_value(&mut h, "newMeasureFormula", json!("1"));
    set_value(&mut h, "showFunctions", json!(true));
    h.key_press(Key::Escape);
    h.run_steps(3);
    let v = values(&h);
    assert_eq!(v["showFunctions"], json!(false), "the picker closes: {v}");
    assert_eq!(v["overlay"], json!("addMeasure"), "the measure overlay stays open: {v}");
    assert_eq!(v["newMeasureName"], json!("Draft"), "the draft name survives: {v}");
    assert_eq!(v["newMeasureFormula"], json!("1"), "the draft formula survives: {v}");
}

#[test]
fn update_measure_keeps_an_unassigned_home_table() {
    let model = r#"{
        "tables": [{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]}],
        "relationships": [], "measures": [{"name":"Free","formula":"1"}]
    }"#;
    let mut h = open_with(model);
    assert!(click(&mut h, "Free"), "select the unassigned measure");
    assert!(click(&mut h, "Update"), "open Update Measure");
    let v = values(&h);
    assert_eq!(v["newMeasureTable"], json!(""), "Update does not invent Sales as the home table: {v}");
    assert!(seen(&h, "None"), "the read-only table shows None for an unassigned measure");
}

/// The window and its ribbon entry use GridCraft's own name while the dialog id stays stable,
/// and `dataModel.status` carries the model revision the measure dialog sends with an update.
#[test]
fn the_window_uses_the_gridcraft_data_model_name_and_status_revision() {
    let h = open();
    let d = h.state().dialog.as_ref().expect("the Data Model dialog is open");
    assert_eq!(d.title, "Data Model", "the window title is GridCraft's own name");
    assert_eq!(d.name(), "powerPivot", "the internal dialog id is unchanged");
    let v = values(&h);
    let model = &v["model"];
    assert_eq!(model["revision"].as_u64(), Some(1), "the loaded model reports its revision: {model}");
    assert_eq!(model["loaded"], json!(true));
}

#[test]
fn header_filter_offers_candidates_past_the_first_fifty() {
    let rows: Vec<Json> = (0..=50).map(|index| json!([format!("v{index:02}"), if index == 50 { "only" } else { "rest" }])).collect();
    let model = json!({
        "tables": [{"name":"T","columns":[{"name":"Value","data_type":"String"},{"name":"Flag","data_type":"String"}],"rows":rows}],
        "relationships": [], "measures": []
    });
    let mut session = Session::new();
    session.new_workbook();
    session.run("dataModel.load", json!({"json": model.to_string()})).expect("load model");
    session.run("dataModel.setFilter", json!({"table": "T", "column": "Flag", "values": ["only"]})).expect("filter Flag");
    let mut h = crate::support::harness(session, 4);
    h.state_mut().open_dialog("powerPivot", json!({}));
    h.run_steps(3);
    assert!(click_first(&mut h, "▾"), "the Value header filter menu opens");
    assert!(click(&mut h, "v50"), "a candidate beyond the first 50 is still offered and selectable");
    let data = values(&h)["tableData"].clone();
    assert!(
        data["filters"].as_array().expect("filters").iter().any(|filter| filter["column"] == json!("Value") && filter["values"] == json!(["v50"])),
        "choosing v50 filters on it: {data}"
    );
}

/// The window opens on the session's own view state: the toggles it was left on and the rows
/// `dataModel.view` returns, hidden columns, filters and sort included.
#[test]
fn the_window_opens_on_the_sessions_view_state_and_rows() {
    let mut session = Session::new();
    session.new_workbook();
    session.run("dataModel.load", json!({"json": MODEL})).expect("load model");
    session.run("dataModel.setShowHidden", json!({"show": true})).expect("show hidden");
    session.run("dataModel.setFilter", json!({"table": "Sales", "column": "Region", "values": ["West"]})).expect("filter");
    let mut h = crate::support::harness(session, 4);
    h.state_mut().open_dialog("powerPivot", json!({}));
    h.run_steps(3);

    let v = values(&h);
    assert_eq!(v["showHidden"], json!(true), "the window opens on the session's toggle");
    assert_eq!(v["showImplicit"], json!(false));
    let data = v["tableData"].clone();
    assert_eq!(data["columns"], json!(["Region", "Amount", "Secret"]), "the hidden column the session shows is in the grid: {data}");
    assert_eq!(data["text_rows"], json!([["West", "30", "y"]]), "the grid has its rows from the first frame: {data}");
    assert_eq!(data["filters"], json!([{"column": "Region", "values": ["West"]}]), "the session's filter is in force");
    assert!(seen(&h, "West"), "the filtered row is painted");
}

/// `columnIndex` is a model index everywhere in the window, so a hidden column before the selected
/// one shifts the display position but never the stored index.
#[test]
fn the_selected_column_index_is_a_model_index() {
    let model = r#"{
        "tables": [{"name":"T","columns":[{"name":"Key","data_type":"String","hidden":true},{"name":"Label","data_type":"String"}],
                    "rows":[["k1","a"],["k2","b"]]}],
        "relationships": [],
        "measures": []
    }"#;
    let mut h = open_with(model);
    {
        let v = values(&h);
        assert_eq!(v["tableData"]["columns"], json!(["Label"]), "the hidden column is out of the grid");
        assert_eq!(v["tableData"]["column_indexes"], json!([1]));
        assert_eq!(v["column"], json!("Label"), "the window opens on the first displayed column");
        assert_eq!(v["columnIndex"], json!(1), "…and on its model index");
    }
    assert!(click(&mut h, "Label"), "select the displayed column");
    assert_eq!(values(&h)["columnIndex"], json!(1), "a clicked header stores the model index, not the display position");
}

/// On a native host the Open Model box is a filesystem path, so a typed path is read from disk
/// rather than handed to the JSON parser.
#[test]
fn a_typed_model_path_stays_a_path_on_a_native_host() {
    let mut h = open();
    assert!(click(&mut h, "File"), "the window's File tab");
    assert!(click(&mut h, "Existing Connections"), "the File tab opens the model dialog");

    let typed = "C:\\models\\model.json";
    set_value(&mut h, "path", json!(typed));
    let field = h.query_all_by_role(Role::TextInput).find(|node| node.value().as_deref() == Some(typed)).expect("the model path field").rect();
    h.query_all_by_role(Role::TextInput).find(|node| node.rect() == field).expect("the model path field").focus();
    h.run_steps(1);
    type_text(&mut h, "x");
    h.run_steps(2);
    {
        let v = values(&h);
        assert!(v.get("modelJson").is_none(), "a typed path is not model JSON: {v}");
        assert_eq!(v["path"], json!(format!("{typed}x")), "the edit stays a path");
    }

    assert!(click(&mut h, "Load"), "the dialog's Load runs dataModel.load");
    let error = values(&h)["error"].as_str().unwrap_or_default().to_string();
    assert!(error.contains("model.jsonx"), "the path is read from disk, not parsed as JSON: {error}");
    assert!(!error.contains("invalid model JSON"), "{error}");
}

const SAME_CAPTION_MODEL: &str = r#"{
    "tables": [{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10],[20]]}],
    "relationships": [],
    "measures": [{"name":"Sum of Amount","formula":"100","table":"Sales"}]
}"#;

#[test]
fn an_implicit_selection_requires_an_implicit_result_and_clears_when_unavailable() {
    let mut h = open_with(SAME_CAPTION_MODEL);
    assert!(click(&mut h, "Advanced"));
    assert!(click(&mut h, "Show Implicit Measures"));
    assert_eq!(values(&h)["showImplicit"], json!(true));
    assert!(click(&mut h, "Sales · Sum of Amount"), "the implicit measure is listed");
    let v = values(&h);
    assert_eq!(v["implicitMeasure"], json!("Sum of Amount"));
    assert_eq!(v["implicitTable"], json!("Sales"));
    assert_eq!(v["implicitColumn"], json!("Amount"));

    // Automation turns implicit measures off without the window's cached status knowing.
    h.state_mut().session.run("dataModel.setShowImplicitMeasures", json!({"show": false})).unwrap();
    h.run_steps(1);
    enter_formula(&mut h, "[Sum of Amount]");
    {
        let v = values(&h);
        assert!(v["error"].as_str().is_some_and(|error| error.contains("Show Implicit Measures is off")), "{v}");
        assert_eq!(v["resultText"], json!(""), "the explicit measure's value (100) is not shown as the implicit result");
        assert_eq!(v["resultKind"], json!(""));
    }

    // The next status update clears the unavailable selection.
    assert!(click(&mut h, "Show Implicit Measures"));
    {
        let v = values(&h);
        assert_eq!(v["implicitMeasure"], json!(""));
        assert_eq!(v["implicitTable"], json!(""));
        assert_eq!(v["implicitColumn"], json!(""));
        assert_eq!(v["resultText"], json!(""));
        assert_eq!(v["formula"], json!(""), "the formula selecting the discarded implicit measure is cleared");
    }

    // Turning it back on and selecting the implicit measure evaluates it normally (10 + 20 = 30).
    assert!(click(&mut h, "Show Implicit Measures"));
    assert!(click(&mut h, "Sales · Sum of Amount"));
    enter_formula(&mut h, "[Sum of Amount]");
    let v = values(&h);
    assert_eq!(v["error"], json!(""));
    assert_eq!(v["resultText"], json!("30"));
    assert_eq!(v["resultKind"], json!("Measure"));
}

const THREE_RELATIONSHIPS: &str = r#"{
    "tables": [
        {"name":"Sales","columns":[{"name":"KeyA","data_type":"String"},{"name":"KeyB","data_type":"String"},{"name":"KeyC","data_type":"String"}],"rows":[["a","b","c"]]},
        {"name":"Lookup","columns":[{"name":"KeyA","data_type":"String"},{"name":"KeyB","data_type":"String"},{"name":"KeyC","data_type":"String"}],"rows":[["a","b","c"]]}
    ],
    "relationships": [
        {"from_table":"Sales","from_column":"KeyA","to_table":"Lookup","to_column":"KeyA"},
        {"from_table":"Sales","from_column":"KeyB","to_table":"Lookup","to_column":"KeyB"},
        {"from_table":"Sales","from_column":"KeyC","to_table":"Lookup","to_column":"KeyC"}
    ],
    "measures": []
}"#;

fn delete_first_relationship(h: &mut Harness) {
    let revision = values(h)["model"]["revision"].as_u64().expect("revision");
    h.state_mut()
        .session
        .run(
            "dataModel.deleteRelationship",
            json!({"from_table":"Sales","from_column":"KeyA","to_table":"Lookup","to_column":"KeyA","revision": revision}),
        )
        .expect("automation deletes the first relationship");
}

#[test]
fn relationship_selection_follows_its_endpoints_across_status_updates() {
    // Background Refresh reconciles the selected relationship by endpoints.
    let mut h = open_with(THREE_RELATIONSHIPS);
    assert!(click(&mut h, "Design"));
    assert!(click(&mut h, "Manage Relationships"));
    assert_eq!(values(&h)["overlay"], json!("manageRelationships"));
    assert!(click(&mut h, "Sales[KeyB]"), "select the middle relationship");
    assert_eq!(values(&h)["relIndex"], json!(1));
    delete_first_relationship(&mut h);
    assert!(click(&mut h, "Home"));
    assert!(click(&mut h, "Refresh"));
    {
        let v = values(&h);
        assert_eq!(v["model"]["relationships"].as_array().map(Vec::len), Some(2));
        assert_eq!(v["relIndex"], json!(0), "KeyB moved to index 0 and stays selected");
    }
    assert!(click(&mut h, "Delete"));
    let status = h.state_mut().session.run("dataModel.status", json!({})).unwrap();
    let relationships = status["relationships"].as_array().expect("relationships");
    assert_eq!(relationships.len(), 1, "{status}");
    assert_eq!(relationships[0]["from_column"], json!("KeyC"), "Delete removed the selected KeyB, not KeyC");

    // A status replacement through power_pivot_run reconciles the same way.
    let mut h = open_with(THREE_RELATIONSHIPS);
    assert!(click(&mut h, "Design"));
    assert!(click(&mut h, "Manage Relationships"));
    assert!(click(&mut h, "Sales[KeyB]"));
    delete_first_relationship(&mut h);
    assert!(click(&mut h, "Home"));
    assert!(click(&mut h, "Show Hidden"));
    {
        let v = values(&h);
        assert_eq!(v["showHidden"], json!(true));
        assert_eq!(v["model"]["relationships"].as_array().map(Vec::len), Some(2));
        assert_eq!(v["relIndex"], json!(0), "Show Hidden's status replacement keeps KeyB selected");
    }
    assert!(click(&mut h, "Delete"));
    let status = h.state_mut().session.run("dataModel.status", json!({})).unwrap();
    assert_eq!(status["relationships"][0]["from_column"], json!("KeyC"));
}

#[test]
fn a_relationship_draft_submits_the_revision_captured_when_it_opened() {
    let mut h = open();
    assert!(click(&mut h, "Design"));
    assert!(click(&mut h, "Manage Relationships"));
    assert!(click(&mut h, "Create Relationship…"));
    assert_eq!(values(&h)["overlay"], json!("createRelationship"));
    let opened = values(&h)["relDialogRevision"].as_u64().expect("draft revision");
    assert_eq!(values(&h)["model"]["revision"].as_u64(), Some(opened));

    let replacement = r#"{
        "tables": [
            {"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"},{"name":"Secret","data_type":"String","hidden":true}],"rows":[["North",40,"q"],["South",60,"r"],["North",80,"s"]]},
            {"name":"Regions","columns":[{"name":"Region","data_type":"String"},{"name":"SortKey","data_type":"Int64"}],"rows":[["North",2],["South",1]]},
            {"name":"Calendar","columns":[{"name":"Date","data_type":"DateTime"}],"rows":[["2024-01-01"],["2024-01-02"],["2024-01-03"]]}
        ],
        "relationships": [{"from_table":"Sales","from_column":"Region","to_table":"Regions","to_column":"Region"}],
        "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
    }"#;
    h.state_mut().session.run("dataModel.load", json!({"json": replacement})).expect("replace the model");
    assert!(click(&mut h, "Home"));
    assert!(click(&mut h, "Show Hidden"), "the view update refreshes the cached status");
    {
        let v = values(&h);
        assert_eq!(v["overlay"], json!("createRelationship"), "the draft stays open");
        assert_eq!(v["model"]["revision"].as_u64(), Some(opened + 1), "cached status now holds the replacement revision");
        assert_eq!(v["relDialogRevision"], json!(opened), "the draft keeps the revision it opened with");
    }
    assert!(click(&mut h, "Create"));
    {
        let v = values(&h);
        assert_eq!(v["overlay"], json!("createRelationship"), "the stale draft stays open");
        assert!(v["error"].as_str().is_some_and(|error| error.contains("changed since this selection was made")), "{v}");
    }
    let status = h.state_mut().session.run("dataModel.status", json!({})).unwrap();
    assert_eq!(status["relationships"].as_array().map(Vec::len), Some(1), "the replacement model is untouched: {status}");
    assert_eq!(status["revision"].as_u64(), Some(opened + 1), "the rejected relationship did not commit");
}

#[test]
fn a_revision_changing_status_refreshes_the_data_grid() {
    let mut h = open();
    let replacement = r#"{
        "tables": [
            {"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"},{"name":"Secret","data_type":"String","hidden":true}],"rows":[["North",40,"q"],["South",60,"r"],["North",80,"s"]]},
            {"name":"Regions","columns":[{"name":"Region","data_type":"String"},{"name":"SortKey","data_type":"Int64"}],"rows":[["North",2],["South",1]]},
            {"name":"Calendar","columns":[{"name":"Date","data_type":"DateTime"}],"rows":[["2024-01-01"],["2024-01-02"],["2024-01-03"]]}
        ],
        "relationships": [{"from_table":"Sales","from_column":"Region","to_table":"Regions","to_column":"Region"}],
        "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
    }"#;
    h.state_mut().session.run("dataModel.load", json!({"json": replacement})).expect("replace the model");
    assert!(click(&mut h, "Advanced"));
    assert!(click(&mut h, "Show Implicit Measures"), "the status reply carries the replacement revision");
    let v = values(&h);
    let rows = v["tableData"]["text_rows"].as_array().expect("rows");
    assert!(rows.iter().any(|row| row[1] == json!("40")), "the grid was re-read from the replacement: {v}");
    assert!(!rows.iter().any(|row| row[1] == json!("10")), "the old model's rows are gone: {v}");
}

const AMBIGUOUS_RELATIONSHIPS: &str = r#"{
    "tables": [
        {"name":"Sales","columns":[{"name":"KeyA","data_type":"String"}],"rows":[["a"]]},
        {"name":"Lookup","columns":[{"name":"KeyA","data_type":"String"}],"rows":[["a"]]}
    ],
    "relationships": [
        {"from_table":"Sales","from_column":"KeyA","to_table":"Lookup","to_column":"KeyA"},
        {"from_table":"Sales","from_column":"KeyA","to_table":"Lookup","to_column":"KeyA","bidirectional":true}
    ],
    "measures": []
}"#;

#[test]
fn refresh_reconciles_the_selected_table_by_name() {
    let model = r#"{
        "tables": [
            {"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]},
            {"name":"Calendar","columns":[{"name":"Date","data_type":"String"}],"rows":[["2024-01-01"]]}
        ],
        "relationships": [], "measures": []
    }"#;
    let mut h = open_with(model);
    assert!(click(&mut h, "Calendar"), "select the Calendar table tab");
    assert_eq!(values(&h)["tableIndex"], json!(1));
    let replacement = r#"{
        "tables": [{"name":"Calendar","columns":[{"name":"Date","data_type":"String"}],"rows":[["2024-02-01"]]}],
        "relationships": [], "measures": []
    }"#;
    h.state_mut().session.run("dataModel.load", json!({"json": replacement})).expect("replace the model");
    assert!(click_first(&mut h, "Refresh"), "Refresh adopts the replacement status");
    let v = values(&h);
    assert_eq!(v["tableIndex"], json!(0), "the selected table is resolved by name: {v}");
    assert_eq!(v["tableData"]["columns"], json!(["Date"]), "{v}");
    assert_eq!(v["tableData"]["rows"][0][0], json!("2024-02-01"), "{v}");
}

#[test]
fn ambiguous_relationship_rows_are_not_silently_rebound_or_deleted() {
    let mut h = open_with(AMBIGUOUS_RELATIONSHIPS);
    assert!(click(&mut h, "Design"));
    assert!(click(&mut h, "Manage Relationships"));
    set_value(&mut h, "relIndex", json!(1));
    assert!(click(&mut h, "Delete"));
    {
        let v = values(&h);
        assert!(v["error"].as_str().is_some_and(|error| error.contains("more than one relationship")), "{v}");
    }
    let status = h.state_mut().session.run("dataModel.status", json!({})).unwrap();
    assert_eq!(status["relationships"].as_array().map(Vec::len), Some(2), "the ambiguous delete is blocked: {status}");

    set_value(&mut h, "relIndex", json!(1));
    assert!(click(&mut h, "Home"));
    assert!(click(&mut h, "Show Hidden"));
    assert_eq!(values(&h)["relIndex"], json!(-1), "no unique endpoint match, so no row is retained");
}

#[test]
fn update_measure_keeps_an_untouched_imported_format_and_significant_spaces() {
    let model = r#"{
        "tables": [{"name":"Sales","columns":[{"name":"Amount","data_type":"Double"}],"rows":[[10]]}],
        "relationships": [],
        "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales","format":"0\\ "}]
    }"#;
    let mut h = open_with(model);
    assert!(click(&mut h, "Total Sales"));
    assert!(click(&mut h, "Update"), "open Update Measure");
    assert_eq!(values(&h)["newMeasureFormat"], json!(r"0\ "), "the draft shows the imported code");
    assert!(click(&mut h, "Update"), "the unchanged Update succeeds");
    assert_eq!(values(&h)["overlay"], json!(""), "the unchanged Update closes the dialog");
    assert_eq!(values(&h)["error"], json!(""));
    assert_eq!(values(&h)["model"]["measures"][0]["format"], json!(r"0\ "), "submitting unchanged preserves the imported format");
    assert!(click(&mut h, "Total Sales"));
    assert!(click(&mut h, "Update"));
    set_value(&mut h, "newMeasureFormat", json!(r"0\  "));
    click(&mut h, "Update");
    assert_eq!(values(&h)["model"]["measures"][0]["format"], json!(r"0\  "), "an edited format keeps its trailing spaces");
}

#[test]
fn the_formula_bar_has_a_translated_accessible_name() {
    let h = open();
    assert!(h.query_all_by_role_and_label(Role::TextInput, "Formula").next().is_some(), "the Power Pivot formula input is named Formula");
}

#[test]
fn the_diagram_exposes_relationships_case_insensitively() {
    let model = r#"{
        "tables": [
            {"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"}],"rows":[["East",10]]},
            {"name":"Regions","columns":[{"name":"Region","data_type":"String"}],"rows":[["East"]]}
        ],
        "relationships": [{"from_table":"sales","from_column":"Region","to_table":"Regions","to_column":"Region"}],
        "measures": []
    }"#;
    let mut h = open_with(model);
    assert!(click(&mut h, "Diagram View"));
    assert!(h.query_all_by_label_contains("Model diagram relationships: sales → Regions").next().is_some(), "the diagram names both endpoints");
}

#[test]
fn the_name_box_shows_a_displayed_column_with_its_model_index() {
    let model = r#"{
        "tables": [{"name":"T","columns":[{"name":"Secret","data_type":"String","hidden":true},{"name":"Region","data_type":"String"}],"rows":[["s","East"]]}],
        "relationships": [], "measures": []
    }"#;
    let h = open_with(model);
    let name_box = h.get_all_by_role(Role::ComboBox).last().expect("the Data View name box");
    assert_eq!(name_box.value().as_deref(), Some("[Region]"), "the name box names the displayed column, not the hidden one");
    assert_eq!(values(&h)["column"], json!("Region"));
    assert_eq!(values(&h)["columnIndex"], json!(1), "the model index of the displayed column");
}

#[test]
fn a_failed_find_navigation_keeps_the_previous_highlight() {
    let mut h = open();
    assert!(click(&mut h, "Find"));
    set_value(&mut h, "findQuery", json!("West"));
    assert!(click(&mut h, "Find"));
    assert!(click(&mut h, "Sales · Region · row 2 · West"));
    assert_eq!(values(&h)["findRow"], json!(1));
    assert_eq!(values(&h)["findColumnIndex"], json!(0));

    // A hit in the hidden Secret column cannot navigate: the highlight must keep the previous
    // row and column together instead of pairing the hidden hit's row with Region's column.
    assert!(click(&mut h, "Find"));
    set_value(&mut h, "findQuery", json!("z"));
    assert!(click(&mut h, "Find"));
    assert!(click(&mut h, "Sales · Secret · row 3 · z"));
    let v = values(&h);
    assert_eq!(v["overlay"], json!("find"), "Find stays open: {v}");
    assert!(v["error"].as_str().is_some_and(|error| error.contains("hidden")), "{v}");
    assert_eq!(v["findRow"], json!(1), "the previous highlight row is preserved: {v}");
    assert_eq!(v["findColumnIndex"], json!(0), "the previous highlight column is preserved: {v}");
}

#[test]
fn refresh_clears_a_stale_evaluation_only_when_the_revision_changes() {
    let mut h = open();
    enter_formula(&mut h, "[Total Sales]");
    assert_eq!(values(&h)["resultKind"], json!("Measure"));
    let shown = values(&h)["resultText"].clone();
    assert!(!shown.is_null(), "the measure evaluated: {}", values(&h));

    // The revision is unchanged: Refresh keeps the displayed result.
    assert!(click_first(&mut h, "Refresh"));
    assert_eq!(values(&h)["resultKind"], json!("Measure"), "an unchanged revision keeps the result kind");
    assert_eq!(values(&h)["resultText"], shown, "an unchanged revision keeps the result text");

    // A replacement model with the same names but different rows bumps the revision.
    let replacement = r#"{
        "tables": [
            {"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"},{"name":"Secret","data_type":"String","hidden":true}],
             "rows":[["North",40,"q"],["South",60,"r"],["North",80,"s"]]},
            {"name":"Regions","columns":[{"name":"Region","data_type":"String"},{"name":"SortKey","data_type":"Int64"}],
             "rows":[["North",2],["South",1]]},
            {"name":"Calendar","columns":[{"name":"Date","data_type":"DateTime"}],"rows":[["2024-01-01"],["2024-01-02"],["2024-01-03"]]}
        ],
        "relationships": [{"from_table":"Sales","from_column":"Region","to_table":"Regions","to_column":"Region"}],
        "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
    }"#;
    h.state_mut().session.run("dataModel.load", json!({"json": replacement})).expect("replace the model");
    assert!(click_first(&mut h, "Refresh"));
    let v = values(&h);
    assert_eq!(v["resultKind"], json!(""), "a revision change clears the stale result kind: {v}");
    assert_eq!(v["resultText"], json!(""), "a revision change clears the stale result text: {v}");
}

#[test]
fn a_revision_changing_model_edit_clears_the_stale_evaluation() {
    let mut h = open();
    assert!(click(&mut h, "Total Sales"));
    enter_formula(&mut h, "[Total Sales]");
    assert_eq!(values(&h)["resultKind"], json!("Measure"));
    // Formatting edits the model revision through `power_pivot_run`.
    assert!(click(&mut h, "Currency format"));
    let v = values(&h);
    assert_eq!(v["resultKind"], json!(""), "a model edit clears the displayed result kind: {v}");
    assert_eq!(v["resultText"], json!(""), "a model edit clears the displayed result text: {v}");
}

#[test]
fn relationship_edits_clear_a_stale_evaluation() {
    let mut h = open();
    enter_formula(&mut h, "[Total Sales]");
    assert_eq!(values(&h)["resultKind"], json!("Measure"));
    assert!(click(&mut h, "Design"));
    assert!(click(&mut h, "Manage Relationships"));
    assert!(click(&mut h, "Sales[Region]"), "select the relationship row");
    assert!(click(&mut h, "Delete"));
    let v = values(&h);
    assert_eq!(v["resultKind"], json!(""), "deleting a relationship clears the displayed result kind: {v}");
    assert_eq!(v["resultText"], json!(""), "deleting a relationship clears the displayed result text: {v}");
    assert!(h.state().dialog.as_ref().expect("dialog").result.is_none(), "the stale evaluation result is cleared");

    let mut h = open();
    assert!(
        h.state_mut()
            .session
            .run(
                "dataModel.deleteRelationship",
                json!({"from_table": "Sales", "from_column": "Region", "to_table": "Regions", "to_column": "Region"})
            )
            .is_ok()
    );
    assert!(click(&mut h, "Refresh"), "the window adopts the replacement status");
    enter_formula(&mut h, "[Total Sales]");
    assert_eq!(values(&h)["resultKind"], json!("Measure"));
    assert!(click(&mut h, "Design"));
    assert!(click(&mut h, "Manage Relationships"));
    assert!(click(&mut h, "Create Relationship…"));
    assert!(click(&mut h, "Create"));
    let v = values(&h);
    assert_eq!(v["model"]["relationships"].as_array().map(Vec::len), Some(1), "the new relationship was created: {v}");
    assert_eq!(v["resultKind"], json!(""), "creating a relationship clears the displayed result kind: {v}");
    assert_eq!(v["resultText"], json!(""), "creating a relationship clears the displayed result text: {v}");
    assert!(h.state().dialog.as_ref().expect("dialog").result.is_none(), "the stale evaluation result is cleared");
}

#[test]
fn escape_with_the_function_picker_open_leaves_the_model_file_overlay_open() {
    let mut h = open();
    set_value(&mut h, "overlay", json!("existingConnections"));
    set_value(&mut h, "modelJson", json!("{\"tables\":[]}"));
    set_value(&mut h, "showFunctions", json!(true));
    h.key_press(Key::Escape);
    h.run_steps(3);
    let v = values(&h);
    assert_eq!(v["showFunctions"], json!(false), "Escape closes the Function Picker first: {v}");
    assert_eq!(v["overlay"], json!("existingConnections"), "the model-file overlay stays open: {v}");
    assert_eq!(v["modelJson"], json!("{\"tables\":[]}"), "the model JSON source is kept: {v}");

    // With the picker closed, Escape cancels the overlay and discards its source as before.
    h.key_press(Key::Escape);
    h.run_steps(3);
    let v = values(&h);
    assert_eq!(v["overlay"], json!(""), "the overlay closes: {v}");
    assert!(v.get("modelJson").is_none(), "the model JSON source is discarded: {v}");
}
