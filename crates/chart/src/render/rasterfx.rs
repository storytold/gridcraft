//! Raster effect layers: a true separable-Gaussian blur for shape effects.
//!
//! DrawingML effects are filters, not stackable primitives. The primitive list has no filter
//! stage, so an effect that needs a blur is rasterised here into a single RGBA image primitive:
//!
//! - the shape's coverage is scan-converted with the crate's anti-aliased rasteriser,
//! - the coverage mask is blurred with a separable Gaussian (radius → σ = radius / 2, so the
//!   requested radius is two standard deviations),
//! - the result is tinted and encoded as a PNG attached to a [`Prim::Image`].
//!
//! Every painter already draws images (screen, PDF and SVG), so a blurred effect looks the same
//! in all three, unlike the old multi-layer primitive fan. Rasterisation is bounded
//! ([`MAX_SIDE`], [`MAX_PIXELS`]) and its convolution work is charged against one drawing's
//! [`Budget`]; past either bound the caller keeps its cheaper vector or crisp-fill path.
//!
//! The shadow/glow/soft-edge/reflection geometry lives in `effects`; this module only owns the
//! raster and blur primitives.

use std::io::Cursor;
use std::sync::Arc;

use super::{Prim, Rgba};

/// Largest raster side (pixels/points) an effect layer may allocate.
pub(super) const MAX_SIDE: usize = 4096;
/// Largest raster area an effect layer may allocate; past it the vector fallback is used.
pub(super) const MAX_PIXELS: usize = 8 * 1024 * 1024;
/// Most convolution work (pixel-kernel operations) one chart drawing may spend across all
/// rasterised shape effects. Past it the caller keeps its vector approximation or crisp fill, so
/// a workbook-chosen blur radius cannot stall a drawing inside the size limits.
pub(super) const MAX_DRAWING_WORK: u64 = 64_000_000;

/// Convolution work left for the current chart drawing, shared by every effect in one render.
#[derive(Debug, Clone)]
pub(super) struct Budget {
    remaining: u64,
}

impl Default for Budget {
    fn default() -> Self {
        Self { remaining: MAX_DRAWING_WORK }
    }
}

impl Budget {
    /// Charges `work` when the drawing can still afford it; returns `false` and charges nothing
    /// when the remaining allowance is smaller.
    pub(super) fn spend(&mut self, work: u64) -> bool {
        if work <= self.remaining {
            self.remaining -= work;
            true
        } else {
            false
        }
    }

    /// The convolution work still available to the drawing.
    #[cfg(test)]
    pub(super) fn remaining(&self) -> u64 {
        self.remaining
    }
}

/// Gaussian standard deviation per DrawingML blur radius. DrawingML's `rad` is the blur's
/// extent, conventionally two standard deviations.
const SIGMA_PER_RADIUS: f32 = 0.5;

/// A blurred coverage mask in chart coordinates. `alpha` is straight 0–1 coverage.
#[derive(Clone, Debug)]
pub(super) struct Mask {
    pub x: f32,
    pub y: f32,
    pub w: usize,
    pub h: usize,
    pub alpha: Vec<f32>,
    /// Bottom of the shape's own bounds in chart coordinates; blur padding can extend `y + h`
    /// beyond it, so reflections are positioned from this instead.
    pub shape_bottom: f32,
}

