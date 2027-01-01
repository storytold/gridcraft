//! Data › From Web in the window: the address step looks a page up, its Navigator loads the table
//! that was chosen, a failed look-up keeps what was typed, and a workbook from a file fetches
//! nothing until the person allows its sites, in the notice or in the Queries & Connections pane.
//! The fetcher is a fake: no test touches the network.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use egui::accesskit::{Role, Toggled};
use egui::{Event, Key, Modifiers, vec2};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_engine::web::WebResponse;
use gridcraft_engine::{DocState, Session, Target, Trust};
use gridcraft_ui_egui::control::ControlRequest;
use gridcraft_ui_egui::{Services, SheetApp};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

/// The address of the fake page. What follows the `?` stands for a private key.
const RATES: &str = "https://example.com/rates?key=SECRET";

/// A page with two tables; `eur` is the one value a later fetch changes.
fn page(eur: &str) -> String {
    format!(
        r#"<html><body>
<table id="rates"><tr><th>Date</th><th>EUR</th></tr><tr><td>2026-01-02</td><td>{eur}</td></tr></table>
<table id="cities"><tr><th>City</th><th>People</th></tr><tr><td>Lund</td><td>95000</td></tr><tr><td>Ystad</td><td>30000</td></tr></table>
</body></html>"#
    )
}

/// The services of an app whose fetcher answers the fake page's address with the page (EUR 11.1)
/// and fails any other, and the number of fetches it was asked for. At an address that ends in
/// `even` both tables have one row.
fn services() -> (Services, Arc<AtomicUsize>) {
    let fetched = Arc::new(AtomicUsize::new(0));
    let count = fetched.clone();
    let services = Services {
        fetch_web: Some(Arc::new(move |url: &str| {
            count.fetch_add(1, Ordering::SeqCst);
            if url.starts_with("https://example.com/rates") {
                let mut body = page("11.1");
                if url.ends_with("even") {
                    body = body.replace("<tr><td>Ystad</td><td>30000</td></tr>", "");
                }
                Ok(WebResponse { content_type: "text/html".into(), body: body.into_bytes() })
            } else {
                Err("the site answered 404".into())
            }
        })),
        ..Services::default()
    };
    (services, fetched)
}

/// An app with the fake fetcher ([`services`]).
fn harness(session: Session) -> (Harness, Arc<AtomicUsize>) {
    let (services, fetched) = services();
    let app = crate::common::prepare(SheetApp::new(session, services));
    (crate::common::harness_with(crate::common::builder().with_size(vec2(1200.0, 800.0)), app, 4), fetched)
}

/// Runs `n` frames and returns what was announced in them.
fn steps(h: &mut Harness, n: usize) -> Vec<String> {
    let mut announced = vec![];
    for _ in 0..n {
        h.step();
        announced.extend(craft_ui::runtime::frame::take_output(&h.ctx).announcements);
    }
    announced
}

/// Runs frames until `done`, giving the fetcher's thread time to answer, and returns what was
/// announced meanwhile.
fn until(h: &mut Harness, what: &str, done: impl Fn(&Harness) -> bool) -> Vec<String> {
    let mut announced = vec![];
    for _ in 0..2000 {
        announced.extend(steps(h, 1));
        if done(h) {
            return announced;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("never happened: {what}");
}

fn dialog_name(h: &Harness) -> Option<&str> {
    h.state().dialog.as_ref().map(|d| d.name.as_str())
}

fn dialog_value(h: &Harness, key: &str) -> serde_json::Value {
    h.state().dialog.as_ref().and_then(|d| d.values.get(key)).cloned().unwrap_or_default()
}

/// A cell of the workbook at `book` in the session, whichever is shown.
fn cell_of(h: &Harness, book: usize, sheet: usize, a1: &str) -> Value {
    h.state().session.documents()[book].wb.sheet(sheet).unwrap().value(CellRef::parse(a1).unwrap())
}

fn cell(h: &Harness, sheet: usize, a1: &str) -> Value {
    h.state().session.active().unwrap().wb.sheet(sheet).unwrap().value(CellRef::parse(a1).unwrap())
}

fn shown(h: &Harness, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

/// Whether the Queries & Connections pane is open beside the sheet.
fn pane_open(h: &Harness) -> bool {
    h.state().grid.pane.as_deref() == Some("connections")
}

/// The name of what has the keyboard focus.
fn focused(h: &Harness) -> String {
    h.query_all_by(|n| n.is_focused()).find_map(|n| n.accesskit_node().label()).unwrap_or_default()
}

/// Whether the active workbook may fetch from the site of each of its connections.
fn allowed(h: &mut Harness) -> Vec<bool> {
    let web = h.state_mut().session.run("data.webConnections", json!({})).unwrap();
    web["connections"].as_array().unwrap().iter().map(|c| c["allowed"] == json!(true)).collect()
}

/// A second connection, to another site, joins the active workbook (an undo can do that).
fn add_other_site(h: &mut Harness) {
    add_site(h, "Other", "https://example.org/a.csv");
}

/// A connection like the first one, to `url`, joins the active workbook.
fn add_site(h: &mut Harness, name: &str, url: &str) {
    let book = Arc::make_mut(&mut h.state_mut().session.active_mut().unwrap().wb);
    let mut other = book.web_connections[0].clone();
    (other.name, other.url, other.table_id) = (name.into(), url.into(), None);
    book.web_connections.push(other);
}

/// A connection to a third site that is refreshed by hand only.
fn add_manual_site(session: &mut Session) {
    let book = Arc::make_mut(&mut session.active_mut().unwrap().wb);
    let mut manual = book.web_connections[0].clone();
    (manual.name, manual.url, manual.table_id) = ("Manual".into(), "https://example.net/b.csv".into(), None);
    (manual.refresh_on_open, manual.interval_minutes) = (false, 0);
    book.web_connections.push(manual);
}

/// Shows the sheet the rates table is on, with the active cell in the table.
fn select_the_table(h: &mut Harness) {
    h.state_mut().run("sheet.activate", json!({"sheet": 1})).unwrap();
    h.state_mut().run("selection.set", json!({"range": "A2"})).unwrap();
    h.run_steps(2);
}

/// Alt (F10), then the letters of a key tip sequence.
fn key_tips(h: &mut Harness, sequence: &str) {
    h.key_press(Key::F10);
    h.run_steps(2);
    letters(h, sequence);
}

/// More letters of a key tip sequence under way.
fn letters(h: &mut Harness, letters: &str) {
    for letter in letters.chars() {
        let key = Key::from_name(&letter.to_string()).unwrap();
        h.input_mut().events.extend([
            Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE },
            Event::Text(letter.to_ascii_lowercase().to_string()),
            Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE },
        ]);
        h.run_steps(2);
    }
}

/// Types `address` into From Web's address step, which has the focus, and presses Enter.
fn look_up(h: &mut Harness, address: &str) {
    h.input_mut().events.push(Event::Text(address.into()));
    h.step();
    h.key_press(Key::Enter);
}

/// A workbook that got the page's rates table (EUR 10.8) from the fake address, saved and opened
/// again as a file from anyone: its connection is there, and its site is not allowed.
fn reopened(refresh_on_open: bool) -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.web.host = true;
    s.execute("data.fromWeb", json!({"url": RATES, "table": "rates", "name": "Rates", "refreshOnOpen": refresh_on_open})).unwrap();
    let jobs = s.take_web_jobs();
    s.deliver_web(jobs[0].id, Ok(WebResponse { content_type: "text/html".into(), body: page("10.8").into_bytes() })).unwrap().result.unwrap();
    let bytes = gridcraft_xlsx::write_xlsx(&s.active().unwrap().wb).unwrap();
    let (book, _) = gridcraft_xlsx::read_xlsx(&bytes).unwrap();
    let mut t = Session::new();
    t.add_document(DocState::new(book, None, "Rates".into(), Trust::FromFile));
    t
}

