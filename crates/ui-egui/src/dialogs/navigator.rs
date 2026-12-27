//! A file picker supplies the path, or the user approves a saved query in the
//! queries pane. Neither path can be supplied by ui.dialog or ui.dialog.set.
use super::{Dialog, Json, SheetApp, json};
use crate::i18n::Language;
use egui::Ui;

impl Dialog {
    pub(crate) fn data_source(path: String, choices: Vec<Json>, query: String, parquet: bool) -> Self {
        Self::form(
            "workbookSource",
            "Choose a source",
            "data.getData",
            vec![],
            json!({
                "path":path,"choices":choices,"choice":0,"queryName":query,"parquet":parquet,
                "steps":[],"linked":true,"destination":"new"
            }),
        )
    }

    pub(crate) fn edit_query(query: &Json) -> Self {
        let mut d = Self::form(
            "workbookSource",
            "Edit import steps",
            "data.getData",
            vec![],
            json!({
                "path":query["path"],"source":query,"refreshQuery":query["name"],"steps":query["steps"]
            }),
        );
        d.tab = "transform".into();
        d
    }
}

fn text<'a>(d: &'a Dialog, key: &str) -> &'a str {
    d.values.get(key).and_then(Json::as_str).unwrap_or_default()
}

fn steps(d: &Dialog) -> &[Json] {
    d.values.get("steps").and_then(Json::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn source(d: &Dialog) -> Json {
    let mut p = json!({"path":text(d,"path"),"steps":steps(d)});
    if let Some(saved) = d.values.get("source") {
        for key in ["sourceSheet", "sourceTable", "sourceColumns", "sourceRange", "delimiter"] {
            if !saved[key].is_null() {
                p[key] = saved[key].clone();
            }
        }
        return p;
    }
    let index = d.values.get("choice").and_then(Json::as_u64).unwrap_or_default() as usize;
    if let Some(choice) = d.values.get("choices").and_then(|v| v.get(index)) {
        p["sourceSheet"] = choice["sourceSheet"].clone();
        if choice["sourceTable"].is_string() {
            p["sourceTable"] = choice["sourceTable"].clone();
        } else if !text(d, "sourceRange").trim().is_empty() {
            p["sourceRange"] = json!(text(d, "sourceRange").trim());
        }
    }
    if d.values.get("parquet") == Some(&Json::Bool(true)) && !text(d, "fields").trim().is_empty() {
        p["sourceColumns"] = json!(text(d, "fields").split(',').map(str::trim).collect::<Vec<_>>());
    }
    p
}

pub(super) fn params(d: &Dialog) -> Json {
    if let Some(name) = d.values.get("refreshQuery") {
        return json!({"path":text(d,"path"),"refreshQuery":name,"steps":steps(d)});
    }
    let mut p = source(d);
    // Fields retain their values when switching destinations. Only the
    // visible destination can authorize writing to an existing worksheet.
    match text(d, "destination") {
        "connection" => p["connectionOnly"] = json!(true),
        "pivot" => p["pivotTable"] = json!(true),
        "model" => p["dataModel"] = json!(true),
        "existing" => p["at"] = json!(text(d, "at").trim()),
        "replace" => p["replaceRange"] = json!(text(d, "replaceRange").trim()),
        _ => {}
    }
    if saves_query(d) {
        p["queryName"] = json!(text(d, "queryName").trim());
    }
    p
}

fn saves_query(d: &Dialog) -> bool {
    match text(d, "destination") {
        "connection" | "pivot" | "model" => true,
        "replace" => false,
        _ => d.values.get("linked") == Some(&Json::Bool(true)),
    }
}

fn input(ui: &mut Ui, d: &mut Dialog, key: &str, label: &str, width: f32) {
    ui.horizontal(|ui| {
        let label = ui.label(label);
        let mut val = text(d, key).to_owned();
        let response = ui.add(egui::TextEdit::singleline(&mut val).desired_width(width)).labelled_by(label.id);
        if response.changed() {
            d.set_value(key, json!(val));
        }
    });
}

fn select(ui: &mut Ui, d: &mut Dialog, key: &str, label: &str, opts: &[(&str, &str)]) {
    let mut current = text(d, key).to_string();
    if !opts.iter().any(|(v, _)| *v == current) {
        current = opts.first().map(|(key, _)| *key).unwrap_or_default().to_string();
    }
    let mut picked = current.as_str();
    let shown = opts.iter().find(|(v, _)| *v == picked).map(|(_, s)| *s).unwrap_or_default();
    ui.horizontal(|ui| {
        let prompt = ui.label(label);
        egui::ComboBox::from_id_salt(key)
            .selected_text(shown)
            .width(145.0)
            .show_ui(ui, |ui| {
                for (v, s) in opts {
                    ui.selectable_value(&mut picked, *v, *s);
                }
            })
            .response
            .labelled_by(prompt.id);
    });
    if text(d, key) != picked {
        d.set_value(key, json!(picked));
    }
}

fn sheet_list(ui: &mut Ui, d: &mut Dialog, lang: Language, height: f32) {
    let selected = d.values.get("choice").and_then(Json::as_u64).unwrap_or_default() as usize;
    let choices = d.values.get("choices").and_then(Json::as_array).map(Vec::as_slice).unwrap_or_default();
    let table = choices.get(selected).is_some_and(|c| c["sourceTable"].is_string());
    if choices.is_empty() {
        if d.values.get("parquet") == Some(&Json::Bool(true)) {
            input(ui, d, "fields", lang.tr("Columns"), 220.0);
            ui.small(lang.tr("Comma-separated field names. Leave blank for all columns."));
        }
        return;
    }
    let mut pick = selected;
    ui.horizontal(|ui| {
        ui.strong(lang.tr("Sheets and tables"));
        let prompt = ui.label(lang.tr("Search"));
        let search = ui.add(egui::TextEdit::singleline(&mut d.search).desired_width(160.0)).labelled_by(prompt.id);
        super::show::take_first_focus(d, &search);
    });
    let needle = d.search.to_lowercase();
    egui::ScrollArea::vertical().id_salt("objects").max_height(height).show(ui, |ui| {
        for (i, c) in d.values.get("choices").and_then(Json::as_array).into_iter().flatten().enumerate() {
            let label = c["label"].as_str().unwrap_or_default();
            if label.to_lowercase().contains(&needle) {
                ui.selectable_value(&mut pick, i, label);
            }
        }
    });
    if pick != selected {
        d.set_value("choice", json!(pick));
        d.values.remove("sourceRange");
    } else if !table {
        input(ui, d, "sourceRange", lang.tr("Optional range"), 100.0);
    }
}

fn preview(app: &mut SheetApp, ui: &mut Ui, d: &mut Dialog, height: f32) -> bool {
    let lang = app.ui.language;
    let mut p = source(d);
    p["preview"] = json!(true);
    let stale = d.result.as_ref().is_none_or(|r| r["request"] != p);
    let refresh = ui
        .horizontal(|ui| {
            ui.strong(lang.tr("Data preview"));
            ui.button(lang.tr("Refresh Preview")).clicked()
        })
        .inner;
    // Avoid reading a large file for every keystroke in a range or field list.
    if refresh || (stale && !ui.ctx().egui_wants_keyboard_input()) || d.result.is_none() {
        let data = app.run("data.getData", p.clone()).unwrap_or_else(|e| json!({"error":e}));
        d.result = Some(json!({"request":p,"data":data}));
    }
    let Some(result) = d.result.as_ref() else { return false };
    if result["request"] != p {
        ui.label(lang.tr("Refresh the preview to apply your changes."));
        return false;
    }
    let data = &result["data"];
    if let Some(e) = data["error"].as_str() {
        ui.label(e);
        return false;
    }
    let Some(rows) = data["values"].as_array() else {
        ui.label(lang.tr("No preview available."));
        return false;
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("{} {}  ·  {} {}", data["rows"], lang.tr("rows"), data["cols"], lang.tr("columns")));
        if data["truncated"] == true {
            ui.small(lang.tr("Preview shows a sample."));
        }
    });
    egui::Frame::group(ui.style()).show(ui, |ui| {
        egui::ScrollArea::both().id_salt("preview").auto_shrink([false, false]).max_height(height).show(ui, |ui| {
            egui::Grid::new("sample").striped(true).min_col_width(72.0).max_col_width(165.0).show(ui, |ui| {
                for (i, row) in rows.iter().enumerate() {
                    for cell in row.as_array().into_iter().flatten() {
                        let value = cell.as_str().unwrap_or_default();
                        let label = if i == 0 { egui::RichText::new(value).strong() } else { egui::RichText::new(value) };
                        ui.add(egui::Label::new(label).truncate()).on_hover_text(value);
                    }
                    ui.end_row();
                }
            });
        });
    });
    for note in data["warnings"].as_array().into_iter().flatten().filter_map(Json::as_str) {
        ui.small(note);
    }
    true
}

