//! Copy as Picture: a cell range drawn as an SVG, the way Excel's picture copy shows the cells
//! (values as displayed, fills, font colour and weight, alignment, borders, gridlines).

use std::fmt::Write;

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::{BorderLine, BorderStyle, HAlign, PatternType, Sheet, VAlign, Workbook};

/// Most cells a picture draws; Excel also refuses very large picture copies.
pub(crate) const MAX_CELLS: u64 = 10_000;
/// Most bytes of the SVG, so long cell text can't make an unbounded document.
const MAX_BYTES: usize = 4 * 1024 * 1024;
const GRID: &str = "#d4d4d4";
const PAD: f32 = 3.0;

/// The SVG of `r` on sheet `sheet` with its width and height in pixels, or `None` when the
/// range is too large, has no visible area, or the document would pass the byte budget.
pub(crate) fn range_svg(wb: &Workbook, sheet: usize, r: RangeRef) -> Option<(String, f32, f32)> {
    if r.count() > MAX_CELLS {
        return None;
    }
    let sh = wb.sheet(sheet)?;
    let xs = edges(r.start.col..=r.end.col, |c| sh.col_width(c));
    let ys = edges(r.start.row..=r.end.row, |row| sh.row_height(row));
    let (w, h) = (*xs.last()?, *ys.last()?);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let merges = crate::io::merge_index(sh, r)?;
    let mut out = String::new();
    write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"Calibri,Carlito,Arial,sans-serif\"><rect width=\"{w}\" height=\"{h}\" fill=\"#ffffff\"/>"
    )
    .ok()?;
    let mut lines = String::new();
    let mut borders = String::new();
    for (ri, row) in (r.start.row..=r.end.row).enumerate() {
        for (ci, col) in (r.start.col..=r.end.col).enumerate() {
            let c = CellRef::new(row, col);
            // A merged area draws once, from its first cell inside the range.
            let (x0, y0, x1, y1) = match merges.get(&c).and_then(|m| m.intersection(&r)) {
                Some(m) if m.start != c => continue,
                Some(m) => {
                    let (a, b) = ((m.start.col - r.start.col) as usize, (m.start.row - r.start.row) as usize);
                    let (e, f) = ((m.end.col - r.start.col) as usize + 1, (m.end.row - r.start.row) as usize + 1);
                    (xs[a], ys[b], xs[e], ys[f])
                }
                None => (xs[ci], ys[ri], xs[ci + 1], ys[ri + 1]),
            };
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let st = wb.styles.get(sh.style_id(c));
            if st.fill.pattern != PatternType::None
                && let Some(fill) = st.fill.fg.hex(&wb.theme)
            {
                write!(out, "<rect x=\"{x0}\" y=\"{y0}\" width=\"{}\" height=\"{}\" fill=\"{fill}\"/>", x1 - x0, y1 - y0).ok()?;
            } else {
                write!(lines, "<rect x=\"{x0}\" y=\"{y0}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"{GRID}\"/>", x1 - x0, y1 - y0).ok()?;
            }
            for (line, (ax, ay, bx, by)) in [
                (st.borders.top, (x0, y0, x1, y0)),
                (st.borders.bottom, (x0, y1, x1, y1)),
                (st.borders.left, (x0, y0, x0, y1)),
                (st.borders.right, (x1, y0, x1, y1)),
            ] {
                border(&mut borders, wb, line, ax, ay, bx, by)?;
            }
            let text = crate::display::cell_text(wb, sh, c);
            if !text.is_empty() {
                cell_text(&mut out, wb, sh, c, &text, (x0, y0, x1, y1))?;
            }
            if out.len() + lines.len() + borders.len() > MAX_BYTES {
                return None;
            }
        }
    }
    out.push_str(&lines);
    out.push_str(&borders);
    out.push_str("</svg>");
    Some((out, w, h))
}

