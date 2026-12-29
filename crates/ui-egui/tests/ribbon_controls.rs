//! Ribbon controls that report data, ask for their input, or drive the window list (#1797):
//! each shows what it did instead of doing nothing or raising an error, and the View tab with
//! its Window and Macros groups still fits the window at 1200 px and 1440 px.

use egui::vec2;
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_ui_egui::SheetApp;
use gridcraft_ui_egui::control::{Outcome, handle};
use serde_json::{Value as Json, json};

fn harness_at(width: f32) -> egui_kittest::Harness<'static, SheetApp> {
    let mut session = Session::new();
    session.new_workbook();
    let mut h = egui_kittest::Harness::builder().with_size(vec2(width, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        SheetApp::new(session, Default::default()),
    );
    h.run_steps(6);
    h
}

/// Wide enough that every tab is fully on screen: these tests are about what a click does, not
/// about the layout (the layout has its own test below).
fn harness() -> egui_kittest::Harness<'static, SheetApp> {
    harness_at(2400.0)
}

fn control(h: &mut egui_kittest::Harness<'static, SheetApp>, method: &str, params: Json) -> Json {
    let ctx = h.ctx.clone();
    match handle(h.state_mut(), &ctx, method, &params) {
        Outcome::Done(v) => v,
        Outcome::Screenshot { .. } => json!(null),
    }
}

fn run(h: &mut egui_kittest::Harness<'static, SheetApp>, id: &str, params: Json) {
    h.state_mut().run(id, params).unwrap_or_else(|e| panic!("{id}: {e}"));
    h.run_steps(2);
}

fn tab(h: &mut egui_kittest::Harness<'static, SheetApp>, name: &str) {
    h.state_mut().ui.ribbon_tab = name.into();
    h.run_steps(3);
}

fn click(h: &mut egui_kittest::Harness<'static, SheetApp>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(4);
}

fn dialog_name(h: &egui_kittest::Harness<'static, SheetApp>) -> Option<String> {
    h.state().dialog.as_ref().map(|d| d.name.clone())
}

/// A small, decodable PNG: a sheet background refuses bytes the grid cannot paint.
fn tiny_png() -> String {
    let mut bytes = Vec::new();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([40, 120, 200, 255]))
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    gridcraft_engine::io::base64_encode(&bytes)
}

#[test]
fn controls_whose_command_only_reports_data_show_the_result() {
    let mut h = harness();
    for (tab_name, label, dialog) in [
        ("Home", "Add-ins", "addIns"),
        ("Data", "Queries & Connections", "queriesConnections"),
        ("Review", "Thesaurus", "thesaurus"),
        ("View", "Custom Views", "customViews"),
    ] {
        tab(&mut h, tab_name);
        click(&mut h, label);
        assert_eq!(dialog_name(&h).as_deref(), Some(dialog), "{tab_name} › {label} opens {dialog}");
        assert!(h.state().message.is_none(), "{tab_name} › {label} must not raise an error: {:?}", h.state().message);
        let shown = h.state().dialog.as_ref().and_then(|d| d.result.clone()).unwrap_or(Json::Null);
        assert!(!shown.is_null(), "{dialog} shows what {label} returned");
        control(&mut h, "ui.dialog.cancel", json!({}));
        h.run_steps(2);
    }
}

#[test]
fn thesaurus_looks_up_the_active_cells_word() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["hello"]]}));
    run(&mut h, "selection.set", json!({"cell": "A1"}));
    tab(&mut h, "Review");
    click(&mut h, "Thesaurus");
    let d = h.state().dialog.as_ref().expect("Thesaurus opens its dialog");
    assert_eq!(d.values["word"], "hello", "the active cell's word is filled in");
    assert!(h.state().message.is_none());
    click(&mut h, "Look Up");
    assert!(h.state().message.is_none());
    let result = h.state().dialog.as_ref().and_then(|d| d.result.clone()).unwrap_or(Json::Null);
    assert!(result.is_array(), "Look Up lists related words (or none): {result}");
}

#[test]
fn consolidate_opens_its_dialog_and_merges_the_named_sources() {
    let mut h = harness();
    for (name, numbers) in [("East", 10), ("West", 20)] {
        run(&mut h, "home.insertSheet", json!({}));
        run(&mut h, "sheet.rename", json!({"name": name}));
        run(&mut h, "range.setValues", json!({"range": "A1", "values": [[numbers, numbers + 1]]}));
    }
    run(&mut h, "sheet.activate", json!({"sheet": 0}));
    run(&mut h, "selection.set", json!({"cell": "A1"}));
    tab(&mut h, "Data");
    click(&mut h, "Consolidate");
    let d = h.state().dialog.as_ref().expect("Consolidate opens its dialog");
    assert_eq!(d.name, "consolidate");
    assert!(h.state().message.is_none(), "the button must not run the command without sources");
    control(&mut h, "ui.dialog.set", json!({"field": "sources", "value": "East!A1:B1;West!A1:B1"}));
    control(&mut h, "ui.dialog.confirm", json!({}));
    h.run_steps(3);
    assert!(h.state().dialog.is_none(), "OK closes the dialog");
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let sheet = h.state().session.active().and_then(|d| d.wb.active().cloned()).expect("active sheet");
    let at = |a: &str| sheet.value(CellRef::parse(a).unwrap()).display();
    assert_eq!((at("A1"), at("B1")), ("30".to_string(), "32".to_string()), "both sources are summed at the destination");
}

