//! A contextual ribbon tab (Table Design, Chart Design) only exists while its object is selected.
//! The tab remembered in the saved UI state, or left behind when the selection moves away, must
//! not leave the ribbon blank: it falls back to Home.

use egui::accesskit::Role;
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_engine::model::{ObjKind, ObjRef};
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness(session: Session) -> Harness {
    crate::support::harness(session, 4)
}

fn session_with_table() -> Session {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [["Name", "Qty"], ["a", 1], ["b", 2]]})).unwrap();
    session.execute("insert.table", json!({"range": "A1:B3", "header": true})).unwrap();
    session.execute("selection.set", json!({"range": "A2"})).unwrap();
    session
}

/// Sets a saved ribbon tab on a fresh app and builds the stepped harness, for unavailable-tab cases.
fn app_restored_on(tab: &str, session: Session) -> Harness {
    let mut app = crate::common::app(session);
    app.ui.ribbon_tab = tab.into();
    crate::support::app_harness(app, 4)
}

#[test]
fn a_saved_table_design_tab_without_a_table_opens_on_home() {
    let mut session = Session::new();
    session.new_workbook();
    let h = app_restored_on("Table Design", session);
    assert_eq!(h.state().ui.ribbon_tab, "Home");
}

#[test]
fn a_saved_chart_design_tab_without_a_chart_opens_on_home() {
    let mut session = Session::new();
    session.new_workbook();
    let h = app_restored_on("Chart Design", session);
    assert_eq!(h.state().ui.ribbon_tab, "Home");
}

#[test]
fn shape_format_is_available_only_while_a_shape_is_selected() {
    let mut session = Session::new();
    session.new_workbook();
    let result = session.execute("insert.shape", json!({"kind": "rectangle", "at": "B2"}));
    assert!(result.is_ok(), "test shape should be created");
    let id = result.ok().and_then(|value| value["shape"].as_u64()).and_then(|id| u32::try_from(id).ok());
    assert!(id.is_some(), "shape creation returns its object id");
    let Some(id) = id else { return };

    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Shape, id));
    h.state_mut().ui.ribbon_tab = "Shape Format".into();
    h.run_steps(2);
    assert_eq!(h.state().ui.ribbon_tab, "Shape Format");
    assert!(h.query_by_label("Rotate selected shape 90 degrees").is_none());
    assert!(h.query_by_label("Bring object forward or to front").is_none());
    assert!(h.query_by_label("Send object backward or to back").is_none());
    h.get_by_label("Selection Pane").click();
    h.run_steps(2);
    assert!(h.query_by_label("Bring Forward").is_none());
    assert!(h.query_by_label("Send Backward").is_none());

    h.state_mut().selected_object = None;
    h.run_steps(2);
    assert_eq!(h.state().ui.ribbon_tab, "Home");
}

#[test]
fn the_selection_pane_reorders_objects_of_the_same_kind() {
    let mut session = Session::new();
    session.new_workbook();
    let first = session.execute("insert.shape", json!({"kind": "rectangle", "at": "B2"})).unwrap()["shape"].as_u64().unwrap();
    let second = session.execute("insert.shape", json!({"kind": "rectangle", "at": "D4"})).unwrap()["shape"].as_u64().unwrap();
    let mut h = harness(session);
    h.state_mut().grid.pane = Some("selection".into());
    h.run_steps(2);
    let order =
        |h: &Harness| -> Vec<u64> { h.state().session.doc().unwrap().wb.active().unwrap().shapes.iter().map(|shape| u64::from(shape.id)).collect() };
    assert_eq!(order(&h), vec![first, second], "the second shape starts on top");
    let mut buttons: Vec<_> = h.get_all_by_role_and_label(Role::Button, "▲").collect();
    assert_eq!(buttons.len(), 2, "each row offers Bring Forward");
    buttons.sort_by(|a, b| a.rect().top().partial_cmp(&b.rect().top()).unwrap());
    buttons[1].click_accesskit();
    h.run_steps(2);
    assert_eq!(order(&h), vec![second, first], "the lower shape moves in front of its peer");
}

#[test]
fn slicer_tab_is_available_only_while_a_slicer_is_selected() {
    let mut session = session_with_table();
    let result = session.execute("insert.slicer", json!({"table": "Table1", "column": "Name"}));
    assert!(result.is_ok(), "test slicer should be created");
    let id = result.ok().and_then(|value| value["slicer"].as_u64()).and_then(|id| u32::try_from(id).ok());
    assert!(id.is_some(), "slicer creation returns its object id");
    let Some(id) = id else { return };

    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Slicer, id));
    h.state_mut().ui.ribbon_tab = "Slicer".into();
    h.run_steps(2);
    assert_eq!(h.state().ui.ribbon_tab, "Slicer");

    h.state_mut().selected_object = None;
    h.run_steps(2);
    assert_eq!(h.state().ui.ribbon_tab, "Home");
}

