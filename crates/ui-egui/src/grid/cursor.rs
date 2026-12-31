use gridcraft_engine::model::ObjKind;

use super::editor::validation_arrow;
use super::geo::Geo;
use super::interact::{col_edge, freeze_handles, hidden_col_edge, hidden_row_edge, on_border, row_edge};
use super::tables::column_selection_edge;
use super::{CellRef, Color32, CursorIcon, Drag, Pos2, RangeRef, Rect, Sheet, SheetApp, Stroke, pos2, vec2};

/// Decide after interaction so drag start and release use the new state in the same frame.
pub(super) fn update_cursor(app: &mut SheetApp, ui: &egui::Ui, resp: &egui::Response, geo: &Geo, sh: &Sheet) {
    if app.text_box_editor.is_some() || app.grid.hf_edit.is_some() {
        return;
    }
    let ctx = ui.ctx();
    let pointer = ctx.input(|i| i.pointer.clone());
    let pos = pointer.interact_pos().or(pointer.hover_pos()).map(|p| geo.mirror_pos(p));
    let in_cells = pos.is_some_and(|p| geo.in_cells(p));
    let (freeze_cols, freeze_rows) = freeze_handles(geo);
    // Hover bookkeeping also serves cell notes, independently of who owns the cursor.
    if resp.hovered()
        && let Some(p) = pos
        && !freeze_cols.contains(p)
        && !freeze_rows.contains(p)
        && !matches!(app.grid.drag, Drag::Freeze { .. })
    {
        app.grid.hover_cell = in_cells.then(|| geo.cell_at(sh, p));
    }
    // Draw tools and Insert › Controls placement own the cursor over cells, including while
    // recording a stroke or drawing the control, except while a dialog's RefEdit box is picking.
    let picking = app.dialog.as_ref().is_some_and(|d| d.ref_box_picks());
    if !picking && (!app.session.draw_tool.is_empty() || app.grid.placing.is_some()) && in_cells {
        ctx.set_cursor_icon(CursorIcon::Crosshair);
        return;
    }
    // A held drag owns the cursor even outside the grid; a press below egui's threshold still
    // has Drag::None and uses hover. A click can briefly leave a drag state after release.
    if resp.dragged()
        && pointer.primary_down()
        && let Some(cursor) = drag_cursor(&app.grid.drag, geo.rtl)
    {
        ctx.set_cursor_icon(cursor);
        return;
    }
    if !resp.hovered() {
        return;
    }
    let Some(p) = pos else { return };
    hover_cursor(app, ctx, resp, &pointer, geo, sh, p);
}

/// The cursor a held drag shows, or `None` when the drag leaves it to hover. `rtl` swaps the
/// diagonal resize cursors of an object's corner handles on a mirrored sheet.
fn drag_cursor(drag: &Drag, rtl: bool) -> Option<CursorIcon> {
    match drag {
        Drag::None => None,
        Drag::Select => Some(CursorIcon::Cell),
        Drag::Rows(_) | Drag::Cols(_) | Drag::PointRows(_) | Drag::PointCols(_) => Some(CursorIcon::Default),
        Drag::Fill { .. } => Some(CursorIcon::Crosshair),
        Drag::Move { .. } | Drag::MoveCols { .. } | Drag::Object { handle: None, .. } => Some(CursorIcon::Move),
        Drag::ResizeCol { .. } => Some(CursorIcon::ResizeColumn),
        Drag::ResizeRow { .. } => Some(CursorIcon::ResizeRow),
        Drag::Freeze { cols, .. } => Some(if *cols { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical }),
        Drag::Rotate { .. } => Some(CursorIcon::Crosshair),
        Drag::Object { handle: Some(h), .. } | Drag::ChartData { corner: h, .. } => Some(h.cursor(rtl)),
    }
}

