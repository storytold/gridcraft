//! A Table's header names and filter buttons stand in for the column letters while its header row
//! is scrolled out of view and the active cell is inside it, as in Excel (#1423).

use std::sync::Arc;

use egui::{CursorIcon, Event, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, RangeRef};
use gridcraft_engine::model::{Sheet, Style};
use gridcraft_ui_egui::SheetApp;
use gridcraft_ui_egui::grid::{Drag, Geo, filter_button_rect, heading_table, table_headings, validation_arrow};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

/// A Table on `range` (header row 3) with these header names and numbers below.
fn table(s: &mut Session, range: &str, names: &[&str]) {
    let r = RangeRef::parse(range).unwrap();
    let mut rows = vec![names.iter().map(|n| json!(n)).collect::<Vec<_>>()];
    for i in r.start.row + 1..=r.end.row {
        rows.push(names.iter().map(|_| json!(i)).collect());
    }
    s.execute("range.setValues", json!({"range": r.start.a1(), "values": rows})).unwrap();
    s.execute("insert.table", json!({"range": range, "header": true})).unwrap();
}

fn session(active: &str) -> Session {
    let mut s = Session::new();
    s.new_workbook();
    table(&mut s, "A3:E40", &["Bank", "Date", "Type", "Amount", "Ref"]);
    s.execute("selection.set", json!({"cell": active})).unwrap();
    s
}

fn sheet(s: &Session) -> Sheet {
    s.active().unwrap().wb.active().unwrap().clone()
}

fn style(h: &Harness, at: &str) -> Style {
    let doc = h.state().session.active().unwrap();
    let sh = doc.wb.active().unwrap();
    doc.wb.styles.get(sh.style_id(CellRef::parse(at).unwrap())).clone()
}

/// The grid scrolled so that `row` is the first one under the frozen rows.
fn geo_at(sh: &Sheet, row: u32) -> Geo {
    let fr = sh.freeze.map_or(0, |f| f.0);
    let scroll = vec2(0.0, (sh.row_top(row) - sh.row_top(fr)) as f32);
    Geo::new(sh, Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 600.0)), scroll)
}

fn names(geo: &Geo, sh: &Sheet, active: &str) -> Vec<(u32, String)> {
    table_headings(geo, sh, CellRef::parse(active).unwrap()).into_iter().map(|h| (h.col, h.name)).collect()
}

fn owned(v: &[(u32, &str)]) -> Vec<(u32, String)> {
    v.iter().map(|(c, n)| (*c, n.to_string())).collect()
}

#[test]
fn header_names_replace_the_letters_only_while_the_header_row_is_out_of_view() {
    let s = session("C20");
    let sh = sheet(&s);
    let c20 = CellRef::parse("C20").unwrap();
    assert!(heading_table(&geo_at(&sh, 0), &sh, c20).is_none(), "header row 3 on screen: letters");
    assert!(heading_table(&geo_at(&sh, 2), &sh, c20).is_none(), "header row 3 at the top: letters");
    assert_eq!(heading_table(&geo_at(&sh, 3), &sh, c20).map(|t| t.range.a1()).as_deref(), Some("A3:E40"));
    assert_eq!(names(&geo_at(&sh, 10), &sh, "C20"), owned(&[(0, "Bank"), (1, "Date"), (2, "Type"), (3, "Amount"), (4, "Ref")]));
    // Scrolled past the table's last row, the letters come back.
    assert!(heading_table(&geo_at(&sh, 40), &sh, c20).is_none());
}

#[test]
fn an_active_cell_outside_the_table_keeps_the_letters() {
    let s = session("G20");
    let sh = sheet(&s);
    // The table's rows fill the screen, so only where the active cell is tells the two apart.
    assert!(heading_table(&geo_at(&sh, 10), &sh, CellRef::parse("G20").unwrap()).is_none());
    assert!(heading_table(&geo_at(&sh, 10), &sh, CellRef::parse("E20").unwrap()).is_some());
}