#[test]
fn the_keyboard_alone_looks_an_address_up_and_loads_the_table_it_chose_without_fetching_again() {
    let mut s = Session::new();
    s.new_workbook();
    let (mut h, fetched) = harness(s);
    h.state_mut().run_or_alert("data.fromWeb", json!({}));
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::TextInput, "URL:").is_focused(), "the address field, named by its label, has the focus at first");

    look_up(&mut h, "example.com/rates");
    let mut said = until(&mut h, "the look-up ends", |h| !dialog_value(h, "pick").is_null());
    said.extend(steps(&mut h, 2));
    assert_eq!(dialog_name(&h), Some("webNavigator"), "what was found is shown in the Navigator");
    assert!(said.iter().any(|a| a.contains('2')), "the two tables found are announced: {said:?}");
    assert_eq!(dialog_value(&h, "url"), json!("https://example.com/rates"), "the address is the one that was looked up");
    assert!(h.state().session.active().unwrap().wb.web_connections.is_empty(), "looking up imports nothing");
    assert!(shown(&h, "fetch from example.com"), "the site a load allows is named before Load");

    // Tab reaches the list of tables, where Down chooses the second one and Enter loads it.
    let in_list = |h: &Harness| h.query_all_by_role(Role::ListBox).chain(h.query_all_by_role(Role::ListBoxOption)).any(|n| n.is_focused());
    for _ in 0..6 {
        if in_list(&h) {
            break;
        }
        h.key_press(Key::Tab);
        h.run_steps(2);
    }
    assert!(in_list(&h), "Tab reaches the tables");
    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    assert_eq!(dialog_value(&h, "table"), json!("cities"));
    h.key_press(Key::Enter);
    h.run_steps(3);

    let app = h.state();
    assert!(app.dialog.is_none() && app.message.is_none(), "the load closes the dialog: {:?}", app.message);
    let book = &app.session.active().unwrap().wb;
    let (at, table) = book.sheets.iter().enumerate().find_map(|(i, sh)| sh.tables.first().map(|t| (i, t))).expect("a table came in");
    let columns: Vec<&str> = table.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(columns, ["City", "People"], "the table chosen is the one loaded");
    assert_eq!(cell(&h, at, "A3"), Value::text("Ystad"));
    let connection = &book.web_connections[0];
    assert!(connection.interval_minutes == 0 && !connection.refresh_on_open, "a new connection refreshes by hand only");
    assert_eq!(fetched.load(Ordering::SeqCst), 1, "the load used the page the look-up fetched");
}

#[test]
fn a_look_up_that_fails_says_why_in_the_dialog_and_keeps_what_was_typed() {
    let mut s = Session::new();
    s.new_workbook();
    let (mut h, fetched) = harness(s);
    h.state_mut().run_or_alert("data.fromWeb", json!({}));
    h.run_steps(3);
    look_up(&mut h, "example.com/moved");
    let said = until(&mut h, "the look-up fails", |h| shown(h, "404"));
    assert!(said.iter().any(|a| a.contains("404")), "the reason is announced: {said:?}");
    assert!(h.state().message.is_none(), "no message box covers the dialog");
    assert_eq!(dialog_name(&h), Some("fromWeb"), "the address step stays");
    assert_eq!(dialog_value(&h, "url"), json!("https://example.com/moved"), "the address stays for another try");
    // Enter looks the address up again.
    h.key_press(Key::Enter);
    until(&mut h, "the second look-up", |_| fetched.load(Ordering::SeqCst) == 2);
    assert!(h.state().dialog.is_some() && h.state().session.active().unwrap().wb.web_connections.is_empty());
}