/// The cursor over the grid when no drag owns it: freeze bars, header edges, the fill handle, cells.
fn hover_cursor(app: &SheetApp, ctx: &egui::Context, resp: &egui::Response, pointer: &egui::PointerState, geo: &Geo, sh: &Sheet, p: Pos2) {
    let picking = app.dialog.as_ref().is_some_and(|d| d.ref_box_picks());
    let (freeze_cols, freeze_rows) = freeze_handles(geo);
    if !picking && (freeze_cols.contains(p) || freeze_rows.contains(p)) {
        freeze_cursor(app, ctx, resp, pointer, freeze_cols.contains(p));
        return;
    }
    let in_cells = geo.in_cells(p);
    let in_col_header = p.y < geo.cells.top() && p.y >= geo.head_top() && p.x >= geo.cells.left();
    let in_row_header = p.x < geo.cells.left() && p.x >= geo.head_left() && p.y >= geo.cells.top();
    let near_col_edge = in_col_header && col_edge(geo, sh, p.x).is_some();
    let sel = app.session.active().map(|d| d.selection.clone()).unwrap_or_default();
    let cur_rect = geo.range_rect(sh, sel.current());
    let handle = Rect::from_center_size(cur_rect.right_bottom(), vec2(9.0, 9.0));
    let handle_panes = geo.range_panes(RangeRef::cell(sel.current().end));
    let border_panes = geo.range_panes(sel.current());
    let on_handle = !picking && handle.contains(p) && handle_panes.iter().any(|r| r.contains(p));
    let on_cur_border = !picking && on_border(cur_rect, p) && border_panes.iter().any(|r| r.contains(p));
    // The selected object's handles resize it; any object's body moves it.
    let idle = !picking && app.grid.drag == Drag::None && app.editor.is_none();
    let object_handle = if idle { crate::chartview::selected_handle(app, geo, sh, p) } else { None };
    let hit = if idle { crate::chartview::hit(app, geo, sh, p) } else { None };
    // A form control works on click unless it is selected (or Ctrl or Cmd is held).
    let mods = ctx.input(|i| i.modifiers);
    let works = hit.is_some_and(|(o, _)| o.kind == ObjKind::Control && app.selected_object != Some(o) && !mods.command && !mods.ctrl);
    let on_object = hit.is_some();
    // A corner of the selected chart's values outline resizes the chart's data, where no object covers it.
    let data_handle = if idle && !on_object { crate::chartview::chart_data_handle(app, geo, sh, p).map(|(.., h)| h) } else { None };
    let table_special = column_selection_edge(app, ctx, geo, sh, p).is_some_and(|(_, whole)| {
        let table = sh.tables.iter().find(|t| t.range.contains(whole.start));
        (!mods.shift && super::tables::table_corner_edge(geo, sh, p))
            || (mods.shift && table.is_some_and(|t| super::tables::table_edge_repeat(app, t.data_range().unwrap_or(t.range), t.range)))
    });
    let on_rotate = idle && crate::chartview::selected_rotate(app, geo, sh, p).is_some();
    if on_rotate {
        ctx.set_cursor_icon(CursorIcon::Crosshair);
    } else if let Some((o, _, h)) = object_handle {
        let deg = crate::chartview::frame_of(sh, o).0;
        ctx.set_cursor_icon(if deg == 0.0 { h.cursor(geo.rtl) } else { crate::frame::Handle { x: h.sides().0, y: h.sides().1 }.cursor(deg) });
    } else if let Some(h) = data_handle {
        ctx.set_cursor_icon(h.cursor(geo.rtl));
    } else if works {
        ctx.set_cursor_icon(CursorIcon::PointingHand);
    } else if on_object {
        ctx.set_cursor_icon(CursorIcon::Move);
    } else if !picking && (near_col_edge || (in_row_header && row_edge(geo, sh, p.y).is_some())) {
        header_edge_cursor(app, ctx, pointer, geo, sh, p, near_col_edge);
    } else if on_handle && app.editor.is_none() {
        ctx.set_cursor_icon(CursorIcon::Crosshair);
        if app.grid.drag == Drag::None && !pointer.any_down() {
            resp.clone().on_hover_text_at_pointer("Drag to fill cells. Drag from inside a cell to select a range.");
        }
    } else if in_cells && !on_handle && table_special && app.editor.is_none() && !validation_arrow(sh, geo, sel.active).is_some_and(|r| r.contains(p))
    {
        if super::tables::table_corner_edge(geo, sh, p) && !mods.shift {
            paint_table_corner_cursor(ctx, geo, p);
        } else {
            paint_table_column_cursor(ctx, geo.mirror_pos(p));
        }
    } else if in_cells && app.editor.is_none() && on_cur_border {
        ctx.set_cursor_icon(CursorIcon::Move);
    } else if column_selection_edge(app, ctx, geo, sh, p).is_some()
        && (!mods.shift || table_special)
        && !validation_arrow(sh, geo, sel.active).is_some_and(|r| r.contains(p))
    {
        if super::tables::table_corner_edge(geo, sh, p) && !mods.shift {
            paint_table_corner_cursor(ctx, geo, p);
        } else {
            paint_table_column_cursor(ctx, geo.mirror_pos(p));
        }
    } else if in_cells {
        ctx.set_cursor_icon(CursorIcon::Cell);
    } else if in_col_header {
        let col = geo.col_at(sh, p.x);
        let selected = sel.ranges.len() == 1 && sel.current().is_full_cols() && sel.current().contains(CellRef::new(0, col));
        ctx.set_cursor_icon(if !picking && selected { CursorIcon::Move } else { CursorIcon::Default });
    }
}