impl Mask {
    pub(super) fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0 || self.alpha.iter().all(|a| *a <= 0.0)
    }

    /// The mask's coverage at a pixel, clamped to the edge.
    fn at(&self, x: i64, y: i64) -> f32 {
        let xi = x.clamp(0, self.w as i64 - 1) as usize;
        let yi = y.clamp(0, self.h as i64 - 1) as usize;
        self.alpha[yi * self.w + xi]
    }

    /// A separable Gaussian blur of the coverage. `radius` is in chart points.
    pub(super) fn blurred(&self, radius: f32) -> Mask {
        let sigma = (radius * SIGMA_PER_RADIUS).max(0.0);
        if sigma <= 0.05 {
            return self.clone();
        }
        let kernel = gaussian_kernel(sigma);
        let reach = kernel.len() / 2;
        let (w, h) = (self.w, self.h);
        let mut tmp = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut sum = 0.0;
                for (k, weight) in kernel.iter().enumerate() {
                    let sx = x as i64 + k as i64 - reach as i64;
                    sum += weight * self.at(sx, y as i64);
                }
                tmp[y * w + x] = sum;
            }
        }
        let mut out = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut sum = 0.0;
                for (k, weight) in kernel.iter().enumerate() {
                    let sy = y as i64 + k as i64 - reach as i64;
                    sum += weight * tmp[sy.clamp(0, h as i64 - 1) as usize * w + x];
                }
                out[y * w + x] = sum;
            }
        }
        Mask { x: self.x, y: self.y, w, h, alpha: out, shape_bottom: self.shape_bottom }
    }

    /// The mask translated by `(dx, dy)` points while its samples stay in place: the image's
    /// origin moves, not the alpha grid (an outer shadow must be displaced exactly once).
    pub(super) fn moved(&self, dx: f32, dy: f32) -> Mask {
        Mask { x: self.x + dx, y: self.y + dy, w: self.w, h: self.h, alpha: self.alpha.clone(), shape_bottom: self.shape_bottom + dy }
    }

    /// A sharp inner ring: the covered pixels within `thickness` chart points of the mask's
    /// boundary. At the raster's one-pixel-per-point scale, the distance to the nearest pixel
    /// that is not fully covered (or to the mask edge) is measured across every intervening
    /// pixel, so a narrow uncovered notch cannot hide a boundary from the ring. Used when a
    /// self-crossing outline (an area series crossing its baseline) cannot be inset as one
    /// simple polygon.
    pub(super) fn inner_ring(&self, thickness: f32) -> Mask {
        let (w, h) = (self.w, self.h);
        // Distance to the nearest pixel that is not fully covered, or to the area outside the
        // mask; two chamfer passes (one axis step, one diagonal) give a bounded erosion.
        let mut dist = vec![f32::INFINITY; w * h];
        for row in 0..h {
            for col in 0..w {
                if self.alpha[row * w + col] < 1.0 {
                    dist[row * w + col] = 0.0;
                } else if col == 0 || row == 0 || col + 1 == w || row + 1 == h {
                    // The out-of-mask margin is uncovered, one step from a border pixel.
                    dist[row * w + col] = 1.0;
                }
            }
        }
        let diagonal_step = std::f32::consts::SQRT_2;
        for row in 0..h {
            for col in 0..w {
                let i = row * w + col;
                let mut d = dist[i];
                if col > 0 {
                    d = d.min(dist[i - 1] + 1.0);
                }
                if row > 0 {
                    d = d.min(dist[i - w] + 1.0);
                    if col > 0 {
                        d = d.min(dist[i - w - 1] + diagonal_step);
                    }
                    if col + 1 < w {
                        d = d.min(dist[i - w + 1] + diagonal_step);
                    }
                }
                dist[i] = d;
            }
        }
        for row in (0..h).rev() {
            for col in (0..w).rev() {
                let i = row * w + col;
                let mut d = dist[i];
                if col + 1 < w {
                    d = d.min(dist[i + 1] + 1.0);
                }
                if row + 1 < h {
                    d = d.min(dist[i + w] + 1.0);
                    if col > 0 {
                        d = d.min(dist[i + w - 1] + diagonal_step);
                    }
                    if col + 1 < w {
                        d = d.min(dist[i + w + 1] + diagonal_step);
                    }
                }
                dist[i] = d;
            }
        }
        let thickness = thickness.max(1.0);
        let mut alpha = vec![0.0f32; w * h];
        for i in 0..w * h {
            let cov = self.alpha[i];
            if cov <= 0.0 {
                continue;
            }
            // A covered pixel stays on the ring while its distance is within `thickness`, fading
            // over the last partial pixel so a fractional thickness keeps a soft outer edge.
            alpha[i] = cov * (thickness + 1.0 - dist[i]).clamp(0.0, 1.0);
        }
        Mask { x: self.x, y: self.y, w, h, alpha, shape_bottom: self.shape_bottom }
    }

    /// The mask surrounded by `pad` transparent points on every side, or `None` past the raster
    /// limits.
    pub(super) fn padded(&self, pad: f32) -> Option<Mask> {
        let border = pad.max(0.0).ceil() as usize;
        let w = self.w.checked_add(border.checked_mul(2)?)?;
        let h = self.h.checked_add(border.checked_mul(2)?)?;
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || w.checked_mul(h).is_some_and(|pixels| pixels > MAX_PIXELS) {
            return None;
        }
        let mut alpha = vec![0.0f32; w * h];
        for row in 0..self.h {
            alpha[(row + border) * w + border..(row + border) * w + border + self.w].copy_from_slice(&self.alpha[row * self.w..(row + 1) * self.w]);
        }
        Some(Mask { x: self.x - border as f32, y: self.y - border as f32, w, h, alpha, shape_bottom: self.shape_bottom })
    }

    /// The mask translated by `(dx, dy)` points, with the origin expanded so no coverage is
    /// clipped. Sub-pixel offsets round to the nearest pixel (chart units are pixels).
    pub(super) fn shifted(&self, dx: f32, dy: f32) -> Mask {
        let (ix, iy) = (dx.round() as i64, dy.round() as i64);
        if ix == 0 && iy == 0 {
            return self.clone();
        }
        let (w, h) = (self.w, self.h);
        let x = self.x + ix as f32;
        let y = self.y + iy as f32;
        let mut alpha = vec![0.0f32; w * h];
        for row in 0..h {
            for col in 0..w {
                // Source coordinate for this destination pixel after the translation.
                let sx = col as i64 - ix;
                let sy = row as i64 - iy;
                if (0..w as i64).contains(&sx) && (0..h as i64).contains(&sy) {
                    alpha[row * w + col] = self.alpha[sy as usize * w + sx as usize];
                }
            }
        }
        Mask { x, y, w, h, alpha, shape_bottom: self.shape_bottom + dy }
    }

    /// The product of two aligned masks, used for a feathered soft edge.
    pub(super) fn multiply(&self, other: &Mask) -> Mask {
        let (w, h) = (self.w.min(other.w), self.h.min(other.h));
        let mut alpha = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                alpha.push(self.alpha[y * self.w + x] * other.alpha[y * other.w + x]);
            }
        }
        Mask { x: self.x, y: self.y, w, h, alpha, shape_bottom: self.shape_bottom }
    }

    /// An inner shadow: the shape's coverage minus a shifted, blurred copy of it (clamped at
    /// zero), so the shadow hugs the edges and the interior stays clear.
    pub(super) fn inner_shadow(&self, dx: f32, dy: f32, radius: f32) -> Mask {
        let shifted = self.shifted(dx, dy).blurred(radius);
        let (w, h) = (self.w.min(shifted.w), self.h.min(shifted.h));
        let mut alpha = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let cov = self.alpha[y * self.w + x];
                let shadow = shifted.alpha[y * shifted.w + x];
                alpha.push((cov * (1.0 - shadow)).clamp(0.0, 1.0));
            }
        }
        Mask { x: self.x, y: self.y, w, h, alpha, shape_bottom: self.shape_bottom }
    }

    /// The mask mirrored below its bottom edge, narrowed to `size` (0–1 of the height) and fading
    /// from `start` to `end` alpha between `start_pos` and `end_pos` (0–1 of the reflection
    /// height). The mask is the shape's own coverage, so distance, height and fade are measured
    /// from the shape rather than any blur padding around it.
    pub(super) fn reflected(&self, size: f32, start: f32, end: f32, start_pos: f32, end_pos: f32, distance: f32) -> Mask {
        let size = size.clamp(0.0, 1.0);
        let h = (self.h as f32 * size).round() as usize;
        if h == 0 {
            return Mask { x: self.x, y: self.y, w: 0, h: 0, alpha: Vec::new(), shape_bottom: self.shape_bottom };
        }
        let mut alpha = vec![0.0f32; self.w * h];
        for row in 0..h {
            let t = (row as f32 + 0.5) / h as f32;
            let fade = super::effects::reflection_fade(t, start, end, start_pos, end_pos);
            // Mirror the whole shape into `size × height` rows: destination row 0 samples the
            // bottom row, the last destination row samples the top row.
            let last = (h - 1) as f32;
            let src_y = if last <= 0.0 { self.h as f32 - 1.0 } else { (self.h as f32 - 1.0) * (1.0 - row as f32 / last) };
            let sy = src_y.round() as i64;
            if !(0..self.h as i64).contains(&sy) {
                continue;
            }
            for col in 0..self.w {
                alpha[row * self.w + col] = self.alpha[sy as usize * self.w + col] * fade;
            }
        }
        let y = self.shape_bottom + distance;
        Mask { x: self.x, y, w: self.w, h, alpha, shape_bottom: y + h as f32 }
    }

    /// Encodes the coverage as a tinted RGBA image primitive.
    pub(super) fn image(&self, color: Rgba, opacity: f32, fallback: Option<Rgba>) -> Option<Prim> {
        if self.is_empty() || opacity <= 0.0 || !opacity.is_finite() {
            return None;
        }
        let mut rgba = Vec::with_capacity(self.w * self.h * 4);
        for cov in &self.alpha {
            let a = (cov.clamp(0.0, 1.0) * opacity * color[3] as f32 / 255.0 * 255.0).round().clamp(0.0, 255.0) as u8;
            rgba.extend_from_slice(&[color[0], color[1], color[2], a]);
        }
        let img = image::RgbaImage::from_raw(self.w as u32, self.h as u32, rgba)?;
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img).write_to(&mut bytes, image::ImageFormat::Png).ok()?;
        let data = bytes.into_inner();
        if data.is_empty() {
            return None;
        }
        Some(Prim::Image {
            x: self.x,
            y: self.y,
            w: self.w as f32,
            h: self.h as f32,
            data: Arc::new(data),
            mime: "image/png".into(),
            alpha: 1.0,
            source: None,
            clip: None,
            fallback,
            fallback_clip: None,
            decorative: fallback.is_none(),
        })
    }
}

