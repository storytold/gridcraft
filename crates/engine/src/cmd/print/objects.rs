use super::draw::{Block, PdfMeasure, Xf, draw_prims, rgb_of};
use super::text::wrap_lines;
use super::{Anchor, Baseline, CellRef, Font, Page, Point, RangeRef, Rect, ShapeKind, Sheet, TextDirection, Value, Workbook};
use std::borrow::Cow;
use std::collections::hash_map::Entry;

/// A decoded picture: RGBA pixels, width, height.
type Decoded = (Vec<u8>, u32, u32);

/// One step of a rasterised chart fallback, in the chart's original primitive order: a raster
/// layer of shape primitives, or a vector text run.
enum FallbackOp {
    Image(Decoded),
    Text(Vec<gridcraft_chart::Prim>),
}

/// Most raster layers one chart fallback may use; past it the fallback keeps the single-layer
/// shape-then-text form so a chart with many alternating runs stays bounded.
const MAX_FALLBACK_LAYERS: usize = 8;

/// A rendered chart kept for reuse: its primitives, cost units and (payload pointer, bytes).
type CachedChart = (Vec<gridcraft_chart::Prim>, usize, Vec<(usize, u64)>);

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
    pub(super) charts: std::collections::HashMap<(usize, usize), CachedChart>,
    /// Charts too big for what was left of the budget: never drawn, so not rendered again.
    pub(super) rejected_charts: std::collections::HashSet<(usize, usize)>,
    /// Chart cost units emitted so far. Each page a chart touches gets its own copy in the PDF,
    /// so a workbook-controlled anchor over thousands of pages would multiply them without bound.
    pub(super) chart_prims: usize,
    /// Raster fallbacks for charts whose vectors did not fit, as ordered layers and text runs
    /// reused by every page the chart touches.
    fallbacks: std::collections::HashMap<(usize, usize), Vec<FallbackOp>>,
    /// Bytes of pixels in `fallbacks`.
    fallback_bytes: u64,
    /// Raster layers in `fallbacks`.
    fallback_images: usize,
    /// Charts whose fallback could not be rasterised at all; never tried again.
    rejected_fallbacks: std::collections::HashSet<(usize, usize)>,
    /// Charts whose fallback did not fit the remaining document cache; retried after a
    /// replacement releases image or byte allowance.
    capacity_rejected_fallbacks: std::collections::HashSet<(usize, usize)>,
    /// The room a cached plan's single-layer replacement could not be built with; a later page
    /// with no more room skips the same failed build.
    single_layer_refusals: std::collections::HashMap<(usize, usize), (usize, u64)>,
    /// Bounded single-layer replacement candidates a page refused, kept so the next page rechecks
    /// admission without rendering and rasterising the chart again.
    single_layer_candidates: std::collections::HashMap<(usize, usize), (Vec<FallbackOp>, usize, u64)>,
    /// Cached plans already built as the bounded single-layer plan, so a refused page does not
    /// rebuild the same candidate again.
    single_layer_fallbacks: std::collections::HashSet<(usize, usize)>,
    /// Encoded image payloads retained by `charts`, charged when a drawing is cached.
    pub(super) chart_image_bytes: u64,
    /// Payload allocations currently charged, with their length and how many cached charts hold
    /// them. A workbook's reader shares one `Arc` per media target, so charts sharing a payload
    /// must charge it once, not once per chart.
    pub(super) chart_payloads: std::collections::HashMap<usize, (u64, usize)>,
}

