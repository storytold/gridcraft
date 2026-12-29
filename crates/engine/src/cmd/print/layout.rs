use super::draw::cell_look;
use super::header_footer::HF_FIXED_SIDE_MARGIN;
use super::text::{PAD_PX, cell_print_text_override, empty_for_overflow, font_for, wrap_lines};
use super::{
    Anchor, CellRef, Font, HAlign, Json, MAX_COLS, MAX_PAGES, MAX_ROWS, Orientation, PX_TO_PT, PageOrder, PrintSettings, RangeRef, Result, Sheet,
    TextDirection, Value, Visibility, Workbook, bad, bool_param, split_sheet, str_param,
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
    /// The page range (File › Print's Pages … to …): 1-based page numbers counted over the
    /// whole job in sheet order. `None` = from the first page, to the last.
    pub from: Option<usize>,
    pub to: Option<usize>,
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
        let (from, to) = (page_param(p, "from", cmd)?, page_param(p, "to", cmd)?);
        Ok(PrintOptions { all_sheets, ranges, fit_to_page: bool_param(p, "fitToPage"), from, to })
    }

    /// The first and last page that print out of a job of `total` pages (1-based, inclusive),
    /// as Excel measures them: `from` after the last page is an error (nothing to print), `to`
    /// past the last page stops at the last page, and `from` greater than `to` prints the pages
    /// between them (3 to 2 prints pages 2 and 3).
    pub(super) fn page_span(&self, total: usize, cmd: &str) -> Result<(usize, usize)> {
        let span = craft_pages::range::print_page_span(total, self.from, self.to).map_err(|first| {
            let pages = if total == 1 { "1 page".to_string() } else { format!("{total} pages") };
            bad(cmd, format!("nothing to print: the job has {pages} and the page range starts at page {first}"))
        })?;
        Ok((span.start + 1, span.end))
    }
}

