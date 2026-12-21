use super::draw::cell_look;
use super::header_footer::HF_FIXED_SIDE_MARGIN;
use super::text::{PAD_PX, cell_print_text_override, empty_for_overflow, font_for};
use super::{
    Anchor, CellRef, HAlign, Json, MAX_COLS, MAX_PAGES, MAX_ROWS, Orientation, PX_TO_PT, PageOrder, PrintSettings, RangeRef, Result, Sheet, Value,
    Visibility, Workbook, bad, bool_param, split_sheet, str_param,
};

/// Cells in a page block above which only stored cells are visited (not every grid position).
pub(super) const DENSE_BLOCK: u64 = 60_000;

// ---------------------------------------------------------------- paper

/// Paper size in points, as named (see `gridcraft_model::paper`); unknown names, and the empty
/// name of a file that stated no paper, fall back to Letter.
pub fn paper_size(name: &str) -> (f32, f32) {
    gridcraft_model::paper::size_pt(name).unwrap_or((612.0, 792.0))
}

// ---------------------------------------------------------------- layout

/// The pagination of one sheet.
#[derive(Clone, Debug)]
pub struct SheetLayout {
    pub sheet: usize,
    pub settings: PrintSettings,
    pub page_w: f32,
    pub page_h: f32,
    /// Left, right, top, bottom, header, footer margins in points.
    pub margins: [f32; 6],
    pub scale: f32,
    pub area: RangeRef,
    pub row_bands: Vec<(u32, u32)>,
    pub col_bands: Vec<(u32, u32)>,
    /// Pages in print order: (row band, column band).
    pub pages: Vec<(usize, usize)>,
    pub title_rows: Option<(u32, u32)>,
    pub title_cols: Option<(u32, u32)>,
    /// Heading sizes in sheet pixels (0 when headings are off).
    pub heading_w: f32,
    pub heading_h: f32,
    /// Manual page breaks apply (they don't when the sheet is fitted to pages).
    pub manual_breaks: bool,
}

impl SheetLayout {
    pub(super) fn k(&self) -> f32 {
        PX_TO_PT * self.scale
    }
    pub(crate) fn avail(&self) -> (f32, f32) {
        let [l, r, t, b, ..] = self.margins;
        ((self.page_w - l - r).max(36.0), (self.page_h - t - b).max(36.0))
    }
    /// Left and right margins, in points, that header and footer sections line up with: the
    /// page's side margins with Align with Page Margins on, otherwise 0.7 inch on each side, at
    /// most a quarter of the page width.
    pub(crate) fn hf_sides(&self) -> (f32, f32) {
        if self.settings.hf_align_with_margins {
            (self.margins[0], self.margins[1])
        } else {
            let side = HF_FIXED_SIDE_MARGIN.min(self.page_w / 4.0);
            (side, side)
        }
    }
    /// Scale of header and footer text: the print scale with Scale with Document on, otherwise 1.
    pub(crate) fn hf_text_scale(&self) -> f32 {
        if self.settings.hf_scale_with_doc { self.scale } else { 1.0 }
    }
}

/// Options shared by the print commands.
#[derive(Clone, Debug, Default)]
pub struct PrintOptions {
    pub all_sheets: bool,
    /// Areas of the active sheet to print instead of its print area, in order (Print Selection).
    pub ranges: Vec<RangeRef>,
    pub fit_to_page: Option<bool>,
}

impl PrintOptions {
    pub(super) fn from_params(p: &Json, cmd: &str) -> Result<PrintOptions> {
        let all_sheets = match str_param(p, "sheets") {
            None | Some("active") => false,
            Some("all") | Some("workbook") => true,
            Some(other) => return Err(bad(cmd, format!("`sheets` must be active or all, not `{other}`"))),
        };
        let mut ranges = Vec::new();
        if let Some(r) = str_param(p, "range").map(str::trim).filter(|r| !r.is_empty()) {
            for part in split_areas(r) {
                ranges.push(RangeRef::parse(split_sheet(part.trim()).1.trim()).ok_or_else(|| bad(cmd, format!("not a range: `{r}`")))?);
            }
        }
        Ok(PrintOptions { all_sheets, ranges, fit_to_page: bool_param(p, "fitToPage") })
    }
}