/// Document-level bounds for the raster chart fallback: at most sixteen bitmaps and 64 MiB, so a
/// rejected chart cannot be re-rendered and re-rasterised without bound across pages.
const MAX_CHART_FALLBACKS: usize = 16;
const MAX_FALLBACK_BYTES: u64 = 64 * 1024 * 1024;
/// Encoded effect pictures (glow/shadow/soft-edge rasters) the regular chart cache may retain.
pub(super) const MAX_CHART_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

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

    /// Retains a built single-layer replacement a page refused, bounded in count and bytes, so
    /// later pages can recheck admission without rebuilding the same pixels.
    fn retain_single_layer_candidate(&mut self, key: (usize, usize), ops: Vec<FallbackOp>, images: usize, bytes: u64) {
        const MAX_CANDIDATES: usize = 2;
        const MAX_BYTES: u64 = 32 * 1024 * 1024;
        self.single_layer_candidates.remove(&key);
        while self.single_layer_candidates.len() >= MAX_CANDIDATES {
            let Some(evicted) = self.single_layer_candidates.keys().next().copied() else { break };
            self.single_layer_candidates.remove(&evicted);
        }
        let retained: u64 = self.single_layer_candidates.values().map(|(_, _, b)| *b).sum();
        if bytes <= MAX_BYTES && retained.saturating_add(bytes) <= MAX_BYTES {
            self.single_layer_candidates.insert(key, (ops, images, bytes));
        }
    }

    /// The chart's primitives for one more page, or `None` once they no longer fit
    /// [`MAX_CHART_PRIMS`](super::MAX_CHART_PRIMS). `render` runs at most once per chart; a chart
    /// that doesn't fit is dropped at once and remembered, so its vectors are never retained.
    /// The ordered fallback layers and text runs for `key`, kept for later pages while the
    /// document image allowance holds; `None` once the fallback count or bytes run out or no plan
    /// fits `admits`. `make` receives the remaining image count and bytes and whether the bounded
    /// single-layer plan is requested. A plan rebuilt for a later page replaces the cached one.
    fn chart_fallback(
        &mut self,
        key: (usize, usize),
        mut make: impl FnMut(usize, u64, bool) -> Option<Vec<FallbackOp>>,
        admits: impl Fn(&[FallbackOp]) -> bool,
    ) -> Option<&[FallbackOp]> {
        if self.rejected_fallbacks.contains(&key) || self.capacity_rejected_fallbacks.contains(&key) {
            return None;
        }
        // A cached plan this page admits is used as it is.
        if self.fallbacks.get(&key).is_some_and(|ops| admits(ops)) {
            return self.fallbacks.get(&key).map(Vec::as_slice);
        }
        if self.single_layer_fallbacks.contains(&key) {
            log::warn!("chart fallback does not fit the page's remaining image allowance; leaving the chart out instead of a partial image");
            return None;
        }
        let cached = self.fallbacks.get(&key).map(|ops| fallback_charge(ops));
        let (old_images, old_bytes) = cached.unwrap_or((0, 0));
        // Replacing a cached plan releases its charge, so its images and bytes are part of the
        // room available to its replacement.
        let room_images = MAX_CHART_FALLBACKS.saturating_sub(self.fallback_images.saturating_sub(old_images));
        let room_bytes = MAX_FALLBACK_BYTES.saturating_sub(self.fallback_bytes.saturating_sub(old_bytes));
        let capacity_limited = room_images < MAX_CHART_FALLBACKS || room_bytes < MAX_FALLBACK_BYTES;
        if room_images == 0 || room_bytes == 0 {
            if cached.is_none() {
                self.capacity_rejected_fallbacks.insert(key);
            }
            return None;
        }
        let valid = |ops: Option<Vec<FallbackOp>>| -> Option<(Vec<FallbackOp>, usize, u64)> {
            let ops = ops?;
            let (images, bytes) = fallback_charge(&ops);
            (images > 0 && images <= room_images && bytes <= room_bytes).then_some((ops, images, bytes))
        };
        if let Some((old_images, old_bytes)) = cached {
            // A cached plan this page refused is retried as the bounded single-layer plan; keep
            // the old plan intact if the page refuses or cannot build its replacement too.
            // A built replacement a page refused is retained (bounded) so the next page rechecks
            // admission without rendering and rasterising the same pixels again; a failed build
            // is remembered by room so no more room skips the same failed build.
            let candidate = if let Some(candidate) = self.single_layer_candidates.remove(&key) {
                Some(candidate)
            } else if self.single_layer_refusals.get(&key).is_some_and(|(ri, rb)| room_images <= *ri && room_bytes <= *rb) {
                None
            } else {
                let made = valid(make(room_images, room_bytes, true));
                if made.is_none() {
                    self.single_layer_refusals.insert(key, (room_images, room_bytes));
                } else {
                    self.single_layer_refusals.remove(&key);
                }
                made
            };
            let Some((ops, images, bytes)) = candidate else {
                log::warn!("chart fallback does not fit the page's remaining image allowance; leaving the chart out instead of a partial image");
                return None;
            };
            if images > room_images || bytes > room_bytes || !admits(&ops) {
                self.retain_single_layer_candidate(key, ops, images, bytes);
                log::warn!("chart fallback does not fit the page's remaining image allowance; leaving the chart out instead of a partial image");
                return None;
            }
            self.single_layer_refusals.remove(&key);
            let freed = images < old_images || bytes < old_bytes;
            self.fallback_images = self.fallback_images.saturating_sub(old_images).saturating_add(images);
            self.fallback_bytes = self.fallback_bytes.saturating_sub(old_bytes).saturating_add(bytes);
            self.fallbacks.insert(key, ops);
            self.single_layer_fallbacks.insert(key);
            if freed {
                self.capacity_rejected_fallbacks.clear();
            }
            return self.fallbacks.get(&key).map(Vec::as_slice);
        }
        // An uncached chart tries the layered plan first and falls back to the bounded
        // single-layer plan before this page omits it. A plan refused only by this page stays
        // cached so a later page with room can admit it.
        let mut refused = None;
        let mut accepted = None;
        for single_layer in [false, true] {
            let Some(candidate) = valid(make(room_images, room_bytes, single_layer)) else { continue };
            if admits(&candidate.0) {
                accepted = Some((candidate, single_layer));
                break;
            }
            refused = Some((candidate, single_layer));
        }
        if let Some(((ops, images, bytes), single_layer)) = accepted {
            self.fallback_images += images;
            self.fallback_bytes = self.fallback_bytes.saturating_add(bytes);
            self.fallbacks.insert(key, ops);
            if single_layer {
                self.single_layer_fallbacks.insert(key);
            } else {
                self.single_layer_fallbacks.remove(&key);
            }
            return self.fallbacks.get(&key).map(Vec::as_slice);
        }
        if let Some(((ops, images, bytes), single_layer)) = refused {
            self.fallback_images += images;
            self.fallback_bytes = self.fallback_bytes.saturating_add(bytes);
            self.fallbacks.insert(key, ops);
            if single_layer {
                self.single_layer_fallbacks.insert(key);
            } else {
                self.single_layer_fallbacks.remove(&key);
            }
            log::warn!("chart fallback does not fit the page's remaining image allowance; leaving the chart out instead of a partial image");
            return None;
        }
        // Keep capacity-based rejections separate from permanent rasterisation failures: a chart
        // that could not fit while other plans held the cache is retried after room is freed.
        if capacity_limited {
            self.capacity_rejected_fallbacks.insert(key);
        } else {
            self.rejected_fallbacks.insert(key);
        }
        None
    }

    pub(super) fn chart(&mut self, key: (usize, usize), render: impl FnOnce() -> Vec<gridcraft_chart::Prim>) -> Option<&[gridcraft_chart::Prim]> {
        if self.rejected_charts.contains(&key) {
            return None;
        }
        let (prims, cost, payloads, cached) = match self.charts.remove(&key) {
            Some((prims, cost, payloads)) => (prims, cost, payloads, true),
            None => {
                let prims = render();
                let cost = super::chart_cost(&prims);
                // Tiles clone one shared allocation; keep each payload once per drawing.
                let mut seen = std::collections::HashSet::new();
                let payloads: Vec<(usize, u64)> = prims
                    .iter()
                    .filter_map(|p| match p {
                        gridcraft_chart::Prim::Image { data, .. } => {
                            let ptr = data.as_ptr() as usize;
                            seen.insert(ptr).then_some((ptr, data.len() as u64))
                        }
                        _ => None,
                    })
                    .collect();
                (prims, cost, payloads, false)
            }
        };
        // Charge only payloads no cached chart holds yet; a shared `Arc` is resident once.
        let image_charge: u64 =
            if cached { 0 } else { payloads.iter().filter(|(ptr, _)| !self.chart_payloads.contains_key(ptr)).map(|(_, len)| *len).sum() };
        if self.chart_prims.saturating_add(cost) > super::MAX_CHART_PRIMS
            || self.chart_image_bytes.saturating_add(image_charge) > MAX_CHART_IMAGE_BYTES
        {
            if cached {
                self.release_payloads(&payloads);
            }
            self.rejected_charts.insert(key);
            return None;
        }
        if !cached {
            for (ptr, len) in &payloads {
                let entry = self.chart_payloads.entry(*ptr).or_insert((*len, 0));
                entry.1 += 1;
            }
            self.chart_image_bytes = self.chart_image_bytes.saturating_add(image_charge);
        }
        self.chart_prims += cost;
        Some(&self.charts.entry(key).or_insert((prims, cost, payloads)).0)
    }

    /// Releases the payload charges a dropped drawing held; the last chart frees the allocation's
    /// charge.
    fn release_payloads(&mut self, payloads: &[(usize, u64)]) {
        for (ptr, len) in payloads {
            if let Some((charged, count)) = self.chart_payloads.get_mut(ptr) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    self.chart_image_bytes = self.chart_image_bytes.saturating_sub(*charged);
                    self.chart_payloads.remove(ptr);
                }
            } else {
                self.chart_image_bytes = self.chart_image_bytes.saturating_sub(*len);
            }
        }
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

