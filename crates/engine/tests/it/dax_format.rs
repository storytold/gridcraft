//! Measure formatting: `dataModel.setFormat` and the format applied to `dataModel.evaluate` and
//! `dataModel.pivot` output.

use gridcraft_engine::Session;
use serde_json::{Value as Json, json};

const MODEL: &str = r#"{
    "tables": [{"name":"Sales","columns":[{"name":"Region","data_type":"String"},{"name":"Amount","data_type":"Double"}],
                "rows":[["East",10],["West",20],["East",30]]}],
    "relationships": [],
    "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
}"#;

fn load() -> Session {
    let mut s = Session::new();
    s.execute("dataModel.load", json!({"json": MODEL})).expect("load model");
    s
}

fn measure(status: &Json, name: &str) -> Json {
    status["measures"].as_array().expect("measures").iter().find(|measure| measure["name"] == name).cloned().expect("measure")
}

fn evaluate(s: &mut Session) -> Json {
    s.execute("dataModel.evaluate", json!({"measure": "Total Sales"})).expect("evaluate")
}

#[test]
fn presets_set_the_format_and_the_displayed_value() {
    let mut s = load();
    let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "preset": "currency"})).expect("currency");
    assert_eq!(measure(&status, "Total Sales")["format"], json!("$#,##0.00"), "the preset is stored as a format code");
    let value = evaluate(&mut s);
    assert_eq!(value["value"].as_f64(), Some(60.0), "the numeric value stays exact for agents");
    assert_eq!(value["display"], json!("$60.00"), "the display is the formatted value");
    assert_eq!(value["format"], json!("$#,##0.00"));

    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "preset": "percent"})).expect("percent");
    assert_eq!(evaluate(&mut s)["display"], json!("6000.00%"));
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "preset": "comma"})).expect("comma");
    assert_eq!(evaluate(&mut s)["display"], json!("60.00"));
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "preset": "general"})).expect("general");
    assert!(
        measure(&s.execute("dataModel.status", json!({})).expect("status"), "Total Sales")["format"].is_null(),
        "General is the absence of a format"
    );
    assert_eq!(evaluate(&mut s)["display"], json!("60"));
}

#[test]
fn the_format_field_accepts_excel_format_codes() {
    let mut s = load();
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "#,##0.0"})).expect("format");
    assert_eq!(evaluate(&mut s)["display"], json!("60.0"));
    let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": null})).expect("clear");
    assert!(measure(&status, "Total Sales")["format"].is_null());
    assert_eq!(evaluate(&mut s)["display"], json!("60"));
    // A blank format string clears from a nonempty format, like the measure dialog's empty
    // Format field.
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "#,##0.00"})).expect("nonempty format");
    let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "   "})).expect("blank clears");
    assert!(measure(&status, "Total Sales")["format"].is_null());
}

/// Decimal-place changes touch only the mantissa placeholders: quoted literals and exponent
/// padding stay as the caller wrote them (CodeRabbit, #3412). `decimals: 0` is a no-op.
#[test]
fn decimal_changes_preserve_quoted_literals_and_exponent_padding() {
    let mut s = load();
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "0.0\" v0\""})).expect("quoted suffix");
    let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": -1})).expect("decrease");
    assert_eq!(measure(&status, "Total Sales")["format"], json!("0\" v0\""), "the quoted 0 is a literal, not a decimal place");

    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "0.00E+00"})).expect("exponent");
    let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": 1})).expect("increase mantissa");
    assert_eq!(measure(&status, "Total Sales")["format"], json!("0.000E+00"), "exponent padding is unchanged");
    let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "preset": "currency"})).expect("currency");
    assert_eq!(measure(&status, "Total Sales")["format"], json!("$#,##0.00"));
    let before = measure(&status, "Total Sales")["format"].clone();
    let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": 0})).expect("zero is a no-op");
    assert_eq!(measure(&status, "Total Sales")["format"], before);
}