/// Splits a multi-area reference at the commas outside quoted sheet names, so each area keeps
/// its own optional `Sheet!` prefix.
fn split_areas(r: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut quoted) = (0, false);
    for (i, c) in r.char_indices() {
        match c {
            '\'' => quoted = !quoted,
            ',' if !quoted => {
                parts.push(&r[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&r[start..]);
    parts
}

/// The range a sheet prints: its print area, else the used range grown to cover drawing
/// objects that print. `None` when there is nothing to print.
pub fn print_range(sh: &Sheet) -> Option<RangeRef> {
    if let Some(a) = sh.print.print_area {
        return Some(trim_full(sh, a));
    }
    let mut r = sh.used_range();
    if sh.print.draft {
        return r;
    }
    // A sheet with only floating objects still prints from A1, as Excel does: starting the page
    // at the object's own cell would print it at the page origin instead of at its column/row.
    let has_objects = !sh.charts.is_empty() || !sh.images.is_empty() || !sh.shapes.is_empty();
    let mut r = sh.used_range().or_else(|| has_objects.then(|| RangeRef::new(CellRef::new(0, 0), CellRef::new(0, 0))));
    {
        let mut grow = |a: &Anchor| {
            let x = sh.col_left(a.cell.col) + a.dx as f64;
            let y = sh.row_top(a.cell.row) + a.dy as f64;
            let end = CellRef::new(sh.row_at(y + a.height.max(0.0) as f64), sh.col_at(x + a.width.max(0.0) as f64));
            let ar = RangeRef::new(a.cell, end);
            r = Some(r.map_or(ar, |u| u.union(&ar)));
        };
        for c in &sh.charts {
            grow(&c.anchor);
        }
        for i in &sh.images {
            grow(&i.anchor);
        }
    }
    for s in &sh.shapes {
        // A 3-D shape paints its camera-projected card and its extrusion, which can leave the
        // anchor on any side; the automatic range has to reach the painted AABB, or the body
        // clip cuts it off. An explicit print area still wins above.
        let (start, end) = shape_extent(sh, s);
        let ar = RangeRef::new(start, end);
        r = Some(r.map_or(ar, |u| u.union(&ar)));
    }
    // Printing starts at A1 like Excel when the data starts nearby? Excel prints from the first
    // used cell; keep the used range as is.
    r
}

/// The cells a shape can paint into: its anchor, the camera-projected card corners and the
/// extrusion offset (rotated with the shape), as an AABB.
fn shape_extent(sh: &Sheet, s: &gridcraft_model::Shape) -> (CellRef, CellRef) {
    let a = &s.anchor;
    let x = sh.col_left(a.cell.col) + a.dx as f64;
    let y = sh.row_top(a.cell.row) + a.dy as f64;
    let (w, h) = (a.width.max(0.0) as f64, a.height.max(0.0) as f64);
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let angle = if s.rotation.is_finite() { f64::from(s.rotation.to_radians()) } else { 0.0 };
    let (sn, cs) = angle.sin_cos();
    let spin = |[px, py]: [f64; 2]| {
        let (dx, dy) = (px - cx, py - cy);
        [cx + dx * cs - dy * sn, cy + dx * sn + dy * cs]
    };
    let camera = s.format.three_d.as_ref().and_then(|td| td.scene.as_ref()).and_then(|sc| sc.camera.rotation.as_ref());
    let project = |p: [f64; 2]| match camera {
        Some(r) => spin(camera_rotate(p, [cx, cy], (f64::from(r.x), f64::from(r.y), f64::from(r.z)))),
        None => spin(p),
    };
    let flat = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    // The renderer replaces the flat face only for a card-bearing text shape with a camera
    // rotation; every other shape paints `turn(flat)` as well, so include that spin-only outline.
    let frame = s.format.tx_box.unwrap_or(matches!(
        s.kind,
        gridcraft_model::ShapeKind::WordArt | gridcraft_model::ShapeKind::TextBox | gridcraft_model::ShapeKind::Equation
    ));
    let card = s.format.three_d.is_some() && (!matches!(s.fill, gridcraft_model::Color::Auto) || !frame);
    let text_shape = matches!(s.kind, gridcraft_model::ShapeKind::WordArt | gridcraft_model::ShapeKind::TextBox);
    // Only a card-bearing text shape with a camera rotation paints the projected card; every
    // other shape paints its shape-rotated flat rectangle.
    let replaced = camera.is_some() && card && text_shape;
    // An equation prints in its unrotated anchor rectangle (`draw_shape` is bypassed).
    let equation = s.kind == gridcraft_model::ShapeKind::Equation;
    let mut pts: Vec<[f64; 2]> = Vec::new();
    if equation {
        pts.extend(flat);
    } else {
        // Text on any shape is camera-projected; a card is projected before the empty-text
        // return. A flat face that is not replaced still paints the shape-rotated rectangle.
        if camera.is_some() && (replaced || !s.text.is_empty()) {
            pts.extend(flat.into_iter().map(&project));
        }
        if !replaced {
            pts.extend(flat.into_iter().map(&spin));
        }
    }
    // Only text shapes extrude; a rectangle with `three_d` paints nothing beyond its face.
    if let Some(td) = &s.format.three_d
        && text_shape
        && !equation
        && (card || !s.text.is_empty())
    {
        let depth = (f64::from(td.format.extrusion_height.unwrap_or(6.0)) * 96.0 / 72.0).max(0.0);
        if depth > 0.0 {
            // View-space offset (0.35, 1) x depth, rotated with the shape's own rotation.
            let (ox, oy) = (0.35 * depth * cs - depth * sn, 0.35 * depth * sn + depth * cs);
            let base = pts.clone();
            pts.extend(base.into_iter().map(|p| [p[0] + ox, p[1] + oy]));
            // The glyph rim copy sits up-left of the text origin by (-rim, -1.2 rim), rotated with
            // the shape; it exists only for a card-less text extrusion.
            if let Some(bevel) = td.format.bevel_top.as_ref()
                && !card
            {
                let rim = (f64::from(bevel.width.min(bevel.height)) * 96.0 / 72.0 / 3.0).clamp(0.25, 4.0);
                let (rx, ry) = (-rim, -1.2 * rim);
                let (ox, oy) = (rx * cs - ry * sn, rx * sn + ry * cs);
                let base = pts.clone();
                pts.extend(base.into_iter().map(|p| [p[0] + ox, p[1] + oy]));
            }
        }
    }
    // Unwrapped text paints past the anchor: measure it so pagination and the visibility cull
    // cover every line. Wrapped text stays inside the frame.
    let fm = &s.format;
    if fm.no_wrap && !s.text.is_empty() && !equation {
        let size = fm.font_size.unwrap_or(11.0).clamp(1.0, 4000.0) * 96.0 / 72.0;
        let font = gridcraft_pdf::Font::styled(gridcraft_pdf::Font::family_for(fm.font.as_deref().unwrap_or("")), fm.bold, fm.italic);
        let mut widest: f64 = 0.0;
        let mut lines = 0.0;
        for line in s.text.split('\n') {
            let w = gridcraft_pdf::text_width_with_direction(font, size, line, gridcraft_pdf::TextDirection::Auto);
            widest = widest.max(f64::from(w));
            lines += 1.0;
        }
        // The renderer starts left-aligned text at the padded origin; centred and right-aligned
        // text can start left of it. The measured box is rotated with the shape (and projected
        // with the camera), so a 90/180-degree shape's far end is covered.
        use gridcraft_model::ShapeTextAlign;
        let align = fm.align.unwrap_or(if s.kind == gridcraft_model::ShapeKind::TextBox { ShapeTextAlign::Left } else { ShapeTextAlign::Center });
        let pad = f64::from(PAD_PX);
        let left = match align {
            ShapeTextAlign::Left => x + pad,
            ShapeTextAlign::Center => x + (w - widest) / 2.0,
            ShapeTextAlign::Right => x + w - pad - widest,
        };
        let height = lines * f64::from(size) * 1.2;
        let corners = [[left, y], [left + widest, y], [left + widest, y + height], [left, y + height]];
        for c in corners {
            pts.push(project(c));
            if camera.is_some() {
                pts.push(spin(c));
            }
        }
    }
    let min_x = pts.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min).max(0.0);
    let min_y = pts.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min).max(0.0);
    let max_x = pts.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max).max(0.0);
    let max_y = pts.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max).max(0.0);
    (CellRef::new(sh.row_at(min_y), sh.col_at(min_x)), CellRef::new(sh.row_at(max_y), sh.col_at(max_x)))
}

