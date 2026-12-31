//! #1906: the Sort dialog seeds "Sort by" from the active column instead of a
//! free-text box stuck on "A", and the column list offers the region's columns.

use egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;
use gridcraft_ui_egui::SheetApp;
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

/// A harness around the app with `session` loaded.
fn harness(session: Session) -> Harness {
    crate::support::harness(session, 4)
}

/// Header row + three rows; the user's cursor sits in column B (Revenue).
fn sales() -> Session {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Month", "Revenue"], ["Mar", 30], ["Jan", 10], ["Feb", 20]]})).unwrap();
    s.execute("selection.set", json!({"range": "B2"})).unwrap();
    s
}

/// The column of the first sort level in the open dialog.
fn col(h: &Harness) -> String {
    h.state().dialog.as_ref().unwrap().values["levels"][0]["column"].as_str().unwrap_or("<missing>").to_string()
}

/// Sort by starts on the column the cursor is in.
#[test]
fn sort_dialog_seeds_the_active_column() {
    let mut h = harness(sales());
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    assert_eq!(col(&h), "B", "Sort by starts on the column the cursor is in, not A");
}

/// #3446: the closed "Sort by" box shows the column's name, as the open list does
/// ("Revenue", not just the letter "B").
#[test]
fn closed_column_box_shows_the_column_name() {
    use egui::accesskit::Role;
    let mut h = harness(sales());
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    let shown: Vec<String> = h.get_all_by_role(Role::ComboBox).filter_map(|n| n.value()).collect();
    assert!(shown.iter().any(|v| v == "Revenue"), "the Sort by box shows the column name: {shown:?}");
}

/// Add Level picks a column no other level uses.
#[test]
fn add_level_picks_a_column_no_level_uses_yet() {
    let mut h = harness(sales());
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    // Level 1 seeded B; clicking "Add Level" must not default level 2 to B too (#1906 review).
    h.run_steps(6);
    h.get_by_label("Add Level").click();
    h.run_steps(6);
    let cols: Vec<String> = h.state().dialog.as_ref().unwrap().values["levels"]
        .as_array()
        .map(|a| a.iter().filter_map(|l| l["column"].as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    assert_eq!(cols.len(), 2, "two levels after Add Level");
    assert_ne!(cols[0], cols[1], "the second level defaults to a different column: {cols:?}");
}

/// Add Level is not limited by the number of columns (Excel allows many levels): with every
/// column in use it adds a level on the selected level's column, and never one outside the range.
#[test]
fn add_level_keeps_adding_levels_when_every_column_is_used() {
    let mut s = sales();
    s.execute("selection.set", json!({"range": "A1:A4", "active": "A2"})).unwrap();
    let mut h = harness(s);
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    for _ in 0..2 {
        h.get_by_label("Add Level").click();
        h.run_steps(4);
    }
    let levels = h.state().dialog.as_ref().unwrap().values["levels"].as_array().unwrap();
    assert_eq!(levels.len(), 3, "Add Level stays available with one column");
    assert!(levels.iter().all(|l| l["column"] == "A"), "no level uses a column outside A: {levels:?}");
}

/// In the interface languages whose scripts the bundled fonts cover (CJK and Vietnamese need the
/// optional font repo, and the Indian languages run when it has their face), the toolbar (level
/// buttons and the headers checkbox) stays on one row without overlapping: the window widens for a
/// longer translation.
#[test]
fn toolbar_fits_without_overlap_in_every_language() {
    use gridcraft_ui_egui::i18n::Language;
    let languages = Language::offered().into_iter().filter(|l| !matches!(l, Language::Ja | Language::Ko | Language::Zh | Language::Vi));
    for language in languages.filter(|l| crate::support::indian_script_drawable(*l)) {
        let mut app = crate::common::app(sales());
        app.ui.language = language;
        let mut h = crate::support::app_harness(app, 4);
        h.state_mut().open_dialog("sort", json!({}));
        h.run_steps(6);
        let rects: Vec<egui::Rect> = ["Add Level", "Delete Level", "Copy Level", "Move Up", "Move Down", "My list has headers"]
            .iter()
            .map(|key| h.get_by_label(language.tr(key)).rect())
            .collect();
        let code = language.code();
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                assert!(!a.intersects(*b), "{code}: toolbar items overlap: {a:?} {b:?}");
            }
            assert!((a.center().y - rects[0].center().y).abs() < 12.0, "{code}: the toolbar wrapped: {rects:?}");
        }
    }
}

