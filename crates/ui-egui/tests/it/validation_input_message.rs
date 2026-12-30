//! A list validation's input message must not cover the dropdown it describes (#505).

use egui::{Event, Key, Modifiers, PointerButton, Rect, pos2, vec2};
use egui_kittest::kittest::Queryable;
use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_ui_egui::{SheetApp, grid};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

const MESSAGE: &str = "Pick a colour from the list";

fn harness() -> Harness {
    harness_with_row_height(0.0)
}

fn harness_with_row_height(height: f64) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("data.validation", json!({"range": "B2", "type": "list", "formula1": "\"Red,Green,Blue\"", "inputMessage": MESSAGE})).unwrap();
    if height > 0.0 {
        session.execute("home.rowHeight", json!({"rows": "2:2", "height": height})).unwrap();
    }
    session.execute("selection.set", json!({"cell": "B2"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    h
}

fn message_shown(h: &Harness) -> bool {
    h.query_by_label(MESSAGE).is_some()
}

fn arrow_and_cell(h: &Harness) -> (egui::Rect, egui::Rect) {
    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    let geo = grid::Geo::new(sh, app.grid.rect.unwrap(), app.view().scroll);
    let cell = geo.cell_rect(sh, CellRef::parse("B2").unwrap());
    let arrow = grid::validation_arrow(sh, &geo, CellRef::parse("B2").unwrap()).expect("the list validation shows a dropdown arrow");
    (arrow, cell)
}

fn click_arrow(h: &mut Harness) {
    let pos = arrow_and_cell(h).0.center();
    click_at(h, pos);
}

fn press_escape(h: &mut Harness) {
    h.input_mut().events.push(Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

fn click_at(h: &mut Harness, pos: egui::Pos2) {
    h.input_mut().events.push(Event::PointerMoved(pos));
    h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);
}

fn filter_harness(height: f64) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "B2", "values": [["Colour"], ["Red"], ["Green"]]})).unwrap();
    session.execute("data.filter", json!({"range": "B2:B4"})).unwrap();
    session.execute("data.validation", json!({"range": "B2", "type": "list", "formula1": "\"Red,Green,Blue\"", "inputMessage": MESSAGE})).unwrap();
    if height > 0.0 {
        session.execute("home.rowHeight", json!({"rows": "2:2", "height": height})).unwrap();
    }
    session.execute("selection.set", json!({"cell": "B2"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    h
}

fn filter_rect(h: &Harness) -> egui::Rect {
    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    let geo = grid::Geo::new(sh, app.grid.rect.unwrap(), app.view().scroll);
    grid::filter_button_rect(&geo, sh, CellRef::parse("B2").unwrap())
}

fn inner_handle_portion(cell: egui::Rect) -> egui::Rect {
    Rect::from_center_size(cell.right_bottom(), vec2(9.0, 9.0)).intersect(cell)
}

#[test]
fn input_message_hides_while_the_list_is_open() {
    let mut h = harness();
    assert!(message_shown(&h), "the selected cell's input message is shown");

    click_arrow(&mut h);

    assert!(h.state().grid.list_picker.is_some(), "the dropdown arrow opens the list");
    assert!(h.query_by_label("Green").is_some(), "the list shows its items");
    assert!(!message_shown(&h), "the input message must not cover the open list");

    press_escape(&mut h);
    assert!(h.state().grid.list_picker.is_none(), "Escape closes the list");
    assert!(message_shown(&h), "the input message comes back once the list is closed");
}

#[test]
fn tall_cell_dropdown_stays_inside_and_centred() {
    let mut h = harness_with_row_height(160.0);
    assert!(message_shown(&h), "the selected cell's input message is shown");

    let (arrow, cell) = arrow_and_cell(&h);
    assert!(cell.height() > 3.0 * arrow.height(), "the test row is tall compared with the dropdown");
    assert!(
        arrow.left() >= cell.left() && arrow.right() <= cell.right(),
        "the dropdown stays within the cell's trailing edge: {arrow:?} in {cell:?}"
    );
    assert!(arrow.top() >= cell.top() && arrow.bottom() <= cell.bottom(), "the dropdown stays within the cell vertically: {arrow:?} in {cell:?}");
    assert!((arrow.center().y - cell.center().y).abs() < 1.0, "the dropdown is vertically centred: {arrow:?} in {cell:?}");

    click_arrow(&mut h);
    assert!(h.state().grid.list_picker.is_some(), "clicking the computed centre opens the list");
    assert!(h.query_by_label("Green").is_some(), "the list shows its items");
    press_escape(&mut h);
    assert!(h.state().grid.list_picker.is_none(), "Escape closes the list");
    assert!(message_shown(&h), "the input message comes back once the list is closed");

    // A column too narrow for the in-cell button's icon padding keeps the prior
    // placement instead of shrinking the icon to nothing.
    h.state_mut().session.execute("home.columnWidth", json!({"cols": "B:B", "width": 4})).unwrap();
    h.run_steps(2);
    let (arrow, cell) = arrow_and_cell(&h);
    let prior_size = cell.height().clamp(14.0, 22.0);
    let prior = Rect::from_min_size(pos2(cell.right() + 1.0, cell.bottom() - prior_size), vec2(prior_size, prior_size));
    assert_eq!(arrow, prior, "a tiny cell keeps the prior dropdown placement");
    assert!(arrow.shrink(3.0).is_positive(), "the prior placement leaves room for the icon padding");

    // A hidden row has no cell to paint a button in.
    h.state_mut().session.execute("home.rowHeight", json!({"rows": "2:2", "height": 0})).unwrap();
    h.run_steps(2);
    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    let geo = grid::Geo::new(sh, app.grid.rect.unwrap(), app.view().scroll);
    assert!(grid::validation_arrow(sh, &geo, CellRef::parse("B2").unwrap()).is_none(), "a hidden row shows no dropdown arrow");
}

#[test]
fn merged_cell_dropdown_keeps_the_prior_rectangle() {
    let mut h = harness_with_row_height(160.0);
    h.state_mut().session.execute("home.mergeCells", json!({"range": "B2:C3"})).unwrap();
    h.state_mut().session.execute("selection.set", json!({"cell": "B2"})).unwrap();
    h.run_steps(2);

    let (arrow, cell) = arrow_and_cell(&h);
    let prior_size = cell.height().clamp(14.0, 22.0);
    let prior = Rect::from_min_size(pos2(cell.right() + 1.0, cell.bottom() - prior_size), vec2(prior_size, prior_size));
    assert_eq!(arrow, prior, "a merged cell keeps the prior dropdown rectangle");
}

#[test]
fn autofilter_header_keeps_filter_and_validation_clicks_separate() {
    let mut h = filter_harness(0.0);
    let (arrow, cell) = arrow_and_cell(&h);
    let filter = filter_rect(&h);
    let prior_size = cell.height().clamp(14.0, 22.0);
    let prior = Rect::from_min_size(pos2(cell.right() + 1.0, cell.bottom() - prior_size), vec2(prior_size, prior_size));
    assert_eq!(arrow, prior, "a short filtered header keeps the prior dropdown placement");
    assert!(!arrow.intersects(filter), "the dropdown must not cover the filter button: {arrow:?} vs {filter:?}");

    click_at(&mut h, filter.center());
    assert!(h.state().grid.filter_menu.is_some(), "clicking the filter button's centre opens the filter menu");
    assert!(h.state().grid.list_picker.is_none(), "the filter click must not open the validation list");

    press_escape(&mut h);
    assert!(h.state().grid.filter_menu.is_none(), "Escape closes the filter menu");

    click_arrow(&mut h);
    assert!(h.state().grid.list_picker.is_some(), "clicking the validation button separately opens the list");
    assert!(h.state().grid.filter_menu.is_none(), "the validation click must not open the filter menu");
}

#[test]
fn tall_autofilter_header_keeps_centred_arrow_clear_of_filter_and_handle() {
    let mut h = filter_harness(160.0);
    let (arrow, cell) = arrow_and_cell(&h);
    assert!(
        arrow.left() >= cell.left() && arrow.right() <= cell.right() && arrow.top() >= cell.top() && arrow.bottom() <= cell.bottom(),
        "the dropdown stays inside the tall cell: {arrow:?} in {cell:?}"
    );
    assert!((arrow.center().y - cell.center().y).abs() < 1.0, "the dropdown stays vertically centred: {arrow:?} in {cell:?}");
    assert!(!arrow.intersects(filter_rect(&h)), "the centred dropdown clears the filter button");
    assert!(!arrow.intersects(inner_handle_portion(cell)), "the centred dropdown clears the in-cell fill handle");

    let filter_center = filter_rect(&h).center();
    click_at(&mut h, filter_center);
    assert!(h.state().grid.filter_menu.is_some(), "clicking the filter button's centre opens the filter menu");
    assert!(h.state().grid.list_picker.is_none(), "the filter click must not open the validation list");
    press_escape(&mut h);

    click_arrow(&mut h);
    assert!(h.state().grid.list_picker.is_some(), "clicking the validation button separately opens the list");
}

#[test]
fn fill_handle_drag_from_validated_cell_still_fills() {
    let mut session = Session::new();
    session.new_workbook();
    session.execute("range.setValues", json!({"range": "B2", "values": [[10]]})).unwrap();
    session.execute("data.validation", json!({"range": "B2", "type": "list", "formula1": "\"Red,Green,Blue\"", "inputMessage": MESSAGE})).unwrap();
    session.execute("selection.set", json!({"cell": "B2"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);

    let (arrow, cell) = arrow_and_cell(&h);
    let start = cell.right_bottom() - vec2(1.0, 1.0);
    assert!(!arrow.contains(start), "the inner fill-handle start is outside the validation arrow: {start:?} in {arrow:?}");

    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    let geo = grid::Geo::new(sh, app.grid.rect.unwrap(), app.view().scroll);
    let end = geo.screen_cell_rect(sh, CellRef::parse("B4").unwrap()).center();
    h.input_mut().events.extend([
        Event::PointerMoved(start),
        Event::PointerButton { pos: start, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
    ]);
    h.step();
    for i in 1..=10 {
        h.input_mut().events.push(Event::PointerMoved(start + (end - start) * (i as f32 / 10.0)));
        h.step();
    }
    h.input_mut().events.push(Event::PointerButton { pos: end, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);

    assert!(h.state().grid.list_picker.is_none(), "dragging the fill handle must not open the validation list");
    let sh = h.state().session.active().unwrap().wb.active().unwrap();
    assert_eq!(sh.value(CellRef::parse("B3").unwrap()), gridcraft_engine::core::Value::Number(10.0), "the fill copies the validated cell down");
    assert_eq!(sh.value(CellRef::parse("B4").unwrap()), gridcraft_engine::core::Value::Number(10.0), "the fill copies the validated cell down");
}
