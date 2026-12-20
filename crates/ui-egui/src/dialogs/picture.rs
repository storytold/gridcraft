//! The From Picture preview: detected cells stay editable until Insert. Rows and columns can be
//! added or removed, the header row marked, and the destination cell chosen — corrections happen
//! before the workbook is touched, so Insert is the only edit and one Undo removes it.

use egui::{ScrollArea, TextEdit};

use super::show::ok_cancel;
use super::{Dialog, Json, SheetApp, json};

fn rows_from_values(d: &Dialog) -> Vec<Vec<String>> {
    d.values
        .get("rows")
        .and_then(Json::as_array)
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    row.as_array().map(|cells| cells.iter().map(|cell| cell.as_str().unwrap_or_default().to_string()).collect()).unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn from_picture(app: &SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let lang = app.ui.language;
    let mut rows = rows_from_values(d);
    if rows.is_empty() {
        ui.label(lang.tr("No table was detected. Choose another picture from the Data tab."));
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
        let label = ui.label(lang.tr("Insert at:"));
        ui.add(TextEdit::singleline(&mut at).desired_width(72.0)).labelled_by(label.id);
        if ui.checkbox(&mut header, lang.tr("First row is a header")).changed() {
            d.values.insert("header".into(), json!(header));
        }
    });
    let summary = lang
        .tr("{n} rows × {m} columns detected. Edit any cell before inserting.")
        .replace("{n}", &rows.len().to_string())
        .replace("{m}", &width.to_string());
    ui.label(egui::RichText::new(summary).small());
    ui.horizontal(|ui| {
        if ui.button(lang.tr("Add row")).clicked() {
            rows.push(vec![String::new(); width]);
        }
        if ui.button(lang.tr("Remove last row")).clicked() {
            rows.pop();
            if rows.is_empty() {
                rows.push(vec![String::new(); width]);
            }
        }
        if ui.button(lang.tr("Add column")).clicked() {
            width += 1;
            for row in rows.iter_mut() {
                row.resize(width, String::new());
            }
        }
        if ui.button(lang.tr("Remove last column")).clicked() && width > 1 {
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
                    let name = lang
                        .tr("Row {n}, column {col}")
                        .replace("{n}", &(ri + 1).to_string())
                        .replace("{col}", &gridcraft_engine::core::col_to_letters(ci as u32));
                    let response = ui
                        .add(TextEdit::singleline(&mut text).id(ui.make_persistent_id(("fromPictureCell", ri, ci))).desired_width(if ci == 0 {
                            140.0
                        } else {
                            110.0
                        }))
                        .accessible_name(name);
                    // Added rows and columns, and a row cleared for retyping, stay in the
                    // editable state until OK: only the submission copy is trimmed.
                    if response.changed()
                        && let Some(row) = rows.get_mut(ri)
                    {
                        if row.len() <= ci {
                            row.resize(ci + 1, String::new());
                        }
                        row[ci] = text;
                    }
                }
            });
        }
    });
    d.values
        .insert("rows".into(), Json::Array(rows.iter().map(|row| Json::Array(row.iter().take(width).map(|cell| json!(cell)).collect())).collect()));
    d.values.insert("header".into(), json!(header));
    d.values.insert("at".into(), json!(at));
    d.command = Some("data.insertPictureTable");
    ok_cancel(ui, confirm, open);
    // A controller batch injected before this preview was installed may contain Enter/OK; do
    // not let it confirm the uncommitted cells on the frame that opens them.
    if app.picture_confirm_blocked {
        *confirm = false;
    }
}

