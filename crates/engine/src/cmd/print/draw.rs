use super::layout::{DENSE_BLOCK, SheetLayout};
use super::objects::{PicCache, draw_cell_picture};
use super::text::{TextPlacement, draw_text};
use super::{
    BorderLine, BorderStyle, Borders, CellRef, Color, Font, Page, PatternType, Point, RangeRef, Rect, Rgb, Sheet, Style, StyleId, Underline, Value,
    Workbook, split_sheet,
};
use image::GenericImageView;
use std::borrow::Cow;
use std::collections::HashMap;

// ---------------------------------------------------------------- drawing

pub(super) fn rgb_of(c: Color, wb: &Workbook) -> Option<Rgb> {
    c.resolve(&wb.theme)
}

fn blend(fg: [u8; 4]) -> Rgb {
    let a = fg[3] as u16;
    let mix = |c: u8| ((c as u16 * a + 255 * (255 - a)) / 255) as u8;
    [mix(fg[0]), mix(fg[1]), mix(fg[2])]
}

/// A fill colour for the PDF. A fully transparent fill paints nothing; `blend` would turn alpha 0
/// into opaque white and paint over what is already drawn (a rasterised area fill under a border).
fn fill_rgb(fg: &[u8; 4]) -> Option<Rgb> {
    (fg[3] != 0).then(|| blend(*fg))
}

/// The effective look of a cell: own style, table style, conditional formats.
pub(super) struct Look {
    pub(super) style: Style,
    fill: Option<Rgb>,
    pub(super) cf: Option<crate::cf::CfLook>,
}

pub(super) fn cell_look(wb: &Workbook, si: usize, sh: &Sheet, c: CellRef, cf: &mut crate::cf::CfCache) -> Look {
    let mut style = match sh.table_at(c) {
        Some(t) => crate::tables::table_cell_shown_style(wb, si, t, cf.table_edges(sh, t), c),
        None => wb.styles.get(sh.style_id(c)).clone(),
    };
    let cfl = cf.look(wb, si, c);
    if let Some(st) = cfl.as_ref().and_then(|l| l.style.as_ref()) {
        if st.align.reading_order.is_some() {
            style.align.reading_order = st.align.reading_order;
        }
        if st.fill.pattern != PatternType::None {
            style.fill = st.fill;
        }
        if st.font.color != Color::Auto {
            style.font.color = st.font.color;
        }
        style.font.bold |= st.font.bold;
        style.font.italic |= st.font.italic;
        style.font.strike |= st.font.strike;
        if st.font.underline != Underline::None {
            style.font.underline = st.font.underline;
        }
        // In a differential style General means "not set" (#1163).
        if st.num_fmt.as_str() != "General" {
            style.num_fmt = st.num_fmt.clone();
        }
        for (dst, src) in [
            (&mut style.borders.left, st.borders.left),
            (&mut style.borders.right, st.borders.right),
            (&mut style.borders.top, st.borders.top),
            (&mut style.borders.bottom, st.borders.bottom),
        ] {
            if !src.is_none() {
                *dst = src;
            }
        }
    }
    let mut fill = match style.fill.pattern {
        PatternType::None => None,
        PatternType::Solid => rgb_of(style.fill.fg, wb),
        _ => {
            let fg = rgb_of(style.fill.fg, wb).unwrap_or([0, 0, 0]);
            let bg = rgb_of(style.fill.bg, wb).unwrap_or([255, 255, 255]);
            Some([0, 1, 2].map(|i| ((fg[i] as u16 + bg[i] as u16 * 3) / 4) as u8))
        }
    };
    if let Some(rgb) = cfl.as_ref().and_then(|l| l.scale_fill) {
        fill = Some(rgb);
    }
    Look { style, fill, cf: cfl }
}

/// PDF measurement for chart layout.
pub(super) struct PdfMeasure;

impl gridcraft_chart::Measure for PdfMeasure {
    fn text_width(&self, text: &str, size: f32, bold: bool) -> f32 {
        self.text_width_font(text, size, bold, None)
    }
    fn text_width_font(&self, text: &str, size: f32, bold: bool, family: Option<&str>) -> f32 {
        let font = Font::styled(Font::family_for(family.unwrap_or("Helvetica")), bold, false);
        gridcraft_pdf::text_width(font, size, text)
    }
}

/// Maps chart-space coordinates to the page.
#[derive(Clone, Copy)]
pub(super) struct Xf {
    pub(super) ox: f32,
    pub(super) oy: f32,
    pub(super) k: f32,
}

impl Xf {
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (self.ox + x * self.k, self.oy + y * self.k)
    }
    fn pts(&self, pts: &[[f32; 2]]) -> Vec<[f32; 2]> {
        pts.iter().map(|q| [self.ox + q[0] * self.k, self.oy + q[1] * self.k]).collect()
    }
}

/// Most decoded RGBA bytes one call's picture cache retains. A payload that would push the cache
/// past this resets the cache to that (already bounded) decoder output, so the retained memory
/// stays bounded however many distinct fills a chart has.
const MAX_PICTURE_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// Most reduced-picture bytes kept for reuse across tiles and pages of one call. A reduction past
/// this is returned once without being kept.
const MAX_REDUCED_CACHE_BYTES: usize = 32 * 1024 * 1024;
/// Most polygon-edge tests the picture masks of one draw call may perform. Side-by-side tiles of
/// one fill share their clipped polygon and y box, so their scanlines are scanned once and reused;
/// a tile whose rows would pass this allowance is masked at a lower vertical resolution whose
/// exact scanlines fit the remainder, so the rendered polygon stays bounded by the clip rather
/// than its bounding box. Only when not even one scanline fits does it fall back to the bounding
/// box. Keeps a workbook-chosen clip from multiplying work across tiles.
const MAX_MASK_WORK: u64 = 16_000_000;
/// Most scanline crossings kept for reuse across the tiles of one fill. A tile past this is still
/// masked, but its rows are not retained and the work allowance bounds the repeated scans.
const MAX_MASK_SCANLINE_BYTES: usize = 16 * 1024 * 1024;

/// One reduced picture's cache key: payload identity, normalized crop, target size, alpha.
type ReductionKey = (usize, usize, Option<image::ImageFormat>, [u32; 4], u32, u32, u32);

/// Polygon-clip scanlines and mask work shared by the pictures of one draw call.
struct MaskCache {
    /// Identity (address and length) of the clip polygon the cached rows belong to.
    clip: Option<(usize, usize)>,
    /// Bounding box `(x0, y0, x1, y1)` of that polygon, for the bounded fallback mask.
    bounds: (f32, f32, f32, f32),
    /// Chart box `(y bits, h bits, pixel height)` the retained rows were scanned for.
    box_key: (u32, u32, u32),
    /// Full output rows represented by each retained scanline (1 for an exact per-row scan).
    stride: usize,
    /// Sorted crossings of the polygon with each retained output row's scanline.
    rows: Vec<Vec<f32>>,
    rows_bytes: usize,
    /// Polygon-edge tests left for this draw call.
    work: u64,
}

impl Default for MaskCache {
    fn default() -> Self {
        Self { clip: None, bounds: (0.0, 0.0, 0.0, 0.0), box_key: (0, 0, 0), stride: 1, rows: Vec::new(), rows_bytes: 0, work: MAX_MASK_WORK }
    }
}

/// Decoded chart pictures shared by the primitives of one call, bounded by the RGBA bytes kept.
struct PictureCache {
    decoded: HashMap<(usize, usize, Option<image::ImageFormat>), Option<image::RgbaImage>>,
    bytes: usize,
    max_bytes: usize,
    /// Reduced crops reused across the tiles and pages that share a payload, crop and size.
    reduced: HashMap<ReductionKey, (Vec<u8>, u32, u32)>,
    reduced_bytes: usize,
    /// Clipped-picture scanlines and aggregate mask work for this draw call.
    mask: MaskCache,
}

impl Default for PictureCache {
    fn default() -> Self {
        Self {
            decoded: HashMap::new(),
            bytes: 0,
            max_bytes: MAX_PICTURE_CACHE_BYTES,
            reduced: HashMap::new(),
            reduced_bytes: 0,
            mask: MaskCache::default(),
        }
    }
}

impl PictureCache {
    /// A reduced crop already computed for this payload, crop, target size and alpha.
    fn reduced_lookup(&self, key: &ReductionKey) -> Option<(Vec<u8>, u32, u32)> {
        self.reduced.get(key).cloned()
    }

    /// Keeps a reduced crop while the cache's byte allowance holds; a reduction past the cap is
    /// not kept, and an over-cap cache resets to this newest entry.
    fn reduced_store(&mut self, key: ReductionKey, value: (Vec<u8>, u32, u32)) {
        let size = value.0.len();
        if size > MAX_REDUCED_CACHE_BYTES {
            return;
        }
        if self.reduced_bytes.saturating_add(size) > MAX_REDUCED_CACHE_BYTES {
            self.reduced.clear();
            self.reduced_bytes = 0;
        }
        self.reduced_bytes += size;
        self.reduced.insert(key, value);
    }