/// Escape restores every selected area and the active cell.
#[test]
fn sort_dialog_restores_all_selected_areas_and_the_active_cell() {
    let mut s = sales();
    s.execute("selection.set", json!({"range": "A1:A4,B1:B4", "active": "B2"})).unwrap();
    let mut h = harness(s);
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::Key {
        key: Key::Escape,
        physical_key: Some(Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(2);
    let selection = &h.state().session.active().unwrap().selection;
    assert_eq!(selection.a1(), "A1:A4,B1:B4");
    assert_eq!(selection.active.a1(), "B2");
}

/// Cancel after toggling headers restores the original selection.
#[test]
fn sort_dialog_restores_initial_selection_after_header_toggle() {
    let mut h = harness(sales());
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    h.get_by_label("My list has headers").click();
    h.run_steps(2);
    h.get_by_label(" Cancel ").click();
    h.run_steps(2);
    let selection = &h.state().session.active().unwrap().selection;
    assert_eq!(selection.a1(), "B2");
    assert_eq!(selection.active.a1(), "B2");
}

/// OK after toggling headers restores the original selection.
#[test]
fn sort_dialog_restores_initial_selection_after_confirming_with_header_toggle() {
    let mut h = harness(sales());
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    h.get_by_label("My list has headers").click();
    h.run_steps(2);
    h.get_by_label("   OK   ").click();
    h.run_steps(2);
    let selection = &h.state().session.active().unwrap().selection;
    assert_eq!(selection.a1(), "B2");
    assert_eq!(selection.active.a1(), "B2");
}

/// OK sorts the rows by the seeded column.
#[test]
fn sorting_by_the_seeded_column_orders_the_rows() {
    let mut h = harness(sales());
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    // Accept the dialog: rows must come back ordered by Revenue (10, 20, 30).
    h.input_mut().events.push(egui::Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(2);
    let d = h.state().session.active().unwrap();
    let sh = d.wb.active().unwrap();
    let nums: Vec<i64> = (1..4).map(|r| sh.value(gridcraft_engine::core::CellRef::new(r, 1))).filter_map(|v| v.as_f64().map(|n| n as i64)).collect();
    assert_eq!(nums, vec![10, 20, 30], "sort ran on the seeded column B");
}

/// A whole-row selection keeps custom row geometry with each sorted record through Custom Sort.
#[test]
fn custom_sort_preserves_whole_row_geometry_after_range_trimming() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1", "values": [["Month", "Revenue", "Outside"], ["Mar", 30, "mar"], ["Jan", 10, "jan"], ["Feb", 20, "feb"]]}),
    )
    .unwrap();
    s.execute("insert.table", json!({"range": "A1:B4", "header": true})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "2:2", "height": 48})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "3:3", "height": 24})).unwrap();
    s.execute("selection.set", json!({"range": "1:4", "active": "A1"})).unwrap();
    let mut h = harness(s);
    h.state_mut().run("data.sort", json!({})).unwrap();
    h.run_steps(2);
    let set_range = gridcraft_ui_egui::control::handle(
        h.state_mut(),
        &egui::Context::default(),
        "ui.dialog.set",
        &json!({"field": "range", "value": "Sheet1!A1:C4,A1:B4"}),
    );
    assert!(matches!(set_range, gridcraft_ui_egui::control::Outcome::Done(_)));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(2);
    let state = h.state();
    let sh = state.session.active().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(gridcraft_engine::core::CellRef::new(1, 0)).as_text(), Some("Feb"));
    assert_eq!(sh.value(gridcraft_engine::core::CellRef::new(1, 2)).as_text(), Some("feb"), "whole-row sorting moves cells outside the table too");
    assert_eq!(sh.rows.get(&1).and_then(|info| info.size), None, "the February record has default height");
    assert_eq!(sh.value(gridcraft_engine::core::CellRef::new(2, 0)).as_text(), Some("Jan"));
    assert_eq!(sh.rows[&2].size, Some(24.0), "the January record keeps its custom height");
    assert_eq!(sh.value(gridcraft_engine::core::CellRef::new(3, 0)).as_text(), Some("Mar"));
    assert_eq!(sh.rows[&3].size, Some(48.0), "the March record keeps its custom height");
    assert_eq!(state.session.active().unwrap().selection.a1(), "1:4", "confirm restores the opening whole-row selection");
}