/// The Consolidate dialog defaults its destination to the active cell, not the selection's start:
/// a B2 active cell in A1:B3 consolidates at B2 instead of overwriting A1. The address is
/// qualified with the sheet the dialog was opened on, so OK writes where the user sees it.
#[test]
fn consolidate_defaults_its_destination_to_the_active_cell() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1:B3", "values": [[1, 2], [3, 4], [5, 6]]}));
    run(&mut h, "selection.set", json!({"range": "A1:B3", "active": "B2"}));
    tab(&mut h, "Data");
    click(&mut h, "Consolidate");
    let d = h.state().dialog.as_ref().expect("Consolidate opens its dialog");
    assert_eq!(
        d.values.get("destination").and_then(Json::as_str),
        Some("Sheet1!B2"),
        "the destination is the active cell on its own sheet: {:?}",
        d.values.get("destination")
    );
}

/// Pressing Enter on the focused Consolidate ribbon button opens its dialog without the dialog
/// consuming the same press as OK and refusing its empty form.
#[test]
fn consolidate_button_enter_keeps_the_dialog_open_without_an_error() {
    let mut h = harness();
    tab(&mut h, "Data");
    let button = h.get_by_role_and_label(egui::accesskit::Role::Button, "Consolidate");
    button.focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(dialog_name(&h).as_deref(), Some("consolidate"), "Enter opens the Consolidate dialog");
    assert!(h.state().message.is_none(), "the opening Enter must not confirm the empty form: {:?}", h.state().message);
    assert!(h.state().dialog.is_some(), "the Consolidate dialog stays open after the opening Enter");
}

#[test]
fn pivot_chart_asks_for_the_report_instead_of_failing() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    tab(&mut h, "Insert");
    click(&mut h, "PivotChart");
    assert_eq!(dialog_name(&h).as_deref(), Some("pivotChart"), "a plain range asks which report to chart");
    assert!(h.state().message.is_none(), "no `pivot` error: {:?}", h.state().message);
    assert!(
        h.state().dialog.as_ref().is_some_and(|d| d.result.as_ref().and_then(Json::as_array).is_some()),
        "the dialog lists the workbook's PivotTables"
    );
    control(&mut h, "ui.dialog.cancel", json!({}));
    h.run_steps(2);

    // A PivotTable at the active cell is charted straight away, as before.
    run(&mut h, "insert.pivotTable", json!({"source": "Sheet1!A1:B3", "rows": ["Region"], "values": ["Sales"]}));
    let anchor = h.state().session.active().and_then(|d| d.wb.active().and_then(|sh| sh.pivots.first().map(|p| p.anchor)));
    let Some(anchor) = anchor else { panic!("the PivotTable was created") };
    run(&mut h, "selection.set", json!({"cell": anchor.a1()}));
    tab(&mut h, "Insert");
    click(&mut h, "PivotChart");
    assert!(h.state().dialog.is_none(), "inside a PivotTable the button charts it at once");
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    assert_eq!(h.state().session.active().and_then(|d| d.wb.active().map(|sh| sh.charts.len())), Some(1));
    let chart = h.state().session.active().and_then(|d| d.wb.active().and_then(|sh| sh.charts.first().map(|c| c.id)));
    assert_eq!(h.state().selected_chart(), chart, "the inserted PivotChart is selected, so Chart Design applies to it");
}

/// A report whose name reads as a cell (`A1`) is submitted by id, so the dialog charts it instead
/// of the engine parsing the name as a cell reference and failing.
#[test]
fn pivot_chart_dialog_targets_a_report_named_like_a_cell() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    run(
        &mut h,
        "insert.pivotTable",
        json!({"source": "Sheet1!A1:B3", "rows": ["Region"], "values": ["Sales"], "destination": "Sheet1!D1", "name": "A1"}),
    );
    run(&mut h, "selection.set", json!({"cell": "H2"}));
    tab(&mut h, "Insert");
    click(&mut h, "PivotChart");
    assert_eq!(dialog_name(&h).as_deref(), Some("pivotChart"), "outside the report the dialog asks which one to chart");
    assert!(
        h.state().dialog.as_ref().and_then(|d| d.values.get("pivot")).and_then(Json::as_u64).is_some(),
        "the selection is the report id, not its name: {:?}",
        h.state().dialog.as_ref().and_then(|d| d.values.get("pivot"))
    );
    h.get_by_label_contains("OK").click();
    h.run_steps(4);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    assert_eq!(h.state().session.active().and_then(|d| d.wb.active().map(|sh| sh.charts.len())), Some(1));
}

/// Every control on the View tab ends inside the window with room to spare: the Window group's
/// seven controls and Macros used to push the last settings boxes off the right edge. The label
/// widths follow the font (Linux CI fonts measure ~7% wider than Windows'), so the check is a
/// margin budget, not an exact width; at 1200 the tab's compact layout leaves the larger one.
#[test]
fn the_view_tab_fits_at_1200_and_1440_pixels() {
    for width in [1200.0, 1440.0] {
        let mut h = harness_at(width);
        tab(&mut h, "View");
        for label in [
            "Custom Views",
            "Ruler",
            "Gridlines",
            "Formula Bar",
            "Headings",
            "New Window",
            "Arrange All",
            "Freeze Panes",
            "Split",
            "Hide",
            "Unhide",
            "Switch Windows",
            "Display theme",
            "Animations",
            "Interface size",
            "Interface language",
            "Macros",
        ] {
            // The ribbon is the band above the sheet; a status-bar label of the same name is not it.
            let rect =
                h.query_all_by_label(label).map(|n| n.rect()).find(|r| r.min.y < 170.0).unwrap_or_else(|| panic!("{label} is on the View tab"));
            // 1200 uses the compact layout, which must leave room for the wider CI font metrics.
            let margin = if width <= 1200.0 { 40.0 } else { 24.0 };
            assert!(rect.max.x <= width - margin, "{label} ends at {:.0} px, leaving less than {margin:.0} px of a {width:.0} px window", rect.max.x);
            assert!(rect.max.y <= 164.0, "{label} hangs below the ribbon card, at {:.0} px", rect.max.y);
        }
    }
}

