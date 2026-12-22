use super::show::{form_fields, ok_cancel, separator_param};
use super::{Dialog, Field, Json, SheetApp, json, vec2};

/// Open Text File: how the lines of a `.txt` or `.prn` file split into cells, asked before it
/// opens. The file rides along in the values (`path` on the desktop, `name` and `base64` on the
/// web); OK runs `file.open` with the settings.
pub(super) fn text_import_form(params: &Json) -> Dialog {
    use Field::{Check, Choice, Note, Number, Text};
    let source = params["path"].as_str().or(params["name"].as_str()).unwrap_or_default();
    let path = std::path::Path::new(source);
    let file = path.file_name().and_then(std::ffi::OsStr::to_str).unwrap_or(source).to_string();
    // A .prn is laid out in columns of characters, which no separator splits.
    let whole_lines = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("prn"));
    let mut values = json!({
        "separator": if whole_lines { "none" } else { "auto" }, "other": "", "treatConsecutive": false,
        "textQualifier": "\"", "startRow": 1, "decimal": ".", "csvAsText": false,
    });
    for (key, value) in params.as_object().into_iter().flatten() {
        values[key.as_str()] = value.clone();
    }
    let fields = vec![
        Note(file),
        Choice {
            key: "separator",
            label: "Separator",
            options: vec![
                ("auto", "Detect"),
                ("comma", "Text to Columns|Comma"),
                ("semicolon", "Semicolon"),
                ("tab", "Tab"),
                ("space", "Space"),
                ("other", "Other"),
                ("none", "None (each line in one cell)"),
            ],
        },
        Text { key: "other", label: "Other separator:" },
        Check { key: "treatConsecutive", label: "Treat consecutive delimiters as one" },
        Choice {
            key: "textQualifier",
            label: "Quotes around text",
            options: vec![("\"", "Double quotes (\")"), ("'", "Single quotes (')"), ("none", "No quotes")],
        },
        Number { key: "startRow", label: "Start at line:" },
        Choice { key: "decimal", label: "Decimal separator", options: vec![(".", "Point (1.5)"), (",", "Comma (1,5)")] },
        Check { key: "csvAsText", label: "Keep every field as text" },
    ];
    Dialog::form("textImport", "Open Text File", "file.open", fields, values)
}

/// The `file.open` parameters for the dialog's values.
pub(super) fn text_import_params(d: &Dialog) -> Json {
    let mut p = Json::Object(d.values.clone());
    if let Some(m) = p.as_object_mut() {
        m.remove("separator");
        m.remove("other");
    }
    p["delimiter"] = json!(separator_param(d));
    // The number field holds a float, and a drag can take it below the first line.
    p["startRow"] = json!(d.values.get("startRow").and_then(Json::as_f64).unwrap_or(1.0).max(1.0) as u64);
    p
}

/// `file.previewText` for the current settings, run again only when one changes.
fn preview(app: &mut SheetApp, d: &mut Dialog) -> Json {
    // A picked file's bytes stay out of the key, which is built every frame.
    let picked = d.values.remove("base64");
    let mut params = text_import_params(d);
    let fresh = d.result.as_ref().is_some_and(|r| r["params"] == params);
    if !fresh {
        let key = params.clone();
        if let Some(b) = picked.as_ref().and_then(Json::as_str) {
            // Four characters hold three bytes; the preview reads no more than this.
            params["base64"] = json!(b.get(..(gridcraft_engine::io::PREVIEW_BYTES / 3 + 2) * 4).unwrap_or(b));
        }
        let read = app.session.run("file.previewText", params).unwrap_or_else(|e| json!({"error": crate::clean_error(&e)}));
        d.result = Some(json!({"params": key, "read": read}));
    }
    if let Some(b) = picked {
        d.values.insert("base64".into(), b);
    }
    d.result.as_ref().map(|r| r["read"].clone()).unwrap_or_default()
}

/// Draws the settings beside the first rows as they would be read.
pub(super) fn text_import(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let screen = ui.ctx().content_rect().size();
    // A small window scrolls the settings, so OK and Cancel stay in reach. The minimum shows the
    // dialog at its height at once, where it would grow to it over several frames.
    let height = (screen.y - 150.0).clamp(120.0, 540.0);
    ui.horizontal_top(|ui| {
        egui::ScrollArea::vertical()
            .id_salt("textImportSettings")
            .min_scrolled_height(height)
            .max_height(height)
            .show(ui, |ui| form_fields(app, ui, d));
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.set_width((screen.x - 400.0).clamp(150.0, 400.0));
            let read = preview(app, d);
            show_preview(ui, &read, separator_param(d) == "auto", height);
        });
    });
    ok_cancel(ui, confirm, open);
}

fn show_preview(ui: &mut egui::Ui, read: &Json, detecting: bool, height: f32) {
    let lang = crate::i18n::current(ui.ctx());
    let t = crate::theme::Tokens::get(ui.ctx());
    let rows = read["preview"].as_array().map(Vec::as_slice).unwrap_or_default();
    let detected = match read["delimiter"].as_str().filter(|_| detecting) {
        Some(",") => Some("Text to Columns|Comma"),
        Some(";") => Some("Semicolon"),
        Some("\t") => Some("Tab"),
        _ => None,
    };
    let status = match (read["error"].as_str(), detected) {
        (Some(e), _) => lang.tr_error(e).to_string(),
        (None, _) if rows.is_empty() => lang.tr("No rows to show.").to_string(),
        (None, Some(name)) => format!("{} {}", lang.tr("Detected separator:"), lang.tr(name)),
        (None, None) => lang.tr("Preview").to_string(),
    };
    let status = ui.label(egui::RichText::new(status).strong());
    // The preview changes away from the setting that has the focus, so its summary is announced.
    ui.ctx().accesskit_node_builder(status.id, |node| node.set_live(egui::accesskit::Live::Polite));
    for warning in read["warnings"].as_array().into_iter().flatten().filter_map(Json::as_str).take(3) {
        ui.label(egui::RichText::new(warning).small());
    }
    egui::Frame::new().fill(t.input_bg).stroke(egui::Stroke::new(1.0, t.input_border)).inner_margin(4).show(ui, |ui| {
        egui::ScrollArea::both().id_salt("textImportPreview").max_height(height - 80.0).auto_shrink([false, true]).show(ui, |ui| {
            egui::Grid::new("textImportRows").striped(true).spacing(vec2(14.0, 2.0)).show(ui, |ui| {
                for row in rows {
                    for field in row.as_array().into_iter().flatten().filter_map(Json::as_str).take(40) {
                        ui.label(field.chars().take(40).collect::<String>());
                    }
                    ui.end_row();
                }
            });
        });
    });
}