#[test]
fn increase_and_decrease_decimal_walk_the_format_code() {
    let mut s = load();
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "preset": "currency"})).expect("currency");
    let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": 1})).expect("increase");
    assert_eq!(measure(&status, "Total Sales")["format"], json!("$#,##0.000"));
    assert_eq!(evaluate(&mut s)["display"], json!("$60.000"));

    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": -2})).expect("decrease");
    assert_eq!(
        measure(&s.execute("dataModel.status", json!({})).expect("status"), "Total Sales")["format"],
        json!("$#,##0.0"),
        "two fewer places leaves one decimal"
    );
    assert_eq!(evaluate(&mut s)["display"], json!("$60.0"));
    // At zero decimals a further decrease changes nothing, and the decimal point goes with the
    // last place, as Excel does.
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": -1})).expect("decrease to zero");
    assert_eq!(measure(&s.execute("dataModel.status", json!({})).expect("status"), "Total Sales")["format"], json!("$#,##0"));
    assert_eq!(evaluate(&mut s)["display"], json!("$60"));
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": -1})).expect("decrease at zero");
    assert_eq!(measure(&s.execute("dataModel.status", json!({})).expect("status"), "Total Sales")["format"], json!("$#,##0"));

    // A percent format keeps its sign and decimal places.
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "0.00%"})).expect("percent code");
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": 1})).expect("increase percent");
    assert_eq!(measure(&s.execute("dataModel.status", json!({})).expect("status"), "Total Sales")["format"], json!("0.000%"));
    assert_eq!(evaluate(&mut s)["display"], json!("6000.000%"));
}

#[test]
fn pivot_output_carries_the_formatted_grid() {
    let mut s = load();
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "0.0"})).expect("format");
    let pivot = s.execute("dataModel.pivot", json!({"measure": "Total Sales", "rows": ["Sales[Region]"]})).expect("pivot");
    assert_eq!(pivot["format"], json!("0.0"));
    let rows = pivot["rows"].as_array().expect("rows");
    let display = pivot["display_rows"].as_array().expect("display rows");
    assert_eq!(rows.len(), display.len());
    assert_eq!(display[0][1], json!("40.0"), "the East group shows its formatted value");
    assert_eq!(rows[0][1], json!(40.0), "the numeric grid is unchanged");
}

#[test]
fn pivot_rejects_field_entries_that_are_not_column_references() {
    let mut s = load();
    let error = s.execute("dataModel.pivot", json!({"measure": "Total Sales", "rows": ["Sales[Region]", 3]})).expect_err("a number is not a field");
    assert!(error.to_string().contains("`rows[1]`"), "{error}");
    let error = s.execute("dataModel.pivot", json!({"measure": "Total Sales", "rows": [null]})).expect_err("a null is not a field");
    assert!(error.to_string().contains("`rows[0]`"), "{error}");
    let error = s
        .execute("dataModel.pivot", json!({"measure": "Total Sales", "rows": ["Sales[Region]"], "columns": "Sales[Region]"}))
        .expect_err("columns must be an array");
    assert!(error.to_string().contains("`columns` must be an array"), "{error}");
    assert!(s.execute("dataModel.pivot", json!({"measure": "Total Sales"})).is_err(), "rows are required");

    // A rejected list is not half-read: the pivot answers only with the fields it was given all
    // of, and `null` columns means no column fields, as an absent parameter does.
    let pivot = s.execute("dataModel.pivot", json!({"measure": "Total Sales", "rows": ["Sales[Region]"], "columns": null})).expect("pivot");
    assert_eq!(pivot["rows"][0][1], json!(40.0), "the pivot itself is unaffected");
}

#[test]
fn the_measure_format_paints_only_the_measure_cells() {
    let mut s = Session::new();
    s.execute(
        "dataModel.load",
        json!({"json": r#"{
        "tables": [{"name":"Sales","columns":[{"name":"DayKey","data_type":"Int64"},{"name":"Amount","data_type":"Double"}],
                    "rows":[[1,10],[2,20],[1,30]]}],
        "relationships": [],
        "measures": [{"name":"Total Sales","formula":"SUM(Sales[Amount])","table":"Sales"}]
    }"#}),
    )
    .expect("load");
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "#,##0.00"})).expect("format");
    let pivot = s.execute("dataModel.pivot", json!({"measure": "Total Sales", "rows": ["Sales[DayKey]"]})).expect("pivot");
    let rows = pivot["rows"].as_array().expect("numeric rows");
    let display = pivot["display_rows"].as_array().expect("display rows");
    // The group label is a row field's value, not the measure: painting it with the measure's
    // format mislabels the group (eliets2, #3412).
    assert_eq!(display[0][0], json!("1"), "the numeric group label keeps its own text");
    assert_eq!(rows[0][0], json!(1), "the numeric rows stay exact");
    assert_eq!(display[0][1], json!("40.00"), "the measure cell takes the format");
    assert_eq!(rows[0][1], json!(40.0), "the numeric measure stays exact");
}