    /// The decoded image for one payload: a cache hit borrows the retained image; a miss decodes
    /// it and retains it when it fits, else resets the cache to this already bounded image.
    fn image(&mut self, key: (usize, usize, Option<image::ImageFormat>), data: &[u8], mime: &str) -> Option<Cow<'_, image::RgbaImage>> {
        if !self.decoded.contains_key(&key) {
            match decode_chart_picture(data, mime, key.2) {
                None => {
                    self.decoded.insert(key, None);
                }
                Some(image) => {
                    let bytes = image.as_raw().len();
                    // A picture too large for the per-picture share is retained once at a
                    // bounded resolution, so every tile of one payload reuses it instead of
                    // decoding the full image again on every tile and page.
                    let image = if bytes > self.max_bytes {
                        let scale = (self.max_bytes as f64 / bytes as f64).sqrt();
                        let mut w = ((image.width() as f64 * scale).floor() as u32).max(1);
                        let mut h = ((image.height() as f64 * scale).floor() as u32).max(1);
                        // Rounding down can still exceed the byte share for an odd aspect ratio;
                        // shrink the longer side until the RGBA payload fits.
                        while (w as u64) * (h as u64) * 4 > self.max_bytes as u64 {
                            if w >= h {
                                w = w.saturating_sub(1).max(1);
                            } else {
                                h = h.saturating_sub(1).max(1);
                            }
                        }
                        image::imageops::resize(&image, w, h, image::imageops::FilterType::Triangle)
                    } else {
                        image
                    };
                    let bytes = image.as_raw().len();
                    if self.bytes.saturating_add(bytes) <= self.max_bytes {
                        self.bytes += bytes;
                        self.decoded.insert(key, Some(image));
                    } else {
                        // A tiled picture is decoded once and reused; if the remaining share is
                        // too small, reset the cache to this admitted (already bounded) picture.
                        self.decoded.clear();
                        self.bytes = bytes;
                        self.decoded.insert(key, Some(image));
                    }
                }
            }
        }
        self.decoded.get(&key).and_then(Option::as_ref).map(Cow::Borrowed)
    }
}

/// Draws chart primitives onto a page.
pub(super) fn draw_prims(pg: &mut Page, prims: &[gridcraft_chart::Prim], xf: Xf) {
    use gridcraft_chart::{HAlign as H, Prim, VAlign as V};
    let k = xf.k;
    // Tiles of one picture share their encoded bytes: decode each payload once per call, as the
    // chart crate's rasteriser does.
    let mut pictures = PictureCache::default();
    let mut clip_note = false;
    for p in prims {
        match p {
            Prim::Rect { x, y, w, h, fill, stroke, .. } => {
                let (px, py) = xf.p(*x, *y);
                if let Some(f) = fill.as_ref().and_then(fill_rgb) {
                    pg.fill_rect(px, py, w * k, h * k, f);
                }
                if let Some((c, lw)) = stroke {
                    pg.rect_stroke(px, py, w * k, h * k, (lw * k).max(0.1), blend(*c));
                }
            }
            Prim::Line { pts, color, width, dash } => {
                let d = if *dash { vec![3.0 * k, 2.0 * k] } else { vec![] };
                pg.polyline(&xf.pts(pts), (width * k).max(0.1), blend(*color), &d);
            }
            Prim::Polygon { pts, fill, stroke } => {
                pg.polygon(&xf.pts(pts), fill_rgb(fill), stroke.map(|(c, w)| (blend(c), (w * k).max(0.1))));
            }
            Prim::Wedge { cx, cy, r_outer, r_inner, a0, a1, fill, stroke } => {
                let span = (a1 - a0).abs().min(std::f32::consts::TAU);
                let n = ((span / (std::f32::consts::PI / 36.0)).ceil() as usize).clamp(2, 400);
                let at = |a: f32, r: f32| [cx + r * a.sin(), cy - r * a.cos()];
                let mut pts: Vec<[f32; 2]> = (0..=n).map(|i| at(a0 + (a1 - a0) * i as f32 / n as f32, *r_outer)).collect();
                if *r_inner > 0.0 {
                    pts.extend((0..=n).rev().map(|i| at(a0 + (a1 - a0) * i as f32 / n as f32, *r_inner)));
                } else {
                    pts.push([*cx, *cy]);
                }
                pg.polygon(&xf.pts(&pts), fill_rgb(fill), stroke.map(|(c, w)| (blend(c), (w * k).max(0.1))));
            }
            Prim::Circle { cx, cy, r, fill, stroke } => {
                let (px, py) = xf.p(*cx, *cy);
                pg.circle(px, py, r * k, fill.as_ref().and_then(fill_rgb), stroke.map(|(c, w)| (blend(c), (w * k).max(0.1))));
            }
            Prim::Image { x, y, w, h, data, mime, alpha, source, clip, fallback, fallback_clip, decorative } => {
                // The PDF backend clips rectangles only, so a polygon mask is baked into the
                // picture's alpha plane at print resolution; note it once per chart.
                if clip.as_ref().is_some_and(|c| c.len() >= 3) && !clip_note {
                    log::info!(
                        "chart picture clipped to a polygon is rasterised at print resolution with its mask: the PDF backend has no polygon clip"
                    );
                    clip_note = true;
                }
                let optional = *decorative || fallback.is_some();
                draw_chart_picture(
                    pg,
                    xf,
                    (*x, *y, *w, *h),
                    data,
                    mime,
                    *alpha,
                    *source,
                    clip.as_ref().map(|c| c.as_slice()),
                    *fallback,
                    fallback_clip.as_ref().map(|c| c.as_slice()),
                    optional,
                    &mut pictures,
                );
            }
            Prim::Text { x, y, text, size, color, bold, format, align, valign, rotation, .. } => {
                // The outer shadow and glow are pre-expanded into text copies by the chart
                // renderer. Inner shadow, soft edge, reflection and blur need a glyph mask; the
                // standard PDF fonts expose no outline to build one from, so they are omitted
                // here (documented in docs/chart-parity.md), not approximated with a box.
                let font = Font::styled(Font::family_for(format.name.as_deref().unwrap_or("Helvetica")), *bold, format.italic.unwrap_or(false));
                let size = size * k;
                let w = gridcraft_pdf::text_width(font, size, text);
                let dx = match align {
                    H::Left => 0.0,
                    H::Center => -w / 2.0,
                    H::Right => -w,
                };
                let dy = match valign {
                    V::Top => size * 0.78,
                    V::Middle => size * 0.35,
                    V::Bottom => -size * 0.21,
                };
                let (sn, cs) = if rotation.is_finite() { rotation.sin_cos() } else { (0.0, 1.0) };
                let (ax, ay) = xf.p(*x, *y);
                pg.text_rotated(Point::new(ax + dx * cs - dy * sn, ay + dx * sn + dy * cs), size, font, blend(*color), text, *rotation);
            }
        }
    }
}

/// Decodes a picture fill by MIME type, bounding the decoder like the chart rasteriser. `None`
/// with a logged reason for a format the PDF export cannot embed.
fn decode_chart_picture(data: &[u8], mime: &str, format: Option<image::ImageFormat>) -> Option<image::RgbaImage> {
    let Some(format) = format else {
        log::warn!("chart picture {mime} cannot be embedded in a PDF export; leaving it out");
        return None;
    };
    if !format.reading_enabled() {
        log::warn!("chart picture {mime} is not supported by this build; leaving it out");
        return None;
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(data), format);
    let mut limits = image::Limits::default();
    // The same bounds the chart view decodes with, so a picture the UI shows also reaches the PDF.
    limits.max_image_width = Some(gridcraft_chart::MAX_PICTURE_SIDE);
    limits.max_image_height = Some(gridcraft_chart::MAX_PICTURE_SIDE);
    limits.max_alloc = Some(gridcraft_chart::MAX_PICTURE_DECODE_BYTES);
    reader.limits(limits);
    match reader.decode() {
        Ok(image) => {
            // `to_rgba8` allocates a second buffer beside the decoded image; the shared picture
            // pixel limit bounds the conversion (and the peak) as the chart renderers do.
            let (w, h) = image.dimensions();
            if u64::from(w) * u64::from(h) > gridcraft_chart::MAX_PICTURE_PIXELS {
                log::warn!("chart picture {mime} has more pixels than a chart can render; leaving it out");
                return None;
            }
            Some(image.to_rgba8())
        }
        Err(err) => {
            log::warn!("chart picture {mime} could not be decoded for the PDF export ({err}); leaving it out");
            None
        }
    }
}

