//! Excel's Power Pivot window: the File/Home/Design/Advanced tab strip, the Data View or Diagram
//! View canvas, and the floating dialogs Excel opens from its ribbon. The model lives in the
//! engine session, so the window reads it back through `dataModel.status`.

use egui::{Key, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use crate::SheetApp;
use crate::icons::{self, Icon};
use crate::theme;
use gridcraft_dax::references::{column_ref, table_ref};
use serde_json::{Map, Value as Json, json};

use super::Dialog;

/// Translates a static interface label where it is drawn. Model text is never passed through it.
fn tr_lang(lang: crate::i18n::Language, text: &str) -> &str {
    lang.tr(text)
}

fn tr<'a>(ui: &egui::Ui, text: &'a str) -> &'a str {
    tr_lang(crate::i18n::current(ui.ctx()), text)
}

/// A compact accent button, the dialog counterpart of the ribbon's primary actions.
fn accent_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let t = theme::Tokens::get(ui.ctx());
    let label = tr(ui, text);
    ui.add(egui::Button::new(egui::RichText::new(label).color(t.on_accent)).fill(t.accent).min_size(vec2(76.0, 24.0)))
}

/// One Function Library entry: the Excel category, the DAX name and a parseable template.
/// Placeholders are filled from the loaded model by [`power_pivot_fill_template`]:
/// `{table}`, `{numcol}` (first numeric column), `{textcol}` (first text column), `{measure}`.
struct LibraryFunction {
    category: &'static str,
    name: &'static str,
    template: &'static str,
}

/// The evaluator's core functions, grouped as Excel's Function Library groups them.
/// Category → function → template. Templates use the placeholder vocabulary above.
const LIBRARY_FUNCTIONS: &[LibraryFunction] = &[
    // Aggregation
    LibraryFunction { category: "Aggregation", name: "SUM", template: "SUM({table}[{numcol}])" },
    LibraryFunction { category: "Aggregation", name: "AVERAGE", template: "AVERAGE({table}[{numcol}])" },
    LibraryFunction { category: "Aggregation", name: "COUNT", template: "COUNT({table}[{numcol}])" },
    LibraryFunction { category: "Aggregation", name: "COUNTA", template: "COUNTA({table}[{textcol}])" },
    LibraryFunction { category: "Aggregation", name: "COUNTBLANK", template: "COUNTBLANK({table}[{textcol}])" },
    LibraryFunction { category: "Aggregation", name: "COUNTROWS", template: "COUNTROWS({table})" },
    LibraryFunction { category: "Aggregation", name: "DISTINCTCOUNT", template: "DISTINCTCOUNT({table}[{textcol}])" },
    LibraryFunction { category: "Aggregation", name: "MAX", template: "MAX({table}[{numcol}])" },
    LibraryFunction { category: "Aggregation", name: "MIN", template: "MIN({table}[{numcol}])" },
    LibraryFunction { category: "Aggregation", name: "PRODUCT", template: "PRODUCT({table}[{numcol}])" },
    LibraryFunction { category: "Aggregation", name: "SUMX", template: "SUMX({table}, {table}[{numcol}])" },
    LibraryFunction { category: "Aggregation", name: "AVERAGEX", template: "AVERAGEX({table}, {table}[{numcol}])" },
    LibraryFunction { category: "Aggregation", name: "COUNTX", template: "COUNTX({table}, {table}[{numcol}])" },
    LibraryFunction { category: "Aggregation", name: "COUNTAX", template: "COUNTAX({table}, {table}[{textcol}])" },
    LibraryFunction { category: "Aggregation", name: "MAXX", template: "MAXX({table}, {table}[{numcol}])" },
    LibraryFunction { category: "Aggregation", name: "MINX", template: "MINX({table}, {table}[{numcol}])" },
    LibraryFunction { category: "Aggregation", name: "PRODUCTX", template: "PRODUCTX({table}, {table}[{numcol}])" },
    // Logical
    LibraryFunction { category: "Logical", name: "IF", template: "IF(TRUE(), 1, 0)" },
    LibraryFunction { category: "Logical", name: "IFERROR", template: "IFERROR(1/0, 0)" },
    LibraryFunction { category: "Logical", name: "SWITCH", template: "SWITCH(TRUE(), TRUE(), 1, 0)" },
    LibraryFunction { category: "Logical", name: "COALESCE", template: "COALESCE({table}[{numcol}], 0)" },
    LibraryFunction { category: "Logical", name: "AND", template: "AND(TRUE(), FALSE())" },
    LibraryFunction { category: "Logical", name: "OR", template: "OR(TRUE(), FALSE())" },
    LibraryFunction { category: "Logical", name: "NOT", template: "NOT(FALSE())" },
    LibraryFunction { category: "Logical", name: "TRUE", template: "TRUE()" },
    LibraryFunction { category: "Logical", name: "FALSE", template: "FALSE()" },
    // Filter
    LibraryFunction { category: "Filter", name: "CALCULATE", template: "CALCULATE([{measure}], {table}[{textcol}] = \"\")" },
    LibraryFunction { category: "Filter", name: "FILTER", template: "FILTER({table}, {table}[{numcol}] > 0)" },
    LibraryFunction { category: "Filter", name: "ALL", template: "ALL({table})" },
    LibraryFunction { category: "Filter", name: "ALLEXCEPT", template: "ALLEXCEPT({table}, {table}[{textcol}])" },
    LibraryFunction { category: "Filter", name: "ALLSELECTED", template: "ALLSELECTED({table})" },
    LibraryFunction { category: "Filter", name: "VALUES", template: "VALUES({table}[{textcol}])" },
    LibraryFunction { category: "Filter", name: "DISTINCT", template: "DISTINCT({table}[{textcol}])" },
    LibraryFunction { category: "Filter", name: "SELECTEDVALUE", template: "SELECTEDVALUE({table}[{textcol}])" },
    // Table
    LibraryFunction { category: "Table", name: "ROW", template: "ROW(\"Value\", 1)" },
    LibraryFunction { category: "Table", name: "ADDCOLUMNS", template: "ADDCOLUMNS({table}, \"Value\", {table}[{numcol}])" },
    LibraryFunction { category: "Table", name: "SELECTCOLUMNS", template: "SELECTCOLUMNS({table}, \"Value\", {table}[{numcol}])" },
    LibraryFunction { category: "Table", name: "TOPN", template: "TOPN(10, {table}, {table}[{numcol}], 0)" },
    LibraryFunction { category: "Table", name: "UNION", template: "UNION({table}, {table})" },
    LibraryFunction { category: "Table", name: "INTERSECT", template: "INTERSECT({table}, {table})" },
    LibraryFunction { category: "Table", name: "EXCEPT", template: "EXCEPT({table}, {table})" },
    LibraryFunction { category: "Table", name: "CROSSJOIN", template: "CROSSJOIN({table}, {table})" },
    LibraryFunction { category: "Table", name: "DATATABLE", template: "DATATABLE(\"Value\", INTEGER, {{1}, {2}})" },
    // Date
    LibraryFunction { category: "Date", name: "DATE", template: "DATE(2024, 1, 1)" },
    LibraryFunction { category: "Date", name: "YEAR", template: "YEAR(DATE(2024, 1, 1))" },
    LibraryFunction { category: "Date", name: "MONTH", template: "MONTH(DATE(2024, 1, 1))" },
    LibraryFunction { category: "Date", name: "DAY", template: "DAY(DATE(2024, 1, 1))" },
    LibraryFunction { category: "Date", name: "HOUR", template: "HOUR(TIME(12, 30, 0))" },
    LibraryFunction { category: "Date", name: "MINUTE", template: "MINUTE(TIME(12, 30, 0))" },
    LibraryFunction { category: "Date", name: "SECOND", template: "SECOND(TIME(12, 30, 0))" },
    LibraryFunction { category: "Date", name: "WEEKDAY", template: "WEEKDAY(DATE(2024, 1, 1))" },
    LibraryFunction { category: "Date", name: "EOMONTH", template: "EOMONTH(DATE(2024, 1, 1), 0)" },
    LibraryFunction { category: "Date", name: "EDATE", template: "EDATE(DATE(2024, 1, 1), 1)" },
    LibraryFunction { category: "Date", name: "DATEDIFF", template: "DATEDIFF(DATE(2024, 1, 1), DATE(2024, 12, 31), DAY)" },
    LibraryFunction { category: "Date", name: "TIME", template: "TIME(12, 30, 0)" },
    // Math
    LibraryFunction { category: "Math", name: "ABS", template: "ABS(-1)" },
    LibraryFunction { category: "Math", name: "ROUND", template: "ROUND(1.234, 2)" },
    LibraryFunction { category: "Math", name: "ROUNDUP", template: "ROUNDUP(1.234, 2)" },
    LibraryFunction { category: "Math", name: "ROUNDDOWN", template: "ROUNDDOWN(1.234, 2)" },
    LibraryFunction { category: "Math", name: "INT", template: "INT(1.9)" },
    LibraryFunction { category: "Math", name: "MOD", template: "MOD(5, 2)" },
    LibraryFunction { category: "Math", name: "POWER", template: "POWER(2, 3)" },
    LibraryFunction { category: "Math", name: "SQRT", template: "SQRT(9)" },
    LibraryFunction { category: "Math", name: "EXP", template: "EXP(1)" },
    LibraryFunction { category: "Math", name: "LN", template: "LN(2)" },
    LibraryFunction { category: "Math", name: "LOG", template: "LOG(8, 2)" },
    LibraryFunction { category: "Math", name: "LOG10", template: "LOG10(100)" },
    LibraryFunction { category: "Math", name: "SIGN", template: "SIGN(-1)" },
    LibraryFunction { category: "Math", name: "CEILING", template: "CEILING(1.2, 1)" },
    LibraryFunction { category: "Math", name: "FLOOR", template: "FLOOR(1.8, 1)" },
    LibraryFunction { category: "Math", name: "DIVIDE", template: "DIVIDE(10, 2, 0)" },
    LibraryFunction { category: "Math", name: "PI", template: "PI()" },
    LibraryFunction { category: "Math", name: "DEGREES", template: "DEGREES(PI())" },
    LibraryFunction { category: "Math", name: "RADIANS", template: "RADIANS(180)" },
    LibraryFunction { category: "Math", name: "SIN", template: "SIN(0)" },
    LibraryFunction { category: "Math", name: "COS", template: "COS(0)" },
    LibraryFunction { category: "Math", name: "TAN", template: "TAN(0)" },
    LibraryFunction { category: "Math", name: "FACT", template: "FACT(5)" },
    LibraryFunction { category: "Math", name: "GCD", template: "GCD(12, 18)" },
    LibraryFunction { category: "Math", name: "LCM", template: "LCM(4, 6)" },
    // Text
    LibraryFunction { category: "Text", name: "LEN", template: "LEN({table}[{textcol}])" },
    LibraryFunction { category: "Text", name: "UPPER", template: "UPPER({table}[{textcol}])" },
    LibraryFunction { category: "Text", name: "LOWER", template: "LOWER({table}[{textcol}])" },
    LibraryFunction { category: "Text", name: "TRIM", template: "TRIM({table}[{textcol}])" },
    LibraryFunction { category: "Text", name: "LEFT", template: "LEFT({table}[{textcol}], 1)" },
    LibraryFunction { category: "Text", name: "RIGHT", template: "RIGHT({table}[{textcol}], 1)" },
    LibraryFunction { category: "Text", name: "MID", template: "MID({table}[{textcol}], 1, 1)" },
    LibraryFunction { category: "Text", name: "CONCATENATE", template: "CONCATENATE({table}[{textcol}], \"\")" },
    LibraryFunction { category: "Text", name: "EXACT", template: "EXACT({table}[{textcol}], \"\")" },
    LibraryFunction { category: "Text", name: "REPT", template: "REPT({table}[{textcol}], 2)" },
    LibraryFunction { category: "Text", name: "SUBSTITUTE", template: "SUBSTITUTE({table}[{textcol}], \"\", \"\")" },
    LibraryFunction { category: "Text", name: "VALUE", template: "VALUE(\"1\")" },
    LibraryFunction { category: "Text", name: "FIND", template: "FIND(\"\", {table}[{textcol}], 1)" },
    LibraryFunction { category: "Text", name: "SEARCH", template: "SEARCH(\"\", {table}[{textcol}], 1)" },
    LibraryFunction { category: "Text", name: "UNICHAR", template: "UNICHAR(65)" },
    // Information
    LibraryFunction { category: "Information", name: "ISBLANK", template: "ISBLANK(BLANK())" },
    LibraryFunction { category: "Information", name: "ISNUMBER", template: "ISNUMBER(1)" },
    LibraryFunction { category: "Information", name: "ISTEXT", template: "ISTEXT(\"\")" },
    LibraryFunction { category: "Information", name: "ISNONTEXT", template: "ISNONTEXT(1)" },
    LibraryFunction { category: "Information", name: "ISLOGICAL", template: "ISLOGICAL(TRUE())" },
    LibraryFunction { category: "Information", name: "ISERROR", template: "ISERROR(1/0)" },
    LibraryFunction { category: "Information", name: "ISEVEN", template: "ISEVEN(2)" },
    LibraryFunction { category: "Information", name: "ISODD", template: "ISODD(1)" },
    LibraryFunction { category: "Information", name: "ISINTEGER", template: "ISINTEGER(1)" },
    LibraryFunction { category: "Information", name: "ISCURRENCY", template: "ISCURRENCY(1)" },
    // Other
    LibraryFunction { category: "Other", name: "PATH", template: "PATH(1, 2)" },
    LibraryFunction { category: "Other", name: "PATHLENGTH", template: "PATHLENGTH(PATH(1, 2))" },
    LibraryFunction { category: "Other", name: "PATHCONTAINS", template: "PATHCONTAINS(PATH(1, 2), 1)" },
    LibraryFunction { category: "Other", name: "PATHITEM", template: "PATHITEM(PATH(1, 2), 1)" },
    LibraryFunction { category: "Other", name: "BLANK", template: "BLANK()" },
];

const LIBRARY_CATEGORIES: &[&str] = &["All", "Aggregation", "Logical", "Filter", "Table", "Date", "Math", "Text", "Information", "Other"];

fn power_pivot_count(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 { format!("{count} {singular}") } else { format!("{count} {plural}") }
}

fn power_pivot_type_matches(data_type: &str, keys: &[&str]) -> bool {
    let lower = data_type.to_ascii_lowercase();
    keys.iter().any(|key| lower.contains(key))
}

/// Fills a library template from the first loaded table: its name, a numeric column, a text
/// column and the first measure. Falls back to the `Sales[Amount]`/`Sales[Region]` example.
fn power_pivot_fill_template(model: &Json, template: &str) -> String {
    let tables = model.get("tables").and_then(Json::as_array).cloned().unwrap_or_default();
    let table = tables.first();
    let table_name = table.and_then(|table| table.get("name")).and_then(Json::as_str).unwrap_or("Sales").to_string();
    let columns = table.and_then(|table| table.get("columns")).and_then(Json::as_array).cloned().unwrap_or_default();
    let column_name = |entry: &Json| entry.get("name").and_then(Json::as_str).unwrap_or("").to_string();
    let numeric = columns
        .iter()
        .find(|column| {
            let data_type = column.get("type").and_then(Json::as_str).unwrap_or("");
            power_pivot_is_numeric_type(data_type)
        })
        .or_else(|| columns.first())
        .map(column_name)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Amount".to_string());
    let text = columns
        .iter()
        .find(|column| {
            let data_type = column.get("type").and_then(Json::as_str).unwrap_or("");
            power_pivot_type_matches(data_type, &["string", "text"])
        })
        .or_else(|| columns.first())
        .map(column_name)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Region".to_string());
    let measure = model
        .get("measures")
        .and_then(Json::as_array)
        .and_then(|measures| measures.first())
        .and_then(|measure| measure.get("name"))
        .and_then(Json::as_str)
        .unwrap_or("Total Sales")
        .to_string();
    let replacements = [
        ("{table}", table_ref(&table_name)),
        ("[{numcol}]", column_ref(&numeric)),
        ("[{textcol}]", column_ref(&text)),
        ("[{measure}]", column_ref(&measure)),
    ];
    // One pass over the original template: a table or column name that looks like a placeholder
    // must stay untouched after it is inserted.
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while !rest.is_empty() {
        let next = replacements
            .iter()
            .filter_map(|(token, value)| rest.find(*token).map(|at| (at, token.len(), value.as_str())))
            .min_by_key(|(at, _, _)| *at);
        match next {
            Some((at, len, value)) => {
                out.push_str(&rest[..at]);
                out.push_str(value);
                rest = &rest[at + len..];
            }
            None => {
                out.push_str(rest);
                break;
            }
        }
    }
    out
}

/// Inserts a filled template into the formula bar (or the Add Measure dialog's formula field).
fn power_pivot_insert_function(d: &mut Dialog, template: &str) {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let formula = power_pivot_fill_template(&model, template);
    if d.values.get("overlay").and_then(Json::as_str) == Some("addMeasure") {
        d.values.insert("newMeasureFormula".into(), json!(formula));
    } else {
        d.values.insert("formula".into(), json!(formula));
    }
    d.values.insert("showFunctions".into(), json!(false));
}

/// The Function Library picker, opened from the ribbon. It floats over the dialog so it does not
/// displace the Excel Data View layout.
fn power_pivot_functions_panel(ctx: &egui::Context, d: &mut Dialog) {
    let t = theme::Tokens::get(ctx);
    let category = d.values.get("fnCategory").and_then(Json::as_str).unwrap_or("All").to_string();
    let mut search = d.values.get("fnSearch").and_then(Json::as_str).unwrap_or("").to_string();
    let mut close = false;
    egui::Window::new(crate::i18n::current(ctx).tr("Function Picker"))
        .id(egui::Id::unique("power_pivot_functions"))
        .collapsible(false)
        .resizable(false)
        .default_width(620.0)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, -40.0))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(tr(ui, "Insert function")).font(theme::ui_bold(13.0)).color(t.text));
                let search_label = ui.label(egui::RichText::new(tr(ui, "Search functions")).small().color(t.text_dim));
                ui.add(egui::TextEdit::singleline(&mut search).hint_text(tr(ui, "Search functions")).desired_width(240.0))
                    .labelled_by(search_label.id);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(tr(ui, "Close")).clicked() {
                        close = true;
                    }
                });
            });
            if search != d.values.get("fnSearch").and_then(Json::as_str).unwrap_or("") {
                d.values.insert("fnSearch".into(), json!(search));
            }
            ui.horizontal_wrapped(|ui| {
                for candidate in LIBRARY_CATEGORIES {
                    if ui.add(egui::Button::selectable(category == *candidate, egui::RichText::new(tr(ui, candidate)).small())).clicked() {
                        d.values.insert("fnCategory".into(), json!(candidate));
                    }
                }
            });
            ui.separator();
            let needle = search.to_ascii_lowercase();
            let current = d.values.get("fnCategory").and_then(Json::as_str).unwrap_or("All").to_string();
            let model = d.values.get("model").cloned().unwrap_or(Json::Null);
            let mut shown = 0usize;
            egui::ScrollArea::vertical().id_salt("pp_fn_list").max_height(210.0).auto_shrink([false, false]).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for function in LIBRARY_FUNCTIONS {
                        if current != "All" && function.category != current.as_str() {
                            continue;
                        }
                        if !needle.is_empty() && !function.name.to_ascii_lowercase().contains(&needle) {
                            continue;
                        }
                        shown += 1;
                        let hint = power_pivot_fill_template(&model, function.template);
                        if ui.add(egui::Button::new(function.name).small()).on_hover_text(hint).clicked() {
                            power_pivot_insert_function(d, function.template);
                        }
                    }
                });
                if shown == 0 {
                    ui.label(egui::RichText::new(tr(ui, "No functions match.")).italics().color(t.text_dim));
                }
            });
        });
    if close {
        d.values.insert("showFunctions".into(), json!(false));
    }
}

/// Opens the Power Pivot window: its defaults come from the session's model (`dataModel.status`),
/// and the Data View starts on the first table's rows and first column.
pub(super) fn open(app: &mut SheetApp, params: &Json) -> Dialog {
    let status = app.session.run("dataModel.status", json!({})).unwrap_or(Json::Null);
    // The window's visibility toggles are session view state, so an already-set toggle stays set.
    let view_state = status.get("view").cloned().unwrap_or(Json::Null);
    let show_hidden = view_state.get("show_hidden").and_then(Json::as_bool).unwrap_or(false);
    let show_implicit = view_state.get("show_implicit_measures").and_then(Json::as_bool).unwrap_or(false);
    let mut dialog = Dialog::custom(
        "powerPivot",
        "Data Model",
        json!({
            "tab": "Home",
            "view": "Data",
            "overlay": "",
            "path": params.get("path").and_then(Json::as_str).unwrap_or_default(),
            "formula": "",
            "column": "",
            "columnIndex": 0,
            "measureIndex": -1,
            "filterColumn": "",
            "filterValue": "",
            "calcArea": true,
            "calcMode": "Automatic",
            "showHidden": show_hidden,
            "showImplicit": show_implicit,
            "resultKind": "",
            "resultText": "",
            "error": "",
            "model": status,
            "diagramZoom": 1.0,
            "diagramFit": false,
            "tableIndex": 0,
            "showFunctions": false,
            "fnCategory": "All",
            "fnSearch": "",
            "measureDialogMode": "Add",
            "newMeasureName": "",
            "newMeasureTable": "",
            "newMeasureFormula": "",
            "newMeasureFormat": "",
            "relIndex": -1,
            "relFromTable": "",
            "relFromColumn": "",
            "relToTable": "",
            "relToColumn": "",
            "relBidirectional": false,
        }),
    );
    // Excel's Data View shows the selected table's rows; status only carries counts, so fetch the
    // first table through `dataModel.view` — the same query the grid reads, so hidden columns,
    // filters and the sort are in force from the first frame.
    let Some(table) = status.get("tables").and_then(Json::as_array).and_then(|tables| tables.first()) else { return dialog };
    if let Some(table_name) = table.get("name").and_then(Json::as_str) {
        dialog.values.insert("newMeasureTable".into(), json!(table_name));
        if let Ok(data) = app.session.run("dataModel.view", json!({"table": table_name, "show_hidden": show_hidden})) {
            // The grid's columns are the displayed ones, so select the first of those, by its
            // model index: `columnIndex` is a model index everywhere else in the window.
            let first = data.get("columns").and_then(Json::as_array).and_then(|columns| columns.first()).and_then(Json::as_str).unwrap_or("");
            let index = data.get("column_indexes").and_then(Json::as_array).and_then(|indexes| indexes.first()).and_then(Json::as_u64).unwrap_or(0);
            dialog.values.insert("column".into(), json!(first));
            dialog.values.insert("columnIndex".into(), json!(index));
            dialog.values.insert("tableData".into(), data);
        }
    }
    dialog
}