/// Running offsets: `[0, a, a+b, …]` for the sizes of `items`.
fn edges(items: impl Iterator<Item = u32>, size: impl Fn(u32) -> f32) -> Vec<f32> {
    let mut v = vec![0.0];
    for i in items {
        let last = *v.last().unwrap_or(&0.0);
        v.push(last + size(i).max(0.0));
    }
    v
}

fn border(out: &mut String, wb: &Workbook, line: BorderLine, ax: f32, ay: f32, bx: f32, by: f32) -> Option<()> {
    let width = match line.style {
        BorderStyle::None => return Some(()),
        BorderStyle::Medium | BorderStyle::MediumDashed | BorderStyle::MediumDashDot | BorderStyle::MediumDashDotDot | BorderStyle::SlantDashDot => 2.0,
        BorderStyle::Thick | BorderStyle::Double => 3.0,
        _ => 1.0,
    };
    let dash = match line.style {
        BorderStyle::Dashed | BorderStyle::MediumDashed => " stroke-dasharray=\"4 2\"",
        BorderStyle::Dotted | BorderStyle::Hair => " stroke-dasharray=\"1 1\"",
        BorderStyle::DashDot | BorderStyle::MediumDashDot | BorderStyle::SlantDashDot => " stroke-dasharray=\"4 2 1 2\"",
        BorderStyle::DashDotDot | BorderStyle::MediumDashDotDot => " stroke-dasharray=\"4 2 1 2 1 2\"",
        _ => "",
    };
    let color = line.color.hex(&wb.theme).unwrap_or_else(|| "#000000".into());
    write!(out, "<line x1=\"{ax}\" y1=\"{ay}\" x2=\"{bx}\" y2=\"{by}\" stroke=\"{color}\" stroke-width=\"{width}\"{dash}/>").ok()
}

fn cell_text(out: &mut String, wb: &Workbook, sh: &Sheet, c: CellRef, text: &str, (x0, y0, x1, y1): (f32, f32, f32, f32)) -> Option<()> {
    let st = wb.styles.get(sh.style_id(c));
    let size = if st.font.size > 0.0 { st.font.size } else { 11.0 } * 96.0 / 72.0;
    let number = sh.value(c).is_number();
    let (x, anchor) = match st.align.h {
        HAlign::Center | HAlign::CenterAcross => ((x0 + x1) / 2.0, "middle"),
        HAlign::Right => (x1 - PAD, "end"),
        HAlign::General if number != sh.right_to_left => (x1 - PAD, "end"),
        _ => (x0 + PAD, "start"),
    };
    let lines: Vec<&str> = text.lines().collect();
    let block = size * 1.2 * lines.len() as f32;
    let top = match st.align.v {
        VAlign::Top => y0 + PAD,
        VAlign::Center | VAlign::Justify | VAlign::Distributed => (y0 + y1 - block) / 2.0,
        VAlign::Bottom => y1 - PAD - block,
    };
    let mut attrs = format!("font-size=\"{size}\" text-anchor=\"{anchor}\"");
    if st.font.bold {
        attrs.push_str(" font-weight=\"bold\"");
    }
    if st.font.italic {
        attrs.push_str(" font-style=\"italic\"");
    }
    if let Some(color) = st.font.color.hex(&wb.theme) {
        write!(attrs, " fill=\"{color}\"").ok()?;
    }
    if st.font.strike {
        attrs.push_str(" text-decoration=\"line-through\"");
    } else if st.font.underline != gridcraft_model::Underline::None {
        attrs.push_str(" text-decoration=\"underline\"");
    }
    let (w, h) = (x1 - x0, y1 - y0);
    write!(out, "<svg x=\"{x0}\" y=\"{y0}\" width=\"{w}\" height=\"{h}\" overflow=\"hidden\"><text {attrs}>").ok()?;
    for (i, line) in lines.iter().enumerate() {
        let baseline = top + size * (1.2 * i as f32 + 0.95);
        write!(out, "<tspan x=\"{}\" y=\"{}\">{}</tspan>", x - x0, baseline - y0, crate::io::esc(line)).ok()?;
    }
    out.push_str("</text></svg>");
    Some(())
}