/// The `source` crop of `image`, scaled to `tw`×`th` pixels with `alpha` folded into the alpha
/// plane. `None` for an empty box or crop.
fn picture_pixels(image: &image::RgbaImage, source: Option<[f32; 4]>, tw: u32, th: u32, alpha: f32) -> Option<(Vec<u8>, u32, u32)> {
    let (sw, sh) = image.dimensions();
    if sw == 0 || sh == 0 || tw == 0 || th == 0 {
        return None;
    }
    let crop = source.unwrap_or([0.0, 0.0, 1.0, 1.0]).map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 });
    let (l, t, r, b) = (crop[0].min(crop[2]), crop[1].min(crop[3]), crop[0].max(crop[2]), crop[1].max(crop[3]));
    if r <= l || b <= t {
        return None;
    }
    // Sample the fractional source box directly: flooring the source rectangle before resizing
    // would shift a cropped picture by up to a pixel and change its aspect. A reduced picture
    // averages the source pixels inside each output pixel's footprint (weighted by overlap), so a
    // large reduction keeps thin light/dark detail instead of aliasing it away; upscaling and
    // near-1:1 output keep the four-tap bilinear sample.
    let mut out = image::RgbaImage::new(tw, th);
    let (sx, sy) = ((r - l) * sw as f32, (b - t) * sh as f32);
    let (ox, oy) = (l * sw as f32, t * sh as f32);
    let (reduce_x, reduce_y) = (sx > tw as f32, sy > th as f32);
    let x_taps: Vec<Vec<(u32, f32)>> =
        (0..tw).map(|dx| axis_taps(ox + dx as f32 / tw as f32 * sx, ox + (dx + 1) as f32 / tw as f32 * sx, sw as usize, reduce_x)).collect();
    let y_taps: Vec<Vec<(u32, f32)>> =
        (0..th).map(|dy| axis_taps(oy + dy as f32 / th as f32 * sy, oy + (dy + 1) as f32 / th as f32 * sy, sh as usize, reduce_y)).collect();
    for dy in 0..th {
        let yt = &y_taps[dy as usize];
        for dx in 0..tw {
            let xt = &x_taps[dx as usize];
            // Average RGB weighted by alpha (premultiplied), then divide by the averaged alpha:
            // averaging invisible pixels' RGB directly would darken translucent edges.
            let mut acc = [0.0f32; 4];
            for &(y, wy) in yt {
                for &(x, wx) in xt {
                    let p = image.get_pixel(x, y);
                    let aw = f32::from(p[3]) * wx * wy;
                    acc[3] += aw;
                    for c in 0..3 {
                        acc[c] += f32::from(p[c]) * aw;
                    }
                }
            }
            let a = acc[3];
            let unpremultiply = |c: f32| if a > 0.0 { (c / a).round().clamp(0.0, 255.0) as u8 } else { 0 };
            let px = [unpremultiply(acc[0]), unpremultiply(acc[1]), unpremultiply(acc[2]), a.round().clamp(0.0, 255.0) as u8];
            out.put_pixel(dx, dy, image::Rgba(px));
        }
    }
    if alpha < 1.0 {
        for pixel in out.pixels_mut() {
            pixel[3] = (f32::from(pixel[3]) * alpha).round() as u8;
        }
    }
    Some((out.into_raw(), tw, th))
}

/// Source indices and weights for one output pixel's footprint along one axis; `start`/`end` are
/// continuous source pixel coordinates where pixel `i` spans `[i, i+1)`. Under reduction the
/// weights are the source pixel overlaps (normalized to one); otherwise a bilinear pair is
/// sampled at the footprint centre.
fn axis_taps(start: f32, end: f32, len: usize, reduce: bool) -> Vec<(u32, f32)> {
    if len == 0 {
        return Vec::new();
    }
    let last = (len - 1) as u32;
    if !reduce {
        let centre = ((start + end) * 0.5 - 0.5).clamp(0.0, last as f32);
        let i0 = centre.floor();
        let frac = centre - i0;
        let a = i0 as u32;
        let b = (a + 1).min(last);
        return vec![(a, 1.0 - frac), (b, frac)];
    }
    let lo = start.clamp(0.0, len as f32);
    let hi = end.clamp(0.0, len as f32);
    if hi <= lo {
        return vec![(lo.floor().min(last as f32) as u32, 1.0)];
    }
    let first = lo.floor() as u32;
    let last_exclusive = (hi.ceil() as u32).min(len as u32);
    let mut taps: Vec<(u32, f32)> =
        (first..last_exclusive).map(|i| (i, hi.min(i as f32 + 1.0) - lo.max(i as f32))).filter(|&(_, weight)| weight > 0.0).collect();
    let total: f32 = taps.iter().map(|&(_, weight)| weight).sum();
    if total <= 0.0 || taps.is_empty() {
        return vec![(first.min(last), 1.0)];
    }
    for (_, weight) in &mut taps {
        *weight /= total;
    }
    taps
}

/// Draws one `Prim::Image` box, through the same [`Page::image_rgba`] path as inserted pictures:
/// at most 150 dpi, cropped to the fill's source rectangle, faded by its alpha, and masked by the
/// polygon in chart coordinates (the backend clips rectangles only).
#[allow(clippy::too_many_arguments)]
fn draw_chart_picture(
    pg: &mut Page,
    xf: Xf,
    (x, y, w, h): (f32, f32, f32, f32),
    data: &std::sync::Arc<Vec<u8>>,
    mime: &str,
    alpha: f32,
    source: Option<[f32; 4]>,
    clip: Option<&[[f32; 2]]>,
    fallback: Option<[u8; 4]>,
    fallback_clip: Option<&[[f32; 2]]>,
    optional: bool,
    cache: &mut PictureCache,
) {
    let alpha = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 0.0 };
    let (dw, dh) = (w * xf.k, h * xf.k);
    if alpha <= 0.0 || data.is_empty() || mime.is_empty() || !(dw > 0.0 && dh > 0.0) || !dw.is_finite() || !dh.is_finite() {
        return;
    }
    let (px, py) = xf.p(x, y);
    if !px.is_finite() || !py.is_finite() {
        return;
    }
    // About 150 dpi is plenty for print, as for inserted pictures.
    let tw = ((dw / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32;
    let th = ((dh / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32;
    let format = image::ImageFormat::from_mime_type(mime);
    let key = (std::sync::Arc::as_ptr(data) as usize, data.len(), format);
    // Reuse the reduction across tiles/pages that share the payload, crop, size and alpha.
    let crop = source.unwrap_or([0.0, 0.0, 1.0, 1.0]).map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 });
    let (cl, ct, cr, cb) = (crop[0].min(crop[2]), crop[1].min(crop[3]), crop[0].max(crop[2]), crop[1].max(crop[3]));
    let rkey = (key.0, key.1, key.2, [cl.to_bits(), ct.to_bits(), cr.to_bits(), cb.to_bits()], tw, th, alpha.to_bits());
    let (mut rgba, pw, ph) = if let Some(hit) = cache.reduced_lookup(&rkey) {
        hit
    } else {
        let Some(image) = cache.image(key, data, mime) else { return };
        let Some(computed) = picture_pixels(&image, source, tw, th, alpha) else { return };
        cache.reduced_store(rkey, computed.clone());
        computed
    };
    if let Some(poly) = clip.filter(|c| c.len() >= 3 && c.iter().all(|p| p[0].is_finite() && p[1].is_finite())) {
        mask_picture_to_polygon(&mut rgba, pw, ph, (x, y, w, h), poly, &mut cache.mask);
    }
    // Genuine picture fills are content, not optional decoration: they may use the full document
    // image room. Generated effects stay on the worksheet-reserved path.
    let admitted = if optional {
        pg.image_rgba_chart(Rect::new(px, py, dw, dh), &rgba, [pw, ph])
    } else {
        pg.image_rgba(Rect::new(px, py, dw, dh), &rgba, [pw, ph])
    };
    if admitted {
        return;
    }
    // The document image budget rejected a replacement-filter mark. Its solid fallback keeps a
    // borderless column or area strip visible instead of silently dropping the only fill it had.
    if let Some(color) = fallback {
        if let Some(poly) = fallback_clip.or(clip).filter(|c| c.len() >= 3 && c.iter().all(|p| p[0].is_finite() && p[1].is_finite())) {
            pg.polygon(&xf.pts(poly), Some(blend(color)), None);
        } else {
            pg.fill_rect(px, py, dw, dh, blend(color));
        }
    }
}

/// Sorted even-odd crossings of the `clip` polygon edges with one horizontal scanline.
fn polygon_spans(clip: &[[f32; 2]], scan_y: f32) -> Vec<f32> {
    let mut spans: Vec<f32> = Vec::with_capacity(clip.len());
    for (k, p) in clip.iter().enumerate() {
        let q = clip.get((k + 1) % clip.len()).copied().unwrap_or(*p);
        if (p[1] > scan_y) != (q[1] > scan_y) {
            let t = (scan_y - p[1]) / (q[1] - p[1]);
            let at = p[0] + t * (q[0] - p[0]);
            if at.is_finite() {
                spans.push(at);
            }
        }
    }
    spans.sort_by(f32::total_cmp);
    spans
}

/// Zeroes the alpha of one picture row whose pixel centres fall outside the even-odd spans.
fn mask_row(row: &mut [u8], spans: &[f32], pw: usize, x: f32, w: f32) {
    let mut crossings = 0;
    for col in 0..pw {
        let scan_x = x + (col as f32 + 0.5) / pw as f32 * w;
        while crossings < spans.len() && spans[crossings] <= scan_x {
            crossings += 1;
        }
        if crossings % 2 == 0 {
            row[col * 4 + 3] = 0;
        }
    }
}

/// Bounded fallback when the mask allowance is spent: zeroes pixels whose centre lies outside the
/// polygon's bounding box. It costs no polygon-edge tests and is exact for rectangular clips.
fn mask_picture_to_bounds(rgba: &mut [u8], pw: usize, ph: usize, (x, y, w, h): (f32, f32, f32, f32), (x0, y0, x1, y1): (f32, f32, f32, f32)) {
    for row in 0..ph {
        let scan_y = y + (row as f32 + 0.5) / ph as f32 * h;
        let base = row * pw * 4;
        let in_y = scan_y >= y0 && scan_y <= y1;
        for col in 0..pw {
            if in_y {
                let scan_x = x + (col as f32 + 0.5) / pw as f32 * w;
                if scan_x >= x0 && scan_x <= x1 {
                    continue;
                }
            }
            rgba[base + col * 4 + 3] = 0;
        }
    }
}

/// Zeroes the alpha of every pixel of a `pw`×`ph` picture whose centre, mapped back onto the
/// `x`/`y`/`w`/`h` chart box, falls outside the even-odd `clip` polygon in chart coordinates.
/// Pixels only ever lose opacity, so the picture can be embedded with a soft mask. The edge tests
/// are charged against the draw call's [`MAX_MASK_WORK`], and tiles sharing a clip and y box reuse
/// one scanned set of scanlines instead of rescanning the polygon edges per tile. When the full
/// per-row scan does not fit the remaining allowance, a coarser vertical sampling whose exact
/// scanlines do fit keeps the polygon's shape instead of expanding it to its bounding box.
fn mask_picture_to_polygon(rgba: &mut [u8], pw: u32, ph: u32, (x, y, w, h): (f32, f32, f32, f32), clip: &[[f32; 2]], cache: &mut MaskCache) {
    let (pw, ph) = (pw as usize, ph as usize);
    if pw == 0 || ph == 0 || rgba.len() < pw * ph * 4 || !(w > 0.0 && h > 0.0) {
        return;
    }
    let clip_key = (clip.as_ptr() as usize, clip.len());
    if cache.clip != Some(clip_key) {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for p in clip {
            x0 = x0.min(p[0]);
            y0 = y0.min(p[1]);
            x1 = x1.max(p[0]);
            y1 = y1.max(p[1]);
        }
        cache.clip = Some(clip_key);
        cache.bounds = (x0, y0, x1, y1);
        cache.box_key = (0, 0, 0);
        cache.stride = 1;
        cache.rows.clear();
        cache.rows_bytes = 0;
    }
    let box_key = (y.to_bits(), h.to_bits(), ph as u32);
    let reuse = cache.box_key == box_key && cache.stride >= 1 && cache.rows.len() == ph.div_ceil(cache.stride);
    if !reuse {
        let full_cost = ph as u64 * clip.len() as u64;
        let stride = if full_cost <= cache.work {
            1
        } else {
            let affordable = cache.work / clip.len() as u64;
            if affordable == 0 {
                mask_picture_to_bounds(rgba, pw, ph, (x, y, w, h), cache.bounds);
                return;
            }
            (ph as u64).div_ceil(affordable).max(1) as usize
        };
        let sample_rows = ph.div_ceil(stride);
        // Charge every retained scanline's edge tests before scanning any of them.
        let cost = sample_rows as u64 * clip.len() as u64;
        if cost > cache.work {
            mask_picture_to_bounds(rgba, pw, ph, (x, y, w, h), cache.bounds);
            return;
        }
        cache.work -= cost;
        cache.box_key = box_key;
        cache.stride = stride;
        cache.rows.clear();
        cache.rows_bytes = 0;
        let mut keep = true;
        for coarse in 0..sample_rows {
            let first = coarse * stride;
            let band_rows = (ph - first).min(stride);
            // The scanline runs through the middle of the band's covered full rows.
            let scan_y = y + (first as f32 + band_rows as f32 * 0.5) / ph as f32 * h;
            let mut spans = polygon_spans(clip, scan_y);
            for row in first..(first + band_rows) {
                mask_row(&mut rgba[row * pw * 4..(row + 1) * pw * 4], &spans, pw, x, w);
            }
            if keep {
                // `polygon_spans` reserves for the clip's vertex count; shrink before retaining
                // and charge the allocation the cache actually keeps.
                spans.shrink_to_fit();
                cache.rows_bytes += spans.capacity() * std::mem::size_of::<f32>();
                if cache.rows_bytes <= MAX_MASK_SCANLINE_BYTES {
                    cache.rows.push(spans);
                } else {
                    cache.rows.clear();
                    cache.rows_bytes = 0;
                    keep = false;
                }
            }
        }
        if cache.rows.len() != sample_rows {
            // An incomplete row cache cannot be reused: make the next tile scan its rows again.
            cache.box_key = (0, 0, 0);
            cache.stride = 1;
            cache.rows.clear();
            cache.rows_bytes = 0;
        }
        return;
    }
    // Side-by-side tiles of one fill share the clip and y box: reuse their scanline crossings.
    for row in 0..ph {
        let spans = &cache.rows[(row / cache.stride).min(cache.rows.len().saturating_sub(1))];
        mask_row(&mut rgba[row * pw * 4..(row + 1) * pw * 4], spans, pw, x, w);
    }
}

/// Everything needed to draw one page block (a run of rows × a run of columns).
pub(super) struct Block<'a> {
    pub(super) wb: &'a Workbook,
    si: usize,
    pub(super) sh: &'a Sheet,
    rows: (u32, u32),
    cols: (u32, u32),
    /// Page x of each column's left edge, plus the right edge of the last.
    pub(super) xs: Vec<f32>,
    pub(super) ys: Vec<f32>,
    pub(super) k: f32,
    pub(super) scale: f32,
    pub(super) mirror_axis: f32,
}

