//! Text that doesn't fit where it is printed: the `sheet.overflow` query.
//!
//! Each text cell is measured as `text::draw_text` lays it out for the PDF (the text its number format gives, the font
//! of its table style and conditional formats, size, padding, indent, wrapping, spilling into empty neighbours, Center
//! Across Selection), at scale 1 so the result doesn't depend on the page setup's zoom. Shapes are measured as
//! `objects::draw_shape` wraps their text.

use gridcraft_core::{CellRef, Value};
use gridcraft_model::{HAlign, ShapeKind, Sheet, Style, Workbook};
use gridcraft_pdf::{Font, Page, PdfDoc, TextDirection};
use serde_json::{Value as Json, json};

use super::PX_TO_PT;
use super::draw::cell_look;
use super::objects::anchor_rect;
use super::text::{
    PAD_PX, cell_print_text_override, center_across_width, extend_text_bounds, font_for, line_extents, line_height, text_align, text_direction,
    wrap_lines,
};

/// Below this many points a difference is rounding, not overflow.
const SLACK: f32 = 0.5;

fn round(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

fn excerpt(text: &str) -> String {
    text.chars().take(80).collect()
}

/// A text cell as it prints: its effective style, its text and its size in points (the merged range's for its first cell).
struct Printed<'a> {
    cell: CellRef,
    style: &'a Style,
    text: &'a str,
    size: (f32, f32),
    merged: bool,
}

/// The text cells and shapes of sheet `si` whose text doesn't fit (sizes in points).
pub(super) fn sheet_overflow(wb: &Workbook, si: usize, sh: &Sheet, out: &mut Vec<Json>) {
    let k = PX_TO_PT;
    let merges = &sh.merges;
    let mut cf = crate::cf::CfCache::new();
    // draw_text asks the page for the ink extents of its lines; this one is only measured on
    let mut scratch = PdfDoc::new();
    let pg = scratch.add_page(72.0, 72.0);
    for (c, cell) in sh.cells.iter() {
        let Value::Text(text) = &cell.value else { continue };
        if text.is_empty() {
            continue;
        }
        // Show Formulas prints a formula in place of its result; literal text prints as it is
        if sh.show_formulas && cell.formula.is_some() && !crate::display::formula_hidden(wb, sh, c) {
            continue;
        }
        // a merged range is measured from its first cell; its other cells are covered
        let range = merges.iter().find(|m| m.contains(c));
        if range.is_some_and(|m| m.start != c) {
            continue;
        }
        let (w_px, h_px) = match range {
            Some(m) => (
                (m.start.col..=m.end.col).map(|col| sh.col_width(col)).sum::<f32>(),
                (m.start.row..=m.end.row).map(|row| sh.row_height(row)).sum::<f32>(),
            ),
            None => (sh.col_width(c.col), sh.row_height(c.row)),
        };
        if w_px <= 0.0 || h_px <= 0.0 {
            continue; // hidden
        }
        // the look the cell is drawn with: a table style or a conditional format can change the font, or hide the value
        let look = cell_look(wb, si, sh, c, &mut cf);
        if look.cf.as_ref().is_some_and(|l| l.hide_value) {
            continue;
        }
        // what prints: the value through the look's number format, whose text section can add text or leave none
        let shown = cell_print_text_override(wb, sh, c, &cell.value)
            .unwrap_or_else(|| crate::display::value_text_as(wb, &cell.value, look.style.num_fmt.as_str()));
        if shown.is_empty() {
            continue;
        }
        let printed = Printed { cell: c, style: &look.style, text: &shown, size: (w_px * k, h_px * k), merged: range.is_some() };
        if let Some(item) = cell_overflow(wb, sh, pg, printed) {
            out.push(item);
        }
    }
    for shp in &sh.shapes {
        // an equation's text is its source: draw_objects prints the layout, or source lines cut to the frame
        if shp.text.is_empty() || matches!(shp.kind, ShapeKind::Icon | ShapeKind::Ink | ShapeKind::Equation) {
            continue;
        }
        let (x, y, w, h) = anchor_rect(sh, &shp.anchor);
        if w <= 0.0 || h <= 0.0 {
            continue; // not printed
        }
        let (w, h) = (w as f32 * k, h as f32 * k);
        let fm = &shp.format;
        let size = fm.font_size.unwrap_or(11.0).clamp(1.0, 4000.0);
        let font = Font::styled(Font::family_for(fm.font.as_deref().unwrap_or("")), fm.bold, fm.italic);
        let lines = wrap_lines(&shp.text, font, size, (w - 4.0 * k).max(size), TextDirection::Auto);
        let needed = lines.len().min(500) as f32 * size * 1.2;
        let available = (h - 4.0 * k).max(0.0);
        if needed > available + SLACK {
            out.push(json!({
                "sheet": sh.name, "shape": shp.id, "anchor": [x, y], "kind": "shape",
                "needed": round(needed), "available": round(available), "over": round(needed - available), "text": excerpt(&shp.text),
            }));
        }
    }
}