#[test]
fn picture_format_is_available_only_while_a_picture_is_selected() {
    let mut session = Session::new();
    session.new_workbook();
    let result = session.execute("insert.picture", json!({"base64": "AQID", "mime": "image/png", "at": "B2"}));
    assert!(result.is_ok(), "test picture should be created");
    let id = result.ok().and_then(|value| value["image"].as_u64()).and_then(|id| u32::try_from(id).ok());
    assert!(id.is_some(), "picture creation returns its object id");
    let Some(id) = id else { return };

    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Image, id));
    h.state_mut().ui.ribbon_tab = "Picture Format".into();
    h.run_steps(2);
    assert_eq!(h.state().ui.ribbon_tab, "Picture Format");

    h.state_mut().selected_object = None;
    h.run_steps(2);
    assert_eq!(h.state().ui.ribbon_tab, "Home");
}

/// A contextual delete targets the selected kind/id, leaving another object of that kind intact.
#[test]
fn contextual_delete_uses_the_selected_object_identity() {
    for (kind, command, params, result_key, tab, label) in [
        (ObjKind::Shape, "insert.shape", json!({"kind": "rectangle", "at": "B2"}), "shape", "Shape Format", "Delete Shape"),
        (ObjKind::Image, "insert.picture", json!({"base64": "AQID", "mime": "image/png", "at": "B2"}), "image", "Picture Format", "Delete Picture"),
        (ObjKind::Slicer, "insert.slicer", json!({"table": "Table1", "column": "Name"}), "slicer", "Slicer", "Delete Slicer"),
    ] {
        let mut session = session_with_table();
        let first = session.execute(command, params.clone()).unwrap()[result_key].as_u64().unwrap() as u32;
        let second = session.execute(command, params).unwrap()[result_key].as_u64().unwrap() as u32;
        assert_ne!(first, second);
        let mut h = harness(session);
        h.state_mut().selected_object = Some(ObjRef::new(kind, second));
        h.state_mut().ui.ribbon_tab = tab.into();
        h.run_steps(2);
        h.get_by_label(label).click();
        h.run_steps(3);
        let sh = h.state().session.active().unwrap().wb.active().unwrap();
        assert!(sh.object_anchor(ObjRef::new(kind, first)).is_some(), "{tab} leaves the other object intact");
        assert!(sh.object_anchor(ObjRef::new(kind, second)).is_none(), "{tab} deletes the selected object");
        assert!(h.state().selected_object.is_none());
        assert_eq!(h.state().ui.ribbon_tab, "Home");
    }
}

/// An id from a different object kind or an object that was deleted cannot keep a tab active.
#[test]
fn contextual_tabs_reject_wrong_kind_and_deleted_objects() {
    let mut session = session_with_table();
    let id = session.execute("insert.shape", json!({"kind": "rectangle", "at": "B2"})).unwrap()["shape"].as_u64().unwrap() as u32;
    let mut h = harness(session);
    for (kind, tab) in [(ObjKind::Image, "Picture Format"), (ObjKind::Slicer, "Slicer"), (ObjKind::Chart, "Chart Design")] {
        h.state_mut().selected_object = Some(ObjRef::new(kind, id));
        h.state_mut().ui.ribbon_tab = tab.into();
        h.run_steps(2);
        assert_eq!(h.state().ui.ribbon_tab, "Home", "{tab} cannot use a shape's id");
    }
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Shape, id));
    h.state_mut().ui.ribbon_tab = "Shape Format".into();
    h.run_steps(2);
    h.state_mut().run("object.delete", json!({"kind": "shape", "id": id})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().ui.ribbon_tab, "Home");
}

#[test]
fn an_equation_masquerading_as_a_shape_cannot_expose_shape_actions() {
    let mut session = session_with_table();
    let id = session.execute("insert.equation", json!({"latex":"x^2", "cell":"C4"})).unwrap()["equation"].as_u64().unwrap() as u32;
    let sh = session.active().unwrap().wb.active().unwrap();
    // This is the mismatch missed by anchor-only validation: equations share shape storage.
    assert!(sh.object_anchor(ObjRef::new(ObjKind::Shape, id)).is_some());
    assert_eq!(sh.object_ref(id), Some(ObjRef::new(ObjKind::Equation, id)));
    let mut h = harness(session);
    let journal = h.state().session.journal.len();
    for kind in [ObjKind::Shape, ObjKind::Equation] {
        h.state_mut().selected_object = Some(ObjRef::new(kind, id));
        h.state_mut().ui.ribbon_tab = "Shape Format".into();
        h.run_steps(3);
        assert_eq!(h.state().ui.ribbon_tab, "Home");
        for label in ["Shape Fill", "Shape Outline", "Delete Shape"] {
            assert!(h.query_by_label(label).is_none(), "{kind:?} must not expose {label}");
        }
        assert_eq!(h.state().session.journal.len(), journal);
        assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().object_ref(id), Some(ObjRef::new(ObjKind::Equation, id)));
    }
}