impl Block<'_> {
    fn point_x(&self, x: f32) -> f32 {
        if self.sh.right_to_left { self.mirror_axis - x } else { x }
    }
    pub(super) fn text_x(&self, x: f32, width: f32) -> f32 {
        if self.sh.right_to_left { self.mirror_axis - x - width } else { x }
    }
    pub(super) fn drawn_rect(&self, r: RangeRef) -> (f32, f32, f32, f32) {
        let (x, y, w, h) = self.rect(r);
        (self.text_x(x, w), y, w, h)
    }
    fn x(&self, col: u32) -> f32 {
        if col >= self.cols.0 && col <= self.cols.1 + 1 {
            return self.xs.get((col - self.cols.0) as usize).copied().unwrap_or(0.0);
        }
        let x0 = self.xs.first().copied().unwrap_or(0.0);
        x0 + ((self.sh.col_left(col) - self.sh.col_left(self.cols.0)) as f32) * self.k
    }
    fn y(&self, row: u32) -> f32 {
        if row >= self.rows.0 && row <= self.rows.1 + 1 {
            return self.ys.get((row - self.rows.0) as usize).copied().unwrap_or(0.0);
        }
        let y0 = self.ys.first().copied().unwrap_or(0.0);
        y0 + ((self.sh.row_top(row) - self.sh.row_top(self.rows.0)) as f32) * self.k
    }
    pub(super) fn rect(&self, r: RangeRef) -> (f32, f32, f32, f32) {
        let (x0, y0) = (self.x(r.start.col), self.y(r.start.row));
        (x0, y0, self.x(r.end.col.saturating_add(1)) - x0, self.y(r.end.row.saturating_add(1)) - y0)
    }
    pub(super) fn range(&self) -> RangeRef {
        RangeRef::new(CellRef::new(self.rows.0, self.cols.0), CellRef::new(self.rows.1, self.cols.1))
    }
}

fn border_dash(style: BorderStyle, k: f32) -> Vec<f32> {
    let u = k.max(0.2);
    match style {
        BorderStyle::Dashed | BorderStyle::MediumDashed => vec![4.0 * u, 2.0 * u],
        BorderStyle::Dotted => vec![1.0 * u, 1.0 * u],
        BorderStyle::Hair => vec![0.75 * u, 0.75 * u],
        BorderStyle::DashDot | BorderStyle::MediumDashDot | BorderStyle::SlantDashDot => vec![4.0 * u, 1.5 * u, 1.0 * u, 1.5 * u],
        BorderStyle::DashDotDot | BorderStyle::MediumDashDotDot => vec![4.0 * u, 1.5 * u, 1.0 * u, 1.5 * u, 1.0 * u, 1.5 * u],
        _ => vec![],
    }
}

fn draw_border(pg: &mut Page, b: &BorderLine, wb: &Workbook, start: Point, end: Point, k: f32) {
    if b.is_none() {
        return;
    }
    let (x0, y0, x1, y1) = (start.x, start.y, end.x, end.y);
    let color = rgb_of(b.color, wb).unwrap_or([0, 0, 0]);
    if b.style == BorderStyle::Double {
        let off = 1.0 * k;
        let lw = (0.75 * k).max(0.2);
        let (dx, dy) = if (y0 - y1).abs() < 0.001 { (0.0, off) } else { (off, 0.0) };
        pg.stroke_line(x0 - dx, y0 - dy, x1 - dx, y1 - dy, lw, color);
        pg.stroke_line(x0 + dx, y0 + dy, x1 + dx, y1 + dy, lw, color);
        return;
    }
    let lw = (b.style.width() * k).clamp(0.25, 6.0);
    pg.stroke_line_dashed(Point::new(x0, y0), Point::new(x1, y1), lw, color, &border_dash(b.style, k));
}

/// Merged areas active at one row of a downward sweep, kept disjoint: by first column, their last
/// column and last row. Adding, dropping and looking up a merge costs log(active merges).
#[derive(Default)]
struct MergeSweep {
    cols: std::collections::BTreeMap<u32, (u32, u32)>,
    /// (last row, first column) of the active merges, soonest ending first.
    ends: std::collections::BinaryHeap<std::cmp::Reverse<(u32, u32)>>,
}

impl MergeSweep {
    /// Moves down to `row` (rows never decrease), dropping the merges that end above it.
    fn advance(&mut self, row: u32) {
        while let Some(std::cmp::Reverse((end, col))) = self.ends.peek().copied() {
            if end >= row {
                break;
            }
            self.ends.pop();
            self.cols.remove(&col);
        }
    }