/// Insert ▸ Illustrations keeps one Checkbox button: the rebase once left a second one in the old
/// Cell Controls spot.
#[test]
fn the_insert_tab_has_one_checkbox_button() {
    let mut h = harness();
    tab(&mut h, "Insert");
    assert_eq!(h.query_all_by_label("Checkbox").count(), 1, "one Checkbox button, not two");
    // The button carries its own keytip badge (painted), so the table must resolve one for it.
    assert_eq!(
        gridcraft_ui_egui::keytips::keytip_table::control_badge("N", "insert.checkbox"),
        Some("NCB"),
        "the Checkbox button shows the badge for its direct command"
    );
    click(&mut h, "Checkbox");
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
}

/// Page Layout ▸ Arrange ▸ Selection Pane runs a UI command, so the button and the control
/// channel open the same pane and neither has to write view state directly.
#[test]
fn the_selection_pane_opens_through_its_ui_command() {
    let mut h = harness();
    tab(&mut h, "Page Layout");
    click(&mut h, "Selection Pane");
    assert_eq!(h.state().grid.pane.as_deref(), Some("selection"), "the button opens the pane");
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    // The control channel (and so the CLI/MCP bridge) reaches the same command and toggles it.
    let r = control(&mut h, "command", json!({"command": "view.selectionPane"}));
    assert_eq!((r["ok"].as_bool(), r["result"]["on"].as_bool()), (Some(true), Some(false)), "the second call closes it");
    assert_eq!(h.state().grid.pane, None);
    let r = control(&mut h, "command", json!({"command": "view.selectionPane", "params": {"on": true}}));
    assert_eq!(r["result"]["on"], true);
    assert_eq!(h.state().grid.pane.as_deref(), Some("selection"));
}

/// A `view.selectionPane` request naming another window acts on that window: `run_in` follows the
/// engine to the target before dispatch, so the target window's pane opens (not the origin's),
/// and the origin still shows its own pane afterwards.
#[test]
fn selection_pane_commands_reach_the_named_window() {
    let mut h = harness();
    let w1 = h.state().session.active_window().expect("the harness opens a window");
    run(&mut h, "view.newWindow", json!({}));
    let w2 = h.state().session.active_window().expect("New Window opens a second window");
    assert_ne!(w1, w2, "the two windows have distinct ids");
    h.state_mut().enter_window(w1);
    h.run_steps(2);
    assert_eq!(h.state().grid.pane, None, "window 1 starts with no pane");
    // From window 1, open the pane in window 2: the target's UI state is what changes.
    let r = control(&mut h, "command", json!({"command": "view.selectionPane", "params": {"on": true}, "window": w2}));
    assert_eq!(r["result"]["on"], true, "the targeted call reports the pane open: {r}");
    h.state_mut().enter_window(w2);
    h.run_steps(2);
    assert_eq!(h.state().grid.pane.as_deref(), Some("selection"), "the target window shows the pane");
    h.state_mut().enter_window(w1);
    h.run_steps(2);
    assert_eq!(h.state().grid.pane, None, "the originating window keeps its own pane state");
}

/// An unfilled field reaches `run_or_alert` as `""` or `[]`; blank means absent, so the dialogs
/// open instead of the command failing on an empty PivotTable name or source list.
#[test]
fn blank_pivot_and_consolidate_inputs_open_their_dialogs() {
    let mut h = harness();
    for (command, params, dialog) in [
        ("insert.pivotChart", json!({"pivot": ""}), "pivotChart"),
        ("data.consolidate", json!({"sources": ""}), "consolidate"),
        ("data.consolidate", json!({"sources": []}), "consolidate"),
    ] {
        h.state_mut().run_or_alert(command, params);
        h.run_steps(3);
        assert_eq!(dialog_name(&h).as_deref(), Some(dialog), "{command} with a blank field asks for it");
        assert!(h.state().message.is_none(), "{command} must not raise an error: {:?}", h.state().message);
        control(&mut h, "ui.dialog.cancel", json!({}));
        h.run_steps(2);
    }
}

/// Automate ▸ Scripting Tools keeps the script recorder next to the macro controls: Record
/// Actions runs `automate.recordActions`, and the Macros button still opens the macros dialog.
#[test]
fn the_automate_tab_offers_record_actions_and_macros() {
    let mut h = harness();
    tab(&mut h, "Automate");
    click(&mut h, "Record Actions");
    assert!(h.state().message.is_none(), "Record Actions starts the recorder: {:?}", h.state().message);
    control(&mut h, "ui.dialog.cancel", json!({}));
    h.run_steps(2);
    click(&mut h, "Macros");
    assert_eq!(dialog_name(&h).as_deref(), Some("macros"), "Macros opens the macros dialog");
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    control(&mut h, "ui.dialog.cancel", json!({}));
    h.run_steps(2);
    // Scripting Tools also has All Scripts, which shows the saved scripts instead of discarding
    // what `automate.allScripts` returned.
    click(&mut h, "All Scripts");
    assert_eq!(dialog_name(&h).as_deref(), Some("allScripts"), "All Scripts opens the saved-script list");
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
}

/// Commands the app implements itself rather than the engine (`SheetApp::run_ui_command`). A
/// ribbon control may name one of these; every other id has to be a registered engine command.
const UI_COMMANDS: &[&str] = &["app.language.set", "view.animations", "view.darkMode", "view.interfaceScale", "view.selectionPane", "view.theme"];