#[test]
fn a_header_row_in_the_frozen_pane_keeps_the_letters() {
    let mut s = session("C20");
    s.execute("view.freezePanes", json!({"cell": "A4"})).unwrap();
    let sh = sheet(&s);
    assert_eq!(sh.freeze, Some((3, 0)));
    assert!(heading_table(&geo_at(&sh, 10), &sh, CellRef::parse("C20").unwrap()).is_none());

    // Frozen above the header row, the header row scrolls under the frozen rows.
    s.execute("view.freezePanes", json!({"cell": "A2"})).unwrap();
    let sh = sheet(&s);
    assert_eq!(sh.freeze, Some((1, 0)));
    assert!(heading_table(&geo_at(&sh, 2), &sh, CellRef::parse("C20").unwrap()).is_none());
    assert!(heading_table(&geo_at(&sh, 3), &sh, CellRef::parse("C20").unwrap()).is_some());
}

#[test]
fn with_two_tables_the_names_come_from_the_active_cells_table() {
    let mut s = Session::new();
    s.new_workbook();
    table(&mut s, "A3:C40", &["Bank", "Date", "Type"]);
    table(&mut s, "E3:G40", &["Region", "Units", "Price"]);
    let sh = sheet(&s);
    let geo = geo_at(&sh, 10);
    assert_eq!(names(&geo, &sh, "F20"), owned(&[(4, "Region"), (5, "Units"), (6, "Price")]));
    assert_eq!(names(&geo, &sh, "B20"), owned(&[(0, "Bank"), (1, "Date"), (2, "Type")]));
    assert_eq!(names(&geo, &sh, "D20"), owned(&[]));
}

#[test]
fn hidden_columns_leave_the_other_names_over_their_own_columns() {
    let mut s = session("C20");
    s.execute("home.hideColumns", json!({"cols": "B:B"})).unwrap();
    let sh = sheet(&s);
    assert_eq!(sh.col_width(1), 0.0);
    let geo = geo_at(&sh, 10);
    let headings = table_headings(&geo, &sh, CellRef::parse("C20").unwrap());
    let got: Vec<(u32, &str)> = headings.iter().map(|h| (h.col, h.name.as_str())).collect();
    assert_eq!(got, [(0, "Bank"), (2, "Type"), (3, "Amount"), (4, "Ref")]);
    for h in &headings {
        let cell = geo.cell_rect(&sh, CellRef::new(10, h.col));
        assert_eq!((h.rect.left(), h.rect.right()), (cell.left(), cell.right()), "{} sits over column {}", h.name, h.col);
        let b = h.button.unwrap();
        assert!(b.left() > cell.left() && b.right() < cell.right() && b.top() >= geo.head_top() && b.bottom() <= geo.cells.top());
    }
}

fn primary_button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

fn click(h: &mut Harness, at: Pos2) {
    h.input_mut().events.extend([Event::PointerMoved(at), primary_button(at, true)]);
    h.step();
    h.input_mut().events.push(primary_button(at, false));
    h.run_steps(3);
}

#[test]
fn a_table_header_edge_yields_to_the_fill_handle_and_selection_border() {
    for (cursor, after_click) in [(CursorIcon::Crosshair, "B2:C2"), (CursorIcon::Move, "C3")] {
        let mut s = Session::new();
        s.new_workbook();
        table(&mut s, "C3:D8", &["Region", "Units"]);
        s.execute("selection.set", json!({"cell": "A1"})).unwrap();
        let mut h = crate::support::stepped_harness(s);
        let sh = sheet(&h.state().session);
        let geo = h.state().grid.geo.clone().unwrap();
        let selection = RangeRef::parse("B2:C2").unwrap();
        let rect = geo.range_rect(&sh, selection);
        let overlap = if cursor == CursorIcon::Crosshair {
            // Just below and right of C2's corner, over the near edge of D3.
            rect.right_bottom() + vec2(1.0, 1.0)
        } else {
            // Below the middle of C2's bottom border, away from its fill handle.
            pos2(geo.cell_rect(&sh, selection.end).center().x, rect.bottom() + 1.0)
        };
        h.input_mut().events.push(Event::PointerMoved(overlap));
        h.run_steps(2);
        assert_eq!(h.output().platform_output.cursor_icon, CursorIcon::None, "this point is a table edge before selecting B2:C2");

        let select_source = |h: &mut Harness| {
            h.state_mut().session.execute("selection.set", json!({"range": selection.a1()})).unwrap();
            h.run_steps(2);
        };
        select_source(&mut h);
        assert_eq!(h.output().platform_output.cursor_icon, cursor);
        click(&mut h, overlap);
        assert_eq!(h.state().session.active().unwrap().selection.a1(), after_click);

        select_source(&mut h);
        h.input_mut().events.push(primary_button(overlap, true));
        h.step();
        let target = geo.cell_rect(&sh, CellRef::parse("F2").unwrap()).center();
        h.input_mut().events.push(Event::PointerMoved(target));
        h.step();
        assert!(matches!((cursor, &h.state().grid.drag), (CursorIcon::Crosshair, Drag::Fill { .. }) | (CursorIcon::Move, Drag::Move { .. })));
        h.input_mut().events.push(primary_button(target, false));
        h.run_steps(3);

        h.state_mut().session.execute("selection.set", json!({"cell": "A1"})).unwrap();
        h.run_steps(2);
        let d3 = geo.cell_rect(&sh, CellRef::parse("D3").unwrap());
        let clear_edge = pos2(d3.center().x, d3.top() + geo.z);
        h.input_mut().events.push(Event::PointerMoved(clear_edge));
        h.run_steps(2);
        assert_eq!(h.output().platform_output.cursor_icon, CursorIcon::None);
        click(&mut h, clear_edge);
        assert_eq!(h.state().session.active().unwrap().selection.a1(), "D4:D8");
    }
}