    /// Does an active merge meet columns `c0..=c1`? The intervals are disjoint, so only the last
    /// one starting at or before `c1` can.
    fn meets(&self, c0: u32, c1: u32) -> bool {
        self.cols.range(..=c1).next_back().is_some_and(|(_, (end, _))| *end >= c0)
    }

    /// Adds merge `m`, at row `row`, unless it overlaps an active one.
    fn add(&mut self, m: RangeRef, row: u32) -> bool {
        self.advance(row);
        if self.meets(m.start.col, m.end.col) {
            return false;
        }
        self.cols.insert(m.start.col, (m.end.col, m.end.row));
        self.ends.push(std::cmp::Reverse((m.end.row, m.start.col)));
        true
    }
}

/// The merged areas that meet `block`, ordered by the row where they enter it, then by column,
/// leaving out any that overlaps one kept before it (only a damaged file has overlapping merges;
/// Excel drops them when it repairs one). One sweep down the rows instead of a scan of every
/// merge per cell.
fn block_merges(sh: &Sheet, block: RangeRef) -> Vec<RangeRef> {
    let top = |m: &RangeRef| m.start.row.max(block.start.row);
    let mut merges: Vec<RangeRef> = sh.merges.iter().filter(|m| m.intersects(&block)).copied().collect();
    merges.sort_by_key(|m| (top(m), m.start.col));
    let mut sweep = MergeSweep::default();
    merges.retain(|m| sweep.add(*m, top(m)));
    merges
}

/// Answers "is this cell inside a merge?" for cells asked in row-major order, from the merges of
/// [`block_merges`].
struct Covered<'a> {
    merges: &'a [RangeRef],
    top: u32,
    next: usize,
    sweep: MergeSweep,
}

impl<'a> Covered<'a> {
    fn new(merges: &'a [RangeRef], block: RangeRef) -> Self {
        Self { merges, top: block.start.row, next: 0, sweep: MergeSweep::default() }
    }

    fn covers(&mut self, c: CellRef) -> bool {
        while let Some(m) = self.merges.get(self.next).filter(|m| m.start.row.max(self.top) <= c.row) {
            self.sweep.add(*m, m.start.row.max(self.top));
            self.next += 1;
        }
        self.sweep.advance(c.row);
        self.sweep.meets(c.col, c.col)
    }
}

/// Draws the cells of a block: fills, gridlines, data bars, borders and text.
pub(super) fn draw_block(pg: &mut Page, b: &Block, gridlines: bool, cf: &mut crate::cf::CfCache, pics: &mut PicCache) {
    let (bx, by) = (b.xs.first().copied().unwrap_or(0.0), b.ys.first().copied().unwrap_or(0.0));
    let (bw, bh) = (b.xs.last().copied().unwrap_or(bx) - bx, b.ys.last().copied().unwrap_or(by) - by);
    if bw <= 0.0 || bh <= 0.0 {
        return;
    }
    let block = b.range();
    let sh = b.sh;
    let merges = block_merges(sh, block);
    let by_start: std::collections::HashMap<CellRef, RangeRef> = merges.iter().map(|m| (m.start, *m)).collect();
    // Cells worth visiting, in row-major order (which `Covered` needs).
    let mut covered = Covered::new(&merges, block);
    let cells: Vec<CellRef> = if block.count() <= DENSE_BLOCK {
        block.iter().filter(|c| !covered.covers(*c)).collect()
    } else {
        let mut set: Vec<CellRef> = sh.cells.iter_range(block).map(|(c, _)| c).collect();
        set.extend(sh.spill.range(block.start..=block.end).map(|(c, _)| *c).filter(|c| block.contains(*c)));
        set.sort_unstable();
        set.dedup();
        set.retain(|c| !covered.covers(*c));
        set
    };
    pg.save();
    pg.clip_rect(b.text_x(bx, bw), by, bw, bh);
    if gridlines {
        let grey = [0xB0, 0xB0, 0xB0];
        let lw = (0.35 * b.scale).clamp(0.1, 0.5);
        for x in &b.xs {
            pg.stroke_line(b.point_x(*x), by, b.point_x(*x), by + bh, lw, grey);
        }
        for y in &b.ys {
            pg.stroke_line(b.point_x(bx), *y, b.point_x(bx + bw), *y, lw, grey);
        }
    }
    // Cheap pre-filter: blank, unstyled cells outside tables and conditional formats draw nothing.
    let skip = |c: &CellRef| {
        sh.cond_formats.is_empty()
            && sh.value_ref(*c).is_none_or(|v| v.is_empty())
            && sh.style_id(*c) == StyleId::DEFAULT
            && (sh.tables.is_empty() || sh.table_at(*c).is_none())
    };
    let looks: Vec<(CellRef, Look)> = cells
        .iter()
        .filter(|c| !skip(c))
        .chain(merges.iter().map(|m| &m.start))
        .map(|c| (*c, cell_look(b.wb, b.si, sh, *c, cf)))
        .filter(|(c, l)| {
            l.fill.is_some()
                || l.cf.is_some()
                || by_start.contains_key(c)
                || !sh.value(*c).is_empty()
                || l.style.borders != Borders::default()
                || l.style.num_fmt.as_str() == "checkbox"
        })
        .collect();
    let rect_of = |c: CellRef| -> (f32, f32, f32, f32, bool) {
        match by_start.get(&c) {
            Some(m) => {
                let (x, y, w, h) = b.rect(*m);
                (x, y, w, h, true)
            }
            None => {
                let (x, y, w, h) = b.rect(RangeRef::cell(c));
                (x, y, w, h, false)
            }
        }
    };
    // Fills (merged blocks hide the gridlines inside them).
    for (c, l) in &looks {
        let (x, y, w, h, merged) = rect_of(*c);
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
        if let Some(f) = l.fill {
            pg.fill_rect(b.text_x(x, w), y, w, h, f);
        } else if merged && gridlines {
            pg.fill_rect(b.text_x(x, w), y, w, h, [255, 255, 255]);
        }
        if merged && gridlines {
            pg.rect_stroke(b.text_x(x, w), y, w, h, (0.35 * b.scale).clamp(0.1, 0.5), [0xB0, 0xB0, 0xB0]);
        }
        if let Some((frac, rgb, _)) = l.cf.as_ref().and_then(|cf| cf.bar) {
            let pad = 1.5 * b.k;
            let bwid = ((w - 2.0 * pad) * frac.clamp(0.0, 1.0)).max(0.0);
            pg.fill_rect(b.text_x(x + pad, bwid), y + pad, bwid, (h - 2.0 * pad).max(0.0), rgb);
        }
    }
    // Borders.
    for (c, l) in &looks {
        let (x, y, w, h, merged) = rect_of(*c);
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
        let bd = &l.style.borders;
        let (right, bottom) = match by_start.get(c).filter(|_| merged) {
            Some(m) => (
                b.wb.styles.get(sh.style_id(CellRef::new(m.start.row, m.end.col))).borders.right,
                b.wb.styles.get(sh.style_id(CellRef::new(m.end.row, m.start.col))).borders.bottom,
            ),
            None => (bd.right, bd.bottom),
        };
        draw_border(pg, &bd.top, b.wb, Point::new(b.point_x(x), y), Point::new(b.point_x(x + w), y), b.k);
        draw_border(pg, &bottom, b.wb, Point::new(b.point_x(x), y + h), Point::new(b.point_x(x + w), y + h), b.k);
        draw_border(pg, &bd.left, b.wb, Point::new(b.point_x(x), y), Point::new(b.point_x(x), y + h), b.k);
        draw_border(pg, &right, b.wb, Point::new(b.point_x(x + w), y), Point::new(b.point_x(x + w), y + h), b.k);
        draw_border(pg, &bd.diag_down, b.wb, Point::new(b.point_x(x), y), Point::new(b.point_x(x + w), y + h), b.k);
        draw_border(pg, &bd.diag_up, b.wb, Point::new(b.point_x(x), y + h), Point::new(b.point_x(x + w), y), b.k);
    }
    // Text.
    for (c, l) in &looks {
        let (x, y, w, h, merged) = rect_of(*c);
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
        if let Some(picture) = sh.cell_pictures.get(c) {
            draw_cell_picture(pg, pics, (b.si, *c), &picture.data, (b.text_x(x, w), y, w, h), b.k);
        } else if let Some(on) = checkbox_state(l, &sh.value(*c)) {
            draw_checkbox(pg, (b.text_x(x, w), y, w, h), b.k, on);
        } else {
            draw_text(pg, b, TextPlacement { cell: *c, look: l, rect: (x, y, w, h), merged, merges: &merges, limits: (bx, bx + bw) });
        }
    }
    pg.restore();
}

/// A checkbox cell prints TRUE/FALSE (and empty) as a box, as on screen (#2972); other values
/// print as text.
fn checkbox_state(l: &Look, v: &Value) -> Option<bool> {
    if l.style.num_fmt.as_str() != "checkbox" || l.cf.as_ref().is_some_and(|cf| cf.hide_value) {
        return None;
    }
    match v {
        Value::Bool(on) => Some(*on),
        Value::Empty => Some(false),
        _ => None,
    }
}