/// The Power Pivot window, following Excel's Power Pivot layout: the File/Home/Design/Advanced
/// tab strip, the ribbon, and either the Data View grid or the Diagram View canvas. Model
/// commands run through the `dataModel.*` engine commands, so agents and the control channel see
/// the same model the dialog edits.
pub(super) fn power_pivot(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, open: &mut bool) {
    // `ui.dialog.set {field: "tab"}` writes the generic dialog tab; mirror it into this window's
    // own tab value so agents and tests drive the same strip the user clicks.
    if !d.tab.is_empty() && matches!(d.tab.as_str(), "File" | "Home" | "Design" | "Advanced") {
        d.values.insert("tab".into(), json!(d.tab.clone()));
    }
    let t = theme::Tokens::get(ui.ctx());
    power_pivot_header(ui, d, &t);
    ui.add_space(3.0);
    power_pivot_tabs(ui, d, &t);
    let tab = d.values.get("tab").and_then(Json::as_str).unwrap_or("Home").to_string();
    if tab == "File" {
        power_pivot_file_menu(app, ui, d, &t, open);
    } else {
        power_pivot_ribbon(app, ui, d, &t);
        if d.values.get("showFunctions").and_then(Json::as_bool).unwrap_or(false) {
            let ctx = ui.ctx().clone();
            power_pivot_functions_panel(&ctx, d);
        }
        ui.add_space(4.0);
        if d.values.get("view").and_then(Json::as_str).unwrap_or("Data") == "Diagram" {
            power_pivot_diagram(app, ui, d, &t);
        } else {
            power_pivot_data_view(app, ui, d, &t);
        }
        ui.add_space(3.0);
        power_pivot_footer(app, ui, d, &t);
    }
    let overlay = d.values.get("overlay").and_then(Json::as_str).unwrap_or("").to_string();
    if !overlay.is_empty() {
        let ctx = ui.ctx().clone();
        power_pivot_overlay(&ctx, app, d, &overlay);
    }
}

/// The dialog's title strip: a data-model icon and the model's size.
fn power_pivot_header(ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens) {
    egui::Frame::NONE.fill(t.ribbon).stroke(Stroke::new(1.0, t.ribbon_border)).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
        ui.horizontal(|ui| {
            let (icon, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            icons::paint(ui.painter(), icon, Icon::DataModel, t.accent);
            ui.label(egui::RichText::new(tr(ui, "Data Model")).font(theme::ui_bold(14.0)).color(t.text));
            let model = d.values.get("model").cloned().unwrap_or(Json::Null);
            let loaded = model.get("loaded").and_then(Json::as_bool).unwrap_or(false);
            let tables = model.get("tables").and_then(Json::as_array).map_or(0, Vec::len);
            let measures = model.get("measures").and_then(Json::as_array).map_or(0, Vec::len);
            let summary = if loaded {
                format!(
                    "{} · {}",
                    power_pivot_count(tables, tr(ui, "table"), tr(ui, "tables")),
                    power_pivot_count(measures, tr(ui, "measure"), tr(ui, "measures"))
                )
            } else {
                tr(ui, "not loaded").to_string()
            };
            ui.label(egui::RichText::new(summary).small().color(t.text_dim));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let view = d.values.get("view").and_then(Json::as_str).unwrap_or("Data");
                let label = if loaded { format!("{} {}", tr(ui, view), tr(ui, "View")) } else { tr(ui, "No model loaded").to_string() };
                ui.label(egui::RichText::new(label).small().color(t.text_disabled));
            });
        });
    });
}

/// Excel's in-window tab strip: File, Home, Design and Advanced.
fn power_pivot_tabs(ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens) {
    let current = d.values.get("tab").and_then(Json::as_str).unwrap_or("Home").to_string();
    let strip = egui::Frame::NONE.fill(t.window).inner_margin(egui::Margin { left: 4, right: 4, top: 0, bottom: 0 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            let file_selected = current == "File";
            let file = ui.add(
                egui::Button::new(egui::RichText::new(tr(ui, "File")).font(theme::ui_font(12.5)).color(t.on_accent))
                    .fill(if file_selected { t.accent_dark } else { t.accent })
                    .min_size(vec2(46.0, 22.0)),
            );
            if file.clicked() {
                d.values.insert("tab".into(), json!("File"));
                d.tab = "File".into();
            }
            for tab in ["Home", "Design", "Advanced"] {
                let selected = current == tab;
                let response = ui.add(egui::Button::selectable(selected, egui::RichText::new(tr(ui, tab)).font(theme::ui_font(12.5))));
                if response.clicked() {
                    d.values.insert("tab".into(), json!(tab));
                    d.tab = tab.into();
                }
            }
        });
    });
    let rect = strip.response.rect;
    ui.painter().line_segment([pos2(rect.left(), rect.bottom()), pos2(rect.right(), rect.bottom())], Stroke::new(1.0, t.ribbon_border));
}

/// A ribbon group: its buttons above, Excel's group name underneath.
fn power_pivot_group(ui: &mut egui::Ui, t: &theme::Tokens, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    let label = tr(ui, label);
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.add_space(2.0);
            add(ui);
        });
        ui.add_space(1.0);
        ui.label(egui::RichText::new(label).font(theme::ui_font(10.0)).color(t.text_dim));
    });
}

fn power_pivot_separator(ui: &mut egui::Ui, t: &theme::Tokens) {
    let (rect, _) = ui.allocate_exact_size(vec2(5.0, 84.0), Sense::hover());
    ui.painter().line_segment([pos2(rect.center().x, rect.top() + 6.0), pos2(rect.center().x, rect.bottom() - 6.0)], Stroke::new(1.0, t.separator));
}

/// A big ribbon button with an accessibility label (the painted label is not a widget).
fn power_pivot_button(ui: &mut egui::Ui, icon: Icon, label: &str, tip: &str) -> egui::Response {
    let label = tr(ui, label);
    let tip = tr(ui, tip);
    let response = crate::widgets::big_button(ui, icon, label, tip, false);
    let accessible = label.replace('\n', " ");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &accessible));
    response
}

/// A disabled big ribbon action: Excel draws the glyph and the label greyed, with a tooltip that
/// says why. `big_button` paints the icon through `command_ink`, which greys it inside the disabled
/// scope, so the disabled button keeps the enabled button's shape.
fn power_pivot_disabled_big(ui: &mut egui::Ui, icon: Icon, label: &str, tip: &str, width: f32) -> egui::Response {
    let label = tr(ui, label);
    let tip = tr(ui, tip);
    let response = ui.add_enabled_ui(false, |ui| {
        ui.set_min_width(width);
        crate::widgets::big_button(ui, icon, label, tip, false)
    });
    let response = response.inner;
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, false, label.replace('\n', " ")));
    response.on_disabled_hover_text(tip)
}

/// A small ribbon action with its glyph: Excel's stacked commands. Painting the button lets the
/// icon and the label share one row and keeps the label as the accessibility name.
fn power_pivot_small_action(ui: &mut egui::Ui, icon: Icon, label: &str, enabled: bool, tip: &str) -> egui::Response {
    let label = tr(ui, label);
    let tip = tr(ui, tip);
    let t = theme::Tokens::get(ui.ctx());
    let ink = if enabled { t.text } else { t.text_disabled };
    let font = theme::ui_font(11.0);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, ink);
    let (rect, response) = ui.allocate_exact_size(vec2(21.0 + galley.size().x, 18.0), if enabled { Sense::click() } else { Sense::hover() });
    if enabled && response.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 3.0, t.pressed);
    } else if enabled && response.hovered() {
        ui.painter().rect_filled(rect, 3.0, t.hover);
    }
    icons::paint(ui.painter(), Rect::from_center_size(pos2(rect.left() + 8.0, rect.center().y), vec2(13.0, 13.0)), icon, ink);
    ui.painter().galley(pos2(rect.left() + 17.0, rect.center().y - galley.size().y / 2.0), galley, ink);
    let response = response.on_hover_text(tip);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    response
}

/// A disabled small ribbon action (Excel's stacked commands).
fn power_pivot_disabled_small(ui: &mut egui::Ui, icon: Icon, label: &str, tip: &str) -> egui::Response {
    power_pivot_small_action(ui, icon, label, false, tip)
}

/// An enabled small ribbon action.
fn power_pivot_small(ui: &mut egui::Ui, icon: Icon, label: &str, tip: &str) -> egui::Response {
    power_pivot_small_action(ui, icon, label, true, tip)
}

/// A disabled formatting icon ($, %, comma, decimals) in a compact button-sized slot.
fn power_pivot_disabled_icon(ui: &mut egui::Ui, icon: Icon, tip: &str) {
    let tip = tr(ui, tip);
    let (rect, response) = ui.allocate_exact_size(vec2(22.0, 19.0), Sense::hover());
    let t = theme::Tokens::get(ui.ctx());
    icons::paint(ui.painter(), rect.shrink(3.0), icon, t.text_disabled);
    response.on_hover_text(tip);
}

/// The model column types the Data Type control offers (the canonical names `status` reports).
const POWER_PIVOT_TYPES: [&str; 7] = ["String", "Int64", "Double", "Decimal", "Currency", "Boolean", "DateTime"];

/// Excel's Summarize By choices.
const POWER_PIVOT_SUMMARIES: [&str; 6] = ["Sum", "Average", "Count", "Min", "Max", "None"];

/// A formatting icon ($, %, comma, decimals) that runs a command while `enabled`. The tooltip is
/// also its accessibility label, so tests and assistive tools reach it like Excel's icon buttons.
fn power_pivot_icon_action(ui: &mut egui::Ui, icon: Icon, enabled: bool, label: &str, tip: &str) -> egui::Response {
    let label = tr(ui, label);
    let tip = tr(ui, tip);
    let (rect, mut response) = ui.allocate_exact_size(vec2(22.0, 19.0), if enabled { Sense::click() } else { Sense::hover() });
    let t = theme::Tokens::get(ui.ctx());
    icons::paint(ui.painter(), rect.shrink(3.0), icon, if enabled { t.text } else { t.text_disabled });
    response = response.on_hover_text(tip);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    response
}

/// A stacked ribbon action whose availability comes from the window's real state (a selected
/// column, a marked table, …), not from a hardcoded list.
fn power_pivot_small_enabled(ui: &mut egui::Ui, icon: Icon, enabled: bool, label: &str, tip: &str) -> egui::Response {
    power_pivot_small_action(ui, icon, label, enabled, tip)
}

/// A big ribbon button whose availability comes from the window's real state.
fn power_pivot_button_enabled(ui: &mut egui::Ui, icon: Icon, label: &str, enabled: bool, tip: &str, width: f32) -> egui::Response {
    let label = tr(ui, label);
    let tip = tr(ui, tip);
    if enabled {
        let response = crate::widgets::big_button(ui, icon, label, tip, false);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label.replace('\n', " ")));
        response
    } else {
        power_pivot_disabled_big(ui, icon, label, tip, width)
    }
}

/// Model-document edits whose names come from the window's cached status. They carry that
/// status's revision so the engine refuses them after an automation caller replaces the model.
const REVISION_GUARDED: &[&str] = &[
    "dataModel.addMeasure",
    "dataModel.updateMeasure",
    "dataModel.deleteMeasure",
    "dataModel.addRelationship",
    "dataModel.deleteRelationship",
    "dataModel.setFormat",
    "dataModel.setColumnHidden",
    "dataModel.setColumnType",
    "dataModel.setSummarizeBy",
    "dataModel.markDateTable",
    "dataModel.unmarkDateTable",
];

/// Adds the cached model's revision to a model-document edit's parameters when absent.
fn power_pivot_guarded(d: &Dialog, id: &str, params: &mut Json) {
    if !REVISION_GUARDED.contains(&id) || params.get("revision").is_some_and(|value| !value.is_null()) {
        return;
    }
    if let Some(revision) = d.values.get("model").and_then(|model| model.get("revision")).and_then(Json::as_u64)
        && let Some(object) = params.as_object_mut()
    {
        object.insert("revision".into(), json!(revision));
    }
}

/// Adopts a model status returned by an edit: caches it, and when its revision differs from the
/// cached model's, clears any displayed evaluation of the old revision so a later refresh cannot
/// keep showing it as current.
fn power_pivot_adopt_status(d: &mut Dialog, status: Json) {
    let previous_revision = d.values.get("model").and_then(|model| model.get("revision")).and_then(Json::as_u64);
    let revision_changed = previous_revision != status.get("revision").and_then(Json::as_u64);
    d.values.insert("model".into(), status);
    if revision_changed {
        d.values.insert("resultKind".into(), json!(""));
        d.values.insert("resultText".into(), json!(""));
        d.result = None;
    }
}

/// Runs a `dataModel.*` command from the window and caches the status it returns. A failed
/// command stays in the window as its error, like the other dialogs.
fn power_pivot_run(app: &mut SheetApp, d: &mut Dialog, id: &str, params: Json) -> bool {
    let previous = d.values.get("model").cloned().unwrap_or(Json::Null);
    let mut params = params;
    power_pivot_guarded(d, id, &mut params);
    match app.session.run(id, params) {
        Ok(result) => {
            let mut row_error = String::new();
            let revision_changed = previous.get("revision").and_then(Json::as_u64) != result.get("revision").and_then(Json::as_u64);
            if result.get("loaded").is_some() {
                if let Some(view) = result.get("view") {
                    if let Some(show) = view.get("show_hidden").and_then(Json::as_bool) {
                        d.values.insert("showHidden".into(), json!(show));
                    }
                    if let Some(show) = view.get("show_implicit_measures").and_then(Json::as_bool) {
                        d.values.insert("showImplicit".into(), json!(show));
                    }
                }
                power_pivot_reconcile_measure(&previous, &result, d);
                power_pivot_reconcile_relationship(&previous, &result, d);
                power_pivot_reconcile_implicit(&result, d);
                let table_index = power_pivot_reconcile_table(&previous, &result, d);
                d.values.insert("validateReport".into(), Json::Null);
                d.values.insert("model".into(), result);
                if revision_changed {
                    // The replacement's rows differ: a Find hit from the old model no longer
                    // points at the same cell, and an evaluation of the old model is stale.
                    d.values.insert("findRow".into(), json!(-1));
                    d.values.insert("findColumnIndex".into(), json!(-1));
                    d.values.insert("findScroll".into(), json!(false));
                    d.values.insert("resultKind".into(), json!(""));
                    d.values.insert("resultText".into(), json!(""));
                    d.result = None;
                    // A replacement model owns different rows: re-read the grid before an edit
                    // can pass the new revision's precondition against the old rows. Keep a
                    // measure-only (or implicit-measure) selection: re-reading must not turn it
                    // into the first column selection.
                    let measure_selected = d.values.get("measureIndex").and_then(Json::as_i64).unwrap_or(-1) >= 0
                        || d.values.get("implicitMeasure").and_then(Json::as_str).is_some_and(|name| !name.is_empty());
                    let column = d.values.get("column").cloned();
                    let column_index = d.values.get("columnIndex").cloned();
                    power_pivot_select_table(app, d, table_index, None);
                    // A row query that the new model refuses (a blank table name) leaves its own
                    // error: keep it instead of clearing it below.
                    row_error = d.values.get("error").and_then(Json::as_str).unwrap_or("").to_string();
                    if measure_selected {
                        if let Some(column) = column {
                            d.values.insert("column".into(), column);
                        }
                        if let Some(column_index) = column_index {
                            d.values.insert("columnIndex".into(), column_index);
                        }
                    }
                }
            }
            if row_error.is_empty() {
                d.values.insert("error".into(), json!(""));
            }
            true
        }
        Err(e) => {
            d.values.insert("error".into(), json!(crate::clean_error(&e)));
            false
        }
    }
}

/// Runs a command that changes what the Data View shows, then re-reads the table.
fn power_pivot_run_and_refresh(app: &mut SheetApp, d: &mut Dialog, id: &str, params: Json) {
    if power_pivot_run(app, d, id, params) {
        let index = d.values.get("tableIndex").and_then(Json::as_u64).unwrap_or(0) as usize;
        power_pivot_select_table(app, d, index, None);
    }
}

/// Runs `dataModel.setFormat` for the ribbon's format controls and leaves the format field holding
/// what the measure carries now, so the field never shows a format the engine no longer has.
fn power_pivot_set_measure_format(app: &mut SheetApp, d: &mut Dialog, params: Json) {
    if power_pivot_run(app, d, "dataModel.setFormat", params) {
        let format = power_pivot_selected_measure(d).and_then(|measure| measure.get("format").and_then(Json::as_str).map(str::to_string));
        d.values.insert("formatInput".into(), json!(format.unwrap_or_default()));
    }
}

/// The model's name for the table tab the Data View shows.
fn power_pivot_current_table(d: &Dialog) -> String {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let index = d.values.get("tableIndex").and_then(Json::as_u64).unwrap_or(0) as usize;
    model
        .get("tables")
        .and_then(Json::as_array)
        .and_then(|tables| tables.get(index))
        .and_then(|table| table.get("name"))
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string()
}

fn power_pivot_has_model(d: &Dialog) -> bool {
    d.values.get("model").and_then(|model| model.get("loaded")).and_then(Json::as_bool).unwrap_or(false)
}

/// The selected table's column on a relationship, if any: whether "Sort by Column" can work.
fn power_pivot_connected_tables(d: &Dialog, table: &str) -> Vec<String> {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let mut out: Vec<String> = Vec::new();
    for relationship in model.get("relationships").and_then(Json::as_array).into_iter().flatten() {
        let from = relationship.get("from_table").and_then(Json::as_str).unwrap_or("");
        let to = relationship.get("to_table").and_then(Json::as_str).unwrap_or("");
        if from.eq_ignore_ascii_case(table) && !out.iter().any(|name| name.eq_ignore_ascii_case(to)) {
            out.push(to.to_string());
        } else if to.eq_ignore_ascii_case(table) && !out.iter().any(|name| name.eq_ignore_ascii_case(from)) {
            out.push(from.to_string());
        }
    }
    out
}

/// Every relationship between two tables as `(table key column, related key column)` pairs.
fn power_pivot_relationship_pairs(d: &Dialog, table: &str, by_table: &str) -> Vec<(String, String)> {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let mut pairs = Vec::new();
    for relationship in model.get("relationships").and_then(Json::as_array).into_iter().flatten() {
        let from = relationship.get("from_table").and_then(Json::as_str).unwrap_or("");
        let to = relationship.get("to_table").and_then(Json::as_str).unwrap_or("");
        let from_column = relationship.get("from_column").and_then(Json::as_str).unwrap_or("");
        let to_column = relationship.get("to_column").and_then(Json::as_str).unwrap_or("");
        if from.eq_ignore_ascii_case(table) && to.eq_ignore_ascii_case(by_table) {
            pairs.push((from_column.to_string(), to_column.to_string()));
        } else if to.eq_ignore_ascii_case(table) && from.eq_ignore_ascii_case(by_table) {
            pairs.push((to_column.to_string(), from_column.to_string()));
        }
    }
    pairs
}

fn power_pivot_table_columns(d: &Dialog, table: &str) -> Vec<String> {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    model
        .get("tables")
        .and_then(Json::as_array)
        .and_then(|tables| tables.iter().find(|entry| entry.get("name").and_then(Json::as_str).is_some_and(|name| name.eq_ignore_ascii_case(table))))
        .and_then(|table| table.get("columns"))
        .and_then(Json::as_array)
        .map(|columns| columns.iter().filter_map(|column| column.get("name")).filter_map(Json::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

fn power_pivot_marked_date_column(d: &Dialog, table: &str) -> Option<String> {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    model
        .get("tables")
        .and_then(Json::as_array)
        .and_then(|tables| tables.iter().find(|entry| entry.get("name").and_then(Json::as_str).is_some_and(|name| name.eq_ignore_ascii_case(table))))
        .and_then(|entry| entry.get("date_column"))
        .and_then(Json::as_str)
        .map(str::to_string)
}

fn power_pivot_is_date_type(data_type: &str) -> bool {
    // The engine normalizes the declared type the same way (`Date/Time` is `datetime`).
    let key: String = data_type.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    key == "datetime" || key == "date"
}

fn power_pivot_is_numeric_type(data_type: &str) -> bool {
    // A column without a declared type carries numbers as often as text: the engine decides by
    // its values, so the window lets the engine have the last word.
    if data_type.trim().is_empty() {
        return true;
    }
    [
        "int64",
        "double",
        "decimal",
        "currency",
        "int",
        "integer",
        "number",
        "whole number",
        "fixed decimal number",
        "float",
        "real",
        "money",
        "decimal number",
    ]
    .iter()
    .any(|name| data_type.trim().eq_ignore_ascii_case(name))
}

/// The selected column's Summarize By, from `dataModel.status` (absent = the type default).
fn power_pivot_column_summarize(d: &Dialog, table: &str, column: &str) -> Option<String> {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    model
        .get("tables")
        .and_then(Json::as_array)
        .and_then(|tables| tables.iter().find(|entry| entry.get("name").and_then(Json::as_str).is_some_and(|name| name.eq_ignore_ascii_case(table))))
        .and_then(|entry| entry.get("columns"))
        .and_then(Json::as_array)
        .and_then(|columns| {
            columns.iter().find(|entry| entry.get("name").and_then(Json::as_str).is_some_and(|name| name.eq_ignore_ascii_case(column)))
        })
        .and_then(|entry| entry.get("summarize_by"))
        .and_then(Json::as_str)
        .map(str::to_string)
}

/// Whether the selected table's column is marked hidden, from `dataModel.status`.
fn power_pivot_column_hidden(d: &Dialog, table: &str, column: &str) -> bool {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    model
        .get("tables")
        .and_then(Json::as_array)
        .and_then(|tables| tables.iter().find(|entry| entry.get("name").and_then(Json::as_str).is_some_and(|name| name.eq_ignore_ascii_case(table))))
        .and_then(|entry| entry.get("columns"))
        .and_then(Json::as_array)
        .and_then(|columns| {
            columns.iter().find(|entry| entry.get("name").and_then(Json::as_str).is_some_and(|name| name.eq_ignore_ascii_case(column)))
        })
        .and_then(|entry| entry.get("hidden"))
        .and_then(Json::as_bool)
        .unwrap_or(false)
}

/// A big button that paints like a toggle when it is on (Excel's View group).
fn power_pivot_toggle(ui: &mut egui::Ui, t: &theme::Tokens, icon: Icon, label: &str, on: bool, tip: &str) -> egui::Response {
    let response = power_pivot_button(ui, icon, label, tip);
    if on {
        ui.painter().rect_stroke(response.rect.shrink(2.0), 4.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
    }
    let label = tr(ui, label).replace('\n', " ");
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, on, &label));
    response
}

/// A compact stacked toggle, used by View/Calculations so the full Home ribbon fits.
fn power_pivot_small_toggle(ui: &mut egui::Ui, icon: Icon, label: &str, on: bool, tip: &str) -> egui::Response {
    let t = theme::Tokens::get(ui.ctx());
    let label = tr(ui, label);
    let galley = ui.painter().layout_no_wrap(label.to_string(), theme::ui_font(11.0), t.text);
    let width = (21.0 + galley.size().x).max(96.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 18.0), Sense::click());
    if response.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 3.0, t.pressed);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 3.0, t.hover);
    }
    if on {
        ui.painter().rect_filled(rect, 3.0, t.accent_soft);
        ui.painter().rect_stroke(rect.shrink(1.0), 3.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
    }
    icons::paint(ui.painter(), Rect::from_center_size(pos2(rect.left() + 8.0, rect.center().y), vec2(13.0, 13.0)), icon, t.text);
    ui.painter().galley(pos2(rect.left() + 17.0, rect.center().y - galley.size().y / 2.0), galley, t.text);
    let response = response.on_hover_text(tip);
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, on, label));
    response
}