/// The shape palette's "No change" entry leaves the shape untouched. Translations live in
/// `storytold/craft-i18n`, so a non-English interface falls back to the English labels here.
#[test]
fn shape_palette_no_change_leaves_the_shape_unchanged() {
    for label in ["Shape Fill", "Shape Outline"] {
        let mut session = session_with_table();
        let id = session.execute("insert.shape", json!({"kind":"rectangle", "at":"D4"})).unwrap()["shape"].as_u64().unwrap() as u32;
        let mut h = harness(session);
        h.state_mut().run("app.language.set", json!({"language":"pt"})).unwrap();
        h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Shape, id));
        h.state_mut().ui.ribbon_tab = "Shape Format".into();
        h.run_steps(3);
        let journal = h.state().session.journal.len();
        let undo = h.state().session.active().unwrap().undo.len();
        h.get_by_label(label).click();
        h.run_steps(3);
        h.get_by_label("No change").click();
        h.run_steps(3);
        assert_eq!(h.state().session.journal.len(), journal, "{label}: no color command");
        assert_eq!(h.state().session.active().unwrap().undo.len(), undo, "{label}: no edit to undo");
    }
}

/// Newly supported form controls must not inherit another floating object's action tab.
#[test]
fn form_controls_cannot_expose_shape_picture_slicer_or_chart_actions() {
    let mut session = session_with_table();
    let id = session.execute("insert.button", json!({"at":"D4", "text":"Test control"})).unwrap()["control"].as_u64().unwrap() as u32;
    let mut h = harness(session);
    let journal = h.state().session.journal.len();
    for kind in [ObjKind::Control, ObjKind::Shape] {
        for tab in ["Shape Format", "Picture Format", "Slicer", "Chart Design"] {
            h.state_mut().selected_object = Some(ObjRef::new(kind, id));
            h.state_mut().ui.ribbon_tab = tab.into();
            h.run_steps(3);
            assert_eq!(h.state().ui.ribbon_tab, "Home", "{kind:?} must not expose {tab}");
            for label in ["Shape Fill", "Shape Outline", "Delete Shape", "Delete Picture", "Delete Slicer"] {
                assert!(h.query_by_label(label).is_none(), "form controls must not expose {label}");
            }
            assert_eq!(h.state().session.journal.len(), journal);
            assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().object_ref(id), Some(ObjRef::new(ObjKind::Control, id)));
        }
    }
}

#[test]
fn leaving_the_table_while_on_table_design_returns_to_home() {
    let mut h = harness(session_with_table());
    h.state_mut().ui.ribbon_tab = "Table Design".into();
    h.run_steps(2);
    assert_eq!(h.state().ui.ribbon_tab, "Table Design", "the tab stays while the cell is in the table");
    h.state_mut().session.execute("selection.set", json!({"range": "D10"})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().ui.ribbon_tab, "Home");
}

#[test]
fn startup_opens_on_home_not_the_saved_tab() {
    let saved = gridcraft_ui_egui::UiState { ribbon_tab: "Table Design".into(), dark: true, ..Default::default() };
    let json = serde_json::to_string(&saved).unwrap();
    assert!(json.contains(r#""ribbonTab":"Table Design""#), "{json}");
    let restored = serde_json::from_str::<gridcraft_ui_egui::UiState>(&json).unwrap().at_startup();
    assert_eq!(restored.ribbon_tab, "Home", "the saved tab is not restored");
    assert!(restored.dark, "the other preferences are");
}

#[test]
fn an_ordinary_tab_stays_put_in_a_session() {
    let mut session = Session::new();
    session.new_workbook();
    let mut h = harness(session);
    h.state_mut().ui.ribbon_tab = "Data".into();
    h.run_steps(3);
    assert_eq!(h.state().ui.ribbon_tab, "Data");
}

#[test]
fn a_second_window_does_not_reset_the_first_windows_table_design_tab() {
    use egui::{Event, PointerButton, Shape};

    let mut h = harness(session_with_table());
    let first = h.state().session.active_window().unwrap();
    // A second window on the same workbook, with its active cell outside the table.
    h.state_mut().run("view.newWindow", json!({})).unwrap();
    let second = h.state().session.active_window().unwrap();
    h.state_mut().run("selection.set", json!({"cell": "D10"})).unwrap();
    h.state_mut().run("window.activate", json!({"window": first})).unwrap();
    h.run_steps(2);
    let tab_center = h
        .output()
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.job.text == "Table Design" => Some(t.pos + t.galley.size() / 2.0),
            _ => None,
        })
        .expect("the Table Design tab is painted while a cell is in the table");
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerButton {
            pos: tab_center,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(1);
    }
    h.run_steps(2);
    assert_eq!(h.state().ui.ribbon_tab, "Table Design");
    // DocWindows draws every window each frame. The second window's cell is outside the table,
    // so its frame falls back to Home; the first window's Table Design tab must survive it.
    h.state_mut().show_window(second);
    h.run_steps(2);
    assert_eq!(h.state().ui.ribbon_tab, "Home", "the second window shows Home for its own selection");
    h.state_mut().enter_window(first);
    h.run_steps(2);
    assert_eq!(h.state().session.active_window(), Some(first));
    assert_eq!(h.state().ui.ribbon_tab, "Table Design", "the first window's tab survives the second window's frame");
    let d = h.state().session.active().unwrap();
    assert_eq!(d.selection.active.a1(), "A2", "the first window still selects a cell in the table");
    assert!(d.wb.active().unwrap().table_at(d.selection.active).is_some(), "the table is still there");
}

