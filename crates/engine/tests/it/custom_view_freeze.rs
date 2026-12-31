use gridcraft_engine::Session;
use serde_json::json;

fn freeze(s: &Session) -> Option<(u32, u32)> {
    s.doc().unwrap().wb.active().unwrap().freeze
}

#[test]
fn showing_a_custom_view_restores_its_frozen_panes() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("view.freezePanes", json!({"cell": "B2"})).unwrap();
    s.execute("view.customViews", json!({"save": "Frozen"})).unwrap();
    s.execute("view.unfreezePanes", json!({})).unwrap();
    assert_eq!(freeze(&s), None);
    s.execute("view.customViews", json!({"show": "Frozen"})).unwrap();
    assert_eq!(freeze(&s), Some((1, 1)));
}

#[test]
fn showing_an_unfrozen_custom_view_clears_current_panes() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("view.customViews", json!({"save": "Plain"})).unwrap();
    s.execute("view.freezePanes", json!({"cell": "B2"})).unwrap();
    s.execute("view.customViews", json!({"show": "Plain"})).unwrap();
    assert_eq!(freeze(&s), None);
}

/// #5884: a view opens the sheet it was saved on, wherever that is among the tabs by then, and
/// leaves the others alone.
#[test]
fn a_custom_view_stays_with_its_sheet() {
    let saved = || {
        let mut s = Session::new();
        s.new_workbook();
        for name in ["Two", "Three"] {
            s.execute("home.insertSheet", json!({"name": name})).unwrap();
        }
        s.execute("sheet.activate", json!({"sheet": "Two"})).unwrap();
        s.execute("view.freezePanes", json!({"cell": "B2"})).unwrap();
        s.execute("view.customViews", json!({"save": "Mine"})).unwrap();
        s.execute("view.unfreezePanes", json!({})).unwrap();
        s
    };
    let shown_on = |s: &mut Session| {
        s.execute("view.customViews", json!({"show": "Mine"})).unwrap();
        let wb = &s.doc().unwrap().wb;
        let frozen: Vec<_> = wb.sheets.iter().filter(|sh| sh.freeze.is_some()).map(|sh| sh.name.clone()).collect();
        (wb.active().unwrap().name.clone(), frozen)
    };
    let two = ("Two".to_string(), vec!["Two".to_string()]);
    for (command, params) in [
        ("home.insertSheet", json!({"name": "New", "before": 0})),
        ("sheet.move", json!({"sheet": "Two", "to": 0})),
        ("sheet.move", json!({"sheet": "Sheet1", "to": 2})),
        ("sheet.move", json!({"sheet": "Two", "to": 0, "copy": true})),
        ("home.deleteSheet", json!({"sheet": "Sheet1", "confirm": true})),
    ] {
        let mut s = saved();
        s.execute(command, params.clone()).unwrap();
        assert_eq!(shown_on(&mut s), two, "{command} {params}");
    }
    let mut s = saved();
    s.execute("home.deleteSheet", json!({"sheet": "Two", "confirm": true})).unwrap();
    assert_eq!(s.execute("view.customViews", json!({})).unwrap(), json!({}), "goes with its sheet");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(shown_on(&mut s), two, "and comes back with it");
}