#[test]
fn enter_held_down_since_the_look_up_does_not_load_and_back_returns_to_the_address() {
    let mut s = Session::new();
    s.new_workbook();
    let (mut h, fetched) = harness(s);
    h.state_mut().run_or_alert("data.fromWeb", json!({}));
    h.run_steps(3);
    h.input_mut().events.push(Event::Text("example.com/rates".into()));
    h.step();
    let hold = |h: &mut Harness| {
        h.input_mut().events.push(Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.step();
    };
    for _ in 0..2000 {
        hold(&mut h);
        if !dialog_value(&h, "pick").is_null() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(!dialog_value(&h, "pick").is_null(), "the look-up ended");
    for _ in 0..5 {
        hold(&mut h);
    }
    assert!(dialog_name(&h) == Some("webNavigator") && h.state().session.active().unwrap().wb.web_connections.is_empty());
    h.input_mut().events.push(Event::Key { key: Key::Enter, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE });
    h.step();

    h.get_by_role_and_label(Role::Button, "Back").click();
    h.run_steps(3);
    assert_eq!(dialog_name(&h), Some("fromWeb"), "Back returns to the address");
    assert_eq!(dialog_value(&h, "url"), json!("https://example.com/rates"), "which is still there");
    assert_eq!(fetched.load(Ordering::SeqCst), 1, "going back fetches nothing");
}

#[test]
fn a_reopened_workbook_that_refreshes_by_itself_fetches_nothing_until_its_notice_allows_the_site() {
    let (mut h, fetched) = harness(reopened(true));
    h.run_steps(6);
    let notice = h.state().notice.clone().expect("the workbook asks before it fetches");
    assert!(notice.text.contains("example.com") && !notice.text.contains("SECRET"), "the notice names the site only: {}", notice.text);
    assert_eq!(fetched.load(Ordering::SeqCst), 0, "showing the notice fetches nothing");
    assert_eq!(cell(&h, 1, "B2"), Value::text("10.8"));

    // Allow, named after the site it is for and pressed with the keyboard.
    h.get_by_role_and_label(Role::Button, "Allow example.com").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    until(&mut h, "the refresh after Allow", |h| cell(h, 1, "B2") == Value::text("11.1"));
    assert!(h.state().notice.is_none(), "the notice is done once the site is allowed");
    assert_eq!(fetched.load(Ordering::SeqCst), 1);
    // The keyboard is back in the sheet.
    let active = |h: &Harness| h.state().session.active().unwrap().selection.active;
    let before = active(&h);
    h.key_press(Key::ArrowDown);
    h.run_steps(2);
    assert_ne!(active(&h), before, "an arrow key moves in the sheet after Allow");
    // Allow was an answer, not a dismissal: a site that waits later is offered too.
    add_other_site(&mut h);
    h.run_steps(3);
    let text = h.state().notice.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert!(text.contains("example.org"), "the new site is offered: {text}");

    // Dismissed, the notice stays away and nothing is allowed.
    let (mut h, fetched) = harness(reopened(true));
    h.run_steps(6);
    h.get_by_role_and_label(Role::Button, "Dismiss").click();
    h.run_steps(6);
    assert!(h.state().notice.is_none());
    assert_eq!((fetched.load(Ordering::SeqCst), cell(&h, 1, "B2")), (0, Value::text("10.8")));
}

#[test]
fn the_pane_shows_a_connection_by_its_site_and_allows_refreshes_and_deletes_it() {
    let mut session = reopened(false);
    add_manual_site(&mut session);
    let (mut h, fetched) = harness(session);
    h.run_steps(6);
    assert!(h.state().notice.is_none(), "nothing refreshes by itself, so nothing is asked");

    h.state_mut().run_or_alert("data.queriesConnections", json!({}));
    h.run_steps(3);
    assert!(pane_open(&h) && h.state().dialog.is_none(), "the connections are in a pane beside the sheet, not in a dialog");
    assert!(shown(&h, "example.com"), "the site is shown");
    assert!(!shown(&h, "SECRET") && !shown(&h, "key="), "the address is not");
    let refresh = |h: &Harness| h.get_by_role_and_label(Role::Button, "Refresh: Rates").accesskit_node().is_disabled();
    assert!(refresh(&h), "a site that is not allowed can't be refreshed");
    assert!(focused(&h).starts_with("Rates"), "the pane opens with the focus on its first connection, not on an Allow: {}", focused(&h));

    // Each site has its own Allow, named after it. A site that takes another's row while its
    // Allow is held down is not allowed by the release, and neither is the one that was pressed.
    let at = h.get_by_role_and_label(Role::Button, "Allow example.com").rect().center();
    let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    h.input_mut().events.extend([Event::PointerMoved(at), button(true)]);
    h.step();
    add_site(&mut h, "Early", "https://a.example/c.csv");
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::Button, "Allow a.example").rect().contains(at), "the new site's Allow is under the pointer now");
    h.input_mut().events.push(button(false));
    h.run_steps(3);
    assert_eq!(allowed(&mut h), [false, false, false], "the press began on another site's Allow");

    // A click allows its site only.
    h.get_by_role_and_label(Role::Button, "Allow example.com").click();
    let said = steps(&mut h, 3);
    assert!(said.iter().any(|a| a.contains("example.com")), "what was allowed is announced: {said:?}");
    assert_eq!(allowed(&mut h), [true, false, false], "the other sites still wait");
    assert!(h.query_by_role_and_label(Role::Button, "Allow example.com").is_none() && shown(&h, "Allow example.net"));
    assert!(!refresh(&h), "Allow lets the connection refresh");
    assert!(focused(&h).starts_with("Rates"), "the focus Allow had goes to the connection, not to the next Allow: {}", focused(&h));
    assert_eq!(fetched.load(Ordering::SeqCst), 0, "allowing a connection that refreshes by hand fetches nothing");

    // Enter on a connection, and a double-click on it, open its Properties.
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(dialog_name(&h), Some("connectionProperties"), "Enter on the connection");
    h.key_press(Key::Escape);
    h.run_steps(3);
    let at = h.get_by(|n| n.label().is_some_and(|l| l.starts_with("Rates,"))).rect().left_top() + vec2(60.0, 14.0);
    // On its words, where a person points; both clicks at once, so the harness's clock can't part them.
    h.input_mut().events.push(Event::PointerMoved(at));
    h.step();
    for pressed in [true, false, true, false] {
        h.input_mut().events.push(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
    }
    h.run_steps(3);
    assert_eq!(dialog_name(&h), Some("connectionProperties"), "a double-click on the connection");
    h.key_press(Key::Escape);
    h.run_steps(3);

    h.get_by_role_and_label(Role::Button, "Refresh: Rates").click();
    let mut said = until(&mut h, "the refresh", |h| cell(h, 1, "B2") == Value::text("11.1"));
    said.extend(steps(&mut h, 3));
    assert!(said.iter().any(|a| a.starts_with("Rates:")), "how the refresh went is announced: {said:?}");
    assert_eq!(fetched.load(Ordering::SeqCst), 1);

    // The connection's context menu has the same actions as its buttons.
    h.get_by(|n| n.label().is_some_and(|l| l.starts_with("Rates,"))).click_secondary();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Properties…").click();
    h.run_steps(3);
    assert_eq!(dialog_name(&h), Some("connectionProperties"));
    h.key_press(Key::Escape);
    h.run_steps(3);
    assert!(h.state().dialog.is_none());

    h.get_by_role_and_label(Role::Button, "Delete: Rates").click();
    let said = steps(&mut h, 3);
    assert_eq!(h.state().session.active().unwrap().wb.web_connections.len(), 2);
    assert_eq!(cell(&h, 1, "B2"), Value::text("11.1"), "the table keeps its data");
    assert!(said.iter().any(|a| a.contains("Rates")), "the deletion is announced: {said:?}");
    assert!(focused(&h).starts_with("Manual"), "the focus the deleted connection had goes to what is left: {}", focused(&h));

    // Dragged as narrow as it goes, the pane keeps each Allow inside it.
    let heading = |h: &Harness| h.get_by_role_and_label(Role::Heading, "Connections").rect().left();
    let wide = heading(&h);
    let (edge, far) = (egui::pos2(wide - 10.0, 400.0), egui::pos2(1190.0, 400.0));
    let press_at = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    for event in [Event::PointerMoved(edge), press_at(edge, true), Event::PointerMoved(far), press_at(far, false)] {
        h.input_mut().events.push(event);
        h.run_steps(2);
    }
    let (allow, close) = (h.get_by_role_and_label(Role::Button, "Allow example.net").rect(), h.get_by_role_and_label(Role::Button, "Close").rect());
    assert!(heading(&h) > wide + 100.0, "the pane is narrower: {wide} to {}", heading(&h));
    assert!(
        allow.left() >= heading(&h) && allow.right() <= close.right(),
        "Allow is inside the pane: {allow:?}, and its close button ends at {close:?}"
    );
    // The pane's close button is found by its name.
    h.get_by_role_and_label(Role::Button, "Close").click();
    h.run_steps(2);
    assert!(!pane_open(&h));
}

#[test]
fn the_refresh_all_menu_refreshes_and_shows_the_connection_that_fills_the_selected_cell() {
    let (mut h, fetched) = harness(reopened(false));
    h.state_mut().ui.ribbon_tab = "Data".into();
    h.state_mut().session.run("data.allowConnections", json!({"sites": ["https://example.com"]})).unwrap();
    h.state_mut().run("sheet.activate", json!({"sheet": 0})).unwrap();
    h.run_steps(6);
    h.get_by_role_and_label(Role::Button, "Refresh All options").click();
    h.run_steps(3);
    let (one, properties) = ("Refresh", "Connection Properties…");
    // An item of the menu: the button with this name in the column Connection Properties… is in.
    fn item<'a>(h: &'a Harness, label: &'a str) -> egui_kittest::Node<'a> {
        let column = h.get_by_role_and_label(Role::Button, "Connection Properties…").rect().left();
        h.query_all_by_role_and_label(Role::Button, label).find(|n| (n.rect().left() - column).abs() < 1.0).expect("the menu item")
    }
    let off = |h: &Harness, label: &str| item(h, label).accesskit_node().is_disabled();
    assert!(off(&h, one) && off(&h, properties), "no connection fills the selected cell");
    // With a PivotTable at the cell, Refresh is for it; Connection Properties stays a connection's.
    let (table, sheet) = {
        let book = &h.state().session.active().unwrap().wb;
        (book.sheets[1].tables[0].name.clone(), book.sheets[0].name.clone())
    };
    let report = json!({"source": table, "sheet": 0, "destination": format!("{sheet}!F1"), "values": ["EUR"]});
    h.state_mut().run("insert.pivotTable", report).unwrap();
    h.state_mut().run("sheet.activate", json!({"sheet": 0})).unwrap();
    h.state_mut().run("selection.set", json!({"cell": "F1"})).unwrap();
    h.run_steps(3);
    assert!(!off(&h, one) && off(&h, properties), "a PivotTable is at the selected cell");
    item(&h, one).click();
    h.run_steps(3);
    assert!(h.state().message.is_none() && fetched.load(Ordering::SeqCst) == 0, "the PivotTable was refreshed: {:?}", h.state().message);
    h.get_by_role_and_label(Role::Button, "Refresh All options").click();
    h.run_steps(3);
    select_the_table(&mut h);
    assert!(!off(&h, one) && !off(&h, properties), "one fills this cell");
    h.get_by_role_and_label(Role::Button, properties).click();
    h.run_steps(3);
    assert!(dialog_name(&h) == Some("connectionProperties") && shown(&h, "example.com"), "the properties of the cell's connection");
    h.key_press(Key::Escape);
    h.run_steps(3);

    // By key tips: Alt, A, R opens the menu with its letters, and R refreshes the cell's connection.
    key_tips(&mut h, "AR");
    assert!(!off(&h, one), "the menu is open");
    assert_eq!(fetched.load(Ordering::SeqCst), 0);
    letters(&mut h, "R");
    until(&mut h, "the refresh", |h| cell(h, 1, "B2") == Value::text("11.1"));
    assert_eq!(fetched.load(Ordering::SeqCst), 1);
    assert!(h.query_by_role_and_label(Role::Button, properties).is_none(), "the menu closed");
}

#[test]
fn refresh_settings_are_in_properties_off_at_first_and_fetch_and_allow_nothing_by_themselves() {
    let (mut h, fetched) = harness(reopened(false));
    h.run_steps(6);
    h.state_mut().run_or_alert("data.queriesConnections", json!({}));
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Properties…: Rates").click();
    h.run_steps(3);
    assert_eq!(dialog_name(&h), Some("connectionProperties"));
    assert!(shown(&h, "example.com") && !shown(&h, "SECRET"), "Properties shows the site, not the address");
    let on = |h: &Harness, label: &str| h.get_by_role_and_label(Role::CheckBox, label).accesskit_node().toggled() == Some(Toggled::True);
    let (every, on_open) = ("Refresh every", "Refresh data when opening the file");
    assert!(!on(&h, every) && !on(&h, on_open), "a connection refreshes by itself only once the person says so");

    // Enter on Cancel is Cancel: what was ticked is not saved.
    h.get_by_role_and_label(Role::CheckBox, every).click();
    h.run_steps(2);
    h.get_by(|n| n.role() == Role::Button && n.label().is_some_and(|l| l.trim() == "Cancel")).focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(h.state().dialog.is_none(), "Enter on Cancel closes the dialog");
    assert_eq!(h.state().session.active().unwrap().wb.web_connections[0].interval_minutes, 0, "and saves nothing");
    h.get_by_role_and_label(Role::Button, "Properties…: Rates").click();
    h.run_steps(3);

    for label in [every, on_open] {
        h.get_by_role_and_label(Role::CheckBox, label).click();
        h.run_steps(2);
    }
    // The minutes are typed, and Enter in the field is the dialog's OK.
    h.get_by_label("Minutes between refreshes").focus();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.input_mut().events.push(Event::Text("5".into()));
    h.step();
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().dialog.is_none() && h.state().message.is_none(), "{:?}", h.state().message);
    let connection = h.state().session.active().unwrap().wb.web_connections[0].clone();
    assert_eq!((connection.interval_minutes, connection.refresh_on_open), (5, true), "what was typed and ticked is what is saved");

    // The settings allow nothing and fetch nothing: the workbook now asks, naming the site.
    h.run_steps(6);
    assert_eq!((allowed(&mut h), fetched.load(Ordering::SeqCst)), (vec![false], 0));
    let text = h.state().notice.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert!(text.contains("example.com") && !text.contains("SECRET"), "the site is named before it can be allowed: {text}");
}