/// A column chart with two series named after the source headers, at E3.
fn session_with_chart() -> (Session, u32) {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "A1", "values": [["", "Sales", "Cost"], ["Jan", 10, 4], ["Feb", 12, 5]]})).unwrap();
    let id = session.execute("insert.chart", json!({"range": "A1:C3", "type": "column", "at": "E3", "width": 300, "height": 200})).unwrap()["chart"]
        .as_u64()
        .unwrap() as u32;
    (session, id)
}

#[test]
fn a_saved_format_tab_without_a_chart_opens_on_home() {
    let mut session = Session::new();
    session.new_workbook();
    let h = app_restored_on("Format", session);
    assert_eq!(h.state().ui.ribbon_tab, "Home");
}

#[test]
fn format_tab_is_available_only_while_a_chart_is_selected() {
    let (session, id) = session_with_chart();
    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    assert_eq!(h.state().ui.ribbon_tab, "Format");
    assert!(h.query_by_label("Reset to Match Style").is_some(), "the Format tab is rendered");

    h.state_mut().selected_object = None;
    h.run_steps(2);
    assert_eq!(h.state().ui.ribbon_tab, "Home");
}

#[test]
fn current_selection_lists_the_charts_series() {
    let (session, id) = session_with_chart();
    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    h.get_all_by_role(Role::ComboBox)
        .find(|node| node.value().as_deref() == Some("Chart Area"))
        .expect("the Current Selection combo shows the chart area")
        .click();
    h.run_steps(2);
    assert!(h.query_by_label("Series 1 — Sales").is_some(), "the first series is offered");
    assert!(h.query_by_label("Series 2 — Cost").is_some(), "the second series is offered");
}

#[test]
fn format_tab_paints_its_seven_group_labels_in_order() {
    use egui::Shape;

    let (session, id) = session_with_chart();
    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    let mut xs = Vec::new();
    for label in ["Current Selection", "Insert Shapes", "Shape Styles", "Text Effects", "Accessibility", "Arrange", "Size"] {
        let x = h
            .output()
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.job.text == label => Some(text.pos.x),
                _ => None,
            })
            .unwrap_or_else(|| panic!("the {label} group label is painted"));
        xs.push((label, x));
    }
    assert!(xs.windows(2).all(|pair| pair[0].1 < pair[1].1), "group labels run left to right: {xs:?}");
}

#[test]
fn the_ribbon_panel_reserves_the_full_active_card_height() {
    let (session, id) = session_with_chart();
    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.run_steps(2);
    let home_top = h.state().grid.rect.expect("the grid is laid out").top();
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    let format_top = h.state().grid.rect.expect("the grid is laid out").top();
    // Format's card is 147 px and Home's 88 px; the panel must reserve the whole card plus its
    // margin, not just the controls' content height.
    assert!(
        (format_top - home_top - (147.0 - 88.0)).abs() < 0.5,
        "the panel reserves each card's full height: Home grid top {home_top}, Format grid top {format_top}"
    );
}

/// Excel's Size group: two labelled spinners in points and the Size and Properties launcher. One
/// width edit is one undoable `chart.set`, carrying the other field's current value with it.
#[test]
fn size_group_shows_both_fields_and_commits_one_width_edit() {
    let (session, id) = session_with_chart();
    // Wide enough for the Format tab's 1844 px of groups, so the Size group is on screen to click.
    // Build on Home first: a harness built directly on Format audits before the tab settles.
    let mut h = crate::common::harness_with(crate::common::builder().with_size(egui::vec2(1980.0, 800.0)), crate::common::app(session), 4);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);

    let height = h.get_by_role_and_label(Role::SpinButton, "Height");
    let width = h.get_by_role_and_label(Role::SpinButton, "Width");
    assert!(
        height.value().as_deref().is_some_and(|v| v.contains("2.78")),
        "the Height field shows the anchor height in inches: {:?}",
        height.value()
    );
    assert!(width.value().as_deref().is_some_and(|v| v.contains("4.17")), "the Width field shows the anchor width in inches: {:?}", width.value());
    assert!(h.query_by_label("Increase Width").is_some(), "Width has an up stepper");
    assert!(h.query_by_label("Decrease Width").is_some(), "Width has a down stepper");
    assert!(h.query_by_label("Increase Height").is_some(), "Height has an up stepper");
    assert!(h.query_by_label("Decrease Height").is_some(), "Height has a down stepper");
    assert!(h.query_by_label("Size and Properties").is_some(), "the group has its dialog launcher");

    h.state_mut().session.journal.clear();
    h.get_by_label("Increase Width").click();
    h.run_steps(3);
    let edits: Vec<_> = h.state().session.journal.iter().filter(|(cmd, _)| cmd == "chart.set").collect();
    assert_eq!(edits.len(), 1, "a stepper edit is one undoable chart.set");
    let width = edits[0].1["width"].as_f64().expect("Width is a number");
    assert!((width - 300.72).abs() < 1e-3, "the up stepper advances Width by 0.01 inches: {width}");
    assert!(edits[0].1.get("height").is_none(), "a Width-only edit omits Height");
    let anchor = h.state().session.doc().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap().anchor;
    assert_eq!(anchor.height, 200.0, "the stored Height is unchanged");
}

