use super::draw::{Block, PdfMeasure, Xf, draw_prims, rgb_of};
use super::text::wrap_lines;
use super::{Anchor, Baseline, CellRef, Font, Page, Point, RangeRef, Rect, ShapeKind, Sheet, TextDirection, Value, Workbook};
use std::borrow::Cow;
use std::collections::hash_map::Entry;

/// A decoded picture: RGBA pixels, width, height.
type Decoded = (Vec<u8>, u32, u32);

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
    /// Text primitives of a rasterised chart, drawn over the bitmap so titles, axis labels and
    /// legends survive the text-free rasteriser.
    fallback_text: std::collections::HashMap<(usize, usize), Vec<gridcraft_chart::Prim>>,
    /// Raster fallbacks for charts whose vectors did not fit, reused by every page they touch.
    fallbacks: std::collections::HashMap<(usize, usize), Decoded>,
    /// Bytes of pixels in `fallbacks`.
    fallback_bytes: u64,
    /// Charts whose fallback was rejected by the document allowance; never tried again.
    rejected_fallbacks: std::collections::HashSet<(usize, usize)>,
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

    /// The chart's primitives for one more page, or `None` once they no longer fit
    /// [`MAX_CHART_PRIMS`](super::MAX_CHART_PRIMS). `render` runs at most once per chart; a chart
    /// that doesn't fit is dropped at once and remembered, so its vectors are never retained.
    /// The first raster fallback for `key`, kept for later pages while the document allowance
    /// holds; `None` once the fallback count or bytes run out.
    fn chart_fallback(&mut self, key: (usize, usize), make: impl FnOnce() -> Option<Decoded>) -> Option<&Decoded> {
        if self.fallbacks.contains_key(&key) {
            return self.fallbacks.get(&key);
        }
        if self.rejected_fallbacks.contains(&key) {
            return None;
        }
        if self.fallbacks.len() >= MAX_CHART_FALLBACKS {
            self.rejected_fallbacks.insert(key);
            return None;
        }
        let Some(decoded) = make() else {
            self.rejected_fallbacks.insert(key);
            return None;
        };
        let size = decoded.0.len() as u64;
        if self.fallback_bytes.saturating_add(size) > MAX_FALLBACK_BYTES {
            self.rejected_fallbacks.insert(key);
            return None;
        }
        self.fallback_bytes = self.fallback_bytes.saturating_add(size);
        self.fallbacks.insert(key, decoded);
        self.fallbacks.get(&key)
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
            let mut fresh_text = None;
            let admitted = match pics.chart_fallback((si, chi), || {
                let data = gridcraft_chart::resolve(wb, si, ch);
                let prims = gridcraft_chart::render(ch, &data, r.2 as f32, r.3 as f32, &PdfMeasure);
                fresh_text = Some(prims.iter().filter(|p| matches!(p, gridcraft_chart::Prim::Text { .. })).cloned().collect::<Vec<_>>());
                let max_side = 1600.0_f64;
                let scale = (max_side / r.2.max(r.3).max(1.0)).min(2.0);
                let wpx = (r.2 * scale).round().clamp(1.0, max_side) as u32;
                let hpx = (r.3 * scale).round().clamp(1.0, max_side) as u32;
                // The bitmap is stretched over the chart frame, so its geometry must be rendered
                // in bitmap pixels: scale the non-text primitives to match while the vector text
                // labels stay in chart points under the same frame transform.
                let (sx, sy) = (if r.2 > 0.0 { wpx as f32 / r.2 as f32 } else { 1.0 }, if r.3 > 0.0 { hpx as f32 / r.3 as f32 } else { 1.0 });
                let raster_prims = scale_prims(&prims, sx, sy);
                let (rgba, complete) = gridcraft_chart::rasterize_checked(&raster_prims, wpx, hpx, [255, 255, 255, 255]);
                if !complete {
                    // Past the scan allowance the buffer is only a partial drawing: decline it
                    // rather than placing a half-drawn chart with complete labels over it.
                    log::warn!("chart fallback raster exhausted its scan-work allowance; leaving the chart out instead of a partial image");
                }
                complete.then_some((rgba, wpx, hpx))
            }) {
                Some((rgba, wpx, hpx)) => pg.image_rgba(Rect::new(ix, iy, iw, ih), rgba, [*wpx, *hpx]),
                None => false,
            };
            // Store the labels whenever the bitmap was cached, even if this page refused to place
            // it, so a later page that admits the cached bitmap still draws its labels.
            if let Some(text) = fresh_text
                && pics.fallbacks.contains_key(&(si, chi))
            {
                pics.fallback_text.entry((si, chi)).or_insert(text);
            }
            if admitted && let Some(text) = pics.fallback_text.get(&(si, chi)) {
                draw_prims(pg, text, Xf { ox: ix, oy: iy, k: b.k });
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
    use super::scale_prims;
    use gridcraft_chart::Prim;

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
