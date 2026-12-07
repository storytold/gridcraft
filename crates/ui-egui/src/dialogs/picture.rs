//! The From Picture preview: detected cells stay editable until Insert. Rows and columns can be
//! added or removed, the header row marked, and the destination cell chosen — corrections happen
//! before the workbook is touched, so Insert is the only edit and one Undo removes it.

use egui::{ScrollArea, TextEdit};

use super::show::ok_cancel;
use super::{Dialog, Json, SheetApp, json};

pub(super) fn from_picture(app: &SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let mut rows: Vec<Vec<String>> = d
        .values
        .get("rows")
        .and_then(Json::as_array)
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    row.as_array().map(|cells| cells.iter().map(|cell| cell.as_str().unwrap_or_default().to_string()).collect()).unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default();
    if rows.is_empty() {
        ui.label("No table was detected. Choose another picture from the Data tab.");
        ok_cancel(ui, confirm, open);
        return;
    }
    let mut header = d.values.get("header").and_then(Json::as_bool).unwrap_or(false);
    let mut at = d.values.get("at").and_then(Json::as_str).unwrap_or("A1").to_string();
    let mut width = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    for row in rows.iter_mut() {
        row.resize(width, String::new());
    }
    ui.horizontal(|ui| {
        ui.label("Insert at:");
        if ui.add(TextEdit::singleline(&mut at).desired_width(72.0)).changed() {
            d.values.insert("at".into(), json!(at.clone()));
        }
        if ui.checkbox(&mut header, "First row is a header").changed() {
            d.values.insert("header".into(), json!(header));
        }
    });
    ui.label(egui::RichText::new(format!("{} rows × {} columns detected. Edit any cell before inserting.", rows.len(), width)).small());
    ui.horizontal(|ui| {
        if ui.button("Add row").clicked() {
            rows.push(vec![String::new(); width]);
        }
        if ui.button("Remove last row").clicked() {
            rows.pop();
            if rows.is_empty() {
                rows.push(vec![String::new(); width]);
            }
        }
        if ui.button("Add column").clicked() {
            width += 1;
            for row in rows.iter_mut() {
                row.resize(width, String::new());
            }
        }
        if ui.button("Remove last column").clicked() && width > 1 {
            width -= 1;
            for row in rows.iter_mut() {
                row.truncate(width);
            }
        }
    });
    let row_height = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
    ScrollArea::both().max_height(320.0).show_rows(ui, row_height, rows.len(), |ui, range| {
        for ri in range {
            ui.horizontal(|ui| {
                ui.monospace(format!("{:>3}", ri + 1));
                for ci in 0..width {
                    let mut text = rows.get(ri).and_then(|row| row.get(ci)).cloned().unwrap_or_default();
                    let response =
                        ui.add(TextEdit::singleline(&mut text).id(ui.make_persistent_id(("fromPictureCell", ri, ci))).desired_width(if ci == 0 {
                            140.0
                        } else {
                            110.0
                        }));
                    if response.changed() {
                        if let Some(row) = rows.get_mut(ri) {
                            if row.len() <= ci {
                                row.resize(ci + 1, String::new());
                            }
                            row[ci] = text;
                        }
                    }
                }
            });
        }
    });
    // Trim wholly empty edges again: a row the person cleared is not data.
    while rows.last().is_some_and(|row| row.iter().all(String::is_empty)) {
        rows.pop();
    }
    while width > 1 && rows.iter().all(|row| row.get(width - 1).is_none_or(String::is_empty)) {
        width -= 1;
        for row in rows.iter_mut() {
            row.truncate(width);
        }
    }
    d.values
        .insert("rows".into(), Json::Array(rows.iter().map(|row| Json::Array(row.iter().take(width).map(|cell| json!(cell)).collect())).collect()));
    d.values.insert("header".into(), json!(header));
    d.values.insert("at".into(), json!(at));
    d.command = Some("data.insertPictureTable");
    let _ = app;
    ok_cancel(ui, confirm, open);
}

/// Where the local vision model lives and how to start its runtime. The app never downloads or
/// launches anything from here: the panel names the folder, shows the pinned files and gives the
/// llama.cpp command the person can run themselves.
pub(super) fn model_panel(app: &SheetApp, ui: &mut egui::Ui, _d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let dir = app.session.vision_model_dir.clone();
    let manifest = craft_ai_vlm::qwen3_vl_2b();
    ui.label("Data ▸ From Picture and Draw ▸ Ink to Math run a local Qwen3-VL model. The model and its runtime stay on this machine; nothing is downloaded at startup.");
    ui.add_space(6.0);
    match &dir {
        Some(dir) => {
            ui.horizontal(|ui| {
                ui.label("Model folder:");
                ui.monospace(dir.as_str());
            });
            {
                ui.label(format!("{} ({}, {})", manifest.name, manifest.license, bytes_label(manifest.total_bytes())));
                for file in &manifest.files {
                    ui.monospace(format!("  {}", file.name));
                }
            }
            let gguf = manifest.files.first().map(|f| f.name.clone()).unwrap_or_default();
            let projector = manifest.files.get(1).map(|f| f.name.clone()).unwrap_or_default();
            let command = format!("llama-server -m \"{dir}/{gguf}\" --mmproj \"{dir}/{projector}\" --host 127.0.0.1 --port 8080");
            ui.add_space(6.0);
            ui.label("Start the loopback server with:");
            ui.add(egui::Label::new(egui::RichText::new(&command).monospace()).wrap());
            ui.horizontal(|ui| {
                if ui.button("Copy command").clicked() {
                    ui.ctx().copy_text(command.clone());
                }
                if ui.button("Copy folder").clicked() {
                    ui.ctx().copy_text(dir.clone());
                }
            });
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    "The server must be running before recognition; the adapter checks the folder and its SHA-256 files before every request.",
                )
                .small(),
            );
        }
        None => {
            ui.label("No model folder is configured in this build.");
        }
    }
    ui.add_space(8.0);
    if ui.button("Close").clicked() {
        *open = false;
    }
    let _ = (confirm, app);
}

fn bytes_label(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}