/// The command ids a tab's source passes to `act(app, "…")` and `control_keytip(…, "…")`. Ids
/// without a dot are dialog or menu keytip targets, not commands, and are left out.
fn command_ids(src: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut rest = src;
    while let Some(i) = rest.find("act(app, \"") {
        let tail = &rest[i + "act(app, \"".len()..];
        match tail.find('"') {
            Some(j) => ids.push(tail[..j].to_string()),
            None => break,
        }
        rest = tail;
    }
    let mut rest = src;
    while let Some(i) = rest.find("control_keytip(") {
        let tail = &rest[i..];
        let Some(close) = tail.find(");") else { break };
        let call = &tail[..close];
        if let Some(close_quote) = call.rfind('"')
            && let Some(open_quote) = call[..close_quote].rfind('"')
        {
            ids.push(call[open_quote + 1..close_quote].to_string());
        }
        rest = &tail[close..];
    }
    ids
}

/// Every control the ribbon tabs draw names a command that exists: an engine command, or one of
/// the UI commands the app implements itself. A placeholder button that resolves to nothing is
/// exactly the defect #1797 reported, so this reads the tab sources rather than a hand-kept list.
#[test]
fn every_ribbon_control_points_at_a_registered_command() {
    let sources = [
        ("home", include_str!("../src/ribbon/home.rs")),
        ("insert", include_str!("../src/ribbon/insert.rs")),
        ("page_layout", include_str!("../src/ribbon/page_layout.rs")),
        ("formulas", include_str!("../src/ribbon/formulas.rs")),
        ("data", include_str!("../src/ribbon/data.rs")),
        ("review", include_str!("../src/ribbon/review.rs")),
        ("view", include_str!("../src/ribbon/view.rs")),
        ("automate", include_str!("../src/ribbon/automate.rs")),
        ("contextual", include_str!("../src/ribbon/contextual.rs")),
    ];
    let mut missing = Vec::new();
    let mut checked = 0;
    for (file, src) in sources {
        for id in command_ids(src) {
            if !id.contains('.') || id.starts_with("dialog:") {
                continue;
            }
            checked += 1;
            if gridcraft_engine::find_command(&id).is_none() && !UI_COMMANDS.contains(&id.as_str()) {
                missing.push(format!("{file}: {id}"));
            }
        }
    }
    assert!(checked > 100, "the scan found only {checked} control ids; the source layout changed");
    assert!(missing.is_empty(), "ribbon controls with no registered command: {missing:#?}");
}

/// Consolidate's quote-aware splitter keeps unquoted literal apostrophes in sheet names while
/// still ignoring separators inside a quoted name.
#[test]
fn consolidate_splits_references_at_semicolons_outside_quotes() {
    let mut h = harness();
    run(&mut h, "home.insertSheet", json!({"name": "O'Brien"}));
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [[3]]}));
    run(&mut h, "home.insertSheet", json!({"name": "West"}));
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [[4]]}));
    run(&mut h, "sheet.activate", json!({"sheet": 0}));
    run(&mut h, "selection.set", json!({"cell": "D1"}));
    tab(&mut h, "Data");
    click(&mut h, "Consolidate");
    control(&mut h, "ui.dialog.set", json!({"field": "sources", "value": "O'Brien!A1;West!A1"}));
    control(&mut h, "ui.dialog.set", json!({"field": "destination", "value": "D1"}));
    control(&mut h, "ui.dialog.confirm", json!({}));
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let sheet = h.state().session.active().and_then(|d| d.wb.active().cloned()).expect("active sheet");
    assert_eq!(sheet.value(CellRef::parse("D1").unwrap()).display(), "7", "both unquoted sources consolidated");
}

/// Insert › PivotTable › Recommended PivotTables asks which suggestion to apply instead of
/// throwing the list away: the dialog lists them, and OK inserts the picked one.
#[test]
fn recommended_pivot_tables_list_their_suggestions_and_apply_the_pick() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    run(&mut h, "selection.set", json!({"range": "A1:B3"}));
    tab(&mut h, "Insert");
    click(&mut h, "PivotTable options");
    click(&mut h, "Recommended PivotTables");
    assert_eq!(dialog_name(&h).as_deref(), Some("recommendedPivotTables"), "the menu item asks which suggestion to insert");
    assert!(h.state().message.is_none(), "no missing-`apply` error: {:?}", h.state().message);
    let d = h.state().dialog.as_ref().expect("Recommended PivotTables opens its dialog");
    assert_eq!(d.values.get("apply").and_then(Json::as_u64), Some(0), "the first suggestion is preselected");
    assert!(
        d.result.as_ref().and_then(|r| r.get("suggestions")).and_then(Json::as_array).is_some_and(|a| a.len() > 1),
        "the dialog lists the suggestions: {:?}",
        d.result
    );
    control(&mut h, "ui.dialog.set", json!({"field": "apply", "value": 1}));
    control(&mut h, "ui.dialog.confirm", json!({}));
    h.run_steps(3);
    assert!(h.state().dialog.is_none(), "OK closes the dialog");
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    assert_eq!(h.state().session.active().and_then(|d| d.wb.active().map(|sh| sh.pivots.len())), Some(1));
}