/// A checkbox centred in the cell: white with a grey outline, or green with a white tick.
fn draw_checkbox(pg: &mut Page, (x, y, w, h): (f32, f32, f32, f32), k: f32, on: bool) {
    let s = (13.2 * k).min(w - 2.0 * k).min(h - 2.0 * k);
    if s <= 0.0 {
        return;
    }
    let (bx, by) = (x + (w - s) / 2.0, y + (h - s) / 2.0);
    let corners = [[bx, by], [bx + s, by], [bx + s, by + s], [bx, by + s]];
    if on {
        let green = [0x10, 0x7C, 0x41];
        pg.polygon(&corners, Some(green), Some((green, 0.75 * k)));
        let tick = [[bx + 0.22 * s, by + 0.52 * s], [bx + 0.42 * s, by + 0.72 * s], [bx + 0.78 * s, by + 0.30 * s]];
        pg.polyline(&tick, 0.14 * s, [0xFF, 0xFF, 0xFF], &[]);
    } else {
        pg.polygon(&corners, Some([0xFF, 0xFF, 0xFF]), Some(([110, 110, 110], 0.75 * k)));
    }
}

pub(super) struct PendingPdfLink {
    pub(super) page: usize,
    pub(super) sheet: usize,
    pub(super) rect: (f32, f32, f32, f32),
    pub(super) target: String,
}

pub(super) struct PrintedBlock {
    pub(super) page: usize,
    pub(super) sheet: usize,
    pub(super) rows: (u32, u32),
    pub(super) cols: (u32, u32),
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) k: f32,
    /// The page x that right-to-left sheets are mirrored about; `None` for left-to-right sheets.
    pub(super) mirror_axis: Option<f32>,
}

/// PDF annotations are not affected by graphics clipping, so intersect each cell with its page
/// block before adding a clickable rectangle. A repeated print-title cell may appear on several
/// pages and receives one annotation on each of them.
pub(super) fn draw_block_links(pg: &mut Page, b: &Block, page: usize, pending: &mut Vec<PendingPdfLink>) {
    let range = b.range();
    let (Some(&bx), Some(&by), Some(&right), Some(&bottom)) = (b.xs.first(), b.ys.first(), b.xs.last(), b.ys.last()) else { return };
    let by_start: std::collections::HashMap<CellRef, RangeRef> = block_merges(b.sh, range).into_iter().map(|m| (m.start, m)).collect();
    for (cell, link) in b.sh.hyperlinks.range(range.start..=range.end) {
        if !range.contains(*cell) {
            continue;
        }
        let cell_range = by_start.get(cell).copied().unwrap_or(RangeRef::cell(*cell));
        let (x, y, w, h) = b.rect(cell_range);
        let (x0, y0, x1, y1) = (x.max(bx), y.max(by), (x + w).min(right), (y + h).min(bottom));
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let rect = (b.text_x(x0, x1 - x0), y0, x1 - x0, y1 - y0);
        match crate::links::classify(&link.target) {
            crate::links::LinkKind::External(uri) => pg.link_uri(rect.0, rect.1, rect.2, rect.3, &uri),
            crate::links::LinkKind::Internal(target) if !link.external => {
                pending.push(PendingPdfLink { page, sheet: b.si, rect, target });
            }
            _ => {}
        }
    }
}

pub(super) fn printed_target(wb: &Workbook, blocks: &[PrintedBlock], source_sheet: usize, target: &str) -> Option<(usize, f32, f32)> {
    let target = target.trim().trim_start_matches('#').trim_start_matches('=');
    let (sheet_name, range) = split_sheet(target);
    let sheet = sheet_name.map_or(Some(source_sheet), |name| wb.sheet_index(&name))?;
    let cell = RangeRef::parse(&range.replace('$', ""))?.start;
    let sh = wb.sheet(sheet)?;
    let block = blocks.iter().find(|b| b.sheet == sheet && (b.rows.0..=b.rows.1).contains(&cell.row) && (b.cols.0..=b.cols.1).contains(&cell.col))?;
    let x = block.x + (sh.col_left(cell.col) - sh.col_left(block.cols.0)) as f32 * block.k;
    let x = match block.mirror_axis {
        Some(axis) => axis - x - (sh.col_left(cell.col.saturating_add(1)) - sh.col_left(cell.col)) as f32 * block.k,
        None => x,
    };
    let y = block.y + (sh.row_top(cell.row) - sh.row_top(block.rows.0)) as f32 * block.k;
    Some((block.page, x, y))
}

pub(super) fn draw_headings(pg: &mut Page, b: &Block, col_heads: bool, row_heads: bool, at: (f32, f32), size: (f32, f32)) {
    let fill = [0xF2, 0xF2, 0xF2];
    let line = [0xA0, 0xA0, 0xA0];
    let fsize = 9.0 * b.scale.max(0.1);
    let lw = (0.35 * b.scale).clamp(0.1, 0.5);
    if col_heads {
        let y = at.1;
        for col in b.cols.0..=b.cols.1 {
            let (x0, x1) = (b.x(col), b.x(col + 1));
            if x1 - x0 <= 0.0 {
                continue;
            }
            pg.fill_rect(b.text_x(x0, x1 - x0), y, x1 - x0, size.1, fill);
            pg.rect_stroke(b.text_x(x0, x1 - x0), y, x1 - x0, size.1, lw, line);
            let t = gridcraft_core::col_to_letters(col);
            let tw = gridcraft_pdf::text_width(Font::Helvetica, fsize, &t);
            pg.text(b.text_x(x0 + (x1 - x0 - tw) / 2.0, tw), y + size.1 / 2.0 + fsize * 0.35, fsize, Font::Helvetica, [0x40, 0x40, 0x40], &t);
        }
    }
    if row_heads {
        let x = at.0;
        for row in b.rows.0..=b.rows.1 {
            let (y0, y1) = (b.y(row), b.y(row + 1));
            if y1 - y0 <= 0.0 {
                continue;
            }
            pg.fill_rect(b.text_x(x, size.0), y0, size.0, y1 - y0, fill);
            pg.rect_stroke(b.text_x(x, size.0), y0, size.0, y1 - y0, lw, line);
            let t = (row + 1).to_string();
            let tw = gridcraft_pdf::text_width(Font::Helvetica, fsize, &t);
            pg.text(b.text_x(x + (size.0 - tw) / 2.0, tw), y0 + (y1 - y0) / 2.0 + fsize * 0.35, fsize, Font::Helvetica, [0x40, 0x40, 0x40], &t);
        }
    }
}

/// Builds a block for rows × cols positioned at (x, y) on the page.
pub(super) fn make_block<'a>(
    wb: &'a Workbook,
    si: usize,
    sh: &'a Sheet,
    rows: (u32, u32),
    cols: (u32, u32),
    origin: (f32, f32),
    lay: &SheetLayout,
) -> Block<'a> {
    let (x, y) = origin;
    let k = lay.k();
    let mut xs = Vec::with_capacity((cols.1 - cols.0 + 2) as usize);
    let mut acc = x;
    xs.push(acc);
    for c in cols.0..=cols.1 {
        acc += sh.col_width(c) * k;
        xs.push(acc);
    }
    let mut ys = Vec::with_capacity((rows.1 - rows.0 + 2) as usize);
    let mut acc = y;
    ys.push(acc);
    for r in rows.0..=rows.1 {
        acc += sh.row_height(r) * k;
        ys.push(acc);
    }
    Block { wb, si, sh, rows, cols, xs, ys, k, scale: lay.scale, mirror_axis: lay.page_w }
}

#[cfg(test)]
mod image_tests {
    use super::*;

    /// A 1×1 opaque-red PNG (70 bytes).
    const RED_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP4z8DwHwAFAAH/VscvDQAAAABJRU5ErkJggg==";
    /// A 1×1 opaque-red GIF, BMP and TIFF (43, 58 and 143 bytes).
    const RED_GIF_B64: &str = "R0lGODdhAQABAIEAAP8AAAAAAAAAAAAAACwAAAAAAQABAAAIBAABBAQAOw==";
    const RED_BMP_B64: &str = "Qk06AAAAAAAAADYAAAAoAAAAAQAAAAEAAAABABgAAAAAAAQAAADEDgAAxA4AAAAAAAAAAAAAAAD/AA==";
    const RED_TIFF_B64: &str = "SUkqAAgAAAAKAAABBAABAAAAAQAAAAEBBAABAAAAAQAAAAIBAwADAAAAhgAAAAMBAwABAAAAAQAAAAYBAwABAAAAAgAAABEBBAABAAAAjAAAABUBAwABAAAAAwAAABYBBAABAAAAAQAAABcBBAABAAAAAwAAABwBAwABAAAAAQAAAAAAAAAIAAgACAD/AAA=";

    fn red_png() -> std::sync::Arc<Vec<u8>> {
        std::sync::Arc::new(crate::io::base64_decode(RED_PNG_B64).unwrap())
    }

    fn render(prims: &[gridcraft_chart::Prim]) -> Vec<u8> {
        let mut doc = gridcraft_pdf::PdfDoc::new();
        draw_prims(doc.add_page(200.0, 200.0), prims, Xf { ox: 0.0, oy: 0.0, k: 1.0 });
        doc.finish().unwrap()
    }

