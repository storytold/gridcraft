use super::geo::Geo;
use super::{CellRef, Color32, Painter, Pos2, RangeRef, Rect, SelectionMode, Sheet, SheetApp, Stroke, StrokeKind, Tokens, pos2, vec2};
use gridcraft_engine::model::Table;
use gridcraft_engine::tables::shown_edges;

pub fn filter_button_rect(geo: &Geo, sh: &Sheet, c: CellRef) -> Rect {
    let rect = geo.cell_rect(sh, c);
    // Keep the button within the same header slot that AutoFit reserves.
    let pad = 2.0 * geo.z;
    let s = (rect.height() - 4.0).clamp(10.0, 18.0).min((sh.filter_button_space(c) * geo.z - pad).max(0.0));
    Rect::from_min_size(pos2(rect.right() - s - pad, rect.bottom() - s - pad), vec2(s, s))
}

/// A Table column heading that shows the column's header name in place of its letters.
#[derive(Clone, Debug)]
pub struct TableHeading {
    pub col: u32,
    /// The table's header row, which the filter menu is keyed by.
    pub header_row: u32,
    pub name: String,
    /// The heading slot over the column (logical coordinates).
    pub rect: Rect,
    /// The filter button, when the table shows filter buttons.
    pub button: Option<Rect>,
    /// The column is filtered (the button shows the funnel).
    pub filtered: bool,
}

/// The Table whose header names replace the column letters: the one holding the active cell,
/// with its header row scrolled out of view and some of its rows still in view (Excel, #1423).
pub fn heading_table<'a>(geo: &Geo, sh: &'a Sheet, active: CellRef) -> Option<&'a gridcraft_engine::model::Table> {
    // Page Layout view keeps the letters.
    if geo.paper.is_some() || geo.header_h <= 0.0 {
        return None;
    }
    let tb = sh.tables.iter().find(|t| t.header_row && t.range.contains(active))?;
    let header = tb.range.start.row;
    // A header row in the frozen rows is always on screen.
    if header < geo.fr {
        return None;
    }
    let top = geo.cells.top() + geo.frozen_h;
    let bottom = |r: u32| geo.y(sh, r) + sh.row_height(r) * geo.z;
    (bottom(header) <= top + 0.5 && bottom(tb.range.end.row) > top + 0.5).then_some(tb)
}

/// The headings of `heading_table`'s visible columns.
pub fn table_headings(geo: &Geo, sh: &Sheet, active: CellRef) -> Vec<TableHeading> {
    let Some(tb) = heading_table(geo, sh, active) else { return Vec::new() };
    let af = sh.autofilter.as_ref().filter(|af| af.range == tb.range);
    let mut out = Vec::new();
    for col in tb.range.start.col..=tb.range.end.col {
        let w = sh.col_width(col) * geo.z;
        let off = col - tb.range.start.col;
        let Some(column) = tb.columns.get(off as usize) else { continue };
        if w <= 0.0 {
            continue;
        }
        let rect = Rect::from_min_size(pos2(geo.x(sh, col), geo.head_top()), vec2(w, geo.header_h));
        // Clear of the 4-point column resize edge, and never wider than the column.
        let s = (rect.height() - 6.0).clamp(10.0, 16.0).min(w - 7.0);
        let button = (tb.filter_button && s > 0.0).then(|| Rect::from_min_size(pos2(rect.right() - s - 5.0, rect.center().y - s / 2.0), vec2(s, s)));
        let filtered = tb.filter.iter().any(|(o, _)| *o == off) || af.is_some_and(|af| af.criteria.iter().any(|(o, _)| *o == off));
        out.push(TableHeading { col, header_row: tb.range.start.row, name: column.name.clone(), rect, button, filtered });
    }
    out
}

pub(super) fn paint_filter_button(p: &Painter, r: Rect, filtered: bool) {
    let t = Tokens::get(p.ctx());
    p.rect_filled(r, 2.0, t.sheet_control_bg);
    p.rect_stroke(r, 2.0, Stroke::new(1.0, t.sheet_control_border), StrokeKind::Inside);
    crate::icons::paint_on_sheet(
        p,
        r.shrink(1.5),
        if filtered { crate::icons::Icon::Filter } else { crate::icons::Icon::Chevron },
        t.sheet_control_text,
    );
}

pub(super) fn is_filter_button(sh: &Sheet, geo: &Geo, p: Pos2) -> bool {
    let c = geo.cell_at(sh, p);
    sh.has_filter_button(c) && filter_button_rect(geo, sh, c).contains(p)
}