fn checkbox(ui: &mut Ui, d: &mut Dialog, key: &str, label: &str) {
    let mut checked = d.values.get(key).and_then(Json::as_bool).unwrap_or(false);
    let response = ui.checkbox(&mut checked, label);
    if response.changed() {
        d.set_value(key, json!(checked));
    }
}

fn destination(ui: &mut Ui, d: &mut Dialog, lang: Language) {
    let editing = d.values.get("refreshQuery").is_some_and(Json::is_string);
    if editing {
        ui.label(format!("{} {}", lang.tr("Editing saved query:"), text(d, "refreshQuery")));
        ui.small(lang.tr("OK applies the transformation steps and refreshes this query from the same source file."));
        return;
    }
    let mut destinations = vec![
        ("new", lang.tr("New worksheet")),
        ("pivot", lang.tr("Pivot report")),
        ("model", lang.tr("Report sources")),
        ("existing", lang.tr("Existing cell")),
        ("connection", lang.tr("Connection only")),
    ];
    if d.values.get("choices").and_then(Json::as_array).is_some_and(|choices| !choices.is_empty()) {
        destinations.push(("replace", lang.tr("Replace range")));
    }
    select(ui, d, "destination", lang.tr("Load to"), &destinations);
    match text(d, "destination") {
        "existing" => input(ui, d, "at", lang.tr("Destination cell"), 180.0),
        "replace" => input(ui, d, "replaceRange", lang.tr("Replace and clear"), 180.0),
        _ => {}
    }
    match text(d, "destination") {
        "new" | "existing" => checkbox(ui, d, "linked", lang.tr("Save query for refresh")),
        "pivot" | "model" => {
            ui.small(lang.tr("This destination saves a query for refresh."));
        }
        _ => {}
    }
    if saves_query(d) {
        input(ui, d, "queryName", lang.tr("Query name"), 200.0);
    }
}

