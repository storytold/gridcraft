//! Where a PivotTable report shows its field buttons: the drop-downs that list a field's items.

use super::{CellRef, PivotLayout, PivotTable};
use crate::Sheet;

/// A field button of a PivotTable report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PivotButton {
    pub cell: CellRef,
    /// The PivotTable's id.
    pub pivot: u32,
    /// The source columns whose items it lists. The Compact layout's "Row Labels" header stands for
    /// every row field, and the column field header for every column field in any layout: a report
    /// names only the first one there.
    pub fields: Vec<String>,
    /// A report filter's button (above the report), not a row or column header's.
    pub report: bool,
    /// One of its fields shows only some of its items.
    pub filtered: bool,
}

impl PivotTable {
    /// Whether `field` is in Rows or Columns.
    pub fn on_axis(&self, field: &str) -> bool {
        self.rows.iter().chain(&self.columns).any(|f| f.source_col.eq_ignore_ascii_case(field))
    }

    /// Whether `field` shows only some of its items.
    pub fn is_filtered(&self, field: &str) -> bool {
        self.filters.iter().any(|f| f.selected.is_some() && f.source_col.eq_ignore_ascii_case(field))
    }

    /// Rows the report filters take above the report's body, with the blank row after them.
    fn filter_rows(&self) -> u32 {
        match self.filters.iter().filter(|f| !self.on_axis(&f.source_col)).count() {
            0 => 0,
            n => u32::try_from(n).unwrap_or(u32::MAX).saturating_add(1),
        }
    }

    /// The last row that can hold a field button.
    fn button_rows_end(&self) -> u32 {
        self.anchor.row.saturating_add(self.filter_rows()).saturating_add(self.header_rows_after_first())
    }

    /// Header rows of the report's body after its first one: one per column field and the value
    /// captions, or without column fields the row under the classic or "Values" caption.
    fn header_rows_after_first(&self) -> u32 {
        let several = self.values.len() > 1;
        if self.columns.is_empty() {
            let caption = if several { !self.values_on_rows && self.show_values_row } else { self.values.len() == 1 && self.classic_layout };
            return u32::from(caption && self.layout != PivotLayout::Compact);
        }
        u32::try_from(self.columns.len()).unwrap_or(u32::MAX).saturating_add(u32::from(several && !self.values_on_rows))
    }

    /// The report's field buttons, for a report as `sheet` shows it: one beside each report
    /// filter, and one on each row and column field header.
    pub fn buttons(&self, sheet: &Sheet) -> Vec<PivotButton> {
        let mut out = Vec::new();
        let Some(area) = self.last_range else { return out };
        let button = |cell: CellRef, fields: Vec<String>, report: bool| PivotButton {
            cell,
            pivot: self.id,
            filtered: fields.iter().any(|f| self.is_filtered(f)),
            fields,
            report,
        };
        // The filters are stacked one per row. A report another app laid out across the columns
        // (`pageOverThenDown`, `pageWrap`) has fewer rows above it: no filter buttons until a
        // refresh stacks them.
        let above = self.filter_rows();
        let stacked = self.anchor.row == area.start.row || self.anchor.row.saturating_sub(area.start.row) == above;
        if stacked {
            for (row, f) in (area.start.row..).zip(self.filters.iter().filter(|f| !self.on_axis(&f.source_col))) {
                out.push(button(CellRef::new(row, area.start.col.saturating_add(1)), vec![f.source_col.clone()], true));
            }
        }
        if !self.show_headers {
            return out;
        }
        let body = if stacked { area.start.row.saturating_add(above) } else { self.anchor.row };
        self.header_buttons(sheet, body, &button, &mut out);
        out
    }

    /// The buttons of the row and column field headers. A header is found by its caption, so a
    /// report whose stored cells don't follow our layout gets no button on the wrong cell.
    fn header_buttons(&self, sheet: &Sheet, body: u32, button: &dyn Fn(CellRef, Vec<String>, bool) -> PivotButton, out: &mut Vec<PivotButton>) {
        let shows = |cell: CellRef, caption: &str| sheet.value_ref(cell).is_some_and(|v| v.display() == caption);
        let compact = self.layout == PivotLayout::Compact;
        let left = self.anchor.col;
        let values_on_rows = self.values_on_rows && self.values.len() > 1;
        let levels = u32::try_from(self.rows.len() + usize::from(values_on_rows)).unwrap_or(u32::MAX);
        let width = if compact { levels.min(1) } else { levels };
        // The column field header is on the first header row, beside the row label columns.
        if let Some(first) = self.columns.first() {
            let cell = CellRef::new(body, left.saturating_add(if compact { 1 } else { width.max(1) }));
            let caption = if compact { self.col_header_caption.as_deref().unwrap_or("Column Labels") } else { first.header() };
            if shows(cell, caption) {
                out.push(button(cell, self.columns.iter().map(|f| f.source_col.clone()).collect(), false));
            }
        }
        // The row field headers are on the last header row. The rows after it are items, which can
        // read like a header.
        let last = body.saturating_add(self.header_rows_after_first());
        if compact {
            let caption = self.row_header_caption.as_deref().unwrap_or("Row Labels");
            if !self.rows.is_empty()
                && let Some(row) = (body..=last).rev().find(|r| shows(CellRef::new(*r, left), caption))
            {
                out.push(button(CellRef::new(row, left), self.rows.iter().map(|f| f.source_col.clone()).collect(), false));
            }
            return;
        }
        let values_at = values_on_rows.then(|| self.values_position.unwrap_or(self.rows.len()));
        let cells = |row: u32| {
            self.rows.iter().enumerate().map(move |(i, f)| {
                let col = i + usize::from(values_at.is_some_and(|p| p <= i));
                (CellRef::new(row, left.saturating_add(u32::try_from(col).unwrap_or(u32::MAX))), f)
            })
        };
        if let Some(row) = (body..=last).rev().find(|r| !self.rows.is_empty() && cells(*r).all(|(cell, f)| shows(cell, f.header()))) {
            out.extend(cells(row).map(|(cell, f)| button(cell, vec![f.source_col.clone()], false)));
        }
    }
}

impl Sheet {
    /// The PivotTable field button on cell `c`, if a report shows one there.
    pub fn pivot_button(&self, c: CellRef) -> Option<PivotButton> {
        self.pivots
            .iter()
            // Only the rows above the values hold buttons: a report's other cells skip the search.
            .filter(|p| p.last_range.is_some_and(|r| r.contains(c)) && c.row <= p.button_rows_end())
            .find_map(|p| p.buttons(self).into_iter().find(|b| b.cell == c))
    }
}