/// The dialog pins the range its suggestions came from: moving the selection while it stays open
/// still applies the suggestion the user saw, not an index into a list for the new range.
#[test]
fn recommended_pivot_tables_apply_the_pinned_source() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    run(&mut h, "range.setValues", json!({"range": "D1", "values": [["Area", "Costs"], ["North", 7], ["South", 9]]}));
    run(&mut h, "selection.set", json!({"range": "A1:B3"}));
    tab(&mut h, "Insert");
    click(&mut h, "PivotTable options");
    click(&mut h, "Recommended PivotTables");
    let d = h.state().dialog.as_ref().expect("Recommended PivotTables opens its dialog");
    let pinned = d.values.get("source").and_then(Json::as_str).map(str::to_string).expect("the dialog pins the source it listed");
    assert_eq!(
        d.result.as_ref().and_then(|r| r.get("source")).and_then(Json::as_str),
        Some(pinned.as_str()),
        "the pinned source is the one the engine listed"
    );
    // Another range with its own suggestions: OK still builds from the pinned one.
    run(&mut h, "selection.set", json!({"range": "D1:E3"}));
    control(&mut h, "ui.dialog.set", json!({"field": "source", "value": "D1:E3"}));
    assert_eq!(
        h.state().dialog.as_ref().and_then(|d| d.values.get("source")).and_then(Json::as_str),
        Some(pinned.as_str()),
        "a control cannot swap the source behind the displayed suggestions"
    );
    control(&mut h, "ui.dialog.set", json!({"field": "apply", "value": 1}));
    control(&mut h, "ui.dialog.confirm", json!({}));
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let source = h.state().session.active().and_then(|d| d.wb.active().and_then(|sh| sh.pivots.first().map(|p| p.source.clone())));
    assert_eq!(source.as_deref(), Some(pinned.as_str()), "the PivotTable uses the range the dialog listed");
}

/// A client that queues `ui.dialog` and `ui.dialog.confirm` before any rendering pass charts a
/// report: the dialog preselects one when it opens, not only when it is drawn.
#[test]
fn pivot_chart_confirms_before_it_renders() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    run(&mut h, "insert.pivotTable", json!({"source": "Sheet1!A1:B3", "rows": ["Region"], "values": ["Sales"], "destination": "Sheet1!D1"}));
    run(&mut h, "selection.set", json!({"cell": "H2"}));
    control(&mut h, "ui.dialog", json!({"name": "pivotChart"}));
    assert!(
        h.state().dialog.as_ref().and_then(|d| d.values.get("pivot")).and_then(Json::as_u64).is_some(),
        "the dialog preselects the workbook's report when it opens"
    );
    control(&mut h, "ui.dialog.confirm", json!({}));
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    assert_eq!(h.state().session.active().and_then(|d| d.wb.active().map(|sh| sh.charts.len())), Some(1));
}

/// The dialog stores the matched report's numeric id even when its name reads as a cell (`A1`):
/// the engine reads a string `pivot` as a name or a cell, so a name left in place would chart the
/// wrong report (or fail) when OK runs before a render pass.
#[test]
fn pivot_chart_preselects_the_id_of_a_report_named_like_a_cell() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    run(
        &mut h,
        "insert.pivotTable",
        json!({"source": "Sheet1!A1:B3", "rows": ["Region"], "values": ["Sales"], "destination": "Sheet1!D1", "name": "A1"}),
    );
    let anchor = h.state().session.active().and_then(|d| d.wb.active().and_then(|sh| sh.pivots.first().map(|p| p.anchor)));
    let Some(anchor) = anchor else { panic!("the PivotTable was created") };
    // Inside the report the app charts it at once; a client can still ask for the dialog by name.
    run(&mut h, "selection.set", json!({"cell": anchor.a1()}));
    control(&mut h, "ui.dialog", json!({"name": "pivotChart"}));
    let pivot = h.state().dialog.as_ref().and_then(|d| d.values.get("pivot")).cloned();
    assert!(pivot.as_ref().and_then(Json::as_u64).is_some(), "the dialog stores the report id, not its cell-like name: {pivot:?}");
    control(&mut h, "ui.dialog.confirm", json!({}));
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    assert_eq!(h.state().session.active().and_then(|d| d.wb.active().map(|sh| sh.charts.len())), Some(1));
}

/// The Consolidate default destination follows the sheet it was opened on by identity: renaming
/// that sheet and giving another sheet its old name must not move the consolidation there.
#[test]
fn consolidate_default_destination_follows_a_renamed_sheet() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [[5]]}));
    run(&mut h, "home.insertSheet", json!({"name": "Sheet2"}));
    run(&mut h, "sheet.activate", json!({"sheet": "Sheet1"}));
    run(&mut h, "selection.set", json!({"cell": "D1"}));
    tab(&mut h, "Data");
    click(&mut h, "Consolidate");
    assert_eq!(
        h.state().dialog.as_ref().and_then(|d| d.values.get("destination")).and_then(Json::as_str),
        Some("Sheet1!D1"),
        "the default destination names the opening sheet"
    );
    run(&mut h, "sheet.rename", json!({"sheet": 0, "name": "Old"}));
    run(&mut h, "sheet.rename", json!({"sheet": 1, "name": "Sheet1"}));
    run(&mut h, "sheet.activate", json!({"sheet": "Old"}));
    control(&mut h, "ui.dialog.set", json!({"field": "sources", "value": "Old!A1"}));
    control(&mut h, "ui.dialog.confirm", json!({}));
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let doc = h.state().session.active().expect("active workbook");
    let old = doc.wb.sheets.iter().find(|s| s.name == "Old").expect("the opening sheet");
    assert_eq!(old.value(CellRef::parse("D1").unwrap()).display(), "5", "the untouched default writes to the opening sheet");
    let replacement = doc.wb.sheets.iter().find(|s| s.name == "Sheet1").expect("the sheet that took the old name");
    assert_eq!(replacement.value(CellRef::parse("D1").unwrap()).display(), "", "the replacement sheet is untouched");
}