#[test]
fn retargeting_custom_sort_clears_the_original_whole_row_intent() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute(
        "range.setValues",
        json!({"range": "A1", "values": [["Month", "Revenue", "Outside"], ["Mar", 30, "mar"], ["Jan", 10, "jan"], ["Feb", 20, "feb"]]}),
    )
    .unwrap();
    s.execute("insert.table", json!({"range": "A1:B4", "header": true})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "2:2", "height": 48})).unwrap();
    s.execute("home.rowHeight", json!({"rows": "3:3", "height": 24})).unwrap();
    s.execute("selection.set", json!({"range": "1:4", "active": "A1"})).unwrap();
    let mut h = harness(s);
    h.state_mut().run("data.sort", json!({})).unwrap();
    h.run_steps(2);
    let set_range =
        gridcraft_ui_egui::control::handle(h.state_mut(), &egui::Context::default(), "ui.dialog.set", &json!({"field": "range", "value": "A1:A4"}));
    assert!(matches!(set_range, gridcraft_ui_egui::control::Outcome::Done(_)));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(2);
    let state = h.state();
    let sh = state.session.active().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(gridcraft_engine::core::CellRef::new(1, 0)).as_text(), Some("Feb"));
    assert_eq!(sh.value(gridcraft_engine::core::CellRef::new(1, 1)).as_f64(), Some(30.0), "the retargeted sort leaves adjacent columns in place");
    assert_eq!(sh.value(gridcraft_engine::core::CellRef::new(1, 2)).as_text(), Some("mar"));
    assert_eq!(sh.rows[&1].size, Some(48.0), "partial-range sorting leaves row geometry at its worksheet position");
    assert_eq!(sh.rows[&2].size, Some(24.0));
}

/// A request whose range cannot be read opens nothing, so OK cannot sort the selection instead.
#[test]
fn sort_dialog_rejects_an_invalid_range_instead_of_sorting_the_selection() {
    let mut h = harness(sales());
    h.state_mut().open_dialog("sort", json!({"range": "not a range"}));
    h.run_steps(2);
    assert!(h.state().dialog.is_none(), "no dialog opens for a range that cannot be read");
    assert!(h.state().message.is_some(), "the rejection is explained");
    assert!(!h.state().session.journal.iter().any(|(id, _)| id == "data.sort"), "nothing was sorted");
}