/// The resize cursor for dragging a freeze bar.
fn freeze_cursor(app: &SheetApp, ctx: &egui::Context, resp: &egui::Response, pointer: &egui::PointerState, cols: bool) {
    ctx.set_cursor_icon(if cols { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
    if app.grid.drag == Drag::None && !pointer.any_down() {
        let tip = if cols { "Drag to freeze columns" } else { "Drag to freeze rows" };
        resp.clone().on_hover_text_at_pointer(crate::i18n::current(ctx).tr(tip));
    }
}

/// The arrow's tip is the pointer position so it points at the top edge of the header.
fn paint_table_column_cursor(ctx: &egui::Context, at: Pos2) {
    ctx.set_cursor_icon(CursorIcon::None);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("gridcraft.table_column_cursor")));
    let offset = |x, y| at + vec2(x, y);
    let tokens = crate::theme::Tokens::get(ctx);
    painter.line_segment([offset(0.0, -14.0), offset(0.0, -6.0)], Stroke::new(5.0, tokens.grid_bg));
    painter.line_segment([offset(0.0, -14.0), offset(0.0, -6.0)], Stroke::new(3.0, tokens.cell_text));
    painter.add(egui::Shape::convex_polygon(vec![at, offset(-5.0, -7.0), offset(5.0, -7.0)], tokens.cell_text, Stroke::new(1.0, tokens.grid_bg)));
}

fn paint_table_corner_cursor(ctx: &egui::Context, geo: &Geo, p: Pos2) {
    ctx.set_cursor_icon(CursorIcon::None);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("gridcraft.table_corner_cursor")));
    let tokens = crate::theme::Tokens::get(ctx);
    // Mirror the whole arrow from sheet coordinates so it always points into the table.
    let offset = |x, y| geo.mirror_pos(p + vec2(x, y));
    let line = [offset(-12.0, -12.0), offset(-5.0, -5.0)];
    painter.line_segment(line, Stroke::new(5.0, tokens.grid_bg));
    painter.line_segment(line, Stroke::new(3.0, tokens.cell_text));
    painter.add(egui::Shape::convex_polygon(
        vec![offset(0.0, 0.0), offset(-8.0, -4.0), offset(-4.0, -8.0)],
        tokens.cell_text,
        Stroke::new(1.0, tokens.grid_bg),
    ));
}

/// The resize cursor over a column or row header edge. Just past a hidden column or row, Excel
/// shows a split cursor: dragging or double-clicking there unhides it.
fn header_edge_cursor(app: &SheetApp, ctx: &egui::Context, pointer: &egui::PointerState, geo: &Geo, sh: &Sheet, p: Pos2, near_col_edge: bool) {
    let hidden =
        app.grid.drag == Drag::None && if near_col_edge { hidden_col_edge(geo, sh, p.x).is_some() } else { hidden_row_edge(geo, sh, p.y).is_some() };
    match pointer.hover_pos() {
        Some(at) if hidden => paint_split_cursor(ctx, at, near_col_edge),
        _ => ctx.set_cursor_icon(if near_col_edge { CursorIcon::ResizeColumn } else { CursorIcon::ResizeRow }),
    }
}

/// A split cursor (two bars with arrows either side) painted in place of the OS cursor, which
/// has no such shape. Black on a white outline, like the system cursors.
fn paint_split_cursor(ctx: &egui::Context, at: Pos2, cols: bool) {
    ctx.set_cursor_icon(CursorIcon::None);
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("gridcraft.split_cursor")));
    // Drawn for columns (bars vertical); rows swap the axes.
    let pt = |x: f32, y: f32| if cols { pos2(at.x + x, at.y + y) } else { pos2(at.x + y, at.y + x) };
    let arrow = |dir: f32| vec![pt(dir * 10.0, 0.0), pt(dir * 6.0, -4.0), pt(dir * 6.0, 4.0)];
    for (width, color) in [(3.0, Color32::WHITE), (1.0, Color32::BLACK)] {
        let stroke = Stroke::new(width, color);
        for bx in [-1.5, 1.5] {
            p.line_segment([pt(bx, -8.0), pt(bx, 8.0)], stroke);
        }
        p.line_segment([pt(-7.0, 0.0), pt(7.0, 0.0)], stroke);
        for dir in [-1.0, 1.0] {
            p.add(egui::Shape::convex_polygon(arrow(dir), color, Stroke::new(width - 1.0, color)));
        }
    }
}