/// Rotates a point around `center` by the 3-D camera rotation (same projection as the renderers).
fn camera_rotate([px, py]: [f64; 2], [cx, cy]: [f64; 2], (rx, ry, rz): (f64, f64, f64)) -> [f64; 2] {
    // The renderer returns the unrotated point for a nonfinite rotation; match it so the range
    // and the painted shape cannot disagree (NaN would collapse the AABB folds).
    if !rx.is_finite() || !ry.is_finite() || !rz.is_finite() {
        return [px, py];
    }
    let (_, cxr) = rx.to_radians().sin_cos();
    let (_, cyr) = ry.to_radians().sin_cos();
    let (sz, cz) = rz.to_radians().sin_cos();
    let (sx, sy) = (px - cx, py - cy);
    let (sx, sy) = (sx * cz - sy * sz, sx * sz + sy * cz);
    let (sinx, siny) = (rx.to_radians().sin(), ry.to_radians().sin());
    [cx + sx * cyr.abs().max(0.1) + sy * siny * 0.35, cy + sy * cxr.abs().max(0.1) - sx * sinx * 0.35]
}

/// Widens the used range to the right so that plain text overflowing past its last column is not clipped (#2333).
/// A print area set by the user is kept as it is.
fn grow_for_overflow(wb: &Workbook, si: usize, sh: &Sheet, r: RangeRef) -> RangeRef {
    let last = r.end.col;
    if sh.print.print_area.is_some() || sh.show_formulas || last + 1 >= MAX_COLS {
        return r;
    }
    let mut cf = crate::cf::CfCache::new();
    let mut extra = 0.0f32;
    for (c, _) in sh.cells.iter_range(r) {
        let v = sh.value(c);
        // draw_block skips text whose cell has no width or height, so hidden rows and columns cannot widen the range.
        if v.is_empty() || matches!(v, Value::Number(_)) || sh.row_height(c.row) <= 0.0 || sh.col_width(c.col) <= 0.0 {
            continue;
        }
        // The look the cell is drawn with: table style and conditional formats can change the font.
        let look = cell_look(wb, si, sh, c, &mut cf);
        let st = &look.style;
        let a = &st.align;
        if a.wrap
            || a.shrink
            || a.rotation != 0
            || matches!(a.h, HAlign::Right | HAlign::CenterAcross)
            || look.cf.as_ref().is_some_and(|l| l.hide_value)
            || sh.merges.iter().any(|m| m.contains(c))
        {
            continue;
        }
        let text = cell_print_text_override(wb, sh, c, &v).unwrap_or_else(|| crate::display::value_text_as(wb, &v, st.num_fmt.as_str()));
        if text.is_empty() {
            continue;
        }
        let text = text.replace(['\n', '\r'], " ");
        let tw = gridcraft_pdf::text_width(font_for(st), st.font.size.clamp(1.0, 409.0), &text) / PX_TO_PT;
        let mut need = tw + 2.0 * PAD_PX + f32::from(a.indent) * 9.0 - sh.col_width(c.col);
        let general_centered = a.h == HAlign::General && matches!(v, Value::Bool(_) | Value::Error(_));
        if general_centered || matches!(a.h, HAlign::Center | HAlign::Distributed) {
            need /= 2.0;
        }
        // Text stops at the first non-empty neighbour, as draw_text does.
        let mut col = c.col;
        while need > 0.0 && col < last {
            col += 1;
            if !empty_for_overflow(sh, CellRef::new(c.row, col), &sh.merges) {
                need = 0.0;
            }
            need -= sh.col_width(col);
        }
        extra = extra.max(need);
    }
    let mut end = last;
    while extra > 0.0 && end + 1 < MAX_COLS && end - last < 255 {
        end += 1;
        extra -= sh.col_width(end);
    }
    RangeRef::new(r.start, CellRef::new(r.end.row, end))
}