/// A range on another worksheet is sorted there, not on the worksheet that happened to be active.
#[test]
fn sort_dialog_keeps_the_worksheet_the_range_names() {
    let mut s = sales();
    s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    s.execute("range.setValues", json!({"range": "Other!A1", "values": [["Item", "Qty"], ["z", 3], ["x", 1], ["y", 2]]})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    let mut h = harness(s);
    h.state_mut().run("data.sort", json!({"range": "Other!A1:B4"})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("sort"));
    assert_eq!(h.state().session.active().unwrap().wb.active().unwrap().name, "Other", "the dialog shows the worksheet it sorts");
    assert_eq!(col(&h), "A");
    h.get_by_label("   OK   ").click();
    h.run_steps(2);
    let doc = h.state().session.active().unwrap();
    let qty =
        |sheet: &str, row| doc.wb.sheet(doc.wb.sheet_index(sheet).unwrap()).unwrap().value(gridcraft_engine::core::CellRef::new(row, 1)).as_f64();
    assert_eq!((1..4).map(|r| qty("Other", r)).collect::<Vec<_>>(), [Some(1.0), Some(2.0), Some(3.0)]);
    assert_eq!((1..4).map(|r| qty("Sheet1", r)).collect::<Vec<_>>(), [Some(30.0), Some(10.0), Some(20.0)], "the other worksheet is untouched");
}

/// An open filter menu closes when Sort opens, so it cannot take the Enter that confirms Sort.
#[test]
fn sort_dialog_closes_an_open_filter_menu() {
    let mut h = harness(sales());
    h.state_mut().grid.filter_menu = Some((1, 0, egui::pos2(100.0, 100.0)));
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    assert!(h.state().grid.filter_menu.is_none());
    h.input_mut().events.push(egui::Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(2);
    assert!(h.state().session.journal.iter().any(|(id, _)| id == "data.sort"), "Enter confirmed Sort");
    assert!(!h.state().session.journal.iter().any(|(id, _)| id == "data.filterBy"), "and applied no filter");
}

/// Worksheet-changing commands are refused while Sort is open.
#[test]
fn sheet_tabs_cannot_switch_while_sort_is_open() {
    let mut s = sales();
    s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    let mut h = harness(s);
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    for id in ["sheet.activate", "sheet.next", "sheet.previous", "sheet.move", "sheet.hide", "sheet.unhide", "home.insertSheet", "home.deleteSheet"] {
        assert!(h.state_mut().run(id, json!({"sheet": 1})).is_err(), "{id} is refused while Sort is open");
    }
    assert_eq!(h.state().session.active().unwrap().wb.active_sheet(), 0);
    assert!(h.state().dialog.is_some());
}

/// OK on another worksheet than the one Sort opened on refuses to sort and keeps the dialog open.
#[test]
fn sort_refuses_to_run_on_another_worksheet_and_stays_open() {
    let mut s = sales();
    s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    let mut h = harness(s);
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    h.state_mut().session.execute("sheet.activate", json!({"sheet": 1})).unwrap();
    h.run_steps(2);
    h.get_by_label("   OK   ").click();
    h.run_steps(2);
    let state = h.state();
    assert_eq!(state.dialog.as_ref().map(|d| d.name.as_str()), Some("sort"), "the dialog stays open with its levels");
    assert!(state.message.is_some(), "the refusal is explained");
    h.state_mut().session.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    let doc = h.state().session.active().unwrap();
    let first = doc.wb.active().unwrap().value(gridcraft_engine::core::CellRef::new(1, 1)).as_f64();
    assert_eq!(first, Some(30.0), "the original worksheet was not sorted");
}

/// The dialog follows its worksheet by identity: moving the tab keeps Sort working on it.
#[test]
fn sort_still_runs_after_its_worksheet_moves_to_another_position() {
    let mut s = sales();
    s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    s.execute("selection.set", json!({"range": "B2"})).unwrap();
    let mut h = harness(s);
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    h.state_mut().session.execute("sheet.move", json!({"sheet": 0, "to": 1})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().wb.active_sheet(), 1);
    h.get_by_label("   OK   ").click();
    h.run_steps(2);
    assert!(h.state().dialog.is_none(), "the sort ran and the dialog closed");
    let sh = h.state().session.active().unwrap().wb.active().unwrap();
    let revenue: Vec<_> = (1..4).map(|r| sh.value(gridcraft_engine::core::CellRef::new(r, 1)).as_f64()).collect();
    assert_eq!(revenue, [Some(10.0), Some(20.0), Some(30.0)], "the moved worksheet was sorted");
}

/// A different worksheet that takes the opening worksheet's position is not the opening worksheet.
#[test]
fn sort_refuses_a_different_worksheet_at_the_same_position() {
    let mut s = sales();
    s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    let mut h = harness(s);
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    h.state_mut().session.execute("home.deleteSheet", json!({"sheet": 0})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().session.active().unwrap().wb.active_sheet(), 0);
    h.get_by_label("   OK   ").click();
    h.run_steps(2);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name.as_str()), Some("sort"));
    assert!(h.state().message.is_some(), "the refusal is explained");
    assert!(!h.state().session.journal.iter().any(|(id, _)| id == "data.sort"), "nothing was sorted");
}

