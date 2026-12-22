//! Opening a `.txt` or `.prn` file in the interface asks how its lines split first, with a preview
//! (#2553). A `.csv` opens straight away.

use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::{Session, core::CellRef, core::Value};
use gridcraft_ui_egui::{Inbox, Services, SheetApp};
use serde_json::json;

const REPORT: &str = "Item;Amount\r\nApple;1.234,50\r\n\"Plum; blue\";99,00\r\n";

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness(services: Services) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        SheetApp::new(session, services),
    );
    h.run_steps(4);
    h
}

/// Files with these names and texts in a fresh temp folder named after `tag`.
fn files(tag: &str, files: &[(&str, &str)]) -> (std::path::PathBuf, Vec<String>) {
    let dir = std::env::temp_dir().join(format!("gridcraft-text-import-ui-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let paths = files.iter().map(|(name, text)| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path.to_string_lossy().into_owned()
    });
    let paths = paths.collect();
    (dir, paths)
}

fn dialog(h: &Harness) -> Option<String> {
    h.state().dialog.as_ref().map(|d| d.name().to_string())
}

fn preview(h: &Harness) -> serde_json::Value {
    h.state().dialog.as_ref().and_then(|d| d.result.as_ref()).map(|r| r["read"]["preview"].clone()).unwrap_or_default()
}

fn cell(h: &Harness, a1: &str) -> Value {
    h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse(a1).unwrap())
}

#[test]
fn a_text_file_opens_with_the_settings_its_preview_shows() {
    let (dir, paths) = files("settings", &[("report.txt", REPORT)]);
    let mut h = harness(Services::default());
    h.state_mut().open_path(&paths[0]);
    h.run_steps(3);
    assert_eq!(dialog(&h).as_deref(), Some("textImport"));
    h.check_accessibility();
    h.get_by_label("Detected separator: Semicolon");
    assert_eq!(preview(&h)[1], json!(["Apple", "1.234,50"]));

    h.get_by_label("Comma (1,5)").click();
    h.run_steps(3);
    assert_eq!(preview(&h)[1], json!(["Apple", "1,234.50"]));
    // The keyboard is in the dialog: Enter is OK.
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(dialog(&h), None);
    assert_eq!((cell(&h, "B2"), cell(&h, "A3")), (Value::Number(1234.5), Value::text("Plum; blue")));
    assert_eq!(h.state().ui.recent.first(), Some(&paths[0]));

    // Already open: switched to, with nothing to ask.
    h.state_mut().open_path(&paths[0]);
    h.run_steps(3);
    assert_eq!(dialog(&h), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_separator_that_cant_split_is_said_and_keeps_the_dialog_open() {
    let (dir, paths) = files("bad", &[("report.txt", REPORT)]);
    let mut h = harness(Services::default());
    h.state_mut().open_path(&paths[0]);
    h.run_steps(6);
    // The Other box has the focus when the dialog opens, and typing in it chooses Other.
    assert!(h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Other separator:").is_focused());
    h.event(egui::Event::Text("||".into()));
    h.run_steps(3);
    assert!(h.query_by_label_contains("must be one character").is_some());
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(dialog(&h).as_deref(), Some("textImport"));
    assert_eq!(h.state().session.documents().len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn files_dropped_together_are_asked_about_in_turn() {
    let (dir, paths) = files("queue", &[("a.txt", "a1\tb1"), ("b.prn", "b1  b2"), ("c.csv", "c1,d1")]);
    let inbox: Inbox = Default::default();
    let mut h = harness(Services { inbox: Some(inbox.clone()), ..Default::default() });
    inbox.lock().unwrap().push(("d.txt".to_string(), b"d1\te1".to_vec()));
    for path in &paths {
        h.state_mut().open_path(path);
    }
    h.run_steps(3);
    let asked = |h: &Harness, key: &str| h.state().dialog.as_ref().and_then(|d| d.values.get(key).cloned());
    assert_eq!(asked(&h, "path"), Some(json!(paths[0])));
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    // A .prn starts with whole lines.
    assert_eq!((asked(&h, "path"), preview(&h)), (Some(json!(paths[1])), json!([["b1  b2"]])));
    h.get_by_label("   OK   ").click();
    h.run_steps(3);
    // The .csv opens without asking, then the file from the web picker or a drop on the page asks.
    assert_eq!(cell(&h, "B1"), Value::text("d1"));
    assert_eq!(asked(&h, "name"), Some(json!("d.txt")));
    h.get_by_label("   OK   ").click();
    h.run_steps(3);
    assert_eq!((dialog(&h), cell(&h, "B1")), (None, Value::text("e1")));
    let titles: Vec<String> = h.state().session.documents().iter().map(|d| d.title.clone()).collect();
    assert_eq!(titles, ["b.prn", "c.csv", "d.txt"], "the cancelled file didn't open");
    std::fs::remove_dir_all(dir).unwrap();
}
