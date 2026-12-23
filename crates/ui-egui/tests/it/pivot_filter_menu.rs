//! The item lists under a PivotTable's field buttons: beside its report filters and on its row and
//! column headers. They pick the items shown, by mouse and by keyboard, and OK runs `pivot.filter`.

use egui::accesskit::{Role, Toggled};
use egui::{Event, Key, Modifiers, PointerButton};
use egui_kittest::kittest::{NodeT, Queryable};
use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_ui_egui::grid;
use serde_json::{Value as Json, json};

type Harness = egui_kittest::Harness<'static, gridcraft_ui_egui::SheetApp>;

/// Sellers Ana (10), Berta (20) and Carla (40) over two regions. The report's filter on Seller is
/// at E1:F1, its header at E3 and its grand total at F6.
fn report() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    let rows = json!([["Seller", "Region", "Sales"], ["Ana", "North", 10], ["Berta", "North", 20], ["Carla", "South", 40]]);
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    let p = json!({"source": "Sheet1!A1:C4", "destination": "Sheet1!E3", "rows": ["Region"], "values": ["Sales"], "filters": ["Seller"]});
    s.execute("insert.pivotTable", p).unwrap();
    s.execute("selection.set", json!({"cell": "F1"})).unwrap();
    s
}

fn harness(s: Session) -> Harness {
    crate::support::harness(s, 4)
}

fn key(h: &mut Harness, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers });
    }
    h.run_steps(3);
}

fn write(h: &mut Harness, text: &str) {
    h.input_mut().events.push(Event::Text(text.into()));
    h.run_steps(3);
}

fn click_button(h: &mut Harness, cell: &str) {
    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    let geo = grid::Geo::new(sh, app.grid.rect.unwrap(), app.view().scroll);
    let pos = grid::filter_button_rect(&geo, sh, CellRef::parse(cell).unwrap()).center();
    h.input_mut().events.push(Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(2);
    }
}

/// Clicks an item's box.
fn tick(h: &mut Harness, label: &str) {
    h.get_by_role_and_label(Role::CheckBox, label).click();
    h.run_steps(3);
}

fn click_ok(h: &mut Harness, label: &str) {
    h.get_by_role_and_label(Role::Button, label).click();
    h.run_steps(3);
}

/// The report's grand total, wherever its last row is.
fn total(h: &Harness, label_col: &str, value_col: &str) -> String {
    let row = (1..20).find(|r| text(h, &format!("{label_col}{r}")) == "Grand Total").expect("a grand total row");
    text(h, &format!("{value_col}{row}"))
}

fn is_open(h: &Harness) -> bool {
    h.state().grid.pivot_filter.is_some()
}

fn text(h: &Harness, cell: &str) -> String {
    h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap()).display()
}

fn selected(h: &Harness, field: &str) -> Option<Vec<String>> {
    let pt = &h.state().session.active().unwrap().wb.active().unwrap().pivots[0];
    pt.filters.iter().find(|f| f.source_col == field).and_then(|f| f.selected.clone())
}

#[test]
fn a_report_filter_is_set_and_cleared_with_the_mouse() {
    let mut h = harness(report());
    assert_eq!([text(&h, "F1"), total(&h, "E", "F")], ["(All)", "70"]);
    click_button(&mut h, "F1");
    assert!(is_open(&h), "the button opens the list and the click that opened it doesn't close it");
    h.check_accessibility();
    tick(&mut h, "(All)");
    tick(&mut h, "Ana");
    tick(&mut h, "Carla");
    click_ok(&mut h, "OK");
    assert!(!is_open(&h));
    assert_eq!(selected(&h, "Seller"), Some(vec!["Ana".to_string(), "Carla".to_string()]));
    assert_eq!([text(&h, "F1"), total(&h, "E", "F")], ["(Multiple Items)", "50"]);

    click_button(&mut h, "F1");
    assert_eq!(h.get_by_label("Berta").accesskit_node().toggled(), Some(Toggled::False), "the list shows the filter in force");
    tick(&mut h, "(All)");
    click_ok(&mut h, "OK");
    assert_eq!(selected(&h, "Seller"), None, "every item ticked is no filter");
    assert_eq!(total(&h, "E", "F"), "70");
}