/// The tab-specific ribbon, grouped like Excel's Power Pivot window. Excel's commands that this
/// model engine cannot run are present but disabled, as Excel disables them without a selection.
fn power_pivot_ribbon(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens) {
    let tab = d.values.get("tab").and_then(Json::as_str).unwrap_or("Home").to_string();
    egui::Frame::NONE.fill(t.ribbon).stroke(Stroke::new(1.0, t.ribbon_border)).inner_margin(egui::Margin::symmetric(6, 2)).show(ui, |ui| {
        egui::ScrollArea::horizontal().id_salt("pp_ribbon").auto_shrink([false, true]).show(ui, |ui| {
            ui.horizontal(|ui| match tab.as_str() {
                "Design" => power_pivot_ribbon_design(app, ui, d, t),
                "Advanced" => power_pivot_advanced_ribbon(app, ui, d, t),
                _ => power_pivot_home_ribbon(app, ui, d, t),
            });
        });
    });
}

/// Home: Clipboard, Get External Data, Refresh, PivotTable, Formatting, Sort and Filter, Find,
/// Calculations, View — Excel's order.
fn power_pivot_home_ribbon(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens) {
    power_pivot_group(ui, t, "Clipboard", |ui| {
        ui.horizontal(|ui| {
            power_pivot_disabled_big(ui, Icon::Paste, "Paste", "The model window has no clipboard surface; paste lives in the worksheet.", 54.0);
            ui.vertical(|ui| {
                power_pivot_disabled_small(ui, Icon::Paste, "Paste Append", "Appending rows is not available in the model window.");
                power_pivot_disabled_small(ui, Icon::Paste, "Paste Replace", "Replacing model rows is not available.");
                power_pivot_disabled_small(ui, Icon::Copy, "Copy", "Copying model rows is not available.");
            });
        });
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Get External Data", |ui| {
        power_pivot_disabled_big(ui, Icon::FromDatabase, "From\nDatabase", "Importing without a model file is not available.", 82.0);
        power_pivot_disabled_big(ui, Icon::DataService, "From Data\nService", "Data services are not available in GridCraft.", 82.0);
        power_pivot_disabled_big(ui, Icon::OtherSources, "From Other\nSources", "Other sources are not available.", 82.0);
        if power_pivot_button(ui, Icon::Connections, "Existing\nConnections", "Choose the model file the Data View reads").clicked() {
            // Opening another dialog discards a pending Browse pick, as the File menu does.
            d.model_inbox = None;
            d.values.remove("modelPickRevision");
            d.values.insert("overlay".into(), json!("existingConnections"));
            d.values.insert("error".into(), json!(""));
        }
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Refresh", |ui| {
        if power_pivot_button(ui, Icon::Refresh, "Refresh", "Re-read the model from the engine session").clicked() {
            power_pivot_refresh(app, d);
        }
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "PivotTable", |ui| {
        power_pivot_disabled_big(ui, Icon::PivotTable, "PivotTable", "Pivot tables live in the worksheet, not inside the Data Model window.", 70.0);
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Formatting", |ui| {
        let table = power_pivot_current_table(d);
        let column = d.values.get("column").and_then(Json::as_str).unwrap_or("").to_string();
        let has_column = !table.is_empty() && !column.is_empty() && d.values.get("columnIndex").and_then(Json::as_i64).unwrap_or(-1) >= 0;
        let measure = power_pivot_selected_measure(d);
        let measure_name = measure.as_ref().and_then(|measure| measure.get("name")).and_then(Json::as_str).unwrap_or("").to_string();
        ui.vertical(|ui| {
            if measure.is_some() {
                power_pivot_disabled_small(ui, Icon::DataType, "Data Type : Measure", "A measure carries a format, not a data type.");
            } else {
                let current = power_pivot_selected_column_type(d);
                ui.add_enabled_ui(has_column, |ui| {
                    ui.menu_button(egui::RichText::new(current.clone()).small(), |ui| {
                        for name in POWER_PIVOT_TYPES {
                            if ui.button(name).clicked() {
                                power_pivot_run_and_refresh(
                                    app,
                                    d,
                                    "dataModel.setColumnType",
                                    json!({"table": table, "column": column, "data_type": name}),
                                );
                            }
                        }
                    });
                });
            }
            if !measure_name.is_empty() {
                let mut input = d.values.get("formatInput").and_then(Json::as_str).unwrap_or("").to_string();
                let format_label = ui.label(egui::RichText::new(tr(ui, "Format")).small().color(t.text_dim));
                let response =
                    ui.add_sized([96.0, 18.0], egui::TextEdit::singleline(&mut input).hint_text(tr(ui, "Format"))).labelled_by(format_label.id);
                if response.changed() {
                    d.values.insert("formatInput".into(), json!(input));
                }
                if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    let value = if input.trim().is_empty() { Json::Null } else { json!(input) };
                    power_pivot_run(app, d, "dataModel.setFormat", json!({"name": measure_name, "format": value}));
                }
                ui.horizontal(|ui| {
                    let name = measure_name.clone();
                    if power_pivot_icon_action(ui, Icon::Currency, true, "Currency format", "Format the selected measure as currency").clicked() {
                        power_pivot_set_measure_format(app, d, json!({"name": name, "preset": "currency"}));
                    }
                    let name = measure_name.clone();
                    if power_pivot_icon_action(ui, Icon::Percent, true, "Percent format", "Format the selected measure as a percentage").clicked() {
                        power_pivot_set_measure_format(app, d, json!({"name": name, "preset": "percent"}));
                    }
                    let name = measure_name.clone();
                    if power_pivot_icon_action(ui, Icon::Comma, true, "Comma format", "Format the selected measure with a thousands separator")
                        .clicked()
                    {
                        power_pivot_set_measure_format(app, d, json!({"name": name, "preset": "comma"}));
                    }
                    let name = measure_name.clone();
                    if power_pivot_icon_action(ui, Icon::DecInc, true, "Increase Decimal", "One more decimal place").clicked() {
                        power_pivot_set_measure_format(app, d, json!({"name": name, "decimals": 1}));
                    }
                    let name = measure_name.clone();
                    if power_pivot_icon_action(ui, Icon::DecDec, true, "Decrease Decimal", "One fewer decimal place").clicked() {
                        power_pivot_set_measure_format(app, d, json!({"name": name, "decimals": -1}));
                    }
                });
            } else {
                let tip = "Select a measure in the Calculation Area to format it.";
                power_pivot_disabled_small(ui, Icon::Format, "Format : General", tip);
                ui.horizontal(|ui| {
                    for (icon, label) in [(Icon::Currency, "Currency format"), (Icon::Percent, "Percent format"), (Icon::Comma, "Comma format")] {
                        power_pivot_disabled_icon(ui, icon, label);
                    }
                    power_pivot_disabled_icon(ui, Icon::DecInc, "Increase Decimal");
                    power_pivot_disabled_icon(ui, Icon::DecDec, "Decrease Decimal");
                });
            }
        });
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Sort and Filter", |ui| {
        let table = power_pivot_current_table(d);
        let column = d.values.get("column").and_then(Json::as_str).unwrap_or("").to_string();
        let has_column = !table.is_empty() && !column.is_empty() && d.values.get("columnIndex").and_then(Json::as_i64).unwrap_or(-1) >= 0;
        let has_sort = d.values.get("tableData").and_then(|data| data.get("sort")).is_some_and(|sort| !sort.is_null());
        let has_filters =
            d.values.get("tableData").and_then(|data| data.get("filters")).and_then(Json::as_array).is_some_and(|filters| !filters.is_empty());
        let connected = !table.is_empty() && !power_pivot_connected_tables(d, &table).is_empty();
        ui.vertical(|ui| {
            if power_pivot_small_enabled(ui, Icon::SortAsc, has_column, "Sort A to Z", "Sort the table's view by the selected column, ascending")
                .clicked()
            {
                power_pivot_run_and_refresh(app, d, "dataModel.sortTable", json!({"table": table, "column": column, "descending": false}));
            }
            if power_pivot_small_enabled(ui, Icon::SortDesc, has_column, "Sort Z to A", "Sort the table's view by the selected column, descending")
                .clicked()
            {
                power_pivot_run_and_refresh(app, d, "dataModel.sortTable", json!({"table": table, "column": column, "descending": true}));
            }
        });
        ui.vertical(|ui| {
            if power_pivot_small_enabled(ui, Icon::Eraser, has_sort, "Clear Sort", "Clear the table's view sort").clicked() {
                power_pivot_run_and_refresh(app, d, "dataModel.clearSort", json!({"table": table}));
            }
            if power_pivot_small_enabled(ui, Icon::Filter, has_filters, "Clear All Filters", "Clear every column filter in the view").clicked() {
                power_pivot_run_and_refresh(app, d, "dataModel.clearFilters", json!({"table": table}));
            }
            if power_pivot_small_enabled(ui, Icon::SortFilter, connected, "Sort by Column", "Sort through a column of a related table").clicked() {
                d.values.insert("sortKeyColumn".into(), json!(column));
                let connected_tables = power_pivot_connected_tables(d, &table);
                let by_table = connected_tables.first().cloned().unwrap_or_default();
                let related_key = power_pivot_relationship_pairs(d, &table, &by_table).into_iter().next().map(|(_, related)| related);
                let by_column = power_pivot_table_columns(d, &by_table)
                    .into_iter()
                    .find(|column| related_key.as_deref().is_none_or(|key| !column.eq_ignore_ascii_case(key)))
                    .unwrap_or_default();
                d.values.insert("sortByTable".into(), json!(by_table));
                d.values.insert("sortByColumn".into(), json!(by_column));
                d.values.insert("sortDescending".into(), json!(false));
                d.values.insert("overlay".into(), json!("sortByColumn"));
            }
        });
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Find", |ui| {
        let loaded = power_pivot_has_model(d);
        if power_pivot_button_enabled(ui, Icon::Find, "Find", loaded, "Find text in the model's rows", 54.0).clicked() {
            d.values.insert("overlay".into(), json!("find"));
            d.values.insert("findQuery".into(), json!(""));
            d.values.insert("findTableName".into(), json!(""));
            d.values.insert("findColumnName".into(), json!(""));
            d.values.insert("findCase".into(), json!(false));
            d.values.insert("findMatches".into(), json!([]));
            d.values.insert("findTruncated".into(), json!(false));
            d.values.insert("findSearched".into(), json!(false));
        }
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Calculations", |ui| {
        let table = power_pivot_current_table(d);
        let column = d.values.get("column").and_then(Json::as_str).unwrap_or("").to_string();
        let has_column = !table.is_empty() && !column.is_empty() && d.values.get("columnIndex").and_then(Json::as_i64).unwrap_or(-1) >= 0;
        let numeric = has_column && power_pivot_is_numeric_type(&power_pivot_selected_column_type(d));
        ui.vertical(|ui| {
            if power_pivot_small_enabled(ui, Icon::Sum, numeric, "AutoSum", "Add a SUM measure for the selected numeric column").clicked() {
                let formula = format!("SUM({}{})", table_ref(&table), column_ref(&column));
                let name = format!("Sum of {column}");
                if power_pivot_run(app, d, "dataModel.addMeasure", json!({"name": name, "formula": formula, "table": table})) {
                    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
                    let index = model
                        .get("measures")
                        .and_then(Json::as_array)
                        .and_then(|measures| measures.iter().position(|measure| measure.get("name").and_then(Json::as_str) == Some(name.as_str())));
                    d.values.insert("measureIndex".into(), json!(index.map_or(-1, |index| index as i64)));
                    d.values.insert("implicitMeasure".into(), json!(""));
                    d.values.insert("implicitTable".into(), json!(""));
                    d.values.insert("implicitColumn".into(), json!(""));
                    d.values.insert("formula".into(), json!(power_pivot_measure_ref(&name)));
                    // The new measure is the selected object now, just as direct measure selection
                    // clears the column selection and its formatting target.
                    d.values.insert("column".into(), json!(""));
                    d.values.insert("columnIndex".into(), json!(-1));
                    d.values.insert("resultKind".into(), json!(""));
                    d.values.insert("resultText".into(), json!(""));
                    d.values.insert("error".into(), json!(""));
                    let format = index
                        .and_then(|index| model.get("measures").and_then(Json::as_array).and_then(|measures| measures.get(index)))
                        .and_then(|measure| measure.get("format").and_then(Json::as_str))
                        .unwrap_or("");
                    d.values.insert("formatInput".into(), json!(format));
                }
            }
            power_pivot_disabled_small(
                ui,
                Icon::Kpi,
                "Create KPI",
                "A KPI needs target and status metadata and a KPI surface; the model engine has neither.",
            );
        });
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "View", |ui| {
        let view = d.values.get("view").and_then(Json::as_str).unwrap_or("Data").to_string();
        ui.vertical(|ui| {
            if power_pivot_small_toggle(ui, Icon::DataView, "Data View", view == "Data", "Show the selected table's rows and the Calculation Area")
                .clicked()
            {
                d.values.insert("view".into(), json!("Data"));
            }
            if power_pivot_small_toggle(ui, Icon::DiagramView, "Diagram View", view == "Diagram", "Show table cards and relationships").clicked() {
                d.values.insert("view".into(), json!("Diagram"));
            }
            let hidden = d.values.get("showHidden").and_then(Json::as_bool).unwrap_or(false);
            let show_hidden = ui
                .add_enabled_ui(power_pivot_has_model(d), |ui| {
                    power_pivot_small_toggle(ui, Icon::HiddenColumn, "Show Hidden", hidden, "Show columns marked hidden (a window view setting)")
                })
                .inner;
            if show_hidden.clicked() {
                power_pivot_run_and_refresh(app, d, "dataModel.setShowHidden", json!({"show": !hidden}));
            }
            let area = d.values.get("calcArea").and_then(Json::as_bool).unwrap_or(true);
            if power_pivot_small_toggle(ui, Icon::CalculationArea, "Calculation Area", area, "Show the Calculation Area below the grid").clicked() {
                d.values.insert("calcArea".into(), json!(!area));
            }
        });
    });
}

/// Design: Columns, Calculations, Relationships, Table Properties, Hierarchies, Mark as Date
/// Table, Date Table and Edit. The Data View / Diagram canvas stays visible below.
fn power_pivot_ribbon_design(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens) {
    power_pivot_group(ui, t, "Columns", |ui| {
        if power_pivot_button(ui, Icon::ModelColumn, "Add", "Add a measure to the selected table").clicked() {
            power_pivot_open_measure_dialog(d, "Add");
        }
        let table = power_pivot_current_table(d);
        let column = d.values.get("column").and_then(Json::as_str).unwrap_or("").to_string();
        let has_column = !table.is_empty() && !column.is_empty() && d.values.get("columnIndex").and_then(Json::as_i64).unwrap_or(-1) >= 0;
        let hidden = has_column && power_pivot_column_hidden(d, &table, &column);
        let (label, icon, tip) = if hidden {
            ("Unhide\nColumn", Icon::HiddenColumn, "Show the selected column in the Data View and the field list again")
        } else {
            ("Hide\nColumn", Icon::HiddenColumn, "Hide the selected column from the Data View and the field list")
        };
        let tip = if has_column { tip } else { "Select a column in the Data View to hide or show it" };
        if power_pivot_button_enabled(ui, icon, label, has_column, tip, 54.0).clicked() {
            power_pivot_run_and_refresh(app, d, "dataModel.setColumnHidden", json!({"table": table, "column": column, "hidden": !hidden}));
        }
        power_pivot_disabled_big(ui, Icon::Delete, "Delete", "Deleting a model column is not supported.", 54.0);
        power_pivot_disabled_big(ui, Icon::Freeze, "Freeze", "Freezing columns is a worksheet command.", 54.0);
        power_pivot_disabled_big(ui, Icon::ColumnWidth, "Width", "Column width is a worksheet command.", 54.0);
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Calculations", |ui| {
        if power_pivot_button(ui, Icon::Function, "Insert\nFunction", "Open the Function Library").clicked() {
            let shown = d.values.get("showFunctions").and_then(Json::as_bool).unwrap_or(false);
            d.values.insert("showFunctions".into(), json!(!shown));
        }
        if power_pivot_button(ui, Icon::CalculationOptions, "Calculation\nOptions", "Choose Automatic or Manual calculation").clicked() {
            d.values.insert("overlay".into(), json!("calculationOptions"));
        }
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Relationships", |ui| {
        if power_pivot_button(ui, Icon::Relationship, "Create\nRelationship", "Relate two tables on matching columns").clicked() {
            power_pivot_open_relationship_dialog(d);
        }
        if power_pivot_button(ui, Icon::Relationship, "Manage\nRelationships", "List, create and delete model relationships").clicked() {
            d.values.insert("overlay".into(), json!("manageRelationships"));
            d.values.insert("relIndex".into(), json!(-1));
        }
        let loaded = power_pivot_has_model(d);
        if power_pivot_small_enabled(ui, Icon::Validation, loaded, "Validate", "Check referential integrity and each relationship's cardinality")
            .clicked()
        {
            match app.session.run("dataModel.validate", json!({})) {
                Ok(report) => {
                    d.values.insert("validateReport".into(), report);
                    d.values.insert("error".into(), json!(""));
                }
                Err(e) => {
                    d.values.insert("error".into(), json!(crate::clean_error(&e)));
                    d.values.insert("validateReport".into(), Json::Null);
                }
            }
        }
        if let Some(report) = d.values.get("validateReport").filter(|report| !report.is_null()).cloned() {
            let findings = report.get("findings").and_then(Json::as_array).cloned().unwrap_or_default();
            let errors = findings.iter().filter(|finding| finding.get("severity").and_then(Json::as_str) == Some("error")).count();
            let warnings = findings.len().saturating_sub(errors);
            let first = findings
                .first()
                .and_then(|finding| finding.get("message"))
                .and_then(Json::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| "No integrity problems found.".into());
            ui.vertical(|ui| {
                ui.label(egui::RichText::new(format!("Validate: {errors} error(s), {warnings} warning(s)")).small().color(t.text));
                ui.label(egui::RichText::new(first).small().color(t.text_dim));
            });
        }
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Table Properties", |ui| {
        if power_pivot_button(ui, Icon::TableProperties, "Table\nProperties", "Show the selected table's columns, types and row count").clicked() {
            d.values.insert("overlay".into(), json!("tableProperties"));
        }
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Hierarchies", |ui| {
        power_pivot_disabled_big(
            ui,
            Icon::Hierarchy,
            "Create\nHierarchy",
            "The model has no hierarchy metadata: a hierarchy needs named levels the engine does not store.",
            76.0,
        );
        power_pivot_disabled_big(ui, Icon::Hierarchy, "Manage\nHierarchies", "The model has no hierarchy metadata to list or edit.", 76.0);
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Mark as Date Table", |ui| {
        let table = power_pivot_current_table(d);
        let column = d.values.get("column").and_then(Json::as_str).unwrap_or("").to_string();
        let has_column = !table.is_empty() && !column.is_empty() && d.values.get("columnIndex").and_then(Json::as_i64).unwrap_or(-1) >= 0;
        let is_date = has_column && power_pivot_is_date_type(&power_pivot_selected_column_type(d));
        let tip = if is_date {
            "Mark the selected date column as this table's date table"
        } else {
            "Select a DateTime column to mark as this table's date table"
        };
        if power_pivot_button_enabled(ui, Icon::MarkAsDateTable, "Mark as\nDate Table", is_date, tip, 80.0).clicked() {
            power_pivot_run_and_refresh(app, d, "dataModel.markDateTable", json!({"table": table, "column": column}));
        }
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Date Table", |ui| {
        let table = power_pivot_current_table(d);
        match power_pivot_marked_date_column(d, &table) {
            Some(column) => {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new(format!("Date column: {column}")).small().color(t.text));
                    if power_pivot_small(ui, Icon::DateTable, "Unmark", "Remove the date-table mark from this table").clicked() {
                        power_pivot_run_and_refresh(app, d, "dataModel.unmarkDateTable", json!({"table": table}));
                    }
                });
            }
            None => {
                power_pivot_disabled_big(
                    ui,
                    Icon::DateTable,
                    "Date\nTable",
                    "This table has no date column; mark one with Mark as Date Table.",
                    64.0,
                );
            }
        }
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Edit", |ui| {
        power_pivot_disabled_small(ui, Icon::Undo, "Undo", "Model edits are applied immediately and are not undoable.");
        power_pivot_disabled_small(ui, Icon::Redo, "Redo", "Model edits are applied immediately and are not undoable.");
    });
}

/// Advanced: Perspectives, Show Implicit Measures, Summarize By and Reporting Properties.
fn power_pivot_advanced_ribbon(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens) {
    power_pivot_group(ui, t, "Perspectives", |ui| {
        power_pivot_disabled_big(
            ui,
            Icon::Perspectives,
            "Perspectives",
            "The model engine has no perspective metadata, so nothing would be scoped.",
            84.0,
        );
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Show Implicit Measures", |ui| {
        let shown = d.values.get("showImplicit").and_then(Json::as_bool).unwrap_or(false);
        let toggled = ui
            .add_enabled_ui(power_pivot_has_model(d), |ui| {
                power_pivot_toggle(
                    ui,
                    t,
                    Icon::ImplicitMeasures,
                    "Show\nImplicit\nMeasures",
                    shown,
                    "Show a measure for each column's default summarization",
                )
            })
            .inner;
        if toggled.clicked() {
            power_pivot_run(app, d, "dataModel.setShowImplicitMeasures", json!({"show": !shown}));
        }
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Summarize By", |ui| {
        let table = power_pivot_current_table(d);
        let column = d.values.get("column").and_then(Json::as_str).unwrap_or("").to_string();
        let has_column = !table.is_empty() && !column.is_empty() && d.values.get("columnIndex").and_then(Json::as_i64).unwrap_or(-1) >= 0;
        let current = power_pivot_column_summarize(d, &table, &column);
        ui.add_enabled_ui(has_column, |ui| {
            ui.menu_button(egui::RichText::new(current.clone().unwrap_or_else(|| "Default".into())).small(), |ui| {
                for option in POWER_PIVOT_SUMMARIES {
                    if ui.button(option).clicked() {
                        power_pivot_run(app, d, "dataModel.setSummarizeBy", json!({"table": table, "column": column, "summarize_by": option}));
                    }
                }
            });
        });
    });
    power_pivot_separator(ui, t);
    power_pivot_group(ui, t, "Reporting Properties", |ui| {
        power_pivot_disabled_big(ui, Icon::TableDetail, "Table Detail", "There is no row-identifier/default-label metadata to configure.", 76.0);
        power_pivot_disabled_big(
            ui,
            Icon::TableBehavior,
            "Table\nBehavior",
            "There is no table-behavior (row identifier) metadata to configure.",
            76.0,
        );
        power_pivot_disabled_big(
            ui,
            Icon::ImageUrl,
            "Image URL",
            "The model has no reporting-properties metadata and the grid draws no images.",
            76.0,
        );
    });
}