#[test]
fn a_table_header_edge_yields_to_the_active_validation_arrow() {
    let mut s = Session::new();
    s.new_workbook();
    table(&mut s, "B2:C8", &["Region", "Units"]);
    s.execute("range.setValues", json!({"range": "H1", "values": [["North"], ["South"]]})).unwrap();
    s.execute("data.validation", json!({"range": "A2", "type": "list", "formula1": "=$H$1:$H$2"})).unwrap();
    s.execute("selection.set", json!({"cell": "A1"})).unwrap();
    let mut h = crate::support::stepped_harness(s);
    let sh = sheet(&h.state().session);
    let geo = h.state().grid.geo.clone().unwrap();
    let a2 = CellRef::parse("A2").unwrap();
    let b2 = geo.cell_rect(&sh, CellRef::parse("B2").unwrap());
    let arrow = validation_arrow(&sh, &geo, a2).unwrap();
    let overlap = pos2(arrow.center().x, b2.top() + geo.z);
    assert!(arrow.contains(overlap) && b2.contains(overlap));
    h.input_mut().events.push(Event::PointerMoved(overlap));
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, CursorIcon::None, "the inactive arrow leaves the table edge exposed");

    h.state_mut().session.execute("selection.set", json!({"cell": "A2"})).unwrap();
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, CursorIcon::Cell, "the active validation arrow suppresses the table cursor");
    click(&mut h, overlap);
    assert_eq!(h.state().grid.list_picker, Some(a2));
    assert_eq!(h.state().session.active().unwrap().selection.a1(), "A2");
}

#[test]
fn a_table_header_edge_selects_its_column_only_when_visible_in_its_pane() {
    // FredApps's #5208 review: a visible sliver of a clipped header is a cell target.
    for (frozen_rows, clipped) in [(0, false), (0, true), (1, false), (1, true), (3, false)] {
        let mut s = Session::new();
        s.new_workbook();
        table(&mut s, "C3:D8", &["Region", "Units"]);
        if frozen_rows > 0 {
            s.execute("view.freezePanes", json!({ "cell": format!("A{}", frozen_rows + 1) })).unwrap();
        }
        s.execute("selection.set", json!({ "cell": "F6" })).unwrap();
        let mut h = crate::support::stepped_harness(s);
        let sh = sheet(&h.state().session);
        let cell = CellRef::parse("C3").unwrap();
        let geo = h.state().grid.geo.clone().unwrap();
        assert_eq!(geo.fr, frozen_rows);
        let in_frozen_rows = cell.row < geo.fr;
        let scroll = if in_frozen_rows { 10.0 } else { geo.scroll_top_of(&sh, cell.row) + if clipped { 0.5 } else { -0.5 } };
        h.state_mut().view_mut().unwrap().scroll.y = scroll;
        h.run_steps(2);

        let geo = h.state().grid.geo.clone().unwrap();
        let rect = geo.cell_rect(&sh, cell);
        let divider = geo.cells.top() + geo.frozen_h;
        let pane_top = if in_frozen_rows { geo.cells.top() } else { divider };
        assert_eq!(rect.top() < pane_top, clipped, "frozen_rows={frozen_rows}");
        let point = pos2(rect.center().x, rect.top() + geo.z);
        assert!(geo.in_cells(point) && point.y >= pane_top, "frozen_rows={frozen_rows}, clipped={clipped}");
        assert_eq!(geo.cell_at(&sh, point), cell);
        if in_frozen_rows {
            assert!(point.y < divider);
        }

        h.input_mut().events.push(Event::PointerMoved(point));
        h.run_steps(2);
        let cursor = if clipped { CursorIcon::Cell } else { CursorIcon::None };
        assert_eq!(h.output().platform_output.cursor_icon, cursor, "frozen_rows={frozen_rows}, clipped={clipped}");
        click(&mut h, point);
        let selection = &h.state().session.active().unwrap().selection;
        let expected = if clipped { "C3" } else { "C4:C8" };
        assert_eq!(selection.a1(), expected, "frozen_rows={frozen_rows}, clipped={clipped}");
    }
}