/// Whole rows/columns are trimmed to the used range.
fn trim_full(sh: &Sheet, r: RangeRef) -> RangeRef {
    if !(r.is_full_cols() || r.is_full_rows()) {
        return r;
    }
    match sh.used_range() {
        Some(u) => r.intersection(&RangeRef::new(CellRef::new(0, 0), u.end)).unwrap_or(RangeRef::cell(r.start)),
        None => RangeRef::cell(r.start),
    }
}

/// Splits `start..=end` into bands whose sizes fit `avail(band_start)`; `breaks` force a new
/// band before a line. Stops after `cap` bands.
pub(super) fn bands(start: u32, end: u32, size: impl Fn(u32) -> f32, avail: impl Fn(u32) -> f32, breaks: &[u32], cap: usize) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut cur = start;
    let mut used = 0.0f32;
    let mut room = avail(start);
    let mut line = start;
    loop {
        let sz = size(line);
        let manual = line > cur && breaks.binary_search(&line).is_ok();
        if line > cur && (manual || used + sz > room + 0.01) {
            out.push((cur, line - 1));
            if out.len() >= cap {
                return out;
            }
            cur = line;
            used = 0.0;
            room = avail(line);
        }
        used += sz;
        if line >= end {
            break;
        }
        line += 1;
    }
    out.push((cur, end));
    out
}

