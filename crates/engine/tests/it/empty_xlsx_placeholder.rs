//! An empty on-disk XLSX is a placeholder for an explicit Save.

use gridcraft_engine::Session;
use serde_json::json;

#[test]
fn empty_xlsx_keeps_its_path_until_explicit_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("placeholder.XLSX");
    let name = path.to_str().unwrap();
    std::fs::write(&path, []).unwrap();

    let mut session = Session::new();
    let opened = session.execute("file.open", json!({"path": name})).unwrap();
    assert_eq!(opened["sheets"].as_array().unwrap().len(), 1);
    assert_eq!(session.doc().unwrap().path.as_deref(), Some(name));
    assert!(std::fs::read(&path).unwrap().is_empty());
    session.execute("cell.set", json!({"cell": "A1", "input": "saved"})).unwrap();
    assert!(std::fs::read(&path).unwrap().is_empty());
    session.execute("file.save", json!({})).unwrap();
    assert!(!std::fs::read(&path).unwrap().is_empty());

    let mut reopened = Session::new();
    reopened.execute("file.open", json!({"path": name})).unwrap();
    let value = reopened.execute("cell.get", json!({"cell": "A1"})).unwrap();
    assert_eq!(value["value"], "saved");
}

#[test]
fn only_existing_empty_xlsx_paths_use_the_placeholder() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new();
    let missing = dir.path().join("missing.xlsx");
    assert!(session.execute("file.open", json!({"path": missing.to_str().unwrap()})).is_err());
    for ext in ["xlsm", "txt", "xlsx"] {
        let path = dir.path().join(format!("input.{ext}"));
        let bytes: &[u8] = if ext == "xlsx" { b"not a workbook" } else { b"" };
        std::fs::write(&path, bytes).unwrap();
        let expected = gridcraft_engine::io::open_bytes(path.to_str().unwrap(), bytes).is_ok();
        assert_eq!(session.execute("file.open", json!({"path": path.to_str().unwrap()})).is_ok(), expected);
    }
    assert!(session.execute("file.open", json!({"name": "upload.xlsx", "base64": ""})).is_err());
}

#[test]
fn an_empty_xlsx_is_reported_to_callers_but_not_in_a_message_box() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("download.xlsx");
    std::fs::write(&path, []).unwrap();

    let mut session = Session::new();
    let opened = session.execute("file.open", json!({"path": path.to_str().unwrap()})).unwrap();
    let warnings = opened["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w == gridcraft_engine::io::EMPTY_PLACEHOLDER_NOTICE), "a headless caller learns the file was empty");
    assert!(
        !session.take_ui_requests().iter().any(|r| matches!(r, gridcraft_engine::UiRequest::Message(_))),
        "the window shows the new workbook without a message box"
    );
}