fn anchor_rect(sh: &Sheet, a: &Anchor) -> (f64, f64, f64, f64) {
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

/// Scales primitive geometry and stroke/font lengths by the per-axis factors (`sx`/`sy`, chart
/// points -> rounded fallback bitmap pixels) so the bitmap stretched over the chart frame lines
/// up with the separately drawn vector text labels. Text primitives are left untouched; the
/// rasteriser skips them.
fn scale_prims(prims: &[gridcraft_chart::Prim], sx: f32, sy: f32) -> Vec<gridcraft_chart::Prim> {
    use gridcraft_chart::Prim;
    let stroke_scale = (sx + sy) * 0.5;
    let radius_scale = sx.min(sy);
    let pts = |pts: &[[f32; 2]]| pts.iter().map(|&[x, y]| [x * sx, y * sy]).collect::<Vec<_>>();
    let stroke = |stroke: &Option<(gridcraft_chart::Rgba, f32)>| stroke.map(|(color, width)| (color, width * stroke_scale));
    prims
        .iter()
        .map(|p| match p {
            Prim::Rect { x, y, w, h, fill, stroke: s, radius } => {
                Prim::Rect { x: x * sx, y: y * sy, w: w * sx, h: h * sy, fill: *fill, stroke: stroke(s), radius: radius * radius_scale }
            }
            Prim::Line { pts: line, color, width, dash } => Prim::Line { pts: pts(line), color: *color, width: width * stroke_scale, dash: *dash },
            Prim::Polygon { pts: poly, fill, stroke: s } => Prim::Polygon { pts: pts(poly), fill: *fill, stroke: stroke(s) },
            Prim::Wedge { cx, cy, r_outer, r_inner, a0, a1, fill, stroke: s } => Prim::Wedge {
                cx: cx * sx,
                cy: cy * sy,
                r_outer: r_outer * radius_scale,
                r_inner: r_inner * radius_scale,
                a0: *a0,
                a1: *a1,
                fill: *fill,
                stroke: stroke(s),
            },
            Prim::Circle { cx, cy, r, fill, stroke: s } => {
                Prim::Circle { cx: cx * sx, cy: cy * sy, r: r * radius_scale, fill: *fill, stroke: stroke(s) }
            }
            Prim::Image { x, y, w, h, data, mime, alpha, source, clip, fallback, fallback_clip, decorative } => Prim::Image {
                x: x * sx,
                y: y * sy,
                w: w * sx,
                h: h * sy,
                data: data.clone(),
                mime: mime.clone(),
                alpha: *alpha,
                source: *source,
                clip: clip.as_ref().map(|c| std::sync::Arc::new(pts(c))),
                fallback: *fallback,
                fallback_clip: fallback_clip.as_ref().map(|c| pts(c)),
                decorative: *decorative,
            },
            Prim::Text { .. } => p.clone(),
        })
        .collect()
}

/// One step of a chart fallback before rasterisation.
#[derive(Debug)]
enum PlanStep {
    Shapes(Vec<gridcraft_chart::Prim>),
    Text(Vec<gridcraft_chart::Prim>),
}

type Bounds = (f32, f32, f32, f32);

fn pts_bounds(pts: &[[f32; 2]]) -> Option<Bounds> {
    let mut b = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut any = false;
    for p in pts {
        if p[0].is_finite() && p[1].is_finite() {
            any = true;
            b.0 = b.0.min(p[0]);
            b.1 = b.1.min(p[1]);
            b.2 = b.2.max(p[0]);
            b.3 = b.3.max(p[1]);
        }
    }
    any.then_some(b)
}

/// Half a stroke's width: the stroke paints that far outside its own outline.
fn stroke_half(stroke: &Option<(gridcraft_chart::Rgba, f32)>) -> f32 {
    stroke.as_ref().map_or(0.0, |&(_, width)| if width.is_finite() { width.max(0.0) * 0.5 } else { 0.0 })
}

fn expand(b: Bounds, by: f32) -> Bounds {
    (b.0 - by, b.1 - by, b.2 + by, b.3 + by)
}

/// Conservative chart-space bounds of a non-text primitive, stroke extents included: a border
/// paints half its width outside the shape and covers earlier text just like its fill.
fn shape_bounds(p: &gridcraft_chart::Prim) -> Option<Bounds> {
    use gridcraft_chart::Prim;
    match p {
        Prim::Rect { x, y, w, h, stroke, .. } => {
            if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) {
                return None;
            }
            Some(expand((x.min(x + w), y.min(y + h), x.max(x + w), y.max(y + h)), stroke_half(stroke)))
        }
        Prim::Image { x, y, w, h, .. } => {
            (x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()).then_some((x.min(x + w), y.min(y + h), x.max(x + w), y.max(y + h)))
        }
        Prim::Line { pts, width, .. } => {
            let b = pts_bounds(pts)?;
            let w = if width.is_finite() { width.max(0.0) * 0.5 } else { 0.0 };
            Some(expand(b, w))
        }
        Prim::Polygon { pts, stroke, .. } => Some(expand(pts_bounds(pts)?, stroke_half(stroke))),
        Prim::Wedge { cx, cy, r_outer, stroke, .. } => {
            if !(cx.is_finite() && cy.is_finite() && r_outer.is_finite()) {
                return None;
            }
            Some(expand((cx - r_outer, cy - r_outer, cx + r_outer, cy + r_outer), stroke_half(stroke)))
        }
        Prim::Circle { cx, cy, r, stroke, .. } => {
            if !(cx.is_finite() && cy.is_finite() && r.is_finite()) {
                return None;
            }
            Some(expand((cx - r, cy - r, cx + r, cy + r), stroke_half(stroke)))
        }
        Prim::Text { .. } => None,
    }
}

/// Chart-space bounds of a text primitive, measured with the PDF font.
fn text_bounds(p: &gridcraft_chart::Prim) -> Option<Bounds> {
    let gridcraft_chart::Prim::Text { x, y, text, size, bold, format, align, valign, rotation, .. } = p else {
        return None;
    };
    if ![x, y, size].iter().all(|v| v.is_finite()) || *size <= 0.0 {
        return None;
    }
    let w = gridcraft_chart::Measure::text_width_font(&PdfMeasure, text, *size, *bold, format.name.as_deref());
    let (x0, x1) = match align {
        gridcraft_chart::HAlign::Left => (*x, *x + w),
        gridcraft_chart::HAlign::Center => (*x - w * 0.5, *x + w * 0.5),
        gridcraft_chart::HAlign::Right => (*x - w, *x),
    };
    let (y0, y1) = match valign {
        gridcraft_chart::VAlign::Top => (*y - *size * 0.1, *y + *size * 1.15),
        gridcraft_chart::VAlign::Middle => (*y - *size * 0.65, *y + *size * 0.6),
        gridcraft_chart::VAlign::Bottom => (*y - *size * 1.15, *y + *size * 0.1),
    };
    if rotation.is_finite() && rotation.abs() > 1e-3 {
        // Rotate the unrotated box around the anchor with the same matrix painting uses
        // (`draw_prims` turns each offset by `rotation` about `(x, y)`), then take the
        // axis-aligned box around the four rotated corners.
        let (sn, cs) = rotation.sin_cos();
        let corners = [(x0 - x, y0 - y), (x1 - x, y0 - y), (x1 - x, y1 - y), (x0 - x, y1 - y)];
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for (dx, dy) in corners {
            let rx = x + dx * cs - dy * sn;
            let ry = y + dx * sn + dy * cs;
            min_x = min_x.min(rx);
            min_y = min_y.min(ry);
            max_x = max_x.max(rx);
            max_y = max_y.max(ry);
        }
        return Some((min_x, min_y, max_x, max_y));
    }
    Some((x0, y0, x1, y1))
}

fn bounds_overlap(a: Bounds, b: Bounds) -> bool {
    a.0 < b.2 && a.2 > b.0 && a.1 < b.3 && a.3 > b.1
}

fn push_text_step(steps: &mut Vec<PlanStep>, text: Vec<gridcraft_chart::Prim>) {
    if text.is_empty() {
        return;
    }
    if let Some(PlanStep::Text(existing)) = steps.last_mut() {
        existing.extend(text);
    } else {
        steps.push(PlanStep::Text(text));
    }
}

/// Planning visits of later shape bounds allowed before falling back to the simple layered plan.
const FALLBACK_PLAN_WORK: u64 = 1_000_000;

/// Partitions a chart's primitives into raster layers and text runs in drawing order. Text that
/// a later shape overlaps is kept between the shape layers around it; text no later shape
/// overlaps is drawn after the shapes, unchanged. Text stays in its original relative order.
fn fallback_plan(prims: &[gridcraft_chart::Prim]) -> Vec<PlanStep> {
    fallback_plan_with_work(prims, FALLBACK_PLAN_WORK)
}