#[test]
fn table_header_edge_selects_data_then_the_whole_table_column() {
    for (totals, whole) in [(false, "C3:C8"), (true, "C3:C9")] {
        let mut s = Session::new();
        s.new_workbook();
        table(&mut s, "C3:D8", &["Region", "Units"]);
        if totals {
            s.execute("table.totalRow", json!({"table": "Table1", "on": true})).unwrap();
        }
        let doc = s.active_mut().unwrap();
        doc.saved = Arc::clone(&doc.wb);
        let undo: Vec<_> = doc.undo.iter().map(|entry| entry.label.clone()).collect();
        let builder = crate::common::builder().with_step_dt(1.0 / 60.0).with_size(vec2(1200.0, 800.0));
        let mut h = crate::common::harness_with(builder, crate::common::app(s), 4);
        let sh = sheet(&h.state().session);
        let geo = h.state().grid.geo.clone().unwrap();
        let c3 = CellRef::parse("C3").unwrap();
        let c = geo.cell_rect(&sh, c3);
        let d = geo.cell_rect(&sh, CellRef::parse("D3").unwrap());
        let top = pos2(c.center().x, c.top() + geo.z);
        h.input_mut().events.push(Event::PointerMoved(top));
        h.run_steps(2);
        assert_eq!(h.output().platform_output.cursor_icon, CursorIcon::None, "the drawn arrow replaces the usual cell cursor");

        click(&mut h, top);
        assert_eq!(h.state().session.active().unwrap().selection.a1(), "C4:C8");
        click(&mut h, top);
        let app = h.state();
        let doc = app.session.active().unwrap();
        assert_eq!(doc.selection.a1(), whole);
        assert!(app.editor.is_none(), "the second edge click must not rename the header");
        assert!(!doc.is_dirty(), "selecting table cells changes only the selection");
        assert_eq!(doc.undo.iter().map(|entry| entry.label.as_str()).collect::<Vec<_>>(), undo);

        click(&mut h, pos2(d.center().x, d.top() + geo.z));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), "D4:D8");
        click(&mut h, c.center());
        assert_eq!(h.state().session.active().unwrap().selection.a1(), "C3");
        click(&mut h, filter_button_rect(&geo, &sh, c3).center());
        assert_eq!(h.state().grid.filter_menu.map(|(col, row, _)| (col, row)), Some((2, 2)));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), "C3");
        h.state_mut().grid.filter_menu = None;

        click(&mut h, pos2(c.center().x, geo.cells.top() - geo.header_h * 0.5));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), "C:C");

        h.state_mut().session.execute("selection.set", json!({"cell": "F8"})).unwrap();
        h.state_mut().begin_edit(Some("=SUM(".into()), false);
        h.run_steps(2);
        click(&mut h, top);
        assert_eq!(h.state().editor.as_ref().unwrap().text, "=SUM(C3");
        assert_eq!(h.state().session.active().unwrap().selection.a1(), "F8");
    }
}