/// One text cell: clipped (doesn't wrap and is wider than its cell plus the empty cells it may spill into), tall
/// (wraps into more lines than the row height shows) or shrunk (Shrink to fit draws it smaller).
fn cell_overflow(wb: &Workbook, sh: &Sheet, pg: &mut Page, printed: Printed<'_>) -> Option<Json> {
    let Printed { cell: c, style: st, text, size: (w, h), merged } = printed;
    let k = PX_TO_PT;
    let merges = &sh.merges;
    let size = st.font.size.clamp(1.0, 409.0);
    let font = font_for(st);
    let pad = PAD_PX * k;
    let indent = st.align.indent as f32 * 9.0 * k;
    let avail = (w - 2.0 * pad - indent).max(0.0);
    let wrap = st.align.wrap;
    let text = if wrap { text.to_string() } else { text.replace(['\n', '\r'], " ") };
    let rot = st.align.rotation;
    if rot != 0 && rot != 255 {
        return None; // rotated text: not measured
    }
    let direction = text_direction(st.align.reading_order.unwrap_or_default()).resolve(&text);
    let tw = gridcraft_pdf::text_width_with_direction(font, size, &text, direction);
    let a1 = c.a1();
    let item = |kind: &str, needed: f32, available: f32| {
        json!({"sheet": sh.name, "cell": a1, "kind": kind, "needed": round(needed), "available": round(available),
               "over": round(needed - available), "text": excerpt(&text)})
    };
    if wrap {
        let lines = wrap_lines(&text, font, size, avail.max(size), direction);
        let line_h = line_height(size, line_extents(pg, &lines, font, size));
        let needed = lines.len().max(1) as f32 * line_h + 2.0 * pad;
        return (needed > h + SLACK).then(|| item("tall", needed, h));
    }
    if st.align.shrink && tw > avail && tw > 0.0 {
        // draw_text never shrinks below 1 point; text already that small is cut like any other
        let shrunk = (size * avail / tw).max(1.0);
        if shrunk < size {
            let mut v = item("shrunk", tw, avail);
            if let Some(o) = v.as_object_mut() {
                o.insert("scale".into(), json!(round(shrunk / size)));
            }
            return Some(v);
        }
    }
    let value = Value::Text(text.as_str().into());
    let h_align = text_align(st.align.h, &value, direction, sh.right_to_left);
    let spans = st.align.h == HAlign::CenterAcross && !merged;
    let across = if spans { center_across_width(&wb.styles, sh, c, merges) * k } else { 0.0 };
    let needed = tw + 2.0 * pad + indent;
    let (mut clip_l, mut clip_r) = (0.0, w + across);
    if !merged && across <= 0.0 && needed > w {
        (clip_l, clip_r) = extend_text_bounds(sh, c, merges, k, needed - w, h_align, (clip_l, clip_r));
    }
    if h_align == HAlign::Center {
        // centred text overhangs both sides alike, and each side has its own room: what is cut is what passes either
        let left = (w + across - tw) / 2.0;
        let cut = (clip_l - left).max(0.0) + (left + tw - clip_r).max(0.0);
        return (cut > SLACK).then(|| item("clipped", tw, tw - cut));
    }
    let available = clip_r - clip_l;
    (needed > available + SLACK).then(|| item("clipped", needed, available))
}