/// File tab: Excel's model-window backstage, with the model path moved out of the data canvas.
fn power_pivot_file_menu(_app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens, open: &mut bool) {
    egui::Frame::NONE.fill(t.ribbon).stroke(Stroke::new(1.0, t.ribbon_border)).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(250.0);
                if ui.add(egui::Button::new(tr(ui, "Open Model…")).min_size(vec2(230.0, 26.0))).clicked() {
                    d.model_inbox = None;
                    d.values.insert("overlay".into(), json!("openModel"));
                    d.values.insert("error".into(), json!(""));
                }
                if ui.add(egui::Button::new(tr(ui, "Existing Connections")).min_size(vec2(230.0, 26.0))).clicked() {
                    d.model_inbox = None;
                    d.values.insert("overlay".into(), json!("existingConnections"));
                    d.values.insert("error".into(), json!(""));
                }
                ui.separator();
                if ui.add(egui::Button::new(tr(ui, "Switch to Advanced Mode")).min_size(vec2(230.0, 26.0))).clicked() {
                    d.values.insert("tab".into(), json!("Advanced"));
                    d.tab = "Advanced".into();
                }
                ui.separator();
                if ui.add(egui::Button::new(tr(ui, "Close")).min_size(vec2(230.0, 26.0))).clicked() {
                    *open = false;
                }
                if ui.add(egui::Button::new(tr(ui, "Exit")).min_size(vec2(230.0, 26.0))).clicked() {
                    *open = false;
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                let model = d.values.get("model").cloned().unwrap_or(Json::Null);
                let loaded = model.get("loaded").and_then(Json::as_bool).unwrap_or(false);
                let tables = model.get("tables").and_then(Json::as_array).map_or(0, Vec::len);
                let measures = model.get("measures").and_then(Json::as_array).map_or(0, Vec::len);
                let relationships = model.get("relationships").and_then(Json::as_array).map_or(0, Vec::len);
                ui.label(egui::RichText::new(tr(ui, "Data Model")).font(theme::ui_bold(14.0)).color(t.text));
                ui.add_space(2.0);
                let summary = if loaded {
                    format!(
                        "{} · {} · {}",
                        power_pivot_count(tables, tr(ui, "table"), tr(ui, "tables")),
                        power_pivot_count(measures, tr(ui, "measure"), tr(ui, "measures")),
                        power_pivot_count(relationships, tr(ui, "relationship"), tr(ui, "relationships"))
                    )
                } else {
                    "No model is loaded.".to_string()
                };
                ui.label(egui::RichText::new(summary).color(t.text_dim));
                ui.add_space(6.0);
                let path = d.values.get("path").and_then(Json::as_str).unwrap_or("");
                let picked = d.values.get("modelName").and_then(Json::as_str).unwrap_or("");
                let source = if !picked.is_empty() {
                    picked.to_string()
                } else if path.trim().is_empty() {
                    "(no model file chosen)".to_string()
                } else {
                    path.to_string()
                };
                ui.label(egui::RichText::new(tr(ui, "Model file")).small().color(t.text_dim));
                ui.monospace(source);
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(
                        "Open Model reads a JSON data model through dataModel.load. The model is session state: measure and relationship edits do not change the workbook.",
                    )
                    .small()
                    .color(t.text_dim),
                );
            });
        });
    });
    let error = d.values.get("error").and_then(Json::as_str).unwrap_or("").to_string();
    if !error.is_empty() {
        ui.label(egui::RichText::new(error).color(t.danger).small());
    }
}

/// Excel's Data View: the formula bar, the selected table's grid, then the Calculation Area.
fn power_pivot_data_view(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens) {
    power_pivot_formula(app, ui, d, t);
    ui.add_space(3.0);
    power_pivot_data_grid(app, ui, d, t);
    if d.values.get("calcArea").and_then(Json::as_bool).unwrap_or(true) {
        ui.add_space(4.0);
        power_pivot_calculations(app, ui, d, t);
    }
    let error = d.values.get("error").and_then(Json::as_str).unwrap_or("").to_string();
    if !error.is_empty() {
        ui.add_space(2.0);
        ui.label(egui::RichText::new(error).color(t.danger).small());
    }
}

/// Excel's Data View grid: a row-number gutter, column headers with sort/filter menus, the
/// green "Add Column" header, striped rows and both scroll directions. The rows come from
/// `dataModel.view`, so hidden columns, filters and the sort are the engine's view state, and the
/// grid only paints them. At most 200 rows display.
fn power_pivot_data_grid(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens) {
    const MAX_ROWS: usize = 200;
    // Borrow the view and its cell text for this frame instead of cloning the whole grid JSON
    // (rows, text_rows and up to 5,000 row entries) on every repaint; events are collected below
    // and applied after the borrow ends.
    let empty = Json::Null;
    let data = d.values.get("tableData").unwrap_or(&empty);
    let table = data.get("table").and_then(Json::as_str).unwrap_or("").to_string();
    let columns: Vec<&str> =
        data.get("columns").and_then(Json::as_array).map(|columns| columns.iter().filter_map(Json::as_str).collect()).unwrap_or_default();
    let texts: &[Json] = data.get("text_rows").and_then(Json::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let row_numbers: &[Json] = data.get("row_numbers").and_then(Json::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let column_indexes: &[Json] = data.get("column_indexes").and_then(Json::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let filters: &[Json] = data.get("filters").and_then(Json::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let sort = data.get("sort").unwrap_or(&empty);
    // The selected column is the model's name, so hiding another column never moves the
    // highlight: `columns` here are the displayed ones, while `columnIndex` is a model index.
    let selected_name = d.values.get("column").and_then(Json::as_str).unwrap_or("");
    let selected = columns.iter().position(|column| *column == selected_name);
    let filter_for = |column: usize| -> Option<Vec<String>> {
        filters.iter().find(|filter| filter.get("column").and_then(Json::as_str) == columns.get(column).copied()).and_then(|filter| {
            filter.get("values").and_then(Json::as_array).map(|values| values.iter().filter_map(Json::as_str).map(str::to_string).collect())
        })
    };
    let sort_column = sort.get("column").and_then(Json::as_str).unwrap_or("");
    let sort_descending = sort.get("descending").and_then(Json::as_bool).unwrap_or(false);
    let find_row = d.values.get("findRow").and_then(Json::as_i64).unwrap_or(-1);
    let find_column = d.values.get("findColumnIndex").and_then(Json::as_i64).unwrap_or(-1);
    let find_scroll = d.values.get("findScroll").and_then(Json::as_bool).unwrap_or(false);
    let mut select_column = None;
    let mut apply_filter: Option<(String, Vec<String>)> = None;
    let mut apply_sort: Option<(String, bool)> = None;
    let mut add_column = false;
    let mut scrolled = false;
    egui::Frame::NONE.fill(t.grid_bg).stroke(Stroke::new(1.0, t.ribbon_border)).corner_radius(2.0).inner_margin(0).show(ui, |ui| {
        ui.set_min_height(260.0);
        ui.set_min_width(ui.available_width());
        if columns.is_empty() {
            ui.add_space(10.0);
            ui.label(egui::RichText::new(tr(ui, "Load a model and choose a table tab to see its rows.")).italics().color(t.cell_text));
            return;
        }
        egui::ScrollArea::both().id_salt("pp_data_grid").max_height(300.0).auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("pp_data_grid_rows").striped(true).spacing(vec2(0.0, 0.0)).show(ui, |ui| {
                egui::Frame::NONE.fill(t.header_bg).inner_margin(egui::Margin::symmetric(5, 2)).show(ui, |ui| {
                    ui.add_sized([30.0, 18.0], egui::Label::new(""));
                });
                for (index, name) in columns.iter().copied().enumerate() {
                    let active = selected == Some(index);
                    let filtered = filter_for(index).is_some();
                    egui::Frame::NONE.fill(t.header_bg).inner_margin(egui::Margin::symmetric(4, 2)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let text =
                                egui::RichText::new(name).font(theme::ui_bold(12.0)).color(if active { t.header_sel_text } else { t.header_text });
                            let response = ui.add(egui::Button::selectable(active, text).frame(false));
                            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, name));
                            if active {
                                let line = Rect::from_min_max(
                                    pos2(response.rect.left(), response.rect.bottom() - 1.5),
                                    pos2(response.rect.right(), response.rect.bottom()),
                                );
                                ui.painter().rect_filled(line, 0.0, t.accent);
                            }
                            if response.clicked() {
                                select_column = Some(index);
                            }
                            let sorted = sort_column == name;
                            let arrow = if filtered {
                                "▼"
                            } else if sorted {
                                if sort_descending { "↓" } else { "↑" }
                            } else {
                                "▾"
                            };
                            let mut menu_opened = false;
                            ui.push_id(("pp_filter", index), |ui| {
                                menu_opened = ui
                                    .menu_button(arrow, |ui| {
                                        ui.set_min_width(170.0);
                                        if ui.button(tr(ui, "Sort A to Z")).clicked() {
                                            apply_sort = Some((name.to_string(), false));
                                        }
                                        if ui.button(tr(ui, "Sort Z to A")).clicked() {
                                            apply_sort = Some((name.to_string(), true));
                                        }
                                        ui.separator();
                                        if ui.button(tr(ui, "All")).clicked() {
                                            apply_filter = Some((name.to_string(), Vec::new()));
                                        }
                                        if ui.button(tr(ui, "Clear Filter")).clicked() {
                                            apply_filter = Some((name.to_string(), Vec::new()));
                                        }
                                        ui.separator();
                                        let current = filter_for(index);
                                        let menu_values: Vec<String> = data
                                            .get("filter_values")
                                            .and_then(|values| values.get(name))
                                            .and_then(Json::as_array)
                                            .map(|values| values.iter().filter_map(Json::as_str).map(str::to_string).collect())
                                            .unwrap_or_else(|| power_pivot_distinct_values(texts, index));
                                        // Every candidate stays reachable, including values past
                                        // the first 50: scroll rather than discarding the rest.
                                        egui::ScrollArea::vertical().id_salt(("pp_filter_values", index)).max_height(220.0).show(ui, |ui| {
                                            ui.set_min_width(170.0);
                                            for value in menu_values {
                                                let chosen = current
                                                    .as_ref()
                                                    .is_some_and(|values| values.len() == 1 && values.first().is_some_and(|first| *first == value));
                                                if ui.selectable_label(chosen, &value).clicked() {
                                                    apply_filter = Some((name.to_string(), vec![value]));
                                                }
                                            }
                                        });
                                    })
                                    .response
                                    .clicked();
                            });
                            if menu_opened {
                                select_column = Some(index);
                            }
                        });
                    });
                }
                egui::Frame::NONE.fill(t.accent_soft).inner_margin(egui::Margin::symmetric(6, 2)).show(ui, |ui| {
                    ui.set_min_width(200.0);
                    let text = egui::RichText::new(tr(ui, "Add Column")).italics().color(t.accent);
                    if ui.add(egui::Button::new(text).frame(false)).on_hover_text(tr(ui, "Add a measure to this table")).clicked() {
                        add_column = true;
                    }
                });
                ui.end_row();
                for (position, row) in texts.iter().take(MAX_ROWS).enumerate() {
                    let number = row_numbers.get(position).and_then(Json::as_u64).unwrap_or(position as u64);
                    let highlighted = find_row >= 0 && number as i64 == find_row;
                    let gutter = egui::RichText::new(format!("{}", number + 1)).small().color(t.text_dim);
                    egui::Frame::NONE.fill(t.header_bg).inner_margin(egui::Margin::symmetric(5, 1)).show(ui, |ui| {
                        ui.add_sized([30.0, 18.0], egui::Label::new(gutter));
                    });
                    let mut matched_rect = None;
                    for (index, cell) in row.as_array().into_iter().flatten().enumerate() {
                        let text = cell.as_str().map(str::to_string).unwrap_or_else(|| json_scalar_text(cell));
                        let mark = highlighted
                            && find_column >= 0
                            && column_indexes.get(index).and_then(Json::as_u64).unwrap_or(index as u64) as i64 == find_column;
                        if mark {
                            let label = egui::Label::new(egui::RichText::new(text).color(t.text)).selectable(false);
                            let frame = egui::Frame::NONE.fill(t.accent_soft).inner_margin(egui::Margin::symmetric(2, 0)).show(ui, |ui| {
                                ui.add(label);
                            });
                            matched_rect = Some(frame.response.rect);
                        } else {
                            let label = egui::Label::new(egui::RichText::new(text).color(t.cell_text)).selectable(false);
                            ui.add(label);
                        }
                    }
                    ui.label("");
                    ui.end_row();
                    if highlighted && find_scroll && !scrolled {
                        // Scroll to the matched cell itself (both axes), not the whole grid painted
                        // so far; when no cell is marked (findColumnIndex -1) the attempt is done.
                        if let Some(rect) = matched_rect {
                            ui.scroll_to_rect(rect, Some(egui::Align::Center));
                        }
                        scrolled = true;
                    }
                }
            });
            ui.add_space(2.0);
            let visible = data.get("visible_rows").and_then(Json::as_u64).unwrap_or(texts.len() as u64) as usize;
            if visible > MAX_ROWS {
                ui.label(egui::RichText::new(format!("Showing the first {MAX_ROWS} of {visible} rows.")).small().color(t.cell_text));
            } else if visible < data.get("total_rows").and_then(Json::as_u64).unwrap_or(visible as u64) as usize {
                ui.label(egui::RichText::new(format!("Showing {visible} filtered rows.")).small().color(t.cell_text));
            }
        });
    });
    if let Some(index) = select_column {
        let name = columns.get(index).copied().unwrap_or("").to_string();
        // `columns` are the displayed columns, so translate the clicked position back to the model
        // index `columnIndex` means everywhere else in the window.
        let model_index = column_indexes.get(index).and_then(Json::as_u64).unwrap_or(index as u64);
        let implicit_name = d.values.get("implicitMeasure").and_then(Json::as_str).unwrap_or("").to_string();
        let formula = d.values.get("formula").and_then(Json::as_str).unwrap_or("").to_string();
        let generated = !implicit_name.is_empty() && formula.eq_ignore_ascii_case(&power_pivot_measure_ref(&implicit_name));
        d.values.insert("columnIndex".into(), json!(model_index));
        d.values.insert("column".into(), json!(name));
        d.values.insert("measureIndex".into(), json!(-1));
        if generated {
            d.values.insert("formula".into(), json!(""));
            d.values.insert("resultKind".into(), json!(""));
            d.values.insert("resultText".into(), json!(""));
            d.result = None;
        }
        d.values.insert("implicitMeasure".into(), json!(""));
        d.values.insert("implicitTable".into(), json!(""));
        d.values.insert("implicitColumn".into(), json!(""));
        d.values.insert("formatInput".into(), json!(""));
        d.values.insert("error".into(), json!(""));
    }
    if scrolled {
        d.values.insert("findScroll".into(), json!(false));
    }
    if let Some((column, values)) = apply_filter {
        power_pivot_run_and_refresh(app, d, "dataModel.setFilter", json!({"table": table, "column": column, "values": values}));
    }
    if let Some((column, descending)) = apply_sort {
        power_pivot_run_and_refresh(app, d, "dataModel.sortTable", json!({"table": table, "column": column, "descending": descending}));
    }
    if add_column {
        power_pivot_open_measure_dialog(d, "Add");
    }
}

/// Distinct values in one displayed column, for the header filter menu.
fn power_pivot_distinct_values(texts: &[Json], column: usize) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    for row in texts {
        if let Some(cell) = row.get(column) {
            seen.insert(cell.as_str().map(str::to_string).unwrap_or_else(|| json_scalar_text(cell)));
        }
    }
    seen.into_iter().collect()
}

/// Excel's Calculation Area: measures as a Name / Formula / Format grid, with Add, Update and
/// Delete wired to `dataModel.addMeasure`, `dataModel.updateMeasure` and
/// `dataModel.deleteMeasure`.
fn power_pivot_calculations(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens) {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let measures = model.get("measures").and_then(Json::as_array).cloned().unwrap_or_default();
    let show_implicit = d.values.get("showImplicit").and_then(Json::as_bool).unwrap_or(false);
    let implicit: Vec<Json> =
        if show_implicit { model.get("implicit_measures").and_then(Json::as_array).cloned().unwrap_or_default() } else { Vec::new() };
    let selected = d.values.get("measureIndex").and_then(Json::as_i64).unwrap_or(-1);
    let selected_implicit = d.values.get("implicitMeasure").and_then(Json::as_str).unwrap_or("").to_string();
    let selected_implicit_table = d.values.get("implicitTable").and_then(Json::as_str).unwrap_or("").to_string();
    let selected_implicit_column = d.values.get("implicitColumn").and_then(Json::as_str).unwrap_or("").to_string();
    let mut select = None;
    let mut select_implicit = None;
    let mut add = false;
    let mut update = false;
    let mut delete = false;
    let count = measures.len() + implicit.len();
    egui::Frame::NONE.fill(t.ribbon).stroke(Stroke::new(1.0, t.ribbon_border)).corner_radius(3.0).inner_margin(6).show(ui, |ui| {
        ui.set_min_height(72.0);
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(tr(ui, "Calculation Area")).strong().color(t.text));
            ui.label(egui::RichText::new(power_pivot_count(count, tr(ui, "measure"), tr(ui, "measures"))).small().color(t.text_dim));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if accent_button(ui, "Add Measure").clicked() {
                    add = true;
                }
                let has_selection = selected >= 0 && (selected as usize) < measures.len();
                if ui.add_enabled(has_selection, egui::Button::new(tr(ui, "Update"))).clicked() {
                    update = true;
                }
                if ui.add_enabled(has_selection, egui::Button::new(tr(ui, "Delete"))).clicked() {
                    delete = true;
                }
            });
        });
        ui.add_space(2.0);
        if measures.is_empty() && implicit.is_empty() {
            ui.label(egui::RichText::new(tr(ui, "No measures in this model. Add Measure starts one.")).italics().color(t.text_dim));
            return;
        }
        egui::ScrollArea::vertical().id_salt("pp_calculations").max_height(108.0).auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("pp_calculations_grid").striped(true).spacing(vec2(14.0, 3.0)).show(ui, |ui| {
                for heading in ["Name", "Formula", "Format"] {
                    egui::Frame::NONE.fill(t.header_bg).inner_margin(egui::Margin::symmetric(5, 2)).show(ui, |ui| {
                        ui.label(egui::RichText::new(tr(ui, heading)).font(theme::ui_bold(12.0)).color(t.header_text));
                    });
                }
                ui.end_row();
                for (index, measure) in measures.iter().enumerate() {
                    let name = measure.get("name").and_then(Json::as_str).unwrap_or("");
                    let formula = measure.get("formula").and_then(Json::as_str).unwrap_or("");
                    let format = measure.get("format").and_then(Json::as_str).unwrap_or("");
                    let chosen = selected == index as i64;
                    if ui.add(egui::Button::selectable(chosen, egui::RichText::new(name))).clicked() {
                        select = Some(index);
                    }
                    ui.label(egui::RichText::new(formula).color(t.text));
                    ui.label(egui::RichText::new(if format.is_empty() { "General" } else { format }).color(t.text_dim));
                    ui.end_row();
                }
                for measure in &implicit {
                    let name = measure.get("name").and_then(Json::as_str).unwrap_or("");
                    let table = measure.get("table").and_then(Json::as_str).unwrap_or("");
                    let column = measure.get("column").and_then(Json::as_str).unwrap_or("");
                    let formula = measure.get("formula").and_then(Json::as_str).unwrap_or("");
                    let chosen = !selected_implicit.is_empty()
                        && selected_implicit.eq_ignore_ascii_case(name)
                        && selected_implicit_table.eq_ignore_ascii_case(table)
                        && selected_implicit_column.eq_ignore_ascii_case(column);
                    let label = format!("{table} · {name}");
                    let text = egui::RichText::new(label).italics().color(if chosen { t.text } else { t.text_dim });
                    if ui.add(egui::Button::selectable(chosen, text)).on_hover_text(tr(ui, "Implicit measure: derived from the column")).clicked() {
                        select_implicit = Some((name.to_string(), table.to_string(), column.to_string()));
                    }
                    ui.label(egui::RichText::new(formula).italics().color(t.text_dim));
                    ui.label(egui::RichText::new(tr(ui, "General")).small().color(t.text_dim));
                    ui.end_row();
                }
            });
        });
    });
    if let Some(index) = select
        && let Some(measure) = measures.get(index)
    {
        let name = measure.get("name").and_then(Json::as_str).unwrap_or("");
        let format = measure.get("format").and_then(Json::as_str).unwrap_or("").to_string();
        d.values.insert("measureIndex".into(), json!(index));
        d.values.insert("implicitMeasure".into(), json!(""));
        d.values.insert("implicitTable".into(), json!(""));
        d.values.insert("implicitColumn".into(), json!(""));
        d.values.insert("formatInput".into(), json!(format));
        d.values.insert("formula".into(), json!(power_pivot_measure_ref(name)));
        d.values.insert("column".into(), json!(""));
        d.values.insert("columnIndex".into(), json!(-1));
        d.values.insert("resultKind".into(), json!(""));
        d.values.insert("resultText".into(), json!(""));
        d.values.insert("error".into(), json!(""));
    }
    if let Some((name, table, column)) = select_implicit {
        d.values.insert("measureIndex".into(), json!(-1));
        d.values.insert("implicitMeasure".into(), json!(name));
        d.values.insert("implicitTable".into(), json!(table));
        d.values.insert("implicitColumn".into(), json!(column));
        d.values.insert("formatInput".into(), json!(""));
        d.values.insert("formula".into(), json!(power_pivot_measure_ref(&name)));
        d.values.insert("column".into(), json!(""));
        d.values.insert("columnIndex".into(), json!(-1));
        d.values.insert("resultKind".into(), json!(""));
        d.values.insert("resultText".into(), json!(""));
        d.values.insert("error".into(), json!(""));
    }
    if add {
        power_pivot_open_measure_dialog(d, "Add");
    }
    if update {
        if selected >= 0 && (selected as usize) < measures.len() {
            power_pivot_open_measure_dialog(d, "Update");
        } else {
            d.values.insert("error".into(), json!("Select a measure in the Calculation Area first."));
        }
    }
    if delete && selected >= 0 && (selected as usize) < measures.len() {
        let name = measures[selected as usize].get("name").and_then(Json::as_str).unwrap_or("").to_string();
        // The engine deletes from the current session model, which automation may have replaced
        // while this window still showed the older one: send the revision this list came from.
        let mut params = json!({"name": name});
        if let Some(revision) = model.get("revision").and_then(Json::as_u64) {
            params["revision"] = json!(revision);
        }
        match app.run("dataModel.deleteMeasure", params) {
            Ok(status) => {
                d.values.insert("model".into(), status);
                d.values.insert("error".into(), json!(""));
                d.values.insert("formula".into(), json!(""));
                d.values.insert("measureIndex".into(), json!(-1));
                d.values.insert("formatInput".into(), json!(""));
                d.values.insert("resultKind".into(), json!(""));
                d.values.insert("resultText".into(), json!(""));
                d.result = None;
            }
            Err(e) => {
                d.values.insert("error".into(), json!(crate::clean_error(&e)));
            }
        }
    }
}

/// The table tabs and the bottom-right Data View / Diagram View control, as Excel has both.
fn power_pivot_footer(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens) {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let tables = model.get("tables").and_then(Json::as_array).cloned().unwrap_or_default();
    let selected = d.values.get("tableIndex").and_then(Json::as_u64).unwrap_or(0) as usize;
    let view = d.values.get("view").and_then(Json::as_str).unwrap_or("Data").to_string();
    let mut choose = None;
    egui::Frame::NONE.fill(t.tab_bar).stroke(Stroke::new(1.0, t.ribbon_border)).inner_margin(egui::Margin::symmetric(6, 2)).show(ui, |ui| {
        ui.horizontal(|ui| {
            if tables.is_empty() {
                ui.label(egui::RichText::new(tr(ui, "No table tabs")).small().color(t.text_dim));
            }
            let tabs_width = (ui.available_width() - 200.0).max(100.0);
            ui.allocate_ui_with_layout(vec2(tabs_width, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                egui::ScrollArea::horizontal().id_salt("pp_table_tabs").auto_shrink([false, true]).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (index, table) in tables.iter().enumerate() {
                            let name = table.get("name").and_then(Json::as_str).unwrap_or("Table");
                            if ui.add(egui::Button::selectable(index == selected, egui::RichText::new(name).font(theme::ui_font(12.0)))).clicked() {
                                choose = Some(index);
                            }
                        }
                    });
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::selectable(view == "Diagram", egui::RichText::new(tr(ui, "Diagram View")).small())).clicked() {
                    d.values.insert("view".into(), json!("Diagram"));
                }
                if ui.add(egui::Button::selectable(view == "Data", egui::RichText::new(tr(ui, "Data View")).small())).clicked() {
                    d.values.insert("view".into(), json!("Data"));
                }
            });
        });
    });
    if let Some(index) = choose {
        power_pivot_select_table(app, d, index, None);
    }
}