#[test]
fn table_header_edge_applies_the_format_painter_to_the_selected_data() {
    for sticky in [false, true] {
        let mut s = Session::new();
        s.new_workbook();
        table(&mut s, "C3:D8", &["Region", "Units"]);
        s.execute("table.totalRow", json!({"table": "Table1", "on": true})).unwrap();
        s.execute("home.bold", json!({"range": "A1", "on": true})).unwrap();
        s.execute("home.fillColor", json!({"range": "A1", "color": "#FFFF00"})).unwrap();
        s.execute("selection.set", json!({"cell": "A1"})).unwrap();
        let mut h = crate::support::stepped_harness(s);
        let source = style(&h, "A1");
        let before = style(&h, "D4");
        let header = style(&h, "C3");
        let totals = style(&h, "C9");
        assert!(source.font.bold);
        assert_ne!(style(&h, "C4"), source);
        assert_ne!(before, source);
        if sticky {
            h.state_mut().session.execute("edit.formatPainter", json!({"sticky": true})).unwrap();
        } else {
            h.get_by_label("Format Painter").click();
        }
        h.run_steps(2);
        assert!(h.state().session.format_painter.is_some());

        let sh = sheet(&h.state().session);
        let geo = h.state().grid.geo.clone().unwrap();
        let rect = geo.cell_rect(&sh, CellRef::parse("C3").unwrap());
        click(&mut h, pos2(rect.center().x, rect.top() + geo.z));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), "C4:C8");
        for row in 4..=8 {
            assert_eq!(style(&h, &format!("C{row}")), source, "data row {row} must be painted");
        }
        assert_eq!(style(&h, "C3"), header, "the table header is outside the selection");
        assert_eq!(style(&h, "C9"), totals, "the totals row is outside the selection");
        assert_eq!(style(&h, "D4"), before, "the adjacent column was not painted");
        assert_eq!(h.state().session.format_painter.is_some(), sticky);

        click(&mut h, geo.cell_rect(&sh, CellRef::parse("D4").unwrap()).center());
        assert_eq!(style(&h, "D4"), if sticky { source } else { before }, "only the sticky painter can paint another click");
    }
}

#[test]
fn format_painter_keeps_a_one_cell_table_edge_selection_inside_the_clicked_column() {
    for (totals, sticky) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut s = Session::new();
        s.new_workbook();
        table(&mut s, "C3:D4", &["Region", "Units"]);
        if totals {
            s.execute("table.totalRow", json!({"table": "Table1", "on": true})).unwrap();
        }
        s.execute("home.bold", json!({"range": "A1:B2", "on": true})).unwrap();
        s.execute("home.fillColor", json!({"range": "A1:B2", "color": "#FFFF00"})).unwrap();
        s.execute("home.fillColor", json!({"range": "B2", "color": "#00FF00"})).unwrap();
        s.execute("selection.set", json!({"range": "A1:B2"})).unwrap();
        let mut h = crate::support::stepped_harness(s);
        if sticky {
            h.state_mut().session.execute("edit.formatPainter", json!({"sticky": true})).unwrap();
        } else {
            h.get_by_label("Format Painter").click();
        }
        h.run_steps(2);
        assert!(h.state().session.format_painter.is_some());

        let sh = sheet(&h.state().session);
        assert_eq!(sh.tables[0].data_range().unwrap().a1(), "C4:D4");
        let geo = h.state().grid.geo.clone().unwrap();
        let rect = geo.cell_rect(&sh, CellRef::parse("C3").unwrap());
        let source = style(&h, "A1");
        assert_ne!(style(&h, "B2"), source, "the source pattern has distinct corners");
        let untouched = ["C3", "D4", "C5", "D5"].map(|at| (at, style(&h, at)));
        assert_ne!(style(&h, "C4"), source);
        click(&mut h, pos2(rect.center().x, rect.top() + geo.z));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), "C4", "totals={totals}");
        assert_eq!(style(&h, "C4"), source);
        for (at, original) in untouched {
            assert_eq!(style(&h, at), original, "{at} is outside the selected data, totals={totals}");
        }
        assert_eq!(h.state().session.format_painter.is_some(), sticky);

        if sticky {
            // An ordinary cell click still uses the 2-by-2 shape held by the same painter.
            let at = geo.cell_rect(&sh, CellRef::parse("F4").unwrap()).center();
            click(&mut h, at);
            assert_eq!(h.state().session.active().unwrap().selection.a1(), "F4:G5");
            for (from, target) in [("A1", "F4"), ("B1", "G4"), ("A2", "F5"), ("B2", "G5")] {
                assert_eq!(style(&h, target), style(&h, from), "ordinary painting must copy {from} to {target}");
            }
            assert!(h.state().session.format_painter.is_some());
        }
    }
}

