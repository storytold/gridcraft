//! A small self-written rasteriser: every primitive becomes one or more even-odd filled paths,
//! scan-converted with 4 vertical sub-samples and exact horizontal coverage (anti-aliased).
//! Text is not drawn (tests check geometry, the UI draws real glyphs).

use crate::{Prim, Rgba};

/// Largest image we allocate (pixels).
const MAX_PIXELS: u64 = 64 * 1024 * 1024;
/// Aggregate decoded-image memory one rasterise call may retain. Work units only bound drawing,
/// not distinct payloads, so many large pictures could otherwise allocate gigabytes.
const MAX_DECODED_IMAGE_BYTES: u64 = 256 * 1024 * 1024;
pub(crate) const SUB: usize = 4;
/// Scan-conversion work one [`rasterize`] call may do: edge tests (an active edge at one
/// sub-sample) plus covered pixels blended. Edges are only tested on the rows they cross, but a
/// caller can still pass enough geometry to keep the rasteriser busy for minutes on a small
/// image; once the allowance is spent the remaining fills are skipped. 2^28 is about a second,
/// far beyond any chart.
pub(crate) const MAX_SCAN_WORK: u64 = 1 << 28;
/// Most points one filled path may have: more is skipped before any edge is built. Chart
/// renderers cap and decimate their paths far below this; it only bounds direct callers.
const MAX_FILL_POINTS: usize = 1 << 22;

/// Most points one stroked polyline may have: more is skipped before any segment path is built
/// (each segment becomes its own quad). Charts hold at most 100,000 points per series and draw far
/// fewer; it only bounds direct callers.
const MAX_STROKE_POINTS: usize = 1 << 17;

type Path = Vec<Vec<[f32; 2]>>;

struct Canvas {
    w: usize,
    h: usize,
    buf: Vec<u8>,
    acc: Vec<f32>,
    /// Scan-conversion work left (see [`MAX_SCAN_WORK`]).
    work: u64,
    /// `false` once work ran out or a path past its point cap was skipped, so the pixel buffer
    /// is only a partial drawing.
    complete: bool,
}