#[test]
fn add_and_update_refuse_a_format_that_is_not_text() {
    let mut s = load();
    let error = s
        .execute("dataModel.addMeasure", json!({"name": "Another", "formula": "1", "table": "Sales", "format": 3}))
        .expect_err("a number is not a format code");
    assert!(error.to_string().contains("format code or null"), "{error}");
    let status = s.execute("dataModel.status", json!({})).expect("status");
    assert!(!status["measures"].as_array().expect("measures").iter().any(|m| m["name"] == "Another"), "the refused add left no measure");

    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "0.0"})).expect("format");
    let error =
        s.execute("dataModel.updateMeasure", json!({"name": "Total Sales", "format": 3})).expect_err("a number neither sets nor clears the format");
    assert!(error.to_string().contains("format code or null"), "{error}");
    assert_eq!(
        measure(&s.execute("dataModel.status", json!({})).expect("status"), "Total Sales")["format"],
        json!("0.0"),
        "the refused update left the format as it was"
    );

    // The accepted values behave as `dataModel.setFormat` does: a code sets it (trimmed), null
    // clears it.
    s.execute("dataModel.updateMeasure", json!({"name": "Total Sales", "format": " 0% "})).expect("code");
    assert_eq!(measure(&s.execute("dataModel.status", json!({})).expect("status"), "Total Sales")["format"], json!("0%"));
    s.execute("dataModel.updateMeasure", json!({"name": "Total Sales", "format": null})).expect("null clears");
    assert!(measure(&s.execute("dataModel.status", json!({})).expect("status"), "Total Sales")["format"].is_null());
}

