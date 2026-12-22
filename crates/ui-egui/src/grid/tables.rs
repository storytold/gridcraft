use std::collections::BTreeSet;

use gridcraft_engine::model::FilterCriterion;

use super::geo::Geo;
use super::{CellRef, Painter, Pos2, RangeRef, Rect, SelectionMode, Sheet, SheetApp, Stroke, StrokeKind, Tokens, pos2, vec2};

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
        let filtered = is_filtered_column(sh, CellRef::new(tb.range.start.row, col));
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

/// The shown header cells of `area` with a filter button (as `Sheet::has_filter_button`), each once:
/// a sheet AutoFilter can sit on a table's header, and a hidden cell's button would cover its neighbour's.
pub(super) fn filter_button_cells(sh: &Sheet, area: RangeRef) -> BTreeSet<CellRef> {
    let tables = sh.tables.iter().filter(|t| t.filter_button && t.header_row).map(|t| t.range);
    let ranges = sh.autofilter.iter().map(|af| af.range).chain(tables);
    let headers = ranges.filter_map(|r| RangeRef::new(r.start, CellRef::new(r.start.row, r.end.col)).intersection(&area));
    headers
        .flat_map(|h| (h.start.col..=h.end.col).map(move |col| CellRef::new(h.start.row, col)))
        .filter(|c| sh.row_height(c.row) > 0.0 && sh.col_width(c.col) > 0.0)
        .collect()
}

/// Whether the column under `header` is filtered, by the sheet's AutoFilter or its table's own filter.
pub(super) fn is_filtered_column(sh: &Sheet, header: CellRef) -> bool {
    let filters = |range: RangeRef, criteria: &[(u32, FilterCriterion)]| {
        range.start.row == header.row && range.contains(header) && criteria.iter().any(|(off, _)| *off == header.col - range.start.col)
    };
    sh.autofilter.as_ref().is_some_and(|af| filters(af.range, &af.criteria)) || sh.tables.iter().any(|t| filters(t.range, &t.filter))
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