    fn image_prim_bytes(data: std::sync::Arc<Vec<u8>>, mime: &str, alpha: f32, source: Option<[f32; 4]>) -> gridcraft_chart::Prim {
        gridcraft_chart::Prim::Image {
            x: 10.0,
            y: 20.0,
            w: 50.0,
            h: 50.0,
            data,
            mime: mime.into(),
            alpha,
            source,
            clip: None,
            fallback: None,
            fallback_clip: None,
            decorative: false,
        }
    }

    fn image_prim(mime: &str, alpha: f32, source: Option<[f32; 4]>) -> gridcraft_chart::Prim {
        image_prim_bytes(red_png(), mime, alpha, source)
    }

    #[test]
    fn the_decoded_picture_cache_is_bounded_by_bytes_and_reuses_small_decodes() {
        let png = |rgb: [u8; 3]| -> Vec<u8> {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 4, image::Rgb(rgb))).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            bytes.into_inner()
        };
        let (a, b, c) = (png([255, 0, 0]), png([0, 255, 0]), png([0, 0, 255]));
        let key = |bytes: &Vec<u8>| (bytes.as_ptr() as usize, bytes.len(), Some(image::ImageFormat::Png));
        // Each 4×4 RGBA image decodes to 64 bytes: the 128-byte cap holds two.
        let mut cache = PictureCache { max_bytes: 128, ..Default::default() };
        assert!(cache.image(key(&a), &a, "image/png").is_some(), "the first image fits");
        assert!(cache.image(key(&b), &b, "image/png").is_some(), "the second image fits");
        assert_eq!((cache.bytes, cache.decoded.len()), (128, 2), "two 64-byte images are retained");
        assert!(cache.image(key(&c), &c, "image/png").is_some(), "an image past the cap still renders");
        assert_eq!(cache.decoded.len(), 1, "the cache resets to the new image");
        assert_eq!(cache.bytes, 64, "only the new image's bytes are retained");
        assert!(matches!(cache.image(key(&c), &c, "image/png"), Some(Cow::Borrowed(_))), "the retained third picture is reused");
        assert!(matches!(cache.image(key(&a), &a, "image/png"), Some(Cow::Borrowed(_))), "an evicted image decodes again into the freed share");
        assert_eq!((cache.bytes, cache.decoded.len()), (128, 2), "the evicted image decodes again and fits");
        let bad = b"not an image".to_vec();
        assert!(cache.image(key(&bad), &bad, "image/x-unknown").is_none(), "a broken payload decodes to none");
        assert_eq!((cache.bytes, cache.decoded.len()), (128, 3), "the failure is remembered without spending bytes");
    }

    #[test]
    fn an_eightfold_reduction_averages_the_source_footprint() {
        // [white, white, white, black, black, white, white, white] repeating: 6 light of 8.
        let image = image::RgbaImage::from_fn(8, 8, |x, _| image::Rgba(if !(3..5).contains(&x) { [255, 255, 255, 255] } else { [0, 0, 0, 255] }));
        let (pixels, w, h) = picture_pixels(&image, None, 1, 1, 1.0).expect("one output pixel");
        assert_eq!((w, h), (1, 1));
        let grey = pixels[0];
        assert!((i32::from(grey) - 191).abs() <= 2, "the reduced motif averages to light grey, not black: {grey}");
        assert_eq!(pixels[3], 255, "opaque source stays opaque");
    }

    #[test]
    fn an_upscaled_picture_keeps_the_four_tap_bilinear_sample() {
        let image = image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba(if x == 0 { [0, 0, 0, 255] } else { [255, 255, 255, 245] }));
        let (pixels, w, h) = picture_pixels(&image, None, 3, 1, 1.0).expect("three output pixels");
        assert_eq!((w, h), (3, 1));
        assert!(pixels[0] < 64, "left edge stays dark: {}", pixels[0]);
        assert!((i32::from(pixels[4]) - 125).abs() <= 2, "the middle weights colour by alpha: {}", pixels[4]);
        assert!(pixels[8] > 240, "right edge stays light: {}", pixels[8]);
        assert_eq!(pixels[3], 255, "alpha stays at the left pixel's 255");
        assert!((i32::from(pixels[7]) - 250).abs() <= 2, "alpha interpolates too: {}", pixels[7]);
    }

    #[test]
    fn resampling_weights_colour_by_alpha_so_transparent_pixels_do_not_darken_edges() {
        let opaque = image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba(if x == 0 { [255, 0, 0, 255] } else { [0, 0, 0, 0] }));
        let tinted = image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba(if x == 0 { [255, 0, 0, 255] } else { [255, 0, 0, 0] }));
        let (a, ..) = picture_pixels(&opaque, None, 1, 1, 1.0).expect("reduced pixel");
        let (b, ..) = picture_pixels(&tinted, None, 1, 1, 1.0).expect("reduced pixel");
        assert!((i32::from(a[0]) - 255).abs() <= 2, "transparent black does not darken the red edge: {a:?}");
        assert_eq!(a, b, "transparent pixel colour does not matter");
        assert!((i32::from(a[3]) - 128).abs() <= 2, "alpha is the weighted average: {a:?}");
    }

    #[test]
    fn a_reduced_picture_is_reused_across_tiles() {
        let image = image::RgbaImage::from_fn(4, 4, |x, y| image::Rgba([(x * 60) as u8, (y * 60) as u8, 0, 255]));
        let mut cache = PictureCache::default();
        let k = (1usize, 2usize, Some(image::ImageFormat::Png));
        let crop: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
        let key: ReductionKey = (k.0, k.1, k.2, [0, 0, 1.0f32.to_bits(), 1.0f32.to_bits()], 2, 2, 1.0f32.to_bits());
        assert!(cache.reduced_lookup(&key).is_none(), "nothing reduced before the first tile");
        let first = picture_pixels(&image, Some(crop), 2, 2, 1.0).expect("first reduction");
        cache.reduced_store(key, first.clone());
        assert!(cache.reduced_bytes > 0 && cache.reduced.len() == 1);
        let second = cache.reduced_lookup(&key).expect("the second tile reuses the reduction");
        assert_eq!(second, first, "reused pixels are identical");
        // A reduction larger than the whole reduced allowance is not retained.
        cache.reduced_store((9, 9, None, [0; 4], 1, 1, 0), (vec![0u8; MAX_REDUCED_CACHE_BYTES + 1], 1, 1));
        assert!(cache.reduced_lookup(&(9, 9, None, [0; 4], 1, 1, 0)).is_none());
    }

    #[test]
    fn an_image_prim_embeds_one_pdf_image_object() {
        let text = String::from_utf8_lossy(&render(&[image_prim("image/png", 1.0, None)])).into_owned();
        assert_eq!(text.matches("/Subtype /Image").count(), 1, "{text}");
        assert!(!text.contains("/SMask"), "an opaque picture needs no soft mask");
        // 50pt at 150 dpi is 105px.
        assert!(text.contains("/Width 105") && text.contains("/Height 105"), "{text}");
    }

    #[test]
    fn a_clipped_picture_prim_is_masked_into_a_soft_mask() {
        let clipped = gridcraft_chart::Prim::Image {
            x: 10.0,
            y: 20.0,
            w: 50.0,
            h: 50.0,
            data: red_png(),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: Some(std::sync::Arc::new(vec![[10.0, 20.0], [60.0, 20.0], [10.0, 70.0]])),
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let text = String::from_utf8_lossy(&render(&[clipped])).into_owned();
        // The picture and the soft mask built from its polygon are both image objects; the
        // source picture is opaque, so the mask proves the polygon was applied.
        assert_eq!(text.matches("/Subtype /Image").count(), 2, "{text}");
        assert!(text.contains("/SMask"), "the polygon mask becomes a soft mask: {text}");
    }

    #[test]
    fn a_polygon_covering_the_whole_box_leaves_an_opaque_picture_unmasked() {
        let covered = gridcraft_chart::Prim::Image {
            x: 10.0,
            y: 20.0,
            w: 50.0,
            h: 50.0,
            data: red_png(),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: Some(std::sync::Arc::new(vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]])),
            fallback: None,
            fallback_clip: None,
            decorative: false,
        };
        let text = String::from_utf8_lossy(&render(&[covered])).into_owned();
        assert_eq!(text.matches("/Subtype /Image").count(), 1, "no pixel loses opacity: {text}");
        assert!(!text.contains("/SMask"), "{text}");
    }

    #[test]
    fn side_by_side_picture_tiles_share_one_polygon_scan() {
        let clip = vec![[0.0, 0.0], [10.0, 0.0], [0.0, 10.0]];
        let mut cache = MaskCache::default();
        let mut left = vec![255u8; 10 * 10 * 4];
        mask_picture_to_polygon(&mut left, 10, 10, (0.0, 0.0, 10.0, 10.0), &clip, &mut cache);
        let spent = MAX_MASK_WORK - cache.work;
        assert_eq!(spent, 10 * 3, "one tile scans every polygon edge once per row");
        assert_eq!(cache.rows.len(), 10, "the tile's scanlines are retained for reuse");
        assert_eq!(left[3], 255, "the top-left pixel is inside the triangle");
        assert_eq!(left[(9 * 10 + 9) * 4 + 3], 0, "the bottom-right pixel is outside the triangle");
        for k in 1..256 {
            let mut tile = vec![255u8; 10 * 10 * 4];
            mask_picture_to_polygon(&mut tile, 10, 10, (k as f32 * 10.0, 0.0, 10.0, 10.0), &clip, &mut cache);
            assert_eq!(MAX_MASK_WORK - cache.work, spent, "tile {k} reuses the scanlines without scanning edges again");
            assert!(tile.as_chunks::<4>().0.iter().all(|p| p[3] == 0), "tile {k} lies outside the triangle");
        }
    }

    #[test]
    fn polygon_row_cache_accounts_for_each_rows_allocated_capacity() {
        // A 4,096-vertex tall outline whose rows hold two crossings each: `polygon_spans`
        // reserves for the clip's full vertex count on every row, so retaining those reserves
        // uncharged would exceed the scanline cache budget many times over.
        let mut clip = Vec::new();
        for i in 0..2048 {
            clip.push([if i % 2 == 0 { 0.0 } else { 0.25 }, i as f32 * 2.0]);
        }
        for i in (0..2048).rev() {
            clip.push([5.0, i as f32 * 2.0]);
        }
        let mut tile = vec![255u8; 1100 * 4];
        let mut cache = MaskCache::default();
        mask_picture_to_polygon(&mut tile, 1, 1100, (0.0, 0.0, 1.0, 4200.0), &clip, &mut cache);
        assert!(cache.rows_bytes <= MAX_MASK_SCANLINE_BYTES, "the row cache stays within its byte budget");
        let retained: usize = cache.rows.iter().map(|row| row.capacity() * std::mem::size_of::<f32>()).sum();
        assert_eq!(cache.rows_bytes, retained, "the cache charges the capacity it retains");
    }

    #[test]
    fn polygon_mask_falls_back_to_bounds_when_the_work_allowance_is_spent() {
        let clip = vec![[2.0, 2.0], [8.0, 2.0], [2.0, 8.0]];
        let mut exact = vec![255u8; 10 * 10 * 4];
        let mut exact_cache = MaskCache::default();
        mask_picture_to_polygon(&mut exact, 10, 10, (0.0, 0.0, 10.0, 10.0), &clip, &mut exact_cache);
        assert_eq!(exact_cache.work, MAX_MASK_WORK - 30, "ten rows test three edges each");
        assert_eq!(exact[(7 * 10 + 7) * 4 + 3], 0, "the exact mask clears a point inside the bounds but outside the triangle");
        assert_eq!(exact[(2 * 10 + 2) * 4 + 3], 255, "the exact mask keeps a point inside the triangle");
        let mut bounded = vec![255u8; 10 * 10 * 4];
        let mut spent = MaskCache { work: 1, ..Default::default() };
        mask_picture_to_polygon(&mut bounded, 10, 10, (0.0, 0.0, 10.0, 10.0), &clip, &mut spent);
        assert_eq!(spent.work, 1, "the fallback scans no polygon edges");
        assert_eq!(bounded[3], 0, "a pixel outside the polygon bounds is cleared");
        assert_eq!(bounded[(7 * 10 + 7) * 4 + 3], 255, "the bounded fallback keeps pixels inside the bounding box");
        // A later tile with another y box cannot pay for an exact scan either, so the allowance holds.
        let mut next = vec![255u8; 10 * 10 * 4];
        mask_picture_to_polygon(&mut next, 10, 10, (0.0, 10.0, 10.0, 10.0), &clip, &mut spent);
        assert_eq!(spent.work, 1, "aggregate work stays bounded across tiles");
        assert!(next.as_chunks::<4>().0.iter().all(|p| p[3] == 0), "the next tile lies outside the polygon bounds");
    }

    #[test]
    fn a_tight_mask_allowance_keeps_the_polygon_shape_at_lower_resolution() {
        // A 20-row tile and a 3-vertex triangle cost 60 edge tests at full resolution; with 40
        // tests left the mask samples every second scanline (30 tests) and still clears pixels
        // outside the triangle even though they lie inside its bounding box.
        let clip = vec![[0.0, 0.0], [100.0, 0.0], [0.0, 100.0]];
        let mut tile = vec![255u8; 20 * 20 * 4];
        let mut cache = MaskCache { work: 40, ..Default::default() };
        mask_picture_to_polygon(&mut tile, 20, 20, (0.0, 0.0, 100.0, 100.0), &clip, &mut cache);
        assert_eq!(cache.stride, 2, "the mask lowers its vertical resolution to fit the allowance");
        assert_eq!(cache.work, 10, "ten sampled scanlines of three edges each");
        assert_eq!(tile[3], 255, "a pixel inside the triangle keeps its opacity");
        let bottom_right = (19 * 20 + 19) * 4 + 3;
        assert_eq!(tile[bottom_right], 0, "a pixel inside the bounding box but outside the triangle is cleared");
        // A side-by-side tile with the same y box reuses the coarse scanlines without more work.
        let mut next = vec![255u8; 20 * 20 * 4];
        mask_picture_to_polygon(&mut next, 20, 20, (100.0, 0.0, 100.0, 100.0), &clip, &mut cache);
        assert_eq!(cache.work, 10, "the coarse scanlines are shared across tiles");
        assert!(next.as_chunks::<4>().0.iter().all(|p| p[3] == 0), "the next tile lies outside the clip");
    }

    #[test]
    fn a_cropped_transparent_picture_is_one_soft_masked_image() {
        let text = String::from_utf8_lossy(&render(&[image_prim("image/png", 0.4, Some([0.25, 0.0, 0.75, 1.0]))])).into_owned();
        // The picture and the soft mask that carries its alpha are both image objects.
        assert_eq!(text.matches("/Subtype /Image").count(), 2, "{text}");
        assert!(text.contains("/SMask"), "the alpha becomes a soft mask: {text}");
    }

    #[test]
    fn gif_bmp_and_tiff_pictures_embed_in_the_export() {
        for (mime, b64, format) in [
            ("image/gif", RED_GIF_B64, image::ImageFormat::Gif),
            ("image/bmp", RED_BMP_B64, image::ImageFormat::Bmp),
            ("image/tiff", RED_TIFF_B64, image::ImageFormat::Tiff),
        ] {
            assert!(format.reading_enabled(), "{mime} decoding is not compiled in");
            let data = std::sync::Arc::new(crate::io::base64_decode(b64).unwrap());
            let text = String::from_utf8_lossy(&render(&[image_prim_bytes(data, mime, 1.0, None)])).into_owned();
            assert_eq!(text.matches("/Subtype /Image").count(), 1, "{mime}: {text}");
            assert!(!text.contains("/SMask"), "{mime} is opaque and needs no soft mask: {text}");
            assert!(text.contains("/Width 105") && text.contains("/Height 105"), "{mime}: {text}");
        }
    }

    #[test]
    fn unsupported_picture_formats_and_plain_charts_embed_no_images() {
        let emf = String::from_utf8_lossy(&render(&[image_prim("image/x-emf", 1.0, None)])).into_owned();
        assert!(!emf.contains("/Subtype /Image"), "EMF cannot be embedded and is left out: {emf}");
        let plain = String::from_utf8_lossy(&render(&[gridcraft_chart::Prim::Rect {
            x: 1.0,
            y: 1.0,
            w: 10.0,
            h: 10.0,
            fill: Some([255, 0, 0, 255]),
            stroke: None,
            radius: 0.0,
        }]))
        .into_owned();
        assert!(!plain.contains("/Subtype /Image"), "a chart without pictures keeps its pixels: {plain}");
    }
}