#[test]
/// The filter button in a replaced heading opens that column's menu without changing the selection; clicking beside it still selects the column.
fn the_button_in_a_replaced_heading_opens_that_columns_filter_menu() {
    let mut s = session("C20");
    s.execute("home.hideColumns", json!({"cols": "B:B"})).unwrap();
    s.execute("selection.set", json!({"cell": "C20"})).unwrap();
    let mut h = crate::common::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(s),
    );
    h.run_steps(4);
    let sh = sheet(&h.state().session);
    let scroll = sh.row_top(10) as f32;
    h.state_mut().view_mut().unwrap().scroll.y = scroll;
    h.run_steps(2);
    if let Ok(path) = std::env::var("GRIDCRAFT_TABLE_HEADINGS_SCREENSHOT") {
        h.render().unwrap().save(path).unwrap();
    }
    let app = h.state();
    let geo = Geo::new(&sh, app.grid.rect.unwrap(), app.view().scroll);
    let headings = table_headings(&geo, &sh, CellRef::parse("C20").unwrap());
    let amount = headings.iter().find(|x| x.name == "Amount").unwrap();
    assert_eq!(amount.col, 3);

    click(&mut h, amount.button.unwrap().center());
    let menu = h.state().grid.filter_menu.map(|(c, r, _)| (c, r));
    assert_eq!(menu, Some((3, 2)), "the menu of column D, keyed by the table's header row");
    assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "C20", "the button doesn't select");

    // Beside the button the heading still selects the whole column.
    h.state_mut().grid.filter_menu = None;
    click(&mut h, pos2(amount.rect.left() + 6.0, amount.rect.center().y));
    assert_eq!(h.state().grid.filter_menu, None);
    assert_eq!(h.state().session.active().unwrap().selection.current().a1(), "D:D");
}

#[test]
fn table_corner_cursor_points_into_the_table() {
    for rtl in [false, true] {
        let mut s = Session::new();
        s.new_workbook();
        table(&mut s, "C3:E8", &["Region", "Units", "Price"]);
        s.execute("view.rightToLeft", json!({"on": rtl})).unwrap();
        let mut h = crate::support::stepped_harness(s);
        let geo = h.state().grid.geo.clone().unwrap();
        assert_eq!(geo.rtl, rtl);
        let r = geo.cell_rect(&sheet(&h.state().session), CellRef::parse("C3").unwrap());
        let tip = geo.mirror_pos(r.left_top() + vec2(geo.z, geo.z));
        h.input_mut().events.push(Event::PointerMoved(tip));
        h.run_steps(2);

        let behind = |x: f32, y: f32| tip + vec2(if rtl { x } else { -x }, -y);
        let shaft = [behind(12.0, 12.0), behind(5.0, 5.0)];
        let head = [tip, behind(8.0, 4.0), behind(4.0, 8.0)];
        let shapes = &h.output().shapes;
        assert!(
            shapes.iter().any(|s| matches!(&s.shape, egui::Shape::LineSegment { points, .. } if *points == shaft)),
            "missing corner shaft for rtl={rtl}"
        );
        assert!(shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Path(path) if path.points == head)), "missing corner tip for rtl={rtl}");
    }
}

