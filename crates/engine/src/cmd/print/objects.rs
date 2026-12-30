use super::draw::{Block, PdfMeasure, Xf, draw_prims, rgb_of};
use super::text::wrap_lines;
use super::{Anchor, CellRef, Font, Page, Point, RangeRef, Rect, ShapeKind, Sheet, TextDirection, Value, Workbook};
use gridcraft_model::{ShapeTextAlign, ShapeTextAnchor};
use gridcraft_pdf::Affine;
use std::borrow::Cow;
use std::collections::hash_map::Entry;

/// A decoded picture: RGBA pixels, width, height.
type Decoded = (Vec<u8>, u32, u32);

/// Most bytes of decoded pictures one render memoizes; a picture decoded past it is used once
/// and dropped (and decoded again on the next page that prints it).
const MAX_PIC_CACHE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum PicKey {
    /// A floating picture: sheet index and position in `Sheet::images`.
    Floating(usize, usize),
    /// A cell picture: sheet index, cell and the thumbnail size it is decoded at.
    Cell(usize, CellRef, u32, u32),
}

/// Decoded pictures reused across the pages (and repeated title rows) that print them, so a
/// picture is decoded once per render instead of once per page (#2389).
#[derive(Default)]
pub(super) struct PicCache {
    map: std::collections::HashMap<PicKey, Option<Decoded>>,
    /// Bytes of pixels in `map`.
    bytes: u64,
    /// Laid-out charts (with their [`chart_cost`](super::chart_cost)) keyed by (sheet, chart),
    /// rendered once however many pages they touch. Only charts that can still be drawn are kept.
    pub(super) charts: std::collections::HashMap<(usize, usize), (Vec<gridcraft_chart::Prim>, usize)>,
    /// Charts too big for what was left of the budget: never drawn, so not rendered again.
    pub(super) rejected_charts: std::collections::HashSet<(usize, usize)>,
    /// Chart cost units emitted so far. Each page a chart touches gets its own copy in the PDF,
    /// so a workbook-controlled anchor over thousands of pages would multiply them without bound.
    pub(super) chart_prims: usize,
    /// Charts prepared for the label reservation but not yet charged for this page.
    prepared: std::collections::HashSet<(usize, usize)>,
    /// Cost of the prepared charts, counted against the budget until they are charged.
    prepared_cost: usize,
}

impl PicCache {
    /// The decoded picture for `key`, running `decode` the first time. A failed decode is
    /// remembered too; a decode that does not fit in the cache is returned without being kept.
    fn get(&mut self, key: PicKey, decode: impl FnOnce() -> Option<Decoded>) -> Option<Cow<'_, Decoded>> {
        let slot = match self.map.entry(key) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let decoded = decode();
                let size = decoded.as_ref().map_or(0, |d| d.0.len() as u64);
                if self.bytes.saturating_add(size) > MAX_PIC_CACHE_BYTES {
                    return decoded.map(Cow::Owned);
                }
                self.bytes = self.bytes.saturating_add(size);
                e.insert(decoded)
            }
        };
        slot.as_ref().map(Cow::Borrowed)
    }

    /// Prepares the chart's primitives without charging the page budget: the reservation pass
    /// reads their label text, and the drawing pass charges the chart exactly once.
    pub(super) fn chart_prepare(
        &mut self,
        key: (usize, usize),
        render: impl FnOnce() -> Vec<gridcraft_chart::Prim>,
    ) -> Option<&[gridcraft_chart::Prim]> {
        if self.rejected_charts.contains(&key) {
            return None;
        }
        if self.prepared.contains(&key) {
            return Some(&self.charts.get(&key)?.0);
        }
        let (prims, cost) = match self.charts.remove(&key) {
            Some(cached) => cached,
            None => {
                let prims = render();
                let cost = super::chart_cost(&prims);
                (prims, cost)
            }
        };
        if self.chart_prims.saturating_add(self.prepared_cost).saturating_add(cost) > super::MAX_CHART_PRIMS {
            self.rejected_charts.insert(key);
            return None;
        }
        self.prepared_cost = self.prepared_cost.saturating_add(cost);
        self.prepared.insert(key);
        Some(&self.charts.entry(key).or_insert((prims, cost)).0)
    }

    /// The chart's primitives for one more page, or `None` once they no longer fit
    /// [`MAX_CHART_PRIMS`](super::MAX_CHART_PRIMS). `render` runs at most once per chart; a chart
    /// that doesn't fit is dropped at once and remembered, so its vectors are never retained.
    pub(super) fn chart(&mut self, key: (usize, usize), render: impl FnOnce() -> Vec<gridcraft_chart::Prim>) -> Option<&[gridcraft_chart::Prim]> {
        if self.rejected_charts.contains(&key) {
            return None;
        }
        let (prims, cost) = match self.charts.remove(&key) {
            Some(cached) => cached,
            None => {
                let prims = render();
                let cost = super::chart_cost(&prims);
                (prims, cost)
            }
        };
        if self.prepared.remove(&key) {
            self.prepared_cost = self.prepared_cost.saturating_sub(cost);
        }
        if self.chart_prims.saturating_add(cost) > super::MAX_CHART_PRIMS {
            self.rejected_charts.insert(key);
            return None;
        }
        self.chart_prims += cost;
        Some(&self.charts.entry(key).or_insert((prims, cost)).0)
    }
}

/// Whether a picture decoded into at most `max_w`×`max_h` pixels can still be kept by the PDF.
/// The document's image room only shrinks while it is built, so a picture refused here would be
/// refused on every later page too and is not decoded at all.
fn fits(room: u64, max_w: u32, max_h: u32) -> bool {
    u64::from(max_w).saturating_mul(u64::from(max_h)).saturating_mul(4) <= room
}