/// Cancelling while another worksheet is active still restores the opening worksheet's selection.
#[test]
fn sort_cancel_restores_the_selection_of_the_opening_worksheet() {
    let mut s = sales();
    s.execute("home.insertSheet", json!({"name": "Other"})).unwrap();
    s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    s.execute("selection.set", json!({"range": "B2"})).unwrap();
    let mut h = harness(s);
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(2);
    h.state_mut().session.execute("sheet.activate", json!({"sheet": 1})).unwrap();
    h.run_steps(2);
    let other = h.state().session.active().unwrap().selection.a1();
    let done = gridcraft_ui_egui::control::handle(h.state_mut(), &egui::Context::default(), "ui.dialog.cancel", &json!({}));
    assert!(matches!(done, gridcraft_ui_egui::control::Outcome::Done(_)));
    assert_eq!(h.state().session.active().unwrap().selection.a1(), other, "the active worksheet's selection is left alone");
    h.state_mut().session.execute("sheet.activate", json!({"sheet": 0})).unwrap();
    assert_eq!(h.state().session.active().unwrap().selection.a1(), "B2", "the opening worksheet got its selection back");
}

/// Control cancel and dialog replacement restore the selection.
#[test]
fn sort_selection_is_restored_when_control_cancels_or_replaces_the_dialog() {
    let mut cancelled = harness(sales());
    cancelled.state_mut().open_dialog("sort", json!({}));
    let done = gridcraft_ui_egui::control::handle(cancelled.state_mut(), &egui::Context::default(), "ui.dialog.cancel", &json!({}));
    assert!(matches!(done, gridcraft_ui_egui::control::Outcome::Done(_)));
    assert!(cancelled.state().dialog.is_none());
    assert_eq!(cancelled.state().session.active().unwrap().selection.a1(), "B2");

    let mut replaced = harness(sales());
    replaced.state_mut().open_dialog("sort", json!({}));
    replaced.state_mut().open_dialog("zoom", json!({}));
    assert_eq!(replaced.state().dialog.as_ref().unwrap().name, "zoom");
    assert_eq!(replaced.state().session.active().unwrap().selection.a1(), "B2");
}

fn tap(h: &mut Harness, key: Key, modifiers: Modifiers) {
    h.input_mut().events.extend([
        egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers },
        egui::Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers },
    ]);
    h.run_steps(3);
}