fn title_span(t: Option<(u32, u32)>, max: u32) -> Option<(u32, u32)> {
    let (a, b) = t?;
    let (a, b) = (a.min(b), a.max(b));
    if a >= max {
        return None;
    }
    // Repeated titles are capped (Excel needs them to fit on a page anyway).
    Some((a, b.min(max - 1).min(a.saturating_add(499))))
}

/// Paginates one sheet.
pub fn layout_sheet(wb: &Workbook, si: usize, opts: &PrintOptions, range_override: Option<RangeRef>) -> Option<SheetLayout> {
    let sh = wb.sheet(si)?;
    let st = sh.print.clone();
    let (mut pw, mut ph) = paper_size(&st.paper);
    if st.orientation == Orientation::Landscape {
        std::mem::swap(&mut pw, &mut ph);
    }
    let inch = |i: usize| st.margins.get(i).copied().filter(|v| v.is_finite()).unwrap_or(0.5).clamp(0.0, 20.0) * 72.0;
    let mut margins = [inch(0), inch(1), inch(2), inch(3), inch(4), inch(5)];
    // Keep at least an inch of printable space.
    for (a, b, total) in [(0usize, 1usize, pw), (2, 3, ph)] {
        let sum = margins[a] + margins[b];
        if total - sum < 72.0 {
            let f = ((total - 72.0).max(0.0)) / sum.max(1.0);
            margins[a] *= f;
            margins[b] *= f;
        }
    }
    let area = match range_override {
        Some(r) => trim_full(sh, r),
        None => print_range(sh).map(|r| grow_for_overflow(wb, si, sh, r)).unwrap_or(RangeRef::cell(CellRef::new(0, 0))),
    };
    // A print area from a file or JSON can name coordinates past the grid; pagination walks every
    // line of the area (zero-height rows never fill a band), so it is held to the grid first.
    let area = RangeRef::new(
        CellRef::new(area.start.row.min(MAX_ROWS - 1), area.start.col.min(MAX_COLS - 1)),
        CellRef::new(area.end.row.min(MAX_ROWS - 1), area.end.col.min(MAX_COLS - 1)),
    );
    let title_rows = title_span(st.title_rows, MAX_ROWS);
    let title_cols = title_span(st.title_cols, MAX_COLS);
    let digits = format!("{}", area.end.row + 1).len() as f32;
    let (heading_w, heading_h) = if st.headings { (10.0 + 7.0 * digits, sh.default_row_height.clamp(10.0, 60.0)) } else { (0.0, 0.0) };
    let fit = match opts.fit_to_page {
        Some(true) => Some((1u16, 1u16)),
        Some(false) => None,
        None => st.fit_to.filter(|(w, h)| *w > 0 || *h > 0),
    };
    let mut lay = SheetLayout {
        sheet: si,
        settings: st.clone(),
        page_w: pw,
        page_h: ph,
        margins,
        scale: (st.scale.clamp(10, 400) as f32) / 100.0,
        area,
        row_bands: vec![],
        col_bands: vec![],
        pages: vec![],
        title_rows,
        title_cols,
        heading_w,
        heading_h,
        manual_breaks: fit.is_none(),
    };
    let paginate = |lay: &mut SheetLayout, manual: bool| {
        lay.manual_breaks = manual;
        (lay.row_bands, lay.col_bands) = split_bands(sh, lay, MAX_PAGES);
        lay.pages = page_sequence(lay.row_bands.len(), lay.col_bands.len(), lay.settings.page_order, MAX_PAGES);
    };
    match fit {
        Some((fw, fh)) => {
            let total_w: f32 = (area.start.col..=area.end.col).map(|c| sh.col_width(c)).sum::<f32>() + heading_w;
            let total_h: f32 = if area.height() > 200_000 {
                f32::INFINITY
            } else {
                (area.start.row..=area.end.row).map(|r| sh.row_height(r)).sum::<f32>() + heading_h
            };
            let (aw, ah) = lay.avail();
            let sw = if fw > 0 { aw * fw as f32 / (total_w * PX_TO_PT).max(1.0) } else { f32::INFINITY };
            let sh_ = if fh > 0 { ah * fh as f32 / (total_h * PX_TO_PT).max(1.0) } else { f32::INFINITY };
            lay.scale = sw.min(sh_).min(1.0).clamp(0.1, 1.0);
            for _ in 0..40 {
                paginate(&mut lay, false);
                let ok_w = fw == 0 || lay.col_bands.len() <= fw as usize;
                let ok_h = fh == 0 || lay.row_bands.len() <= fh as usize;
                if (ok_w && ok_h) || lay.scale <= 0.1 {
                    break;
                }
                lay.scale = (lay.scale * 0.97).max(0.1);
            }
        }
        None => paginate(&mut lay, true),
    }
    Some(lay)
}