/// Applies an arrival deferred by the model dialog once the parent window is known to stay open.
pub(super) fn apply_pending_model_load(app: &mut SheetApp, d: &mut Dialog) {
    if d.values.remove("pendingModelLoad").and_then(|value| value.as_bool()).unwrap_or(false) {
        power_pivot_load(app, d);
        if d.values.get("error").and_then(Json::as_str).unwrap_or("").is_empty() {
            d.values.insert("overlay".into(), json!(""));
            d.model_inbox = None;
            d.values.remove("modelPickRevision");
        }
    }
}

/// Discards an arrival when the parent dialog closed in the same pass.
pub(super) fn discard_pending_model_load(d: &mut Dialog) {
    d.values.remove("pendingModelLoad");
    d.model_inbox = None;
    d.values.remove("modelPickRevision");
    d.values.remove("modelName");
    d.values.remove("modelJson");
}

/// Whether the model box holds pasted JSON rather than a file name.
///
/// A pasted document starts with `{` or `[`; a file name may too (`[model].json`, `{model}.json`),
/// so a name ending in the model's `.json` extension stays on the path route. A malformed pasted
/// document keeps the JSON route, so its parse error is the one reported.
fn model_box_is_json(text: &str) -> bool {
    let trimmed = text.trim();
    (trimmed.starts_with('{') || trimmed.starts_with('[')) && !trimmed.to_ascii_lowercase().ends_with(".json")
}

fn power_pivot_load(app: &mut SheetApp, d: &mut Dialog) {
    // A browser picker hands back the file's bytes as JSON text; native hosts pass a filesystem
    // path. Pasted JSON is accepted too, so a browser without a picker still works.
    let picked_source = d.values.get("modelJson").and_then(Json::as_str).unwrap_or("");
    let picked = (!picked_source.trim().is_empty()).then(|| picked_source.to_string());
    let path = d.values.get("path").and_then(Json::as_str).unwrap_or("").to_string();
    let trimmed_path = path.trim();
    let params = if let Some(json) = picked {
        json!({"json": json})
    } else if trimmed_path.is_empty() {
        d.values.insert("error".into(), json!("Choose a model JSON file, enter its path, or paste the model JSON."));
        return;
    } else if !d.values.get("modelPickedPath").and_then(Json::as_bool).unwrap_or(false) && model_box_is_json(trimmed_path) {
        json!({"json": trimmed_path})
    } else {
        json!({"path": path})
    };
    match app.session.run("dataModel.load", params) {
        Ok(model) => {
            d.values.insert("model".into(), model);
            d.values.insert("error".into(), json!(""));
            d.values.remove("tableData");
            d.values.insert("tableIndex".into(), json!(0));
            d.values.insert("column".into(), json!(""));
            d.values.insert("columnIndex".into(), json!(0));
            d.values.insert("measureIndex".into(), json!(-1));
            d.values.insert("implicitMeasure".into(), json!(""));
            d.values.insert("implicitTable".into(), json!(""));
            d.values.insert("implicitColumn".into(), json!(""));
            d.values.insert("formatInput".into(), json!(""));
            d.values.insert("formula".into(), json!(""));
            d.values.insert("resultKind".into(), json!(""));
            d.values.insert("resultText".into(), json!(""));
            d.values.insert("findRow".into(), json!(-1));
            d.values.insert("findColumnIndex".into(), json!(-1));
            d.values.insert("findScroll".into(), json!(false));
            d.values.insert("findMatches".into(), json!([]));
            d.values.insert("findSearched".into(), json!(false));
            d.values.insert("validateReport".into(), Json::Null);
            d.values.insert("relIndex".into(), json!(-1));
            let view = d.values.get("model").and_then(|model| model.get("view")).cloned().unwrap_or(Json::Null);
            d.values.insert("showHidden".into(), view.get("show_hidden").cloned().unwrap_or(json!(false)));
            d.values.insert("showImplicit".into(), view.get("show_implicit_measures").cloned().unwrap_or(json!(false)));
            d.result = None;
            power_pivot_select_table(app, d, 0, None);
        }
        Err(e) => {
            d.values.insert("error".into(), json!(crate::clean_error(&e)));
            d.result = None;
        }
    }
}

/// Reconciles the selected table against a returned status by its name before fetching rows.
/// An index alone can point at a different table after automation replaces the model.
fn power_pivot_reconcile_table(old: &Json, new: &Json, d: &mut Dialog) -> usize {
    let previous = d.values.get("tableIndex").and_then(Json::as_u64).unwrap_or(0) as usize;
    let old_name =
        old.get("tables").and_then(Json::as_array).and_then(|tables| tables.get(previous)).and_then(|table| table.get("name")).and_then(Json::as_str);
    let tables = new.get("tables").and_then(Json::as_array).cloned().unwrap_or_default();
    let index = old_name
        .and_then(|name| {
            tables.iter().position(|table| table.get("name").and_then(Json::as_str).is_some_and(|candidate| candidate.eq_ignore_ascii_case(name)))
        })
        .unwrap_or_else(|| previous.min(tables.len().saturating_sub(1)));
    d.values.insert("tableIndex".into(), json!(index));
    index
}

/// Keeps the selected measure's identity across a status refresh. An index alone can silently
/// select a different measure after another command edits the model behind this window.
fn power_pivot_reconcile_measure(old: &Json, new: &Json, d: &mut Dialog) {
    let selected = d.values.get("measureIndex").and_then(Json::as_i64).unwrap_or(-1);
    if selected < 0 {
        return;
    }
    let name = old
        .get("measures")
        .and_then(Json::as_array)
        .and_then(|measures| measures.get(selected as usize))
        .and_then(|measure| measure.get("name"))
        .and_then(Json::as_str)
        .map(str::to_string);
    let measures = new.get("measures").and_then(Json::as_array);
    let index = name.as_deref().and_then(|name| {
        measures.and_then(|measures| {
            measures.iter().position(|m| m.get("name").and_then(Json::as_str).is_some_and(|candidate| candidate.eq_ignore_ascii_case(name)))
        })
    });
    if let Some(index) = index {
        let new_format =
            measures.and_then(|measures| measures.get(index)).and_then(|measure| measure.get("format")).and_then(Json::as_str).unwrap_or("");
        let old_row = old.get("measures").and_then(Json::as_array).and_then(|measures| measures.get(selected as usize));
        let new_row = measures.and_then(|measures| measures.get(index));
        let same_revision = old.get("revision").and_then(Json::as_u64) == new.get("revision").and_then(Json::as_u64);
        // The engine matches measure names ignoring ASCII case, so a case-only rename is the same
        // measure: keep its format input rather than treating it as a deletion plus an add.
        let same_name = old_row
            .and_then(|row| row.get("name"))
            .and_then(Json::as_str)
            .zip(new_row.and_then(|row| row.get("name")).and_then(Json::as_str))
            .is_some_and(|(old_name, new_name)| old_name.eq_ignore_ascii_case(new_name));
        let same_measure = same_name && old_row.and_then(|row| row.get("format")).and_then(Json::as_str).unwrap_or("") == new_format;
        d.values.insert("measureIndex".into(), json!(index as i64));
        if !(same_revision && same_measure && selected as usize == index) {
            d.values.insert("formatInput".into(), json!(new_format));
        }
    } else {
        // The measure is gone: its selection and format go, but a formula the person typed
        // themselves stays.
        let removed = old
            .get("measures")
            .and_then(Json::as_array)
            .and_then(|measures| measures.get(selected as usize))
            .and_then(|measure| measure.get("name"))
            .and_then(Json::as_str)
            .unwrap_or("");
        let formula = d.values.get("formula").and_then(Json::as_str).unwrap_or("").to_string();
        let generated = !removed.is_empty() && formula.eq_ignore_ascii_case(&power_pivot_measure_ref(removed));
        d.values.insert("measureIndex".into(), json!(-1));
        if generated || formula.trim().is_empty() {
            d.values.insert("formula".into(), json!(""));
        }
        d.values.insert("formatInput".into(), json!(""));
        d.values.insert("resultKind".into(), json!(""));
        d.values.insert("resultText".into(), json!(""));
    }
}

/// Keeps the selected relationship's identity across a status refresh: an index alone can point at
/// a different relationship after automation deletes one earlier in the list.
fn power_pivot_reconcile_relationship(old: &Json, new: &Json, d: &mut Dialog) {
    let selected = d.values.get("relIndex").and_then(Json::as_i64).unwrap_or(-1);
    if selected < 0 {
        return;
    }
    let old_ends = old
        .get("relationships")
        .and_then(Json::as_array)
        .and_then(|relationships| relationships.get(selected as usize))
        .and_then(power_pivot_relationship_ends);
    let matches: Vec<usize> = old_ends
        .as_ref()
        .map(|ends| {
            new.get("relationships")
                .and_then(Json::as_array)
                .map(|relationships| {
                    relationships
                        .iter()
                        .enumerate()
                        .filter(|(_, relationship)| {
                            power_pivot_relationship_ends(relationship).is_some_and(|other| power_pivot_same_ends(ends, &other))
                        })
                        .map(|(index, _)| index)
                        .collect()
                })
                .unwrap_or_default()
        })
        .unwrap_or_default();
    // Endpoints alone cannot identify a row when import kept a Single and a Both relationship
    // between the same columns: clear the selection rather than silently moving it to the first.
    let new_index = if matches.len() == 1 { Some(matches[0]) } else { None };
    d.values.insert("relIndex".into(), json!(new_index.map_or(-1, |index| index as i64)));
}

/// The four endpoint names of a relationship in status JSON.
fn power_pivot_relationship_ends(relationship: &Json) -> Option<(String, String, String, String)> {
    Some((
        relationship.get("from_table")?.as_str()?.to_string(),
        relationship.get("from_column")?.as_str()?.to_string(),
        relationship.get("to_table")?.as_str()?.to_string(),
        relationship.get("to_column")?.as_str()?.to_string(),
    ))
}

/// Whether two relationships name the same endpoints, comparing names as the engine does.
fn power_pivot_same_ends(left: &(String, String, String, String), right: &(String, String, String, String)) -> bool {
    left.0.eq_ignore_ascii_case(&right.0)
        && left.1.eq_ignore_ascii_case(&right.1)
        && left.2.eq_ignore_ascii_case(&right.2)
        && left.3.eq_ignore_ascii_case(&right.3)
}

/// Clears an implicit-measure selection when the refreshed status no longer lists that entry, so
/// an explicit measure with the same caption cannot answer in its place.
fn power_pivot_reconcile_implicit(new: &Json, d: &mut Dialog) {
    let name = d.values.get("implicitMeasure").and_then(Json::as_str).unwrap_or("").to_string();
    if name.is_empty() {
        return;
    }
    let table = d.values.get("implicitTable").and_then(Json::as_str).unwrap_or("").to_string();
    let column = d.values.get("implicitColumn").and_then(Json::as_str).unwrap_or("").to_string();
    let shown = new.get("view").and_then(|view| view.get("show_implicit_measures")).and_then(Json::as_bool).unwrap_or(false);
    let listed = shown
        && new.get("implicit_measures").and_then(Json::as_array).is_some_and(|measures| {
            measures.iter().any(|measure| {
                measure.get("name").and_then(Json::as_str).is_some_and(|entry| entry.eq_ignore_ascii_case(&name))
                    && measure.get("table").and_then(Json::as_str).is_some_and(|entry| entry.eq_ignore_ascii_case(&table))
                    && measure.get("column").and_then(Json::as_str).is_some_and(|entry| entry.eq_ignore_ascii_case(&column))
            })
        });
    if !listed {
        // Clear only the formula selecting the implicit measure generated; a formula the user
        // typed already cleared the selector, so it is kept.
        if d.values.get("formula").and_then(Json::as_str).is_some_and(|formula| formula.eq_ignore_ascii_case(&power_pivot_measure_ref(&name))) {
            d.values.insert("formula".into(), json!(""));
        }
        d.values.insert("implicitMeasure".into(), json!(""));
        d.values.insert("implicitTable".into(), json!(""));
        d.values.insert("implicitColumn".into(), json!(""));
        d.values.insert("resultKind".into(), json!(""));
        d.values.insert("resultText".into(), json!(""));
        d.result = None;
    }
}

fn power_pivot_refresh(app: &mut SheetApp, d: &mut Dialog) {
    match app.session.run("dataModel.status", json!({})) {
        Ok(model) => {
            let previous = d.values.get("model").cloned().unwrap_or(Json::Null);
            if previous.get("revision").and_then(Json::as_u64) != model.get("revision").and_then(Json::as_u64) {
                d.values.insert("findRow".into(), json!(-1));
                d.values.insert("findColumnIndex".into(), json!(-1));
                d.values.insert("findScroll".into(), json!(false));
                // A different model revision invalidates any displayed evaluation.
                d.values.insert("resultKind".into(), json!(""));
                d.values.insert("resultText".into(), json!(""));
                d.result = None;
            }
            d.values.insert("model".into(), model.clone());
            d.values.insert("error".into(), json!(""));
            let view = model.get("view").cloned().unwrap_or(Json::Null);
            d.values.insert("showHidden".into(), view.get("show_hidden").cloned().unwrap_or(json!(false)));
            d.values.insert("showImplicit".into(), view.get("show_implicit_measures").cloned().unwrap_or(json!(false)));
            power_pivot_reconcile_measure(&previous, &model, d);
            power_pivot_reconcile_relationship(&previous, &model, d);
            power_pivot_reconcile_implicit(&model, d);
            let index = power_pivot_reconcile_table(&previous, &model, d);
            power_pivot_select_table(app, d, index, None);
        }
        Err(e) => {
            d.values.insert("error".into(), json!(crate::clean_error(&e)));
        }
    }
}

/// Keeps the current column only when the view actually displays it. Hidden columns belong to the
/// model's list but never to the grid, so a selected one must fall back to the first shown column.
fn power_pivot_visible_column(view: &Json, current: &str) -> Option<(String, i64)> {
    let displayed: Vec<&str> =
        view.get("columns").and_then(Json::as_array).map(|columns| columns.iter().filter_map(Json::as_str).collect()).unwrap_or_default();
    if displayed.is_empty() {
        return Some((String::new(), -1));
    }
    if displayed.contains(&current) {
        return None;
    }
    let first = displayed.first()?;
    let index = view.get("column_indexes").and_then(Json::as_array).and_then(|indexes| indexes.first()).and_then(Json::as_u64).unwrap_or(0) as i64;
    Some(((*first).to_string(), index))
}

/// Whether the paged view returned the model row the user picked in Find.
fn power_pivot_view_shows_row(view: &Json, row: u64) -> bool {
    view.get("row_numbers").and_then(Json::as_array).is_some_and(|numbers| numbers.iter().any(|number| number.as_u64() == Some(row)))
}

/// Resolves the measure a submitted draft acts on and initializes the ribbon's format field from
/// the returned status. An Update keeps the identity captured when its dialog opened.
fn power_pivot_submitted_measure(status: &Json, update: bool, target: &str, draft_name: &str) -> (String, String) {
    let name = if update && draft_name != target && !draft_name.trim().is_empty() {
        draft_name.to_string()
    } else if update {
        target.to_string()
    } else if draft_name.trim().is_empty() {
        draft_name.trim().to_string()
    } else {
        draft_name.to_string()
    };
    let measures = status.get("measures").and_then(Json::as_array);
    let index = measures.and_then(|measures| measures.iter().position(|measure| measure.get("name").and_then(Json::as_str) == Some(name.as_str())));
    let format = index
        .and_then(|index| measures.and_then(|measures| measures.get(index)))
        .and_then(|measure| measure.get("format").and_then(Json::as_str))
        .unwrap_or_default()
        .to_string();
    (name, format)
}