/// A failed confirmation leaves the dialog open with its resolved default; renaming the sheet
/// again must still re-qualify that internal value against the opening worksheet's identity.
#[test]
fn consolidate_retries_keep_the_default_destination_on_the_opening_sheet() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [[5]]}));
    run(&mut h, "home.insertSheet", json!({"name": "Sheet2"}));
    run(&mut h, "sheet.activate", json!({"sheet": "Sheet1"}));
    run(&mut h, "selection.set", json!({"cell": "D1"}));
    tab(&mut h, "Data");
    click(&mut h, "Consolidate");
    run(&mut h, "sheet.rename", json!({"sheet": 0, "name": "Renamed"}));
    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(false), "empty sources fail and keep the dialog: {r}");
    assert!(h.state().dialog.is_some(), "the failed dialog stays open");
    assert_eq!(
        h.state().dialog.as_ref().and_then(|d| d.values.get("destination")).and_then(Json::as_str),
        Some("Renamed!D1"),
        "the resolver stored the current sheet name"
    );
    run(&mut h, "sheet.rename", json!({"sheet": 0, "name": "Final"}));
    run(&mut h, "sheet.rename", json!({"sheet": 1, "name": "Renamed"}));
    run(&mut h, "sheet.activate", json!({"sheet": "Final"}));
    control(&mut h, "ui.dialog.set", json!({"field": "sources", "value": "Final!A1"}));
    control(&mut h, "ui.dialog.confirm", json!({}));
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let doc = h.state().session.active().expect("active workbook");
    let final_sheet = doc.wb.sheets.iter().find(|s| s.name == "Final").expect("the opening sheet");
    assert_eq!(final_sheet.value(CellRef::parse("D1").unwrap()).display(), "5", "the retry still targets Final");
    let replacement = doc.wb.sheets.iter().find(|s| s.name == "Renamed").expect("the sheet that took the old name");
    assert_eq!(replacement.value(CellRef::parse("D1").unwrap()).display(), "", "the replacement sheet is untouched");
}

/// A nonempty PivotChart chooser refuses a cleared selection rather than letting the engine fall
/// back to the active cell or last report, even after a rendering pass.
#[test]
fn pivot_chart_chooser_refuses_a_missing_selection() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    run(&mut h, "insert.pivotTable", json!({"source": "Sheet1!A1:B3", "rows": ["Region"], "values": ["Sales"], "destination": "Sheet1!D1"}));
    run(&mut h, "selection.set", json!({"cell": "H2"}));
    control(&mut h, "ui.dialog", json!({"name": "pivotChart"}));
    control(&mut h, "ui.dialog.set", json!({"field": "pivot", "value": null}));
    h.run_steps(3);
    assert!(
        h.state().dialog.as_ref().and_then(|d| d.values.get("pivot")).is_some_and(|v| v.is_null()),
        "rendering must keep an explicit null selection cleared"
    );
    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(false), "a missing selection is refused: {r}");
    assert_eq!(h.state().session.active().and_then(|d| d.wb.active().map(|sh| sh.charts.len())), Some(0), "no default report is charted");
}

/// A PivotChart chooser keeps an explicit unknown report id for confirmation to reject, before
/// and after a rendering pass, instead of writing the first report's id into the dialog.
#[test]
fn pivot_chart_rejects_an_unknown_report_id_before_and_after_rendering() {
    for render_first in [false, true] {
        let mut h = harness();
        run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
        run(&mut h, "insert.pivotTable", json!({"source": "Sheet1!A1:B3", "rows": ["Region"], "values": ["Sales"], "destination": "Sheet1!D1"}));
        run(&mut h, "selection.set", json!({"cell": "H2"}));
        control(&mut h, "ui.dialog", json!({"name": "pivotChart"}));
        control(&mut h, "ui.dialog.set", json!({"field": "pivot", "value": 999}));
        if render_first {
            h.run_steps(3);
        }
        let shown = h.state().dialog.as_ref().and_then(|d| d.values.get("pivot")).cloned();
        assert_eq!(shown, Some(json!(999)), "render_first={render_first}: the unknown id is preserved");
        let r = control(&mut h, "ui.dialog.confirm", json!({}));
        assert_eq!(r["ok"], json!(false), "render_first={render_first}: the unknown report is refused: {r}");
        assert_eq!(
            h.state().session.active().and_then(|d| d.wb.active().map(|sh| sh.charts.len())),
            Some(0),
            "render_first={render_first}: no chart is created for another report"
        );
    }
}

/// Consolidate parses its Reference text quote-aware, so a semicolon inside a quoted sheet name is
/// not a source separator.
#[test]
fn consolidate_reads_a_quoted_sheet_name_with_a_semicolon() {
    let mut h = harness();
    run(&mut h, "home.insertSheet", json!({"name": "East;West"}));
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [[7]]}));
    run(&mut h, "sheet.activate", json!({"sheet": 0}));
    run(&mut h, "selection.set", json!({"cell": "D1"}));
    tab(&mut h, "Data");
    click(&mut h, "Consolidate");
    control(&mut h, "ui.dialog.set", json!({"field": "sources", "value": "'East;West'!A1"}));
    control(&mut h, "ui.dialog.confirm", json!({}));
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let sheet = h.state().session.active().and_then(|d| d.wb.active().cloned()).expect("active sheet");
    assert_eq!(sheet.value(CellRef::parse("D1").unwrap()).display(), "7", "the quoted semicolon sheet name is one source");
}

