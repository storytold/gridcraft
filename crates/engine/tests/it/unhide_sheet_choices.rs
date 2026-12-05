//! The Unhide dialog offers only hidden sheets: never visible ones, and never very-hidden ones.

use std::sync::Arc;

use gridcraft_engine::{Session, UiRequest, model::Visibility};
use serde_json::{Value, json};

/// A workbook with Sheet1 visible, `Hidden` hidden and `Secret` very hidden.
fn workbook() -> Session {
    let mut session = Session::new();
    session.new_workbook();
    for name in ["Hidden", "Secret"] {
        session.execute("home.insertSheet", json!({"name": name})).unwrap();
    }
    session.execute("sheet.hide", json!({"sheet": 1})).unwrap();
    let doc = session.doc_mut().unwrap();
    Arc::make_mut(&mut doc.wb).sheet_mut(2).unwrap().visibility = Visibility::VeryHidden;
    session.take_ui_requests();
    session
}

/// The sheet names the Unhide dialog was opened with, if it opened.
fn offered(session: &mut Session) -> Option<Value> {
    session.take_ui_requests().into_iter().find_map(|q| match q {
        UiRequest::Dialog(name, params) if name == "unhideSheet" => Some(params["sheets"].clone()),
        _ => None,
    })
}

#[test]
fn the_dialog_offers_hidden_sheets_but_not_visible_or_very_hidden_ones() {
    let mut session = workbook();
    session.execute("sheet.unhide", json!({})).unwrap();
    assert_eq!(offered(&mut session), Some(json!(["Hidden"])));
}

#[test]
fn only_very_hidden_sheets_left_reports_that_none_are_hidden() {
    let mut session = workbook();
    session.execute("sheet.unhide", json!({"sheet": 1})).unwrap();
    let err = session.execute("sheet.unhide", json!({})).unwrap_err();
    assert!(err.to_string().contains("No sheets are hidden."));
    assert_eq!(offered(&mut session), None);
}