/// The pages of a sheet `rows` pages tall and `cols` pages wide as (row band, column band), in
/// print order, at most `cap` of them: down each column of pages, then over to the next (Excel's
/// default), or over each row of pages, then down to the next.
pub(crate) fn page_sequence(rows: usize, cols: usize, order: PageOrder, cap: usize) -> Vec<(usize, usize)> {
    let (outer, inner) = match order {
        PageOrder::DownThenOver => (cols, rows),
        PageOrder::OverThenDown => (rows, cols),
    };
    (0..outer)
        .flat_map(|o| {
            (0..inner).map(move |i| match order {
                PageOrder::DownThenOver => (i, o),
                PageOrder::OverThenDown => (o, i),
            })
        })
        .take(cap)
        .collect()
}

/// Inclusive-start/end index spans of the pages along one axis.
pub type Bands = Vec<(u32, u32)>;

/// Splits a layout's area into row and column bands that fit its pages (at most `cap` of each),
/// honouring manual breaks (when `lay.manual_breaks`), print headings and repeated titles. The
/// one pagination rule shared by printing, PDF export, Page Break Preview and Page Layout view.
pub(crate) fn split_bands(sh: &Sheet, lay: &SheetLayout, cap: usize) -> (Bands, Bands) {
    let k = lay.k();
    let (aw, ah) = lay.avail();
    let (aw, ah) = (aw / k, ah / k);
    let st = &lay.settings;
    let mut rb: Vec<u32> = if lay.manual_breaks { st.row_breaks.clone() } else { vec![] };
    let mut cb: Vec<u32> = if lay.manual_breaks { st.col_breaks.clone() } else { vec![] };
    rb.sort_unstable();
    cb.sort_unstable();
    let (title_rows, title_cols) = (lay.title_rows, lay.title_cols);
    let title_h = |start: u32| -> f32 {
        match title_rows {
            Some((a, b)) if a < start => (a..=b.min(start - 1)).map(|r| sh.row_height(r)).sum(),
            _ => 0.0,
        }
    };
    let title_w = |start: u32| -> f32 {
        match title_cols {
            Some((a, b)) if a < start => (a..=b.min(start - 1)).map(|c| sh.col_width(c)).sum(),
            _ => 0.0,
        }
    };
    let area = lay.area;
    let rows = bands(area.start.row, area.end.row, |r| sh.row_height(r), |start| (ah - lay.heading_h - title_h(start)).max(1.0), &rb, cap);
    let cols = bands(area.start.col, area.end.col, |c| sh.col_width(c), |start| (aw - lay.heading_w - title_w(start)).max(1.0), &cb, cap);
    (rows, cols)
}

