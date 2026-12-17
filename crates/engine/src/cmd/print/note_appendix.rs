//! Legacy notes printed at the end of each sheet, following its worksheet pages.

use std::collections::BTreeSet;

use super::{CellRef, EngineError, Font, MAX_PAGES, PdfDoc, PrintedBlock, RangeRef, Result, Sheet, SheetLayout, TextDirection, text};
use gridcraft_model::NotePrintMode;

const FONT_SIZE: f32 = 11.0;
const LINE_HEIGHT: f32 = 15.0;
const INK: [u8; 3] = [0, 0, 0];

/// Collect only cells in the page blocks actually printed. A title row or a repeated
/// selection can appear on several pages, but its note belongs in the appendix once.
fn printed_notes(sh: &Sheet, blocks: &[PrintedBlock], sheet: usize) -> BTreeSet<CellRef> {
    let mut cells = BTreeSet::new();
    for block in blocks.iter().filter(|block| block.sheet == sheet) {
        let range = RangeRef::new(CellRef::new(block.rows.0, block.cols.0), CellRef::new(block.rows.1, block.cols.1));
        for (cell, note) in sh.comments.range(range.start..=range.end) {
            if range.contains(*cell) && !note.threaded && sh.row_height(cell.row) > 0.0 && sh.col_width(cell.col) > 0.0 {
                cells.insert(*cell);
            }
        }
    }
    cells
}

fn limit_error() -> EngineError {
    EngineError::Other("The note appendix exceeds the PDF print limit; no PDF was produced.".into())
}

/// Draw an appendix without changing worksheet pagination or its headers and footers.
/// Fail the export if a complete appendix cannot fit within the existing PDF budget.
pub(super) fn append(
    doc: &mut PdfDoc,
    sh: &Sheet,
    blocks: &[PrintedBlock],
    lay: &SheetLayout,
    body_pages: usize,
    appendix_pages: &mut usize,
) -> Result<()> {
    if sh.print.note_print_mode != Some(NotePrintMode::AtEnd) || sh.comments.is_empty() {
        return Ok(());
    }
    let cells = printed_notes(sh, blocks, lay.sheet);
    if cells.is_empty() {
        return Ok(());
    }
    let [left, right, top, bottom, ..] = lay.margins;
    let bottom = lay.page_h - bottom;
    let width = lay.page_w - left - right;
    let mut page: Option<usize> = None;
    let mut y = bottom;
    for cell in cells {
        let Some(note) = sh.comments.get(&cell) else { continue };
        let direction = TextDirection::Auto.resolve(&note.text);
        let lines = text::wrap_lines(&format!("Note: {}", note.text), Font::Helvetica, FONT_SIZE, width, direction);
        // The shared wrapper has a per-call bound. Reject a potentially truncated result.
        if lines.len() > text::MAX_WRAP_LINES {
            return Err(limit_error());
        }
        // Keep the cell address with at least the first line of its note.
        if page.is_none() || y + 2.0 * LINE_HEIGHT > bottom {
            if body_pages + *appendix_pages >= MAX_PAGES {
                return Err(limit_error());
            }
            doc.add_page(lay.page_w, lay.page_h);
            page = Some(doc.page_count() - 1);
            *appendix_pages += 1;
            y = top + FONT_SIZE;
        }
        let pg = doc.page_mut(page.ok_or_else(limit_error)?).ok_or_else(limit_error)?;
        pg.text(left, y, FONT_SIZE, Font::HelveticaBold, INK, &format!("Cell: {}", cell.a1()));
        y += LINE_HEIGHT;
        for line in lines {
            if y + FONT_SIZE > bottom {
                if body_pages + *appendix_pages >= MAX_PAGES {
                    return Err(limit_error());
                }
                doc.add_page(lay.page_w, lay.page_h);
                page = Some(doc.page_count() - 1);
                *appendix_pages += 1;
                y = top + FONT_SIZE;
            }
            let pg = doc.page_mut(page.ok_or_else(limit_error)?).ok_or_else(limit_error)?;
            pg.text_with_direction(super::Point::new(left, y), FONT_SIZE, Font::Helvetica, INK, &line.text, line.direction);
            y += LINE_HEIGHT;
        }
        y += LINE_HEIGHT;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