/// Typing the displayed value one character per frame must not re-parse each keystroke into a
/// new point value: re-entering 4.17" leaves the 300-point width unchanged and sends no chart.set.
#[test]
fn typing_a_size_one_character_at_a_time_does_not_drift_the_dimension() {
    use egui::{Event, Key};

    let (session, id) = session_with_chart();
    let mut h = crate::common::harness_with(crate::common::builder().with_size(egui::vec2(1980.0, 800.0)), crate::common::app(session), 4);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);

    h.state_mut().session.journal.clear();
    h.get_by_role_and_label(Role::SpinButton, "Width").click();
    h.run_steps(2);
    for ch in "4.17".chars() {
        h.input_mut().events.push(Event::Text(ch.to_string()));
        h.run_steps(1);
    }
    h.key_press(Key::Enter);
    h.run_steps(2);
    let edits: Vec<_> = h.state().session.journal.iter().filter(|(cmd, _)| cmd == "chart.set").collect();
    assert!(edits.is_empty(), "re-typing the displayed Width leaves it unchanged: {edits:?}");
    let anchor = h.state().session.doc().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap().anchor;
    assert_eq!(anchor.width, 300.0, "typing 4.17\" one character at a time keeps the exact 300 point width");
}

/// Typing the displayed hundredths of an inch keeps the chart's exact point width; a new inch
/// value converts back at 72 points per inch.
#[test]
fn size_fields_read_and_write_inches() {
    use egui::{Event, Key};

    let (session, id) = session_with_chart();
    let mut h = crate::common::harness_with(crate::common::builder().with_size(egui::vec2(1980.0, 800.0)), crate::common::app(session), 4);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);

    h.state_mut().session.journal.clear();
    h.get_by_role_and_label(Role::SpinButton, "Width").click();
    h.run_steps(2);
    h.input_mut().events.push(Event::Text("4.17".into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(2);
    let edits: Vec<_> = h.state().session.journal.iter().filter(|(cmd, _)| cmd == "chart.set").collect();
    assert!(edits.is_empty(), "re-entering the displayed Width leaves the exact width and sends no chart.set: {edits:?}");
    let anchor = h.state().session.doc().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap().anchor;
    assert_eq!(anchor.width, 300.0, "4.17\" round-trips to the exact 300 point width");

    h.state_mut().session.journal.clear();
    h.get_by_role_and_label(Role::SpinButton, "Width").click();
    h.run_steps(2);
    h.input_mut().events.push(Event::Text("5.91".into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(2);
    let edits: Vec<_> = h.state().session.journal.iter().filter(|(cmd, _)| cmd == "chart.set").collect();
    let edit = edits.last().expect("typing the Width sends chart.set");
    let width = edit.1["width"].as_f64().expect("Width is a number");
    assert!((width - 5.91 * 72.0).abs() < 1e-3, "5.91 inches converts to points at 72 per inch: {width}");
    assert!(edit.1.get("height").is_none(), "a Width-only edit omits Height");
    let anchor = h.state().session.doc().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap().anchor;
    assert_eq!(anchor.height, 200.0, "the stored Height is unchanged");
}

/// Enter in the same frame as the typed text still commits the new Width; focus loss without a
/// value change leaves the chart untouched.
#[test]
fn typing_a_width_and_pressing_enter_in_one_frame_commits_it() {
    use egui::{Event, Key};

    let (session, id) = session_with_chart();
    let mut h = crate::common::harness_with(crate::common::builder().with_size(egui::vec2(1980.0, 800.0)), crate::common::app(session), 4);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);

    h.state_mut().session.journal.clear();
    h.get_by_role_and_label(Role::SpinButton, "Width").click();
    h.run_steps(2);
    h.input_mut().events.push(Event::Text("5.91".into()));
    h.key_press(Key::Enter);
    h.run_steps(2);
    let anchor = h.state().session.doc().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap().anchor;
    assert!((anchor.width - 5.91 * 72.0).abs() < 1e-3, "the typed width is committed: {}", anchor.width);

    h.state_mut().session.journal.clear();
    h.get_by_role_and_label(Role::SpinButton, "Width").click();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(2);
    let edits: Vec<_> = h.state().session.journal.iter().filter(|(cmd, _)| cmd == "chart.set").collect();
    assert!(edits.is_empty(), "focus loss without a value change sends no chart.set: {edits:?}");
}

#[test]
fn a_pristine_size_field_does_not_overwrite_an_external_resize_on_focus_loss() {
    use egui::Key;

    let (session, id) = session_with_chart();
    let mut h = crate::common::harness_with(crate::common::builder().with_size(egui::vec2(1980.0, 800.0)), crate::common::app(session), 4);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);

    h.get_by_role_and_label(Role::SpinButton, "Width").click();
    h.run_steps(2);
    h.state_mut().session.execute("chart.set", json!({"chart": id, "width": 400.0})).unwrap();
    h.key_press(Key::Tab);
    h.run_steps(3);
    let anchor = h.state().session.doc().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap().anchor;
    assert_eq!(anchor.width, 400.0, "focus loss from an unedited field preserves the external model update");
}

/// An uncommitted width typed for a chart must not come back and overwrite the chart's newer
/// model width when the chart is selected again: the draft belongs to the size it started from.
#[test]
fn a_stale_size_draft_does_not_override_a_newer_chart_width_on_reselection() {
    use egui::Event;

    let (session, id) = session_with_chart();
    let mut h = crate::common::harness_with(crate::common::builder().with_size(egui::vec2(1980.0, 800.0)), crate::common::app(session), 4);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);

    h.get_by_role_and_label(Role::SpinButton, "Width").click();
    h.run_steps(2);
    h.input_mut().events.push(Event::Text("5.91".into()));
    h.run_steps(2);

    h.state_mut().selected_object = None;
    h.run_steps(2);
    h.state_mut().session.execute("chart.set", json!({"chart": id, "width": 400.0})).unwrap();

    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    let width = h.get_by_role_and_label(Role::SpinButton, "Width");
    assert!(
        width.value().as_deref().is_some_and(|v| v.contains("5.56")),
        "the Width field shows the newer 400 point width, not the stale 5.91\" draft: {:?}",
        width.value()
    );
}