/// Selects a Data View table tab and fetches its rows as a table expression (`Table` + `table`).
fn power_pivot_select_table(app: &mut SheetApp, d: &mut Dialog, index: usize, anchor_row: Option<u64>) {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let tables = model.get("tables").and_then(Json::as_array).cloned().unwrap_or_default();
    let Some(table) = tables.get(index) else {
        d.values.remove("tableData");
        return;
    };
    let Some(name) = table.get("name").and_then(Json::as_str).map(str::to_string) else {
        d.values.remove("tableData");
        return;
    };
    let previous = d.values.get("tableIndex").and_then(Json::as_u64).unwrap_or(0) as usize;
    let changed = previous != index;
    d.values.insert("tableIndex".into(), json!(index));
    if changed {
        d.values.insert("formula".into(), json!(""));
        d.values.insert("measureIndex".into(), json!(-1));
        d.values.insert("implicitMeasure".into(), json!(""));
        d.values.insert("implicitTable".into(), json!(""));
        d.values.insert("implicitColumn".into(), json!(""));
        d.values.insert("resultKind".into(), json!(""));
        d.values.insert("resultText".into(), json!(""));
        d.values.insert("findRow".into(), json!(-1));
        d.values.insert("findColumnIndex".into(), json!(-1));
        d.values.insert("findScroll".into(), json!(false));
        d.result = None;
    }
    let columns: Vec<String> = table
        .get("columns")
        .and_then(Json::as_array)
        .map(|columns| columns.iter().filter_map(|column| column.get("name")).filter_map(Json::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let current = d.values.get("column").and_then(Json::as_str).unwrap_or("").to_string();
    // A measure-only or implicit-measure selection owns no column: re-reading the rows (for a
    // status refresh) must not turn it into the first column selection.
    let measure_selected = d.values.get("measureIndex").and_then(Json::as_i64).unwrap_or(-1) >= 0
        || d.values.get("implicitMeasure").and_then(Json::as_str).is_some_and(|name| !name.is_empty());
    if !measure_selected {
        let position = if changed { None } else { columns.iter().position(|column| column == &current) };
        let column_index = position.unwrap_or(0).min(columns.len().saturating_sub(1));
        d.values.insert("columnIndex".into(), json!(column_index));
        d.values.insert("column".into(), json!(columns.get(column_index).cloned().unwrap_or_default()));
    }
    // The grid is the Data View's own query: hidden columns, filters and the sort all apply, while
    // the model itself stays untouched.
    let show_hidden = d.values.get("showHidden").and_then(Json::as_bool).unwrap_or(false);
    let mut params = json!({"table": name, "show_hidden": show_hidden});
    // The paging anchor is a view parameter only: the Find highlight is committed once the
    // navigation has resolved its column, so a failed navigation never combines two hits.
    let anchor = anchor_row.or_else(|| d.values.get("findRow").and_then(Json::as_i64).filter(|row| *row >= 0).map(|row| row as u64));
    if let Some(row) = anchor {
        params["row"] = json!(row);
    }
    match app.session.run("dataModel.view", params) {
        Ok(data) => {
            let assigned = d.values.get("column").and_then(Json::as_str).unwrap_or("").to_string();
            if !measure_selected && let Some((column, column_index)) = power_pivot_visible_column(&data, &assigned) {
                d.values.insert("column".into(), json!(column));
                d.values.insert("columnIndex".into(), json!(column_index));
            }
            d.values.insert("tableData".into(), data);
            d.values.insert("error".into(), json!(""));
        }
        Err(e) => {
            d.values.remove("tableData");
            d.values.insert("error".into(), json!(crate::clean_error(&e)));
        }
    }
}

/// Runs `dataModel.evaluate` for the formula bar. A bare `[Name]` evaluates that measure, which is
/// how the name box and the Calculation Area hand a measure to the bar.
fn power_pivot_evaluate(app: &mut SheetApp, d: &mut Dialog) {
    let raw = d.values.get("formula").and_then(Json::as_str).unwrap_or("").trim().to_string();
    let raw = raw.strip_prefix('=').unwrap_or(&raw).trim().to_string();
    let selected = d.values.get("measureIndex").and_then(Json::as_i64).unwrap_or(-1);
    let selected_name =
        power_pivot_selected_measure(d).and_then(|measure| measure.get("name").and_then(Json::as_str).map(str::to_string)).unwrap_or_default();
    let bare_measure = power_pivot_bare_measure(&raw);
    let implicit_selected = d.values.get("implicitMeasure").and_then(Json::as_str).unwrap_or("").to_string();
    let (formula, measure) = if !raw.is_empty() {
        (if bare_measure.is_some() { String::new() } else { raw.clone() }, bare_measure.unwrap_or_default())
    } else if selected >= 0 {
        (String::new(), selected_name)
    } else if !implicit_selected.is_empty() {
        (String::new(), implicit_selected.clone())
    } else {
        (String::new(), String::new())
    };
    // The result must carry `implicit: true` when the request is the saved implicit selection:
    // the engine falls back to an explicit measure with the same caption if the implicit entry
    // disappeared, and that value must not be shown as the implicit selection's result.
    let implicit_request = formula.is_empty()
        && !measure.is_empty()
        && selected < 0
        && !implicit_selected.is_empty()
        && (raw.is_empty() || measure.eq_ignore_ascii_case(&implicit_selected));
    let outcome = if !formula.is_empty() {
        app.session.run("dataModel.evaluate", json!({"formula": formula}))
    } else if !measure.is_empty() {
        let implicit_table = if implicit_request { d.values.get("implicitTable").and_then(Json::as_str).unwrap_or("") } else { "" };
        let implicit_column = if implicit_request { d.values.get("implicitColumn").and_then(Json::as_str).unwrap_or("") } else { "" };
        if implicit_table.is_empty() || implicit_column.is_empty() {
            app.session.run("dataModel.evaluate", json!({"measure": measure}))
        } else {
            app.session.run("dataModel.evaluate", json!({"measure": measure, "table": implicit_table, "column": implicit_column}))
        }
    } else {
        Err("Enter a DAX formula or select a measure.".to_string())
    };
    match outcome {
        Ok(result) if implicit_request && result.get("implicit").and_then(Json::as_bool) != Some(true) => {
            d.values
                .insert("error".into(), json!("That implicit measure is no longer available; refresh the Data Model or select an explicit measure."));
            d.values.insert("resultKind".into(), json!(""));
            d.values.insert("resultText".into(), json!(""));
            d.result = None;
        }
        Ok(result) => {
            let kind = if formula.is_empty() { "Measure" } else { "Scalar" };
            let text = result.get("display").or_else(|| result.get("value")).map(json_scalar_text).unwrap_or_default();
            d.values.insert("error".into(), json!(""));
            d.values.insert("resultKind".into(), json!(kind));
            d.values.insert("resultText".into(), json!(text));
            d.result = Some(result);
        }
        Err(e) => {
            d.values.insert("error".into(), json!(crate::clean_error(&e)));
            d.values.insert("resultKind".into(), json!(""));
            d.values.insert("resultText".into(), json!(""));
            d.result = None;
        }
    }
}

/// A complete `[Measure]` reference, with `]]` escaped inside the name; compound expressions are
/// not bare measure references and stay on the scalar path.
fn power_pivot_bare_measure(raw: &str) -> Option<String> {
    let inner = raw.strip_prefix('[')?.strip_suffix(']')?;
    if inner.is_empty() {
        return None;
    }
    let mut name = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ']' {
            if chars.peek() != Some(&']') {
                return None;
            }
            chars.next();
            name.push(']');
        } else {
            name.push(c);
        }
    }
    Some(name)
}

/// A bracketed DAX name, with `]` doubled inside the name so the reference parses back.
fn power_pivot_measure_ref(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

/// The measure selected in the Calculation Area, cloned from the cached status.
fn power_pivot_selected_measure(d: &Dialog) -> Option<Json> {
    let model = d.values.get("model")?;
    let measures = model.get("measures")?.as_array()?;
    let index = d.values.get("measureIndex").and_then(Json::as_i64).unwrap_or(-1);
    if index < 0 {
        return None;
    }
    measures.get(index as usize).cloned()
}

/// The type the selected column reports in `dataModel.status`, for the ribbon's Data Type label.
fn power_pivot_selected_column_type(d: &Dialog) -> String {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let index = d.values.get("tableIndex").and_then(Json::as_u64).unwrap_or(0) as usize;
    let column = d.values.get("column").and_then(Json::as_str).unwrap_or("");
    model
        .get("tables")
        .and_then(Json::as_array)
        .and_then(|tables| tables.get(index))
        .and_then(|table| table.get("columns"))
        .and_then(Json::as_array)
        .and_then(|columns| columns.iter().find(|entry| entry.get("name").and_then(Json::as_str) == Some(column)))
        .and_then(|entry| entry.get("type"))
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string()
}

/// Opens the Add Measure / Update Measure dialog, prefilled for the selected table or measure.
fn power_pivot_open_measure_dialog(d: &mut Dialog, mode: &str) {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let tables = model.get("tables").and_then(Json::as_array).cloned().unwrap_or_default();
    let table_index = d.values.get("tableIndex").and_then(Json::as_u64).unwrap_or(0) as usize;
    let table = tables.get(table_index).and_then(|table| table.get("name")).and_then(Json::as_str).unwrap_or("").to_string();
    if mode == "Update" {
        let Some(measure) = power_pivot_selected_measure(d) else {
            d.values.insert("error".into(), json!("Select a measure in the Calculation Area first."));
            return;
        };
        let name = measure.get("name").and_then(Json::as_str).unwrap_or("").to_string();
        let formula = measure.get("formula").and_then(Json::as_str).unwrap_or("").to_string();
        let format = measure.get("format").and_then(Json::as_str).unwrap_or("").to_string();
        let measure_table = measure.get("table").and_then(Json::as_str).unwrap_or("").to_string();
        d.values.insert("newMeasureName".into(), json!(name));
        d.values.insert("newMeasureFormula".into(), json!(formula));
        d.values.insert("newMeasureFormat".into(), json!(format));
        d.values.insert("newMeasureTable".into(), json!(measure_table));
        d.values.insert("measureDialogTarget".into(), json!(name));
        d.values.insert("measureDialogModel".into(), d.values.get("model").cloned().unwrap_or(Json::Null));
        d.values.insert("measureDialogOriginalFormat".into(), json!(format));
    } else {
        d.values.insert("newMeasureName".into(), json!(""));
        d.values.insert("newMeasureFormula".into(), json!(""));
        d.values.insert("newMeasureFormat".into(), json!(""));
        d.values.insert("newMeasureTable".into(), json!(table));
        d.values.insert("measureDialogTarget".into(), json!(""));
        d.values.insert("measureDialogOriginalFormat".into(), json!(""));
    }
    d.values.insert("measureDialogMode".into(), json!(mode));
    d.values.insert("measureDialogRevision".into(), model.get("revision").cloned().unwrap_or(Json::Null));
    d.values.insert("overlay".into(), json!("addMeasure"));
    d.values.insert("error".into(), json!(""));
}

/// Opens the Create Relationship dialog with the first two tables (or the only table twice).
fn power_pivot_open_relationship_dialog(d: &mut Dialog) {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let tables: Vec<String> = model
        .get("tables")
        .and_then(Json::as_array)
        .map(|tables| tables.iter().filter_map(|table| table.get("name")).filter_map(Json::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let from = tables.first().cloned().unwrap_or_default();
    let to = tables.get(1).cloned().unwrap_or_else(|| from.clone());
    let from_column = power_pivot_column_names(&model, &from).into_iter().next().unwrap_or_default();
    let to_column = power_pivot_column_names(&model, &to).into_iter().next().unwrap_or_default();
    d.values.insert("relFromTable".into(), json!(from));
    d.values.insert("relFromColumn".into(), json!(from_column));
    d.values.insert("relToTable".into(), json!(to));
    d.values.insert("relToColumn".into(), json!(to_column));
    d.values.insert("relBidirectional".into(), json!(false));
    d.values.insert("relDialogRevision".into(), model.get("revision").cloned().unwrap_or(Json::Null));
    d.values.insert("overlay".into(), json!("createRelationship"));
    d.values.insert("error".into(), json!(""));
}

/// Column names of a model table, from `dataModel.status`.
fn power_pivot_column_names(model: &Json, table: &str) -> Vec<String> {
    model
        .get("tables")
        .and_then(Json::as_array)
        .and_then(|tables| tables.iter().find(|entry| entry.get("name").and_then(Json::as_str) == Some(table)))
        .and_then(|entry| entry.get("columns"))
        .and_then(Json::as_array)
        .map(|columns| columns.iter().filter_map(|column| column.get("name")).filter_map(Json::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

/// The formula bar above the data grid: name box, cancel (X), enter (✓), fx, the DAX expression,
/// and the result of the last Evaluate.
fn power_pivot_formula(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens) {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let table_index = d.values.get("tableIndex").and_then(Json::as_u64).unwrap_or(0) as usize;
    let table_name = model
        .get("tables")
        .and_then(Json::as_array)
        .and_then(|tables| tables.get(table_index))
        .and_then(|table| table.get("name"))
        .and_then(Json::as_str)
        .unwrap_or("");
    let view_matches =
        d.values.get("tableData").and_then(|data| data.get("table")).and_then(Json::as_str).is_some_and(|name| name.eq_ignore_ascii_case(table_name));
    let (columns, column_indexes): (Vec<String>, Vec<i64>) = if view_matches {
        // Borrow the cached view: copying it would copy both cell grids on every repaint.
        let data = d.values.get("tableData");
        let columns: Vec<String> = data
            .and_then(|data| data.get("columns"))
            .and_then(Json::as_array)
            .map(|cols| cols.iter().filter_map(Json::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let indexes: Vec<i64> = data
            .and_then(|data| data.get("column_indexes"))
            .and_then(Json::as_array)
            .map(|idx| idx.iter().enumerate().map(|(position, value)| value.as_i64().unwrap_or(position as i64)).collect())
            .unwrap_or_else(|| (0..columns.len() as i64).collect());
        (columns, indexes)
    } else {
        let columns: Vec<String> = model
            .get("tables")
            .and_then(Json::as_array)
            .and_then(|tables| tables.get(table_index))
            .and_then(|table| table.get("columns"))
            .and_then(Json::as_array)
            .map(|columns| columns.iter().filter_map(|column| column.get("name")).filter_map(Json::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let indexes = (0..columns.len() as i64).collect();
        (columns, indexes)
    };
    let selected_name = d.values.get("column").and_then(Json::as_str).unwrap_or("").to_string();
    let selected_index = columns.iter().position(|column| column == &selected_name);
    let measure_name =
        power_pivot_selected_measure(d).and_then(|measure| measure.get("name").and_then(Json::as_str).map(str::to_string)).unwrap_or_default();
    let implicit_name = d.values.get("implicitMeasure").and_then(Json::as_str).unwrap_or("").to_string();
    let display = if !selected_name.is_empty() {
        power_pivot_measure_ref(&selected_name)
    } else if !measure_name.is_empty() {
        power_pivot_measure_ref(&measure_name)
    } else if !implicit_name.is_empty() {
        power_pivot_measure_ref(&implicit_name)
    } else {
        "[Select column]".to_string()
    };
    let mut formula = d.values.get("formula").and_then(Json::as_str).unwrap_or("").to_string();
    let mut evaluate = false;
    let mut clear = false;
    let mut chosen_column = None;
    let mut functions = false;
    egui::Frame::NONE.fill(t.input_bg).stroke(Stroke::new(1.0, t.input_border)).corner_radius(2.0).inner_margin(egui::Margin::symmetric(4, 2)).show(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("pp_name_box").width(180.0).selected_text(egui::RichText::new(display.clone()).color(t.text)).show_ui(
                    ui,
                    |ui| {
                        if columns.is_empty() {
                            ui.label(egui::RichText::new(tr(ui, "No columns")).italics().color(t.text_dim));
                        }
                        for (index, name) in columns.iter().enumerate() {
                            let chosen = selected_index == Some(index);
                            if ui.selectable_label(chosen, power_pivot_measure_ref(name)).clicked() {
                                chosen_column = Some(index);
                            }
                        }
                    },
                );
                let cancel = crate::widgets::icon_button(ui, Icon::Close, t.text_dim, "Cancel (X): clear the formula", vec2(22.0, 20.0));
                let cancel_name = tr(ui, "Cancel formula").to_string();
                cancel.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, cancel_name.as_str()));
                if cancel.clicked() {
                    clear = true;
                }
                let enter = crate::widgets::icon_button(ui, Icon::Check, t.accent, "Enter (✓): evaluate the formula", vec2(22.0, 20.0));
                let enter_name = tr(ui, "Evaluate formula").to_string();
                enter.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, enter_name.as_str()));
                if enter.clicked() {
                    evaluate = true;
                }
                let function = crate::widgets::icon_button(ui, Icon::Function, t.text_dim, "Insert Function (fx)", vec2(22.0, 20.0));
                let function_name = tr(ui, "Insert function").to_string();
                function.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, function_name.as_str()));
                if function.clicked() {
                    functions = true;
                }
                let formula_label = ui.label(egui::RichText::new(tr(ui, "Formula")).small().color(t.text_dim));
                let width = ui.available_width();
                let response =
                    ui.add_sized([width, 22.0], egui::TextEdit::singleline(&mut formula).frame(egui::Frame::NONE).hint_text("SUM(Sales[Amount])"));
                let response = response.labelled_by(formula_label.id);
                if response.changed() {
                    d.values.insert("formula".into(), json!(formula));
                    d.values.insert("implicitMeasure".into(), json!(""));
                    d.values.insert("implicitTable".into(), json!(""));
                    d.values.insert("implicitColumn".into(), json!(""));
                }
                if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    evaluate = true;
                }
            });
        },
    );
    if clear {
        formula.clear();
        d.values.insert("formula".into(), json!(""));
        d.values.insert("error".into(), json!(""));
        d.values.insert("resultKind".into(), json!(""));
        d.values.insert("resultText".into(), json!(""));
        d.result = None;
    }
    if let Some(index) = chosen_column {
        let name = columns[index].clone();
        d.values.insert("columnIndex".into(), json!(column_indexes.get(index).copied().unwrap_or(index as i64)));
        d.values.insert("column".into(), json!(name));
        d.values.insert("measureIndex".into(), json!(-1));
        d.values.insert("implicitMeasure".into(), json!(""));
        d.values.insert("implicitTable".into(), json!(""));
        d.values.insert("implicitColumn".into(), json!(""));
        d.values.insert("formatInput".into(), json!(""));
        d.values.insert("formula".into(), json!(""));
        d.values.insert("resultKind".into(), json!(""));
        d.values.insert("resultText".into(), json!(""));
        d.values.insert("error".into(), json!(""));
        d.result = None;
    }
    if functions {
        let shown = d.values.get("showFunctions").and_then(Json::as_bool).unwrap_or(false);
        d.values.insert("showFunctions".into(), json!(!shown));
    }
    if evaluate {
        power_pivot_evaluate(app, d);
    }
    let kind = d.values.get("resultKind").and_then(Json::as_str).unwrap_or("").to_string();
    let text = d.values.get("resultText").and_then(Json::as_str).unwrap_or("").to_string();
    if !kind.is_empty() {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(tr(ui, "Result")).small().color(t.text_dim));
            ui.label(egui::RichText::new(format!("{kind}: {text}")).font(theme::ui_bold(12.0)).color(t.text));
        });
    }
}

/// Diagram View: Excel's table cards, with relationship lines when the model exposes relationships.
fn power_pivot_diagram(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens) {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let loaded = model.get("loaded").and_then(Json::as_bool).unwrap_or(false);
    let tables: Vec<Json> = model.get("tables").and_then(Json::as_array).cloned().unwrap_or_default().into_iter().take(60).collect();
    let relationships = model.get("relationships").and_then(Json::as_array).cloned().unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr(ui, "Model Diagram")).strong().color(t.text));
        if loaded {
            ui.label(egui::RichText::new(format!("{} tables · {} relationships", tables.len(), relationships.len())).small().color(t.text_dim));
        } else {
            ui.label(egui::RichText::new(tr(ui, "No data model loaded.")).italics().color(t.text_dim));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if accent_button(ui, "Data View").clicked() {
                d.values.insert("view".into(), json!("Data"));
            }
            if power_pivot_small(ui, Icon::Refresh, "Refresh", "Re-read the model from the engine session").clicked() {
                power_pivot_refresh(app, d);
            }
            if power_pivot_small(ui, Icon::Zoom, "Fit", "Fit the table cards to the window").clicked() {
                d.values.insert("diagramFit".into(), json!(true));
            }
        });
    });
    ui.add_space(2.0);
    if !loaded || tables.is_empty() {
        ui.label(egui::RichText::new(tr(ui, "Load a model to see its tables.")).small().color(t.text_dim));
        let error = d.values.get("error").and_then(Json::as_str).unwrap_or("").to_string();
        if !error.is_empty() {
            ui.label(egui::RichText::new(error).color(t.danger).small());
        }
        return;
    }

    let available = (ui.available_width() - 4.0).max(320.0);
    let mut zoom = d.values.get("diagramZoom").and_then(Json::as_f64).unwrap_or(1.0) as f32;
    if d.values.get("diagramFit").and_then(Json::as_bool).unwrap_or(false) {
        let count = tables.len().max(1) as f32;
        let gap = 24.0;
        let base = 210.0;
        zoom = ((available - gap * (count - 1.0)) / (count * base)).clamp(0.55, 1.25);
        d.values.insert("diagramZoom".into(), json!(zoom));
        d.values.insert("diagramFit".into(), json!(false));
    }
    zoom = zoom.clamp(0.55, 1.25);
    const MAX_COLUMNS: usize = 12;
    let card_w = 210.0 * zoom;
    let header_h = 24.0 * zoom;
    let row_h = 18.0 * zoom;
    let pad = 6.0 * zoom;
    let gap = 24.0;
    let max_columns =
        tables.iter().map(|table| table.get("columns").and_then(Json::as_array).map_or(0, Vec::len).min(MAX_COLUMNS)).max().unwrap_or(0);
    let has_more = tables.iter().any(|table| table.get("columns").and_then(Json::as_array).map_or(0, Vec::len) > MAX_COLUMNS);
    let lines = max_columns + usize::from(has_more);
    let card_h = header_h + lines as f32 * row_h + pad * 2.0;
    let per_row = (((available + gap) / (card_w + gap)).floor() as usize).max(1);
    let row_count = tables.len().div_ceil(per_row).max(1);
    let used_cols = tables.len().min(per_row).max(1);
    let used_w = used_cols as f32 * card_w + used_cols.saturating_sub(1) as f32 * gap;
    let total_w = available.max(used_w);
    let total_h = row_count as f32 * card_h + row_count.saturating_sub(1) as f32 * gap;
    egui::ScrollArea::both().id_salt("pp_diagram").max_height(480.0).auto_shrink([false, false]).show(ui, |ui| {
        let (canvas, canvas_response) = ui.allocate_exact_size(vec2(total_w, total_h.max(80.0)), Sense::hover());
        let relation_text: Vec<String> = relationships
            .iter()
            .filter_map(|relationship| {
                let from = relationship.get("from_table").and_then(Json::as_str)?;
                let to = relationship.get("to_table").and_then(Json::as_str)?;
                Some(format!("{from} → {to}"))
            })
            .collect();
        let diagram_name = if relation_text.is_empty() {
            tr(ui, "Model diagram: no relationships").to_string()
        } else {
            format!("{}: {}", tr(ui, "Model diagram relationships"), relation_text.join(", "))
        };
        canvas_response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Canvas, true, &diagram_name));
        let cards: Vec<(String, Rect)> = tables
            .iter()
            .enumerate()
            .map(|(index, table)| {
                let row = index / per_row;
                let column = index % per_row;
                let min = canvas.min + vec2(column as f32 * (card_w + gap), row as f32 * (card_h + gap));
                (table.get("name").and_then(Json::as_str).unwrap_or("Table").to_string(), Rect::from_min_size(min, vec2(card_w, card_h)))
            })
            .collect();
        {
            let painter = ui.painter();
            for relationship in &relationships {
                let from = relationship.get("from_table").and_then(Json::as_str).unwrap_or("");
                let to = relationship.get("to_table").and_then(Json::as_str).unwrap_or("");
                let Some(from_card) = cards.iter().find(|(name, _)| name.eq_ignore_ascii_case(from)) else { continue };
                let Some(to_card) = cards.iter().find(|(name, _)| name.eq_ignore_ascii_case(to)) else { continue };
                let start = pos2(from_card.1.right(), from_card.1.center().y);
                let end = pos2(to_card.1.left(), to_card.1.center().y);
                let mid = (start.x + end.x) / 2.0;
                painter.add(egui::Shape::line(vec![start, pos2(mid, start.y), pos2(mid, end.y), end], Stroke::new(1.5, t.accent)));
                painter.circle_filled(start, 2.5, t.accent);
                painter.circle_filled(end, 2.5, t.accent);
            }
            for (index, table) in tables.iter().enumerate() {
                let card = cards[index].1;
                painter.rect_filled(card, 4.0, t.ribbon);
                painter.rect_stroke(card, 4.0, Stroke::new(1.0, t.ribbon_border), StrokeKind::Inside);
                let header = Rect::from_min_size(card.min, vec2(card.width(), header_h));
                painter.rect_filled(header, 4.0, t.header_bg);
                let shown = table.get("columns").and_then(Json::as_array).map_or(0, Vec::len).min(MAX_COLUMNS);
                let extra = table.get("columns").and_then(Json::as_array).map_or(0, Vec::len).saturating_sub(MAX_COLUMNS);
                if extra > 0 {
                    let y = header.bottom() + shown as f32 * row_h;
                    let row_rect = Rect::from_min_size(pos2(card.left() + 6.0, y), vec2(card.width() - 12.0, row_h));
                    painter.with_clip_rect(row_rect).text(
                        row_rect.left_center(),
                        egui::Align2::LEFT_CENTER,
                        format!("+{extra} more columns"),
                        theme::ui_font((10.0 * zoom).max(7.0)),
                        t.text_dim,
                    );
                }
            }
        }
        for (index, table) in tables.iter().enumerate() {
            let card = cards[index].1;
            let header = Rect::from_min_size(card.min, vec2(card.width(), header_h));
            let name = table.get("name").and_then(Json::as_str).unwrap_or("Table");
            ui.scope_builder(
                egui::UiBuilder::new().max_rect(header.shrink2(vec2(6.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(name).font(theme::ui_bold((12.0 * zoom).max(8.0))).color(t.header_text))
                            .truncate()
                            .selectable(false),
                    );
                },
            );
            for (row, column) in table.get("columns").and_then(Json::as_array).into_iter().flatten().take(MAX_COLUMNS).enumerate() {
                let column = column.get("name").and_then(Json::as_str).unwrap_or("");
                let y = header.bottom() + row as f32 * row_h;
                let row_rect = Rect::from_min_size(pos2(card.left() + 6.0, y), vec2(card.width() - 12.0, row_h));
                ui.scope_builder(egui::UiBuilder::new().max_rect(row_rect).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(column).font(theme::ui_font((11.0 * zoom).max(7.0))).color(t.text))
                            .truncate()
                            .selectable(false),
                    );
                });
            }
        }
    });
    if relationships.is_empty() {
        ui.label(egui::RichText::new(tr(ui, "This model exposes no relationships; showing table cards only.")).small().color(t.text_dim));
    }
    let error = d.values.get("error").and_then(Json::as_str).unwrap_or("").to_string();
    if !error.is_empty() {
        ui.label(egui::RichText::new(error).color(t.danger).small());
    }
}

/// One floating dialog for the ribbon commands Excel opens in separate windows.
fn power_pivot_overlay(ctx: &egui::Context, app: &mut SheetApp, d: &mut Dialog, overlay: &str) {
    let t = theme::Tokens::get(ctx);
    let mode = d.values.get("measureDialogMode").and_then(Json::as_str).unwrap_or("Add");
    let title = match overlay {
        "openModel" => "Open Model",
        "existingConnections" => "Existing Connections",
        "manageRelationships" => "Manage Relationships",
        "createRelationship" => "Create Relationship",
        "tableProperties" => "Table Properties",
        "calculationOptions" => "Calculation Options",
        "find" => "Find",
        "sortByColumn" => "Sort by Column",
        "addMeasure" if mode == "Update" => "Update Measure",
        "addMeasure" => "Add Measure",
        _ => "Data Model",
    };
    let mut close = false;
    egui::Window::new(crate::i18n::current(ctx).tr(title))
        .id(egui::Id::unique("power_pivot_overlay"))
        .collapsible(false)
        .resizable(false)
        .default_width(470.0)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, -30.0))
        .show(ctx, |ui| {
            ui.set_min_width(440.0);
            match overlay {
                "openModel" => power_pivot_open_model_dialog(ui, app, d, &t, &mut close, false),
                "existingConnections" => power_pivot_open_model_dialog(ui, app, d, &t, &mut close, true),
                "manageRelationships" => power_pivot_manage_relationships(ui, app, d, &t, &mut close),
                "createRelationship" => power_pivot_create_relationship(ui, app, d, &t, &mut close),
                "tableProperties" => power_pivot_table_properties(ui, d, &t, &mut close),
                "calculationOptions" => power_pivot_calculation_options(ui, d, &t, &mut close),
                "find" => power_pivot_find_dialog(ui, app, d, &t, &mut close),
                "sortByColumn" => power_pivot_sort_by_dialog(ui, app, d, &t, &mut close),
                "addMeasure" => power_pivot_measure_dialog(ui, app, d, &t, &mut close),
                _ => close = true,
            }
        });
    if close {
        d.values.insert("overlay".into(), json!(""));
        // A pick still in flight must not load a model into a later Open Model dialog.
        d.model_inbox = None;
        d.values.remove("modelPickRevision");
    }
}