fn step_summary(step: &Json) -> String {
    let op = step.get("op").and_then(Json::as_str).unwrap_or("");
    let col = step.get("column").and_then(Json::as_str).unwrap_or("");
    match op {
        "skip" => format!("Skip {} row(s)", step.get("count").and_then(Json::as_u64).unwrap_or(0)),
        "select" => format!(
            "Keep columns: {}",
            step.get("columns")
                .and_then(Json::as_array)
                .map(|a| a.iter().filter_map(Json::as_str).collect::<Vec<_>>().join(", "))
                .unwrap_or_default()
        ),
        "rename" => format!("Rename {col} to {}", step.get("name").and_then(Json::as_str).unwrap_or("")),
        "filter" => format!(
            "Filter {col} {} {}",
            step.get("operator").and_then(Json::as_str).unwrap_or(""),
            step.get("value").and_then(Json::as_str).unwrap_or("")
        ),
        "sort" => format!("Sort by {col}{}", if step.get("descending").and_then(Json::as_bool) == Some(true) { " (descending)" } else { "" }),
        "type" => format!("Change {col} to {}", step.get("type").and_then(Json::as_str).unwrap_or("")),
        "calculate" => format!(
            "Calculate {} = {} {} {}",
            step.get("name").and_then(Json::as_str).unwrap_or(""),
            step.get("left").and_then(Json::as_str).unwrap_or(""),
            step.get("operator").and_then(Json::as_str).unwrap_or(""),
            step.get("right").and_then(Json::as_str).unwrap_or("")
        ),
        "removeDuplicates" => format!("Remove duplicates by {col}"),
        "append" => format!("Append {}", step.get("sheet").and_then(Json::as_str).unwrap_or("")),
        "merge" => format!(
            "Merge {} on {} = {}",
            step.get("sheet").and_then(Json::as_str).unwrap_or(""),
            col,
            step.get("key").and_then(Json::as_str).unwrap_or("")
        ),
        _ => op.to_owned(),
    }
}