/// A normalized Gaussian kernel with `sigma` (odd length, at least 3). Also the source for the
/// vector fallbacks in `effects`, so both paths share one Gaussian definition.
pub(super) fn gaussian_kernel(sigma: f32) -> Vec<f32> {
    let reach = (sigma * 3.0).ceil().clamp(1.0, 512.0) as usize;
    let mut kernel: Vec<f32> = (0..=reach * 2)
        .map(|i| {
            let x = i as f32 - reach as f32;
            (-(x * x) / (2.0 * sigma * sigma)).exp()
        })
        .collect();
    let sum: f32 = kernel.iter().sum();
    if sum > 0.0 {
        for k in &mut kernel {
            *k /= sum;
        }
    }
    kernel
}

/// Rasterises the shape's coverage into a mask with `pad` points of empty margin on every side.
///
/// The shape is scan-converted at one pixel per chart point by the crate's rasteriser; the
/// returned origin is the mask's top-left chart coordinate.
pub(super) fn coverage(points: &[[f32; 2]], pad: f32) -> Option<Mask> {
    if points.len() < 3 || !points.iter().all(|p| p[0].is_finite() && p[1].is_finite()) {
        return None;
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for p in points {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    let pad = pad.max(0.0);
    let x0 = (min_x - pad).floor();
    let y0 = (min_y - pad).floor();
    let w = ((max_x + pad).ceil() - x0 + 1.0).max(0.0) as usize;
    let h = ((max_y + pad).ceil() - y0 + 1.0).max(0.0) as usize;
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || w.saturating_mul(h) > MAX_PIXELS {
        return None;
    }
    // The scanner charges four sub-scanline edge tests plus the row width per row, so the cheap
    // height × vertex precheck can still let a dense, tall outline reach the work cap mid-scan.
    // Require the checked completeness flag as well: a scan stopped at the cap is refused whole,
    // so the caller keeps the vector fallback or crisp fill instead of a partial mask.
    if (h as u64).saturating_mul(points.len() as u64) > crate::raster::MAX_SCAN_WORK {
        return None;
    }
    let local: Vec<[f32; 2]> = points.iter().map(|p| [p[0] - x0, p[1] - y0]).collect();
    let prim = Prim::Polygon { pts: local, fill: [255, 255, 255, 255], stroke: None };
    let (buf, complete) = crate::rasterize_checked(std::slice::from_ref(&prim), w as u32, h as u32, [0, 0, 0, 0]);
    if !complete || buf.len() != w * h * 4 {
        return None;
    }
    let alpha = buf.chunks(4).map(|px| px[3] as f32 / 255.0).collect();
    Some(Mask { x: x0, y: y0, w, h, alpha, shape_bottom: max_y })
}

/// The mask dimensions [`coverage`] would allocate for `points` padded by `pad`, or `None` when
/// the geometry is outside the raster limits.
fn mask_dims(points: &[[f32; 2]], pad: f32) -> Option<(usize, usize)> {
    if points.len() < 3 || !points.iter().all(|p| p[0].is_finite() && p[1].is_finite()) {
        return None;
    }
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for p in points {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    let pad = pad.max(0.0);
    let w = ((max_x + pad).ceil() - (min_x - pad).floor() + 1.0).max(0.0);
    let h = ((max_y + pad).ceil() - (min_y - pad).floor() + 1.0).max(0.0);
    if w <= 0.0 || h <= 0.0 || w > MAX_SIDE as f32 || h > MAX_SIDE as f32 || w * h > MAX_PIXELS as f32 {
        return None;
    }
    Some((w as usize, h as usize))
}

/// Estimated work (pixel-kernel operations plus geometry-dependent scan work) to rasterise
/// `points` padded by `pad` and blur the mask by `radius`: the coverage scan (including the
/// scanner's sub-scanline active-edge tests per row and row width), both Gaussian passes and the
/// tint/encode pass. `None` when the geometry is outside the raster limits.
pub(super) fn blur_cost(points: &[[f32; 2]], pad: f32, radius: f32) -> Option<u64> {
    let (w, h) = mask_dims(points, pad)?;
    let pixels = (w as u64).saturating_mul(h as u64);
    let sigma = if radius.is_finite() { (radius * SIGMA_PER_RADIUS).max(0.0) } else { 0.0 };
    let reach = if sigma <= 0.05 { 0 } else { (sigma * 3.0).ceil().clamp(1.0, 512.0) as u64 };
    let kernel = reach.saturating_mul(2).saturating_add(1);
    // The scanner charges SUB edge tests per active edge per row plus the row width, so a dense
    // tall outline costs far more than its pixel count; charge that bound to the drawing-wide
    // allowance so repeated masks cannot each start a fresh scan allowance.
    let scan = (h as u64).saturating_mul(points.len() as u64).saturating_mul(crate::raster::SUB as u64).saturating_add(pixels);
    Some(pixels.saturating_mul(2).saturating_add(pixels.saturating_mul(kernel).saturating_mul(2)).saturating_add(scan))
}

/// Charges `budget` for the convolution work of `points` padded by `pad` and blurred by `radius`;
/// `false` when the geometry is outside the raster limits or the allowance is exhausted.
pub(super) fn try_spend(points: &[[f32; 2]], pad: f32, radius: f32, budget: &mut Budget) -> bool {
    blur_cost(points, pad, radius).is_some_and(|work| budget.spend(work))
}

/// Charges `budget` for two Gaussian blurs of the same padded mask (a composed blur and soft
/// edge), so the allowance covers both convolutions before either runs; `false` when the geometry
/// is outside the raster limits or the allowance is exhausted.
pub(super) fn try_spend_pair(points: &[[f32; 2]], pad: f32, first: f32, second: f32, budget: &mut Budget) -> bool {
    let Some(a) = blur_cost(points, pad, first) else { return false };
    let Some(b) = blur_cost(points, pad, second) else { return false };
    budget.spend(a.saturating_add(b))
}

/// A sharp inner ring for an outline that no single polygon inset can represent. `None` when the
/// raster limits or the drawing work allowance are exceeded, so the caller keeps the crisp fill.
pub(super) fn sharp_inner_ring(points: &[[f32; 2]], thickness: f32, budget: &mut Budget) -> Option<Mask> {
    if thickness <= 0.0 || !thickness.is_finite() || !try_spend(points, 0.0, 0.0, budget) {
        return None;
    }
    let mask = coverage(points, 0.0)?;
    let pixels = (mask.w as u64).saturating_mul(mask.h as u64);
    if !budget.spend(pixels.saturating_mul(8)) {
        return None;
    }
    Some(mask.inner_ring(thickness))
}

/// The blurred fill of a shape, for `a:blur`. `None` when the blur radius is zero or the raster
/// limits or drawing work allowance are exceeded (the caller then keeps the crisp shape).
pub(super) fn blurred_shape(shape: &super::effects::Shape<'_>, fill: Rgba, radius: f32, budget: &mut Budget) -> Option<Prim> {
    if radius <= 0.0 || !radius.is_finite() {
        return None;
    }
    let points = super::effects::shape_outline(shape);
    let pad = radius * 2.0;
    if !try_spend(&points, pad, radius, budget) {
        return None;
    }
    let mask = coverage(&points, pad)?.blurred(radius);
    mask.image(fill, 1.0, Some(fill))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn impulse(size: usize, at: usize) -> Mask {
        let mut alpha = vec![0.0; size * size];
        alpha[at * size + at] = 1.0;
        Mask { x: 0.0, y: 0.0, w: size, h: size, alpha, shape_bottom: size as f32 }
    }

    #[test]
    fn a_dense_tall_outline_that_stops_mid_scan_is_refused_by_checked_coverage() {
        // Height × vertex count (4096 × 48,000 ≈ 197M) passes the cheap precheck, but the scanner
        // charges four sub-scanline edge tests per active edge per row (~787M > 268M allowance)
        // and stops early; a partial buffer must not become an effect mask.
        let points: Vec<[f32; 2]> = (0..48_000).map(|i| [if i % 2 == 0 { 0.0 } else { 3.0 }, if i % 2 == 0 { 0.0 } else { 4095.0 }]).collect();
        assert!((points.len() as u64) * 4096 <= crate::raster::MAX_SCAN_WORK, "the cheap precheck would pass this outline");
        assert!(coverage(&points, 0.0).is_none(), "a scan stopped at the work cap is refused instead of accepted as a full mask");
    }

    #[test]
    fn an_over_work_coverage_is_refused_instead_of_partial() {
        let points: Vec<[f32; 2]> = (0..200_000)
            .map(|i| {
                let x = i as f32 / 200_000.0 * 2_000.0;
                [x, if i % 2 == 0 { 0.0 } else { 2_000.0 }]
            })
            .collect();
        assert!(coverage(&points, 0.0).is_none(), "a partial scan must not become a filter mask");
    }

    #[test]
    fn impulse_blurs_to_a_normalized_gaussian() {
        let sigma = 2.0;
        let mask = impulse(41, 20).blurred(sigma / SIGMA_PER_RADIUS);
        let center = mask.alpha[20 * 41 + 20];
        let right = mask.alpha[20 * 41 + 21];
        let two = mask.alpha[20 * 41 + 22];
        assert!(center > right && right > two, "monotone falloff: {center} {right} {two}");
        let ratio = right / center;
        let expected = (-(1.0f32) / (2.0 * sigma * sigma)).exp();
        assert!((ratio - expected).abs() < 0.01, "kernel ratio {ratio} vs {expected}");
        let two_ratio = two / center;
        let expected_two = (-(4.0f32) / (2.0 * sigma * sigma)).exp();
        assert!((two_ratio - expected_two).abs() < 0.01, "two-pixel ratio {two_ratio} vs {expected_two}");
        let sum: f32 = mask.alpha.iter().sum();
        assert!((sum - 1.0).abs() < 0.02, "energy preserved: {sum}");
    }

    #[test]
    fn blur_of_a_rect_is_bounded_by_its_padding() {
        let points = [[10.0, 10.0], [30.0, 10.0], [30.0, 30.0], [10.0, 30.0]];
        let mask = coverage(&points, 6.0).expect("coverage");
        assert!(mask.w <= 21 + 13 && mask.h <= 21 + 13, "{}x{}", mask.w, mask.h);
        let blurred = mask.blurred(6.0);
        assert_eq!((blurred.x, blurred.y), (mask.x, mask.y), "blur keeps the padded canvas");
        assert!(blurred.alpha.iter().all(|a| (0.0..=1.0).contains(a)));
    }

    #[test]
    fn coverage_has_an_opaque_interior() {
        let points = [[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]];
        let mask = coverage(&points, 2.0).expect("coverage");
        let mid = mask.alpha[12 * mask.w + 12];
        assert!(mid > 0.95, "interior coverage {mid}");
        assert_eq!(mask.alpha[0], 0.0, "outside the padded shape");
    }

    #[test]
    fn reflection_stop_positions_bound_the_fade_range() {
        let points = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let mask = coverage(&points, 0.0).expect("coverage");
        let out = mask.reflected(1.0, 1.0, 0.0, 0.25, 0.75, 0.0);
        assert_eq!(out.h, mask.h, "full-height mirror");
        let mid = |row: usize| out.alpha[row * out.w + out.w / 2];
        // Rows 1..h-1 are inside the shape's coverage, so their alpha is the fade fraction alone.
        assert!((mid(1) - 1.0).abs() < 1e-4, "before start_pos the start alpha holds: {}", mid(1));
        assert!((mid(2) - 1.0).abs() < 1e-4, "the start alpha holds through start_pos: {}", mid(2));
        assert!(mid(2) > mid(3), "the fade only starts inside the stop range: {} {}", mid(2), mid(3));
        assert!((mid(out.h / 2) - 0.5).abs() < 0.12, "halfway is half alpha: {}", mid(out.h / 2));
        assert_eq!(mid(out.h - 2), 0.0, "after end_pos the end alpha holds: {}", mid(out.h - 2));
        // Absent stop positions keep the whole-height fade.
        let full = mask.reflected(1.0, 1.0, 0.0, 0.0, 1.0, 0.0);
        let full_mid = |row: usize| full.alpha[row * full.w + full.w / 2];
        assert!(full_mid(1) > 0.8 && full_mid(full.h - 2) < 0.2, "defaults fade from top to bottom: {} {}", full_mid(1), full_mid(full.h - 2));
    }

    #[test]
    fn a_drawing_budget_charges_geometry_dependent_scan_work() {
        // 40,000 zigzag vertices over 500 rows: only ~2,000 mask pixels (the old pixel-and-kernel
        // estimate was ~24k), but the scanner's sub-scanline edge tests alone cost ~80M, over the
        // 64M drawing-wide allowance.
        let points: Vec<[f32; 2]> = (0..40_000).map(|i| [if i % 2 == 0 { 0.0 } else { 3.0 }, if i % 2 == 0 { 0.0 } else { 499.0 }]).collect();
        let mut budget = Budget::default();
        assert!(!try_spend(&points, 0.0, 1.0, &mut budget), "scan work alone exhausts the drawing-wide allowance");
        assert_eq!(budget.remaining(), MAX_DRAWING_WORK, "a refused charge spends nothing");
    }

    #[test]
    fn drawing_budget_bounds_the_convolution_allowance() {
        let points = [[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]];
        let cost = blur_cost(&points, 2.0, 6.0).expect("a fitting mask has a cost");
        assert!(cost > 0);
        let mut budget = Budget::default();
        assert!(budget.spend(cost));
        assert!(budget.spend(cost));
        assert!(!budget.spend(MAX_DRAWING_WORK), "spending past the allowance is refused");
        let mut budget = Budget::default();
        assert!(!budget.spend(MAX_DRAWING_WORK + 1), "an oversized cost is refused");
        assert!(blur_cost(&points, 3000.0, 6.0).is_none(), "geometry outside the mask limits has no cost");
        assert!(!try_spend(&points, 3000.0, 6.0, &mut budget), "out-of-limit geometry is refused");
    }

    #[test]
    fn inner_ring_keeps_shadow_across_a_narrow_uncovered_notch() {
        // 41×41 opaque mask with a one-pixel uncovered notch (column 13, rows 10..16). Sampling
        // only eight directions at the ring radius jumps over the notch and returns no shadow for
        // the pixels beside it; the distance to the nearest uncovered pixel keeps them shaded.
        let (w, h) = (41, 41);
        let mut alpha = vec![1.0f32; w * h];
        for row in 10..16 {
            alpha[row * w + 13] = 0.0;
        }
        let mask = Mask { x: 0.0, y: 0.0, w, h, alpha, shape_bottom: h as f32 };
        let ring = mask.inner_ring(4.0);
        let at = |col: usize, row: usize| ring.alpha[row * w + col];
        assert!(at(11, 12) > 0.99, "a pixel two points from the notch is on the ring: {}", at(11, 12));
        assert!(at(11, 10) > 0.99, "a pixel beside the notch's end is on the ring: {}", at(11, 10));
        assert_eq!(at(8, 12), 0.0, "five points from the notch is outside the thickness");
        assert_eq!(at(30, 20), 0.0, "the deep interior stays clear");
    }

    #[test]
    fn inner_ring_shades_beside_a_partially_covered_notch() {
        // An anti-aliased boundary (coverage below 1) still counts as a boundary: the notch is
        // half covered along its edge, and the pixels next to it take the shadow.
        let (w, h) = (41, 41);
        let mut alpha = vec![1.0f32; w * h];
        for row in 10..16 {
            alpha[row * w + 13] = 0.5;
        }
        let mask = Mask { x: 0.0, y: 0.0, w, h, alpha, shape_bottom: h as f32 };
        let ring = mask.inner_ring(2.0);
        assert!(ring.alpha[12 * w + 11] > 0.99, "the pixel next to the notch is shaded: {}", ring.alpha[12 * w + 11]);
        assert_eq!(ring.alpha[12 * w + 13], 0.5, "the notch pixel keeps its own coverage");
    }

    #[test]
    fn raster_layers_are_png_images() {
        let points = [[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]];
        let prim = coverage(&points, 2.0).and_then(|m| m.image([1, 2, 3, 255], 0.5, None)).expect("image");
        let Prim::Image { w, h, mime, data, .. } = prim else { panic!("an image layer") };
        assert!(w > 20.0 && h > 20.0);
        assert_eq!(mime, "image/png");
        assert_eq!(&data[..4], b"\x89PNG");
    }
}