/// A page-number param (`from`, `to`): a whole number from 1, as a number or as text. Absent,
/// `null` or empty text means no bound.
fn page_param(p: &Json, key: &str, cmd: &str) -> Result<Option<usize>> {
    let n = match p.get(key) {
        None | Some(Json::Null) => return Ok(None),
        Some(Json::String(t)) if t.trim().is_empty() => return Ok(None),
        Some(Json::String(t)) => t.trim().parse::<u64>().ok(),
        // 2.0 is a whole number; 2.5, -1 and 0 are not page numbers.
        Some(Json::Number(n)) => n.as_u64().or_else(|| n.as_f64().filter(|v| v.fract() == 0.0 && *v >= 1.0).map(|v| v as u64)),
        Some(_) => None,
    };
    match n {
        Some(n) if n >= 1 => Ok(Some(usize::try_from(n).unwrap_or(usize::MAX))),
        _ => Err(bad(cmd, format!("`{key}` must be a page number from 1, not {}", p.get(key).map(Json::to_string).unwrap_or_default()))),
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

/// The fit-to-page setting in effect: the command option overrides the sheet's own, and a
/// zero-by-zero pair (which XLSX import can write) disables fitting like `fit_to_page: false`.
fn effective_fit(opt: Option<bool>, sheet: Option<(u16, u16)>) -> Option<(u16, u16)> {
    match opt {
        Some(true) => Some((1, 1)),
        Some(false) => None,
        None => sheet.filter(|(w, h)| *w > 0 || *h > 0),
    }
}

/// The range a sheet prints: its print area, else the used range grown to cover drawing
/// objects that print. `None` when there is nothing to print.
pub fn print_range(sh: &Sheet) -> Option<RangeRef> {
    print_range_with(sh, effective_fit(None, sh.print.fit_to).is_some())
}

/// [`print_range`] with the effective fit-to-page setting the command resolved (the option can
/// override the sheet's own setting).
/// Whether the shape's projected zero-depth card replaces its flat face: the anchor itself is
/// then not painted.
/// Render scale factor k for a fitted page: the renderer may shrink to 10%, where point-based
/// sizes cover the most sheet pixels.
fn fit_k(k: f64, fit_to_page: bool) -> f64 {
    if fit_to_page { f64::from(PX_TO_PT) * 0.1 } else { k }
}

/// Candidate render-scale k values a fitted page can paint at (from 10% to 100%); a sheet without
/// fitting paints at its one configured scale.
fn effect_ks(k: f64, fit_to_page: bool) -> ([f64; 2], usize) {
    if fit_to_page { ([fit_k(k, fit_to_page), f64::from(PX_TO_PT)], 2) } else { ([k, k], 1) }
}

/// The shadow's sheet-pixel reach: each candidate scale converts its own page-point offset, so the
/// configured print scale is never mixed with the smallest fitted scale. The fixed 0.5 pt minimum
/// covers the most sheet pixels at 10%; the proportional part has the same sheet size at any scale.
fn shadow_reach_sheet(size: f32, k: f64, fit_to_page: bool) -> f64 {
    let (ks, n) = effect_ks(k, fit_to_page);
    let mut best = 0.0f64;
    for &k_s in &ks[..n] {
        best = best.max((f64::from(size) * 0.06).max(0.5 / k_s));
    }
    best
}

/// The outline's sheet-pixel half-reach at each candidate render scale, keeping the sign-specific
/// clamp (a hollow WordArt strokes its letters, offset copies use half the width).
/// Resolved visible outline stroke radius in sheet pixels at the worst candidate render scale.
fn stroke_half_sheet(shp: &gridcraft_model::Shape, k: f64, fit_to_page: bool) -> f64 {
    if shp.format.no_line || matches!(shp.line, gridcraft_model::Color::Auto) {
        return 0.0;
    }
    let (ks, n) = effect_ks(k, fit_to_page);
    let mut best = 0.0f64;
    for &k_s in &ks[..n] {
        let render_scale = (k_s / f64::from(PX_TO_PT)) as f32;
        let width = shp.format.stroke_width_pt().map_or((0.75 * k_s as f32).max(0.25), |w| (w as f32 * render_scale).max(0.25));
        best = best.max(f64::from(width) / 2.0 / k_s);
    }
    best
}

fn outline_half_sheet(ow: f32, hollow: bool, k: f64, fit_to_page: bool) -> f64 {
    let (ks, n) = effect_ks(k, fit_to_page);
    let mut best = 0.0f64;
    for &k_s in &ks[..n] {
        let render_scale = (k_s / f64::from(PX_TO_PT)) as f32;
        let half_page =
            if hollow { f64::from((ow * render_scale).clamp(0.25, 20.0)) / 2.0 } else { f64::from((ow * render_scale / 2.0).clamp(0.25, 20.0)) };
        best = best.max(half_page / k_s);
    }
    best
}

fn replaces_flat_face(filled_card: bool, td: &gridcraft_model::Shape3d) -> bool {
    let turned = td.scene.as_ref().and_then(|sc| sc.camera.rotation.as_ref()).is_some_and(super::objects::effective_rotation);
    // The renderer drops the flat face for a camera-turned card at any depth or bevel.
    filled_card && turned
}

/// The widest line and total block height of a shape's text. A fitted no-wrap text measures at
/// both the largest scale (narrowest wrap limit, most lines) and the smallest fitted scale
/// (widest wrap limit, widest line), so the bounds keep both extents.
fn text_extent(text: &str, font: Font, size: f32, width: f32, no_wrap: bool, k: f64, fit_to_page: bool) -> (f32, f32) {
    let wraps: Vec<f32> = if no_wrap {
        let at_scale_1 = 1_000_000.0 / f64::from(PX_TO_PT) as f32;
        if fit_to_page { vec![at_scale_1, 1_000_000.0 / fit_k(k, fit_to_page) as f32] } else { vec![1_000_000.0 / k as f32] }
    } else {
        vec![(width - 4.0).max(size)]
    };
    let (mut widest, mut lines) = (0.0f32, 0usize);
    for wrap in wraps {
        let wrapped: Vec<_> = wrap_lines(text, font, size, wrap, TextDirection::Auto).into_iter().take(500).collect();
        widest =
            widest.max(wrapped.iter().map(|l| gridcraft_pdf::text_width_with_direction(font, size, &l.text, l.direction)).fold(0.0f32, f32::max));
        lines = lines.max(wrapped.len());
    }
    (widest, lines as f32 * size * 1.2)
}

/// Measured text bounds of a shape without 3-D formatting (wrapped or no-wrap), under its own
/// rotation and the right-to-left mirror.
fn flat_text_bounds(
    s: &gridcraft_model::Shape,
    (x, y, w, h): (f64, f64, f64, f64),
    k: f64,
    fit_to_page: bool,
    rtl: bool,
) -> Option<(f64, f64, f64, f64)> {
    if s.text.is_empty() {
        return None;
    }
    let fm = &s.format;
    let size = fm.font_size.unwrap_or(11.0).clamp(1.0, 4000.0) * (4.0 / 3.0);
    let font = Font::styled(Font::family_for(fm.font.as_deref().unwrap_or("")), fm.bold, fm.italic);
    let (widest, height) = text_extent(&s.text, font, size, w as f32, fm.no_wrap, k, fit_to_page);
    let shadow = if fm.text_shadow.is_some() { shadow_reach_sheet(size, k, fit_to_page) } else { 0.0 };
    let outline = fm.text_outline;
    let half = outline.map_or(0.0, |(_, sw)| outline_half_sheet(sw, false, k, fit_to_page));
    let text_box = s.kind == gridcraft_model::ShapeKind::TextBox;
    let align = fm.align.unwrap_or(if text_box { gridcraft_model::ShapeTextAlign::Left } else { gridcraft_model::ShapeTextAlign::Center });
    let anchor = fm.anchor.unwrap_or(if text_box { gridcraft_model::ShapeTextAnchor::Top } else { gridcraft_model::ShapeTextAnchor::Middle });
    let left = match (align, rtl) {
        (gridcraft_model::ShapeTextAlign::Center, _) => x + (w - f64::from(widest)) / 2.0,
        (gridcraft_model::ShapeTextAlign::Left, false) | (gridcraft_model::ShapeTextAlign::Right, true) => x + 2.0,
        (gridcraft_model::ShapeTextAlign::Right, false) | (gridcraft_model::ShapeTextAlign::Left, true) => x + w - 2.0 - f64::from(widest),
    };
    let top = match anchor {
        gridcraft_model::ShapeTextAnchor::Top => y + 2.0,
        gridcraft_model::ShapeTextAnchor::Middle => y + (h - f64::from(height)) / 2.0,
        gridcraft_model::ShapeTextAnchor::Bottom => y + h - 2.0 - f64::from(height),
    };
    let (left, top) = (left - half - if rtl { shadow } else { 0.0 }, top - half);
    let (widest, height) = (f64::from(widest) + half * 2.0 + shadow, f64::from(height) + half * 2.0 + shadow);
    let angle = if s.rotation.is_finite() { f64::from(s.rotation.to_radians()) } else { 0.0 };
    let (sn, cs) = angle.sin_cos();
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let mut b = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in [[left, top], [left + widest, top], [left + widest, top + height], [left, top + height]] {
        let (mx, my) = if rtl { (-p[0], p[1]) } else { (p[0], p[1]) };
        let (pcx, pcy) = if rtl { (-cx, cy) } else { (cx, cy) };
        let (dx, dy) = (mx - pcx, my - pcy);
        let (qx, qy) = (pcx + dx * cs - dy * sn, pcy + dx * sn + dy * cs);
        let (qx, qy) = if rtl { (-qx, qy) } else { (qx, qy) };
        b = (b.0.min(qx), b.1.min(qy), b.2.max(qx), b.3.max(qy));
    }
    Some(b)
}

/// Bounds of the flat face: the anchor rectangle under the shape rotation alone (mirrored for
/// right-to-left). A projected zero-depth card replaces it, so it contributes nothing.
fn flat_face_bounds(replaces_flat: bool, rtl: bool, angle: f64, (cx, cy): (f64, f64), (x, y, w, h): (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    if replaces_flat {
        return (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    }
    let (sn, cs) = angle.sin_cos();
    let turn = |[px, py]: [f64; 2]| -> [f64; 2] {
        let (mx, my) = if rtl { (-px, py) } else { (px, py) };
        let (pcx, pcy) = if rtl { (-cx, cy) } else { (cx, cy) };
        let (dx, dy) = (mx - pcx, my - pcy);
        let (qx, qy) = (pcx + dx * cs - dy * sn, pcy + dx * sn + dy * cs);
        if rtl { [-qx, qy] } else { [qx, qy] }
    };
    let (mut x0, mut y0, mut x1, mut y1) = (x, y, x + w, y + h);
    for p in [[x, y], [x + w, y], [x + w, y + h], [x, y + h]] {
        let [px, py] = turn(p);
        x0 = x0.min(px);
        y0 = y0.min(py);
        x1 = x1.max(px);
        y1 = y1.max(py);
    }
    (x0, y0, x1, y1)
}

pub fn print_range_with(sh: &Sheet, fit_to_page: bool) -> Option<RangeRef> {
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
    if r.is_none() && has_objects {
        r = Some(RangeRef::new(CellRef::new(0, 0), CellRef::new(0, 0)));
    }
    if let Some(objects) = object_bounds(sh, fit_to_page) {
        r = Some(r.map_or(objects, |u| u.union(&objects)));
    }
    r
}

/// Grows the painted range with a sheet-pixel box.
fn grow(sh: &Sheet, r: &mut Option<RangeRef>, x0: f64, y0: f64, x1: f64, y1: f64) {
    let ar = RangeRef::new(CellRef::new(sh.row_at(y0), sh.col_at(x0)), CellRef::new(sh.row_at(y1.max(y0)), sh.col_at(x1.max(x0))));
    *r = Some(r.map_or(ar, |u| u.union(&ar)));
}

/// Grows the painted range with an object's anchor box.
fn grow_anchor(sh: &Sheet, r: &mut Option<RangeRef>, a: &Anchor) {
    let x = sh.col_left(a.cell.col) + a.dx as f64;
    let y = sh.row_top(a.cell.row) + a.dy as f64;
    let end = CellRef::new(sh.row_at(y + a.height.max(0.0) as f64), sh.col_at(x + a.width.max(0.0) as f64));
    let ar = RangeRef::new(a.cell, end);
    *r = Some(r.map_or(ar, |u| u.union(&ar)));
}

/// Grows the painted range with a flat (non-3-D) shape: its anchor and its measured text.
fn grow_flat_shape(sh: &Sheet, r: &mut Option<RangeRef>, s: &gridcraft_model::Shape, rect: (f64, f64, f64, f64), k: f64, fit_to_page: bool) {
    grow_anchor(sh, r, &s.anchor);
    if let Some((x0, y0, x1, y1)) = flat_text_bounds(s, rect, k, fit_to_page, sh.right_to_left) {
        grow(sh, r, x0, y0, x1, y1);
    }
}

/// The painted bounds of every floating object (charts, pictures and shapes, including text
/// overflow, projection and extrusion reach), without the sheet's data cells.
fn object_bounds(sh: &Sheet, fit_to_page: bool) -> Option<RangeRef> {
    let mut r: Option<RangeRef> = None;
    for c in &sh.charts {
        grow_anchor(sh, &mut r, &c.anchor);
    }
    for i in &sh.images {
        grow_anchor(sh, &mut r, &i.anchor);
    }
    // A 3-D card paints outside its anchor — camera projection, shape rotation and extrusion
    // reach: paginate over that extent too, or the automatic body would clip a part the physical
    // page has room for. Only WordArt and text boxes paint a card; other 3-D kinds print flat.
    let scale = f32::from(sh.print.scale.max(10)) / 100.0;
    let k = f64::from(PX_TO_PT * scale);
    for s in &sh.shapes {
        let (x, y) = (sh.col_left(s.anchor.cell.col) + s.anchor.dx as f64, sh.row_top(s.anchor.cell.row) + s.anchor.dy as f64);
        let (w, h) = (f64::from(s.anchor.width.max(0.0)), f64::from(s.anchor.height.max(0.0)));
        // An equation's `text` is LaTeX source; it paints its cached layout (or clipped source
        // fallback) inside the anchor, so only the anchor bounds hold a page.
        if s.kind == gridcraft_model::ShapeKind::Equation {
            grow_anchor(sh, &mut r, &s.anchor);
            continue;
        }
        let Some(td) = &s.format.three_d else {
            grow_flat_shape(sh, &mut r, s, (x, y, w, h), k, fit_to_page);
            continue;
        };
        // A projected zero-depth card without a bevel replaces the flat face: the anchor itself
        // is not painted, so it does not hold a page.
        let card_kind = matches!(s.kind, gridcraft_model::ShapeKind::WordArt | gridcraft_model::ShapeKind::TextBox);
        let filled_card = card_kind && (!matches!(s.fill, gridcraft_model::Color::Auto) || !s.format.text_box_frame(s.kind));
        let replaces_flat = replaces_flat_face(filled_card, td);
        if !replaces_flat {
            grow_anchor(sh, &mut r, &s.anchor);
        }
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        // Only WordArt and text boxes paint a projected card; every other kind prints flat, so
        // its camera rotation must not move or widen the page bounds.
        let rot = card_kind
            .then(|| td.scene.as_ref().and_then(|sc| sc.camera.rotation.as_ref()).filter(|rot| super::objects::effective_rotation(rot)))
            .flatten();
        let angle = if s.rotation.is_finite() { f64::from(s.rotation.to_radians()) } else { 0.0 };
        let (sn, cs) = angle.sin_cos();
        let rtl = sh.right_to_left;
        // The renderer mirrors a right-to-left anchor into page coordinates, projects and rotates
        // there, and the page displays the result: bounds follow the same pipeline instead of an
        // approximate sign flip (the camera's shear does not survive one).
        let project = |[px, py]: [f64; 2]| -> [f64; 2] {
            let (mx, my) = if rtl { (-px, py) } else { (px, py) };
            let (pcx, pcy) = if rtl { (-cx, cy) } else { (cx, cy) };
            let [qx, qy] = match rot {
                Some(r) => super::objects::rotate_card([mx as f32, my as f32], [pcx as f32, pcy as f32], (r.x, r.y, r.z)).map(f64::from),
                None => [mx, my],
            };
            let (dx, dy) = (qx - pcx, qy - pcy);
            let (qx, qy) = (pcx + dx * cs - dy * sn, pcy + dx * sn + dy * cs);
            if rtl { [-qx, qy] } else { [qx, qy] }
        };
        let (mut x0, mut y0, mut x1, mut y1) = flat_face_bounds(replaces_flat, rtl, angle, (cx, cy), (x, y, w, h));
        // An empty shape without a card paints its flat frame alone, so its camera projection
        // adds nothing beyond the flat corners above.
        if s.text.is_empty() && !filled_card {
            if x0.is_finite() {
                grow(sh, &mut r, x0, y0, x1, y1);
            }
            continue;
        }
        for p in [[x, y], [x + w, y], [x + w, y + h], [x, y + h]] {
            let [qx, qy] = project(p);
            x0 = x0.min(qx);
            y0 = y0.min(qy);
            x1 = x1.max(qx);
            y1 = y1.max(qy);
        }
        // Only content the renderer paints expands the page: a card (a fill, or a frame form) or
        // glyphs for a fill-less WordArt. An empty fill-less extrusion paints nothing.
        let card = filled_card;
        // The renderer draws the extrusion in page units (`height * scale`); sheet pixels are
        // that divided by k, and only the kinds it extrudes reserve it.
        // The edit command accepts depths through 1584 pt; an imported extreme beyond that is
        // capped for pagination so one object cannot consume the whole page allowance.
        let depth = if card_kind { f64::from(td.format.extrusion_height.unwrap_or(6.0).clamp(0.0, 1584.0)) * f64::from(scale) / k } else { 0.0 };
        let (bx0, by0, bx1, by1) = (x0, y0, x1, y1);
        let (gx, gy, gw, gh);
        // Unwrapped text paints past the anchor: the page must keep the measured box.
        if !s.text.is_empty() {
            let fm = &s.format;
            // Sheet pixels: the renderer's page-point size divided by k, so scale cancels.
            let size = fm.font_size.unwrap_or(11.0).clamp(1.0, 4000.0) * (4.0 / 3.0);
            let font = Font::styled(Font::family_for(fm.font.as_deref().unwrap_or("")), fm.bold, fm.italic);
            let (widest, height) = text_extent(&s.text, font, size, w as f32, fm.no_wrap, k, fit_to_page);
            // The shadow paints down and right; the outline paints symmetrically. Both are
            // measured in the renderer's page points and converted to sheet pixels at the same
            // candidate render scale, keeping the widest effect over 10%..100%.
            let shadow = if fm.text_shadow.is_some() { shadow_reach_sheet(size, k, fit_to_page) } else { 0.0 };
            let outline = fm.text_outline.or_else(|| {
                (s.kind == gridcraft_model::ShapeKind::WordArt && s.format.three_d.is_some() && !s.format.outline_removed)
                    .then_some((gridcraft_model::Color::Rgb(0x1F3864), 1.5))
            });
            let hollow = s.kind == gridcraft_model::ShapeKind::WordArt && s.format.three_d.is_some() && outline.is_some();
            let outline_half = outline.map_or(0.0, |(_, w)| outline_half_sheet(w, hollow, k, fit_to_page));
            let (pre_half, post_half) = if hollow { (0.0, outline_half) } else { (outline_half, 0.0) };
            let text_box = s.kind == gridcraft_model::ShapeKind::TextBox;
            let align = fm.align.unwrap_or(if text_box { gridcraft_model::ShapeTextAlign::Left } else { gridcraft_model::ShapeTextAlign::Center });
            let anchor = fm.anchor.unwrap_or(if text_box { gridcraft_model::ShapeTextAnchor::Top } else { gridcraft_model::ShapeTextAnchor::Middle });
            let pad = 2.0;
            // The renderer aligns inside the mirrored anchor, so on a right-to-left sheet the
            // page-left and page-right alignments swap in sheet coordinates.
            let left = match (align, sh.right_to_left) {
                (gridcraft_model::ShapeTextAlign::Center, _) => x + (w - f64::from(widest)) / 2.0,
                (gridcraft_model::ShapeTextAlign::Left, false) | (gridcraft_model::ShapeTextAlign::Right, true) => x + pad,
                (gridcraft_model::ShapeTextAlign::Right, false) | (gridcraft_model::ShapeTextAlign::Left, true) => x + w - pad - f64::from(widest),
            };
            let top = match anchor {
                gridcraft_model::ShapeTextAnchor::Top => y + pad,
                gridcraft_model::ShapeTextAnchor::Middle => y + (h - f64::from(height)) / 2.0,
                gridcraft_model::ShapeTextAnchor::Bottom => y + h - pad - f64::from(height),
            };
            // A right-to-left sheet mirrors the shadow's +x offset: it paints the sheet-left side.
            let (left, top) = (left - pre_half - if sh.right_to_left { shadow } else { 0.0 }, top - pre_half);
            let (widest, height) = (f64::from(widest) + pre_half * 2.0 + shadow, f64::from(height) + pre_half * 2.0 + shadow);
            let corners = [[left, top], [left + widest, top], [left + widest, top + height], [left, top + height]];
            let (mut tx0, mut ty0, mut tx1, mut ty1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
            for p in corners {
                let [qx, qy] = project(p);
                tx0 = tx0.min(qx);
                ty0 = ty0.min(qy);
                tx1 = tx1.max(qx);
                ty1 = ty1.max(qy);
            }
            if post_half > 0.0 {
                // PDF text matrices do not scale a graphics-state line width: the hollow stroke
                // keeps its page-space radius after projection.
                tx0 -= post_half;
                ty0 -= post_half;
                tx1 += post_half;
                ty1 += post_half;
            }
            x0 = x0.min(tx0);
            y0 = y0.min(ty0);
            x1 = x1.max(tx1);
            y1 = y1.max(ty1);
        }
        // The shared extruder offsets the back face by (0.35 * depth, depth) in page space, then
        // the shape's own rotation and right-to-left mirror apply. A top bevel rim is inset.
        let rotate = |dx: f64, dy: f64| -> (f64, f64) { (dx * cs - dy * sn, dx * sn + dy * cs) };
        if card {
            // The card extrudes; overflowing text does not, so only the card bounds expand.
            let (pgx, pgy) = rotate(depth * 0.35, depth);
            let (gdx, gdy) = if rtl { (-pgx, pgy) } else { (pgx, pgy) };
            let frame_half = if replaces_flat { stroke_half_sheet(s, k, fit_to_page) } else { 0.0 };
            // Only the front boundary is stroked; the extrusion back edge stays unstroked.
            let (cx0, cy0) = (bx0.min(bx0 + gdx).min(bx0 - frame_half), by0.min(by0 + gdy).min(by0 - frame_half));
            let (cx1, cy1) = (bx1.max(bx1 + gdx).max(bx1 + frame_half), by1.max(by1 + gdy).max(by1 + frame_half));
            gx = cx0.min(x0);
            gy = cy0.min(y0);
            gw = cx1.max(x1) - gx;
            gh = cy1.max(y1) - gy;
        } else if card_kind && !s.text.is_empty() && (depth > 0.0 || td.format.bevel_top.is_some()) {
            // Offsets paint in page coordinates and mirror with the sheet: rotate by the
            // renderer's angle first, then reflect the x component.
            let (pgx, pgy) = rotate(depth * 0.35, depth);
            let (gdx, gdy) = if rtl { (-pgx, pgy) } else { (pgx, pgy) };
            // Fit-to-page can shrink the render scale to 10%, where a 4 pt rim covers the most
            // sheet pixels; reserve that worst case only when fitting, and the configured scale
            // otherwise. No bevel paints no rim.
            let rim = if td.format.bevel_top.is_some() { 4.0 / fit_k(k, fit_to_page) } else { 0.0 };
            let (prx, pry) = rotate(-rim, -1.2 * rim);
            let (rdx, rdy) = if rtl { (-prx, pry) } else { (prx, pry) };
            let (px0, py0) = (x0 + ddx_min(gdx) + ddx_min(rdx), y0 + ddx_min(gdy) + ddx_min(rdy));
            let (px1, py1) = (x1 + ddx_max(gdx) + ddx_max(rdx), y1 + ddx_max(gdy) + ddx_max(rdy));
            gx = px0;
            gy = py0;
            gw = px1 - px0;
            gh = py1 - py0;
        } else {
            // No extrusion reach: keep the measured text/flat bounds gathered above.
            gx = x0;
            gy = y0;
            gw = x1 - x0;
            gh = y1 - y0;
        }
        let ar = RangeRef::new(CellRef::new(sh.row_at(gy), sh.col_at(gx)), CellRef::new(sh.row_at(gy + gh.max(0.0)), sh.col_at(gx + gw.max(0.0))));
        r = Some(r.map_or(ar, |u| u.union(&ar)));
    }
    r
}

/// The negative part of an offset (0 when it moves right/down).
fn ddx_min(d: f64) -> f64 {
    d.min(0.0)
}

/// The positive part of an offset (0 when it moves left/up).
fn ddx_max(d: f64) -> f64 {
    d.max(0.0)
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

/// The start of the band containing `target`, computed like [`bands`] without materialising the
/// bands before it. Work is bounded by the grid rows scanned and the breaks visited, never by the
/// number of output pages.
fn band_of(start: u32, target: u32, size: impl Fn(u32) -> f32, avail: impl Fn(u32) -> f32, breaks: &[u32]) -> u32 {
    let mut cur = start;
    let mut used = 0.0f32;
    let mut room = avail(start);
    let mut bi = 0usize;
    while bi < breaks.len() && breaks[bi] <= start {
        bi += 1;
    }
    let mut line = start;
    loop {
        let sz = size(line);
        while bi < breaks.len() && breaks[bi] < line {
            bi += 1;
        }
        let manual = line > cur && bi < breaks.len() && breaks[bi] == line;
        if line > cur && (manual || used + sz > room + 0.01) {
            cur = line;
            used = 0.0;
            room = avail(line);
        }
        if line == target {
            break;
        }
        used += sz;
        line += 1;
    }
    cur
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
    let fit = effective_fit(opts.fit_to_page, st.fit_to);
    let area = match range_override {
        Some(r) => trim_full(sh, r),
        None => print_range_with(sh, fit.is_some()).map(|r| grow_for_overflow(wb, si, sh, r)).unwrap_or(RangeRef::cell(CellRef::new(0, 0))),
    };
    // A print area from a file or JSON can name coordinates past the grid; pagination walks every
    // line of the area (zero-height rows never fill a band), so it is held to the grid first.
    let mut area = RangeRef::new(
        CellRef::new(area.start.row.min(MAX_ROWS - 1), area.start.col.min(MAX_COLS - 1)),
        CellRef::new(area.end.row.min(MAX_ROWS - 1), area.end.col.min(MAX_COLS - 1)),
    );
    let title_rows = title_span(st.title_rows, MAX_ROWS);
    let title_cols = title_span(st.title_cols, MAX_COLS);
    let digits = format!("{}", area.end.row + 1).len() as f32;
    let (heading_w, heading_h) = if st.headings { (10.0 + 7.0 * digits, sh.default_row_height.clamp(10.0, 60.0)) } else { (0.0, 0.0) };
    if range_override.is_none() && sh.print.print_area.is_none() && sh.used_range().is_none() && !sh.print.draft {
        let has_objects = !sh.charts.is_empty() || !sh.images.is_empty() || !sh.shapes.is_empty();
        if has_objects && let Some(painted) = object_bounds(sh, fit.is_some()) {
            // An object-only sheet seeds its automatic range at A1 so anchors keep their cell, but
            // counting every blank leading page can exhaust the shared page budget before the
            // first object (fit-to-page included). Start at the page band holding the first
            // painted content instead: the band's origin is unchanged, so the object keeps its
            // offset within its page. A fitted page seeds the band search at its largest scale
            // (1.0) so trimming spans at most one page and the object stays in the fitted output.
            let (aw, ah) = ((pw - margins[0] - margins[1]).max(36.0), (ph - margins[2] - margins[3]).max(36.0));
            let print_scale = (st.scale.clamp(10, 400) as f32) / 100.0;
            let k_seed = if fit.is_some() { f64::from(PX_TO_PT) } else { f64::from(PX_TO_PT * print_scale) };
            let (aw, ah) = (aw / k_seed as f32, ah / k_seed as f32);
            let (br, bc) = if fit.is_none() {
                let mut rb = st.row_breaks.clone();
                rb.sort_unstable();
                let mut cb = st.col_breaks.clone();
                cb.sort_unstable();
                (rb, cb)
            } else {
                (Vec::new(), Vec::new())
            };
            let row_title_total: f32 = title_rows.map(|(a, b)| (a..=b).map(|r| sh.row_height(r)).sum()).unwrap_or(0.0);
            let col_title_total: f32 = title_cols.map(|(a, b)| (a..=b).map(|c| sh.col_width(c)).sum()).unwrap_or(0.0);
            let title_h = |start: u32| -> f32 {
                match title_rows {
                    Some((a, b)) if a < start => {
                        if start > b {
                            row_title_total
                        } else {
                            (a..=start - 1).map(|r| sh.row_height(r)).sum()
                        }
                    }
                    _ => 0.0,
                }
            };
            let title_w = |start: u32| -> f32 {
                match title_cols {
                    Some((a, b)) if a < start => {
                        if start > b {
                            col_title_total
                        } else {
                            (a..=start - 1).map(|c| sh.col_width(c)).sum()
                        }
                    }
                    _ => 0.0,
                }
            };
            let row = painted.start.row.clamp(area.start.row, area.end.row);
            let col = painted.start.col.clamp(area.start.col, area.end.col);
            let row_start = band_of(area.start.row, row, |r| sh.row_height(r), |start| (ah - heading_h - title_h(start)).max(1.0), &br);
            let col_start = band_of(area.start.col, col, |c| sh.col_width(c), |start| (aw - heading_w - title_w(start)).max(1.0), &bc);
            area = RangeRef::new(CellRef::new(row_start, col_start), area.end);
        }
    }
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