#[test]
fn a_filter_is_set_from_the_keyboard_alone() {
    let mut h = harness(report());
    key(&mut h, Key::ArrowDown, Modifiers::ALT);
    assert!(is_open(&h), "Alt+Down on the filter's cell opens its list");
    write(&mut h, "bert");
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert!(!is_open(&h));
    assert_eq!([text(&h, "F1"), total(&h, "E", "F")], ["Berta", "20"], "Enter in the search box keeps what it found");

    // A second search replaces the filter, or adds to it when asked.
    key(&mut h, Key::ArrowDown, Modifiers::ALT);
    write(&mut h, "carl");
    tick(&mut h, "Add to the current filter");
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(selected(&h, "Seller"), Some(vec!["Berta".to_string(), "Carla".to_string()]));
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "F1", "no key reached the grid");
}

#[test]
fn arrows_walk_the_list_and_space_ticks() {
    let mut h = harness(report());
    key(&mut h, Key::ArrowDown, Modifiers::ALT);
    key(&mut h, Key::ArrowDown, Modifiers::NONE);
    assert!(h.get_by_label("Ana").accesskit_node().is_focused(), "Down goes from the search box to the first item");
    key(&mut h, Key::ArrowDown, Modifiers::NONE);
    assert!(h.get_by_label("Berta").accesskit_node().is_focused());
    key(&mut h, Key::Space, Modifiers::NONE);
    assert_eq!(h.get_by_label("Berta").accesskit_node().toggled(), Some(Toggled::False));
    key(&mut h, Key::ArrowUp, Modifiers::NONE);
    key(&mut h, Key::ArrowUp, Modifiers::NONE);
    write(&mut h, "x");
    assert!(h.query_by_label("No matches").is_some(), "Up from the first item goes back to the search box");
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert!(is_open(&h), "nothing found is no filter: Enter waits");
    key(&mut h, Key::Escape, Modifiers::NONE);
    assert!(!is_open(&h));
    assert_eq!([text(&h, "F1"), total(&h, "E", "F")], ["(All)", "70"], "Esc changes nothing");
}

#[test]
fn the_far_end_of_a_list_of_thousands_is_reached() {
    let mut s = Session::new();
    s.new_workbook();
    let mut rows = vec![json!(["Client", "Sales"])];
    rows.extend((0..5000).map(|i| json!([format!("Client {i:04}"), 1])));
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    let p = json!({"source": "Sheet1!A1:B5001", "destination": "Sheet1!E3", "values": ["Sales"], "filters": ["Client"]});
    s.execute("insert.pivotTable", p).unwrap();
    s.execute("selection.set", json!({"cell": "F1"})).unwrap();
    let mut h = harness(s);
    key(&mut h, Key::ArrowDown, Modifiers::ALT);
    assert!(h.query_by_label("Client 4999").is_none(), "only the rows in view exist");
    key(&mut h, Key::ArrowDown, Modifiers::NONE);
    key(&mut h, Key::End, Modifiers::NONE);
    assert!(h.get_by_label("Client 4999").accesskit_node().is_focused(), "End scrolls to the last item and focuses it");
    key(&mut h, Key::Space, Modifiers::NONE);
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(selected(&h, "Client").map(|v| v.len()), Some(4999));
}

/// The view follows a report that a filter leaves above the rows in view, and stays otherwise.
#[test]
fn the_view_follows_a_report_that_got_shorter() {
    let mut s = Session::new();
    s.new_workbook();
    let rows: Vec<Json> = std::iter::once(json!(["Client", "Sales"])).chain((1..=400).map(|n| json!([format!("C{n:03}"), n]))).collect();
    s.execute("range.setValues", json!({"range": "A1", "values": rows})).unwrap();
    let p = json!({"source": "Sheet1!A1:B401", "destination": "Report!A1", "rows": ["Client"], "values": ["Sales"]});
    s.execute("home.insertSheet", json!({"name": "Report"})).unwrap();
    s.execute("insert.pivotTable", p).unwrap();
    s.execute("view.freezePanes", json!({"cell": "A2"})).unwrap();
    let mut h = harness(s);
    let far = h.state().session.active().unwrap().wb.active().unwrap().row_top(50) as f32;
    let filter = |h: &mut Harness, search: &str| {
        h.state_mut().view_mut().unwrap().scroll.y = far;
        h.run_steps(3);
        click_button(h, "A1");
        write(h, search);
        key(h, Key::Enter, Modifiers::NONE);
        h.state().view().scroll.y
    };
    assert_eq!(filter(&mut h, "9"), far, "76 rows are left, some of them in view");
    assert_eq!(filter(&mut h, "C007"), 0.0, "the one row left is under the frozen ones");
    assert_eq!(text(&h, "A2"), "C007");
}