impl Canvas {
    fn blend(&mut self, x: usize, y: usize, c: Rgba, cov: f32) {
        let a = (cov.clamp(0.0, 1.0) * c[3] as f32 / 255.0).clamp(0.0, 1.0);
        if a <= 0.0 {
            return;
        }
        let i = (y * self.w + x) * 4;
        if let Some(px) = self.buf.get_mut(i..i + 4) {
            let da = px[3] as f32 / 255.0;
            let oa = a + da * (1.0 - a);
            if oa <= 0.0 {
                return;
            }
            for k in 0..3 {
                let s = c[k] as f32;
                let d = px[k] as f32;
                px[k] = ((s * a + d * da * (1.0 - a)) / oa).round().clamp(0.0, 255.0) as u8;
            }
            px[3] = (oa * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    /// Fills a multi-contour path with the even-odd rule.
    fn fill(&mut self, path: &Path, color: Rgba) {
        // Out of work, or more geometry than the allowance could ever scan: no edge list is built.
        if self.work == 0 || path.iter().map(Vec::len).fold(0usize, usize::saturating_add) > MAX_FILL_POINTS {
            self.complete = false;
            return;
        }
        // Each edge as [top y, bottom y, x0, y0, x1, y1].
        let mut edges: Vec<[f32; 6]> = Vec::new();
        let (mut minx, mut miny, mut maxx, mut maxy) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for c in path {
            if c.len() < 3 || !c.iter().all(|p| p[0].is_finite() && p[1].is_finite()) {
                continue;
            }
            for (k, p) in c.iter().enumerate() {
                let q = c.get((k + 1) % c.len()).copied().unwrap_or(*p);
                minx = minx.min(p[0]);
                maxx = maxx.max(p[0]);
                miny = miny.min(p[1]);
                maxy = maxy.max(p[1]);
                if p[1] != q[1] {
                    edges.push([p[1].min(q[1]), p[1].max(q[1]), p[0], p[1], q[0], q[1]]);
                }
            }
        }
        if edges.is_empty() {
            return;
        }
        let x0 = minx.floor().max(0.0) as usize;
        let x1 = (maxx.ceil().max(0.0) as usize).min(self.w);
        let y0 = miny.floor().max(0.0) as usize;
        let y1 = (maxy.ceil().max(0.0) as usize).min(self.h);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let bw = x1 - x0;
        if self.acc.len() < bw + 1 {
            self.acc.resize(bw + 1, 0.0);
        }
        // Active-edge list: edges join when the scan reaches their top and leave past their
        // bottom, so each row tests only the edges crossing it instead of every edge.
        edges.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let mut pending = edges.iter().peekable();
        let mut active: Vec<[f32; 6]> = Vec::new();
        let mut xs: Vec<f32> = Vec::new();
        for py in y0..y1 {
            while let Some(e) = pending.next_if(|e| e[0] < py as f32 + 1.0) {
                active.push(*e);
            }
            active.retain(|e| e[1] > py as f32);
            if active.is_empty() {
                continue;
            }
            // The row's edge tests and its `bw` accumulator clears and blends, charged before any of
            // them, so rows with no coverage still count.
            let cost = (active.len() * SUB) as u64 + bw as u64;
            if cost > self.work {
                self.work = 0;
                self.complete = false;
                return;
            }
            self.work -= cost;
            for v in self.acc.iter_mut().take(bw) {
                *v = 0.0;
            }
            let mut any = false;
            for s in 0..SUB {
                let sy = py as f32 + (s as f32 + 0.5) / SUB as f32;
                xs.clear();
                for e in &active {
                    if sy >= e[0] && sy < e[1] {
                        xs.push(e[2] + (sy - e[3]) * (e[4] - e[2]) / (e[5] - e[3]));
                    }
                }
                xs.sort_by(f32::total_cmp);
                for pair in xs.as_chunks::<2>().0 {
                    let (a, b) = (pair[0].max(x0 as f32), pair[1].min(x1 as f32));
                    if b <= a {
                        continue;
                    }
                    any = true;
                    let ia = a.floor() as usize;
                    let ib = (b.ceil() as usize).min(x1);
                    for px in ia..ib {
                        let l = a.max(px as f32);
                        let r = b.min(px as f32 + 1.0);
                        if r > l
                            && let Some(v) = self.acc.get_mut(px - x0)
                        {
                            *v += (r - l) / SUB as f32;
                        }
                    }
                }
            }
            if !any {
                continue;
            }
            for px in x0..x1 {
                let cov = self.acc.get(px - x0).copied().unwrap_or(0.0);
                if cov > 0.0 {
                    self.blend(px, py, color, cov);
                }
            }
        }
    }
}

fn arc(cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> Vec<[f32; 2]> {
    let sweep = a1 - a0;
    let n = ((r.abs() * sweep.abs() / 2.0).ceil() as usize).clamp(4, 512);
    (0..=n)
        .map(|k| {
            let a = a0 + sweep * k as f32 / n as f32;
            [cx + r * a.sin(), cy - r * a.cos()]
        })
        .collect()
}

fn circle(cx: f32, cy: f32, r: f32) -> Vec<[f32; 2]> {
    let mut c = arc(cx, cy, r, 0.0, std::f32::consts::TAU);
    c.pop();
    c
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Vec<[f32; 2]> {
    // A negative or NaN extent gives an upper bound of 0 (clamp panics if max < min or NaN).
    let r = r.clamp(0.0, (w.min(h) / 2.0).max(0.0));
    if r < 0.5 {
        return vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    }
    use std::f32::consts::{FRAC_PI_2, PI};
    let mut v = Vec::new();
    v.extend(arc(x + w - r, y + r, r, 0.0, FRAC_PI_2));
    v.extend(arc(x + w - r, y + h - r, r, FRAC_PI_2, PI));
    v.extend(arc(x + r, y + h - r, r, PI, PI + FRAC_PI_2));
    v.extend(arc(x + r, y + r, r, PI + FRAC_PI_2, 2.0 * PI));
    v
}

/// Thick polyline → one quad per segment (each a separate path so overlaps don't cancel).
fn stroke_paths(pts: &[[f32; 2]], width: f32, dash: bool, closed: bool) -> Vec<Path> {
    if pts.len() > MAX_STROKE_POINTS {
        return Vec::new();
    }
    let width = width.clamp(1.0, 50.0);
    let mut segs: Vec<([f32; 2], [f32; 2])> = pts.windows(2).map(|w| (w[0], w[1])).collect();
    if closed && let (Some(a), Some(b)) = (pts.last(), pts.first()) {
        segs.push((*a, *b));
    }
    if dash {
        // The per-segment dash cap bounds each input line, but a caller-supplied vector of many
        // long dashed lines multiplies: together they would eagerly allocate megabytes of
        // geometry even when nothing of it reaches the canvas, so the total is capped too and
        // the line is drawn solid once the budget is gone.
        let (on, off) = (width * 4.0, width * 3.0);
        let mut out = Vec::new();
        let mut budget = 65_536usize;
        for (a, b) in segs {
            if budget == 0 {
                return vec![vec![pts.to_vec()]];
            }
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = (dx * dx + dy * dy).sqrt();
            if !(len.is_finite() && len > 0.0) {
                continue;
            }
            let mut t = 0.0;
            while t < len && budget > 0 {
                let e = (t + on).min(len);
                out.push(([a[0] + dx * t / len, a[1] + dy * t / len], [a[0] + dx * e / len, a[1] + dy * e / len]));
                t += on + off;
                budget -= 1;
            }
        }
        segs = out;
    }
    let hw = width / 2.0;
    segs.into_iter()
        .filter_map(|(a, b)| {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = (dx * dx + dy * dy).sqrt();
            if !(len.is_finite() && len > 1e-6) {
                return None;
            }
            let (nx, ny) = (-dy / len * hw, dx / len * hw);
            Some(vec![vec![[a[0] + nx, a[1] + ny], [b[0] + nx, b[1] + ny], [b[0] - nx, b[1] - ny], [a[0] - nx, a[1] - ny]]])
        })
        .collect()
}

/// Decodes a picture fill for the rasteriser, honouring its MIME type and bounding the decoder
/// (an untrusted blob must not ask for a gigapixel allocation). `None`, with a logged reason, for
/// formats this build does not decode, such as EMF/WMF.
fn picture_bytes(data: &[u8], mime: &str) -> Option<u64> {
    let format = image::ImageFormat::from_mime_type(mime)?;
    let (w, h) = image::ImageReader::with_format(std::io::Cursor::new(data), format).into_dimensions().ok()?;
    Some(u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4))
}

fn decode_picture(data: &[u8], mime: &str) -> Option<image::RgbaImage> {
    let Some(format) = image::ImageFormat::from_mime_type(mime) else {
        log::warn!("chart picture {mime} cannot be rasterised; leaving it out");
        return None;
    };
    if !format.reading_enabled() {
        log::warn!("chart picture {mime} is not supported by this build; leaving it out");
        return None;
    }
    let dimensions = image::ImageReader::with_format(std::io::Cursor::new(data), format).into_dimensions();
    if let Ok((w, h)) = dimensions
        && u64::from(w) * u64::from(h) > crate::MAX_PICTURE_PIXELS
    {
        log::warn!("chart picture {mime} has {}x{} pixels, over the shared picture limit; leaving it out", w, h);
        return None;
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(data), format);
    let mut limits = image::Limits::default();
    // The shared picture limits every painter agrees on; the old 8192/64 MiB literals dropped
    // pictures the UI and PDF paths accept.
    limits.max_image_width = Some(crate::MAX_PICTURE_SIDE);
    limits.max_image_height = Some(crate::MAX_PICTURE_SIDE);
    limits.max_alloc = Some(crate::MAX_PICTURE_DECODE_BYTES);
    reader.limits(limits);
    match reader.decode() {
        Ok(image) => Some(image.to_rgba8()),
        Err(err) => {
            log::warn!("chart picture {mime} could not be decoded for the rasteriser ({err}); leaving it out");
            None
        }
    }
}

/// The even-odd crossings of `clip` with the horizontal line through `scan_y`, sorted and
/// clamped to the canvas columns `x0..x1`. Pairs of consecutive crossings bound the inside spans.
fn clip_spans(clip: &[[f32; 2]], scan_y: f32, x0: usize, x1: usize) -> Vec<f32> {
    let (lo, hi) = (x0 as f32, x1 as f32);
    let mut xs = Vec::new();
    for (k, p) in clip.iter().enumerate() {
        let q = clip.get((k + 1) % clip.len()).copied().unwrap_or(*p);
        if (p[1] > scan_y) != (q[1] > scan_y) {
            let x = p[0] + (scan_y - p[1]) * (q[0] - p[0]) / (q[1] - p[1]);
            if x.is_finite() {
                xs.push(x.clamp(lo, hi));
            }
        }
    }
    xs.sort_by(f32::total_cmp);
    xs
}

/// Composites `image` into the canvas box, sampling it with nearest-neighbour scaling and the
/// normalized `source` crop. `clip` masks the image with an even-odd polygon fill. Consumes one
/// unit of the scan work per drawn pixel, plus one per clip edge and row.
#[allow(clippy::too_many_arguments)]
fn draw_picture(
    cv: &mut Canvas,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    image: &image::RgbaImage,
    alpha: f32,
    source: Option<[f32; 4]>,
    clip: Option<&[[f32; 2]]>,
) {
    if ![x, y, w, h, alpha].iter().all(|v| v.is_finite()) || w <= 0.0 || h <= 0.0 || alpha <= 0.0 {
        return;
    }
    let clip = clip.filter(|c| c.len() >= 3 && c.iter().all(|p| p[0].is_finite() && p[1].is_finite()));
    let (sw, sh) = (image.width() as usize, image.height() as usize);
    if sw == 0 || sh == 0 {
        return;
    }
    let crop = source.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let crop = [crop[0].clamp(0.0, 1.0), crop[1].clamp(0.0, 1.0), crop[2].clamp(0.0, 1.0), crop[3].clamp(0.0, 1.0)];
    if crop[2] <= crop[0] || crop[3] <= crop[1] {
        return;
    }
    let x0 = x.floor().max(0.0).min(cv.w as f32) as usize;
    let x1 = (x + w).ceil().max(0.0).min(cv.w as f32) as usize;
    let y0 = y.floor().max(0.0).min(cv.h as f32) as usize;
    let y1 = (y + h).ceil().max(0.0).min(cv.h as f32) as usize;
    let raw = image.as_raw();
    let alpha = alpha.clamp(0.0, 1.0);
    for py in y0..y1 {
        if cv.work == 0 {
            cv.complete = false;
            return;
        }
        // Half-open destination bounds: a pixel centre exactly on a shared tile edge belongs to
        // the right/bottom tile only, so translucent tiles do not composite it twice.
        let yc = py as f32 + 0.5;
        if yc < y || yc >= y + h {
            continue;
        }
        let spans = if let Some(poly) = clip {
            // One edge test per clip point for this row, charged before any pixel is sampled.
            let cost = poly.len() as u64;
            if cost > cv.work {
                cv.work = 0;
                cv.complete = false;
                return;
            }
            cv.work -= cost;
            Some(clip_spans(poly, py as f32 + 0.5, x0, x1))
        } else {
            None
        };
        let v = crop[1] + (crop[3] - crop[1]) * ((py as f32 + 0.5 - y) / h).clamp(0.0, 0.999_999);
        let sy = ((v * sh as f32) as usize).min(sh - 1);
        let mut span = 0;
        for px in x0..x1 {
            if cv.work == 0 {
                cv.complete = false;
                return;
            }
            cv.work -= 1;
            let inside = match &spans {
                None => true,
                Some(spans) => {
                    let xc = px as f32 + 0.5;
                    while span + 1 < spans.len() && spans[span + 1] <= xc {
                        span += 2;
                    }
                    span + 1 < spans.len() && spans[span] <= xc
                }
            };
            if !inside {
                continue;
            }
            let xc = px as f32 + 0.5;
            if xc < x || xc >= x + w {
                continue;
            }
            let u = crop[0] + (crop[2] - crop[0]) * ((px as f32 + 0.5 - x) / w).clamp(0.0, 0.999_999);
            let sx = ((u * sw as f32) as usize).min(sw - 1);
            let Some(p) = raw.get((sy * sw + sx) * 4..(sy * sw + sx) * 4 + 4) else { continue };
            let a = (f32::from(p[3]) * alpha).round().clamp(0.0, 255.0) as u8;
            cv.blend(px, py, [p[0], p[1], p[2], a], 1.0);
        }
    }
}

/// Rasterises primitives to straight RGBA8 (`w*h*4` bytes) over `background`. Empty for a zero
/// or oversized image. Text primitives are skipped.
pub fn rasterize(prims: &[Prim], w: u32, h: u32, background: Rgba) -> Vec<u8> {
    rasterize_with_budget(prims, w, h, background, MAX_DECODED_IMAGE_BYTES)
}

/// [`rasterize`] plus whether the drawing is complete: `false` when no buffer was produced, or
/// when the scan-work allowance ran out or a path past its point cap was skipped part-way, in
/// which case the pixels are only a partial drawing and a caller must not treat them as a full
/// fallback.
pub fn rasterize_checked(prims: &[Prim], w: u32, h: u32, background: Rgba) -> (Vec<u8>, bool) {
    rasterize_with_budget_status(prims, w, h, background, MAX_DECODED_IMAGE_BYTES)
}

/// `rasterize` with an explicit decoded-image allowance, so tests can drive the limit.
fn rasterize_with_budget(prims: &[Prim], w: u32, h: u32, background: Rgba, image_budget: u64) -> Vec<u8> {
    rasterize_with_budget_status(prims, w, h, background, image_budget).0
}

fn rasterize_with_budget_status(prims: &[Prim], w: u32, h: u32, background: Rgba, image_budget: u64) -> (Vec<u8>, bool) {
    let px = (w as u64).saturating_mul(h as u64);
    if w == 0 || h == 0 || px > MAX_PIXELS {
        return (vec![], false);
    }
    let (w, h) = (w as usize, h as usize);
    let mut buf = Vec::with_capacity(w * h * 4);
    for _ in 0..w * h {
        buf.extend_from_slice(&background);
    }
    let mut cv = Canvas { w, h, buf, acc: Vec::new(), work: MAX_SCAN_WORK, complete: true };
    // Tiles of one picture share their encoded bytes; decode each payload once per call.
    let mut retained: u64 = 0;
    let mut pictures: std::collections::HashMap<(usize, String), Option<image::RgbaImage>> = std::collections::HashMap::new();
    for p in prims {
        match p {
            Prim::Rect { x, y, w, h, fill, stroke, radius } => {
                if let Some(f) = fill {
                    cv.fill(&vec![rounded_rect(*x, *y, *w, *h, *radius)], *f);
                }
                if let Some((c, sw)) = stroke {
                    let sw = sw.clamp(0.5, 50.0);
                    let outer = rounded_rect(x - sw / 2.0, y - sw / 2.0, w + sw, h + sw, radius + sw / 2.0);
                    let inner = rounded_rect(x + sw / 2.0, y + sw / 2.0, (w - sw).max(0.0), (h - sw).max(0.0), (radius - sw / 2.0).max(0.0));
                    cv.fill(&vec![outer, inner], *c);
                }
            }
            Prim::Line { pts, color, width, dash } => {
                if pts.len() > MAX_STROKE_POINTS {
                    cv.complete = false;
                }
                for path in stroke_paths(pts, *width, *dash, false) {
                    cv.fill(&path, *color);
                }
            }
            Prim::Polygon { pts, fill, stroke } => {
                cv.fill(&vec![pts.clone()], *fill);
                if let Some((c, sw)) = stroke {
                    if pts.len() > MAX_STROKE_POINTS {
                        cv.complete = false;
                    }
                    for path in stroke_paths(pts, *sw, false, true) {
                        cv.fill(&path, *c);
                    }
                }
            }
            Prim::Wedge { cx, cy, r_outer, r_inner, a0, a1, fill, stroke } => {
                let mut c = arc(*cx, *cy, *r_outer, *a0, *a1);
                if *r_inner > 0.0 {
                    let mut inner = arc(*cx, *cy, *r_inner, *a0, *a1);
                    inner.reverse();
                    c.extend(inner);
                } else {
                    c.push([*cx, *cy]);
                }
                cv.fill(&vec![c.clone()], *fill);
                if let Some((sc, sw)) = stroke {
                    for path in stroke_paths(&c, *sw, false, true) {
                        cv.fill(&path, *sc);
                    }
                }
            }
            Prim::Circle { cx, cy, r, fill, stroke } => {
                if let Some(f) = fill {
                    cv.fill(&vec![circle(*cx, *cy, *r)], *f);
                }
                if let Some((c, sw)) = stroke {
                    let sw = sw.clamp(0.5, 50.0);
                    cv.fill(&vec![circle(*cx, *cy, r + sw / 2.0), circle(*cx, *cy, (r - sw / 2.0).max(0.0))], *c);
                }
            }
            Prim::Image { x, y, w, h, data, mime, alpha, source, clip, fallback: _, fallback_clip: _, decorative: _ } => {
                // An invisible, degenerate, or fully off-canvas picture draws nothing, so it must
                // not spend the decoded-image allowance or mark the checked raster incomplete.
                if !alpha.is_finite()
                    || *alpha <= 0.0
                    || !x.is_finite()
                    || !y.is_finite()
                    || !w.is_finite()
                    || !h.is_finite()
                    || *w <= 0.0
                    || *h <= 0.0
                    || *x + *w <= 0.0
                    || *x >= cv.w as f32
                    || *y + *h <= 0.0
                    || *y >= cv.h as f32
                {
                    continue;
                }
                let key = (std::sync::Arc::as_ptr(data) as usize, mime.clone());
                // A picture refused by the decoded-image allowance is visible content the drawing
                // is missing, so the checked raster reports incomplete.
                let mut refused = false;
                let decoded = pictures.entry(key).or_insert_with(|| {
                    // Admit from the header dimensions before decoding the whole payload.
                    let bytes = picture_bytes(data, mime)?;
                    if retained.saturating_add(bytes) > image_budget {
                        refused = true;
                        return None;
                    }
                    let image = decode_picture(data, mime);
                    if image.is_some() {
                        retained = retained.saturating_add(bytes);
                    }
                    image
                });
                if let Some(image) = decoded.as_ref() {
                    draw_picture(&mut cv, *x, *y, *w, *h, image, *alpha, *source, clip.as_ref().map(|c| c.as_slice()));
                } else if refused {
                    cv.complete = false;
                }
            }
            Prim::Text { .. } => {}
        }
    }
    let complete = cv.complete;
    (cv.buf, complete)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Distinct decoded payloads share one allowance: once it is spent further payloads are not
    /// retained, while tiles that share one payload keep drawing.
    #[test]
    fn decoded_images_share_one_aggregate_allowance() {
        let png = |shade: u8| {
            let image = image::RgbaImage::from_pixel(8, 8, image::Rgba([shade, 0, 0, 255]));
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(image).write_to(&mut bytes, image::ImageFormat::Png).ok();
            std::sync::Arc::new(bytes.into_inner())
        };
        let prim = |data: &std::sync::Arc<Vec<u8>>, x: f32| Prim::Image {
            x,
            y: 0.0,
            w: 8.0,
            h: 8.0,
            data: data.clone(),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: None,
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let first = png(255);
        let second = png(128);
        let prims = vec![prim(&first, 0.0), prim(&first, 8.0), prim(&second, 16.0)];
        // One 8x8 RGBA payload (256 bytes) fits: both tiles of the first picture draw, the second
        // picture is dropped instead of being decoded and retained.
        let pixels = rasterize_with_budget(&prims, 24, 8, [0, 0, 0, 255], 300);
        let at = |x: usize| x * 4;
        assert_eq!(&pixels[at(2)..at(2) + 4], &[255, 0, 0, 255][..], "the first tile draws");
        assert_eq!(&pixels[at(10)..at(10) + 4], &[255, 0, 0, 255][..], "the shared payload draws again");
        assert_eq!(&pixels[at(18)..at(18) + 4], &[0, 0, 0, 255][..], "the second payload is dropped");
    }

    /// Security: each row tests only the edges crossing it. A polygon of 100,000 tiny edges over
    /// 4,000 rows tested every edge at every sub-sample of every row (1.6 billion tests).
    #[test]
    fn a_picture_refused_by_the_image_budget_marks_the_checked_raster_incomplete() {
        let png = |shade: u8| {
            let image = image::RgbaImage::from_pixel(8, 8, image::Rgba([shade, 0, 0, 255]));
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(image).write_to(&mut bytes, image::ImageFormat::Png).ok();
            std::sync::Arc::new(bytes.into_inner())
        };
        let prim = |data: &std::sync::Arc<Vec<u8>>, x: f32| Prim::Image {
            x,
            y: 0.0,
            w: 8.0,
            h: 8.0,
            data: data.clone(),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: None,
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let (first, second) = (png(255), png(128));
        let prims = vec![prim(&first, 0.0), prim(&second, 8.0)];
        // The 300-byte decoded allowance holds one 8×8 RGBA picture (256 bytes); the second is
        // visible content refused by the budget, so the checked result is incomplete.
        let (pixels, complete) = rasterize_with_budget_status(&prims, 24, 8, [0, 0, 0, 255], 300);
        assert_eq!(&pixels[0..4], &[255, 0, 0, 255], "the admitted picture still renders");
        assert!(!complete, "the budget-refused picture marks the raster incomplete");
        assert!(!rasterize_with_budget(&prims, 24, 8, [0, 0, 0, 255], 300).is_empty(), "plain rasterize still returns the pixels");
        // Control: an invisible picture never consumes the allowance or marks the raster partial.
        let mut invisible = prim(&second, 0.0);
        if let Prim::Image { alpha, .. } = &mut invisible {
            *alpha = 0.0;
        }
        let (_, complete) = rasterize_with_budget_status(&[invisible], 24, 8, [0, 0, 0, 255], 1);
        assert!(complete, "a zero-opacity picture does not trigger an image-budget refusal");
        // Control: a picture entirely outside the canvas draws no pixel and costs no allowance.
        let off_canvas = prim(&second, 100.0);
        let (_, complete) = rasterize_with_budget_status(&[off_canvas], 24, 8, [0, 0, 0, 255], 1);
        assert!(complete, "an off-canvas picture does not trigger an image-budget refusal");
    }

    #[test]
    fn many_short_edges_scan_only_their_rows() {
        let mut pts: Vec<[f32; 2]> = (0..100_000).map(|i| [if i % 2 == 0 { 0.0 } else { 0.5 }, i as f32 * 0.04]).collect();
        pts.push([2.0, 4_000.0]);
        pts.push([2.0, 0.0]);
        let img = rasterize(&[Prim::Polygon { pts, fill: [255, 0, 0, 255], stroke: None }], 2, 4_000, [0, 0, 0, 0]);
        // The right-hand pixel of every row is inside the polygon.
        assert_eq!(img.get(4..8), Some(&[255, 0, 0, 255][..]));
        assert_eq!(img.get(4 * (2 * 3_999 + 1)..4 * (2 * 3_999 + 2)), Some(&[255, 0, 0, 255][..]));
    }

    /// Security: scan conversion stops once the call's work allowance is spent.
    #[test]
    fn fills_stop_when_the_work_allowance_is_spent() {
        let square = vec![vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]]];
        let mut cv = Canvas { w: 4, h: 4, buf: vec![0; 64], acc: Vec::new(), work: 2 * SUB as u64 * 4 + 16, complete: true };
        cv.fill(&square, [255; 4]);
        assert!(cv.buf.iter().all(|&b| b == 255));
        assert!(cv.complete, "a scan inside the allowance is complete");
        cv.buf = vec![0; 64];
        cv.fill(&square, [255; 4]);
        assert!(cv.buf.iter().all(|&b| b == 0));
        assert!(!cv.complete, "a scan past the work allowance reports an incomplete raster");
    }

    /// Security: a polyline over the point cap builds no segment paths at all, solid or dashed.
    #[test]
    fn oversized_polylines_build_no_segment_paths() {
        let line = |n: usize| -> Vec<[f32; 2]> { (0..n).map(|i| [i as f32, (i % 2) as f32]).collect() };
        assert!(stroke_paths(&line(MAX_STROKE_POINTS + 1), 1.0, false, false).is_empty());
        assert!(stroke_paths(&line(MAX_STROKE_POINTS + 1), 1.0, true, false).is_empty());
        assert_eq!(stroke_paths(&line(MAX_STROKE_POINTS), 1.0, false, false).len(), MAX_STROKE_POINTS - 1);
    }

    #[test]
    fn dashed_geometry_stays_within_the_dash_budget() {
        // Forty very long dashed lines, each allowed 10_000 dashes per segment: before the
        // shared cap they eagerly allocated ~1.6 MB of segment pairs × points and a like
        // number of quads before any of it reached a 4-pixel canvas (finding: dash expansion).
        let prims: Vec<Prim> =
            (0..40).map(|i| Prim::Line { pts: vec![[0.0, i as f32], [900.0, i as f32]], color: [0, 0, 0, 255], width: 1.0, dash: true }).collect();
        let img = rasterize(&prims, 2, 2, [255, 255, 255, 255]);
        assert_eq!(img.len(), 2 * 2 * 4);
        // And the geometry itself is bounded even for one huge dashed polyline.
        assert!(stroke_paths(&[[0.0, 0.0], [1e6, 0.0]], 1.0, true, false).len() <= 65_536);
        let prim = [Prim::Line { pts: vec![[0.0, 0.0], [10.0, 0.0]], color: [0, 0, 0, 255], width: 1.0, dash: true }];
        assert_eq!(rasterize(&prim, 1, 1, [0, 0, 0, 255]).len(), 4);
    }

    #[test]
    fn a_narrow_crop_keeps_the_last_sample_inside_the_cropped_columns() {
        // Two columns: red left, blue right. A crop of the right column upscaled across 10,000
        // pixels rounds the last sample's u to 1.0 in f32; wrapping would pick column 0 again.
        let png = {
            let image = image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba(if x == 0 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }));
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(image).write_to(&mut bytes, image::ImageFormat::Png).ok();
            std::sync::Arc::new(bytes.into_inner())
        };
        let prim = Prim::Image {
            x: 0.0,
            y: 0.0,
            w: 10_000.0,
            h: 1.0,
            data: png,
            mime: "image/png".into(),
            alpha: 1.0,
            source: Some([0.9998, 0.0, 1.0, 1.0]),
            clip: None,
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let pixels = rasterize(&[prim], 10_000, 1, [0, 0, 0, 255]);
        let last = &pixels[pixels.len() - 4..];
        assert_eq!(last, &[0, 0, 255, 255], "the last output pixel stays in the cropped right column");
        assert_eq!(&pixels[0..4], &[0, 0, 255, 255], "every output pixel samples the cropped column");
    }
}