/// Page bands for the grid's editing overlay, extending only the last printed bands to their
/// actual printable capacity. The original layout, print area, scale and page sequence stay intact.
pub fn page_break_bands(sh: &Sheet, lay: &SheetLayout) -> (Bands, Bands) {
    let (Some(row), Some(col)) = (lay.row_bands.last(), lay.col_bands.last()) else { return (Vec::new(), Vec::new()) };
    let mut tail = lay.clone();
    tail.area = RangeRef::new(CellRef::new(row.0, col.0), CellRef::new(MAX_ROWS - 1, MAX_COLS - 1));
    let (rows, cols) = split_bands(sh, &tail, 1);
    let mut out_rows = lay.row_bands.clone();
    let mut out_cols = lay.col_bands.clone();
    if let (Some(last), Some(extended)) = (out_rows.last_mut(), rows.first()) {
        *last = *extended;
    }
    if let (Some(last), Some(extended)) = (out_cols.last_mut(), cols.first()) {
        *last = *extended;
    }
    (out_rows, out_cols)
}

/// Lays out every sheet a print command covers.
pub fn layouts(wb: &Workbook, opts: &PrintOptions) -> Vec<SheetLayout> {
    layouts_limited(wb, opts).0
}

/// [`layouts`] plus whether the shared page budget cut the document short — pages or a whole
/// sheet left out. The caller must report that; an incomplete print handed back silently is a
/// defect, not a detail.
pub fn layouts_limited(wb: &Workbook, opts: &PrintOptions) -> (Vec<SheetLayout>, bool) {
    let mut out = Vec::new();
    let mut pages = 0usize;
    let mut truncated = false;
    let sheets: Vec<usize> = if opts.all_sheets {
        let visible: Vec<usize> = (0..wb.sheets.len()).filter(|i| wb.sheet(*i).is_some_and(|s| s.visibility == Visibility::Visible)).collect();
        // Sheets left out of workbook printing are skipped, unless that would leave none. A range
        // given for the active sheet is asked for explicitly, so that sheet prints regardless.
        if visible.iter().all(|i| wb.sheet(*i).is_some_and(|s| s.print.excluded)) {
            visible
        } else {
            let keep = |i: usize| (i == wb.active_sheet() && !opts.ranges.is_empty()) || wb.sheet(i).is_some_and(|s| !s.print.excluded);
            visible.into_iter().filter(|i| keep(*i)).collect()
        }
    } else {
        vec![wb.active_sheet()]
    };
    // When every sheet is empty, one blank page: the active sheet's if it would print, else the
    // first sheet that would (never one left out of workbook printing).
    let fallback = if sheets.contains(&wb.active_sheet()) { wb.active_sheet() } else { sheets.first().copied().unwrap_or(wb.active_sheet()) };
    for si in sheets {
        let areas: Vec<Option<RangeRef>> =
            if si == wb.active_sheet() && !opts.ranges.is_empty() { opts.ranges.iter().copied().map(Some).collect() } else { vec![None] };
        if opts.all_sheets && areas == [None] && wb.sheet(si).is_some_and(|s| print_range(s).is_none()) {
            continue;
        }
        if pages >= MAX_PAGES {
            truncated = true;
            break;
        }
        for ovr in areas {
            if pages >= MAX_PAGES {
                truncated = true;
                break;
            }
            if let Some(mut l) = layout_sheet(wb, si, opts, ovr) {
                // Two ways the document gets cut short: `bands` stops at MAX_PAGES and drops
                // the rows/columns past it (the last band then ends before the area does), or
                // this sheet's page list is clipped by what earlier sheets already used.
                let covered = l.row_bands.last().is_some_and(|b| b.1 >= l.area.end.row) && l.col_bands.last().is_some_and(|b| b.1 >= l.area.end.col);
                // `page_sequence` caps its list, so its length cannot reveal a cut. Compare the
                // uncapped band combinations with the budget the document has left.
                let combinations = l.row_bands.len().saturating_mul(l.col_bands.len());
                if !covered || combinations > MAX_PAGES.saturating_sub(pages) {
                    truncated = true;
                }
                l.pages.truncate(MAX_PAGES - pages);
                pages += l.pages.len();
                out.push(l);
            }
        }
    }
    if out.is_empty() && opts.all_sheets {
        out.extend(layout_sheet(wb, fallback, opts, None));
    }
    (out, truncated)
}