/// The Open Model / Existing Connections dialog: the model path now lives here, not in the canvas.
fn power_pivot_open_model_dialog(ui: &mut egui::Ui, app: &mut SheetApp, d: &mut Dialog, t: &theme::Tokens, close: &mut bool, existing: bool) {
    // A browser picker delivers the chosen file's bytes asynchronously (the workbook inbox opens
    // its files as workbooks, so this dialog owns a private one). Load them as soon as they arrive.
    let mut stale_pick = false;
    let mut arrival_load = false;
    let arrived = d.model_inbox.as_ref().and_then(|inbox| inbox.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pop());
    let arrived_now = arrived.is_some();
    if let Some((name, bytes)) = arrived {
        d.model_inbox = None;
        match String::from_utf8(bytes) {
            Ok(text) => {
                let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_string();
                d.values.insert("modelName".into(), json!(name));
                d.values.insert("modelJson".into(), json!(text));
                d.values.insert("error".into(), json!(""));
                let baseline = d.values.get("modelPickRevision").and_then(Json::as_u64);
                d.values.remove("modelPickRevision");
                let current = app.session.run("dataModel.status", json!({})).ok().and_then(|status| status.get("revision").and_then(Json::as_u64));
                if baseline.is_some() && current != baseline {
                    // A load or edit committed while the picker read: keep the picked file and
                    // require the explicit Load before replacing the newer model. Ignore a Load
                    // click already handled this frame, before the user can read the warning.
                    stale_pick = true;
                    d.values.insert("error".into(), json!("The data model changed while the file was being read. Click Load to replace it."));
                } else {
                    // Load after the controls below have processed a same-frame Cancel.
                    arrival_load = true;
                }
            }
            Err(_) => {
                d.values.insert("error".into(), json!("The model file is not UTF-8 JSON."));
            }
        }
    }
    ui.label(egui::RichText::new(if existing { "Connections" } else { "Model file" }).strong().color(t.text));
    if existing {
        let path = d.values.get("path").and_then(Json::as_str).unwrap_or("").to_string();
        let label = if path.trim().is_empty() { "No connection yet".to_string() } else { path };
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
            icons::paint(ui.painter(), rect, Icon::Link, t.accent);
            ui.label(egui::RichText::new(label).color(t.text));
        });
        ui.add_space(4.0);
    }
    let web = app.services.open_async.is_some();
    let model_label = ui.label(egui::RichText::new(if web { tr(ui, "Model JSON") } else { tr(ui, "Model file (JSON)") }).small().color(t.text_dim));
    let picked = d.values.get("modelJson").and_then(Json::as_str).map(str::to_string);
    let chosen = d.values.get("modelName").and_then(Json::as_str).unwrap_or("").to_string();
    if !chosen.is_empty() {
        ui.label(egui::RichText::new(format!("Selected file: {chosen}")).small().color(t.text));
    }
    let mut path = picked.unwrap_or_else(|| d.values.get("path").and_then(Json::as_str).unwrap_or("").to_string());
    let width = ui.available_width().max(320.0);
    let changed = if web {
        // The browser has no filesystem path; pick a file below or paste its JSON here.
        ui.add_sized([width, 90.0], egui::TextEdit::multiline(&mut path).hint_text("{\"tables\": [...]}")).labelled_by(model_label.id).changed()
    } else {
        ui.add_sized([width, 24.0], egui::TextEdit::singleline(&mut path).hint_text("C:\\models\\model.json")).labelled_by(model_label.id).changed()
    };
    if changed {
        // An edited box is the model source now, so the picked file name no longer describes it.
        // A pending picker result belongs to the superseded source and must not overwrite the edit.
        arrival_load = false;
        d.model_inbox = None;
        d.values.remove("modelPickRevision");
        d.values.remove("modelName");
        if web {
            // The browser has no filesystem, so the box holds the model JSON itself.
            d.values.remove("path");
            d.values.insert("modelJson".into(), json!(path));
        } else {
            // A native host reads the box as a filesystem path; `power_pivot_load` still detects
            // JSON pasted into it. Sending it as `modelJson` would parse the path as JSON instead.
            d.values.remove("modelJson");
            d.values.remove("modelPickedPath");
            d.values.insert("path".into(), json!(path));
        }
    }
    ui.label(
        egui::RichText::new(tr(ui, "The Data View loads this file with dataModel.load. Model edits stay in the session, not the workbook."))
            .small()
            .color(t.text_dim),
    );
    let mut load = false;
    let mut browse = false;
    let mut cancel = false;
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if (app.services.pick_model_async.is_some() || app.services.pick_open.is_some()) && ui.button(tr(ui, "Browse…")).clicked() {
            browse = true;
        }
        if accent_button(ui, "Load").clicked() {
            load = true;
        }
        if ui.button(tr(ui, "Cancel")).clicked() {
            cancel = true;
        }
    });
    if browse {
        // A click on Browse supersedes an arrival handled in this same pass: discard the old
        // arrival's bytes instead of loading them, and keep only the new picker's inbox. An
        // existing pasted JSON source stays until a replacement file is actually chosen.
        arrival_load = false;
        stale_pick = false;
        if arrived_now {
            d.values.remove("modelName");
            d.values.remove("modelJson");
        }
        if app.services.pick_model_async.is_some() {
            // Replace any previous pick: a late result from the old picker has nowhere to land.
            // Remember the model revision now, so a load or edit committed while the file is
            // being read is not silently replaced when the bytes arrive.
            let baseline = app.session.run("dataModel.status", json!({})).ok().and_then(|status| status.get("revision").cloned());
            let inbox = crate::Inbox::default();
            if let Some(start) = &app.services.pick_model_async {
                start(inbox.clone());
            }
            d.model_inbox = Some(inbox);
            if let Some(revision) = baseline {
                d.values.insert("modelPickRevision".into(), revision);
            } else {
                d.values.remove("modelPickRevision");
            }
            d.values.insert("error".into(), json!(""));
        } else if let Some(pick) = &app.services.pick_open
            && let Some(path) = pick()
        {
            d.values.remove("modelJson");
            d.values.remove("modelName");
            d.values.insert("path".into(), json!(path));
            d.values.insert("modelPickedPath".into(), json!(true));
            d.values.insert("error".into(), json!(""));
        }
    }
    // The shared Escape handler gives the Function Picker priority over child overlays; when it
    // is open the Escape must reach it instead of closing this dialog and discarding the model.
    let function_picker_open = d.values.get("showFunctions").and_then(Json::as_bool).unwrap_or(false);
    let escape = !function_picker_open && crate::framework::consume_escape(ui.ctx());
    if cancel || escape {
        // The result arrived in the same pass as Cancel or Escape: discard it instead of loading
        // it, and keep the parent Data Model window open.
        d.model_inbox = None;
        d.values.remove("modelPickRevision");
        d.values.remove("modelName");
        d.values.remove("modelJson");
        *close = true;
    } else if load && !stale_pick {
        power_pivot_load(app, d);
        if d.values.get("error").and_then(Json::as_str).unwrap_or("").is_empty() {
            *close = true;
        }
    } else if arrival_load {
        // Defer arrival-driven loading until the dialog window's close result is known.
        d.values.insert("pendingModelLoad".into(), json!(true));
    }
    let error = d.values.get("error").and_then(Json::as_str).unwrap_or("").to_string();
    if !error.is_empty() {
        ui.label(egui::RichText::new(error).color(t.danger).small());
    }
}

/// Manage Relationships: the model's list, with Delete and a way into Create Relationship.
fn power_pivot_manage_relationships(ui: &mut egui::Ui, app: &mut SheetApp, d: &mut Dialog, t: &theme::Tokens, close: &mut bool) {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let relationships = model.get("relationships").and_then(Json::as_array).cloned().unwrap_or_default();
    let mut selected = d.values.get("relIndex").and_then(Json::as_i64).unwrap_or(-1);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr(ui, "Relationships")).strong().color(t.text));
        ui.label(egui::RichText::new(format!("{} defined", relationships.len())).small().color(t.text_dim));
    });
    ui.add_space(3.0);
    if relationships.is_empty() {
        ui.label(egui::RichText::new(tr(ui, "No relationships are exposed by this model.")).italics().color(t.text_dim));
    } else {
        egui::Frame::NONE.fill(t.ribbon).stroke(Stroke::new(1.0, t.ribbon_border)).corner_radius(3.0).inner_margin(4).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("pp_manage_relationships").max_height(210.0).auto_shrink([false, false]).show(ui, |ui| {
                egui::Grid::new("pp_manage_relationships_grid").striped(true).spacing(vec2(16.0, 3.0)).show(ui, |ui| {
                    for heading in ["From", "To", "Cross filter"] {
                        egui::Frame::NONE.fill(t.header_bg).inner_margin(egui::Margin::symmetric(5, 2)).show(ui, |ui| {
                            ui.label(egui::RichText::new(tr(ui, heading)).font(theme::ui_bold(12.0)).color(t.header_text));
                        });
                    }
                    ui.end_row();
                    for (index, relationship) in relationships.iter().enumerate() {
                        let from_table = relationship.get("from_table").and_then(Json::as_str).unwrap_or("");
                        let from_column = relationship.get("from_column").and_then(Json::as_str).unwrap_or("");
                        let to_table = relationship.get("to_table").and_then(Json::as_str).unwrap_or("");
                        let to_column = relationship.get("to_column").and_then(Json::as_str).unwrap_or("");
                        let chosen = selected == index as i64;
                        if ui.add(egui::Button::selectable(chosen, format!("{from_table}[{from_column}]"))).clicked() {
                            selected = index as i64;
                        }
                        if ui.add(egui::Button::selectable(chosen, format!("{to_table}[{to_column}]"))).clicked() {
                            selected = index as i64;
                        }
                        let bidirectional = relationship.get("bidirectional").and_then(Json::as_bool).unwrap_or(false);
                        ui.label(egui::RichText::new(if bidirectional { "Both" } else { "Single" }).color(t.text_dim));
                        ui.end_row();
                    }
                });
            });
        });
    }
    ui.add_space(4.0);
    let mut delete = false;
    let mut create = false;
    ui.horizontal(|ui| {
        if accent_button(ui, "Create Relationship…").clicked() {
            create = true;
        }
        let valid = selected >= 0 && (selected as usize) < relationships.len();
        if ui.add_enabled(valid, egui::Button::new(tr(ui, "Delete"))).clicked() {
            delete = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(tr(ui, "Close")).clicked() {
                *close = true;
            }
        });
    });
    d.values.insert("relIndex".into(), json!(selected));
    if create {
        power_pivot_open_relationship_dialog(d);
        return;
    }
    if delete {
        let relationship = &relationships[selected as usize];
        let ends = power_pivot_relationship_ends(relationship);
        let ambiguous = ends.as_ref().is_some_and(|ends| {
            relationships.iter().filter(|other| power_pivot_relationship_ends(other).is_some_and(|other| power_pivot_same_ends(ends, &other))).count()
                > 1
        });
        if ambiguous {
            d.values.insert(
                "error".into(),
                json!("This model has more than one relationship with these endpoints; the engine cannot identify which row to delete."),
            );
            return;
        }
        let mut params = json!({
            "from_table": relationship.get("from_table").cloned().unwrap_or(Json::Null),
            "from_column": relationship.get("from_column").cloned().unwrap_or(Json::Null),
            "to_table": relationship.get("to_table").cloned().unwrap_or(Json::Null),
            "to_column": relationship.get("to_column").cloned().unwrap_or(Json::Null),
        });
        if let Some(revision) = model.get("revision").and_then(Json::as_u64) {
            params["revision"] = json!(revision);
        }
        match app.session.run("dataModel.deleteRelationship", params) {
            Ok(status) => {
                power_pivot_adopt_status(d, status);
                d.values.insert("error".into(), json!(""));
                d.values.insert("relIndex".into(), json!(-1));
                let index = d.values.get("tableIndex").and_then(Json::as_u64).unwrap_or(0) as usize;
                power_pivot_select_table(app, d, index, None);
            }
            Err(e) => {
                d.values.insert("error".into(), json!(crate::clean_error(&e)));
            }
        }
    }
    let error = d.values.get("error").and_then(Json::as_str).unwrap_or("").to_string();
    if !error.is_empty() {
        ui.label(egui::RichText::new(error).color(t.danger).small());
    }
}

/// Create Relationship: From table/column, To table/column, and the bidirectional check box.
fn power_pivot_create_relationship(ui: &mut egui::Ui, app: &mut SheetApp, d: &mut Dialog, t: &theme::Tokens, close: &mut bool) {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let tables: Vec<String> = model
        .get("tables")
        .and_then(Json::as_array)
        .map(|tables| tables.iter().filter_map(|table| table.get("name")).filter_map(Json::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    if tables.is_empty() {
        ui.label(egui::RichText::new(tr(ui, "Load a model before creating a relationship.")).italics().color(t.text_dim));
        if ui.button(tr(ui, "Close")).clicked() {
            *close = true;
        }
        return;
    }
    let mut from_table = d.values.get("relFromTable").and_then(Json::as_str).unwrap_or("").to_string();
    let mut to_table = d.values.get("relToTable").and_then(Json::as_str).unwrap_or("").to_string();
    if !tables.contains(&from_table) {
        from_table = tables[0].clone();
    }
    if !tables.contains(&to_table) {
        to_table = tables.get(1).cloned().unwrap_or_else(|| tables[0].clone());
    }
    let from_columns = power_pivot_column_names(&model, &from_table);
    let to_columns = power_pivot_column_names(&model, &to_table);
    let mut from_column = d.values.get("relFromColumn").and_then(Json::as_str).unwrap_or("").to_string();
    let mut to_column = d.values.get("relToColumn").and_then(Json::as_str).unwrap_or("").to_string();
    if !from_columns.contains(&from_column) {
        from_column = from_columns.first().cloned().unwrap_or_default();
    }
    if !to_columns.contains(&to_column) {
        to_column = to_columns.first().cloned().unwrap_or_default();
    }
    let mut bidirectional = d.values.get("relBidirectional").and_then(Json::as_bool).unwrap_or(false);
    ui.horizontal(|ui| {
        let from_label = ui.label(egui::RichText::new(tr(ui, "From table")).strong().color(t.text));
        let from_response = egui::ComboBox::from_id_salt("pp_rel_from_table").width(190.0).selected_text(from_table.clone()).show_ui(ui, |ui| {
            for table in &tables {
                ui.selectable_value(&mut from_table, table.clone(), table);
            }
        });
        from_response.response.labelled_by(from_label.id);
        let to_label = ui.label(egui::RichText::new(tr(ui, "To table")).strong().color(t.text));
        let to_response = egui::ComboBox::from_id_salt("pp_rel_to_table").width(190.0).selected_text(to_table.clone()).show_ui(ui, |ui| {
            for table in &tables {
                ui.selectable_value(&mut to_table, table.clone(), table);
            }
        });
        to_response.response.labelled_by(to_label.id);
    });
    ui.horizontal(|ui| {
        let from_label = ui.label(egui::RichText::new(tr(ui, "From column")).strong().color(t.text));
        let from_response = egui::ComboBox::from_id_salt("pp_rel_from_column").width(190.0).selected_text(from_column.clone()).show_ui(ui, |ui| {
            for column in &from_columns {
                ui.selectable_value(&mut from_column, column.clone(), column);
            }
        });
        from_response.response.labelled_by(from_label.id);
        let to_label = ui.label(egui::RichText::new(tr(ui, "To column")).strong().color(t.text));
        let to_response = egui::ComboBox::from_id_salt("pp_rel_to_column").width(190.0).selected_text(to_column.clone()).show_ui(ui, |ui| {
            for column in &to_columns {
                ui.selectable_value(&mut to_column, column.clone(), column);
            }
        });
        to_response.response.labelled_by(to_label.id);
    });
    ui.checkbox(&mut bidirectional, tr(ui, "Make this relationship bidirectional"));
    d.values.insert("relFromTable".into(), json!(from_table));
    d.values.insert("relFromColumn".into(), json!(from_column));
    d.values.insert("relToTable".into(), json!(to_table));
    d.values.insert("relToColumn".into(), json!(to_column));
    d.values.insert("relBidirectional".into(), json!(bidirectional));
    let mut create = false;
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if accent_button(ui, "Create").clicked() {
            create = true;
        }
        if ui.button(tr(ui, "Cancel")).clicked() {
            *close = true;
        }
    });
    if create {
        let mut params = json!({
            "from_table": from_table,
            "from_column": from_column,
            "to_table": to_table,
            "to_column": to_column,
            "bidirectional": bidirectional,
        });
        if let Some(revision) = d.values.get("relDialogRevision").and_then(Json::as_u64) {
            params["revision"] = json!(revision);
        }
        match app.session.run("dataModel.addRelationship", params) {
            Ok(status) => {
                power_pivot_adopt_status(d, status);
                d.values.insert("error".into(), json!(""));
                d.values.insert("relIndex".into(), json!(-1));
                *close = true;
            }
            Err(e) => {
                d.values.insert("error".into(), json!(crate::clean_error(&e)));
            }
        }
    }
    let error = d.values.get("error").and_then(Json::as_str).unwrap_or("").to_string();
    if !error.is_empty() {
        ui.label(egui::RichText::new(error).color(t.danger).small());
    }
}

/// Table Properties: read-only name, columns/types and row count for the selected table.
fn power_pivot_table_properties(ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens, close: &mut bool) {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let index = d.values.get("tableIndex").and_then(Json::as_u64).unwrap_or(0) as usize;
    let table = model.get("tables").and_then(Json::as_array).and_then(|tables| tables.get(index)).cloned();
    let Some(table) = table else {
        ui.label(egui::RichText::new(tr(ui, "No table is selected.")).italics().color(t.text_dim));
        if ui.button(tr(ui, "Close")).clicked() {
            *close = true;
        }
        return;
    };
    let name = table.get("name").and_then(Json::as_str).unwrap_or("Table");
    let columns = table.get("columns").and_then(Json::as_array).cloned().unwrap_or_default();
    let rows = table.get("rows").and_then(Json::as_u64).unwrap_or(0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr(ui, "Table name")).small().color(t.text_dim));
        ui.label(egui::RichText::new(name).font(theme::ui_bold(13.0)).color(t.text));
    });
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tr(ui, "Rows")).small().color(t.text_dim));
        ui.label(egui::RichText::new(rows.to_string()).color(t.text));
        ui.label(egui::RichText::new(tr(ui, "Columns")).small().color(t.text_dim));
        ui.label(egui::RichText::new(columns.len().to_string()).color(t.text));
    });
    ui.add_space(4.0);
    egui::Frame::NONE.fill(t.ribbon).stroke(Stroke::new(1.0, t.ribbon_border)).corner_radius(3.0).inner_margin(4).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("pp_table_properties").max_height(220.0).auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("pp_table_properties_grid").striped(true).spacing(vec2(20.0, 3.0)).show(ui, |ui| {
                for heading in ["Column", "Type", "Hidden", "Summarize By"] {
                    egui::Frame::NONE.fill(t.header_bg).inner_margin(egui::Margin::symmetric(5, 2)).show(ui, |ui| {
                        ui.label(egui::RichText::new(tr(ui, heading)).font(theme::ui_bold(12.0)).color(t.header_text));
                    });
                }
                ui.end_row();
                for column in &columns {
                    let column_name = column.get("name").and_then(Json::as_str).unwrap_or("");
                    let data_type = column.get("type").and_then(Json::as_str).unwrap_or("Text");
                    let hidden = if column.get("hidden").and_then(Json::as_bool).unwrap_or(false) { "Yes" } else { "" };
                    let summarize = column.get("summarize_by").and_then(Json::as_str).unwrap_or("");
                    ui.label(egui::RichText::new(column_name).color(t.text));
                    ui.label(egui::RichText::new(data_type).color(t.text_dim));
                    ui.label(egui::RichText::new(hidden).color(t.text_dim));
                    ui.label(egui::RichText::new(if summarize.is_empty() { "Default" } else { summarize }).color(t.text_dim));
                    ui.end_row();
                }
            });
        });
    });
    ui.add_space(4.0);
    if ui.button(tr(ui, "Close")).clicked() {
        *close = true;
    }
}

/// Calculation Options: Automatic / Manual. Manual is UI state only; edits still commit at once.
fn power_pivot_calculation_options(ui: &mut egui::Ui, d: &mut Dialog, t: &theme::Tokens, close: &mut bool) {
    let mut mode = d.values.get("calcMode").and_then(Json::as_str).unwrap_or("Automatic").to_string();
    ui.label(egui::RichText::new(tr(ui, "Calculation")).strong().color(t.text));
    ui.radio_value(&mut mode, "Automatic".to_string(), tr(ui, "Automatic"));
    ui.radio_value(&mut mode, "Manual".to_string(), tr(ui, "Manual"));
    ui.label(
        egui::RichText::new(tr(ui, "Manual calculation is a window setting only: measure and relationship commands commit immediately."))
            .small()
            .color(t.text_dim),
    );
    d.values.insert("calcMode".into(), json!(mode));
    ui.add_space(4.0);
    if ui.button(tr(ui, "Close")).clicked() {
        *close = true;
    }
}