/// The rows OK sends: empty edges are trimmed here, not while the person edits, so unused cells
/// never reach the sheet but a row they just added is not lost before they can type in it.
pub(crate) fn submission_rows(d: &Dialog) -> Json {
    let mut rows = rows_from_values(d);
    while rows.last().is_some_and(|row| row.iter().all(String::is_empty)) {
        rows.pop();
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut keep = width;
    while keep > 0 && rows.iter().all(|row| row.get(keep - 1).is_none_or(String::is_empty)) {
        keep -= 1;
    }
    Json::Array(rows.iter().map(|row| Json::Array(row.iter().take(keep).map(|cell| json!(cell)).collect())).collect())
}

/// Where the local vision model lives and how to start its runtime. The app never downloads or
/// launches anything from here: the panel names the folder, shows the pinned files and gives the
/// llama.cpp command the person can run themselves.
pub(super) fn model_panel(app: &SheetApp, ui: &mut egui::Ui, _d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let lang = app.ui.language;
    let dir = app.session.vision_model_dir.clone();
    let manifest = craft_ai_vlm::qwen3_vl_2b();
    ui.label(lang.tr(
        "Data ▸ From Picture and Draw ▸ Ink to Math run a local Qwen3-VL model. The model and its runtime stay on this machine; nothing is downloaded at startup.",
    ));
    ui.add_space(6.0);
    match &dir {
        Some(dir) => {
            ui.horizontal(|ui| {
                ui.label(lang.tr("Model folder:"));
                ui.monospace(dir.as_str());
            });
            {
                ui.label(format!("{} ({}, {})", manifest.name, manifest.license, bytes_label(manifest.total_bytes())));
                for file in &manifest.files {
                    ui.monospace(format!("  {}", file.name));
                }
                ui.label(
                    egui::RichText::new(format!("{} {} (revision {})", lang.tr("Get the files from:"), manifest.source_url, manifest.revision))
                        .small(),
                );
            }
            let gguf = manifest.files.first().map(|f| f.name.clone()).unwrap_or_default();
            let projector = manifest.files.get(1).map(|f| f.name.clone()).unwrap_or_default();
            let command = format!(
                "llama-server -m {} --mmproj {} --host 127.0.0.1 --port 8080",
                shell_quote(&format!("{dir}/{gguf}")),
                shell_quote(&format!("{dir}/{projector}"))
            );
            ui.add_space(6.0);
            if cfg!(windows) {
                ui.label(lang.tr("Start the loopback server with (PowerShell):"));
            } else {
                ui.label(lang.tr("Start the loopback server with:"));
            }
            ui.add(egui::Label::new(egui::RichText::new(&command).monospace()).wrap());
            ui.horizontal(|ui| {
                if ui.button(lang.tr("Copy command")).clicked() {
                    ui.ctx().copy_text(command.clone());
                }
                if ui.button(lang.tr("Copy folder")).clicked() {
                    ui.ctx().copy_text(dir.clone());
                }
            });
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    lang.tr(
                        "The server must be running before recognition; the adapter checks the folder and its SHA-256 files before every request.",
                    ),
                )
                .small(),
            );
        }
        None => {
            ui.label(lang.tr("No model folder is configured in this build."));
        }
    }
    ui.add_space(8.0);
    if ui.button(lang.tr("Close")).clicked() {
        *open = false;
    }
    let _ = (confirm, app);
}

fn bytes_label(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

/// Quote one argument for the shell the person runs: spaces and quotes in a model folder must
/// reach llama-server unchanged. Windows names PowerShell in the panel: its single quotes keep
/// `$`, `%`, `&` and `|` literal, and a doubled `'` is a literal quote. POSIX shells use the same
/// single-quote form, with the POSIX escape for an embedded quote.
fn shell_quote(path: &str) -> String {
    if cfg!(windows) {
        // PowerShell treats ASCII and typographic single quotes as quote characters.
        format!(
            "'{}'",
            path.replace('\'', "''")
                .replace('\u{2018}', "\u{2018}\u{2018}")
                .replace('\u{2019}', "\u{2019}\u{2019}")
                .replace('\u{201A}', "\u{201A}\u{201A}")
                .replace('\u{201B}', "\u{201B}\u{201B}")
        )
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::shell_quote;

    #[cfg(not(windows))]
    #[test]
    fn model_paths_are_quoted_for_the_shell() {
        assert_eq!(shell_quote("/home/a $model/file.gguf"), "'/home/a $model/file.gguf'");
        assert_eq!(shell_quote("/home/a'b/file.gguf"), "'/home/a'\\''b/file.gguf'");
    }

    #[cfg(windows)]
    #[test]
    fn model_paths_are_quoted_for_powershell() {
        assert_eq!(shell_quote(r"C:\Users\a b\model.gguf"), r"'C:\Users\a b\model.gguf'");
        assert_eq!(shell_quote("C:\\a'b\\model.gguf"), r"'C:\a''b\model.gguf'");
        assert_eq!(shell_quote("C:\\a\u{2018}b\\model.gguf"), "'C:\\a\u{2018}\u{2018}b\\model.gguf'");
        assert_eq!(shell_quote("C:\\a\u{201A}b\\model.gguf"), "'C:\\a\u{201A}\u{201A}b\\model.gguf'");
        assert_eq!(shell_quote("C:\\a\u{201B}b\\model.gguf"), "'C:\\a\u{201B}\u{201B}b\\model.gguf'");
    }
}