/// Selects a chart element in the ribbon's Current Selection combo.
fn select_current_selection(h: &mut Harness, label: &str) {
    h.get_all_by_role(Role::ComboBox)
        .find(|node| node.value().as_deref() == Some("Chart Area"))
        .expect("the Current Selection combo starts on the chart area")
        .click();
    h.run_steps(3);
    h.get_all_by_role_and_label(Role::Button, label).last().unwrap_or_else(|| panic!("Current Selection offers {label}")).click();
    h.run_steps(3);
}

/// The chart `id` in `session`'s active sheet.
fn h_state_chart(session: &Session, id: u32) -> gridcraft_engine::model::Chart {
    session.active().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap().clone()
}

#[test]
fn reset_to_match_style_resets_a_series_in_one_undo_step() {
    let (mut session, id) = session_with_chart();
    session.execute("chart.set", json!({"chart": id, "format": {"series": {"0": {"line_width": 3.0}}}})).unwrap();
    session.execute("chart.formatSelection", json!({"chart": id, "series": 0, "color": "#123456"})).unwrap();
    let before = h_state_chart(&session, id);
    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    select_current_selection(&mut h, "Series 1 — Sales");
    h.state_mut().session.journal.clear();
    h.get_by_label("Reset to Match Style").click();
    h.run_steps(3);
    assert_eq!(h.state().session.journal.len(), 1, "the complete series reset is one undoable edit");
    assert!(
        h.state().session.journal.iter().any(|(cmd, p)| cmd == "chart.formatSelection" && p["reset"] == json!(true)),
        "the reset runs as the series reset command"
    );
    let after = h_state_chart(&h.state().session, id);
    assert_eq!(after.series[0].color, None, "the standalone color is cleared");
    assert!(!after.format.series.contains_key(&0), "the series format overrides are cleared");
    h.state_mut().session.execute("edit.undo", json!({})).unwrap();
    assert_eq!(h_state_chart(&h.state().session, id), before, "one Undo restores the whole series");
}

#[test]
fn resetting_data_labels_clears_styles_but_keeps_content_settings() {
    let (mut session, id) = session_with_chart();
    session
        .execute(
            "chart.set",
            json!({"chart": id, "dataLabels": true, "format": {
                "data_label_options": {
                    "show_category_name": true,
                    "position": "above",
                    "fill": {"fill": [255, 0, 0, 255]},
                    "points": {"1": {"delete": true, "position": "above", "fill": {"fill": [0, 0, 255, 255]}}}
                },
                "series": {"0": {"label_points": {
                    "1": {"position": "above", "fill": {"fill": [0, 0, 255, 255]}},
                    "2": {"delete": false}
                }}}
            }}),
        )
        .unwrap();
    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    select_current_selection(&mut h, "Data Labels");
    h.state_mut().session.journal.clear();
    h.get_by_label("Reset to Match Style").click();
    h.run_steps(3);
    assert_eq!(h.state().session.journal.len(), 1, "label reset is one undoable edit");
    let format = h_state_chart(&h.state().session, id).format;
    let options = format.data_label_options.expect("content settings keep the options alive");
    assert!(options.show_category_name, "content switches survive the reset");
    assert_eq!(options.position, None, "the chart-wide position style is cleared");
    assert!(options.fill.is_default(), "the chart-wide label backdrop is cleared");
    let point = options.points.get(&1).expect("the point's delete decision keeps its entry");
    assert_eq!(point.delete, Some(true), "per-point delete decisions survive the reset");
    assert_eq!(point.position, None, "per-point label styles are cleared");
    assert!(point.fill.is_default(), "per-point label backdrops are cleared");
    let series = format.series.get(&0).expect("the series keeps its per-point content setting");
    assert!(!series.label_points.contains_key(&1), "style-only series-local overrides are dropped");
    assert_eq!(series.label_points.get(&2).and_then(|label| label.delete), Some(false), "series-local delete decisions survive");
}