/// Find: text search over the model's rows (`dataModel.find`). A result moves the Data View to its
/// table and row and highlights the cell.
fn power_pivot_find_dialog(ui: &mut egui::Ui, app: &mut SheetApp, d: &mut Dialog, t: &theme::Tokens, close: &mut bool) {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let tables: Vec<String> = model
        .get("tables")
        .and_then(Json::as_array)
        .map(|tables| tables.iter().filter_map(|table| table.get("name")).filter_map(Json::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let mut query = d.values.get("findQuery").and_then(Json::as_str).unwrap_or("").to_string();
    let mut table_scope = d.values.get("findTableName").and_then(Json::as_str).unwrap_or("").to_string();
    let mut column_scope = d.values.get("findColumnName").and_then(Json::as_str).unwrap_or("").to_string();
    let mut case = d.values.get("findCase").and_then(Json::as_bool).unwrap_or(false);
    let columns: Vec<String> = if table_scope.is_empty() { Vec::new() } else { power_pivot_table_columns(d, &table_scope) };
    let mut run = false;
    ui.horizontal(|ui| {
        let find_label = ui.label(tr(ui, "Find what"));
        let field = ui.add(egui::TextEdit::singleline(&mut query).desired_width(250.0)).labelled_by(find_label.id);
        if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            run = true;
        }
    });
    ui.horizontal(|ui| {
        let scope_label = ui.label(tr(ui, "Find table scope"));
        let scope = egui::ComboBox::from_id_salt("pp_find_table")
            .selected_text(if table_scope.is_empty() { tr(ui, "All tables").to_string() } else { table_scope.clone() })
            .show_ui(ui, |ui| {
                if ui.selectable_label(table_scope.is_empty(), tr(ui, "All tables")).clicked() {
                    table_scope.clear();
                    column_scope.clear();
                }
                for name in &tables {
                    if ui.selectable_label(table_scope == *name, name).clicked() {
                        table_scope = name.clone();
                        column_scope.clear();
                    }
                }
            });
        scope.response.labelled_by(scope_label.id);
        let column_label = ui.label(tr(ui, "Find column scope"));
        let column = egui::ComboBox::from_id_salt("pp_find_column")
            .selected_text(if column_scope.is_empty() { tr(ui, "All columns").to_string() } else { column_scope.clone() })
            .show_ui(ui, |ui| {
                if ui.selectable_label(column_scope.is_empty(), tr(ui, "All columns")).clicked() {
                    column_scope.clear();
                }
                for name in &columns {
                    if ui.selectable_label(column_scope == *name, name).clicked() {
                        column_scope = name.clone();
                    }
                }
            });
        column.response.labelled_by(column_label.id);
    });
    ui.checkbox(&mut case, tr(ui, "Match case"));
    ui.add_space(3.0);
    ui.horizontal(|ui| {
        if ui.button(tr(ui, "Find")).clicked() {
            run = true;
        }
        if ui.button(tr(ui, "Close")).clicked() {
            *close = true;
        }
    });
    d.values.insert("findQuery".into(), json!(query));
    d.values.insert("findTableName".into(), json!(table_scope));
    d.values.insert("findColumnName".into(), json!(column_scope));
    d.values.insert("findCase".into(), json!(case));
    if run {
        if query.trim().is_empty() {
            d.values.insert("error".into(), json!("Type the text to find."));
        } else {
            let params = json!({"query": query, "table": table_scope, "column": column_scope, "case": case});
            match app.session.run("dataModel.find", params) {
                Ok(result) => {
                    let revision = app.session.run("dataModel.status", json!({})).ok().and_then(|status| status.get("revision").cloned());
                    d.values.insert("findMatches".into(), result.get("matches").cloned().unwrap_or(json!([])));
                    d.values.insert("findTruncated".into(), result.get("truncated").cloned().unwrap_or(json!(false)));
                    d.values.insert("findSearched".into(), json!(true));
                    d.values.insert("findRevision".into(), revision.unwrap_or(Json::Null));
                    d.values.insert("error".into(), json!(""));
                }
                Err(e) => {
                    d.values.insert("error".into(), json!(crate::clean_error(&e)));
                    d.values.insert("findMatches".into(), json!([]));
                    d.values.insert("findSearched".into(), json!(true));
                }
            }
        }
    }
    let matches = d.values.get("findMatches").and_then(Json::as_array).cloned().unwrap_or_default();
    let searched = d.values.get("findSearched").and_then(Json::as_bool).unwrap_or(false);
    ui.add_space(4.0);
    if matches.is_empty() {
        if searched {
            ui.label(egui::RichText::new(tr(ui, "No matches.")).italics().color(t.text_dim));
        }
    } else {
        let listed = matches.len().min(50);
        let count = if matches.len() > listed {
            format!("Showing the first {listed} of {} matches", matches.len())
        } else {
            format!("{} matches", matches.len())
        };
        ui.label(egui::RichText::new(count).small().color(t.text_dim));
        let mut chosen = None;
        egui::ScrollArea::vertical().id_salt("pp_find_results").max_height(180.0).show(ui, |ui| {
            for found in matches.iter().take(50) {
                let table = found.get("table").and_then(Json::as_str).unwrap_or("");
                let column = found.get("column").and_then(Json::as_str).unwrap_or("");
                let row = found.get("row").and_then(Json::as_u64).unwrap_or(0);
                let value = found.get("value").and_then(Json::as_str).unwrap_or("");
                let label = format!("{table} · {column} · row {} · {value}", row + 1);
                if ui.add(egui::Button::new(label).small()).clicked() {
                    chosen = Some((table.to_string(), column.to_string(), row));
                }
            }
        });
        if d.values.get("findTruncated").and_then(Json::as_bool).unwrap_or(false) {
            ui.label(egui::RichText::new(tr(ui, "Only the first matches are listed.")).small().color(t.text_dim));
        }
        if let Some((table, column, row)) = chosen {
            let status = match app.session.run("dataModel.status", json!({})) {
                Ok(status) => status,
                Err(e) => {
                    d.values.insert("error".into(), json!(crate::clean_error(&e)));
                    return;
                }
            };
            let live_revision = status.get("revision").cloned().unwrap_or(Json::Null);
            if d.values.get("findRevision").cloned().unwrap_or(Json::Null) != live_revision {
                d.values.insert("error".into(), json!(tr(ui, "The model changed since these matches were found. Search again.")));
                return;
            }
            let live_tables: Vec<String> = status
                .get("tables")
                .and_then(Json::as_array)
                .map(|tables| tables.iter().filter_map(|table| table.get("name")).filter_map(Json::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let Some(index) = live_tables.iter().position(|name| name.eq_ignore_ascii_case(&table)) else {
                d.values.insert("error".into(), json!(tr(ui, "The matched table is not available in the current model.")));
                return;
            };
            let old_model = d.values.get("model").cloned().unwrap_or(Json::Null);
            power_pivot_reconcile_measure(&old_model, &status, d);
            d.values.insert("model".into(), status);
            d.values.insert("tableIndex".into(), json!(index));
            let generated_formula = d.values.get("implicitMeasure").and_then(Json::as_str).filter(|name| !name.is_empty()).is_some_and(|name| {
                d.values.get("formula").and_then(Json::as_str).is_some_and(|formula| formula.eq_ignore_ascii_case(&power_pivot_measure_ref(name)))
            });
            // Ask the view to page around the hit, then resolve the column index from the returned
            // view rather than the cached status: automation may have reordered the columns.
            power_pivot_select_table(app, d, index, Some(row));
            let data = d.values.get("tableData").cloned().unwrap_or(Json::Null);
            if !data.get("table").and_then(Json::as_str).is_some_and(|name| name.eq_ignore_ascii_case(&table)) {
                d.values.insert("error".into(), json!(tr(ui, "The matched table is not available in the current view.")));
                return;
            }
            let column_index = data
                .get("columns")
                .and_then(Json::as_array)
                .and_then(|columns| columns.iter().position(|entry| entry.as_str().is_some_and(|name| name.eq_ignore_ascii_case(&column))))
                .and_then(|position| data.get("column_indexes").and_then(Json::as_array).and_then(|indexes| indexes.get(position)))
                .and_then(Json::as_i64);
            let Some(column_index) = column_index else {
                let known = power_pivot_table_columns(d, &table).iter().any(|name| name.eq_ignore_ascii_case(&column));
                let message = if known {
                    "The matched column is hidden; turn on Show Hidden to see it."
                } else {
                    "The matched column is not available in the current view."
                };
                d.values.insert("error".into(), json!(tr(ui, message)));
                return;
            };
            d.values.insert("column".into(), json!(column));
            d.values.insert("columnIndex".into(), json!(column_index));
            d.values.insert("measureIndex".into(), json!(-1));
            d.values.insert("implicitMeasure".into(), json!(""));
            d.values.insert("implicitTable".into(), json!(""));
            d.values.insert("implicitColumn".into(), json!(""));
            if generated_formula {
                d.values.insert("formula".into(), json!(""));
                d.values.insert("resultKind".into(), json!(""));
                d.values.insert("resultText".into(), json!(""));
                d.result = None;
            }
            d.values.insert("findRow".into(), json!(row));
            d.values.insert("findColumnIndex".into(), json!(column_index));
            d.values.insert("findScroll".into(), json!(true));
            // Filters can hide the row; explain instead of silently clearing the user's filters.
            let row_shown = power_pivot_view_shows_row(&data, row);
            if row_shown {
                d.values.insert("view".into(), json!("Data"));
                *close = true;
            } else {
                d.values.insert("error".into(), json!(tr(ui, "The selected row is not displayed; clear its filters and try again.")));
            }
        }
    }
}

/// Sort by Column: order the selected table's view by a column of a table joined to it by a
/// relationship (`dataModel.sortByColumn`).
fn power_pivot_sort_by_dialog(ui: &mut egui::Ui, app: &mut SheetApp, d: &mut Dialog, t: &theme::Tokens, close: &mut bool) {
    let table = power_pivot_current_table(d);
    let connected = power_pivot_connected_tables(d, &table);
    if connected.is_empty() {
        ui.label(egui::RichText::new(tr(ui, "This table has no relationship to sort through.")).italics().color(t.text_dim));
        if ui.button(tr(ui, "Close")).clicked() {
            *close = true;
        }
        return;
    }
    let mut by_table = d.values.get("sortByTable").and_then(Json::as_str).unwrap_or("").to_string();
    if !connected.contains(&by_table) {
        by_table = connected.first().cloned().unwrap_or_default();
    }
    let pairs = power_pivot_relationship_pairs(d, &table, &by_table);
    let key_columns: Vec<String> = pairs.iter().map(|(key, _)| key.clone()).collect();
    let mut key = d.values.get("sortKeyColumn").and_then(Json::as_str).unwrap_or("").to_string();
    if !key_columns.contains(&key) {
        key = key_columns.first().cloned().unwrap_or_default();
    }
    let by_columns = power_pivot_table_columns(d, &by_table);
    let mut by_column = d.values.get("sortByColumn").and_then(Json::as_str).unwrap_or("").to_string();
    if !by_columns.contains(&by_column) {
        let related_key = pairs.iter().find(|(table_key, _)| table_key == &key).map(|(_, related)| related.clone());
        by_column =
            by_columns.iter().find(|column| related_key.as_deref().is_none_or(|key| !column.eq_ignore_ascii_case(key))).cloned().unwrap_or_default();
    }
    let mut descending = d.values.get("sortDescending").and_then(Json::as_bool).unwrap_or(false);
    ui.label(egui::RichText::new(format!("Sort {table}, then choose the related column whose order to follow.")).color(t.text));
    ui.add_space(3.0);
    egui::Grid::new("pp_sort_by_grid").spacing(vec2(8.0, 4.0)).show(ui, |ui| {
        let sort_label = ui.label(tr(ui, "Sort column"));
        let sort_response = egui::ComboBox::from_id_salt("pp_sort_key").selected_text(key.clone()).show_ui(ui, |ui| {
            for column in &key_columns {
                if ui.selectable_label(key == *column, column).clicked() {
                    key = column.clone();
                }
            }
        });
        sort_response.response.labelled_by(sort_label.id);
        ui.end_row();
        let table_label = ui.label(tr(ui, "By table"));
        let table_response = egui::ComboBox::from_id_salt("pp_sort_by_table").selected_text(by_table.clone()).show_ui(ui, |ui| {
            for name in &connected {
                if ui.selectable_label(by_table == *name, name).clicked() {
                    by_table = name.clone();
                    key.clear();
                    by_column.clear();
                }
            }
        });
        table_response.response.labelled_by(table_label.id);
        ui.end_row();
        let column_label = ui.label(tr(ui, "By column"));
        let column_response = egui::ComboBox::from_id_salt("pp_sort_by_column").selected_text(by_column.clone()).show_ui(ui, |ui| {
            for column in &by_columns {
                if ui.selectable_label(by_column == *column, column).clicked() {
                    by_column = column.clone();
                }
            }
        });
        column_response.response.labelled_by(column_label.id);
        ui.end_row();
    });
    ui.checkbox(&mut descending, tr(ui, "Descending"));
    d.values.insert("sortKeyColumn".into(), json!(key));
    d.values.insert("sortByTable".into(), json!(by_table));
    d.values.insert("sortByColumn".into(), json!(by_column));
    d.values.insert("sortDescending".into(), json!(descending));
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if ui.button(tr(ui, "Sort")).clicked() {
            let params = json!({"table": table, "by_table": by_table, "by_column": by_column, "column": key, "descending": descending});
            if power_pivot_run(app, d, "dataModel.sortByColumn", params) {
                let index = d.values.get("tableIndex").and_then(Json::as_u64).unwrap_or(0) as usize;
                power_pivot_select_table(app, d, index, None);
                *close = true;
            }
        }
        if ui.button(tr(ui, "Close")).clicked() {
            *close = true;
        }
    });
    let error = d.values.get("error").and_then(Json::as_str).unwrap_or("").to_string();
    if !error.is_empty() {
        ui.label(egui::RichText::new(error).color(t.danger).small());
    }
}

/// Add Measure / Update Measure: Name, Table, Formula and Format.
fn power_pivot_measure_dialog(ui: &mut egui::Ui, app: &mut SheetApp, d: &mut Dialog, t: &theme::Tokens, close: &mut bool) {
    let model = d.values.get("model").cloned().unwrap_or(Json::Null);
    let tables: Vec<String> = model
        .get("tables")
        .and_then(Json::as_array)
        .map(|tables| tables.iter().filter_map(|table| table.get("name")).filter_map(Json::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let mode = d.values.get("measureDialogMode").and_then(Json::as_str).unwrap_or("Add").to_string();
    let update = mode == "Update";
    let mut name = d.values.get("newMeasureName").and_then(Json::as_str).unwrap_or("").to_string();
    let mut table = d.values.get("newMeasureTable").and_then(Json::as_str).unwrap_or("").to_string();
    if !update && !tables.is_empty() && !tables.contains(&table) {
        table = tables[0].clone();
    }
    let mut formula = d.values.get("newMeasureFormula").and_then(Json::as_str).unwrap_or("").to_string();
    let mut format = d.values.get("newMeasureFormat").and_then(Json::as_str).unwrap_or("").to_string();
    let name_label = ui.label(egui::RichText::new(tr(ui, "Name")).small().color(t.text_dim));
    if ui
        .add_sized([ui.available_width().max(320.0), 23.0], egui::TextEdit::singleline(&mut name).hint_text("Total Sales"))
        .labelled_by(name_label.id)
        .changed()
    {
        d.values.insert("newMeasureName".into(), json!(name));
    }
    ui.add_space(2.0);
    let table_label = ui.label(egui::RichText::new(tr(ui, "Table")).small().color(t.text_dim));
    if update {
        // The engine cannot move a measure between tables; show the home table read-only.
        egui::Frame::NONE.fill(t.input_bg).stroke(Stroke::new(1.0, t.input_border)).corner_radius(3.0).inner_margin(4).show(ui, |ui| {
            ui.set_min_width(ui.available_width().max(320.0) - 10.0);
            ui.label(egui::RichText::new(if table.is_empty() { tr(ui, "None").to_string() } else { table.clone() }).color(t.text));
        });
    } else {
        let table_response = egui::ComboBox::from_id_salt("pp_new_measure_table")
            .width(220.0)
            .selected_text(if table.is_empty() { tr(ui, "Select…").to_string() } else { table.clone() })
            .show_ui(ui, |ui| {
                for candidate in &tables {
                    ui.selectable_value(&mut table, candidate.clone(), candidate);
                }
            });
        table_response.response.labelled_by(table_label.id);
    }
    ui.add_space(2.0);
    let formula_label = ui.label(egui::RichText::new(tr(ui, "Formula")).small().color(t.text_dim));
    let width = ui.available_width().max(320.0);
    egui::Frame::NONE.fill(t.input_bg).stroke(Stroke::new(1.0, t.input_border)).corner_radius(3.0).inner_margin(4).show(ui, |ui| {
        if ui
            .add_sized(
                [width - 10.0, 70.0],
                egui::TextEdit::multiline(&mut formula).frame(egui::Frame::NONE).hint_text("SUM(Sales[Amount])").desired_rows(3),
            )
            .labelled_by(formula_label.id)
            .changed()
        {
            d.values.insert("newMeasureFormula".into(), json!(formula));
        }
    });
    ui.add_space(2.0);
    let format_label = ui.label(egui::RichText::new(tr(ui, "Format")).small().color(t.text_dim));
    if ui.add_sized([220.0, 23.0], egui::TextEdit::singleline(&mut format).hint_text("Currency")).labelled_by(format_label.id).changed() {
        d.values.insert("newMeasureFormat".into(), json!(format));
    }
    d.values.insert("newMeasureTable".into(), json!(table));
    d.values.insert("newMeasureName".into(), json!(name));
    d.values.insert("newMeasureFormula".into(), json!(formula));
    d.values.insert("newMeasureFormat".into(), json!(format));
    ui.add_space(4.0);
    let mut submit = false;
    ui.horizontal(|ui| {
        if accent_button(ui, if update { "Update" } else { "Add" }).clicked() {
            submit = true;
        }
        if ui.button(tr(ui, "Cancel")).clicked() {
            *close = true;
        }
    });
    if submit {
        let (mut opened, mut current) =
            (d.values.get("measureDialogModel").cloned().unwrap_or(Json::Null), d.values.get("model").cloned().unwrap_or(Json::Null));
        // View toggles refresh status without replacing the model's data.
        for value in [&mut opened, &mut current] {
            if let Some(entry) = value.as_object_mut() {
                entry.remove("view");
                entry.remove("implicit_measures");
            }
        }
        let model_changed = update && opened != current;
        let outcome = if model_changed {
            Err("The model changed while this draft was open. Reopen Update Measure.".to_string())
        } else if update {
            let target = d.values.get("measureDialogTarget").and_then(Json::as_str).unwrap_or("").to_string();
            if target.is_empty() {
                Err("Select a measure in the Calculation Area first.".to_string())
            } else {
                let mut params = Map::new();
                params.insert("name".into(), json!(target));
                // The revision check on the engine side rejects an edit against a replacement model
                // whose status looks the same as the one this draft was opened on.
                if let Some(revision) = d.values.get("measureDialogRevision").and_then(Json::as_u64) {
                    params.insert("revision".into(), json!(revision));
                }
                if !name.trim().is_empty() && name != target {
                    params.insert("new_name".into(), json!(name));
                }
                if !formula.trim().is_empty() {
                    params.insert("formula".into(), json!(formula.trim()));
                }
                let original_format = d.values.get("measureDialogOriginalFormat").and_then(Json::as_str).unwrap_or("");
                if format != original_format {
                    params.insert("format".into(), if format.trim().is_empty() { Json::Null } else { json!(format) });
                }
                app.session.run("dataModel.updateMeasure", Json::Object(params))
            }
        } else {
            let mut params = Map::new();
            params.insert("name".into(), json!(name));
            params.insert("formula".into(), json!(formula.trim()));
            if !table.trim().is_empty() {
                params.insert("table".into(), json!(table));
            }
            if !format.trim().is_empty() {
                params.insert("format".into(), json!(format));
            }
            if let Some(revision) = d.values.get("measureDialogRevision").and_then(Json::as_u64) {
                params.insert("revision".into(), json!(revision));
            }
            app.session.run("dataModel.addMeasure", Json::Object(params))
        };
        match outcome {
            Ok(status) => {
                let target = d.values.get("measureDialogTarget").and_then(Json::as_str).unwrap_or("");
                let (submitted, submitted_format) = power_pivot_submitted_measure(&status, update, target, &name);
                let index = status
                    .get("measures")
                    .and_then(Json::as_array)
                    .and_then(|measures| measures.iter().position(|measure| measure.get("name").and_then(Json::as_str) == Some(submitted.as_str())));
                d.values.insert("model".into(), status);
                d.values.insert("error".into(), json!(""));
                d.values.insert("resultKind".into(), json!(""));
                d.values.insert("resultText".into(), json!(""));
                d.values.insert("column".into(), json!(""));
                d.values.insert("columnIndex".into(), json!(-1));
                d.values.insert("implicitMeasure".into(), json!(""));
                d.values.insert("implicitTable".into(), json!(""));
                d.values.insert("implicitColumn".into(), json!(""));
                d.values.insert("measureIndex".into(), json!(index.map_or(-1, |index| index as i64)));
                d.values.insert("formatInput".into(), json!(submitted_format));
                d.values.insert("formula".into(), json!(if index.is_some() { power_pivot_measure_ref(&submitted) } else { String::new() }));
                d.result = None;
                *close = true;
            }
            Err(e) => {
                d.values.insert("error".into(), json!(crate::clean_error(&e)));
            }
        }
    }
    let error = d.values.get("error").and_then(Json::as_str).unwrap_or("").to_string();
    if !error.is_empty() {
        ui.label(egui::RichText::new(error).color(t.danger).small());
    }
}

/// A model value as the grid shows it: blank for null, Excel-style booleans, no trailing `.0`.
fn json_scalar_text(value: &Json) -> String {
    match value {
        Json::Null => String::new(),
        Json::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        Json::String(s) => s.clone(),
        Json::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else if let Some(f) = n.as_f64() {
                if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e15 { format!("{f:.0}") } else { f.to_string() }
            } else {
                n.to_string()
            }
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_formulas_quote_model_names_that_dax_needs_quoted() {
        let model = json!({
            "tables": [{"name":"Order Details","columns":[{"name":"Unit Price","type":"Double"},{"name":"Region","type":"String"}],
                        "rows":[[10,"East"]]}],
            "relationships": [],"measures": []
        });
        let formula = power_pivot_fill_template(&model, "SUM({table}[{numcol}])");
        assert_eq!(formula, "SUM('Order Details'[Unit Price])", "{formula}");
        // The generated text is accepted by the evaluator, not merely prettier than before.
        let mut session = gridcraft_engine::Session::new();
        session.execute("dataModel.load", json!({"json": model.to_string()})).expect("load");
        assert_eq!(session.execute("dataModel.evaluate", json!({"formula": formula})).expect("evaluate")["value"], 10.0);

        let plain = json!({"tables":[{"name":"Sales","columns":[{"name":"Amount","type":"Double"}],"rows":[]}]});
        assert_eq!(power_pivot_fill_template(&plain, "SUM({table}[{numcol}])"), "SUM(Sales[Amount])");
    }

    #[test]
    fn a_hidden_column_is_not_kept_as_the_grid_selection() {
        let view = json!({"columns":["Label"],"column_indexes":[1]});
        assert_eq!(power_pivot_visible_column(&view, "Key"), Some(("Label".to_string(), 1)));
        assert_eq!(power_pivot_visible_column(&view, "Label"), None, "a displayed column stays selected");
        let empty = json!({"columns":[],"column_indexes":[]});
        assert_eq!(power_pivot_visible_column(&empty, "Key"), Some((String::new(), -1)), "an empty view clears the selection");
    }

    #[test]
    fn filling_a_template_does_not_rescan_inserted_identifiers() {
        let model = json!({
            "tables": [{"name":"Orders[{numcol}]","columns":[{"name":"Amount","data_type":"Double"}]}],
            "measures": []
        });
        let formula = power_pivot_fill_template(&model, "SUM({table}[{numcol}])");
        assert_eq!(formula, format!("SUM({}{})", table_ref("Orders[{numcol}]"), column_ref("Amount")));
        assert!(formula.contains("Orders[{numcol}]"), "{formula}");
    }

    #[test]
    fn find_only_closes_on_a_row_the_paged_view_returned() {
        let view = json!({"row_numbers":[248,249,250]});
        assert!(power_pivot_view_shows_row(&view, 250));
        assert!(!power_pivot_view_shows_row(&view, 3));
    }

    #[test]
    fn an_update_draft_keeps_its_target_and_takes_the_submitted_format() {
        let status = json!({"measures":[{"name":"A","format":"Currency"},{"name":"B","format":"General"}]});
        assert_eq!(power_pivot_submitted_measure(&status, true, "A", "C"), ("C".to_string(), String::new()));
        assert_eq!(power_pivot_submitted_measure(&status, true, "A", ""), ("A".to_string(), "Currency".to_string()));
        assert_eq!(power_pivot_submitted_measure(&status, false, "", "New"), ("New".to_string(), String::new()));
        let added = json!({"measures":[{"name":"New","format":"Currency"}]});
        assert_eq!(power_pivot_submitted_measure(&added, false, "", "New"), ("New".to_string(), "Currency".to_string()));
        assert_eq!(
            power_pivot_submitted_measure(&status, true, " Total ", " Total "),
            (" Total ".to_string(), String::new()),
            "an unchanged imported name keeps its surrounding spaces"
        );
    }

    #[test]
    fn measure_references_escape_closing_brackets() {
        assert_eq!(power_pivot_measure_ref("A]B"), "[A]]B]");
        assert_eq!(power_pivot_bare_measure(&power_pivot_measure_ref("A]B")), Some("A]B".to_string()));
    }

    #[test]
    fn a_model_file_name_starting_with_a_brace_or_bracket_is_not_pasted_json() {
        assert!(model_box_is_json("{\"tables\": []}"), "a pasted document uses the JSON route");
        assert!(model_box_is_json("{not json"), "a malformed pasted document still reports a JSON error");
        assert!(!model_box_is_json("[model].json"), "a file name ending in .json stays on the path route");
        assert!(!model_box_is_json("{model}.json"));
        assert!(!model_box_is_json("model.json"));
        assert!(!model_box_is_json("C:\\models\\[model].json"));
    }

    #[test]
    fn static_labels_are_translated_at_the_shared_boundary() {
        assert_eq!(tr_lang(crate::i18n::Language::Es, "File"), "Archivo");
        assert_eq!(tr_lang(crate::i18n::Language::Es, "Close"), "Cerrar");
    }
}