/// Picking a column in Sort with the keyboard only: arrows move inside the open column list,
/// Enter picks the highlighted column without sorting by the old one, Escape closes only the list,
/// and confirming afterwards sorts by the newly chosen column.
#[test]
fn picking_a_column_and_sorting_with_the_keyboard_only() {
    use egui::accesskit::Role;
    let mut h = harness(sales());
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(4);
    assert_eq!(col(&h), "B", "Sort seeds Revenue (column B)");

    // Tab until the Column picker ("Revenue") has keyboard focus.
    let column_focused =
        |h: &Harness, expected: &str| h.get_all_by_role(Role::ComboBox).any(|n| n.is_focused() && n.value().as_deref() == Some(expected));
    for _ in 0..20 {
        if column_focused(&h, "Revenue") {
            break;
        }
        tap(&mut h, Key::Tab, Modifiers::NONE);
    }
    assert!(column_focused(&h, "Revenue"), "Tab reaches the Sort Column picker");

    // Open the picker with Enter, move to Month with ArrowUp, and press Enter to pick it.
    tap(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.state().dialog.is_some(), "opening the picker leaves Sort open");
    assert!(!h.state().session.journal.iter().any(|(id, _)| id == "data.sort"), "nothing sorted yet");

    tap(&mut h, Key::ArrowUp, Modifiers::NONE);
    tap(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.state().dialog.is_some(), "Enter on a picker row picks it without confirming Sort");
    assert_eq!(col(&h), "A", "keyboard Enter switched the sort column to Month (A)");
    assert!(!h.state().session.journal.iter().any(|(id, _)| id == "data.sort"), "still not sorted yet");
    assert!(column_focused(&h, "Month"), "closing the picker returns focus to the picker button");

    // Opening the list again and pressing Escape closes only the list, not Sort.
    tap(&mut h, Key::Space, Modifiers::NONE);
    assert!(h.query_by_role(Role::ListBox).is_some(), "Space opens the picker popup");
    tap(&mut h, Key::Escape, Modifiers::NONE);
    assert!(h.state().dialog.is_some(), "Escape closes the picker without closing Sort");
    assert!(h.query_by_role(Role::ListBox).is_none(), "picker popup closed");
    assert!(column_focused(&h, "Month"), "Escape restores focus to the picker button");

    // Move focus off the picker (Shift+Tab onto "My list has headers") and press Enter to confirm.
    tap(&mut h, Key::Tab, Modifiers::SHIFT);
    tap(&mut h, Key::Enter, Modifiers::NONE);
    assert!(h.state().dialog.is_none(), "Enter confirms Sort");
    let doc = h.state().session.active().unwrap();
    let sheet = doc.wb.active().unwrap();
    let months: Vec<String> = (1..4)
        .filter_map(|r| match sheet.value(gridcraft_engine::core::CellRef::new(r, 0)) {
            gridcraft_engine::core::Value::Text(s) => Some(s.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(months, vec!["Feb", "Jan", "Mar"], "rows were sorted alphabetically by Month, not Revenue");
}

#[test]
fn long_column_header_keeps_sort_columns_aligned_and_shows_tooltip() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::NodeT as _;
    let long = "Very Long Quarterly Regional Financial Performance Column Header That Must Elide Inside The Sort Column Box";
    let mut s = Session::new();
    s.new_workbook();
    s.execute("range.setValues", json!({"range": "A1", "values": [[long, "Revenue"], ["Mar", 30], ["Jan", 10]]})).unwrap();
    s.execute("selection.set", json!({"range": "A2"})).unwrap();
    let mut h = harness(s);
    h.ctx.all_styles_mut(|st| st.interaction.tooltip_delay = 0.0);
    h.state_mut().open_dialog("sort", json!({}));
    h.run_steps(6);

    let sort_on_heading = h.get_by_role_and_label(Role::Label, "Sort On").rect();
    let order_heading = h.get_by_role_and_label(Role::Label, "Order").rect();
    let col_picker = h.get_all_by_role(Role::ComboBox).find(|n| n.value().as_deref() == Some(long)).expect("column picker").rect();
    let sort_on_picker = h.get_all_by_role(Role::ComboBox).find(|n| n.value().as_deref() == Some("Cell Values")).expect("Sort On picker").rect();
    let order_picker = h.get_all_by_role(Role::ComboBox).find(|n| n.value().as_deref() == Some("A to Z")).expect("Order picker").rect();

    assert!(
        (sort_on_picker.left() - sort_on_heading.left()).abs() < 6.0,
        "Sort On picker stays aligned under its heading: picker={sort_on_picker:?} heading={sort_on_heading:?}"
    );
    assert!(
        (order_picker.left() - order_heading.left()).abs() < 6.0,
        "Order picker stays aligned under its heading: picker={order_picker:?} heading={order_heading:?}"
    );
    assert!(col_picker.right() <= sort_on_picker.left() + 1.0, "column picker does not push into Sort On: {col_picker:?} vs {sort_on_picker:?}");

    // Before hovering, no tooltip node shows the full header text.
    assert!(h.query_by_role(Role::Tooltip).is_none(), "no tooltip before hovering");
    assert_eq!(h.query_all_by_value(long).count(), 1, "only the picker itself carries the header value before hovering");

    // Hovering the elided column picker past Craft's tooltip delay (0.6s) reveals the full header
    // text in a separate tooltip node.
    h.input_mut().events.push(egui::Event::PointerMoved(col_picker.center()));
    h.run_steps(4);
    let now = h.ctx.input(|i| i.time);
    h.input_mut().time = Some(now + 0.7);
    h.run_steps(4);
    let tooltip =
        h.query_all_by_role(Role::Tooltip).find(|n| n.value().as_deref() == Some(long) || n.accesskit_node().label().as_deref() == Some(long));
    assert!(
        tooltip.is_some() || h.query_all_by_label(long).count() >= 1 && h.query_all_by_role(Role::Tooltip).next().is_some(),
        "hovering the elided column picker shows a tooltip with the full header text"
    );
    let full_text_painted_in_tooltip = h.output().shapes.iter().any(|s| match &s.shape {
        egui::Shape::Text(t) => t.galley.job.text == long && !col_picker.contains_rect(t.galley.rect.translate(t.pos.to_vec2())),
        _ => false,
    });
    assert!(full_text_painted_in_tooltip, "the tooltip paints the full un-elided header text outside the picker box");
}