fn fallback_plan_with_work(prims: &[gridcraft_chart::Prim], mut work: u64) -> Vec<PlanStep> {
    use gridcraft_chart::Prim;
    let shape_items: Vec<(usize, Bounds)> =
        prims.iter().enumerate().filter_map(|(i, p)| (!matches!(p, Prim::Text { .. })).then(|| shape_bounds(p).map(|b| (i, b))).flatten()).collect();
    let text_b: Vec<Option<Bounds>> = prims.iter().map(text_bounds).collect();
    let mut steps = Vec::new();
    let mut pending_shapes = Vec::new();
    let mut pending_text = Vec::new();
    for (i, p) in prims.iter().enumerate() {
        if matches!(p, Prim::Text { .. }) {
            let mut covered = false;
            if let Some(tb) = text_b[i] {
                let from = shape_items.partition_point(|(idx, _)| *idx <= i);
                for &(_, sb) in &shape_items[from..] {
                    if work == 0 {
                        return simple_fallback_plan(prims);
                    }
                    work -= 1;
                    if bounds_overlap(tb, sb) {
                        covered = true;
                        break;
                    }
                }
            }
            if covered {
                if !pending_shapes.is_empty() {
                    steps.push(PlanStep::Shapes(std::mem::take(&mut pending_shapes)));
                }
                push_text_step(&mut steps, std::mem::take(&mut pending_text));
                push_text_step(&mut steps, vec![p.clone()]);
            } else {
                pending_text.push(p.clone());
            }
        } else {
            pending_shapes.push(p.clone());
        }
    }
    if !pending_shapes.is_empty() {
        steps.push(PlanStep::Shapes(pending_shapes));
    }
    push_text_step(&mut steps, pending_text);
    steps
}

/// The bounded single-layer fallback: all shapes in one bitmap, all text over it.
fn simple_fallback_plan(prims: &[gridcraft_chart::Prim]) -> Vec<PlanStep> {
    use gridcraft_chart::Prim;
    let shapes: Vec<_> = prims.iter().filter(|p| !matches!(p, Prim::Text { .. })).cloned().collect();
    let text: Vec<_> = prims.iter().filter(|p| matches!(p, Prim::Text { .. })).cloned().collect();
    let mut steps = Vec::new();
    if !shapes.is_empty() {
        steps.push(PlanStep::Shapes(shapes));
    }
    push_text_step(&mut steps, text);
    steps
}

/// The raster layer count and RGBA bytes a fallback plan charges to the document allowance.
fn fallback_charge(ops: &[FallbackOp]) -> (usize, u64) {
    let images = ops.iter().filter(|op| matches!(op, FallbackOp::Image(_))).count();
    let bytes: u64 = ops
        .iter()
        .filter_map(|op| match op {
            FallbackOp::Image((rgba, ..)) => Some(rgba.len() as u64),
            FallbackOp::Text(_) => None,
        })
        .sum();
    (images, bytes)
}

/// Rasterises `prims` into ordered layers and text runs within the document's fallback image count
/// and bytes. `single_layer` forces the bounded single-layer plan; otherwise the layered plan is
/// used when it fits. Returns `None` when the requested plan cannot fit the allowance.
#[allow(clippy::too_many_arguments)]
fn build_fallback_ops(
    prims: &[gridcraft_chart::Prim],
    wpx: u32,
    hpx: u32,
    sx: f32,
    sy: f32,
    max_images: usize,
    max_bytes: u64,
    single_layer: bool,
) -> Option<Vec<FallbackOp>> {
    let layer_bytes = u64::from(wpx).saturating_mul(u64::from(hpx)).saturating_mul(4);
    let layers_in = |plan: &[PlanStep]| plan.iter().filter(|s| matches!(s, PlanStep::Shapes(_))).count();
    let mut plan = if single_layer { simple_fallback_plan(prims) } else { fallback_plan(prims) };
    let max_layers = MAX_FALLBACK_LAYERS.min(max_images);
    let layers = layers_in(&plan);
    if layers == 0 || layers > max_layers || layer_bytes.saturating_mul(layers as u64) > max_bytes {
        if single_layer {
            return None;
        }
        plan = simple_fallback_plan(prims);
        let simple_layers = layers_in(&plan);
        if simple_layers == 0 || simple_layers > max_images || layer_bytes.saturating_mul(simple_layers as u64) > max_bytes {
            return None;
        }
    }
    let mut ops = Vec::with_capacity(plan.len());
    for step in plan {
        match step {
            PlanStep::Shapes(shapes) => {
                let scaled = scale_prims(&shapes, sx, sy);
                // Every layer starts transparent: the renderer emits the configured chart-area
                // fill (normally white), so a transparent chart stays transparent instead of
                // gaining an opaque white backing in the raster fallback.
                let (rgba, complete) = gridcraft_chart::rasterize_checked(&scaled, wpx, hpx, [0, 0, 0, 0]);
                if !complete {
                    log::warn!("chart fallback raster exhausted its scan-work allowance; leaving the chart out instead of a partial image");
                    return None;
                }
                ops.push(FallbackOp::Image((rgba, wpx, hpx)));
            }
            PlanStep::Text(text) => {
                if !text.is_empty() {
                    ops.push(FallbackOp::Text(text));
                }
            }
        }
    }
    Some(ops)
}