#[test]
fn reset_to_match_style_sends_one_chart_set() {
    let (mut session, id) = session_with_chart();
    session.execute("chart.set", json!({"chart": id, "format": {"chart_area": {"fill": [255, 0, 0, 255]}}})).unwrap();
    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    h.state_mut().session.journal.clear();
    h.get_by_label("Reset to Match Style").click();
    h.run_steps(3);
    assert_eq!(h.state().session.journal.iter().filter(|(cmd, _)| cmd == "chart.set").count(), 1, "reset is one undoable edit");
    let chart = h.state().session.active().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap();
    assert_eq!(chart.format.chart_area.fill, None, "the selected element's explicit fill is cleared");
}

/// The Format tab at `width`, with its chart selected and the Format tab open.
fn format_at(width: f32) -> Harness {
    let (session, id) = session_with_chart();
    let mut h = crate::common::harness_with(crate::common::builder().with_size(egui::vec2(width, 700.0)), crate::common::app(session), 3);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    h
}

fn button_rect(h: &Harness, label: &str) -> egui::Rect {
    h.get_by_role_and_label(Role::Button, label).rect()
}

/// The union of a split button's main half and its arrow.
fn split_rect(h: &Harness, label: &str) -> egui::Rect {
    button_rect(h, label).union(button_rect(h, &format!("{label} options")))
}

#[test]
fn format_style_groups_use_excel_tile_and_row_geometry() {
    let h = format_at(1980.0);
    // Shape Styles: three 70 px tiles, then the More arrow, then the wide rows.
    let black = button_rect(&h, "Colored Outline - Black, Dark 1");
    let blue = button_rect(&h, "Colored Outline - Blue, Accent 1");
    assert!((black.width() - 70.0).abs() < 0.5 && (black.height() - 70.0).abs() < 0.5, "a 70x70 tile: {black:?}");
    assert!((blue.left() - black.right()).abs() < 0.5, "tiles sit side by side without a gap: {black:?} {blue:?}");
    let more = h.get_all_by_role_and_label(Role::Button, "More").next().expect("the Shape Styles More arrow").rect();
    let fill = split_rect(&h, "Shape Fill");
    let outline = split_rect(&h, "Shape Outline");
    let effects = button_rect(&h, "Shape Effects");
    assert!((fill.width() - 164.0).abs() < 0.5 && (fill.height() - 30.0).abs() < 0.5, "Shape Fill is 164x30: {fill:?}");
    assert!((outline.width() - 176.0).abs() < 0.5 && (effects.width() - 167.0).abs() < 0.5, "Excel's row widths: {outline:?} {effects:?}");
    assert!(fill.left() > more.right(), "the button column starts after the gallery: {fill:?} {more:?}");
    assert!((outline.top() - fill.top() - 32.0).abs() < 0.5 && (effects.top() - outline.top() - 32.0).abs() < 0.5, "30 px rows 2 px apart");
    let launcher = button_rect(&h, "Format Object");
    assert!((launcher.width() - 20.0).abs() < 0.5 && (launcher.height() - 20.0).abs() < 0.5, "the 20 px launcher row: {launcher:?}");
    assert!((launcher.top() - fill.top() - 98.0).abs() < 0.5, "the launcher sits in the fourth row");

    // WordArt Styles: the inline A tiles are 70 px; the rows are 60/60/50 px wide and 30 px tall.
    let a = button_rect(&h, "Text Fill: Black, Text 1");
    let a2 = button_rect(&h, "Text Fill: Blue, Accent 1");
    assert!((a.width() - 70.0).abs() < 0.5 && (a.height() - 70.0).abs() < 0.5, "a 70x70 A tile: {a:?}");
    assert!((a2.left() - a.right()).abs() < 0.5, "A tiles sit side by side: {a:?} {a2:?}");
    let text_fill = split_rect(&h, "Text Fill");
    let text_outline = split_rect(&h, "Text Outline");
    let text_effects = button_rect(&h, "Text Effects");
    assert!((text_fill.width() - 60.0).abs() < 0.5 && (text_outline.width() - 60.0).abs() < 0.5, "{text_fill:?} {text_outline:?}");
    assert!((text_effects.width() - 50.0).abs() < 0.5 && (text_effects.height() - 30.0).abs() < 0.5, "{text_effects:?}");
    assert!((text_outline.top() - text_fill.top() - 32.0).abs() < 0.5, "WordArt uses 30 px rows too");
    let format_text = button_rect(&h, "Format Text Effects");
    assert!((format_text.width() - 20.0).abs() < 0.5 && (format_text.height() - 20.0).abs() < 0.5, "{format_text:?}");
}