/// Recommended PivotTables pins a named table by its identity: renaming the table and letting
/// another table take its old name must apply the suggestion to the original table.
#[test]
fn recommended_pivot_tables_bind_a_named_table_across_rename_and_reuse() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    run(&mut h, "insert.table", json!({"range": "A1:B3", "name": "Sales"}));
    run(&mut h, "selection.set", json!({"cell": "A1"}));
    tab(&mut h, "Insert");
    click(&mut h, "PivotTable options");
    click(&mut h, "Recommended PivotTables");
    let d = h.state().dialog.as_ref().expect("Recommended PivotTables opens its dialog");
    assert_eq!(d.values.get("source").and_then(Json::as_str), Some("Sales"), "the table default is the source");
    run(&mut h, "table.rename", json!({"table": "Sales", "name": "Original"}));
    run(&mut h, "home.insertSheet", json!({"name": "Other"}));
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["North", 90], ["South", 80]]}));
    run(&mut h, "insert.table", json!({"range": "A1:B3", "name": "Sales"}));
    run(&mut h, "sheet.activate", json!({"sheet": 0}));
    control(&mut h, "ui.dialog.confirm", json!({}));
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let source = h.state().session.active().and_then(|d| d.wb.sheets.iter().flat_map(|s| s.pivots.iter()).next().map(|p| p.source.clone()));
    assert_eq!(source.as_deref(), Some("Original"), "the PivotTable follows the table the chooser listed, not the one that took its name");
}

/// A table removed and replaced at the same range with the same headers (and reused id) is not
/// mistaken for the table the chooser listed.
#[test]
fn recommended_pivot_tables_reject_a_replacement_table_at_the_same_range() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    run(&mut h, "insert.table", json!({"range": "A1:B3", "name": "Sales"}));
    run(&mut h, "selection.set", json!({"cell": "A1"}));
    tab(&mut h, "Insert");
    click(&mut h, "PivotTable options");
    click(&mut h, "Recommended PivotTables");
    assert_eq!(h.state().dialog.as_ref().and_then(|d| d.values.get("source")).and_then(Json::as_str), Some("Sales"));
    run(&mut h, "table.convertToRange", json!({"table": "Sales"}));
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["North", 90], ["South", 80]]}));
    run(&mut h, "insert.table", json!({"range": "A1:B3", "name": "Sales"}));
    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(false), "the replacement table is refused: {r}");
    let pivots = h.state().session.active().map(|d| d.wb.sheets.iter().map(|s| s.pivots.len()).sum::<usize>()).unwrap_or(0);
    assert_eq!(pivots, 0, "no PivotTable is built from the replacement table");
}

/// Recommended PivotTables pins its source by worksheet identity: renaming the source sheet and
/// giving another sheet its old name must not build the PivotTable from the replacement's data.
#[test]
fn recommended_pivot_tables_follow_the_pinned_sheet_after_a_rename() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    run(&mut h, "home.insertSheet", json!({"name": "Sheet2"}));
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["North", 90], ["South", 80]]}));
    run(&mut h, "sheet.activate", json!({"sheet": 0}));
    run(&mut h, "selection.set", json!({"range": "A1:B3"}));
    tab(&mut h, "Insert");
    click(&mut h, "PivotTable options");
    click(&mut h, "Recommended PivotTables");
    let d = h.state().dialog.as_ref().expect("Recommended PivotTables opens its dialog");
    assert_eq!(d.values.get("source").and_then(Json::as_str), Some("Sheet1!$A$1:$B$3"));
    run(&mut h, "sheet.rename", json!({"sheet": 0, "name": "Old"}));
    run(&mut h, "sheet.rename", json!({"sheet": 1, "name": "Sheet1"}));
    control(&mut h, "ui.dialog.confirm", json!({}));
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let source = h.state().session.active().and_then(|d| d.wb.sheets.iter().flat_map(|s| s.pivots.iter()).next().map(|p| p.source.clone()));
    assert_eq!(source.as_deref(), Some("Old!$A$1:$B$3"), "the PivotTable reads the sheet the dialog listed, not the one that took its name");
}

/// Clicking a suggestion row (not only setting `apply`) applies the clicked suggestion's recipe.
#[test]
fn recommended_pivot_tables_click_applies_the_clicked_suggestion() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    run(&mut h, "selection.set", json!({"range": "A1:B3"}));
    tab(&mut h, "Insert");
    click(&mut h, "PivotTable options");
    click(&mut h, "Recommended PivotTables");
    let suggestions = h
        .state()
        .dialog
        .as_ref()
        .and_then(|d| d.result.as_ref())
        .and_then(|r| r.get("suggestions"))
        .and_then(Json::as_array)
        .cloned()
        .expect("the dialog lists its suggestions");
    let second = suggestions.get(1).cloned().expect("at least two suggestions");
    let title = second.get("title").and_then(Json::as_str).expect("a title").to_string();
    assert_ne!(Some(title.as_str()), suggestions[0].get("title").and_then(Json::as_str), "the second suggestion differs from the first");
    h.get_by_label(&title).click();
    h.run_steps(3);
    control(&mut h, "ui.dialog.confirm", json!({}));
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let pt =
        h.state().session.active().and_then(|d| d.wb.sheets.iter().flat_map(|s| s.pivots.iter()).next().cloned()).expect("the PivotTable is created");
    assert_eq!(pt.rows[0].source_col, "Region");
    assert_eq!(pt.values[0].func, gridcraft_engine::model::PivotFunc::Count, "the clicked suggestion's recipe is applied: {second}");
}

/// A PivotChart chooser refuses a report that changed while it stayed open: deleting the
/// displayed report and creating another one that reuses its numeric id must not chart the new one.
#[test]
fn pivot_chart_refuses_a_report_replaced_while_the_chooser_is_open() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    run(&mut h, "insert.pivotTable", json!({"source": "Sheet1!A1:B3", "rows": ["Region"], "values": ["Sales"], "destination": "Sheet1!D1"}));
    run(&mut h, "selection.set", json!({"cell": "H2"}));
    control(&mut h, "ui.dialog", json!({"name": "pivotChart"}));
    let old = h.state().dialog.as_ref().and_then(|d| d.values.get("pivot")).and_then(Json::as_u64).expect("the chooser preselects the report");
    run(&mut h, "pivot.delete", json!({"pivot": old}));
    run(
        &mut h,
        "insert.pivotTable",
        json!({"source": "Sheet1!A1:B3", "rows": ["Sales"], "values": ["Region"], "destination": "Sheet1!D1", "name": "Replacement"}),
    );
    let replacement = h.state().session.active().and_then(|d| d.wb.sheets.iter().flat_map(|s| s.pivots.iter()).next().map(|p| p.id));
    assert_eq!(replacement, Some(old as u32), "the replacement reuses the id the chooser stored");
    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(false), "the stale selection is refused: {r}");
    assert_eq!(
        h.state().session.active().and_then(|d| d.wb.active().map(|sh| sh.charts.len())),
        Some(0),
        "no chart of a report the chooser did not display"
    );
}