/// Draws charts, pictures, shapes and sparklines overlapping the body block of a page.
/// `pics` memoizes decoded pictures for the whole render (one page at a time draws each
/// picture again, but the decode happens once).
pub(super) fn draw_objects(pg: &mut Page, wb: &Workbook, si: usize, sh: &Sheet, b: &Block, pics: &mut PicCache) {
    let block = b.range();
    let (sx0, sy0) = (sh.col_left(block.start.col), sh.row_top(block.start.row));
    let (sx1, sy1) = (sh.col_left(block.end.col.saturating_add(1)), sh.row_top(block.end.row.saturating_add(1)));
    let (bx, by) = (b.xs.first().copied().unwrap_or(0.0), b.ys.first().copied().unwrap_or(0.0));
    let (bw, bh) = (b.xs.last().copied().unwrap_or(bx) - bx, b.ys.last().copied().unwrap_or(by) - by);
    let visible = |r: (f64, f64, f64, f64)| r.2 > 0.0 && r.3 > 0.0 && r.0 < sx1 && r.0 + r.2 > sx0 && r.1 < sy1 && r.1 + r.3 > sy0;
    // A horizontal or vertical line has a zero-height/zero-width anchor but a visible stroke.
    let stroke_visible = |r: (f64, f64, f64, f64)| (r.2 > 0.0 || r.3 > 0.0) && r.0 <= sx1 && r.0 + r.2 >= sx0 && r.1 <= sy1 && r.1 + r.3 >= sy0;
    let place = |r: (f64, f64, f64, f64)| {
        (b.text_x(bx + ((r.0 - sx0) as f32) * b.k, r.2 as f32 * b.k), by + ((r.1 - sy0) as f32) * b.k, r.2 as f32 * b.k, r.3 as f32 * b.k)
    };
    pg.save();
    pg.clip_rect(b.text_x(bx, bw), by, bw, bh);
    draw_sparklines(pg, wb, si, sh, b, block);
    for (imi, im) in sh.images.iter().enumerate() {
        let r = anchor_rect(sh, &im.anchor);
        if !visible(r) {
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
    for shp in &sh.shapes {
        let r = anchor_rect(sh, &shp.anchor);
        if !stroke_visible(r) {
            continue;
        }
        let (x, y, w, h) = place(r);
        if shp.kind == ShapeKind::Equation {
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
            continue;
        }
        draw_shape(pg, wb, shp, b, (x, y, w, h));
    }
    for (chi, ch) in sh.charts.iter().enumerate() {
        let r = anchor_rect(sh, &ch.anchor);
        if !visible(r) {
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
        } else {
            // The vector allowance is full. Preserve the chart as a bounded raster rather than
            // omitting it; a complete-chart fallback is not decoration, so it uses the document
            // image room directly instead of the optional-effect reserve.
            let (ix, iy, iw, ih) = place(r);
            // The plan is built against the document's fallback cache allowance and preflighted
            // with the PDF backend's own admission rules: a layer the page refuses would leave a
            // partial chart behind, and a cached plan that no longer fits a later page is retried
            // as the bounded single-layer plan before the chart is omitted.
            let mut rebuilt: Option<(Vec<gridcraft_chart::Prim>, u32, u32, f32, f32)> = None;
            if let Some(ops) = pics.chart_fallback(
                (si, chi),
                |max_images, max_bytes, single_layer| {
                    let (prims, wpx, hpx, sx, sy) = rebuilt.get_or_insert_with(|| {
                        let data = gridcraft_chart::resolve(wb, si, ch);
                        let prims = gridcraft_chart::render(ch, &data, r.2 as f32, r.3 as f32, &PdfMeasure);
                        let max_side = 1600.0_f64;
                        let scale = (max_side / r.2.max(r.3).max(1.0)).min(2.0);
                        let wpx = (r.2 * scale).round().clamp(1.0, max_side) as u32;
                        let hpx = (r.3 * scale).round().clamp(1.0, max_side) as u32;
                        // The bitmaps are stretched over the chart frame, so their geometry must
                        // be rendered in bitmap pixels: scale the shape primitives to match while
                        // the vector text stays in chart points under the same frame transform.
                        let (sx, sy) = (if r.2 > 0.0 { wpx as f32 / r.2 as f32 } else { 1.0 }, if r.3 > 0.0 { hpx as f32 / r.3 as f32 } else { 1.0 });
                        (prims, wpx, hpx, sx, sy)
                    });
                    build_fallback_ops(prims, *wpx, *hpx, *sx, *sy, max_images, max_bytes, single_layer)
                },
                |ops| {
                    pg.admits_images(ops.iter().filter_map(|op| match op {
                        FallbackOp::Image((rgba, wpx, hpx)) => Some((rgba.as_slice(), [*wpx, *hpx])),
                        FallbackOp::Text(_) => None,
                    }))
                },
            ) {
                let mut admitted = true;
                for op in ops {
                    match op {
                        FallbackOp::Image((rgba, wpx, hpx)) => {
                            if !pg.image_rgba(Rect::new(ix, iy, iw, ih), rgba, [*wpx, *hpx]) {
                                admitted = false;
                                log::warn!("chart fallback layer was refused by the page after preflight");
                            }
                        }
                        FallbackOp::Text(text) if admitted => draw_prims(pg, text, Xf { ox: ix, oy: iy, k: b.k }),
                        FallbackOp::Text(_) => {}
                    }
                }
            }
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
        let mut prims = gridcraft_chart::render_sparkline(sp.kind, &vals, [color[0], color[1], color[2], 255], sp.markers, wpx, hpx);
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

fn shade_rgb(c: [u8; 3], shade: f32) -> [u8; 3] {
    let f = |v: u8| (f32::from(v) * shade).round().clamp(0.0, 255.0) as u8;
    [f(c[0]), f(c[1]), f(c[2])]
}

fn draw_shape(pg: &mut Page, wb: &Workbook, shp: &gridcraft_model::Shape, b: &Block, (x, y, w, h): (f32, f32, f32, f32)) {
    let fill = rgb_of(shp.fill, wb);
    let line = rgb_of(shp.line, wb).filter(|_| !shp.format.no_line).map(|c| (c, (0.75 * b.k).max(0.25)));
    let angle = if shp.rotation.is_finite() { shp.rotation.to_radians() } else { 0.0 };
    let (sn, cs) = angle.sin_cos();
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let turn = |[px, py]: [f32; 2]| {
        let (dx, dy) = (px - cx, py - cy);
        [cx + dx * cs - dy * sn, cy + dx * sn + dy * cs]
    };
    if let Some(preset) = shp.preset {
        // A preset's geometry is authored in the box's local frame, y down; the block's scale
        // and the shape's rotation are applied on the way to the page.
        let paths = gridcraft_shapes::geometry(preset, w, h);
        let turned: Vec<Vec<[f32; 2]>> = paths.iter().map(|path| path.points.iter().map(|&[px, py]| turn([x + px, y + py])).collect()).collect();
        for (i, path) in paths.iter().enumerate() {
            if !path.closed {
                // A pre-PR fallback (line, then fill, then black) so an imported connector
                // whose line colour comes from a style reference still prints its shaft.
                let (c, _) = line.unwrap_or((fill.unwrap_or([0, 0, 0]), 0.0));
                // Open preset paths keep the legacy connector stroke width.
                pg.polyline(&turned[i], (1.0 * b.k).max(0.3), c, &[]);
                continue;
            }
            let holes = gridcraft_shapes::holes(&paths, i);
            if path.hole {
                continue; // cut out of the outline before it, which strokes it
            }
            let body_unstroked = (i == 0 && gridcraft_shapes::borderless_callout(preset)) || !path.stroke;
            let stroke = if body_unstroked { None } else { line };
            let path_fill = fill.map(|color| shade_rgb(color, path.shade));
            if holes.is_empty() {
                pg.polygon(&turned[i], path_fill, stroke);
            } else {
                // One even-odd path: the inner contour leaves the page beneath the shape visible.
                let mut contours: Vec<&[[f32; 2]]> = vec![turned[i].as_slice()];
                contours.extend(holes.into_iter().map(|j| turned[j].as_slice()));
                pg.compound(&contours, path_fill, stroke);
            }
        }
        // An open-path preset with `kind: Arrow` (an imported connector, or insert.shape's
        // arrow preset) draws the head on its final segment; closed block-arrow presets
        // already contain their own head.
        if shp.kind == ShapeKind::Arrow
            && let Some(path) = paths.iter().rev().find(|p| !p.closed)
            && path.points.len() >= 2
        {
            let from = path.points[path.points.len() - 2];
            let tip = path.points[path.points.len() - 1];
            let c = line.map(|l| l.0).or(fill).unwrap_or([0, 0, 0]);
            let ang = (tip[1] - from[1]).atan2(tip[0] - from[0]);
            let al = 8.0 * b.k;
            let back = |da: f32| turn([x + tip[0] - al * (ang + da).cos(), y + tip[1] - al * (ang + da).sin()]);
            pg.polygon(&[turn([x + tip[0], y + tip[1]]), back(0.4), back(-0.4)], Some(c), None);
        }
    } else {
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
            ShapeKind::Line | ShapeKind::Arrow => {
                let c = line.map(|l| l.0).or(fill).unwrap_or([0, 0, 0]);
                let [x0, y0] = turn([x, y]);
                let [x1, y1] = turn([x + w, y + h]);
                pg.stroke_line(x0, y0, x1, y1, (1.0 * b.k).max(0.3), c);
                if shp.kind == ShapeKind::Arrow {
                    let ang = h.atan2(w);
                    let al = 8.0 * b.k;
                    let p = |da: f32| turn([x + w - al * (ang + da).cos(), y + h - al * (ang + da).sin()]);
                    pg.polygon(&[turn([x + w, y + h]), p(0.4), p(-0.4)], Some(c), None);
                }
            }
            _ => {
                let pts = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(turn);
                pg.polygon(&pts, fill, line);
            }
        }
    }
    if shp.text.is_empty() {
        return;
    }
    use gridcraft_model::{ShapeTextAlign, ShapeTextAnchor};
    let fm = &shp.format;
    let text_box = shp.kind == ShapeKind::TextBox;
    let size = fm.font_size.unwrap_or(11.0).clamp(1.0, 4000.0) * b.scale;
    let font = Font::styled(Font::family_for(fm.font.as_deref().unwrap_or("")), fm.bold, fm.italic);
    let color = fm.text_color.and_then(|c| rgb_of(c, wb)).unwrap_or([0, 0, 0]);
    let align = fm.align.unwrap_or(if text_box { ShapeTextAlign::Left } else { ShapeTextAlign::Center });
    let anchor = fm.anchor.unwrap_or(if text_box { ShapeTextAnchor::Top } else { ShapeTextAnchor::Middle });
    let lines = wrap_lines(&shp.text, font, size, (w - 4.0 * b.k).max(size), TextDirection::Auto);
    let block_h = lines.len().min(500) as f32 * size * 1.2;
    let mut yy = match anchor {
        ShapeTextAnchor::Top => y + 2.0 * b.k,
        ShapeTextAnchor::Middle => y + (h - block_h) / 2.0,
        ShapeTextAnchor::Bottom => y + h - 2.0 * b.k - block_h,
    } + size * 0.8;
    for l in lines.iter().take(500) {
        let lw = gridcraft_pdf::text_width_with_direction(font, size, &l.text, l.direction);
        let lx = match align {
            ShapeTextAlign::Left => x + 2.0 * b.k,
            ShapeTextAlign::Center => x + (w - lw) / 2.0,
            ShapeTextAlign::Right => x + w - 2.0 * b.k - lw,
        };
        // WordArt's drop shadow: the line again, offset, in the shadow colour (under the text).
        if let Some(sc) = fm.text_shadow.and_then(|c| rgb_of(c, wb)) {
            let off = (size * 0.06).max(0.5);
            let [sx, sy] = turn([lx + off, yy + off]);
            pg.text_rotated_with_direction(Baseline { origin: Point::new(sx, sy), angle }, size, font, sc, &l.text, l.direction);
        }
        // WordArt's text outline, as on screen: the line in the outline colour, offset in eight
        // directions by half the outline width, under the filled text.
        if let Some((c, ow)) = fm.text_outline
            && let Some(oc) = rgb_of(c, wb)
        {
            let d = (ow * b.scale / 2.0).clamp(0.25, 20.0);
            for (dx, dy) in [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (0.0, 1.0), (1.0, 1.0)] {
                let [ox, oy] = turn([lx + dx * d, yy + dy * d]);
                pg.text_rotated_with_direction(Baseline { origin: Point::new(ox, oy), angle }, size, font, oc, &l.text, l.direction);
            }
        }
        let [tx, ty] = turn([lx, yy]);
        pg.text_rotated_with_direction(Baseline { origin: Point::new(tx, ty), angle }, size, font, color, &l.text, l.direction);
        yy += size * 1.2;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FallbackOp, MAX_CHART_FALLBACKS, MAX_FALLBACK_BYTES, PdfMeasure, PicCache, PlanStep, build_fallback_ops, fallback_charge, fallback_plan,
        fallback_plan_with_work, scale_prims, simple_fallback_plan, text_bounds,
    };
    use gridcraft_chart::{HAlign, Measure, Prim, VAlign};
    use gridcraft_model::ChartTextFormat;

    fn text_at(x: f32, y: f32, text: &str) -> Prim {
        Prim::Text {
            role: String::new(),
            format: Box::new(ChartTextFormat::default()),
            x,
            y,
            text: text.into(),
            size: 10.0,
            color: [0, 0, 0, 255],
            bold: false,
            align: HAlign::Left,
            valign: VAlign::Top,
            rotation: 0.0,
        }
    }

    fn rect_at(x: f32, y: f32, w: f32, h: f32) -> Prim {
        Prim::Rect { x, y, w, h, fill: Some([1, 2, 3, 255]), stroke: None, radius: 0.0 }
    }

    #[test]
    fn rotated_title_bounds_cover_the_rotated_text_end() {
        let text = "Gross Revenue";
        let size = 10.0_f32;
        let (x, y) = (100.0_f32, 140.0_f32);
        let w = Measure::text_width_font(&PdfMeasure, text, size, false, None);
        let title = Prim::Text {
            role: "y_axis_title".into(),
            format: Box::new(ChartTextFormat::default()),
            x,
            y,
            text: text.into(),
            size,
            color: [0, 0, 0, 255],
            bold: false,
            align: HAlign::Center,
            valign: VAlign::Top,
            rotation: -std::f32::consts::FRAC_PI_2,
        };
        let b = text_bounds(&title).expect("a finite rotated title has bounds");
        // Rotated -90° about the anchor: the unrotated box (x - w/2..x + w/2, y - 0.1s..y + 1.15s)
        // maps to x - 0.1s..x + 1.15s across and y - w/2..y + w/2 down.
        let close = |a: f32, e: f32, what: &str| assert!((a - e).abs() < 0.02, "{what}: {a} vs {e}");
        close(b.0, x - 0.1 * size, "left edge");
        close(b.2, x + 1.15 * size, "right edge");
        close(b.1, y - w / 2.0, "top edge reaches the title's top end");
        close(b.3, y + w / 2.0, "bottom edge reaches the title's bottom end");
        assert!(b.1 <= y - w / 2.0 + 0.001, "a later shape in the top strip overlaps the rotated title");

        let mut upright = title;
        upright.rotation = 0.0;
        let u = text_bounds(&upright).expect("unrotated bounds");
        assert!((u.0 - (x - w / 2.0)).abs() < 0.01 && (u.2 - (x + w / 2.0)).abs() < 0.01, "unrotated horizontal bounds: {u:?}");
        assert!((u.1 - (y - 0.1 * size)).abs() < 0.01 && (u.3 - (y + 1.15 * size)).abs() < 0.01, "unrotated vertical bounds: {u:?}");
    }

    #[test]
    fn raster_fallback_layers_start_transparent() {
        let prims = vec![rect_at(0.0, 0.0, 50.0, 50.0)];
        let ops = build_fallback_ops(&prims, 100, 100, 1.0, 1.0, 8, 1_000_000, false).expect("one layer fits");
        let FallbackOp::Image((rgba, w, h)) = &ops[0] else { panic!("expected a raster layer") };
        assert_eq!((*w, *h), (100, 100));
        let alpha = |x: usize, y: usize| rgba[(y * 100 + x) * 4 + 3];
        assert_eq!(alpha(99, 99), 0, "the area outside the chart's shapes stays transparent");
        assert_eq!(alpha(10, 10), 255, "the drawn shape keeps its own pixels");
    }

    #[test]
    fn fallback_plan_keeps_text_under_a_later_covering_shape() {
        // A covered label sits between the shapes before it and the opaque legend over it: the
        // plan must draw the legend bitmap after the label, not move the label above everything.
        let prims = vec![rect_at(0.0, 0.0, 100.0, 100.0), text_at(50.0, 50.0, "42"), rect_at(40.0, 40.0, 20.0, 20.0), text_at(42.0, 42.0, "Legend")];
        let plan = fallback_plan(&prims);
        let kinds: Vec<&str> = plan.iter().map(|s| if matches!(s, PlanStep::Shapes(_)) { "shape" } else { "text" }).collect();
        assert_eq!(kinds, ["shape", "text", "shape", "text"], "label is drawn between the two shape layers");
        match &plan[1] {
            PlanStep::Text(t) => assert_eq!(t.len(), 1, "the covered label is its own text run"),
            other => panic!("expected a text run, got {other:?}"),
        }
        match &plan[3] {
            PlanStep::Text(t) => assert!(matches!(&t[0], Prim::Text { text, .. } if text == "Legend")),
            other => panic!("expected a text run, got {other:?}"),
        }
    }

    #[test]
    fn fallback_plan_keeps_a_label_covered_only_by_a_later_border() {
        // A 10-point Helvetica "M" at (20, 20) ends near x=28.33; a later rectangle at x=30 with a
        // 10-point stroke paints from x=25 over it, so the label stays under the later shape layer.
        let bordered = Prim::Rect { x: 30.0, y: 15.0, w: 10.0, h: 10.0, fill: None, stroke: Some(([0, 0, 0, 255], 10.0)), radius: 0.0 };
        let plan = fallback_plan(&[text_at(20.0, 20.0, "M"), bordered]);
        let kinds: Vec<&str> = plan.iter().map(|s| if matches!(s, PlanStep::Shapes(_)) { "shape" } else { "text" }).collect();
        assert_eq!(kinds, ["text", "shape"], "the border over the label keeps the label under the later shape layer");
        // Without the stroke the rectangle starts at x=30 and covers nothing.
        let plain_rect = Prim::Rect { x: 30.0, y: 15.0, w: 10.0, h: 10.0, fill: None, stroke: None, radius: 0.0 };
        let plain = fallback_plan(&[text_at(20.0, 20.0, "M"), plain_rect]);
        let kinds: Vec<&str> = plain.iter().map(|s| if matches!(s, PlanStep::Shapes(_)) { "shape" } else { "text" }).collect();
        assert_eq!(kinds, ["shape", "text"], "an uncovered label stays over the single shape layer");
    }

    #[test]
    fn a_page_local_refusal_lets_a_later_page_retry_the_fallback() {
        let plan = || vec![FallbackOp::Image((vec![255u8; 100 * 100 * 4], 100, 100))];
        let mut cache = PicCache::default();
        let key = (0usize, 0usize);
        // The first page has no room left: the chart is left out, but not rejected for good.
        assert!(cache.chart_fallback(key, |_, _, _| Some(plan()), |_| false).is_none());
        assert!(!cache.rejected_fallbacks.contains(&key), "a page-local refusal is not permanent");
        // A later page with room admits the cached plan without building a new one.
        let ops = cache.chart_fallback(key, |_, _, _| panic!("the cached plan is reused"), |_| true).expect("the cached plan");
        assert_eq!(ops.len(), 1);
    }

    #[test]
    fn a_cached_fallback_plan_retries_the_single_layer_plan_on_a_later_page() {
        let plan = |layers: usize| -> Vec<FallbackOp> { (0..layers).map(|_| FallbackOp::Image((vec![255u8; 100 * 100 * 4], 100, 100))).collect() };
        let mut cache = PicCache::default();
        let key = (0usize, 0usize);
        let make = |_, _, single: bool| Some(plan(if single { 1 } else { 2 }));
        // The first page admits the two-layer plan and caches it.
        let ops = cache.chart_fallback(key, make, |_| true).expect("layered plan");
        assert_eq!(ops.len(), 2);
        assert_eq!(cache.fallback_images, 2);
        // A later page's smaller allowance refuses the cached plan; the single-layer plan is
        // built, admitted, and replaces it in the cache.
        let ops = cache.chart_fallback(key, make, |ops| ops.len() == 1).expect("single-layer fallback");
        assert_eq!(ops.len(), 1, "the bounded single-layer plan is retained after the cached plan stops fitting");
        assert_eq!(cache.fallback_images, 1, "the replaced plan's image charge is released");
        // Once admitted, the retained plan serves later pages without re-entering the builder.
        let ops = cache.chart_fallback(key, |_, _, _| panic!("cached single-layer plan reused"), |ops| ops.len() == 1).expect("cached plan");
        assert_eq!(ops.len(), 1);
    }

    #[test]
    fn a_refused_cached_plan_keeps_its_room_for_a_later_page() {
        let plan = |layers: usize| -> Vec<FallbackOp> { (0..layers).map(|_| FallbackOp::Image((vec![255u8; 100 * 100 * 4], 100, 100))).collect() };
        let mut cache = PicCache::default();
        let key = (0usize, 0usize);
        // Fill all sixteen fallback images with two cached eight-layer charts.
        let eight = |_: usize, _: u64, _: bool| Some(plan(8));
        assert_eq!(cache.chart_fallback((0, 0), eight, |_| true).map(|ops| ops.len()), Some(8));
        assert_eq!(cache.chart_fallback((0, 1), eight, |_| true).map(|ops| ops.len()), Some(8));
        assert_eq!(cache.fallback_images, MAX_CHART_FALLBACKS);
        // The page refuses key (0, 0); its single-layer replacement is refused too. The cached
        // plan must stay charged and the key must not become permanently rejected.
        assert!(cache.chart_fallback((0, 0), |_, _, single| Some(plan(if single { 1 } else { 8 })), |_| false).is_none());
        assert!(!cache.rejected_fallbacks.contains(&key), "a page refusal keeps the cached plan available");
        assert_eq!(cache.fallback_images, MAX_CHART_FALLBACKS, "the cached plan's charge is preserved");
        // A later page with room reuses the cached plan without rebuilding it.
        let ops = cache.chart_fallback(key, |_, _, _| panic!("cached plan reused"), |_| true).expect("the cached plan");
        assert_eq!(ops.len(), 8);
    }

    #[test]
    fn a_refused_cached_plan_replacement_is_retained_for_a_later_page() {
        let layer = || FallbackOp::Image((vec![255u8; 100 * 100 * 4], 100, 100));
        let plan = |layers: usize| -> Vec<FallbackOp> { (0..layers).map(|_| layer()).collect() };
        let mut cache = PicCache::default();
        let key = (0usize, 0usize);
        // An earlier page admits and caches the layered plan.
        let ops = cache.chart_fallback(key, |_, _, _| Some(plan(2)), |_| true).expect("layered plan");
        assert_eq!(ops.len(), 2);
        // A page that refuses both the cached plan and its single-layer replacement builds that
        // replacement once and retains it.
        let mut builds = 0;
        let mut make = |_: usize, _: u64, single: bool| {
            builds += 1;
            Some(plan(if single { 1 } else { 2 }))
        };
        assert!(cache.chart_fallback(key, &mut make, |_| false).is_none());
        assert_eq!(builds, 1);
        assert_eq!(cache.fallback_images, 2, "the cached plan keeps its charge while its replacement is refused");
        // Another refused page rechecks the retained replacement without rebuilding it.
        assert!(cache.chart_fallback(key, |_, _, _| panic!("retained replacement must not rebuild"), |_| false).is_none());
        assert!(!cache.rejected_fallbacks.contains(&key));
        // A page that admits only the single-layer replacement uses the retained pixels.
        let ops =
            cache.chart_fallback(key, |_, _, _| panic!("retained replacement must not rebuild"), |ops| ops.len() == 1).expect("retained replacement");
        assert_eq!(ops.len(), 1);
        assert_eq!(cache.fallback_images, 1);
    }

    #[test]
    fn a_cached_plan_replacement_credits_its_bytes() {
        let layer = |bytes: usize| FallbackOp::Image((vec![255u8; bytes], 100, 100));
        let mut cache = PicCache::default();
        let key = (0usize, 0usize);
        let old = vec![layer(10_000), layer(10_000)];
        let (old_images, old_bytes) = fallback_charge(&old);
        cache.fallbacks.insert(key, old);
        cache.fallback_images = old_images;
        // Pretend other charts hold the rest of the byte budget.
        cache.fallback_bytes = MAX_FALLBACK_BYTES;
        let make = |room_images: usize, room_bytes: u64, single: bool| {
            (room_images > 0 && room_bytes >= 10_000).then(|| (0..(if single { 1 } else { 2 })).map(|_| layer(10_000)).collect())
        };
        let ops = cache.chart_fallback(key, make, |ops| ops.len() == 1).expect("replacement admitted with the old plan's bytes credited");
        assert_eq!(ops.len(), 1);
        assert_eq!(cache.fallback_bytes, MAX_FALLBACK_BYTES - old_bytes + 10_000, "old charge released, replacement charged");
    }

    #[test]
    fn a_page_refused_layered_plan_retries_the_single_layer_plan() {
        let layer = || FallbackOp::Image((vec![255u8; 100 * 100 * 4], 100, 100));
        let mut cache = PicCache::default();
        let key = (0usize, 0usize);
        let make = |_: usize, _: u64, single: bool| Some((0..(if single { 1 } else { 2 })).map(|_| layer()).collect());
        let ops = cache.chart_fallback(key, make, |ops| ops.len() == 1).expect("single-layer plan fits the page");
        assert_eq!(ops.len(), 1);
        assert_eq!(cache.fallback_images, 1);
    }

    #[test]
    fn a_refused_cached_single_layer_plan_is_not_rebuilt() {
        let layer = || FallbackOp::Image((vec![255u8; 100 * 100 * 4], 100, 100));
        let mut cache = PicCache::default();
        let key = (0usize, 0usize);
        let make = |_: usize, _: u64, single: bool| Some((0..(if single { 1 } else { 2 })).map(|_| layer()).collect());
        let ops = cache.chart_fallback(key, make, |ops| ops.len() == 1).expect("single-layer plan is cached");
        assert_eq!(ops.len(), 1);
        // Each refused page checks admission, but does not rebuild the already single-layer plan.
        for _ in 0..3 {
            assert!(cache.chart_fallback(key, |_, _, _| panic!("single-layer plan must not be rebuilt"), |_| false).is_none());
            assert!(!cache.rejected_fallbacks.contains(&key));
        }
        let ops = cache.chart_fallback(key, |_, _, _| panic!("cached plan reused"), |_| true).expect("later page admits it");
        assert_eq!(ops.len(), 1);
    }

    #[test]
    fn a_capacity_rejection_is_retried_after_a_replacement_frees_room() {
        let plan = |layers: usize| -> Vec<FallbackOp> { (0..layers).map(|_| FallbackOp::Image((vec![255u8; 100 * 100 * 4], 100, 100))).collect() };
        let mut cache = PicCache::default();
        let (first, second, third) = ((0usize, 0usize), (0usize, 1usize), (0usize, 2usize));
        let eight = |_: usize, _: u64, _: bool| Some(plan(8));
        assert_eq!(cache.chart_fallback(first, eight, |_| true).map(|ops| ops.len()), Some(8));
        assert_eq!(cache.chart_fallback(second, eight, |_| true).map(|ops| ops.len()), Some(8));
        assert_eq!(cache.fallback_images, MAX_CHART_FALLBACKS);
        // A third chart cannot fit the full cache; it is capacity-rejected, not permanently failed.
        assert!(cache.chart_fallback(third, |_, _, _| Some(plan(1)), |_| true).is_none());
        assert!(cache.capacity_rejected_fallbacks.contains(&third));
        assert!(!cache.rejected_fallbacks.contains(&third));
        // A later page replaces the first eight-layer plan with a one-layer plan, freeing seven slots.
        let ops = cache
            .chart_fallback(first, |_, _, single| Some(plan(if single { 1 } else { 8 })), |ops| ops.len() == 1)
            .expect("single-layer replacement");
        assert_eq!(ops.len(), 1);
        assert_eq!(cache.fallback_images, 9);
        assert!(!cache.capacity_rejected_fallbacks.contains(&third), "freeing allowance clears capacity rejections");
        // The third chart is retried and now fits.
        let ops = cache.chart_fallback(third, |_, _, _| Some(plan(3)), |_| true).expect("third chart now fits");
        assert_eq!(ops.len(), 3);
        assert_eq!(cache.fallback_images, 12);
    }

    #[test]
    fn exhausted_planning_work_uses_the_simple_layered_fallback() {
        let summary = |plan: &[PlanStep]| -> Vec<&'static str> {
            plan.iter().map(|step| if matches!(step, PlanStep::Shapes(_)) { "shape" } else { "text" }).collect()
        };
        let prims = vec![rect_at(0.0, 0.0, 100.0, 100.0), text_at(10.0, 10.0, "Label"), rect_at(0.0, 0.0, 100.0, 100.0)];
        let simple = simple_fallback_plan(&prims);
        assert_eq!(summary(&fallback_plan_with_work(&prims, 0)), summary(&simple));
        let ordered = fallback_plan_with_work(&prims, 100);
        assert_ne!(summary(&ordered), summary(&simple), "within the allowance the covered text stays between shape layers");
    }

    #[test]
    fn fallback_plan_keeps_one_layer_when_no_text_is_covered() {
        let prims = vec![rect_at(0.0, 0.0, 100.0, 100.0), text_at(10.0, 10.0, "Title"), rect_at(80.0, 80.0, 10.0, 10.0)];
        let plan = fallback_plan(&prims);
        let kinds: Vec<&str> = plan.iter().map(|s| if matches!(s, PlanStep::Shapes(_)) { "shape" } else { "text" }).collect();
        assert_eq!(kinds, ["shape", "text"], "uncovered text stays over the single shape layer");
    }

    #[test]
    fn fallback_raster_primitives_scale_into_bitmap_pixels() {
        let prims = vec![
            Prim::Rect { x: 1.0, y: 2.0, w: 3.0, h: 4.0, fill: Some([1, 2, 3, 255]), stroke: Some(([4, 5, 6, 255], 1.0)), radius: 0.5 },
            Prim::Line { pts: vec![[1.0, 2.0], [3.0, 4.0]], color: [0, 0, 0, 255], width: 2.0, dash: false },
            Prim::Circle { cx: 5.0, cy: 6.0, r: 2.0, fill: Some([0, 0, 255, 255]), stroke: Some(([0, 0, 0, 255], 1.0)) },
        ];
        let out = scale_prims(&prims, 2.0, 4.0);
        match &out[0] {
            Prim::Rect { x, y, w, h, stroke, radius, .. } => {
                assert_eq!((*x, *y, *w, *h), (2.0, 8.0, 6.0, 16.0));
                assert_eq!(*radius, 1.0);
                assert_eq!(stroke.map(|(_, width)| width), Some(3.0));
            }
            other => panic!("expected a scaled rect, got {other:?}"),
        }
        match &out[1] {
            Prim::Line { pts, width, .. } => {
                assert_eq!(pts, &vec![[2.0, 8.0], [6.0, 16.0]]);
                assert_eq!(*width, 6.0);
            }
            other => panic!("expected a scaled line, got {other:?}"),
        }
        match &out[2] {
            Prim::Circle { cx, cy, r, stroke, .. } => {
                assert_eq!((*cx, *cy, *r), (10.0, 24.0, 4.0));
                assert_eq!(stroke.map(|(_, width)| width), Some(3.0));
            }
            other => panic!("expected a scaled circle, got {other:?}"),
        }
    }
}