/// Excel's Insert > Shapes gallery: every visible preset once, under its eight section headings in
/// gallery order. The Recent section has no picks in a fresh session, so it stays hidden.
#[test]
fn shape_gallery_lists_every_visible_preset_in_excel_order() {
    use gridcraft_shapes::{Category, ShapePreset};

    let (session, id) = session_with_chart();
    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    h.get_by_label("More Shapes").click();
    h.run_steps(3);

    let order = [
        (Category::Lines, "Lines"),
        (Category::BasicShapes, "Basic Shapes"),
        (Category::BlockArrows, "Block Arrows"),
        (Category::Rectangles, "Rectangles"),
        (Category::EquationShapes, "Equation Shapes"),
        (Category::Flowchart, "Flowchart"),
        (Category::StarsAndBanners, "Stars and Banners"),
        (Category::Callouts, "Callouts"),
    ];
    let mut expected = Vec::new();
    for (category, heading) in order {
        assert!(h.query_by_label(heading).is_some(), "the {heading} heading is shown");
        expected.extend(ShapePreset::ALL.iter().copied().filter(|preset| preset.excel_visible() && preset.category() == category));
    }
    assert_eq!(expected.len(), 150, "Excel shows 150 of the 187 presets");
    for hidden in ShapePreset::ALL.iter().copied().filter(|preset| !preset.excel_visible()) {
        assert_eq!(h.query_all_by_label(hidden.label()).count(), 0, "{} is hidden from Excel's gallery", hidden.label());
    }

    let mut tiles: Vec<(egui::Rect, &str)> = expected
        .iter()
        .map(|preset| {
            // The group's preview tiles reuse the same accessible names; the gallery's copy is
            // the one below the ribbon.
            let rect = h
                .query_all_by_label(preset.label())
                .map(|node| node.rect())
                .max_by(|a, b| a.top().total_cmp(&b.top()))
                .unwrap_or_else(|| panic!("{} is in the gallery", preset.label()));
            (rect, preset.label())
        })
        .collect();
    tiles.sort_by(|a, b| a.0.top().total_cmp(&b.0.top()).then(a.0.left().total_cmp(&b.0.left())));
    let shown: Vec<&str> = tiles.iter().map(|(_, label)| *label).collect();
    let wanted: Vec<&str> = expected.iter().map(|preset| preset.label()).collect();
    assert_eq!(shown, wanted, "the gallery lists the presets in section order");
}

/// A thumbnail paints the preset's own geometry as vector primitives inside its tile.
#[test]
fn shape_gallery_tile_paints_the_preset_geometry() {
    use egui::Shape;

    let (session, id) = session_with_chart();
    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    h.get_by_label("More Shapes").click();
    h.run_steps(3);
    let tile = h.get_by_label("Arc").rect();
    let paths = h
        .output()
        .shapes
        .iter()
        .filter(|clipped| match &clipped.shape {
            Shape::Path(path) => path.points.len() >= 2 && path.points.iter().all(|point| tile.contains(*point)),
            _ => false,
        })
        .count();
    assert!(paths > 0, "the Arc tile paints its geometry inside {tile:?}");
}

/// A shape inserted from the chart's toolbar lands clear of the chart's right edge, so an
/// opaque chart does not hide it, and the new shape is selected.
#[test]
fn inserted_shapes_clear_the_covering_chart() {
    let (session, id) = session_with_chart();
    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    h.state_mut().session.journal.clear();
    h.get_by_label("More Shapes").click();
    h.run_steps(3);
    h.get_by_label("Arc").click();
    h.run_steps(3);
    let (_, params) =
        h.state().session.journal.iter().rev().find(|(command, _)| command == "insert.shape").expect("the gallery tile runs insert.shape");
    let chart = h.state().session.doc().unwrap().wb.active().unwrap().charts.iter().find(|c| c.id == id).unwrap().anchor;
    let dx = params["dx"].as_f64().expect("the insertion carries an x offset");
    assert!(dx >= f64::from(chart.dx + chart.width), "the shape starts right of the chart's right edge: dx={dx}, chart={chart:?}");
    let selected = h.state().selected_object.expect("the inserted shape stays selected");
    assert_eq!(selected.kind, ObjKind::Shape, "the selection is the inserted shape");
    let shape = h.state().session.doc().unwrap().wb.active().unwrap().shapes.iter().find(|s| s.id == selected.id).unwrap();
    assert!((f64::from(shape.anchor.dx) - dx).abs() < 1e-6, "the stored shape keeps the uncovered offset");
}

/// Picking a gallery tile inserts that preset at the chart's anchor cell and feeds Recent.
#[test]
fn shape_gallery_tile_sends_its_preset() {
    let (session, id) = session_with_chart();
    let mut h = harness(session);
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    h.get_by_label("More Shapes").click();
    h.run_steps(3);
    h.state_mut().session.journal.clear();
    h.get_by_label("Arc").click();
    h.run_steps(3);
    let (_, params) =
        h.state().session.journal.iter().rev().find(|(command, _)| command == "insert.shape").expect("a gallery tile runs insert.shape");
    assert_eq!(params["preset"], json!("arc"), "the tile sends its ECMA-376 preset token");
    assert_eq!(params["at"], json!("E3"), "it inserts at the chart's anchor cell");

    // The insert selected the new shape and moved the ribbon off the chart-only Format tab;
    // reselect the chart and return to Format before opening the gallery again.
    h.state_mut().selected_object = Some(ObjRef::new(ObjKind::Chart, id));
    h.state_mut().ui.ribbon_tab = "Format".into();
    h.run_steps(3);
    h.get_by_label("More Shapes").click();
    h.run_steps(3);
    assert!(h.query_by_label("Recent").is_some(), "the last pick opens the Recent section");
    assert_eq!(h.query_all_by_label("Arc").count(), 2, "Arc is in Recent and in Lines");
}
