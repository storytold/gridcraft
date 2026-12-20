use super::layout::{DENSE_BLOCK, SheetLayout};
use super::objects::{PicCache, draw_cell_picture};
use super::text::{TextPlacement, draw_text};
use super::{
    BorderLine, BorderStyle, Borders, CellRef, Color, Font, Page, PatternType, Point, RangeRef, Rect, Rgb, Sheet, Style, StyleId, Underline, Value,
    Workbook, split_sheet,
};
use gridcraft_chart::LinearTextGradient;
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
        gridcraft_pdf::text_width(if bold { Font::HelveticaBold } else { Font::Helvetica }, size, text)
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

/// Draws chart primitives onto a page.
pub(super) fn draw_prims(pg: &mut Page, prims: &[gridcraft_chart::Prim], xf: Xf) {
    use gridcraft_chart::{HAlign as H, Prim, VAlign as V};
    let k = xf.k;
    // Tiles of one picture share their encoded bytes: decode each payload once per call, as the
    // chart crate's rasteriser does. The cache is bounded by its total RGBA bytes (see
    // PictureCache), so distinct full-resolution fills cannot exhaust memory before the print
    // pipeline's own size limits apply.
    let mut pictures = PictureCache::default();
    let mut clip_note = false;
    for p in prims {
        match p {
            Prim::Rect { x, y, w, h, fill, stroke, .. } => {
                let (px, py) = xf.p(*x, *y);
                if let Some(f) = fill {
                    pg.fill_rect(px, py, w * k, h * k, blend(*f));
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
                pg.polygon(&xf.pts(pts), Some(blend(*fill)), stroke.map(|(c, w)| (blend(c), (w * k).max(0.1))));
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
                pg.polygon(&xf.pts(&pts), Some(blend(*fill)), stroke.map(|(c, w)| (blend(c), (w * k).max(0.1))));
            }
            Prim::Circle { cx, cy, r, fill, stroke } => {
                let (px, py) = xf.p(*cx, *cy);
                pg.circle(px, py, r * k, fill.map(blend), stroke.map(|(c, w)| (blend(c), (w * k).max(0.1))));
            }
            Prim::Image { x, y, w, h, data, mime, alpha, source, clip } => {
                // The PDF backend clips rectangles only, so a polygon mask is baked into the
                // picture's alpha plane at print resolution; note it once per chart.
                if clip.as_ref().is_some_and(|c| c.len() >= 3) && !clip_note {
                    log::info!(
                        "chart picture clipped to a polygon is rasterised at print resolution with its mask: the PDF backend has no polygon clip"
                    );
                    clip_note = true;
                }
                draw_chart_picture(pg, xf, (*x, *y, *w, *h), data, mime, *alpha, *source, clip.as_deref(), &mut pictures);
            }
            Prim::Text { x, y, text, size, color, fill, bold, format, align, valign, rotation, .. } => {
                let font = Font::styled(Font::family_for(format.name.as_deref().unwrap_or("Helvetica")), *bold, format.italic.unwrap_or(false));
                let chart_size = *size;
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
                // A gradient is laid over the text's own unrotated box, then rotated with the run
                // and mapped to the page; the PDF writer fills the glyphs through a shading pattern.
                let box_w = w / k;
                let [bx, by, bw, bh] = gridcraft_chart::glyph_fill_box(*x, *y, box_w, chart_size, *align, *valign);
                if let Some(local) = fill.gradient().and_then(|gradient| LinearTextGradient::new(gradient, bw, bh)) {
                    let place = |p: [f32; 2]| {
                        let p = gridcraft_chart::rotate_text_point([p[0] + bx, p[1] + by], [*x, *y], *rotation);
                        let (px, py) = xf.p(p[0], p[1]);
                        Point::new(px, py)
                    };
                    let stops: Vec<gridcraft_pdf::GradientStop> = local
                        .stops()
                        .iter()
                        .map(|stop| gridcraft_pdf::GradientStop {
                            offset: stop.pos as f32 / 1000.0,
                            color: blend(LinearTextGradient::stop_color(stop)),
                        })
                        .collect();
                    let origin = Point::new(ax + dx * cs - dy * sn, ay + dx * sn + dy * cs);
                    if pg.text_rotated_gradient(origin, size, font, text, *rotation, place(local.start()), place(local.end()), &stops) {
                        continue;
                    }
                }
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
        Ok(image) => Some(image.to_rgba8()),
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
    // Snap an edge that is within a pixel of an integer: float noise such as 15.0000009 must not
    // make `ceil` keep an extra column and compress the whole picture.
    let snap = |v: f32| {
        let rounded = v.round();
        if (v - rounded).abs() < 1e-3 { rounded } else { v }
    };
    // A page-edge slice cuts through pixels: sample the exact fractional interval so the visible
    // part keeps its scale instead of stretching the rounded crop.
    let exact = [snap(l * sw as f32), snap(t * sh as f32), snap(r * sw as f32), snap(b * sh as f32)];
    let x0 = (exact[0] as u32).min(sw - 1);
    let x1 = (exact[2].ceil() as u32).clamp(x0 + 1, sw);
    let y0 = (exact[1] as u32).min(sh - 1);
    let y1 = (exact[3].ceil() as u32).clamp(y0 + 1, sh);
    let integral = |v: f32| (v - v.round()).abs() < 1e-4;
    let fractional = !(integral(exact[0]) && integral(exact[1]) && integral(exact[2]) && integral(exact[3]));
    let mut out = if fractional {
        let mut out = image::RgbaImage::new(tw, th);
        for (col, row, pixel) in out.enumerate_pixels_mut() {
            let sx = exact[0] + (col as f32 + 0.5) * (exact[2] - exact[0]) / tw as f32;
            let sy = exact[1] + (row as f32 + 0.5) * (exact[3] - exact[1]) / th as f32;
            *pixel = bilinear(image, sx, sy, exact);
        }
        out
    } else {
        let cropped = image::imageops::crop_imm(image, x0, y0, x1 - x0, y1 - y0);
        image::imageops::resize(&*cropped, tw, th, image::imageops::FilterType::Triangle)
    };
    if alpha < 1.0 {
        for pixel in out.pixels_mut() {
            pixel[3] = (f32::from(pixel[3]) * alpha).round() as u8;
        }
    }
    Some((out.into_raw(), tw, th))
}

/// Bilinear sample of `image` inside the crop `bounds` (`[left, top, right, bottom]` in texel
/// coordinates). Samples are premultiplied, so transparent neighbours do not darken an edge, and
/// the taps never reach outside the crop.
fn bilinear(image: &image::RgbaImage, x: f32, y: f32, bounds: [f32; 4]) -> image::Rgba<u8> {
    let (w, h) = image.dimensions();
    let lo_x = (bounds[0].floor() as u32).min(w - 1);
    let hi_x = ((bounds[2].ceil() as u32).clamp(lo_x + 1, w)) - 1;
    let lo_y = (bounds[1].floor() as u32).min(h - 1);
    let hi_y = ((bounds[3].ceil() as u32).clamp(lo_y + 1, h)) - 1;
    // Continuous edge coordinates address texel centres at `i + 0.5`.
    let x = (x - 0.5).clamp(lo_x as f32, hi_x as f32);
    let y = (y - 0.5).clamp(lo_y as f32, hi_y as f32);
    let (fx0, fy0) = (x.floor() as u32, y.floor() as u32);
    let (fx1, fy1) = ((fx0 + 1).min(hi_x), (fy0 + 1).min(hi_y));
    let (tx, ty) = (x - fx0 as f32, y - fy0 as f32);
    let premul = |xx: u32, yy: u32| {
        let p = image.get_pixel(xx, yy).0;
        let a = f32::from(p[3]);
        [f32::from(p[0]) * a, f32::from(p[1]) * a, f32::from(p[2]) * a, a]
    };
    let mut acc = [0.0f32; 4];
    for (xx, wx) in [(fx0, 1.0 - tx), (fx1, tx)] {
        for (yy, wy) in [(fy0, 1.0 - ty), (fy1, ty)] {
            let p = premul(xx, yy);
            for (slot, value) in acc.iter_mut().zip(p) {
                *slot += value * wx * wy;
            }
        }
    }
    let alpha = acc[3].round().clamp(0.0, 255.0) as u8;
    if alpha == 0 {
        return image::Rgba([0, 0, 0, 0]);
    }
    let channel = |i: usize| (acc[i] / acc[3]).round().clamp(0.0, 255.0) as u8;
    image::Rgba([channel(0), channel(1), channel(2), alpha])
}

#[cfg(test)]
mod picture_pixels_tests {
    use super::picture_pixels;
    use image::{Rgba, RgbaImage};

    #[test]
    fn a_near_integral_crop_keeps_the_expected_column_count() {
        let mut img = RgbaImage::new(100, 1);
        for x in 0..100 {
            img.put_pixel(x, 0, Rgba([x as u8, 0, 0, 255]));
        }
        let (raw, w, h) = picture_pixels(&img, Some([0.0, 0.0, 0.15, 1.0]), 15, 1, 1.0).unwrap();
        assert_eq!((w, h), (15, 1));
        // A snapped right edge keeps columns 0..15, not 0..16: the last red value is 14.
        assert_eq!(raw[14 * 4], 14);
    }

    #[test]
    fn a_fractional_crop_is_filtered() {
        let mut img = RgbaImage::new(200, 1);
        for x in 0..200 {
            let v = if x % 2 == 0 { 0 } else { 255 };
            img.put_pixel(x, 0, Rgba([v, v, v, 255]));
        }
        let (raw, w, _) = picture_pixels(&img, Some([0.0, 0.0, 0.9975, 1.0]), 100, 1, 1.0).unwrap();
        assert_eq!(w, 100);
        // Filtering keeps mid-grey samples instead of point-sampling away every white column.
        assert!(raw.iter().step_by(4).any(|&v| (60..=195).contains(&v)), "all samples are black or white");
    }
}

/// Decoded chart pictures for one `draw_prims` call, keyed by payload identity, with their total
/// RGBA bytes accounted: a handful of distinct full-resolution fills (each individually within
/// the decoder limits) must not accumulate to gigabytes while each printed box stays small.
/// Tiles that share one payload share one entry, so reuse survives eviction of the rest.
#[derive(Default)]
struct PictureCache {
    map: HashMap<(usize, usize, Option<image::ImageFormat>), Option<image::RgbaImage>>,
    bytes: usize,
}

/// Aggregate budget for one chart's decoded fills: large, but far below what twenty distinct
/// 8000×8000 RGBA images would retain without a bound.
const MAX_CACHED_PICTURE_BYTES: usize = 256 * 1024 * 1024;

impl PictureCache {
    /// The decoded payload for `data`, decoding and inserting it on first use. When a new decode
    /// would push the cache past [`MAX_CACHED_PICTURE_BYTES`] the earlier entries are dropped
    /// first, so the cache holds at most the budget plus the one image being admitted.
    fn get_or_decode(&mut self, data: &std::sync::Arc<Vec<u8>>, mime: &str, format: Option<image::ImageFormat>) -> Option<&image::RgbaImage> {
        let key = (std::sync::Arc::as_ptr(data) as usize, data.len(), format);
        if !self.map.contains_key(&key) {
            let decoded = decode_chart_picture(data, mime, format);
            let added = decoded.as_ref().map_or(0, |image| image.width() as usize * image.height() as usize * 4);
            if self.bytes + added > MAX_CACHED_PICTURE_BYTES {
                self.map.clear();
                self.bytes = 0;
            }
            self.bytes += added;
            self.map.insert(key, decoded);
        }
        self.map.get(&key).and_then(|decoded| decoded.as_ref())
    }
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
    // A chart can straddle the page edge: rasterise only the visible intersection at the same
    // 150 dpi scale, so no pixels outside the page are embedded and the image keeps its scale.
    let vx0 = px.max(0.0);
    let vy0 = py.max(0.0);
    let vx1 = (px + dw).min(pg.width());
    let vy1 = (py + dh).min(pg.height());
    if !(vx1 > vx0 && vy1 > vy0) {
        return;
    }
    let (vw, vh) = (vx1 - vx0, vy1 - vy0);
    let source = visible_source(source, ((vx0 - px) / dw, (vy0 - py) / dh, (vx1 - px) / dw, (vy1 - py) / dh));
    // About 150 dpi is plenty for print, as for inserted pictures.
    let tw = ((vw / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32;
    let th = ((vh / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32;
    let format = image::ImageFormat::from_mime_type(mime);
    let Some(image) = cache.get_or_decode(data, mime, format) else { return };
    let Some((mut rgba, pw, ph)) = picture_pixels(image, Some(source), tw, th, alpha) else { return };
    // The pixels cover only the visible slice, so the mask maps them across that slice's chart
    // coordinates, not the full picture box.
    let visible_chart = ((vx0 - xf.ox) / xf.k, (vy0 - xf.oy) / xf.k, vw / xf.k, vh / xf.k);
    if let Some(poly) = clip.filter(|c| c.len() >= 3 && c.iter().all(|p| p[0].is_finite() && p[1].is_finite())) {
        mask_picture_to_polygon(&mut rgba, pw, ph, visible_chart, poly);
    }
    pg.image_rgba(Rect::new(vx0, vy0, vw, vh), &rgba, [pw, ph]);
}

/// The crop (`[left, top, right, bottom]`, percent) covering the destination fractions
/// `(u0, v0, u1, v1)` of a picture's box.
fn visible_source(source: Option<[f32; 4]>, (u0, v0, u1, v1): (f32, f32, f32, f32)) -> [f32; 4] {
    // `Prim::Image.source` is fractional (0–1), like `picture_pixels` expects.
    let [l, t, r, b] = source.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let x = |f: f32| l + (r - l) * f.clamp(0.0, 1.0);
    let y = |f: f32| t + (b - t) * f.clamp(0.0, 1.0);
    [x(u0), y(v0), x(u1), y(v1)]
}

#[cfg(test)]
mod visible_source_tests {
    use super::visible_source;

    #[test]
    fn the_visible_fraction_maps_into_the_pictures_crop() {
        assert_eq!(visible_source(None, (0.0, 0.0, 1.0, 1.0)), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(visible_source(None, (0.0, 0.0, 0.5, 1.0)), [0.0, 0.0, 0.5, 1.0]);
        let cropped = visible_source(Some([0.1, 0.2, 0.9, 0.8]), (0.5, 0.0, 1.0, 1.0));
        for (got, want) in cropped.into_iter().zip([0.5, 0.2, 0.9, 0.8]) {
            assert!((got - want).abs() < 1e-5, "{cropped:?}");
        }
    }
}

/// Zeroes the alpha of every pixel of a `pw`×`ph` picture whose centre, mapped back onto the
/// `x`/`y`/`w`/`h` chart box, falls outside the even-odd `clip` polygon in chart coordinates.
/// Pixels only ever lose opacity, so the picture can be embedded with a soft mask.
fn mask_picture_to_polygon(rgba: &mut [u8], pw: u32, ph: u32, (x, y, w, h): (f32, f32, f32, f32), clip: &[[f32; 2]]) {
    let (pw, ph) = (pw as usize, ph as usize);
    if pw == 0 || ph == 0 || rgba.len() < pw * ph * 4 || !(w > 0.0 && h > 0.0) {
        return;
    }
    // One scanline at a time, as the chart crate's rasteriser: the crossings of the polygon edges
    // are sorted once per row, then each pixel only asks whether an odd number lie to its left.
    let mut spans: Vec<f32> = Vec::with_capacity(clip.len());
    for row in 0..ph {
        let scan_y = y + (row as f32 + 0.5) / ph as f32 * h;
        spans.clear();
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
        let base = row * pw * 4;
        let mut crossings = 0;
        for col in 0..pw {
            let scan_x = x + (col as f32 + 0.5) / pw as f32 * w;
            while crossings < spans.len() && spans[crossings] <= scan_x {
                crossings += 1;
            }
            if crossings % 2 == 0 {
                rgba[base + col * 4 + 3] = 0;
            }
        }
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
        gridcraft_chart::Prim::Image { x: 10.0, y: 20.0, w: 50.0, h: 50.0, data, mime: mime.into(), alpha, source, clip: None }
    }

    fn image_prim(mime: &str, alpha: f32, source: Option<[f32; 4]>) -> gridcraft_chart::Prim {
        image_prim_bytes(red_png(), mime, alpha, source)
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
            clip: Some(vec![[10.0, 20.0], [60.0, 20.0], [10.0, 70.0]]),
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
            clip: Some(vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]]),
        };
        let text = String::from_utf8_lossy(&render(&[covered])).into_owned();
        assert_eq!(text.matches("/Subtype /Image").count(), 1, "no pixel loses opacity: {text}");
        assert!(!text.contains("/SMask"), "{text}");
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