fn transformations(ui: &mut Ui, d: &mut Dialog, lang: Language) {
    ui.separator();
    ui.strong(lang.tr("Transformations"));
    let mut remove: Option<usize> = None;
    let mut current = steps(d).to_vec();
    for (i, step) in current.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(step_summary(step));
            if ui.small_button(lang.tr("Remove")).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        current.remove(i);
        d.set_value("steps", json!(current));
    }
    ui.horizontal(|ui|{
        select(ui,d,"new_op",lang.tr("Add step"),&[
            ("skip",lang.tr("Skip rows")),
            ("select",lang.tr("Select columns")),
            ("rename",lang.tr("Rename column")),
            ("filter",lang.tr("Filter rows")),
            ("sort",lang.tr("Sort by column")),
            ("type",lang.tr("Change column type")),
            ("calculate",lang.tr("Calculated column")),
            ("removeDuplicates",lang.tr("Remove duplicates")),
            ("append",lang.tr("Append sheet")),
            ("merge",lang.tr("Merge sheet")),
        ]);
        if ui.button(lang.tr("Add")).clicked() {
            let get=|key:&str|text(d,key).trim().to_owned();
            let step=match text(d,"new_op") {
                "skip" => get("new_count").parse::<usize>().ok().map(|count|json!({"op":"skip","count":count})),
                "select" => (!get("new_columns").is_empty()).then(||json!({"op":"select","columns":get("new_columns").split(',').map(str::trim).filter(|s|!s.is_empty()).collect::<Vec<_>>()})),
                "rename" => (!get("new_column").is_empty()&&!get("new_name").is_empty()).then(||json!({"op":"rename","column":get("new_column"),"name":get("new_name")})),
                "filter" => (!get("new_column").is_empty()).then(||json!({"op":"filter","column":get("new_column"),"operator":get("new_operator"),"value":get("new_value")})),
                "sort" => (!get("new_column").is_empty()).then(||json!({"op":"sort","column":get("new_column"),"descending":d.values.get("new_descending").and_then(Json::as_bool).unwrap_or(false)})),
                "type" => (!get("new_column").is_empty()).then(||json!({"op":"type","column":get("new_column"),"type":get("new_type")})),
                "calculate" => (!get("new_name").is_empty()&&!get("new_left").is_empty()&&!get("new_right").is_empty()).then(||json!({"op":"calculate","name":get("new_name"),"left":get("new_left"),"operator":get("new_operator2"),"right":get("new_right")})),
                "removeDuplicates" => (!get("new_column").is_empty()).then(||json!({"op":"removeDuplicates","column":get("new_column")})),
                "append" => (!get("new_sheet").is_empty()).then(||json!({"op":"append","sheet":get("new_sheet")})),
                "merge" => (!get("new_sheet").is_empty()&&!get("new_column").is_empty()&&!get("new_key").is_empty()).then(||json!({"op":"merge","sheet":get("new_sheet"),"column":get("new_column"),"key":get("new_key")})),
                _ => None,
            };
            if let Some(step)=step {
                let mut next=steps(d).to_vec();
                next.push(step);
                d.set_value("steps",json!(next));
                for key in ["new_count","new_columns","new_column","new_name","new_value","new_left","new_right","new_sheet","new_key"] {d.set_value(key,json!(""));}
            }
        }
    });
    match text(d, "new_op") {
        "skip" => input(ui, d, "new_count", lang.tr("Rows to skip"), 100.0),
        "select" => input(ui, d, "new_columns", lang.tr("Columns (comma-separated)"), 260.0),
        "rename" => {
            input(ui, d, "new_column", lang.tr("Column"), 160.0);
            input(ui, d, "new_name", lang.tr("New name"), 160.0);
        }
        "filter" => {
            input(ui, d, "new_column", lang.tr("Column"), 160.0);
            select(
                ui,
                d,
                "new_operator",
                lang.tr("Condition"),
                &[("=", "="), ("!=", "≠"), ("<", "<"), ("<=", "≤"), (">", ">"), (">=", "≥"), ("contains", lang.tr("Contains"))],
            );
            input(ui, d, "new_value", lang.tr("Value"), 160.0);
        }
        "sort" => {
            input(ui, d, "new_column", lang.tr("Column"), 160.0);
            checkbox(ui, d, "new_descending", lang.tr("Descending"));
        }
        "type" => {
            input(ui, d, "new_column", lang.tr("Column"), 160.0);
            select(ui, d, "new_type", lang.tr("Type"), &[("number", lang.tr("Number")), ("text", lang.tr("Text")), ("boolean", lang.tr("Boolean"))]);
        }
        "calculate" => {
            input(ui, d, "new_name", lang.tr("New column"), 140.0);
            input(ui, d, "new_left", lang.tr("Left column"), 140.0);
            select(ui, d, "new_operator2", lang.tr("Operator"), &[("+", "+"), ("-", "-"), ("*", "*"), ("/", "/")]);
            input(ui, d, "new_right", lang.tr("Right column"), 140.0);
        }
        "removeDuplicates" => input(ui, d, "new_column", lang.tr("Column"), 160.0),
        "append" => input(ui, d, "new_sheet", lang.tr("Sheet"), 160.0),
        "merge" => {
            input(ui, d, "new_sheet", lang.tr("Sheet"), 160.0);
            input(ui, d, "new_column", lang.tr("Column"), 160.0);
            input(ui, d, "new_key", lang.tr("Lookup key"), 160.0);
        }
        _ => {}
    }
}