#[test]
fn allow_covers_only_the_sites_the_person_was_shown() {
    let mut session = reopened(true);
    add_manual_site(&mut session);
    let (mut h, fetched) = harness(session);
    h.run_steps(6);
    // Found by its name in the command search, Allow shows the sites first.
    h.state_mut().run_or_alert("data.allowConnections", json!({}));
    h.run_steps(3);
    assert!(pane_open(&h), "the pane names the sites");
    assert_eq!(allowed(&mut h), [false, false]);
    h.state_mut().grid.pane = None;
    // The notice stays with its workbook while another one is shown.
    let said = h.state().notice.as_ref().map(|n| n.text.clone());
    h.state_mut().run("file.new", json!({})).unwrap();
    h.run_steps(3);
    assert!(h.state().notice.is_none());
    h.state_mut().run("window.activate", json!({"index": 0})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().notice.as_ref().map(|n| n.text.clone()), said, "the notice is still there");

    // Another site joins the workbook just as Allow is clicked: the notice the person read
    // didn't name it, so the click allows nothing.
    h.get_by_role_and_label(Role::Button, "Allow example.com").click();
    add_other_site(&mut h);
    h.run_steps(3);
    assert_eq!(allowed(&mut h), [false, false, false], "the click was for a notice that didn't name the new site");
    // The notice names both now: the sites of the connections that refresh by themselves. The one
    // refreshed by hand didn't ask, and is not named. A notice with several sites allows none of
    // them: its button opens the pane, where each site has an Allow of its own.
    let text = h.state().notice.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert!(text.contains("example.com") && text.contains("example.org") && !text.contains("example.net") && !text.contains("SECRET"), "{text}");
    h.state_mut().grid.pane = None;
    h.run_steps(3);
    let allows: Vec<String> =
        h.query_all_by_role(Role::Button).filter_map(|n| n.accesskit_node().label()).filter(|l| l.starts_with("Allow")).collect();
    assert!(allows.is_empty(), "no Allow for several sites at once: {allows:?}");
    h.get_by_role_and_label(Role::Button, "Queries & Connections…").click();
    h.run_steps(3);
    assert!(pane_open(&h) && h.state().notice.is_some(), "the pane opens, and the question stays");
    assert_eq!(allowed(&mut h), [false, false, false], "opening the pane allows nothing");
    h.get_by_role_and_label(Role::Button, "Allow example.org").click();
    h.run_steps(3);
    assert_eq!(allowed(&mut h), [false, false, true]);
    // One site is left to ask about: the notice's Allow is that site's.
    h.state_mut().grid.pane = None;
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Allow example.com").click();
    h.run_steps(3);
    assert_eq!(allowed(&mut h), [true, false, true], "the site refreshed by hand was not asked about, and is not allowed");
    assert!(h.state().notice.is_none());
    until(&mut h, "the refresh that waited for Allow", |_| fetched.load(Ordering::SeqCst) > 0);
}

#[test]
fn an_offer_answered_in_one_window_goes_from_the_workbooks_other_window() {
    let (mut h, _) = harness(reopened(true));
    h.run_steps(6);
    let first = h.state().session.active_window().unwrap();
    assert!(h.state().notice.is_some());
    h.state_mut().run("view.newWindow", json!({})).unwrap();
    h.run_steps(6);
    assert!(h.state().notice.is_some(), "the workbook's second window offers too");

    h.get_by_role_and_label(Role::Button, "Allow example.com").click();
    h.run_steps(3);
    assert_eq!(allowed(&mut h), [true]);
    // The first window is drawn without being made the window in front.
    h.state_mut().show_window(first);
    assert!(h.state().notice.is_none(), "the first window doesn't go on asking what was answered");
}