/// Segments of a page along one axis: repeated titles (before the band) then the band.
pub(super) fn segments(titles: Option<(u32, u32)>, band: (u32, u32)) -> Vec<(u32, u32)> {
    let mut v = Vec::new();
    if let Some((a, b)) = titles
        && a < band.0
    {
        v.push((a, b.min(band.0 - 1)));
    }
    v.push(band);
    v
}

pub(super) fn seg_size(sh: &Sheet, seg: (u32, u32), rows: bool) -> f32 {
    if rows { (seg.0..=seg.1).map(|r| sh.row_height(r)).sum() } else { (seg.0..=seg.1).map(|c| sh.col_width(c)).sum() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_print_area_past_the_grid_is_held_to_the_grid() {
        let mut wb = Workbook::new();
        let sh = wb.sheet_mut(0).unwrap();
        sh.default_row_height = 0.0;
        sh.print.print_area = Some(RangeRef { start: CellRef::new(0, 0), end: CellRef::new(u32::MAX, u32::MAX) });
        let lay = layout_sheet(&wb, 0, &PrintOptions::default(), None).unwrap();
        assert_eq!((lay.area.end.row, lay.area.end.col), (MAX_ROWS - 1, MAX_COLS - 1));
        assert!(lay.pages.len() <= MAX_PAGES);
    }
}