/// The empty PivotChart chooser is Close-only: a confirmation cannot chart a report created after
/// it opened, even when the stored pivot value is cleared.
#[test]
fn empty_pivot_chart_chooser_refuses_a_later_report() {
    let mut h = harness();
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    tab(&mut h, "Insert");
    click(&mut h, "PivotChart");
    assert_eq!(dialog_name(&h).as_deref(), Some("pivotChart"));
    run(&mut h, "insert.pivotTable", json!({"source": "Sheet1!A1:B3", "rows": ["Region"], "values": ["Sales"], "destination": "Sheet1!D1"}));
    control(&mut h, "ui.dialog.set", json!({"field": "pivot", "value": null}));
    let r = control(&mut h, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], json!(false), "the empty chooser has no confirmation command: {r}");
    assert_eq!(h.state().session.active().and_then(|d| d.wb.active().map(|sh| sh.charts.len())), Some(0));
}

/// Many PivotTables stay inside the chooser's scrolled list, keeping OK on screen, and the
/// Chart type combo box is labelled by its visible text.
#[test]
fn pivot_chart_chooser_scrolls_the_report_list_and_labels_its_type_selector() {
    let mut h = harness_at(1200.0);
    run(&mut h, "range.setValues", json!({"range": "A1", "values": [["Region", "Sales"], ["East", 10], ["West", 20]]}));
    for i in 0..45 {
        h.state_mut()
            .run(
                "insert.pivotTable",
                json!({"source": "Sheet1!A1:B3", "rows": ["Region"], "values": ["Sales"], "destination": format!("Sheet1!D{}", 1 + i * 8), "name": format!("Report {i}")}),
            )
            .unwrap();
    }
    run(&mut h, "selection.set", json!({"cell": "Z100"}));
    control(&mut h, "ui.dialog", json!({"name": "pivotChart"}));
    h.run_steps(3);
    assert_eq!(dialog_name(&h).as_deref(), Some("pivotChart"));
    let ok = h.get_by_label_contains("OK").rect();
    assert!(ok.max.y <= 800.0, "OK stays inside the window with many reports: {ok:?}");
    assert!(h.query_by_role_and_label(egui::accesskit::Role::ComboBox, "Chart type:").is_some(), "the Chart type label names its combo box");
}

/// The Split control says what the engine's split actually does: it toggles frozen panes rather
/// than creating independently scrollable panes.
#[test]
fn split_control_discloses_the_frozen_pane_fallback() {
    let mut h = harness();
    tab(&mut h, "View");
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    let rect = h.query_all_by_label("Split").map(|n| n.rect()).find(|r| r.min.y < 170.0).expect("Split on the View tab");
    h.hover_at(rect.center());
    h.run_steps(4);
    assert!(h.query_all_by_value("Split (toggles frozen panes)").next().is_some(), "the Split tooltip explains the frozen-pane fallback");
}

/// Page Layout › Background asks for its picture through the picture dialog, but confirms through
/// `pageLayout.background`: the picture is stored as the sheet's background (marked, at A1), not
/// as a floating picture that Background › Clear could not remove.
#[test]
fn background_confirms_through_the_background_command() {
    let mut h = harness();
    tab(&mut h, "Page Layout");
    click(&mut h, "Background");
    let d = h.state().dialog.as_ref().expect("Background asks for the picture");
    assert_eq!(d.name, "insertPicture");
    assert_eq!(d.command, Some("pageLayout.background"), "the dialog must not insert an unmarked floating picture");
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    control(&mut h, "ui.dialog.set", json!({"field": "base64", "value": tiny_png()}));
    control(&mut h, "ui.dialog.confirm", json!({}));
    h.run_steps(3);
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
    let sh = h.state().session.active().and_then(|d| d.wb.active().cloned()).expect("active sheet");
    assert_eq!(sh.images.len(), 1);
    assert_eq!(sh.background, Some(sh.images[0].id), "the sheet names the picture as its background");
    assert_eq!(sh.images[0].alt, "Sheet background");
    assert_eq!(sh.images[0].anchor.cell, CellRef::parse("A1").unwrap());
}

/// Page Layout › Background also offers Clear Background: the command removes a saved background
/// only with `{"clear": true}`.
#[test]
fn background_menu_clears_the_saved_background() {
    let mut h = harness();
    run(&mut h, "pageLayout.background", json!({"base64": tiny_png()}));
    assert_eq!(h.state().session.active().and_then(|d| d.wb.active().map(|sh| sh.images.len())), Some(1));
    assert!(h.state().session.active().and_then(|d| d.wb.active().and_then(|sh| sh.background)).is_some());
    tab(&mut h, "Page Layout");
    click(&mut h, "Background options");
    click(&mut h, "Clear Background");
    assert_eq!(
        h.state().session.active().and_then(|d| d.wb.active().map(|sh| sh.images.len())),
        Some(0),
        "the menu action clears the saved background"
    );
    assert!(h.state().session.active().and_then(|d| d.wb.active().and_then(|sh| sh.background)).is_none());
    assert!(h.state().message.is_none(), "{:?}", h.state().message);
}