/// Sends `method` through the control channel and runs frames as the desktop app does, with the
/// input it queues going through the raw input hook, then runs a few frames more. The person's
/// input `first`, if any, arrives in the same frame as the agent's last, ahead of it.
fn agent(h: &mut Harness, method: &str, params: serde_json::Value, first: &[Event]) {
    let (tx, rx) = std::sync::mpsc::channel();
    h.state_mut().control_rx = Some(rx);
    let presses = params["count"].as_u64().unwrap_or(1) as usize;
    let (request, _reply) = ControlRequest::new(method, params);
    tx.send(request).unwrap();
    // The frames that take the input, and a few more.
    let mut left = 2 + presses + first.len();
    for _ in 0..100 {
        let (ctx, mut raw) = (h.ctx.clone(), egui::RawInput::default());
        if h.state().synthetic.len() == 1 {
            raw.events.extend(first.iter().cloned());
        }
        h.state_mut().raw_input_hook(&ctx, &mut raw);
        h.input_mut().events.append(&mut raw.events);
        h.step();
        left -= usize::from(h.state().synthetic.is_empty());
        if left == 0 {
            return;
        }
    }
    panic!("the input was never taken");
}

#[test]
fn an_agent_that_clicks_or_presses_the_buttons_itself_allows_and_fetches_nothing() {
    let (mut h, fetched) = harness(reopened(true));
    h.state_mut().ui.ribbon_tab = "Data".into();
    h.run_steps(6);
    let refused = |h: &Harness| shown(h, "control channel");
    // The refusal is read and put away: the next one is its own.
    let forget = |h: &mut Harness| {
        h.state_mut().message = None;
        if let Some(d) = h.state_mut().dialog.as_mut() {
            d.values.remove("error");
        }
        h.run_steps(2);
        assert!(!refused(h));
    };
    let click = |h: &mut Harness, label: &str, count: u32, first: &[Event]| {
        let at = h.get_by_role_and_label(Role::Button, label).rect().center();
        agent(h, "ui.click", json!({"x": at.x, "y": at.y, "count": count}), first);
        assert!(refused(h), "{label} {count} {first:?}");
        forget(h);
    };
    // A key pressed while `label` has the focus, or the dialog's default button when there is none.
    let press = |h: &mut Harness, label: Option<&str>, key: &str| {
        if let Some(label) = label {
            h.get_by_role_and_label(Role::Button, label).focus();
            h.run_steps(2);
        }
        agent(h, "ui.key", json!({"key": key}), &[]);
        assert!(refused(h), "{label:?} {key}");
        forget(h);
    };

    // Allow in the notice: by click, also when the person double-clicks a cell just then, and by key.
    let at = egui::pos2(500.0, 500.0);
    let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    for first in [vec![], vec![button(true), button(false), button(true), button(false)]] {
        click(&mut h, "Allow example.com", 1, &first);
        assert!(h.state().notice.is_some());
    }
    h.state_mut().cancel_edit();
    h.run_steps(2);
    for key in ["Space", "Enter"] {
        press(&mut h, Some("Allow example.com"), key);
        assert!(h.state().notice.is_some());
    }
    // Allow in the Queries & Connections pane, by clicks and by key.
    h.state_mut().notice = None;
    h.state_mut().run_or_alert("data.queriesConnections", json!({}));
    h.run_steps(3);
    for count in [1, 4] {
        click(&mut h, "Allow example.com", count, &[]);
    }
    for key in ["Space", "Enter"] {
        press(&mut h, Some("Allow example.com"), key);
    }
    assert_eq!((allowed(&mut h), fetched.load(Ordering::SeqCst)), (vec![false], 0));

    // The person allows the site, and the refresh the workbook wanted when it opened runs. Every
    // later fetch is the person's to start too: Refresh in the pane and Refresh All in the ribbon.
    h.get_by_role_and_label(Role::Button, "Allow example.com").click();
    until(&mut h, "the refresh after Allow", |h| cell(h, 1, "B2") == Value::text("11.1"));
    h.run_steps(3);
    let before = fetched.load(Ordering::SeqCst);
    click(&mut h, "Refresh: Rates", 1, &[]);
    press(&mut h, Some("Refresh: Rates"), "Enter");
    // Refresh in the Refresh All menu, for the connection at the selected cell: by click and by key.
    select_the_table(&mut h);
    for by_key in [false, true] {
        h.get_by_role_and_label(Role::Button, "Refresh All options").click();
        h.run_steps(3);
        if by_key {
            press(&mut h, Some("Refresh"), "Enter");
        } else {
            click(&mut h, "Refresh", 1, &[]);
        }
    }
    let refresh_all =
        h.get_by(|n| n.role() == Role::Button && n.label().is_some_and(|l| l.split_whitespace().eq(["Refresh", "All"]))).rect().center();
    agent(&mut h, "ui.click", json!({"x": refresh_all.x, "y": refresh_all.y}), &[]);
    assert!(refused(&h), "Refresh All");
    forget(&mut h);
    h.run_steps(10);
    assert_eq!(fetched.load(Ordering::SeqCst), before, "none of them fetched");

    // OK in From Web's address step, by click and by key.
    h.state_mut().open_dialog("fromWeb", json!({"url": RATES}));
    h.run_steps(3);
    // With an error shown already, the refusal doesn't move the button.
    h.state_mut().dialog.as_mut().unwrap().values.insert("error".into(), json!("An error"));
    h.run_steps(3);
    click(&mut h, "OK", 1, &[]);
    press(&mut h, None, "Enter");
    h.run_steps(10);
    assert_eq!((dialog_name(&h), fetched.load(Ordering::SeqCst)), (Some("fromWeb"), before), "nothing was looked up");
    // The person's own click right after still counts; the agent can't load what it found.
    h.get_by_role_and_label(Role::Button, "OK").click();
    until(&mut h, "the look-up", |h| !dialog_value(h, "pick").is_null());
    h.run_steps(2);
    click(&mut h, "Load", 1, &[]);
    press(&mut h, None, "Enter");
    assert_eq!(dialog_name(&h), Some("webNavigator"));
    assert_eq!(h.state().session.active().unwrap().wb.web_connections.len(), 1, "nothing was loaded");
}

/// An agent's request, as the app runs it for one.
fn asks(h: &mut Harness, method: &str, params: serde_json::Value) {
    let ctx = h.ctx.clone();
    let roots = gridcraft_engine::file_access::AutomationRoots::none();
    gridcraft_engine::file_access::confine(Some(&roots), || {
        gridcraft_ui_egui::control::handle(h.state_mut(), &ctx, method, &params);
    });
    h.run_steps(3);
}