#[test]
fn a_row_header_filters_its_field() {
    let mut h = harness(report());
    click_button(&mut h, "E3");
    tick(&mut h, "South");
    click_ok(&mut h, "OK");
    assert_eq!(selected(&h, "Region"), Some(vec!["North".to_string()]));
    assert_eq!([text(&h, "E4"), text(&h, "F4"), text(&h, "F5")], ["North", "30", "30"]);
}

/// Workbooks made in Excel often repeat a PivotTable's name on every sheet: each button filters
/// its own report.
#[test]
fn a_button_filters_its_own_report_among_reports_of_the_same_name() {
    let mut s = report();
    let p: Json = json!({"source": "Sheet1!A1:C4", "destination": "Sheet1!K3", "rows": ["Region"], "values": ["Sales"], "filters": ["Seller"]});
    s.execute("insert.pivotTable", p).unwrap();
    let doc = s.active_mut().unwrap();
    for pt in &mut std::sync::Arc::make_mut(&mut doc.wb).sheet_mut(0).unwrap().pivots {
        pt.name = "Sales report".into();
    }
    let mut h = harness(s);
    click_button(&mut h, "L1");
    tick(&mut h, "Ana");
    click_ok(&mut h, "OK");
    assert_eq!([total(&h, "E", "F"), total(&h, "K", "L")], ["70", "60"]);
}

/// Adding nothing to the filter leaves the items it already shows, so OK stays on.
#[test]
fn ok_goes_by_the_whole_choice_when_adding_to_the_filter() {
    let mut s = report();
    s.execute("pivot.filter", json!({"field": "Seller", "selected": ["Ana", "Berta"]})).unwrap();
    let mut h = harness(s);
    click_button(&mut h, "F1");
    write(&mut h, "Carla");
    tick(&mut h, "Add to the current filter");
    tick(&mut h, "Carla");
    click_ok(&mut h, "OK");
    assert!(!is_open(&h));
    assert_eq!(selected(&h, "Seller"), Some(vec!["Ana".to_string(), "Berta".to_string()]));
}

#[test]
fn the_list_closes_when_its_report_or_source_changes_under_it() {
    let mut h = harness(report());
    click_button(&mut h, "F1");
    h.run_steps(5);
    assert!(is_open(&h), "it stays while nothing changes");
    for changes in [
        vec![("pivot.filter", json!({"field": "Seller", "selected": ["Ana"]}))],
        vec![("cell.set", json!({"cell": "A3", "input": "Dora"})), ("pivot.refresh", json!({}))],
        // The new report takes the id of the deleted one.
        vec![
            ("pivot.delete", json!({})),
            ("insert.pivotTable", json!({"source": "Sheet1!A1:C4", "destination": "Sheet1!E3", "rows": ["Seller"], "values": ["Sales"]})),
        ],
    ] {
        if !is_open(&h) {
            click_button(&mut h, "F1");
        }
        assert!(is_open(&h));
        for (command, params) in &changes {
            h.state_mut().session.execute(command, params.clone()).unwrap();
        }
        h.run_steps(2);
        assert!(!is_open(&h), "{changes:?}");
    }
}

/// Opening the list enters the cell's draft, so Enter and Esc are the list's.
#[test]
fn a_draft_is_entered_before_the_list_opens() {
    let mut h = harness(report());
    h.state_mut().session.execute("selection.set", json!({"cell": "I1"})).unwrap();
    h.run_steps(2);
    write(&mut h, "note");
    assert!(h.state().editor.is_some());
    click_button(&mut h, "F1");
    assert_eq!(text(&h, "I1"), "note");
    assert!(is_open(&h) && h.state().editor.is_none());
    write(&mut h, "ana");
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(selected(&h, "Seller"), Some(vec!["Ana".to_string()]));
}
