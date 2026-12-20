use std::borrow::Cow;

use gridcraft_model::{Comment, NoteBox, NoteCorner, Sheet, legacy_comment_text};

use super::draw::Block;
use super::text::wrap_lines;
use super::{CellRef, Font, MAX_COLS, MAX_ROWS, Page, Point, RangeRef, Rect, SheetLayout, TextDirection};

pub(super) struct PrintedNote<'a> {
    rect: Rect,
    anchor: Point,
    text: Cow<'a, str>,
}

pub(super) fn displayed_notes(sh: &Sheet, range: RangeRef) -> impl Iterator<Item = (CellRef, &Comment)> {
    sh.comments.range(range.start..=range.end).filter_map(move |(&cell, note)| {
        (range.contains(cell) && !note.threaded && note.visible && !sh.is_row_hidden(cell.row) && !sh.is_col_hidden(cell.col)).then_some((cell, note))
    })
}

pub(super) fn collect_displayed_notes<'a>(block: &Block<'a>, notes: &mut Vec<PrintedNote<'a>>) {
    for (cell, note) in displayed_notes(block.sh, block.range()) {
        let box_ = note.note_box.unwrap_or(NoteBox::DEFAULT);
        let index = |base: u32, offset: i64, limit: u32| i64::from(base).saturating_add(offset).clamp(0, i64::from(limit) - 1) as u32;
        let corner = |c: NoteCorner| {
            Point::new(
                block.x(index(cell.col, c.col, MAX_COLS)) + c.col_px as f32 * block.k,
                block.y(index(cell.row, c.row, MAX_ROWS)) + c.row_px as f32 * block.k,
            )
        };
        let (from, to) = (corner(box_.from), corner(box_.to));
        let (fallback_w, fallback_h) = box_.size_pt.unwrap_or(NoteBox::DEFAULT_SIZE_PT);
        let w = if to.x > from.x { to.x - from.x } else { fallback_w as f32 * block.scale };
        let h = if to.y > from.y { to.y - from.y } else { fallback_h as f32 * block.scale };
        if w > 0.0 && h > 0.0 && [from.x, from.y, w, h].into_iter().all(f32::is_finite) {
            notes.push(PrintedNote {
                rect: Rect::new(block.text_x(from.x, w), from.y, w, h),
                anchor: Point::new(block.text_x(block.x(cell.col + 1), 0.0), block.y(cell.row)),
                text: legacy_comment_text(note.legacy_note_body(), &note.replies),
            });
        }
    }
}

pub(super) fn draw_displayed_notes(pg: &mut Page, lay: &SheetLayout, notes: &[PrintedNote<'_>]) {
    if notes.is_empty() {
        return;
    }
    let (page_w, page_h) = lay.avail();
    let [left, _, top, ..] = lay.margins;
    let ink = [0, 0, 0];
    let font = Font::Helvetica;
    let size = 11.0 * lay.scale;
    let pad = 2.0 * lay.scale;
    pg.save();
    pg.clip_rect(left, top, page_w, page_h);
    for note in notes {
        let Rect { x, y, width, height } = note.rect;
        if x >= left + page_w || x + width <= left || y >= top + page_h || y + height <= top {
            continue;
        }
        let (ax, ay) = (note.anchor.x, note.anchor.y);
        pg.stroke_line(ax, ay, ax.clamp(x, x + width), ay.clamp(y, y + height), 0.5 * lay.scale, ink);
        pg.fill_rect(x, y, width, height, [255, 255, 225]);
        pg.rect_stroke(x, y, width, height, 0.5 * lay.scale, ink);
        let text_width = width - 2.0 * pad;
        if text_width <= 0.0 || height < size + 2.0 * pad {
            continue;
        }
        pg.save();
        pg.clip_rect(x + pad, y + pad, text_width, height - 2.0 * pad);
        let mut baseline = y + pad + size;
        for line in wrap_lines(&note.text, font, size, text_width, TextDirection::Context) {
            if baseline > y + height - pad {
                break;
            }
            let tx = if line.direction == TextDirection::RightToLeft {
                x + width - pad - gridcraft_pdf::text_width_with_direction(font, size, &line.text, line.direction)
            } else {
                x + pad
            };
            pg.text_with_direction(Point::new(tx, baseline), size, font, ink, &line.text, line.direction);
            baseline += 1.2 * size;
        }
        pg.restore();
    }
    pg.restore();
}