#[cfg(test)]
mod merge_tests {
    use super::{CellRef, Covered, RangeRef, Sheet, block_merges};

    fn r(a: &str) -> RangeRef {
        RangeRef::parse(a).unwrap()
    }

    #[test]
    fn block_merges_drop_overlaps_and_cover_like_a_scan() {
        let mut sh = Sheet::new("S");
        sh.merges = vec![r("B2:C3"), r("E1:F8"), r("B2:B5"), r("A10:D10"), r("H3:H4"), r("Z1:Z2"), r("C3:D4"), r("A1:A1048576")];
        let block = r("B1:H12");
        let merges = block_merges(&sh, block);
        // B2:B5 and C3:D4 overlap B2:C3, which comes first; Z1:Z2 is outside the block.
        assert_eq!(merges, vec![r("E1:F8"), r("B2:C3"), r("H3:H4"), r("A10:D10")]);
        let mut covered = Covered::new(&merges, block);
        for c in block.iter() {
            assert_eq!(covered.covers(c), merges.iter().any(|m| m.contains(c)), "{}", c.a1());
        }
        // Cells asked sparsely, still in order.
        let mut covered = Covered::new(&merges, block);
        for (a, want) in [("C1", false), ("F5", true), ("G5", false), ("D10", true), ("H12", false)] {
            assert_eq!(covered.covers(CellRef::parse(a).unwrap()), want, "{a}");
        }
    }

    #[test]
    fn many_stacked_merges_are_swept_once() {
        // 50,000 merges over the same cells: one is kept, and the block is checked against it
        // without comparing every cell with every merge.
        let mut sh = Sheet::new("S");
        sh.merges = (0..50_000u32).map(|i| RangeRef::new(CellRef::new(0, 0), CellRef::new(199, 1 + i % 50))).collect();
        let block = r("A1:AZ200");
        let merges = block_merges(&sh, block);
        assert_eq!(merges, vec![r("A1:B200")]);
        let mut covered = Covered::new(&merges, block);
        assert_eq!(block.iter().filter(|c| covered.covers(*c)).count(), 400);
    }
}