pub(super) fn show(app: &mut SheetApp, ui: &mut Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let lang = app.ui.language;
    egui::ScrollArea::vertical().id_salt("navigator").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.strong(lang.tr("Source"));
            ui.label(text(d, "path"));
        });
        if d.values.get("parquet") == Some(&Json::Bool(true)) {
            ui.small(lang.tr("Parquet file. Enter exact field names to load only those columns, or leave blank for all."));
        }
        sheet_list(ui, d, lang, 220.0);
        ui.separator();
        destination(ui, d, lang);
        ui.separator();
        preview(app, ui, d, 240.0);
        transformations(ui, d, lang);
    });
    super::show::ok_cancel(ui, confirm, open);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_destinations_never_writes_to_a_hidden_target() {
        let mut d = Dialog::data_source("input.xlsx".into(), vec![json!({"sourceSheet":"Sales"})], "Sales".into(), false);
        d.set_value("destination", json!("existing"));
        d.set_value("at", json!("B2"));
        assert_eq!(params(&d)["at"], "B2");
        d.set_value("destination", json!("replace"));
        d.set_value("replaceRange", json!("Stock!A1:B8"));
        let replace = params(&d);
        assert_eq!(replace["replaceRange"], "Stock!A1:B8");
        assert!(replace["at"].is_null() && replace["queryName"].is_null());
        d.set_value("destination", json!("new"));
        for linked in [true, false] {
            d.set_value("linked", json!(linked));
            let new = params(&d);
            assert!(new["at"].is_null() && new["replaceRange"].is_null());
            assert_eq!(new["queryName"].is_string(), linked);
        }
    }

    #[test]
    fn destinations_requiring_a_query_survive_an_earlier_unlinked_choice() {
        let mut d = Dialog::data_source("input.csv".into(), vec![], "Sales".into(), false);
        d.set_value("linked", json!(false));
        for (destination, flag) in [("pivot", "pivotTable"), ("model", "dataModel"), ("connection", "connectionOnly")] {
            d.set_value("destination", json!(destination));
            let p = params(&d);
            assert_eq!(p[flag], true);
            assert_eq!(p["queryName"], "Sales");
        }
    }
}