/// Cell pictures fit the current cell (or merged-cell) rectangle without changing aspect ratio.
/// `at` (sheet index and cell) keys the decode in `pics`.
pub(super) fn draw_cell_picture(pg: &mut Page, pics: &mut PicCache, at: (usize, CellRef), data: &[u8], rect: (f32, f32, f32, f32), k: f32) {
    let (x, y, w, h) = rect;
    let pad = 2.0 * k;
    let (w, h) = ((w - 2.0 * pad).max(0.0), (h - 2.0 * pad).max(0.0));
    if w <= 0.0 || h <= 0.0 || data.len() > 16 * 1024 * 1024 {
        return;
    }
    let Some((iw, ih)) = crate::io::image_size(data) else { return };
    if iw == 0 || ih == 0 || iw > 8192 || ih > 8192 || u64::from(iw) * u64::from(ih) > 16_000_000 {
        return;
    }
    let (tw, th) = (((w / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32, ((h / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32);
    let room = pg.image_room();
    let Some(image) = pics.get(PicKey::Cell(at.0, at.1, tw, th), || decode_cell_picture(data, tw, th, room)) else { return };
    let (px, px_w, px_h) = &*image;
    let fit = (w / iw as f32).min(h / ih as f32);
    let (pw, ph) = (iw as f32 * fit, ih as f32 * fit);
    pg.image_rgba(Rect::new(x + pad + (w - pw) / 2.0, y + pad + (h - ph) / 2.0, pw, ph), px, [*px_w, *px_h]);
}

/// Decodes a cell picture to RGBA scaled to fit `tw`×`th` pixels, unless the PDF has no `room`
/// left for it.
fn decode_cell_picture(data: &[u8], tw: u32, th: u32, room: u64) -> Option<Decoded> {
    if !fits(room, tw, th) {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(tw, th).to_rgba8();
    let (pw, ph) = (image.width(), image.height());
    Some((image.into_raw(), pw, ph))
}

/// Sheet pixel rectangle of an anchor.
/// Most source lines printed for an equation that has no layout.
pub(super) const MAX_FALLBACK_LINES: usize = 500;

/// The lines of `text` printed in place of an equation that has no layout: those of its first
/// `MAX_SOURCE_BYTES` (a longer source never lays out, and a file can carry megabytes) that fit a
/// frame `h` points tall at `line_h` points per line (at least the first), and never more than
/// [`MAX_FALLBACK_LINES`]. A single `pg.text` call would print every newline as `?`.
pub(super) fn fallback_lines(text: &str, h: f32, line_h: f32) -> impl Iterator<Item = &str> {
    let text = crate::cmd::equation::source_excerpt(text);
    let fit = h / line_h;
    let n = if fit >= MAX_FALLBACK_LINES as f32 {
        MAX_FALLBACK_LINES
    } else if fit >= 1.0 {
        fit as usize
    } else {
        1
    };
    text.lines().take(n)
}

pub(super) fn anchor_rect(sh: &Sheet, a: &Anchor) -> (f64, f64, f64, f64) {
    (sh.col_left(a.cell.col) + a.dx as f64, sh.row_top(a.cell.row) + a.dy as f64, a.width.max(0.0) as f64, a.height.max(0.0) as f64)
}

/// Decodes an embedded picture to RGBA, downscaled to at most `max_w`×`max_h` pixels, unless the
/// PDF has no `room` left for it.
fn decode_image(data: &[u8], max_w: u32, max_h: u32, room: u64) -> Option<Decoded> {
    let (w, h) = crate::io::image_size(data)?;
    if w == 0 || h == 0 || w as u64 * h as u64 > 60_000_000 || !fits(room, w.min(max_w.max(1)), h.min(max_h.max(1))) {
        return None;
    }
    let img = image::load_from_memory(data).ok()?;
    let img = if img.width() > max_w.max(1) || img.height() > max_h.max(1) { img.thumbnail(max_w.max(1), max_h.max(1)) } else { img };
    let rgba = img.to_rgba8();
    let (pw, ph) = (rgba.width(), rgba.height());
    Some((rgba.into_raw(), pw, ph))
}

/// Per-layout arguments drawing floating objects on one page.
pub(super) struct ObjectPass<'a, 'b> {
    pub(super) wb: &'a Workbook,
    pub(super) si: usize,
    pub(super) sh: &'a Sheet,
    pub(super) b: &'b Block<'a>,
    pub(super) pics: &'b mut PicCache,
    pub(super) hf_room: usize,
    pub(super) shape_bounds: &'b [(f64, f64, f64, f64)],
}

/// Draws charts, pictures, shapes and sparklines overlapping the body block of a page.
/// `pics` memoizes decoded pictures for the whole render (one page at a time draws each
/// picture again, but the decode happens once).
pub(super) fn draw_objects(pg: &mut Page, pass: ObjectPass<'_, '_>) {
    let ObjectPass { wb, si, sh, b, pics, hf_room, shape_bounds } = pass;
    let block = b.range();
    let (sx0, sy0) = (sh.col_left(block.start.col), sh.row_top(block.start.row));
    let (sx1, sy1) = (sh.col_left(block.end.col.saturating_add(1)), sh.row_top(block.end.row.saturating_add(1)));
    let (bx, by) = (b.xs.first().copied().unwrap_or(0.0), b.ys.first().copied().unwrap_or(0.0));
    let (bw, bh) = (b.xs.last().copied().unwrap_or(bx) - bx, b.ys.last().copied().unwrap_or(by) - by);
    // A line shape has no height by default (a horizontal line), and the canvas draws it; keep
    // those in print too, including when it lies exactly on a page band's top edge. Closed shapes
    // with a zero extent still contribute nothing and stay out.
    let visible = |r: (f64, f64, f64, f64), thin_line: bool| {
        let vertical = if thin_line { r.1 < sy1 && r.1 + r.3 >= sy0 } else { r.1 < sy1 && r.1 + r.3 > sy0 };
        r.2 > 0.0 && (r.3 > 0.0 || thin_line) && r.0 < sx1 && r.0 + r.2 > sx0 && vertical
    };
    let place = |r: (f64, f64, f64, f64)| {
        (b.text_x(bx + ((r.0 - sx0) as f32) * b.k, r.2 as f32 * b.k), by + ((r.1 - sy0) as f32) * b.k, r.2 as f32 * b.k, r.3 as f32 * b.k)
    };
    pg.save();
    pg.clip_rect(b.text_x(bx, bw), by, bw, bh);
    draw_sparklines(pg, wb, si, sh, b, block);
    for (imi, im) in sh.images.iter().enumerate() {
        let r = anchor_rect(sh, &im.anchor);
        if !visible(r, false) {
            continue;
        }
        let (x, y, w, h) = place(r);
        // About 150 dpi is plenty for print.
        let (mw, mh) = (((w / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32, ((h / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32);
        let room = pg.image_room();
        if let Some(decoded) = pics.get(PicKey::Floating(si, imi), || decode_image(&im.data, mw, mh, room)) {
            let (px, pw, ph) = &*decoded;
            pg.image_rgba(Rect::new(x, y, w, h), px, [*pw, *ph]);
        }
    }
    pg.restore();
    // Charts paint first: their labels are required output, and decorative 3-D copies must not
    // spend the stream budget a chart label needs.

    // Only a projected 3-D card may leave the print block; ordinary floating shapes stay inside
    // the body so they cannot paint over repeated title rows or the top margin.
    // Room the page must keep for required text: the front runs, drop shadows and outline copies
    // of every 3-D text shape. Decorative extrusion copies may only spend what is left after them,
    // so a later shape's front text still fits when earlier copies would otherwise exhaust the page.
    let mut reserve: usize = sh.shapes.iter().enumerate().fold(hf_room, |acc, (shape_index, shp)| {
        let r = anchor_rect(sh, &shp.anchor);
        // Only shapes the draw loop paints hold room; a culled shape never releases it. Reserve
        // the visible geometry as well as required text, so a later empty shape's polygon cannot
        // consume the room a required text run after it still needs.
        if !visible(shape_bounds[shape_index], matches!(shp.kind, ShapeKind::Line | ShapeKind::Arrow)) {
            return acc;
        }
        acc.saturating_add(required_text_room(shp, place(r).2, b.scale, b.k)).saturating_add(shape_geometry_room(shp))
    });
    // Charts paint after shapes, but their labels are required output: reserve their text
    // before any decorative depth copies can spend the shared stream budget.
    for (chi, ch) in sh.charts.iter().enumerate() {
        let r = anchor_rect(sh, &ch.anchor);
        if !visible(r, false) {
            continue;
        }
        let prims = pics.chart_prepare((si, chi), || {
            let data = gridcraft_chart::resolve(wb, si, ch);
            gridcraft_chart::render(ch, &data, r.2 as f32, r.3 as f32, &PdfMeasure)
        });
        if let Some(prims) = prims {
            // Both chart text and chart geometry share the page stream: reserve the geometry too.
            reserve = prims.iter().map(prim_room).fold(reserve, usize::saturating_add);
        }
    }
    for (shape_index, shp) in sh.shapes.iter().enumerate() {
        let r = anchor_rect(sh, &shp.anchor);
        // A camera rotation moves the painted card away from the anchor: cull by the painted
        // bounds, the same rectangle the reserve uses.
        if !visible(shape_bounds[shape_index], matches!(shp.kind, ShapeKind::Line | ShapeKind::Arrow)) {
            continue;
        }
        let (x, y, w, h) = place(r);
        if shp.kind == ShapeKind::Equation {
            // The body clip covers the equation; draw_shape installs its own body clip for the
            // flat face and text, and a page-width clip for a projected card's overhang.
            pg.save();
            pg.clip_rect(b.text_x(bx, bw), by, bw, bh);
            let ink = rgb_of(shp.line, wb).unwrap_or([0, 0, 0]);
            match shp.math.get(&shp.text) {
                Some(Ok(list)) => crate::cmd::equation::draw_pdf(pg, list, (x, y, w, h), crate::cmd::equation::PADDING * b.k, ink),
                _ => {
                    // No layout (the source does not parse, or the file was past the layout
                    // budget): the source, one text run per line, as many as the frame holds.
                    let line_h = 12.0 * b.scale;
                    // A long line stays inside the frame; this clip nests in the block's.
                    pg.save();
                    pg.clip_rect(x, y, w, h);
                    for (i, line) in fallback_lines(&shp.text, h, line_h).enumerate() {
                        pg.text(x + 2.0 * b.k, y + line_h * (i + 1) as f32, 10.0 * b.scale, Font::Courier, ink, line);
                    }
                    pg.restore();
                }
            }
            pg.restore();
            // The equation branch draws its own text: release the room reserved for it so later
            // shapes' decorative copies are not starved by a page that holds an equation.
            reserve = reserve.saturating_sub(required_text_room(shp, w, b.scale, b.k));
            continue;
        }
        draw_shape(pg, wb, shp, b, (x, y, w, h), &mut reserve);
    }
    pg.save();
    pg.clip_rect(b.text_x(bx, bw), by, bw, bh);
    for (chi, ch) in sh.charts.iter().enumerate() {
        let r = anchor_rect(sh, &ch.anchor);
        if !visible(r, false) {
            continue;
        }
        let (x, y, _, _) = place(r);
        // As for pictures, each page gets its own copy of the drawing commands.
        let prims = pics.chart((si, chi), || {
            let data = gridcraft_chart::resolve(wb, si, ch);
            gridcraft_chart::render(ch, &data, r.2 as f32, r.3 as f32, &PdfMeasure)
        });
        if let Some(prims) = prims {
            draw_prims(pg, prims, Xf { ox: x, oy: y, k: b.k });
        }
    }
    pg.restore();
}

fn draw_sparklines(pg: &mut Page, wb: &Workbook, si: usize, sh: &Sheet, b: &Block, block: RangeRef) {
    for sp in &sh.sparklines {
        if !block.contains(sp.cell) {
            continue;
        }
        let vals: Vec<Option<f64>> = match gridcraft_calc::evaluate(wb, si, sp.cell, &sp.source) {
            Value::Array(a) => a.iter().take(10_000).map(Value::as_f64).collect(),
            v => vec![v.as_f64()],
        };
        let color = rgb_of(sp.color, wb).unwrap_or([0x15, 0x60, 0x82]);
        let (x, y, w, h) = b.drawn_rect(RangeRef::cell(sp.cell));
        let (wpx, hpx) = (w / b.k, h / b.k);
        let mut prims = gridcraft_chart::render_sparkline_vector(sp.kind, &vals, [color[0], color[1], color[2], 255], sp.markers, wpx, hpx);
        if sh.right_to_left {
            for prim in &mut prims {
                match prim {
                    gridcraft_chart::Prim::Rect { x, w, .. } => *x = wpx - *x - *w,
                    gridcraft_chart::Prim::Line { pts, .. } => pts.iter_mut().for_each(|p| p[0] = wpx - p[0]),
                    gridcraft_chart::Prim::Circle { cx, .. } => *cx = wpx - *cx,
                    _ => {}
                }
            }
        }
        draw_prims(pg, &prims, Xf { ox: x, oy: y, k: b.k });
    }
}

/// Whether a camera rotation turns the card: any axis finite and not a whole number of turns. A
/// ±360° rotation leaves the projected geometry unchanged, matching the canvas rule.
pub(super) fn effective_rotation(rot: &gridcraft_model::Rotation3d) -> bool {
    [rot.x, rot.y, rot.z].into_iter().any(|v| v.is_finite() && v.rem_euclid(360.0) != 0.0)
}

/// The camera rotation a shape paints its label and card with: only WordArt and text boxes paint
/// a projected card; every other kind keeps a flat label and ignores its camera.
fn camera_rotation(shp: &gridcraft_model::Shape) -> Option<&gridcraft_model::Rotation3d> {
    if !matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox) {
        return None;
    }
    shp.format.three_d.as_ref()?.scene.as_ref()?.camera.rotation.as_ref().filter(|r| effective_rotation(r))
}

fn draw_shape(pg: &mut Page, wb: &Workbook, shp: &gridcraft_model::Shape, b: &Block, (x, y, w, h): (f32, f32, f32, f32), reserve: &mut usize) {
    // This shape's geometry is drawn now: hold only later shapes' room from here on.
    *reserve = reserve.saturating_sub(shape_geometry_room(shp));
    let fill = rgb_of(shp.fill, wb);
    let line_width = shp.format.stroke_width_pt().map(|width| width as f32 * b.scale);
    let line = rgb_of(shp.line, wb).filter(|_| !shp.format.no_line).map(|c| (c, line_width.unwrap_or(0.75 * b.k).max(0.25)));
    let angle = if shp.rotation.is_finite() { shp.rotation.to_radians() } else { 0.0 };
    let (sn, cs) = angle.sin_cos();
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let turn = |[px, py]: [f32; 2]| {
        let (dx, dy) = (px - cx, py - cy);
        [cx + dx * cs - dy * sn, cy + dx * sn + dy * cs]
    };
    // A projected zero-depth card paints its own face: the flat fill would double it.
    let pre_frame = shp.format.text_box_frame(shp.kind);
    let pre_card = shp.format.three_d.is_some() && (fill.is_some() || !pre_frame) && matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox);
    let pre_card_front = if pre_card {
        let base = fill.unwrap_or([0xC8, 0xC8, 0xC8]);
        shp.format.three_d.as_ref().map(|td| card_front_color(td, base, b.scale))
    } else {
        None
    };
    let pre_camera =
        shp.format.three_d.as_ref().and_then(|td| td.scene.as_ref()).and_then(|sc| sc.camera.rotation.as_ref()).is_some_and(effective_rotation);
    // A camera-turned card replaces the flat face at every depth and bevel: the projected card
    // (with its configured border) is the shape's only solid.
    let replaces_flat = pre_card && pre_camera;
    let (bx, by) = (b.xs.first().copied().unwrap_or(0.0), b.ys.first().copied().unwrap_or(0.0));
    let (bw, bh) = (b.xs.last().copied().unwrap_or(bx) - bx, b.ys.last().copied().unwrap_or(by) - by);
    let body = (b.text_x(bx, bw), by, bw, bh);
    // The flat face and label stay inside the body block; the projected card below uses a wider
    // horizontal clip so its overhang can cross the selected body's edge.
    pg.save();
    pg.clip_rect(body.0, body.1, body.2, body.3);
    match shp.kind {
        ShapeKind::Ellipse => {
            let pts: Vec<[f32; 2]> = (0..72)
                .map(|i| {
                    let a = i as f32 / 72.0 * std::f32::consts::TAU;
                    turn([x + w / 2.0 + w / 2.0 * a.cos(), y + h / 2.0 + h / 2.0 * a.sin()])
                })
                .collect();
            pg.polygon(&pts, fill, line);
        }
        ShapeKind::Triangle => {
            let pts = [[x + w / 2.0, y], [x + w, y + h], [x, y + h]].map(turn);
            pg.polygon(&pts, fill, line);
        }
        ShapeKind::Line | ShapeKind::Arrow if shp.format.no_line => {}
        ShapeKind::Line | ShapeKind::Arrow => {
            let c = line.map(|l| l.0).or(fill).unwrap_or([0, 0, 0]);
            let [x0, y0] = turn([x, y]);
            let [x1, y1] = turn([x + w, y + h]);
            pg.stroke_line(x0, y0, x1, y1, line_width.unwrap_or(2.0 * b.k).max(0.3), c);
            if shp.kind == ShapeKind::Arrow {
                let ang = h.atan2(w);
                let al = 8.0 * b.k;
                let p = |da: f32| turn([x + w - al * (ang + da).cos(), y + h - al * (ang + da).sin()]);
                pg.polygon(&[turn([x + w, y + h]), p(0.4), p(-0.4)], Some(c), None);
            }
        }
        _ => {
            if !replaces_flat {
                let pts = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(turn);
                pg.polygon(&pts, pre_card_front.or(fill), line);
            }
        }
    }
    pg.restore();
    // A shape's 3-D form is the card itself: side faces, bevel rim and front from the shared
    // chart3d renderer, under the (hollow, for a 3-D WordArt) text. The camera rotation is
    // applied to the card outline here; the shared extruder has no projection of its own.
    let text_box_frame = shp.format.text_box_frame(shp.kind);
    let card =
        shp.format.three_d.as_ref().filter(|_| (fill.is_some() || !text_box_frame) && matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox));
    // This shape's own required text is drawn below: release its whole reserve now, then hold
    // each later line's share back while an earlier line's decorative copies spend content room.
    *reserve = reserve.saturating_sub(required_text_room(shp, w, b.scale, b.k));
    let mut card_front = None;
    if let Some(td) = card {
        let base = fill.unwrap_or([0xC8, 0xC8, 0xC8]);
        // The card's face exists at every depth, an explicit 0 included. Its rendered front may
        // be shaded by the scene light, and hollow letter interiors use the same colour.
        card_front = Some(pre_card_front.unwrap_or_else(|| card_front_color(td, base, b.scale)));
        let depth = (td.format.extrusion_height.unwrap_or(6.0) * b.scale).max(0.0);
        let (rx, ry, rz) = td.scene.as_ref().and_then(|s| s.camera.rotation.as_ref()).map_or((0.0, 0.0, 0.0), |r| (r.x, r.y, r.z));
        let mut outline = vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        for q in &mut outline {
            *q = rotate_card(*q, [cx, cy], (rx, ry, rz));
        }
        let rotated = effective_rotation(&gridcraft_model::Rotation3d { x: rx, y: ry, z: rz });
        // The extruder's faces are built after the camera projection; the shape's own rotation
        // applies to every emitted point, not only the outline.
        let band_by = b.ys.first().copied().unwrap_or(0.0);
        let band_bh = b.ys.last().copied().unwrap_or(band_by) - band_by;
        pg.save();
        if rotated {
            // The page-width horizontal clip is installed outside the body clip, so the card's
            // overhang is not cut back by the narrower selection rectangle.
            pg.clip_rect(0.0, band_by, pg.width(), band_bh);
        } else {
            pg.clip_rect(body.0, body.1, body.2, body.3);
        }
        draw_card_3d(
            pg,
            CardPaint {
                td,
                base,
                depth,
                rotated,
                outline: &outline,
                scale: b.scale,
                flat_face_painted: pre_card_front.is_some() && !replaces_flat,
                turn: &turn,
            },
        );
        // The extruder's front face covers the flat stroke's inner half; redraw the configured
        // outline after every card face (turned or unturned) so the border keeps its width.
        if let Some((c, cw)) = line {
            let pts: Vec<[f32; 2]> =
                [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].iter().map(|p| turn(rotate_card(*p, [cx, cy], (rx, ry, rz)))).collect();
            pg.polygon(&pts, None, Some((c, cw)));
        }
        pg.restore();
    }
    if shp.text.is_empty() {
        return;
    }
    pg.save();
    pg.clip_rect(body.0, body.1, body.2, body.3);
    use gridcraft_model::{ShapeTextAlign, ShapeTextAnchor};
    let fm = &shp.format;
    let text_box = shp.kind == ShapeKind::TextBox;
    let size = fm.font_size.unwrap_or(11.0).clamp(1.0, 4000.0) * b.scale;
    let font = Font::styled(Font::family_for(fm.font.as_deref().unwrap_or("")), fm.bold, fm.italic);
    let color = fm.text_color.and_then(|c| rgb_of(c, wb)).unwrap_or([0, 0, 0]);
    let align = fm.align.unwrap_or(if text_box { ShapeTextAlign::Left } else { ShapeTextAlign::Center });
    let anchor = fm.anchor.unwrap_or(if text_box { ShapeTextAnchor::Top } else { ShapeTextAnchor::Middle });
    let wrap_width = if fm.no_wrap { 1_000_000.0 } else { (w - 4.0 * b.k).max(size) };
    let lines = wrap_lines(&shp.text, font, size, wrap_width, TextDirection::Auto);
    let block_h = lines.len().min(500) as f32 * size * 1.2;
    let mut yy = match anchor {
        ShapeTextAnchor::Top => y + 2.0 * b.k,
        ShapeTextAnchor::Middle => y + (h - block_h) / 2.0,
        ShapeTextAnchor::Bottom => y + h - 2.0 * b.k - block_h,
    } + size * 0.95;
    // A fill-less WordArt or text box has no card: its letters are the solid. The PDF writer has
    // no glyph-outline font engine, so that extrusion is a short back-to-front stack of the same
    // text in the side shade, behind the front text. Material, light rig and bevel come from the
    // shape's `a:sp3d`/`a:scene3d`; ordinary auto-shapes keep no extrusion at all.
    let extrusion = if card.is_none() && matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox) {
        let base = fill.or_else(|| shp.format.text_color.and_then(|c| rgb_of(c, wb))).unwrap_or([0x2F, 0x6F, 0xB5]);
        shp.format.three_d.as_ref().and_then(|td| text_extrusion(td, base, b.scale))
    } else {
        None
    };
    // One projection for the card and its front text: the camera's rotation, foreshortening and
    // shear about the shape centre, composed with the shape's own rotation. With no camera the
    // map is the shape rotation alone — the placement the baseline angle drew before.
    let camera = camera_rotation(shp);
    let camera_pos = |p: [f32; 2]| camera.map_or(p, |r| rotate_card(p, [cx, cy], (r.x, r.y, r.z)));
    let linear = {
        let m = camera.map_or([1.0, 0.0, 0.0, 1.0], rotate_card_linear);
        let (fsn, fcs) = (f64::from(sn), f64::from(cs));
        [fcs * m[0] - fsn * m[2], fcs * m[1] - fsn * m[3], fsn * m[0] + fcs * m[2], fsn * m[1] + fcs * m[3]]
    };
    // The configured outline colour, or the effective WordArt one Excel's 3-D letters need: a
    // classic Text Effect WordArt stores no run outline and still draws a navy outline. The hollow
    // front styling below applies only while this outline draws.
    let outline = fm
        .text_outline
        .or_else(|| {
            (shp.kind == ShapeKind::WordArt && shp.format.three_d.is_some() && !fm.outline_removed)
                .then_some((gridcraft_model::Color::Rgb(0x1F3864), 1.5))
        })
        .and_then(|(c, w)| rgb_of(c, wb).map(|c| (c, w)));
    let hollow = shp.kind == ShapeKind::WordArt && shp.format.three_d.is_some() && outline.is_some();
    let copies = reserved_copies(shp);
    for (li, l) in lines.iter().take(500).enumerate() {
        let lw = gridcraft_pdf::text_width_with_direction(font, size, &l.text, l.direction);
        let lx = match align {
            ShapeTextAlign::Left => x + 2.0 * b.k,
            ShapeTextAlign::Center => x + (w - lw) / 2.0,
            ShapeTextAlign::Right => x + w - 2.0 * b.k - lw,
        };
        // The baseline origin under the same projection the card outline took.
        let at = |dx: f32, dy: f32| -> Affine {
            let [ox, oy] = turn(camera_pos([lx + dx, yy + dy]));
            Affine { linear, origin: Point::new(ox, oy) }
        };
        if let Some(ext) = &extrusion {
            // Leave room for the front run and the other decorative passes before spending the
            // page's content budget on depth copies of this line. Later lines of this shape are
            // still owed their runs, so their room stays held while this line extrudes.
            let per_copy = text_room(&l.text).max(1);
            let line_room = per_copy.saturating_mul(copies);
            let kept_later: usize = lines.iter().take(500).skip(li + 1).map(|later| text_room(&later.text).max(1).saturating_mul(copies)).sum();
            let affordable = pg.content_room().saturating_sub(*reserve).saturating_sub(kept_later).saturating_sub(line_room) / per_copy;
            let steps = ext.steps.min(affordable);
            // The extruder's depth offset is view-space: it travels with the shape's own
            // rotation but not with the camera, as the canvas's glyph sides extrude too.
            let [fx, fy] = turn(camera_pos([lx, yy]));
            for i in (1..=steps).rev() {
                let t = i as f32 / ext.steps as f32;
                let (dx, dy) = (ext.dx * t, ext.dy * t);
                let origin = Point::new(fx + cs * dx - sn * dy, fy + sn * dx + cs * dy);
                pg.text_transformed_artifact(Affine { linear, origin }, size, font, ext.side, &l.text, l.direction);
            }
            // The fringe is decorative like depth copies: draw it only when the page has its room.
            if ext.rim > 0.0 && (steps > 0 || pg.content_room().saturating_sub(*reserve) >= per_copy) {
                let (dx, dy) = (-ext.rim, -ext.rim * 1.2);
                let origin = Point::new(fx + cs * dx - sn * dy, fy + sn * dx + cs * dy);
                pg.text_transformed_artifact(Affine { linear, origin }, size, font, ext.top, &l.text, l.direction);
            }
        }
        // WordArt's drop shadow: the line again, offset, in the shadow colour (under the text).
        if let Some(sc) = fm.text_shadow.and_then(|c| rgb_of(c, wb)) {
            let off = (size * 0.06).max(0.5);
            pg.text_transformed_artifact(at(off, off), size, font, sc, &l.text, l.direction);
        }
        // WordArt's text outline, as on screen: the line in the outline colour, offset in eight
        // directions by half the outline width, under the filled text.
        if let Some((oc, ow)) = &outline {
            let width = (*ow * b.scale).clamp(0.25, 20.0);
            if hollow {
                // A stroke, not eight filled copies: the letters keep an open interior.
                pg.text_transformed_stroked_artifact(at(0.0, 0.0), size, font, (*oc, width), &l.text, l.direction);
            } else {
                // Offset copies keep the original half-width clamp: a wide outline is wider, not
                // clamped to the hollow stroke's full-width limit.
                let d = (*ow * b.scale / 2.0).clamp(0.25, 20.0);
                for (dx, dy) in [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (0.0, 1.0), (1.0, 1.0)] {
                    pg.text_transformed_artifact(at(dx * d, dy * d), size, font, *oc, &l.text, l.direction);
                }
            }
        }
        // A 3-D WordArt's letters are hollow only while the outline draws them: the front text is
        // then the card colour inside those copies, as Excel paints a:noFill run text. Without an
        // outline — and for every other shape — the configured colour keeps the text visible.
        // With no card there is nothing opaque to put inside the hollow letters: leave their
        // interior unpainted so the cell behind shows through, as Excel's a:noFill run text does.
        let front = if hollow { card_front } else { Some(color) };
        if let Some(front) = front {
            pg.text_transformed(at(0.0, 0.0), size, font, front, &l.text, l.direction);
        } else {
            // Hollow with no card: the logical run stays, unpainted, so extraction sees the text.
            pg.text_transformed_invisible(at(0.0, 0.0), size, font, &l.text, l.direction);
        }
        yy += size * 1.2;
    }
    pg.restore();
}
/// A shape's card solid: sides, bevel rim and front at positive depth, the camera-projected face
/// alone at zero depth (the front text is projected too), and nothing when the card is flat.
struct CardPaint<'a> {
    td: &'a gridcraft_model::Shape3d,
    base: [u8; 3],
    depth: f32,
    rotated: bool,
    outline: &'a [[f32; 2]],
    scale: f32,
    /// The generic flat polygon already painted this shape's face.
    flat_face_painted: bool,
    turn: &'a dyn Fn([f32; 2]) -> [f32; 2],
}

/// Front-face colour the shared extruder emits for `base` under `td`'s material/lighting.
fn card_front_color(td: &gridcraft_model::Shape3d, base: [u8; 3], units_per_pt: f32) -> [u8; 3] {
    let (shape, scene) = drawing_3d(td, units_per_pt);
    let c = craft_drawingml::chart3d::render::Shading::new(Some(&shape), scene.as_ref())
        .color([base[0], base[1], base[2], 255], craft_drawingml::chart3d::render::FaceKind::Front);
    [c[0], c[1], c[2]]
}

fn draw_card_3d(pg: &mut Page, card: CardPaint<'_>) {
    let CardPaint { td, base, depth, rotated, outline, scale, flat_face_painted, turn } = card;
    let (shape, scene) = drawing_3d(td, scale);
    // A top or bottom bevel exists without extrusion: the pinned extruder builds the rim even at
    // zero depth, so only a plain zero-depth card skips it.
    let bevelled = td.format.bevel_top.is_some() || td.format.bevel_bottom.is_some();
    if depth <= 0.0 && !bevelled {
        // A projected face joins the flat polygon (the main print test expects `turned = flat +
        // 1`); an unprojected card only paints its face when the flat polygon did not.
        if rotated || !flat_face_painted {
            let face: Vec<[f32; 2]> = outline.iter().map(|q| turn(*q)).collect();
            // Match the shared extruder's emitted front face: its light rig can shade the front.
            let front = craft_drawingml::chart3d::render::Shading::new(Some(&shape), scene.as_ref())
                .color([base[0], base[1], base[2], 255], craft_drawingml::chart3d::render::FaceKind::Front);
            pg.polygon(&face, Some([front[0], front[1], front[2]]), None);
        }
        return;
    }
    let outline64: Vec<[f64; 2]> = outline.iter().map(|q| [f64::from(q[0]), f64::from(q[1])]).collect();
    let mesh = craft_drawingml::chart3d::render::extrude_outline(
        &outline64,
        f64::from(depth.max(0.0)),
        Some(&shape),
        scene.as_ref(),
        [base[0], base[1], base[2], 255],
    );
    // Sides and front first, the bevel rim last: `extrude_outline` emits the rim inset inside the
    // front polygon, so a front painted after it would hide the bevel.
    let mut rim = Vec::new();
    for face in mesh.faces {
        if let craft_drawingml::chart3d::render::Face::Polygon { points, fill, depth: d, .. } = face {
            let pts: Vec<[f32; 2]> = points.iter().map(|q| turn([q[0] as f32, q[1] as f32])).collect();
            if d > 0.0 && d < 1.0 {
                rim.push((pts, fill));
            } else {
                pg.polygon(&pts, Some([fill[0], fill[1], fill[2]]), None);
            }
        }
    }
    for (pts, fill) in rim {
        pg.polygon(&pts, Some([fill[0], fill[1], fill[2]]), None);
    }
}

/// Upper bound on the content-stream bytes a visible shape's geometry adds: its flat face, card
/// faces and redrawn border, with the q/Q clip wrappers. Required text runs are counted
/// separately by [`required_text_room`]; an equation's layout there already covers its glyphs,
/// rules and paths.
fn shape_geometry_room(shp: &gridcraft_model::Shape) -> usize {
    if shp.kind == ShapeKind::Equation {
        return 0;
    }
    // One polygon: fill/stroke state plus 24 bytes per point, as `prim_room` counts chart paths.
    let polygon = |points: usize| 256usize.saturating_add(points.saturating_mul(24));
    let pts = match shp.kind {
        ShapeKind::Ellipse => 72,
        ShapeKind::Triangle => 3,
        ShapeKind::Line | ShapeKind::Arrow => 5, // the stroked axis and the arrow head
        _ => 4,
    };
    // q/Q and clip wrappers around the face, card and text passes.
    let mut room = 512usize.saturating_add(polygon(pts));
    // A WordArt/TextBox card extrudes its four-corner outline: four side quads, an optional
    // bevel rim and the front face, then redraws the configured border.
    let text_box_frame = shp.format.text_box_frame(shp.kind);
    let card = shp.format.three_d.is_some()
        && (!matches!(shp.fill, gridcraft_model::Color::Auto) || !text_box_frame)
        && matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox);
    if card {
        room = room.saturating_add(polygon(4).saturating_mul(7));
    }
    room
}

/// Upper bound on the stream bytes one chart primitive adds: labels plus geometry points.
fn prim_room(p: &gridcraft_chart::Prim) -> usize {
    match p {
        gridcraft_chart::Prim::Text { text, .. } => text_room(text),
        gridcraft_chart::Prim::Line { pts, .. } | gridcraft_chart::Prim::Polygon { pts, .. } => 256usize.saturating_add(pts.len().saturating_mul(24)),
        gridcraft_chart::Prim::Wedge { r_inner, a0, a1, .. } => {
            let span = (a1 - a0).abs().min(std::f32::consts::TAU);
            let n = ((span / (std::f32::consts::PI / 36.0)).ceil() as usize).clamp(2, 400);
            let pts = if *r_inner > 0.0 { 2 * (n + 1) } else { n + 2 };
            256usize.saturating_add(pts.saturating_mul(24))
        }
        _ => 512,
    }
}

/// Upper bound on the content-stream bytes a text run can add: every character may start its own
/// font run (font selection, text matrix, string and `Tj`), plus the fill colour and `BT`/`ET`.
pub(super) fn text_room(text: &str) -> usize {
    // Mixed-script shaping emits a Tf/Tm/Tj run plus ActualText per item; CID items can cost
    // about 51 bytes each, so 96 bytes per source character plus wrappers is conservative.
    text.chars().count().saturating_mul(96).saturating_add(512)
}

/// Runs one wrapped line needs: the front text, its shadow and its outline copies. A classic 3-D
/// WordArt draws the effective navy outline, and hollow 3-D letters take one stroked run instead
/// of eight offset copies.
fn reserved_copies(shp: &gridcraft_model::Shape) -> usize {
    let fm = &shp.format;
    let three_d_wordart = shp.kind == ShapeKind::WordArt && fm.three_d.is_some();
    let outline = fm.text_outline.is_some() || (three_d_wordart && !fm.outline_removed);
    // Shaped hollow text paints eight offset copies (Type 3 glyphs do not honour `1 Tr`);
    // standard fonts keep the single stroked outline run.
    let shaped = gridcraft_pdf::text_needs_shaping(Font::styled(Font::family_for(fm.font.as_deref().unwrap_or("")), fm.bold, fm.italic), &shp.text);
    let outline_runs = if three_d_wordart && !shaped { 1 } else { 8 };
    // A top bevel adds the decorative fringe copy, present even at zero depth.
    let fringe = usize::from(
        matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox) && fm.three_d.as_ref().is_some_and(|td| td.format.bevel_top.is_some()),
    );
    1 + usize::from(fm.text_shadow.is_some()) + outline_runs * usize::from(outline) + fringe
}

/// The page bytes a 3-D text shape's required passes take: the front run, its drop shadow and its
/// outline copies on every wrapped line.
fn required_text_room(shp: &gridcraft_model::Shape, w: f32, scale: f32, k: f32) -> usize {
    if shp.kind == ShapeKind::Equation
        && let Some(room) = equation_room(shp)
    {
        return room;
    }
    if shp.text.is_empty() {
        return 0;
    }
    let fm = &shp.format;
    let size = fm.font_size.unwrap_or(11.0).clamp(1.0, 4000.0) * scale;
    let font = Font::styled(Font::family_for(fm.font.as_deref().unwrap_or("")), fm.bold, fm.italic);
    let wrap_width = if fm.no_wrap { 1_000_000.0 } else { (w - 4.0 * k).max(size) };
    let lines = wrap_lines(&shp.text, font, size, wrap_width, TextDirection::Auto);
    // Ordinary shapes and equations write their text and draw the same effect passes; count them
    // all so decorative copies cannot exhaust the room they need.
    let copies = reserved_copies(shp);
    lines.iter().take(500).map(|l| text_room(&l.text).saturating_mul(copies)).sum()
}

/// A conservative byte bound for an equation's selected layout: every glyph, rule and path
/// point is emitted separately, which can cost more than wrapping the source text would.
fn equation_room(shp: &gridcraft_model::Shape) -> Option<usize> {
    use gridcraft_math::{Item, PathCmd};
    let Ok(list) = shp.math.get(&shp.text)? else { return None };
    let (mut glyphs, mut rules, mut points) = (0usize, 0usize, 0usize);
    for item in list.items.iter().take(gridcraft_math::MAX_ITEMS) {
        match item {
            Item::Glyph(_) => glyphs += 1,
            Item::Rule(_) => rules += 1,
            Item::Path(p) => {
                for c in &p.commands {
                    points += match c {
                        PathCmd::MoveTo(..) | PathCmd::LineTo(..) => 1,
                        PathCmd::QuadTo(..) => 9,
                        PathCmd::CubicTo(..) => 11,
                        PathCmd::Close => 0,
                    };
                }
            }
        }
    }
    Some(
        1024usize
            .saturating_add(glyphs.saturating_mul(512))
            .saturating_add(rules.saturating_mul(256))
            .saturating_add(points.saturating_mul(24))
            .min(16_000_000),
    )
}

#[cfg(test)]
thread_local! {
    static PAINTED_BOUNDS_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_painted_bounds_calls() {
    PAINTED_BOUNDS_CALLS.with(|c| c.set(0));
}

#[cfg(test)]
pub(super) fn painted_bounds_calls() -> usize {
    PAINTED_BOUNDS_CALLS.with(|c| c.get())
}

/// The AABB a shape paints into: its anchor rectangle, the camera-projected card and the
/// extrusion reach. Used to cull and to decide which shapes hold text room.
pub(super) fn painted_bounds(
    shp: &gridcraft_model::Shape,
    (x, y, w, h): (f64, f64, f64, f64),
    scale: f32,
    k: f32,
    rtl: bool,
) -> (f64, f64, f64, f64) {
    #[cfg(test)]
    PAINTED_BOUNDS_CALLS.with(|c| c.set(c.get() + 1));
    let (mut x0, mut y0, mut x1, mut y1) = (x, y, x + w, y + h);
    let camera = camera_rotation(shp);
    let angle = if shp.rotation.is_finite() { f64::from(shp.rotation.to_radians()) } else { 0.0 };
    let (sn, cs) = angle.sin_cos();
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    // The renderer mirrors a right-to-left anchor into page coordinates, projects and rotates
    // there, and the page displays the result: bounds follow the same pipeline instead of an
    // approximate sign flip (the camera's shear does not survive one).
    let project = |[px, py]: [f64; 2]| -> [f64; 2] {
        let (mx, my) = if rtl { (-px, py) } else { (px, py) };
        let (pcx, pcy) = if rtl { (-cx, cy) } else { (cx, cy) };
        let [qx, qy] = match camera {
            Some(r) => rotate_card([mx as f32, my as f32], [pcx as f32, pcy as f32], (r.x, r.y, r.z)).map(f64::from),
            None => [mx, my],
        };
        let (dx, dy) = (qx - pcx, qy - pcy);
        let (qx, qy) = (pcx + dx * cs - dy * sn, pcy + dx * sn + dy * cs);
        if rtl { [-qx, qy] } else { [qx, qy] }
    };
    if camera.is_some() || angle != 0.0 {
        for p in [[x, y], [x + w, y], [x + w, y + h], [x, y + h]] {
            let [qx, qy] = project(p);
            x0 = x0.min(qx);
            y0 = y0.min(qy);
            x1 = x1.max(qx);
            y1 = y1.max(qy);
        }
    }
    // The renderer paints the flat face under the shape rotation alone whenever a projected
    // zero-depth card does not replace it.
    let card = shp.format.three_d.is_some()
        && (!matches!(shp.fill, gridcraft_model::Color::Auto) || !shp.format.text_box_frame(shp.kind))
        && matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox);
    let depth0 = shp.format.three_d.as_ref().and_then(|td| td.format.extrusion_height).unwrap_or(6.0);
    let beveled = shp.format.three_d.as_ref().is_some_and(|td| td.format.bevel_top.is_some() || td.format.bevel_bottom.is_some());
    let replaces_flat = card && camera.is_some() && depth0 <= 0.0 && !beveled;
    if !replaces_flat && angle != 0.0 {
        let turn = |[px, py]: [f64; 2]| -> [f64; 2] {
            let (mx, my) = if rtl { (-px, py) } else { (px, py) };
            let (pcx, pcy) = if rtl { (-cx, cy) } else { (cx, cy) };
            let (dx, dy) = (mx - pcx, my - pcy);
            let (qx, qy) = (pcx + dx * cs - dy * sn, pcy + dx * sn + dy * cs);
            if rtl { [-qx, qy] } else { [qx, qy] }
        };
        for p in [[x, y], [x + w, y], [x + w, y + h], [x, y + h]] {
            let [qx, qy] = turn(p);
            x0 = x0.min(qx);
            y0 = y0.min(qy);
            x1 = x1.max(qx);
            y1 = y1.max(qy);
        }
    }
    // Unwrapped text paints past its anchor: measure it as the renderer does and include the
    // aligned box, projected like the card.
    if !shp.text.is_empty() && shp.kind != ShapeKind::Equation {
        let fm = &shp.format;
        // Measure in the renderer's page points (font_size * scale, a 1,000,000-point wrap
        // limit), then convert back to sheet pixels.
        let size = fm.font_size.unwrap_or(11.0).clamp(1.0, 4000.0) * scale;
        let font = Font::styled(Font::family_for(fm.font.as_deref().unwrap_or("")), fm.bold, fm.italic);
        let wrap = if fm.no_wrap { 1_000_000.0 } else { (w as f32 * k - 4.0 * k).max(size) };
        let wrapped: Vec<_> = wrap_lines(&shp.text, font, size, wrap, TextDirection::Auto).into_iter().take(500).collect();
        let widest_page = wrapped.iter().map(|l| gridcraft_pdf::text_width_with_direction(font, size, &l.text, l.direction)).fold(0.0f32, f32::max);
        let widest = widest_page / k;
        let height = wrapped.len() as f32 * size * 1.2 / k;
        // `size` is already in page points here.
        let shadow = if fm.text_shadow.is_some() { (size * 0.06).max(0.5) / k } else { 0.0 };
        let outline = fm.text_outline.or_else(|| {
            (shp.kind == ShapeKind::WordArt && shp.format.three_d.is_some() && !fm.outline_removed)
                .then_some((gridcraft_model::Color::Rgb(0x1F3864), 1.5))
        });
        let hollow = shp.kind == ShapeKind::WordArt && shp.format.three_d.is_some() && outline.is_some();
        // Offset copies of a non-hollow outline reach by the half-width (clamped in points); a
        // hollow 3-D WordArt strokes the letters, reaching half its clamped width.
        let outline_half =
            outline.map_or(0.0, |(_, w)| if hollow { (w * scale).clamp(0.25, 20.0) / 2.0 / k } else { (w * scale / 2.0).clamp(0.25, 20.0) / k });
        let (pre_half, post_half) = if hollow { (0.0, outline_half) } else { (outline_half, 0.0) };
        let pad = 2.0;
        let text_box = shp.kind == ShapeKind::TextBox;
        let align = fm.align.unwrap_or(if text_box { ShapeTextAlign::Left } else { ShapeTextAlign::Center });
        let anchor = fm.anchor.unwrap_or(if text_box { ShapeTextAnchor::Top } else { ShapeTextAnchor::Middle });
        // The renderer aligns inside the mirrored anchor, so on a right-to-left sheet the
        // page-left and page-right alignments swap in sheet coordinates.
        let left = match (align, rtl) {
            (ShapeTextAlign::Center, _) => x + (w - f64::from(widest)) / 2.0,
            (ShapeTextAlign::Left, false) | (ShapeTextAlign::Right, true) => x + pad,
            (ShapeTextAlign::Right, false) | (ShapeTextAlign::Left, true) => x + w - pad - f64::from(widest),
        };
        let top = match anchor {
            ShapeTextAnchor::Top => y + pad,
            ShapeTextAnchor::Middle => y + (h - f64::from(height)) / 2.0,
            ShapeTextAnchor::Bottom => y + h - pad - f64::from(height),
        };
        // A right-to-left sheet mirrors the shadow's +x offset onto the sheet-left edge.
        let (left, top) = (left - f64::from(pre_half) - if rtl { f64::from(shadow) } else { 0.0 }, top - f64::from(pre_half));
        let (widest, height) =
            (f64::from(widest) + f64::from(pre_half) * 2.0 + f64::from(shadow), f64::from(height) + f64::from(pre_half) * 2.0 + f64::from(shadow));
        let corners = [[left, top], [left + widest, top], [left + widest, top + height], [left, top + height]];
        let (mut tx0, mut ty0, mut tx1, mut ty1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for p in corners {
            let [qx, qy] = project(p);
            tx0 = tx0.min(qx);
            ty0 = ty0.min(qy);
            tx1 = tx1.max(qx);
            ty1 = ty1.max(qy);
        }
        let post_half = f64::from(post_half);
        if post_half > 0.0 {
            // The hollow stroke is applied after projection and keeps its page-space width.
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
    if !matches!(shp.kind, ShapeKind::Equation) && !shp.format.no_line && !matches!(shp.line, gridcraft_model::Color::Auto) {
        let line_kind = matches!(shp.kind, ShapeKind::Line | ShapeKind::Arrow);
        let width = shp.format.stroke_width_pt().map_or((if line_kind { 2.0 * k } else { 0.75 * k }).max(if line_kind { 0.3 } else { 0.25 }), |w| {
            (w as f32 * scale).max(if line_kind { 0.3 } else { 0.25 })
        });
        let half = f64::from(width) / 2.0 / f64::from(k).max(1e-6);
        x0 -= half;
        y0 -= half;
        x1 += half;
        y1 += half;
    }
    if shp.format.three_d.is_some() {
        // Depth reaches around the painted text too, not only the anchor; a fill-less glyph
        // extrusion also draws a top-bevel fringe up and left, up to 4 page points regardless
        // of depth (the same rim term pagination reserves).
        // Decorative depth beyond the edit command's 1584 pt range must not blow a page band up.
        let depth =
            (shp.format.three_d.as_ref().and_then(|td| td.format.extrusion_height).unwrap_or(6.0)).clamp(-1584.0, 1584.0) * scale / k.max(1e-6);
        let mut reach = f64::from(depth.abs() * 1.1);
        let bevel = shp.format.three_d.as_ref().is_some_and(|td| td.format.bevel_top.is_some());
        if bevel && matches!(shp.kind, ShapeKind::WordArt | ShapeKind::TextBox) && !shp.text.is_empty() {
            reach += 6.25 / f64::from(k).max(1e-6);
        }
        x0 -= reach;
        y0 -= reach;
        x1 += reach;
        y1 += reach;
    }
    (x0, y0, x1 - x0, y1 - y0)
}

/// Rotates a card corner around `center` by the camera rotation, foreshortening the axes the
/// camera turns away from (the shared extruder projects nothing itself).
pub(super) fn rotate_card([px, py]: [f32; 2], [cx, cy]: [f32; 2], (rx, ry, rz): (f32, f32, f32)) -> [f32; 2] {
    let m = rotate_card_linear(&gridcraft_model::Rotation3d { x: rx, y: ry, z: rz });
    let (dx, dy) = (f64::from(px - cx), f64::from(py - cy));
    [(f64::from(cx) + m[0] * dx + m[1] * dy) as f32, (f64::from(cy) + m[2] * dx + m[3] * dy) as f32]
}

const MIN_PROJECTION_DET: f64 = 0.01;

/// Clamps the shear terms so the combined camera map stays non-singular, matching the canvas
/// `wordart_glyphs::project`.
fn bounded_shear(a: f64, d: f64, b: f64, c: f64) -> (f64, f64) {
    let base = a * d;
    let limit = base - MIN_PROJECTION_DET;
    if limit <= 0.0 {
        return (0.0, 0.0);
    }
    let bc = b * c;
    if bc > limit && bc > 0.0 {
        let t = (limit / bc).max(0.0).sqrt();
        (b * t, c * t)
    } else {
        (b, c)
    }
}

/// The linear part `[l00, l01, l10, l11]` of [`rotate_card`]: rotation about the depth axis,
/// then the foreshortening and oblique shear, about the shape centre. The front text is drawn
/// under this map so card and letters share one projection.
fn rotate_card_linear(r: &gridcraft_model::Rotation3d) -> [f64; 4] {
    let (rx, ry, rz) = (f64::from(r.x), f64::from(r.y), f64::from(r.z));
    if !rx.is_finite() || !ry.is_finite() || !rz.is_finite() {
        return [1.0, 0.0, 0.0, 1.0];
    }
    let (sinx, cosx) = rx.to_radians().sin_cos();
    let (siny, cosy) = ry.to_radians().sin_cos();
    let (sinz, cosz) = rz.to_radians().sin_cos();
    let (sx, sy) = (cosy.abs().max(0.1), cosx.abs().max(0.1));
    let (b, c) = bounded_shear(sx, sy, siny * 0.35, -sinx * 0.35);
    // S · R with S the scale/shear and R the z rotation, matching `rotate_card` point for point.
    [sx * cosz + b * sinz, -sx * sinz + b * cosz, c * cosz + sy * sinz, -c * sinz + sy * cosz]
}

/// A fill-less WordArt's letters extruded as a short stack of the same text (the PDF writer has
/// no glyph-outline font engine): `steps` copies from the front back along the view-space depth
/// offset, in the side shade, plus a lighter bevel fringe. `None` at depth 0.
struct TextExtrusion {
    steps: usize,
    dx: f32,
    dy: f32,
    side: [u8; 3],
    top: [u8; 3],
    rim: f32,
}

fn text_extrusion(td: &gridcraft_model::Shape3d, base: [u8; 3], scale: f32) -> Option<TextExtrusion> {
    use craft_drawingml::chart3d::render;
    let depth = (td.format.extrusion_height.unwrap_or(6.0) * scale).max(0.0);
    let rim = td.format.bevel_top.as_ref().map_or(0.0, |bevel| (bevel.width.min(bevel.height) * scale / 3.0).clamp(0.25, 4.0));
    // A top bevel draws its fringe even at zero depth, as the card path does.
    if depth <= 0.0 && rim <= 0.0 {
        return None;
    }
    let (shape, scene) = drawing_3d(td, scale);
    let shading = render::Shading::new(Some(&shape), scene.as_ref());
    let rgba = [base[0], base[1], base[2], 255];
    let side = shading.color(rgba, render::FaceKind::Side);
    let top = render::shade(shading.color(rgba, render::FaceKind::Top), 1.12);
    let steps = if depth <= 0.0 { 0 } else { ((depth / 1.2).ceil() as usize).clamp(2, 24) };
    Some(TextExtrusion { steps, dx: depth * 0.35, dy: depth, side: [side[0], side[1], side[2]], top: [top[0], top[1], top[2]], rim })
}

/// The shape's `a:sp3d`/`a:scene3d` as the shared chart 3-D renderer's types.
fn drawing_3d(td: &gridcraft_model::Shape3d, units_per_pt: f32) -> (craft_drawingml::chart3d::Shape3D, Option<craft_drawingml::chart3d::Scene3D>) {
    // The extruder takes the outline's units, so bevel dimensions convert from points with the
    // same factor as the outline and depth do.
    let bevel = |b: &gridcraft_model::Bevel3d| craft_drawingml::chart3d::Bevel {
        width: f64::from(b.width) * f64::from(units_per_pt),
        height: f64::from(b.height) * f64::from(units_per_pt),
        preset: b.preset.xml().to_string(),
    };
    let rotation = |r: &gridcraft_model::Rotation3d| craft_drawingml::chart3d::Rotation3D { x: f64::from(r.x), y: f64::from(r.y), z: f64::from(r.z) };
    let shape = craft_drawingml::chart3d::Shape3D {
        bevel_top: td.format.bevel_top.as_ref().map(bevel),
        bevel_bottom: td.format.bevel_bottom.as_ref().map(bevel),
        material: td.format.material.clone(),
        extrusion_height: td.format.extrusion_height.map(f64::from),
        contour_width: td.format.contour_width.map(f64::from),
        z: td.format.z.map(f64::from),
    };
    let scene = td.scene.as_ref().map(|scene| craft_drawingml::chart3d::Scene3D {
        camera: craft_drawingml::chart3d::Camera3D {
            preset: scene.camera.preset.clone(),
            fov: scene.camera.fov.map(f64::from),
            zoom: scene.camera.zoom.map(f64::from),
            rotation: scene.camera.rotation.as_ref().map(rotation),
        },
        light: craft_drawingml::chart3d::LightRig {
            rig: scene.light.rig.clone(),
            direction: scene.light.direction.clone(),
            rotation: scene.light.rotation.as_ref().map(rotation),
        },
        backdrop: scene.backdrop.clone(),
    });
    (shape, scene)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_room_covers_a_long_shaped_mixed_run() {
        let text = "abc العربية 123".repeat(40);
        let mut doc = gridcraft_pdf::PdfDoc::new();
        let page = doc.add_page(200.0, 200.0);
        let before = page.content_room();
        page.text_transformed_artifact(
            Affine { linear: [1.0, 0.0, 0.0, 1.0], origin: Point::new(10.0, 100.0) },
            12.0,
            Font::Helvetica,
            [0, 0, 0],
            &text,
            TextDirection::Auto,
        );
        let used = before - page.content_room();
        assert!(used <= text_room(&text), "shaped mixed-run reservation covers encoded size: {used} <= {}", text_room(&text));
    }

    #[test]
    fn text_room_covers_a_font_run_per_character() {
        // Alternating WinAnsi and CID characters make the writer start a font run for every
        // character, so the old `4 * len + 160` bound (a whole encoded copy) was far too small.
        let text = "aЖ".repeat(20);
        let mut doc = gridcraft_pdf::PdfDoc::new();
        let page = doc.add_page(200.0, 200.0);
        let before = page.content_room();
        page.text_transformed_artifact(
            Affine { linear: [1.0, 0.0, 0.0, 1.0], origin: Point::new(10.0, 100.0) },
            12.0,
            Font::Helvetica,
            [0, 0, 0],
            &text,
            TextDirection::Auto,
        );
        let used = before - page.content_room();
        assert!(used > text.len() * 4 + 160, "the per-character runs exceed a single encoded copy: {used}");
        assert!(used <= text_room(&text), "the budget bound covers the encoded run: {used} <= {}", text_room(&text));
    }

    #[test]
    fn an_equation_reserves_its_layout_room_not_just_its_source() {
        let mut shp = gridcraft_model::Shape {
            id: 1,
            kind: ShapeKind::Equation,
            anchor: gridcraft_model::Anchor::default(),
            fill: gridcraft_model::Color::Auto,
            line: gridcraft_model::Color::Auto,
            text: "x^2".into(),
            format: gridcraft_model::ShapeFormat::default(),
            rotation: 0.0,
            math: Default::default(),
        };
        let fallback = required_text_room(&shp, 200.0, 1.0, 1.0);
        assert!(shp.math.refresh(&shp.text.clone()), "the sample parses");
        let layout = required_text_room(&shp, 200.0, 1.0, 1.0);
        assert!(layout > fallback, "layout glyphs and paths reserve more than the source text: {layout} > {fallback}");
    }

    #[test]
    fn required_text_room_counts_the_shadow_and_outline_copies() {
        let mut shp = gridcraft_model::Shape {
            id: 1,
            kind: ShapeKind::WordArt,
            anchor: gridcraft_model::Anchor::default(),
            fill: gridcraft_model::Color::Auto,
            line: gridcraft_model::Color::Auto,
            text: "AB".into(),
            format: gridcraft_model::ShapeFormat::default(),
            rotation: 0.0,
            math: Default::default(),
        };
        let plain = required_text_room(&shp, 200.0, 1.0, 1.0);
        shp.format.text_shadow = Some(gridcraft_model::Color::Rgb(0));
        shp.format.text_outline = Some((gridcraft_model::Color::Rgb(0), 1.0));
        let decorated = required_text_room(&shp, 200.0, 1.0, 1.0);
        assert_eq!(decorated, plain * 10, "the shadow and eight outline copies hold their page room");
    }
}
