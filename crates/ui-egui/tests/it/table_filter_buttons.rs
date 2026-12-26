//! The button on a Table's header cell shows the funnel while its column is filtered, as the one
//! of a plain AutoFilter does (#4431).

use std::sync::Arc;

use egui::{Event, Key, Modifiers, Rect, Shape, vec2};
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, RangeRef};
use gridcraft_engine::io::{open_bytes, save_bytes};
use gridcraft_engine::model::{AutoFilter, FilterCriterion, Sheet};
use gridcraft_ui_egui::grid::{Geo, filter_button_rect, table_headings};
use serde_json::json;

use crate::common::Harness;
use crate::support::{blank_session, harness};

#[derive(Debug, PartialEq)]
enum Icon {
    Chevron,
    Funnel,
}

/// Keys and values on A1:B5, under a header row.
fn records(s: &mut Session) {
    s.execute("range.setValues", json!({"range": "A1", "values": [["K", "V"], ["a", 1], ["b", 2], ["a", 3], ["c", 4]]})).unwrap();
}

/// Those records as a Table on A1:B5.
fn table_session() -> Session {
    let mut s = blank_session();
    records(&mut s);
    s.execute("insert.table", json!({"range": "A1:B5", "header": true})).unwrap();
    s
}

fn sheet_mut(s: &mut Session) -> &mut Sheet {
    Arc::make_mut(&mut s.active_mut().unwrap().wb).sheet_mut(0).unwrap()
}

fn button_rect(h: &Harness, at: &str) -> Rect {
    let app = h.state();
    let sheet = app.session.active().unwrap().wb.active().unwrap();
    let geo = Geo::new(sheet, app.grid.rect.unwrap(), app.view().scroll);
    filter_button_rect(&geo, sheet, CellRef::parse(at).unwrap())
}

/// Every icon painted on the filter button of `at`, in paint order.
fn icons(h: &Harness, at: &str) -> Vec<Icon> {
    let button = button_rect(h, at);
    h.output()
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Path(p) if button.contains_rect(Rect::from_points(&p.points)) => Some(if p.closed { Icon::Funnel } else { Icon::Chevron }),
            _ => None,
        })
        .collect()
}

/// The column's value list, opened with Alt+Down, keeps only the values that match `search`.
fn filter_from_the_menu(h: &mut Harness, at: &str, search: &str) {
    h.state_mut().run("selection.set", json!({"cell": at})).unwrap();
    h.run_steps(2);
    press(h, Key::ArrowDown, Modifiers::ALT);
    assert!(h.state().grid.filter_menu.is_some(), "Alt+Down opens the filter menu");
    h.input_mut().events.push(Event::Text(search.into()));
    h.run_steps(2);
    press(h, Key::Enter, Modifiers::NONE);
}

fn press(h: &mut Harness, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers });
    }
    h.run_steps(2);
}

#[test]
fn filtering_a_table_column_from_its_menu_turns_its_button_into_the_funnel() {
    let mut h = harness(table_session(), 4);
    assert_eq!((icons(&h, "A1"), icons(&h, "B1")), (vec![Icon::Chevron], vec![Icon::Chevron]));
    filter_from_the_menu(&mut h, "A1", "a");
    assert_eq!(icons(&h, "A1"), [Icon::Funnel]);
    assert_eq!(icons(&h, "B1"), [Icon::Chevron], "the other column isn't filtered");
    h.state_mut().run("data.filterBy", json!({"column": "A", "clear": true})).unwrap();
    h.run_steps(2);
    assert_eq!(icons(&h, "A1"), [Icon::Chevron], "clearing the filter brings the arrow back");
}

/// The table filtered to the keys `a`, saved as .xlsx and opened again.
fn reopened_filtered_table() -> Harness {
    let mut s = table_session();
    s.execute("data.filterBy", json!({"column": "A", "values": ["a"]})).unwrap();
    let bytes = save_bytes(&s.active().unwrap().wb, "book.xlsx").unwrap();
    let (wb, _) = open_bytes("book.xlsx", &bytes).unwrap();
    assert!(wb.active().unwrap().autofilter.is_none(), "the file keeps the filter with the table");
    s.active_mut().unwrap().wb = Arc::new(wb);
    harness(s, 4)
}

#[test]
fn a_filter_saved_with_the_table_shows_the_funnel() {
    let h = reopened_filtered_table();
    assert_eq!((icons(&h, "A1"), icons(&h, "B1")), (vec![Icon::Funnel], vec![Icon::Chevron]));
}

#[test]
fn a_filter_on_part_of_the_table_marks_the_column_it_filters() {
    let mut s = table_session();
    let only_1 = FilterCriterion::Values { values: vec!["1".into()], blanks: false, identities: vec![] };
    sheet_mut(&mut s).autofilter = Some(AutoFilter { range: RangeRef::parse("B1:B5").unwrap(), criteria: vec![(0, only_1)] });
    let h = harness(s, 4);
    assert_eq!((icons(&h, "A1"), icons(&h, "B1")), (vec![Icon::Chevron], vec![Icon::Funnel]));

    // The headings that replace the column letters once row 1 is scrolled away agree.
    let sheet = h.state().session.active().unwrap().wb.active().unwrap();
    let scrolled = Geo::new(sheet, h.state().grid.rect.unwrap(), vec2(0.0, sheet.row_top(2) as f32));
    let filtered: Vec<bool> = table_headings(&scrolled, sheet, CellRef::parse("A4").unwrap()).iter().map(|t| t.filtered).collect();
    assert_eq!(filtered, [false, true]);
}

#[test]
fn a_hidden_column_leaves_its_neighbours_funnel_uncovered() {
    let mut s = table_session();
    s.execute("data.filterBy", json!({"column": "A", "values": ["a"]})).unwrap();
    s.execute("home.hideColumns", json!({"cols": "B:B"})).unwrap();
    let h = harness(s, 4);
    assert_eq!(icons(&h, "A1"), [Icon::Funnel]);
}

#[test]
fn a_plain_filter_range_shows_the_funnel() {
    let mut s = blank_session();
    records(&mut s);
    s.execute("data.filter", json!({"range": "A1:B5"})).unwrap();
    s.execute("data.filterBy", json!({"column": "A", "values": ["a"]})).unwrap();
    let h = harness(s, 4);
    assert_eq!((icons(&h, "A1"), icons(&h, "B1")), (vec![Icon::Funnel], vec![Icon::Chevron]));
}