fn mouse(at: egui::Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

/// The pointer goes to the button named `label` and the mouse button goes down on it, as under a
/// hand. Returns where.
fn press_on(h: &mut Harness, label: &str) -> egui::Pos2 {
    let at = h.get_by_role_and_label(Role::Button, label).rect().center();
    for event in [Event::PointerMoved(at), mouse(at, true)] {
        h.input_mut().events.push(event);
        h.step();
    }
    at
}

/// The mouse button comes up at `at`, where the button named `label` still is.
fn let_go_on(h: &mut Harness, at: egui::Pos2, label: &str) {
    assert_eq!(h.get_by_role_and_label(Role::Button, label).rect().center(), at, "{label} stayed under the pointer");
    let_go(h, at);
}

/// The mouse button comes up at `at`.
fn let_go(h: &mut Harness, at: egui::Pos2) {
    h.input_mut().events.push(mouse(at, false));
    h.run_steps(3);
}

/// A click of the pointer on the button named `label`, as a hand on the mouse makes it.
fn point_at(h: &mut Harness, label: &str) {
    let at = press_on(h, label);
    let_go(h, at);
}

/// Puts the keyboard focus in From Web's address field.
fn to_address(h: &mut Harness) {
    h.get_by_role_and_label(Role::TextInput, "URL:").focus();
    h.run_steps(2);
}

#[test]
fn an_address_the_person_did_not_type_is_looked_up_by_a_click_on_ok_and_not_by_enter() {
    let mut s = Session::new();
    s.new_workbook();
    let (mut h, fetched) = harness(s);
    let enter = |h: &mut Harness| {
        h.key_press(Key::Enter);
        h.run_steps(3);
    };
    let looked_up = |h: &Harness| dialog_value(h, "lookedUp");
    let noted = |h: &Harness| shown(h, "filled in for you");
    let address = "https://example.com/rates";

    // The agent opens From Web with an address in it. Enter looks nothing up, in the field or on
    // OK, and the dialog says what does; the person's click on OK looks it up.
    asks(&mut h, "ui.dialog", json!({"name": "fromWeb", "url": address}));
    enter(&mut h);
    assert!(looked_up(&h).is_null() && noted(&h), "Enter leaves an address the person didn't type");
    h.get_by_role_and_label(Role::Button, "OK").focus();
    h.run_steps(2);
    enter(&mut h);
    h.key_press(Key::Space);
    h.run_steps(3);
    assert!(dialog_name(&h) == Some("fromWeb") && looked_up(&h).is_null(), "also with the focus on OK");
    point_at(&mut h, "OK");
    until(&mut h, "the look-up a click on OK starts", |h| dialog_name(h) == Some("webNavigator"));
    assert_eq!(dialog_value(&h, "url"), json!(address));
    h.run_steps(2);

    // The click looked it up that once. Back at the address step it is still one the person
    // didn't type, and it stays one when they add to it or take from it.
    h.get_by_role_and_label(Role::Button, "Back").click();
    h.run_steps(3);
    enter(&mut h);
    assert!(dialog_name(&h) == Some("fromWeb") && noted(&h) && looked_up(&h).is_null(), "Back keeps it one");
    to_address(&mut h);
    h.input_mut().events.push(Event::Text("3".into()));
    h.run_steps(2);
    let added = dialog_value(&h, "url");
    enter(&mut h);
    assert!(added != json!(address) && noted(&h) && looked_up(&h).is_null(), "adding to it keeps it one: {added}");
    to_address(&mut h);
    h.key_press(Key::Backspace);
    h.run_steps(2);
    let trimmed = dialog_value(&h, "url");
    enter(&mut h);
    assert!(trimmed != added && noted(&h) && looked_up(&h).is_null(), "taking from it keeps it one: {trimmed}");
    assert!(dialog_name(&h) == Some("fromWeb") && fetched.load(Ordering::SeqCst) == 1, "only the click fetched");

    // Emptied, the field is the person's. Undo doesn't bring the address back, and Enter looks up
    // what they type then.
    to_address(&mut h);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(2);
    h.key_press(Key::Backspace);
    h.run_steps(2);
    assert!(dialog_value(&h, "url") == json!("") && !noted(&h), "an emptied field is the person's");
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(2);
    assert_eq!(dialog_value(&h, "url"), json!(""), "undo doesn't bring the address back");
    look_up(&mut h, "example.com/rates?3");
    until(&mut h, "the look-up Enter starts", |h| dialog_name(h) == Some("webNavigator"));
    assert_eq!(dialog_value(&h, "url"), json!("https://example.com/rates?3"), "what the person typed is looked up");

    // A look-up that fails leaves the address one the person didn't type: Enter doesn't try it again.
    asks(&mut h, "ui.dialog", json!({"name": "fromWeb", "url": "https://example.com/moved"}));
    point_at(&mut h, "OK");
    until(&mut h, "the look-up fails", |h| shown(h, "404"));
    let tried = fetched.load(Ordering::SeqCst);
    enter(&mut h);
    assert!(noted(&h) && !shown(&h, "Looking up"), "Enter leaves it after a look-up that failed");
    for _ in 0..20 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(fetched.load(Ordering::SeqCst), tried, "and fetches nothing");

    // The agent sets the address the person typed, or types one itself: Enter leaves both.
    h.state_mut().dialog = None;
    h.state_mut().run_or_alert("data.fromWeb", json!({}));
    h.run_steps(3);
    h.input_mut().events.push(Event::Text("example.com/mine".into()));
    h.run_steps(2);
    asks(&mut h, "ui.dialog.set", json!({"field": "url", "value": address}));
    enter(&mut h);
    assert!(dialog_value(&h, "url") == json!(address) && looked_up(&h).is_null(), "the agent set it");
    h.state_mut().dialog = None;
    h.state_mut().run_or_alert("data.fromWeb", json!({}));
    h.run_steps(3);
    agent(&mut h, "ui.text", json!({"text": address}), &[]);
    h.run_steps(10);
    enter(&mut h);
    assert!(dialog_value(&h, "url") == json!(address) && looked_up(&h).is_null(), "the agent typed it");

    // The person opens From Web anew: undo in the empty field doesn't bring the address back.
    h.state_mut().dialog = None;
    h.run_steps(2);
    h.state_mut().run_or_alert("data.fromWeb", json!({}));
    h.run_steps(3);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.run_steps(2);
    assert_eq!(dialog_value(&h, "url"), json!(""), "the address of a dialog that was closed");

    // The person looks their own address up, and the agent changes the address the Navigator
    // holds: Back brings it to the address step as one the person didn't type.
    h.state_mut().dialog = None;
    h.state_mut().run_or_alert("data.fromWeb", json!({}));
    h.run_steps(3);
    look_up(&mut h, "example.com/rates");
    until(&mut h, "the person's own look-up", |h| dialog_name(h) == Some("webNavigator"));
    h.run_steps(2);
    let other = "https://example.com/rates?2";
    asks(&mut h, "ui.dialog.set", json!({"field": "url", "value": other}));
    h.get_by_role_and_label(Role::Button, "Back").click();
    h.run_steps(3);
    enter(&mut h);
    assert!(dialog_name(&h) == Some("fromWeb") && dialog_value(&h, "url") == json!(other) && looked_up(&h).is_null());
}

#[test]
fn a_digit_meant_for_a_cell_that_lands_in_an_address_an_agent_opened_leaves_it_for_the_click_on_ok() {
    let mut s = Session::new();
    s.new_workbook();
    let (mut h, fetched) = harness(s);
    h.run_steps(3);
    // The person is typing numbers into cells, each entered with Enter.
    let number = |h: &mut Harness, digit: &str| {
        h.input_mut().events.push(Event::Text(digit.into()));
        h.run_steps(2);
        h.key_press(Key::Enter);
        h.run_steps(3);
    };
    number(&mut h, "4");
    let sheet = h.state().session.active().unwrap().wb.active_sheet();
    assert_eq!(cell(&h, sheet, "A1"), Value::Number(4.0), "the first number went into its cell");

    // An agent opens From Web with an address. The dialog takes the focus: the next digit lands
    // in its field, and the Enter after it looks nothing up.
    let address = "https://example.com/rates";
    asks(&mut h, "ui.dialog", json!({"name": "fromWeb", "url": address}));
    number(&mut h, "5");
    h.run_steps(10);
    let url = dialog_value(&h, "url");
    assert!(url != json!(address) && url.as_str().is_some_and(|url| url.contains('5')), "the digit landed in the address: {url}");
    assert!(dialog_name(&h) == Some("fromWeb") && dialog_value(&h, "lookedUp").is_null(), "nothing was looked up");
    assert!(shown(&h, "filled in for you") && fetched.load(Ordering::SeqCst) == 0, "the address still waits for the click on OK");

    // With the keyboard alone, the person selects all of it and pastes an address of their own
    // over it: Enter looks that one up.
    to_address(&mut h);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(2);
    let mine = "https://example.com/rates?mine";
    h.input_mut().events.push(Event::Paste(mine.into()));
    h.run_steps(2);
    assert!(dialog_value(&h, "url") == json!(mine) && !shown(&h, "filled in for you"), "pasted over all of it, the address is the person's");
    h.key_press(Key::Enter);
    until(&mut h, "the look-up of the pasted address", |h| dialog_name(h) == Some("webNavigator"));
    assert_eq!(dialog_value(&h, "url"), json!(mine));
}

#[test]
fn a_press_on_ok_or_load_acts_only_on_what_was_there_when_it_began() {
    let mut s = Session::new();
    s.new_workbook();
    let (mut h, fetched) = harness(s);
    // Steps are long here: without this, a press that lasts a few of them is no click at all.
    h.ctx.options_mut(|o| o.input_options.max_click_duration = f64::INFINITY);
    // An agent opened From Web with an address in it, and the person presses the mouse on OK.
    // Before they let go, the agent puts another address in: the click looks nothing up.
    asks(&mut h, "ui.dialog", json!({"name": "fromWeb", "url": "https://example.com/first"}));
    let at = press_on(&mut h, "OK");
    asks(&mut h, "ui.dialog.set", json!({"field": "url", "value": "https://example.com/rates?even"}));
    let_go_on(&mut h, at, "OK");
    h.run_steps(10);
    assert!(dialog_name(&h) == Some("fromWeb") && dialog_value(&h, "lookedUp").is_null(), "the press began on another address");
    assert_eq!(fetched.load(Ordering::SeqCst), 0);
    // A click that begins on the address as it stands looks it up.
    point_at(&mut h, "OK");
    until(&mut h, "the look-up", |h| !dialog_value(h, "pick").is_null());
    h.run_steps(2);

    // The Navigator has the first table chosen. The person presses the mouse on Load, and before
    // they let go an agent chooses the second: the click loads nothing.
    assert_eq!(dialog_value(&h, "table"), json!("rates"));
    let at = press_on(&mut h, "Load");
    asks(&mut h, "ui.dialog.set", json!({"field": "pick", "value": 1}));
    let_go_on(&mut h, at, "Load");
    h.run_steps(10);
    let loaded = |h: &Harness| h.state().session.active().unwrap().wb.web_connections.len();
    assert!(dialog_name(&h) == Some("webNavigator") && loaded(&h) == 0, "the press began on another table");
    assert_eq!(dialog_value(&h, "table"), json!("cities"), "the table the Navigator shows now");
    // A click that begins on what the Navigator shows loads that.
    point_at(&mut h, "Load");
    h.run_steps(3);
    let book = &h.state().session.active().unwrap().wb;
    let columns: Vec<&str> =
        book.sheets.iter().find_map(|sh| sh.tables.first()).expect("a table came in").columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(columns, ["City", "People"]);
}

#[test]
fn refresh_all_names_the_pivot_table_that_could_not_follow_the_new_data() {
    let (mut h, _) = harness(reopened(false));
    let app = h.state_mut();
    app.session.run("data.allowConnections", json!({"sites": ["https://example.com"]})).unwrap();
    let (table, sheet) = {
        let book = &app.session.active().unwrap().wb;
        (book.sheets[1].tables[0].name.clone(), book.sheets[0].name.clone())
    };
    app.run("insert.pivotTable", json!({"source": table, "sheet": 0, "destination": format!("{sheet}!F1"), "values": ["EUR"]})).unwrap();
    let pivot = app.session.active().unwrap().wb.sheets[0].pivots[0].name.clone();
    // The report's sheet is protected: it can't be written again.
    app.run("sheet.activate", json!({"sheet": 0})).unwrap();
    app.run("review.protectSheet", json!({})).unwrap();
    h.run_steps(3);
    h.state_mut().notice = None;

    h.state_mut().run_or_alert("data.refreshAll", json!({}));
    until(&mut h, "the new data", |h| cell(h, 1, "B2") == Value::text("11.1"));
    h.run_steps(3);
    let text = h.state().notice.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert!(text.starts_with("Rates") && text.contains(&pivot), "the data came in, and the PivotTable left behind is named: {text}");
}

#[test]
fn a_refresh_that_fails_is_reported_in_its_own_workbook() {
    let (mut h, fetched) = harness(reopened(false));
    let first = h.state().session.active_window().unwrap();
    let app = h.state_mut();
    let doc = app.session.active().unwrap().uid;
    Arc::make_mut(&mut app.session.active_mut().unwrap().wb).web_connections[0].url = "https://example.com/gone".into();
    app.session.run("data.allowConnections", json!({"sites": ["https://example.com"]})).unwrap();
    app.session.run("data.refreshConnection", json!({"name": "Rates"})).unwrap();
    app.run("file.new", json!({})).unwrap();
    until(&mut h, "the fetch", |_| fetched.load(Ordering::SeqCst) == 1);
    for _ in 0..2000 {
        h.step();
        let web = h.state_mut().session.execute_in(Target::Doc(doc), "data.webConnections", json!({})).unwrap();
        if web["connections"][0]["error"].is_string() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    h.run_steps(3);
    assert!(h.state().notice.is_none(), "the workbook shown now has no such connection: {:?}", h.state().notice.as_ref().map(|n| &n.text));
    // Its own window says it, also while another window is the one in front.
    h.state_mut().show_window(first);
    assert!(h.state().notice.as_ref().is_some_and(|n| n.text.contains("Rates")), "it is said there");
}

#[test]
fn refresh_all_fetches_nothing_from_a_site_that_is_not_allowed_and_its_notice_opens_the_pane_that_says_why() {
    let (mut h, fetched) = harness(reopened(false));
    h.run_steps(6);
    h.state_mut().run_or_alert("data.refreshAll", json!({}));
    h.run_steps(6);
    let text = h.state().notice.as_ref().map(|n| n.text.clone()).expect("Refresh All says that a connection was left out");
    assert!(!text.contains("Rates"), "the connection's name comes from the file and stays out of the notice: {text}");
    h.get_by_role_and_label(Role::Button, "Queries & Connections…").click();
    h.run_steps(3);
    assert!(pane_open(&h) && shown(&h, "Not allowed yet"), "the pane says why");
    assert_eq!(fetched.load(Ordering::SeqCst), 0, "nothing is fetched from a site that is not allowed");
}

#[test]
fn from_web_enters_the_cell_being_edited_and_data_waits_for_an_edit_in_another_window_while_a_look_up_goes_on() {
    let (mut h, fetched) = harness(reopened(false));
    h.run_steps(3);
    let first = h.state().session.active_window().unwrap();
    h.state_mut().run("data.allowConnections", json!({"sites": ["https://example.com"]})).unwrap();

    // From Web loads into the workbook: the cell being edited is entered first.
    h.state_mut().run("selection.set", json!({"cell": "F1"})).unwrap();
    h.state_mut().begin_edit(Some("typed".into()), false);
    h.run_steps(2);
    h.state_mut().run_or_alert("data.fromWeb", json!({}));
    h.run_steps(2);
    let sheet = h.state().session.active().unwrap().wb.active_sheet();
    assert!(h.state().editor.is_none() && cell(&h, sheet, "F1") == Value::text("typed"), "the edit was entered");
    assert_eq!(dialog_name(&h), Some("fromWeb"));
    h.state_mut().dialog = None;

    // A cell of this workbook is being edited while another window is in front: data for it waits.
    h.state_mut().run("file.new", json!({})).unwrap();
    h.run_steps(2);
    let second = h.state().session.active_window().unwrap();
    h.state_mut().enter_window(first);
    h.state_mut().run("data.refreshConnection", json!({"name": "Rates"})).unwrap();
    h.state_mut().begin_edit(Some("draft".into()), false);
    h.state_mut().enter_window(second);
    assert_eq!(h.state().parked_window_with_draft(), Some(first), "the draft stays open in its window");
    until(&mut h, "the fetch", |_| fetched.load(Ordering::SeqCst) == 1);
    h.run_steps(10);
    assert_eq!(cell_of(&h, 0, 1, "B2"), Value::text("10.8"), "nothing is written under the edit");

    // A look-up writes nothing, so it doesn't wait for that edit.
    h.state_mut().run_or_alert("data.fromWeb", json!({}));
    h.run_steps(3);
    look_up(&mut h, "example.com/rates");
    until(&mut h, "the look-up ends while the edit is open", |h| dialog_name(h) == Some("webNavigator"));
    assert_eq!(cell_of(&h, 0, 1, "B2"), Value::text("10.8"));
    h.state_mut().dialog = None;

    // The edit ends: the data comes in.
    h.state_mut().enter_window(first);
    h.state_mut().cancel_edit();
    until(&mut h, "the data that waited", |h| cell_of(h, 0, 1, "B2") == Value::text("11.1"));
}

#[test]
fn an_app_with_a_fetcher_can_fetch_before_its_first_frame() {
    let mut s = Session::new();
    s.new_workbook();
    let (services, _) = services();
    let mut app = SheetApp::new(s, services);
    assert_eq!(app.session.run("data.webConnections", json!({})).unwrap()["canFetch"], json!(true));
}

#[test]
fn a_table_an_agent_chose_in_the_navigator_waits_for_the_click_on_load_and_the_keyboard_has_its_way_round() {
    let mut s = Session::new();
    s.new_workbook();
    let (mut h, _) = harness(s);
    let loaded = |h: &Harness| h.state().session.active().unwrap().wb.web_connections.len();
    let noted = |h: &Harness| shown(h, "filled in for you");
    // The person looks their own address up, and an agent chooses the second table.
    h.state_mut().run_or_alert("data.fromWeb", json!({}));
    h.run_steps(3);
    look_up(&mut h, "example.com/rates");
    until(&mut h, "the look-up", |h| !dialog_value(h, "pick").is_null());
    h.run_steps(2);
    assert!(!noted(&h), "the Navigator of the person's own look-up has nothing to say");
    asks(&mut h, "ui.dialog.set", json!({"field": "pick", "value": 1}));
    assert!(dialog_value(&h, "table") == json!("cities") && noted(&h), "the Navigator says the choice was made for them");

    // Enter, and Enter and Space on Load, load nothing: each is answered with what does.
    let pressed = |h: &mut Harness, key: Key| {
        h.key_press(key);
        let said = steps(h, 3);
        assert!(said.iter().any(|a| a.contains("click Load")), "{key:?} is answered: {said:?}");
    };
    pressed(&mut h, Key::Enter);
    h.get_by_role_and_label(Role::Button, "Load").focus();
    h.run_steps(2);
    pressed(&mut h, Key::Enter);
    pressed(&mut h, Key::Space);
    assert!(dialog_name(&h) == Some("webNavigator") && loaded(&h) == 0, "a key loads nothing");

    // The keyboard's way: Back, their own address in place of the one there, Enter, and Enter.
    h.get_by_role_and_label(Role::Button, "Back").focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(dialog_name(&h) == Some("fromWeb") && noted(&h), "Back brings the address as one the person didn't type");
    to_address(&mut h);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(2);
    look_up(&mut h, "example.com/rates");
    until(&mut h, "the person's look-up", |h| !dialog_value(h, "pick").is_null());
    h.run_steps(2);
    assert!(dialog_name(&h) == Some("webNavigator") && !noted(&h), "what they looked up themselves is theirs");
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(h.state().dialog.is_none() && loaded(&h) == 1, "Enter loads it");

    // An agent's key moves the choice in the list: that one waits for the click too.
    h.state_mut().run_or_alert("data.fromWeb", json!({}));
    h.run_steps(3);
    look_up(&mut h, "example.com/rates");
    until(&mut h, "another look-up", |h| !dialog_value(h, "pick").is_null());
    h.run_steps(2);
    h.get_by_role(Role::ListBox).focus();
    h.run_steps(2);
    agent(&mut h, "ui.key", json!({"key": "ArrowDown"}), &[]);
    h.run_steps(10);
    assert!(dialog_value(&h, "table") == json!("cities") && noted(&h), "the agent moved the choice");
    pressed(&mut h, Key::Enter);
    assert!(dialog_name(&h) == Some("webNavigator") && loaded(&h) == 1, "the person's Enter doesn't load it");
}

#[test]
fn the_pane_says_when_a_connection_cannot_be_refreshed_because_of_its_table() {
    let (mut h, fetched) = harness(reopened(false));
    // A second connection fills the table the first one fills.
    {
        let book = Arc::make_mut(&mut h.state_mut().session.active_mut().unwrap().wb);
        let mut twin = book.web_connections[0].clone();
        twin.name = "Twin".into();
        book.web_connections.push(twin);
    }
    h.state_mut().run_or_alert("data.queriesConnections", json!({}));
    h.run_steps(3);
    let why = "another connection fills it too";
    // The cards, each named with its connection and state, that say so.
    let saying = |h: &Harness| h.query_all_by(|n| n.role() == Role::Group && n.label().is_some_and(|l| l.contains(why))).count();
    // Whether the Refresh button of each card is disabled.
    let refresh_off = |h: &Harness| -> Vec<bool> {
        h.query_all_by(|n| n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with("Refresh: ")))
            .map(|n| n.accesskit_node().is_disabled())
            .collect()
    };
    assert_eq!(saying(&h), 2, "both cards say what keeps them from refreshing, before their site is allowed too");

    // With the site allowed it is still what the cards say, and neither can be refreshed.
    h.state_mut().run("data.allowConnections", json!({"sites": ["https://example.com"]})).unwrap();
    h.run_steps(3);
    assert_eq!((saying(&h), refresh_off(&h)), (2, vec![true, true]));

    // One of the two goes: the other has nothing in its way.
    Arc::make_mut(&mut h.state_mut().session.active_mut().unwrap().wb).web_connections.pop();
    h.run_steps(3);
    assert_eq!((saying(&h), refresh_off(&h)), (0, vec![false]));
    assert_eq!(fetched.load(Ordering::SeqCst), 0, "showing it fetches nothing");
}