#[test]
fn table_corner_and_shift_edges_preserve_table_scope() {
    for totals in [false, true] {
        let mut s = Session::new();
        s.new_workbook();
        table(&mut s, "C3:E8", &["Region", "Units", "Price"]);
        table(&mut s, "G3:H8", &["Item", "Count"]);
        if totals {
            s.execute("table.totalRow", json!({"table": "Table1", "on": true})).unwrap();
        }
        let mut h = crate::support::stepped_harness(s);
        let sh = sheet(&h.state().session);
        let geo = h.state().grid.geo.clone().unwrap();
        let edge = |at: &str| {
            let r = geo.cell_rect(&sh, CellRef::parse(at).unwrap());
            pos2(r.center().x, r.top() + geo.z)
        };
        let r = geo.cell_rect(&sh, CellRef::parse("C3").unwrap());
        let corner = pos2(r.left() + geo.z, r.top() + geo.z);
        let last = 8;
        click(&mut h, geo.cell_rect(&sh, CellRef::parse("C3").unwrap()).center());
        assert_eq!(h.state().session.active().unwrap().selection.a1(), "C3");
        h.run_steps(30);
        h.input_mut().events.push(Event::PointerMoved(corner));
        h.run_steps(2);
        assert_eq!(h.output().platform_output.cursor_icon, CursorIcon::None);
        click(&mut h, corner);
        assert_eq!(h.state().session.active().unwrap().selection.a1(), format!("C4:E{last}"));
        click(&mut h, corner);
        let whole = if totals { "C3:E9" } else { "C3:E8" };
        assert_eq!(h.state().session.active().unwrap().selection.a1(), whole);
        click(&mut h, geo.cell_rect(&sh, CellRef::parse("A1").unwrap()).center());
        click(&mut h, edge("D3"));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), "D4:D8");
        let shift_click = |h: &mut Harness, at: Pos2| {
            let modifiers = Modifiers::SHIFT;
            h.input_mut().events.push(Event::ModifiersChanged(modifiers));
            h.input_mut()
                .events
                .extend([Event::PointerMoved(at), Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers }]);
            h.step();
            h.input_mut().events.push(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers });
            h.run_steps(3);
            h.input_mut().events.push(Event::ModifiersChanged(Modifiers::NONE));
            h.run_steps(2);
        };
        shift_click(&mut h, edge("E3"));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), format!("D4:E{last}"));
        h.input_mut().events.extend([
            Event::Key { key: egui::Key::Tab, physical_key: Some(egui::Key::Tab), pressed: true, repeat: false, modifiers: Modifiers::NONE },
            Event::Key { key: egui::Key::Tab, physical_key: Some(egui::Key::Tab), pressed: false, repeat: false, modifiers: Modifiers::NONE },
        ]);
        h.run_steps(2);
        assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "E4");
        assert_eq!(h.state().session.active().unwrap().selection.anchor.a1(), "D4");
        shift_click(&mut h, edge("E3"));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), format!("D4:E{last}"));
        assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "E4");
        assert_eq!(h.state().session.active().unwrap().selection.anchor.a1(), "D4");
        shift_click(&mut h, edge("D3"));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), format!("D4:D{last}"));
        assert_eq!(h.state().session.active().unwrap().selection.active.a1(), "D4");
        shift_click(&mut h, edge("E3"));
        shift_click(&mut h, edge("C3"));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), format!("C4:D{last}"));
        shift_click(&mut h, edge("D3"));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), format!("D4:D{last}"));
        click(&mut h, geo.cell_rect(&sh, CellRef::parse("A1").unwrap()).center());
        click(&mut h, edge("E3"));
        click(&mut h, edge("E3"));
        shift_click(&mut h, edge("C3"));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), whole);
        shift_click(&mut h, edge("D3"));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), if totals { "D3:E9" } else { "D3:E8" });
        assert_eq!(h.state().session.active().unwrap().selection.active.col, 4, "the original column remains active");
        h.state_mut().session.execute("selection.set", json!({"range": "B4:D8"})).unwrap();
        shift_click(&mut h, edge("E3"));
        assert_eq!(
            h.state().session.active().unwrap().selection.a1(),
            "B3:E4",
            "ordinary Shift-click handles a selection spilling outside the table"
        );
        click(&mut h, geo.cell_rect(&sh, CellRef::parse("A1").unwrap()).center());
        click(&mut h, edge("D3"));
        shift_click(&mut h, edge("G3"));
        assert_eq!(h.state().session.active().unwrap().selection.a1(), "D3:G4", "a different table uses ordinary Shift-click");
        click(&mut h, geo.cell_rect(&sh, CellRef::parse("A1").unwrap()).center());
        click(&mut h, edge("D3"));
        shift_click(&mut h, edge("C3"));
        assert_eq!(h.state().session.active().unwrap().selection.anchor.a1(), "D4");
        shift_click(&mut h, edge("G3"));
        let selection = &h.state().session.active().unwrap().selection;
        assert_eq!(selection.a1(), "D3:G4", "ordinary Shift-click keeps the original table anchor");
        assert_eq!(selection.anchor.a1(), "D4");
    }
}