#[test]
fn formatting_rejects_unknown_measures_and_bad_parameters() {
    let mut s = load();
    let error = s.execute("dataModel.setFormat", json!({"name": "Missing", "format": "0.0"})).expect_err("unknown measure");
    assert!(error.to_string().contains("unknown measure"), "{error}");
    let error = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "preset": "scientific"})).expect_err("unknown preset");
    assert!(error.to_string().contains("unknown format preset"), "{error}");
    let error = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": 50})).expect_err("too many decimals");
    assert!(error.to_string().contains("at most 10"), "{error}");
    assert!(s.execute("dataModel.setFormat", json!({"name": "Total Sales"})).is_err(), "a format, preset or decimal change is required");
    assert!(s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": 3})).is_err(), "a format is text or null");
    assert!(s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": &"0".repeat(200)})).is_err(), "absurd codes are rejected");
    assert!(
        measure(&s.execute("dataModel.status", json!({})).expect("status"), "Total Sales")["format"].is_null(),
        "a rejected setFormat leaves the format untouched"
    );

    // Formatting is a measure operation: a column is not a measure, and the model has no such measure.
    assert!(s.execute("dataModel.setFormat", json!({"name": "Amount", "format": "0.0"})).is_err());
}

/// A negative DateTime serial shows the same clock with a clock-only section as with a calendar
/// one: the fraction of the day its floor leaves (CodeRabbit, #3412).
#[test]
fn a_negative_datetime_shows_the_same_clock_in_clock_and_calendar_formats() {
    let mut s = Session::new();
    let load = |s: &mut Session, serial: f64| {
        let model = format!(
            r#"{{"tables":[{{"name":"T","columns":[{{"name":"When","data_type":"DateTime"}}],"rows":[[{{"$dateTime":{serial}}}]]}}],"relationships":[],"measures":[{{"name":"Earliest","formula":"MIN(T[When])","table":"T"}}]}}"#
        );
        s.execute("dataModel.load", json!({"json": model})).expect("load model");
    };
    let show = |s: &mut Session, format: &str| {
        s.execute("dataModel.setFormat", json!({"name": "Earliest", "format": format})).expect("set format");
        s.execute("dataModel.evaluate", json!({"measure": "Earliest"})).expect("evaluate")
    };
    load(&mut s, -0.25);
    let clock = show(&mut s, "0;hh:mm");
    assert_eq!(clock["display"], json!("18:00"));
    let calendar = show(&mut s, "0;yyyy-mm-dd hh:mm");
    assert!(calendar["display"].as_str().is_some_and(|text| text.ends_with(" 18:00")), "the calendar format shows the same clock: {calendar}");
    assert_eq!(clock["value"], calendar["value"], "the stored serial is unchanged");
    // A serial below the renderer's lower calendar range still shows its clock, not overflow.
    load(&mut s, -2.25);
    let far = show(&mut s, "0;hh:mm");
    assert_eq!(far["display"], json!("18:00"));
    // An elapsed-time section keeps the magnitude path for every field: 0.3 of a day is 7:12.
    load(&mut s, -0.3);
    let elapsed = show(&mut s, "0;[h]:mm");
    assert_eq!(elapsed["display"], json!("7:12"), "the duration fields all use the magnitude: {elapsed}");
    // The midpoint between two seconds rounds in the same floor-fraction clock space in both.
    load(&mut s, -0.5 / 86_400.0);
    let midpoint_clock = show(&mut s, "0;hh:mm:ss");
    assert_eq!(midpoint_clock["display"], json!("00:00:00"));
    let midpoint_calendar = show(&mut s, "0;yyyy-mm-dd hh:mm:ss");
    assert_eq!(midpoint_calendar["display"], json!("1899-12-30 00:00:00"), "the calendar format rounds in the same clock space: {midpoint_calendar}");
    // A mixed calendar/elapsed section keeps its remainders on the elapsed base: 0.3 of a day is 7:12.
    load(&mut s, -0.3);
    let mixed = show(&mut s, "0;yyyy-mm-dd [h]:mm");
    assert!(mixed["display"].as_str().is_some_and(|text| text.ends_with(" 7:12")), "the elapsed minutes come from the elapsed total: {mixed}");
    // A negative serial rounded to a whole second keeps its elapsed magnitude in a calendar section.
    load(&mut s, -0.5 / 86_400.0);
    let calendar_elapsed = show(&mut s, "0;yyyy-mm-dd [s]");
    assert!(
        calendar_elapsed["display"].as_str().is_some_and(|text| text.ends_with(" 1")),
        "the elapsed second magnitude survives the calendar rounding: {calendar_elapsed}"
    );
    let elapsed_only = show(&mut s, "0;[s]");
    assert_eq!(elapsed_only["display"], json!("1"), "the elapsed-only section agrees: {elapsed_only}");
    // Half a second past five seconds rounds with the renderer's own operation order in both.
    load(&mut s, -5.5 / 86_400.0);
    let calendar_elapsed = show(&mut s, "0;yyyy-mm-dd [s]");
    let elapsed_only = show(&mut s, "0;[s]");
    assert_eq!(elapsed_only["display"], json!("5"), "the elapsed-only path rounds to 5: {elapsed_only}");
    assert!(
        calendar_elapsed["display"].as_str().is_some_and(|text| text.ends_with(" 5")),
        "the calendar section agrees with the elapsed-only path: {calendar_elapsed}"
    );
}

/// A colour directive or a quoted literal makes a numeric section look like a date to a raw scan;
/// the decimals change still sees the numeric placeholders (CodeRabbit, #3412).
#[test]
fn decimals_change_reaches_directives_and_quoted_literals() {
    let mut s = load();
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "[Red]0.00"})).expect("colour format");
    let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": 1})).expect("increase");
    assert_eq!(measure(&status, "Total Sales")["format"], json!("[Red]0.000"), "the colour name is not a date character");
    s.execute("dataModel.setFormat", json!({"name": "Total Sales", "format": "0.00\" USD\""})).expect("quoted suffix");
    let status = s.execute("dataModel.setFormat", json!({"name": "Total Sales", "decimals": 1})).expect("increase");
    assert_eq!(measure(&status, "Total Sales")["format"], json!("0.000\" USD\""), "the quoted suffix keeps its text");
}