/// The data and whole-column ranges for a real table header's narrow top-edge target.
pub(super) fn column_selection_edge(app: &SheetApp, ctx: &egui::Context, geo: &Geo, sh: &Sheet, p: Pos2) -> Option<(RangeRef, RangeRef)> {
    if sh.tables.is_empty() || app.editor.is_some() || app.dialog.is_some() || app.grid.selection_mode != SelectionMode::Off || !geo.in_cells(p) {
        return None;
    }
    let cell = geo.cell_at(sh, p);
    let rect = geo.cell_rect(sh, cell);
    let pane_top = geo.cells.top() + if cell.row < geo.fr { 0.0 } else { geo.frozen_h };
    let edge_height = (4.0 * geo.z).min(rect.height() * 0.25);
    if rect.top() < pane_top || p.y < rect.top() || p.y >= rect.top() + edge_height || is_filter_button(sh, geo, p) {
        return None;
    }
    if ctx.input(|i| i.modifiers.any() || i.any_touches() || i.events.iter().any(|event| matches!(event, egui::Event::Touch { .. }))) {
        return None;
    }
    let table = sh.tables.iter().find(|table| table.header_range().is_some_and(|header| header.contains(cell)))?;
    let column = |range: RangeRef| RangeRef::new(CellRef::new(range.start.row, cell.col), CellRef::new(range.end.row, cell.col));
    Some((column(table.data_range()?), column(table.range)))
}

/// The table whose header cell (`row`, `col`) was clicked, not just the first table in the column.
pub(super) fn filter_table_range(sh: &Sheet, col: u32, row: u32) -> Option<RangeRef> {
    sh.tables.iter().find(|t| t.range.start.row == row && col >= t.range.start.col && col <= t.range.end.col).map(|t| t.range)
}

/// Screen size of the resize handle's grab square (points).
const RESIZE_HANDLE: f32 = 12.0;
/// Side of the triangle drawn at the corner.
const RESIZE_MARK: f32 = 7.0;

/// The square at a table's last shown bottom-right corner that resizes it.
pub(super) fn resize_handle_rect(geo: &Geo, sh: &Sheet, t: &Table) -> Rect {
    let edges = shown_edges(sh, t);
    let corner = geo.cell_rect(sh, CellRef::new(edges.bottom, edges.right));
    let w = corner.width().min(RESIZE_HANDLE);
    let h = corner.height().min(RESIZE_HANDLE);
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Rect::NOTHING;
    }
    Rect::from_min_max(pos2(corner.right() - w, corner.bottom() - h), corner.max)
}

/// The table whose resize handle is under `p`, with the handle's rectangle.
pub(super) fn table_resize_handle<'a>(sh: &'a Sheet, geo: &Geo, p: Pos2) -> Option<(&'a Table, Rect)> {
    sh.tables.iter().find_map(|t| {
        let edges = shown_edges(sh, t);
        let rect = resize_handle_rect(geo, sh, t);
        let under_frozen = geo.hidden_under_frozen(sh, CellRef::new(edges.bottom, edges.right));
        (!under_frozen && rect.is_positive() && rect.contains(p)).then_some((t, rect))
    })
}

/// The range a drag to `at` gives `t`: the start (header row, first column) stays put.
pub(super) fn table_resize_target(t: &Table, at: CellRef) -> RangeRef {
    let first_row = t.range.start.row.saturating_add(u32::from(t.header_row));
    // A totals row is rebuilt only by its own command, so a drag keeps it as the last row and
    // changes the columns alone. (Resize Table has the same limit.)
    let row = if t.totals_row { t.range.end.row } else { at.row.max(first_row) };
    RangeRef::new(t.range.start, CellRef::new(row, at.col.max(t.range.start.col)))
}

/// The grab triangle at each table's last shown bottom-right corner. Painted above the selection
/// so the fill handle never hides it.
pub(super) fn paint_table_resize_handles(p: &Painter, geo: &Geo, sh: &Sheet, tokens: &Tokens) {
    if geo.paper.is_some() {
        return;
    }
    let clip = p.clip_rect();
    for t in &sh.tables {
        let edges = shown_edges(sh, t);
        let cell = CellRef::new(edges.bottom, edges.right);
        let corner = geo.cell_rect(sh, cell);
        if !clip.intersects(corner) || geo.hidden_under_frozen(sh, cell) {
            continue;
        }
        let s = RESIZE_MARK.min(corner.width()).min(corner.height());
        if !s.is_finite() || s <= 0.0 {
            continue;
        }
        let tri = vec![pos2(corner.right(), corner.bottom() - s), pos2(corner.right(), corner.bottom()), pos2(corner.right() - s, corner.bottom())];
        // A white edge keeps the accent visible on a dark table fill.
        p.add(egui::Shape::convex_polygon(tri, tokens.sel_border, Stroke::new(1.0, Color32::WHITE)));
    }
}
