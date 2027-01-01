//! Glyph-mask text effects for chart text: inner shadow, soft edge, reflection and blur.
//!
//! Other painters get effects as extra primitives, but those are copies of the whole glyph run:
//! they can fake an outer shadow or a glow and nothing that needs the glyph coverage itself. This
//! module builds that coverage for the text egui just laid out:
//!
//! 1. each glyph quad in the galley mesh is sampled from egui's font atlas into an 8-bit coverage
//!    mask (so the mask is the real shaped glyphs, not a box),
//! 2. the mask is blurred with a separable Gaussian (`radius / 2 = σ`), feathered, mirrored, or
//!    cut against a shifted copy for an inner shadow,
//! 3. the tinted RGBA result is uploaded as a texture and drawn under the same transform as the
//!    text.
//!
//! The effect layers are cached by pixel content, so a steady chart reuses its textures. Outer
//! shadow and glow stay in the chart renderer's pre-expanded copies; this module returns `false`
//! (and draws nothing) when none of its four effects is set, leaving effect-free text untouched.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use egui::epaint::Vertex;
use egui::{Color32, ColorImage, Painter, Pos2, Rect, TextureHandle, TextureOptions, pos2, vec2};
use gridcraft_engine::model::{ChartEffects, ChartReflection, ChartShadow, ChartTextFormat};

/// Most pixels one text mask may allocate.
const MAX_PIXELS: usize = 4 * 1024 * 1024;
/// Textures kept for reuse before a stale one is evicted.
const CACHE_SIZE: usize = 32;
/// Most pixels all cached effect textures may hold together.
const MAX_CACHE_PIXELS: usize = 16 * 1024 * 1024;
/// Smallest mask sampling density for an effect that needs a coarser mask to fit the frame
/// budget on its own; keeps the effect rendered and cached instead of rejected on every frame.
const MIN_SCALE: f32 = 0.02;
/// Most convolution work (pixel-kernel operations) one frame may spend across all chart labels.
/// A label past the remaining budget falls back to plain text for that frame; cached layers cost
/// no budget. An effect that alone exceeds this renders at a coarser mask density instead.
const MAX_FRAME_WORK: u64 = 64_000_000;

#[cfg(test)]
thread_local! {
    static BLUR_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A coverage mask in mask pixels.
struct Mask {
    w: usize,
    h: usize,
    alpha: Vec<f32>,
}

impl Mask {
    fn at(&self, x: i64, y: i64) -> f32 {
        let xi = x.clamp(0, self.w as i64 - 1) as usize;
        let yi = y.clamp(0, self.h as i64 - 1) as usize;
        self.alpha[yi * self.w + xi]
    }

    fn blurred(&self, sigma: f32) -> Mask {
        if sigma <= 0.05 {
            return Mask { w: self.w, h: self.h, alpha: self.alpha.clone() };
        }
        #[cfg(test)]
        BLUR_CALLS.with(|calls| calls.set(calls.get() + 1));
        let reach = (sigma * 3.0).ceil().clamp(1.0, 256.0) as usize;
        let mut kernel: Vec<f32> = (0..=reach * 2).map(|i| (-((i as f32 - reach as f32).powi(2)) / (2.0 * sigma * sigma)).exp()).collect();
        let sum: f32 = kernel.iter().sum();
        if sum > 0.0 {
            for k in &mut kernel {
                *k /= sum;
            }
        }
        let (w, h) = (self.w, self.h);
        let mut tmp = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut s = 0.0;
                for (k, weight) in kernel.iter().enumerate() {
                    s += weight * self.at(x as i64 + k as i64 - reach as i64, y as i64);
                }
                tmp[y * w + x] = s;
            }
        }
        let mut out = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut s = 0.0;
                for (k, weight) in kernel.iter().enumerate() {
                    s += weight * tmp[(y as i64 + k as i64 - reach as i64).clamp(0, h as i64 - 1) as usize * w + x];
                }
                out[y * w + x] = s;
            }
        }
        Mask { w, h, alpha: out }
    }

    fn shifted(&self, dx: i64, dy: i64) -> Mask {
        let mut alpha = vec![0.0f32; self.w * self.h];
        for y in 0..self.h as i64 {
            for x in 0..self.w as i64 {
                let sx = x.saturating_sub(dx);
                let sy = y.saturating_sub(dy);
                if (0..self.w as i64).contains(&sx) && (0..self.h as i64).contains(&sy) {
                    alpha[y as usize * self.w + x as usize] = self.alpha[sy as usize * self.w + sx as usize];
                }
            }
        }
        Mask { w: self.w, h: self.h, alpha }
    }

    fn multiply(&self, other: &Mask) -> Mask {
        Mask { w: self.w, h: self.h, alpha: (0..self.w * self.h).map(|i| self.alpha[i] * other.alpha[i]).collect() }
    }

    fn inner_shadow(&self, dx: i64, dy: i64, sigma: f32) -> Mask {
        let shifted = self.shifted(dx, dy).blurred(sigma);
        Mask { w: self.w, h: self.h, alpha: (0..self.w * self.h).map(|i| (self.alpha[i] * (1.0 - shifted.alpha[i])).clamp(0.0, 1.0)).collect() }
    }

    /// The tinted RGBA image, with an optional inner shadow in its own colour and opacity.
    fn rgba(&self, color: Color32, shadow: Option<(&Mask, [u8; 4], u8)>) -> ColorImage {
        let mut pixels = Vec::with_capacity(self.w * self.h);
        // `from_rgba_unmultiplied` below premultiplies the output once: blend and emit the
        // unmultiplied text channels, never `Color32`'s premultiplied bytes.
        let [tr, tg, tb, _] = color.to_srgba_unmultiplied();
        for (i, cov) in self.alpha.iter().enumerate() {
            // `ChartShadow.alpha` is a 0–100 percentage; the colour's own alpha is respected too,
            // so a transparent configured shadow never darkens the text. Keep the raw channels:
            // a Color32 would premultiply them and weaken a translucent colour twice.
            let (shadow, shade) = match shadow {
                Some((mask, shade, alpha)) => (mask.alpha[i].min(1.0) * (alpha as f32 / 100.0).clamp(0.0, 1.0) * (shade[3] as f32 / 255.0), shade),
                None => (0.0, [0; 4]),
            };
            let s = shadow.clamp(0.0, 1.0);
            // The layer stays opaque where the glyph is covered; the shadow is a colour mix,
            // never a translucent black copy of the text.
            let mix = |text: u8, shade: u8| (shade as f32 * s + text as f32 * (1.0 - s)).round() as u8;
            let a = (cov.clamp(0.0, 1.0) * color.a() as f32).round() as u8;
            let (r, g, b) = if s > 0.0 { (mix(tr, shade[0]), mix(tg, shade[1]), mix(tb, shade[2])) } else { (tr, tg, tb) };
            pixels.push(Color32::from_rgba_unmultiplied(r, g, b, a));
        }
        ColorImage { size: [self.w, self.h], source_size: egui::vec2(self.w as f32, self.h as f32), pixels }
    }
}

/// The effect layer's chart-space rectangle and RGBA image.
struct Layer {
    rect: Rect,
    image: ColorImage,
}

#[derive(Clone)]
struct CachedLayer {
    /// The layer's rectangle relative to the text's top-left corner.
    rect: Rect,
    texture: TextureHandle,
}

#[derive(Clone)]
struct CacheEntry {
    layers: Vec<CachedLayer>,
    pixels: usize,
    last_frame: u64,
}

/// A bounded cache of effect textures keyed by their inputs, checked before convolution, plus the
/// convolution budget spent in the current frame. Entries still used in the current frame are not
/// evicted when a new label misses: the layer is drawn without being stored, so the set of labels
/// drawn with effects stays stable across repaints with unchanged inputs.
/// Work reserved for one cache key: the per-occurrence work and how many occurrences of the
/// label drew uncached. Identical labels share a cache key but keep their own reservation.
#[derive(Clone, Copy, Default)]
struct Reservation {
    work: u64,
    count: u32,
}

impl Reservation {
    fn total(&self) -> u64 {
        self.work.saturating_mul(u64::from(self.count))
    }
}

#[derive(Default, Clone)]
struct Cache {
    entries: HashMap<u64, CacheEntry>,
    frame: u64,
    spent: u64,
    /// Work of labels drawn this frame without a cache entry; their budget is reserved for them
    /// on the next frame so they keep their effect.
    pending: HashMap<u64, Reservation>,
    /// Work reserved this frame for labels drawn last frame without a cache entry.
    reserved: HashMap<u64, Reservation>,
    /// Sum of the reserved work, kept up to date so a budget check never scans the map.
    reserved_total: u64,
}

impl Cache {
    /// Reserves one uncached occurrence's work for `key` on the next frame.
    fn reserve(&mut self, key: u64, work: u64) {
        let entry = self.pending.entry(key).or_default();
        entry.work = entry.work.max(work);
        entry.count = entry.count.saturating_add(1);
    }

    /// Releases the reservation for one occurrence of `key`, keeping the running total in step.
    fn release_reservation(&mut self, key: u64) {
        let Some(reservation) = self.reserved.get_mut(&key) else { return };
        self.reserved_total = self.reserved_total.saturating_sub(reservation.work);
        reservation.count = reservation.count.saturating_sub(1);
        if reservation.count == 0 {
            self.reserved.remove(&key);
        }
    }

    fn advance(&mut self, frame: u64) {
        if self.frame == frame {
            return;
        }
        if frame == self.frame + 1 {
            self.reserved = std::mem::take(&mut self.pending);
            self.reserved_total = self.reserved.values().map(Reservation::total).fold(0u64, u64::saturating_add);
        } else {
            self.pending.clear();
            self.reserved.clear();
            self.reserved_total = 0;
        }
        self.frame = frame;
        self.spent = 0;
    }
}

/// Paints the mask-based effects for one text primitive. Returns `true` when it painted the text
/// itself (through the mask), so the caller must skip its normal galley; `false` leaves the text
/// to the caller.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint(
    p: &Painter,
    galley: &Arc<egui::Galley>,
    top_left: Pos2,
    pivot: Pos2,
    rotation: f32,
    color: Color32,
    format: &ChartTextFormat,
    z: f32,
) -> bool {
    let effects = &format.effects;
    let soft = effects.soft_edge.as_ref().filter(|soft| soft.radius > 0.0);
    let blur = effects.blur.as_ref().filter(|blur| blur.radius > 0.0);
    if effects.inner_shadow.is_none() && soft.is_none() && effects.reflection.is_none() && blur.is_none() {
        return false;
    }
    let frame = p.ctx().cumulative_frame_nr();
    let base_scale = z.clamp(1.0, 3.0);
    // `scale` is the mask's sampling density (capped so the mask stays bounded); `zoom` is the
    // chart zoom. Point-based radii and offsets scale with the zoom and are then converted to
    // mask pixels with the density, so an effect grows with the glyphs it decorates.
    let zoom = z;
    let cache_key = layer_key(galley, color, effects, base_scale, zoom, rotation, pivot - top_left);
    if let Some(layers) = cached_layers(p, cache_key, frame) {
        draw_cached_layers(p, &layers, top_left, pivot, rotation);
        return true;
    }
    let pad = effect_padding(effects);
    // The ink bounds include negative bearings (for example a leading `j`), so size the mask
    // from them rather than the one-pixel margin around the galley rectangle.
    let ink = galley.mesh_bounds;
    let (ink_w, ink_h) =
        if ink.width() > 0.0 && ink.height() > 0.0 { (ink.width(), ink.height()) } else { (galley.rect.width(), galley.rect.height()) };
    // Pick the mask density that fits both the pixel budget and the frame work budget; an
    // oversized expansion is rejected before `expand` allocates.
    let Some((scale, border, work)) = fit_effect_scale(effects, ink_w, ink_h, pad, zoom, base_scale) else {
        return false;
    };
    if !spend_frame_budget(p, frame, work) {
        return false;
    }
    // `top_left` cancels out of the mask; with the origin at zero the returned origin is
    // relative to the text's top-left corner.
    let Some((glyph, glyph_origin)) = glyph_mask(p, galley, Pos2::ZERO, scale) else { return false };
    let mask = expand(&glyph, border);
    let layer_origin = glyph_origin - vec2(border as f32 / scale, border as f32 / scale);
    let text_rect = Rect::from_min_size(glyph_origin, vec2(glyph.w as f32 / scale, glyph.h as f32 / scale));

    // Compose blur and soft edge instead of letting blur suppress the soft edge.
    let (mask_w, mask_h) = (mask.w, mask.h);
    let mut base = mask;
    if let Some(blur) = &blur {
        base = base.blurred(blur.radius * 0.5 * zoom * scale);
    }
    if let Some(soft) = &soft {
        let sigma = soft.radius * 0.5 * zoom * scale;
        let feathered = base.blurred(sigma);
        base = base.multiply(&feathered);
    }

    let shadow = effects.inner_shadow.as_ref().and_then(|s| {
        let (dx, dy) = shadow_xy(s, rotation);
        let sigma = s.blur.unwrap_or(0.0).max(0.0) * 0.5 * zoom * scale;
        if dx == 0.0 && dy == 0.0 && sigma <= 0.0 {
            return None;
        }
        let shadow_color = s.color.unwrap_or([0, 0, 0, 255]);
        let offset = base.inner_shadow((dx * zoom * scale).round() as i64, (dy * zoom * scale).round() as i64, sigma);
        Some((offset, shadow_color, s.alpha.unwrap_or(100)))
    });

    let layer = Layer {
        rect: Rect::from_min_size(layer_origin, vec2(mask_w as f32 / scale, mask_h as f32 / scale)),
        image: base.rgba(color, shadow.as_ref().map(|(m, c, a)| (m, *c, *a))),
    };
    if layer.rect.width() <= 0.0 || layer.rect.height() <= 0.0 {
        return false;
    }
    let mut images = vec![layer];
    if let Some(reflection) = effects.reflection.as_ref() {
        // `base` already carries the effect padding; mirror it directly and keep the fade over the
        // original glyph bounds instead of expanding and moving the image a second time. The
        // inner shadow colour is reflected with the glyph.
        let shadow_arg = shadow.as_ref().map(|(mask, shade, alpha)| (mask, *shade, *alpha));
        if let Some(refl) = reflection_layer(&base, layer_origin, text_rect, reflection, color, shadow_arg, scale, zoom, border) {
            images.push(refl);
        }
    }
    let pixels: usize = images.iter().map(|layer| layer.image.size[0].saturating_mul(layer.image.size[1])).sum();
    // Never ask the backend for a texture larger than it accepts: fall back to plain text.
    let max_side = p.ctx().input(|input| input.max_texture_side).max(1);
    if images.iter().any(|layer| layer.image.size[0] > max_side || layer.image.size[1] > max_side) {
        return false;
    }
    let layers: Vec<CachedLayer> = images
        .into_iter()
        .enumerate()
        .map(|(i, layer)| CachedLayer {
            rect: layer.rect,
            texture: p.ctx().load_texture(format!("chart-text-fx-{cache_key}-{i}"), layer.image, TextureOptions::LINEAR),
        })
        .collect();
    store_cached_layers(p, cache_key, layers.clone(), pixels, work, frame);
    draw_cached_layers(p, &layers, top_left, pivot, rotation);
    true
}

/// How far an effect may reach outside the text box, in chart points.
fn effect_padding(effects: &ChartEffects) -> f32 {
    let mut pad: f32 = 0.0;
    if let Some(blur) = &effects.blur {
        pad = pad.max(blur.radius);
    }
    if let Some(soft) = &effects.soft_edge {
        pad = pad.max(soft.radius);
    }
    if let Some(shadow) = &effects.inner_shadow {
        pad = pad.max(shadow.blur.unwrap_or(0.0) + shadow.distance.unwrap_or(0.0));
    }
    if let Some(reflection) = &effects.reflection {
        // Same size normalization as `reflection_layer`: a missing or non-finite `size_y` renders
        // at 100%; a zero-sized reflection paints nothing and must not widen the mask padding.
        // Distance moves the reflected layer during placement and needs no transparent margin.
        if reflection_scale(reflection) > 0.0 {
            pad = pad.max(reflection.blur.unwrap_or(0.0));
        }
    }
    // Keep the full Gaussian support; `fit_effect_scale` lowers the sampling density until the
    // padded mask fits the pixel and work budgets instead of clipping the padding here.
    (pad * 2.0 + 2.0).max(0.0)
}

/// Normalized vertical reflection scale; missing or non-finite `size_y` renders at 100%.
fn reflection_scale(reflection: &ChartReflection) -> f32 {
    reflection.size_y.map_or(1.0, |v| if v.is_finite() { v.clamp(0.0, 100.0) / 100.0 } else { 1.0 })
}

/// `(content_w, content_h, out_w, out_h)` of the reflection layer for a processed mask made of
/// `glyph + 2*border`, or `None` when the reflection paints no content.
fn reflection_dims(glyph_w: usize, glyph_h: usize, border: usize, effects: &ChartEffects) -> Option<(usize, usize, usize, usize)> {
    let reflection = effects.reflection.as_ref()?;
    let size = reflection_scale(reflection);
    if size <= 0.0 {
        return None;
    }
    let grow = border.checked_mul(2)?;
    let w = glyph_w.checked_add(grow)?;
    let h = glyph_h.checked_add(grow)?;
    let content_h = (h as f32 * size).round() as usize;
    if content_h == 0 {
        return None;
    }
    let out_w = w.checked_add(grow)?;
    let out_h = content_h.checked_add(grow)?;
    Some((w, content_h, out_w, out_h))
}

/// The mirrored reflection image below the text: the processed mask (`base`, already padded by
/// `border`) and its inner-shadow colour mirrored vertically and faded over the original glyph
/// bounds. Padding is applied once, and the returned rect matches the mirrored mask's actual
/// dimensions.
#[allow(clippy::too_many_arguments)]
fn reflection_layer(
    processed: &Mask,
    layer_origin: Pos2,
    text_rect: Rect,
    reflection: &ChartReflection,
    color: Color32,
    shadow: Option<(&Mask, [u8; 4], u8)>,
    scale: f32,
    zoom: f32,
    border: usize,
) -> Option<Layer> {
    let size = reflection_scale(reflection);
    let start = reflection.start_alpha.unwrap_or(100).min(100) as f32 / 100.0;
    let end = reflection.end_alpha.unwrap_or(0).min(100) as f32 / 100.0;
    let start_pos = reflection.start_pos.unwrap_or(0.0).clamp(0.0, 100.0) / 100.0;
    let end_pos = reflection.end_pos.unwrap_or(100.0).clamp(0.0, 100.0) / 100.0;
    let distance = reflection.distance.filter(|v| v.is_finite()).unwrap_or(0.0).max(0.0) * zoom;
    if size <= 0.0 || processed.h <= border * 2 || processed.w == 0 {
        return None;
    }
    let (w, h) = (processed.w, processed.h);
    let content_h = (h as f32 * size).round() as usize;
    if content_h == 0 {
        return None;
    }
    // Mirror the complete processed mask (its padding may carry visible blur coverage), area-
    // resampling vertically when the content is compressed, then keep an unscaled transparent
    // margin for the reflection-specific blur.
    let out_w = w + border * 2;
    let out_h = content_h + border * 2;
    let glyph_h = (h - border * 2) as f32;
    let glyph_scale = content_h as f32 / h as f32;
    let glyph_bottom_pos = border as f32 * glyph_scale;
    let glyph_span = (glyph_h * glyph_scale).max(1e-6);
    let span = (end_pos - start_pos).max(1e-6);
    let src_span = h as f32 / content_h as f32;
    let blur = reflection.blur.filter(|v| v.is_finite()).filter(|v| *v > 0.0).map(|b| b * 0.5 * zoom * scale);
    // The composited glyph is text colour blended with the inner-shadow colour by the shadow
    // weight; both are linear masks, so resampling, fade and reflection blur apply to each with
    // the same weights, and the colours recombine per pixel.
    let shadow_cov = shadow.and_then(|(mask, shade, alpha)| {
        let weight = (alpha as f32 / 100.0).clamp(0.0, 1.0) * (shade[3] as f32 / 255.0);
        (weight > 0.0).then(|| Mask { w, h, alpha: (0..w * h).map(|i| processed.alpha[i] * (mask.alpha[i].min(1.0) * weight)).collect() })
    });
    let mirror = |mask: &Mask| -> Mask {
        let mut alpha = vec![0.0f32; out_w * out_h];
        for row in 0..content_h {
            let t = ((row as f32 + 0.5 - glyph_bottom_pos) / glyph_span).clamp(0.0, 1.0);
            let fade = start + (end - start) * ((t - start_pos) / span).clamp(0.0, 1.0);
            // Mirrored source rows covered by this content row, measured up from the mask's bottom.
            let y_lo = h as f32 - (row as f32 + 1.0) * src_span;
            let y_hi = h as f32 - row as f32 * src_span;
            let first = y_lo.floor().max(0.0) as usize;
            let last = (y_hi.ceil().min(h as f32) as usize).max(first + 1).min(h);
            let mut weight_total = 0.0f32;
            for sy in first..last {
                let overlap = ((sy as f32 + 1.0).min(y_hi) - (sy as f32).max(y_lo)).max(0.0);
                weight_total += overlap;
                if overlap <= 0.0 {
                    continue;
                }
                let base = sy * w;
                let dst = (border + row) * out_w + border;
                for col in 0..w {
                    alpha[dst + col] += mask.alpha[base + col] * overlap * fade;
                }
            }
            if weight_total > 0.0 {
                let dst = (border + row) * out_w + border;
                for col in 0..w {
                    alpha[dst + col] /= weight_total;
                }
            }
        }
        let mirrored = Mask { w: out_w, h: out_h, alpha };
        match blur {
            Some(sigma) => mirrored.blurred(sigma),
            None => mirrored,
        }
    };
    let coverage = mirror(processed);
    let shadowed = shadow_cov.as_ref().map(mirror);
    let [tr, tg, tb, _] = color.to_srgba_unmultiplied();
    let text_alpha = color.a() as f32 / 255.0;
    let shade = shadow.map_or([0u8; 4], |(_, shade, _)| shade);
    let mut pixels = Vec::with_capacity(out_w * out_h);
    for i in 0..out_w * out_h {
        let cov = coverage.alpha[i].clamp(0.0, 1.0);
        let shade_cov = shadowed.as_ref().map_or(0.0, |m| m.alpha[i].clamp(0.0, 1.0)).min(cov);
        let channel = |text: u8, shade: u8| {
            // The channels are 0–255; mix them as fractions and premultiply by the text's own
            // alpha, so a translucent text colour stays translucent in the reflection.
            let mixed = (text as f32 / 255.0) * (cov - shade_cov) + (shade as f32 / 255.0) * shade_cov;
            let premultiplied = text_alpha * mixed;
            (premultiplied * 255.0).round().clamp(0.0, 255.0) as u8
        };
        let a = (text_alpha * cov * 255.0).round().clamp(0.0, 255.0) as u8;
        pixels.push(Color32::from_rgba_premultiplied(channel(tr, shade[0]), channel(tg, shade[1]), channel(tb, shade[2]), a));
    }
    let mirrored = ColorImage { size: [out_w, out_h], source_size: vec2(out_w as f32, out_h as f32), pixels };
    // The glyph's bottom edge sits at content coordinate `glyph_bottom_pos`; place it at the
    // reflection start `text_rect.bottom() + distance`.
    let glyph_bottom_row = border as f32 + glyph_bottom_pos;
    let rect = Rect::from_min_size(
        pos2(layer_origin.x - border as f32 / scale, text_rect.bottom() + distance - glyph_bottom_row / scale),
        vec2(mirrored.size[0] as f32 / scale, mirrored.size[1] as f32 / scale),
    );
    Some(Layer { rect, image: mirrored })
}

/// Draws one cached effect layer under the text transform.
fn draw_texture(p: &Painter, rect: Rect, texture: &TextureHandle, pivot: Pos2, rotation: f32) {
    if rotation == 0.0 {
        p.image(texture.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        return;
    }
    let rot = egui::emath::Rot2::from_angle(rotation);
    let mut mesh = egui::Mesh::with_texture(texture.id());
    let corners = [
        (rect.left_top(), pos2(0.0, 0.0)),
        (rect.right_top(), pos2(1.0, 0.0)),
        (rect.right_bottom(), pos2(1.0, 1.0)),
        (rect.left_bottom(), pos2(0.0, 1.0)),
    ];
    for (pos, uv) in corners {
        let offset = rot * (pos - pivot);
        mesh.vertices.push(Vertex { pos: pivot + offset, uv, color: Color32::WHITE });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(mesh));
}

fn draw_cached_layers(p: &Painter, layers: &[CachedLayer], top_left: Pos2, pivot: Pos2, rotation: f32) {
    for layer in layers {
        draw_texture(p, layer.rect.translate(top_left.to_vec2()), &layer.texture, pivot, rotation);
    }
}

fn cache_id(p: &Painter) -> egui::Id {
    let _ = p;
    egui::Id::unique("chart_text_fx_cache")
}

/// Drops cached effect layers after the font set changes; galley keys alone cannot see a rebind
/// that keeps the same text/font ids but changes the atlas.
pub(crate) fn invalidate_cache(ctx: &egui::Context) {
    let _ = ctx;
    ctx.data_mut(|data| data.remove::<Cache>(egui::Id::unique("chart_text_fx_cache")));
}

fn cached_layers(p: &Painter, key: u64, frame: u64) -> Option<Vec<CachedLayer>> {
    let id = cache_id(p);
    p.ctx().data_mut(|data| {
        let mut cache = data.get_persisted::<Cache>(id).unwrap_or_default();
        cache.advance(frame);
        // A cached hit needs no convolution budget this frame, so release any reservation.
        cache.release_reservation(key);
        let layers = cache.entries.get_mut(&key).map(|entry| {
            entry.last_frame = frame;
            entry.layers.clone()
        });
        data.insert_persisted(id, cache);
        layers
    })
}

fn store_cached_layers(p: &Painter, key: u64, layers: Vec<CachedLayer>, pixels: usize, work: u64, frame: u64) {
    let id = cache_id(p);
    let mut cache = p.ctx().data_mut(|data| data.get_persisted::<Cache>(id)).unwrap_or_default();
    cache.advance(frame);
    if pixels > MAX_CACHE_PIXELS {
        cache.reserve(key, work);
        p.ctx().data_mut(|data| data.insert_persisted(id, cache));
        return;
    }
    let replacing = cache.entries.contains_key(&key);
    let mut count = cache.entries.len();
    let mut total: usize = cache.entries.iter().filter(|(entry_key, _)| **entry_key != key).map(|(_, entry)| entry.pixels).sum();
    let fits = |count: usize, total: usize| {
        let projected = if replacing { count } else { count + 1 };
        projected <= CACHE_SIZE && total + pixels <= MAX_CACHE_PIXELS
    };
    while !fits(count, total) {
        // Only layers untouched since the previous frame are reclaimable: the previous frame's
        // layers may still be visited in this frame, so evicting one would make identical frames
        // alternate between effect and plain text.
        let Some(old) = cache
            .entries
            .iter()
            .filter(|(entry_key, entry)| **entry_key != key && entry.last_frame + 1 < frame)
            .min_by_key(|(_, entry)| entry.last_frame)
            .map(|(entry_key, _)| *entry_key)
        else {
            break;
        };
        if let Some(removed) = cache.entries.remove(&old) {
            count -= 1;
            total -= removed.pixels;
        }
    }
    if fits(count, total) {
        cache.entries.insert(key, CacheEntry { layers, pixels, last_frame: frame });
        cache.pending.remove(&key);
    } else {
        // Drawn but not stored: reserve its budget next frame so an earlier miss cannot push it
        // out of the effect set on an identical repaint.
        cache.reserve(key, work);
    }
    p.ctx().data_mut(|data| data.insert_persisted(id, cache));
}

/// A pre-convolution cache key over everything that shapes the effect layers. Positions relative to
/// `pivot` are included, so scrolling the chart reuses the same textures.
fn layer_key(galley: &egui::Galley, color: Color32, effects: &ChartEffects, scale: f32, zoom: f32, rotation: f32, pivot_offset: egui::Vec2) -> u64 {
    let mut hasher = DefaultHasher::new();
    galley.job.text.hash(&mut hasher);
    galley.job.sections.hash(&mut hasher);
    galley.rect.width().to_bits().hash(&mut hasher);
    galley.rect.height().to_bits().hash(&mut hasher);
    galley.mesh_bounds.min.x.to_bits().hash(&mut hasher);
    galley.mesh_bounds.min.y.to_bits().hash(&mut hasher);
    galley.mesh_bounds.width().to_bits().hash(&mut hasher);
    galley.mesh_bounds.height().to_bits().hash(&mut hasher);
    color.to_array().hash(&mut hasher);
    scale.to_bits().hash(&mut hasher);
    zoom.to_bits().hash(&mut hasher);
    rotation.to_bits().hash(&mut hasher);
    pivot_offset.x.to_bits().hash(&mut hasher);
    pivot_offset.y.to_bits().hash(&mut hasher);
    match &effects.blur {
        Some(blur) => {
            true.hash(&mut hasher);
            blur.radius.to_bits().hash(&mut hasher);
        }
        None => false.hash(&mut hasher),
    }
    match &effects.inner_shadow {
        Some(shadow) => {
            true.hash(&mut hasher);
            shadow.color.hash(&mut hasher);
            shadow.alpha.hash(&mut hasher);
            shadow.blur.map(f32::to_bits).hash(&mut hasher);
            shadow.distance.map(f32::to_bits).hash(&mut hasher);
            shadow.direction.map(f32::to_bits).hash(&mut hasher);
            shadow.align.hash(&mut hasher);
            shadow.rotate_with_shape.hash(&mut hasher);
        }
        None => false.hash(&mut hasher),
    }
    match &effects.soft_edge {
        Some(edge) => {
            true.hash(&mut hasher);
            edge.radius.to_bits().hash(&mut hasher);
        }
        None => false.hash(&mut hasher),
    }
    match &effects.reflection {
        Some(reflection) => {
            true.hash(&mut hasher);
            reflection.blur.map(f32::to_bits).hash(&mut hasher);
            reflection.start_alpha.hash(&mut hasher);
            reflection.end_alpha.hash(&mut hasher);
            reflection.start_pos.map(f32::to_bits).hash(&mut hasher);
            reflection.end_pos.map(f32::to_bits).hash(&mut hasher);
            reflection.distance.map(f32::to_bits).hash(&mut hasher);
            reflection.direction.map(f32::to_bits).hash(&mut hasher);
            reflection.size_x.map(f32::to_bits).hash(&mut hasher);
            reflection.size_y.map(f32::to_bits).hash(&mut hasher);
            reflection.rotate_with_shape.hash(&mut hasher);
        }
        None => false.hash(&mut hasher),
    }
    hasher.finish()
}

/// Picks the mask density at or below `base_scale` whose padded mask fits the pixel budget and
/// whose estimated convolution fits one frame's budget. A wide blur needs a coarser mask; the
/// layer rectangle is still converted back to chart points with the chosen density, so the
/// effect keeps its place. `None` when even the coarsest mask is too large or still over budget.
fn fit_effect_scale(effects: &ChartEffects, glyph_w_pt: f32, glyph_h_pt: f32, pad: f32, zoom: f32, base_scale: f32) -> Option<(f32, usize, u64)> {
    let mut scale = base_scale;
    loop {
        let border = (pad * zoom * scale).ceil() as usize;
        let glyph_w = (glyph_w_pt * scale).ceil() as usize + 2;
        let glyph_h = (glyph_h_pt * scale).ceil() as usize + 2;
        if within_mask_budget(glyph_w, glyph_h, border) {
            // The reflection layer is a second texture: check its final dimensions against the
            // per-mask pixel budget and the combined footprint against the cache budget before
            // allocating anything.
            let grow = border.saturating_mul(2);
            let base_pixels = glyph_w.saturating_add(grow).saturating_mul(glyph_h.saturating_add(grow));
            let reflection_fits = match reflection_dims(glyph_w, glyph_h, border, effects) {
                Some((_, _, out_w, out_h)) => out_w
                    .checked_mul(out_h)
                    .is_some_and(|pixels| pixels <= MAX_PIXELS && base_pixels.checked_add(pixels).is_some_and(|total| total <= MAX_CACHE_PIXELS)),
                None => true,
            };
            if reflection_fits {
                let work = effect_work(effects, glyph_w, glyph_h, border, scale, zoom);
                if work <= MAX_FRAME_WORK {
                    return Some((scale, border, work));
                }
            }
        }
        if scale <= MIN_SCALE {
            return None;
        }
        scale = (scale * 0.8).max(MIN_SCALE);
    }
}

#[cfg(test)]
fn fits_frame_budget(spent: u64, work: u64) -> bool {
    spent.checked_add(work).is_some_and(|total| total <= MAX_FRAME_WORK)
}

fn spend_frame_budget(p: &Painter, frame: u64, work: u64) -> bool {
    let id = cache_id(p);
    let mut cache = p.ctx().data_mut(|data| data.get_persisted::<Cache>(id)).unwrap_or_default();
    cache.advance(frame);
    // `cached_layers` already released this occurrence's own reservation; the other occurrences
    // and labels keep theirs so an earlier miss cannot spend the budget they need.
    let reserved_other = cache.reserved_total;
    let allowed = cache.spent.checked_add(work).and_then(|total| total.checked_add(reserved_other)).is_some_and(|total| total <= MAX_FRAME_WORK);
    if allowed {
        cache.spent += work;
    }
    p.ctx().data_mut(|data| data.insert_persisted(id, cache));
    allowed
}

fn blur_work(w: usize, h: usize, sigma: f32) -> u64 {
    if sigma <= 0.05 {
        return 0;
    }
    let reach = (sigma * 3.0).ceil().clamp(1.0, 256.0) as u64;
    (w as u64).saturating_mul(h as u64).saturating_mul(reach.saturating_mul(2).saturating_add(1)).saturating_mul(2)
}

/// Estimated convolution work for one label, in pixel-kernel operations. Labels past the frame
/// budget fall back to plain text for that frame and are tried again as the cache warms.
fn effect_work(effects: &ChartEffects, glyph_w: usize, glyph_h: usize, border: usize, scale: f32, zoom: f32) -> u64 {
    let grow = border.saturating_mul(2);
    let w = glyph_w.saturating_add(grow);
    let h = glyph_h.saturating_add(grow);
    let pixels = (w as u64).saturating_mul(h as u64);
    let mut work = pixels.saturating_mul(3);
    if let Some(blur) = &effects.blur {
        work = work.saturating_add(blur_work(w, h, blur.radius * 0.5 * zoom * scale));
    }
    if let Some(soft) = &effects.soft_edge {
        work = work.saturating_add(blur_work(w, h, soft.radius * 0.5 * zoom * scale));
    }
    if let Some(shadow) = &effects.inner_shadow {
        let sigma = shadow.blur.unwrap_or(0.0).max(0.0) * 0.5 * zoom * scale;
        work = work.saturating_add(pixels).saturating_add(blur_work(w, h, sigma));
    }
    if let Some(reflection) = &effects.reflection {
        // Same empty-content guard as `reflection_layer`: nothing is reflected when the content
        // scales to zero rows, so the padded reflection is free.
        if let Some((w, content_h, out_w, out_h)) = reflection_dims(glyph_w, glyph_h, border, effects) {
            let sigma = reflection.blur.filter(|v| v.is_finite()).filter(|v| *v > 0.0).map_or(0.0, |b| b * 0.5 * zoom * scale);
            // An inner shadow is reflected as a second mask pass (resampling and blur).
            let passes = if effects.inner_shadow.is_some() { 2 } else { 1 };
            work = work
                .saturating_add((w as u64).saturating_mul(content_h as u64).saturating_mul(passes))
                .saturating_add((out_w as u64).saturating_mul(out_h as u64))
                .saturating_add(blur_work(out_w, out_h, sigma).saturating_mul(passes));
        }
    }
    work
}

/// Grows a mask by `border` transparent pixels on every side.
fn expand(mask: &Mask, border: usize) -> Mask {
    if border == 0 {
        return Mask { w: mask.w, h: mask.h, alpha: mask.alpha.clone() };
    }
    let (w, h) = (mask.w + border * 2, mask.h + border * 2);
    let mut alpha = vec![0.0f32; w * h];
    for y in 0..mask.h {
        alpha[(y + border) * w + border..(y + border) * w + border + mask.w].copy_from_slice(&mask.alpha[y * mask.w..(y + 1) * mask.w]);
    }
    Mask { w, h, alpha }
}

/// The strongest atlas-ink sample inside a triangle's UV region, with its barycentric weights.
/// Point-sampling the output pixels misses this ink when the mask density is coarse.
fn atlas_ink_in_triangle(uvs: &[Pos2; 3], pixels: &[Color32], aw: usize, ah: usize) -> Option<([f32; 3], f32)> {
    let area = (uvs[1].x - uvs[0].x) * (uvs[2].y - uvs[0].y) - (uvs[2].x - uvs[0].x) * (uvs[1].y - uvs[0].y);
    if area.abs() < 1e-6 {
        return None;
    }
    let uv_min_x = uvs.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
    let uv_max_x = uvs.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
    let uv_min_y = uvs.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    let uv_max_y = uvs.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
    let x0 = uv_min_x.floor().clamp(0.0, aw as f32) as usize;
    let x1 = uv_max_x.ceil().clamp(0.0, aw as f32) as usize;
    let y0 = uv_min_y.floor().clamp(0.0, ah as f32) as usize;
    let y1 = uv_max_y.ceil().clamp(0.0, ah as f32) as usize;
    let mut best: Option<([f32; 3], f32)> = None;
    for sy in y0..y1 {
        for sx in x0..x1 {
            let px = [sx as f32 + 0.5, sy as f32 + 0.5];
            let b0 = ((uvs[1].x - px[0]) * (uvs[2].y - px[1]) - (uvs[2].x - px[0]) * (uvs[1].y - px[1])) / area;
            let b1 = ((uvs[2].x - px[0]) * (uvs[0].y - px[1]) - (uvs[0].x - px[0]) * (uvs[2].y - px[1])) / area;
            let b2 = 1.0 - b0 - b1;
            if b0 < -0.02 || b1 < -0.02 || b2 < -0.02 {
                continue;
            }
            let cov = pixels[sy * aw + sx].a() as f32 / 255.0;
            if cov > best.map_or(0.0, |(_, c)| c) {
                best = Some(([b0, b1, b2], cov));
            }
        }
    }
    if best.is_none() {
        // A sub-pixel UV triangle can still cover part of an atlas pixel; sample its centroid.
        let u = (uvs[0].x + uvs[1].x + uvs[2].x) / 3.0;
        let v = (uvs[0].y + uvs[1].y + uvs[2].y) / 3.0;
        let sx = (u.floor() as i64).clamp(0, aw as i64 - 1) as usize;
        let sy = (v.floor() as i64).clamp(0, ah as i64 - 1) as usize;
        let cov = pixels[sy * aw + sx].a() as f32 / 255.0;
        if cov > 0.0 {
            best = Some(([1.0 / 3.0; 3], cov));
        }
    }
    best.filter(|(_, cov)| *cov > 0.0)
}

/// The atlas pixels the recovery scan may read while one label's mask is built; past it the
/// mask is declined and the label is painted plainly instead of with a hole in it.
const MAX_RECOVERY_PIXELS: usize = 1 << 20;

/// The atlas pixels one triangle's recovery scan would read.
fn uv_span_pixels(uvs: &[Pos2; 3], aw: usize, ah: usize) -> usize {
    let x0 = uvs.iter().map(|p| p.x).fold(f32::INFINITY, f32::min).floor().clamp(0.0, aw as f32) as usize;
    let x1 = uvs.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max).ceil().clamp(0.0, aw as f32) as usize;
    let y0 = uvs.iter().map(|p| p.y).fold(f32::INFINITY, f32::min).floor().clamp(0.0, ah as f32) as usize;
    let y1 = uvs.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max).ceil().clamp(0.0, ah as f32) as usize;
    x1.saturating_sub(x0) * y1.saturating_sub(y0)
}

/// Writes one barycentric ink sample at its output position, refusing positions outside the mask.
fn place_glyph_ink(alpha: &mut [f32], w: usize, h: usize, pts: &[Pos2; 3], b: [f32; 3], cov: f32) -> bool {
    let x = b[0] * pts[0].x + b[1] * pts[1].x + b[2] * pts[2].x;
    let y = b[0] * pts[0].y + b[1] * pts[1].y + b[2] * pts[2].y;
    if !x.is_finite() || !y.is_finite() || x < -0.5 || y < -0.5 || x > w as f32 + 0.5 || y > h as f32 + 0.5 {
        return false;
    }
    let xi = x.floor().clamp(0.0, w.saturating_sub(1) as f32) as usize;
    let yi = y.floor().clamp(0.0, h.saturating_sub(1) as f32) as usize;
    let i = yi * w + xi;
    if cov > alpha[i] {
        alpha[i] = cov;
    }
    cov > 0.0
}

/// Samples the galley's glyph quads out of egui's font atlas into a coverage mask.
fn glyph_mask(p: &Painter, galley: &Arc<egui::Galley>, top_left: Pos2, scale: f32) -> Option<(Mask, Pos2)> {
    let atlas = p.ctx().fonts(|f| f.image());
    let (aw, ah) = (atlas.size[0], atlas.size[1]);
    let ink = galley.mesh_bounds;
    let (ink_w, ink_h) =
        if ink.width() > 0.0 && ink.height() > 0.0 { (ink.width(), ink.height()) } else { (galley.rect.width(), galley.rect.height()) };
    let w = (ink_w * scale).ceil() as usize + 2;
    let h = (ink_h * scale).ceil() as usize + 2;
    if w == 0 || h == 0 || w * h > MAX_PIXELS || aw == 0 || ah == 0 {
        return None;
    }
    // Pixel (0,0) sits one mask pixel up-left of the ink bounds' top-left corner.
    let ink_min =
        if galley.mesh_bounds.width() > 0.0 && galley.mesh_bounds.height() > 0.0 { galley.mesh_bounds.min.to_vec2() } else { egui::Vec2::ZERO };
    let origin = top_left + ink_min - vec2(1.0 / scale, 1.0 / scale);
    let mut alpha = vec![0.0f32; w * h];
    let mut any = false;
    let mut recovery_budget = MAX_RECOVERY_PIXELS;
    for placed in &galley.rows {
        let mesh = &placed.row.visuals.mesh;
        for tri in mesh.indices.as_chunks::<3>().0 {
            let Some(v0) = mesh.vertices.get(tri[0] as usize) else { continue };
            let Some(v1) = mesh.vertices.get(tri[1] as usize) else { continue };
            let Some(v2) = mesh.vertices.get(tri[2] as usize) else { continue };
            let pts = [v0, v1, v2].map(|v| {
                let chart = top_left + placed.pos.to_vec2() + v.pos.to_vec2();
                let local = chart - origin;
                pos2(local.x * scale, local.y * scale)
            });
            let uvs = [v0, v1, v2].map(|v| v.uv);
            let min_x = pts.iter().map(|p| p.x).fold(f32::INFINITY, f32::min).floor().max(0.0) as usize;
            let max_x = pts.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max).ceil().clamp(0.0, w as f32) as usize;
            let min_y = pts.iter().map(|p| p.y).fold(f32::INFINITY, f32::min).floor().max(0.0) as usize;
            let max_y = pts.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max).ceil().clamp(0.0, h as f32) as usize;
            let area = (pts[1].x - pts[0].x) * (pts[2].y - pts[0].y) - (pts[2].x - pts[0].x) * (pts[1].y - pts[0].y);
            if area.abs() < 1e-6 {
                continue;
            }
            let mut tri_any = false;
            for y in min_y..max_y {
                for x in min_x..max_x {
                    let px = pos2(x as f32 + 0.5, y as f32 + 0.5);
                    let b0 = ((pts[1].x - px.x) * (pts[2].y - px.y) - (pts[2].x - px.x) * (pts[1].y - px.y)) / area;
                    let b1 = ((pts[2].x - px.x) * (pts[0].y - px.y) - (pts[0].x - px.x) * (pts[2].y - px.y)) / area;
                    let b2 = 1.0 - b0 - b1;
                    if b0 < -0.02 || b1 < -0.02 || b2 < -0.02 {
                        continue;
                    }
                    let uv = pos2(b0 * uvs[0].x + b1 * uvs[1].x + b2 * uvs[2].x, b0 * uvs[0].y + b1 * uvs[1].y + b2 * uvs[2].y);
                    // `galley.rows[*].row.visuals.mesh` stores raw atlas-pixel UVs; the pinned
                    // egui tessellator multiplies them by 1/atlas_size only when emitting shapes.
                    let sx = (uv.x.floor() as i64).clamp(0, aw as i64 - 1) as usize;
                    let sy = (uv.y.floor() as i64).clamp(0, ah as i64 - 1) as usize;
                    let cov = atlas.pixels[sy * aw + sx].a() as f32 / 255.0;
                    let i = y * w + x;
                    if cov > alpha[i] {
                        alpha[i] = cov;
                    }
                    any |= cov > 0.0;
                    tri_any |= cov > 0.0;
                }
            }
            // A triangle whose pixel centres sampled only transparency can still cover ink the
            // coarse sampling missed: recover it, so the mask never loses part of a glyph. The
            // scan is bounded; past the budget the mask is declined and the label is painted
            // plainly instead of with a hole in it.
            if !tri_any {
                let span = uv_span_pixels(&uvs, aw, ah);
                if span > recovery_budget {
                    return None;
                }
                recovery_budget -= span;
                if let Some((b, cov)) = atlas_ink_in_triangle(&uvs, &atlas.pixels, aw, ah)
                    && place_glyph_ink(&mut alpha, w, h, &pts, b, cov)
                {
                    any = true;
                }
            }
        }
    }
    // If per-triangle sampling found no ink, return no mask so the full label is painted as
    // plain text instead of showing only a single recovered sample.
    any.then_some((Mask { w, h, alpha }, origin))
}

/// The shadow offset in the layer's local coordinates: `draw_layer` applies the final rotation.
/// When the shadow follows the text, the configured direction is already local; otherwise the
/// text rotation must be removed so the final rotation cancels it exactly once.
fn shadow_xy(shadow: &ChartShadow, rotation: f32) -> (f32, f32) {
    let distance = shadow.distance.filter(|v| v.is_finite()).unwrap_or(0.0).max(0.0);
    let align = shadow.align.as_deref().map(|a| a.to_ascii_lowercase()).and_then(|a| match a.as_str() {
        "l" => Some(180.0),
        "t" => Some(270.0),
        "r" => Some(0.0),
        "b" => Some(90.0),
        "tl" => Some(225.0),
        "tr" => Some(315.0),
        "bl" => Some(135.0),
        "br" => Some(45.0),
        _ => None,
    });
    let degrees = align.unwrap_or_else(|| shadow.direction.filter(|v| v.is_finite()).unwrap_or(0.0));
    let rotation = if shadow.rotate_with_shape.unwrap_or(true) { 0.0 } else { rotation };
    let angle = degrees.to_radians() - rotation;
    (distance * angle.cos(), distance * angle.sin())
}

/// Whether a mask expanded by `border` stays inside the pixel budget, without allocating it.
fn within_mask_budget(w: usize, h: usize, border: usize) -> bool {
    let Some(grow) = border.checked_mul(2) else { return false };
    let (Some(w), Some(h)) = (w.checked_add(grow), h.checked_add(grow)) else { return false };
    w.checked_mul(h).is_some_and(|pixels| pixels <= MAX_PIXELS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn impulse(w: usize, h: usize, x: usize, y: usize) -> Mask {
        let mut alpha = vec![0.0; w * h];
        alpha[y * w + x] = 1.0;
        Mask { w, h, alpha }
    }

    #[test]
    fn blur_is_a_normalized_gaussian() {
        let mask = impulse(41, 41, 20, 20).blurred(2.0);
        let center = mask.alpha[20 * 41 + 20];
        let one = mask.alpha[20 * 41 + 21];
        let two = mask.alpha[20 * 41 + 22];
        assert!((one / center - (-1.0f32 / 8.0).exp()).abs() < 0.01);
        assert!((two / center - (-4.0f32 / 8.0).exp()).abs() < 0.01);
        let sum: f32 = mask.alpha.iter().sum();
        assert!((sum - 1.0).abs() < 0.02);
    }

    #[test]
    fn inner_shadow_darkens_the_edge_and_clears_the_middle() {
        let mut alpha = vec![1.0f32; 21 * 21];
        for y in 0..21 {
            for x in 0..21 {
                if x < 2 || y < 2 || x > 18 || y > 18 {
                    alpha[y * 21 + x] = 0.0;
                }
            }
        }
        let mask = Mask { w: 21, h: 21, alpha };
        let inner = mask.inner_shadow(2, 0, 2.0);
        assert!(inner.alpha[10 * 21 + 10] < 0.01, "clear interior");
        assert!(inner.alpha[10 * 21 + 2] > 0.2, "shadowed edge");
    }

    #[test]
    fn rgba_uses_the_configured_inner_shadow_color_and_opacity() {
        let mask = Mask { w: 1, h: 1, alpha: vec![1.0] };
        let shadow = Mask { w: 1, h: 1, alpha: vec![1.0] };
        let text = Color32::from_rgb(255, 0, 0);
        let ink: [u8; 4] = [0, 0, 0, 255];
        let image = mask.rgba(text, Some((&shadow, ink, 100)));
        assert_eq!(image.pixels[0], Color32::from_rgb(0, 0, 0), "a full black shadow replaces red text");
        let image = mask.rgba(text, Some((&shadow, ink, 0)));
        assert_eq!(image.pixels[0], text, "zero shadow opacity leaves text unchanged");
        let image = mask.rgba(text, Some((&shadow, ink, 50)));
        let pixel = image.pixels[0];
        assert_eq!(pixel.a(), 255, "the blend stays opaque");
        assert!(pixel.r() > 0 && pixel.r() < 255, "half shadow retains some red: {pixel:?}");
        let translucent_red: [u8; 4] = [255, 0, 0, 128];
        let image = mask.rgba(text, Some((&shadow, translucent_red, 100)));
        assert_eq!(image.pixels[0], text, "a translucent red shadow keeps red undiluted");
        let transparent: [u8; 4] = [0, 0, 0, 0];
        let image = mask.rgba(text, Some((&shadow, transparent, 100)));
        assert_eq!(image.pixels[0], text, "a transparent configured shadow leaves text unchanged");
        let translucent_text = Color32::from_rgba_unmultiplied(255, 0, 0, 128);
        let image = mask.rgba(translucent_text, None);
        assert_eq!(image.pixels[0], translucent_text, "no shadow leaves translucent text unchanged");
        let blue: [u8; 4] = [0, 0, 255, 255];
        let half = Mask { w: 1, h: 1, alpha: vec![0.5] };
        let image = mask.rgba(translucent_text, Some((&half, blue, 100)));
        assert_eq!(image.pixels[0], Color32::from_rgba_unmultiplied(128, 0, 128, 128), "a half-coverage shadow blends unmultiplied text channels");
    }

    #[test]
    fn shadow_offset_is_layer_local_for_rotated_text() {
        let mut shadow = ChartShadow { distance: Some(10.0), direction: Some(0.0), ..ChartShadow::default() };
        let rotation = std::f32::consts::FRAC_PI_2;
        let (x, y) = shadow_xy(&shadow, rotation);
        assert!((x - 10.0).abs() < 0.01 && y.abs() < 0.01, "a following shadow stays at 0° locally: {x},{y}");
        shadow.rotate_with_shape = Some(false);
        let (x, y) = shadow_xy(&shadow, rotation);
        assert!(x.abs() < 0.01 && (y + 10.0).abs() < 0.01, "a fixed shadow cancels the layer rotation: {x},{y}");
    }

    #[test]
    fn an_oversized_expansion_is_rejected_without_allocating() {
        assert!(within_mask_budget(32, 32, 8));
        assert!(!within_mask_budget(32, 32, 1_000_000));
        assert!(!within_mask_budget(usize::MAX, 1, 1));
    }

    #[test]
    fn repeated_paints_reuse_the_layer_before_convolution() {
        let ctx = egui::Context::default();
        let format = ChartTextFormat {
            effects: ChartEffects {
                inner_shadow: Some(ChartShadow {
                    color: Some([0, 0, 0, 255]),
                    alpha: Some(100),
                    blur: Some(2.0),
                    distance: Some(2.0),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        BLUR_CALLS.with(|calls| calls.set(0));
        let mut results = Vec::new();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let p = ui.painter().clone();
            let galley = p.layout_no_wrap("Shadow".into(), egui::FontId::proportional(20.0), Color32::WHITE);
            let at = pos2(20.0, 20.0);
            let first = paint(&p, &galley, at, at, 0.0, Color32::WHITE, &format, 1.0);
            let second = paint(&p, &galley, at, at, 0.0, Color32::WHITE, &format, 1.0);
            results.push((first, second));
        });
        out.textures_delta.clear();
        assert_eq!(results, vec![(true, true)], "the effects paint");
        assert_eq!(BLUR_CALLS.with(|calls| calls.get()), 1, "the second paint reuses the cached layer without blurring again");
    }

    #[test]
    fn an_individually_oversized_blur_renders_at_a_bounded_scale_and_caches() {
        let format = ChartTextFormat {
            effects: ChartEffects { blur: Some(gridcraft_engine::model::ChartBlur { radius: 90.0 }), ..Default::default() },
            ..Default::default()
        };
        let ctx = egui::Context::default();
        BLUR_CALLS.with(|calls| calls.set(0));
        let mut results = Vec::new();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let p = ui.painter().clone();
            let galley = p.layout_no_wrap("Hi".into(), egui::FontId::proportional(20.0), Color32::WHITE);
            let at = pos2(20.0, 20.0);
            let first = paint(&p, &galley, at, at, 0.0, Color32::WHITE, &format, 1.0);
            let second = paint(&p, &galley, at, at, 0.0, Color32::WHITE, &format, 1.0);
            results.push((first, second));
        });
        out.textures_delta.clear();
        assert_eq!(results, vec![(true, true)], "the oversized blur paints at a bounded resolution instead of staying plain");
        assert_eq!(BLUR_CALLS.with(|calls| calls.get()), 1, "the second paint reuses the cached layer");
    }

    #[test]
    fn a_narrow_label_keeps_a_covered_mask_at_the_coarsest_scale() {
        let ctx = egui::Context::default();
        let mut mask = None;
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let p = ui.painter().clone();
            let galley = p.layout_no_wrap(".".into(), egui::FontId::proportional(20.0), Color32::WHITE);
            mask = glyph_mask(&p, &galley, Pos2::ZERO, MIN_SCALE);
        });
        out.textures_delta.clear();
        let (mask, _) = mask.expect("a narrow label still produces a mask at the coarsest density");
        assert!(mask.alpha.iter().any(|&alpha| alpha > 0.0), "non-empty ink keeps at least one covered sample");
    }

    #[test]
    fn a_multi_glyph_label_keeps_coverage_at_each_glyph_position() {
        let ctx = egui::Context::default();
        let mut mask = None;
        let mut glyphs: Vec<(char, f32, f32)> = Vec::new();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let p = ui.painter().clone();
            // The two glyphs are far apart, so each glyph's column window holds only its own
            // coverage: the assertion below cannot be satisfied by the other glyph's ink.
            let galley = p.layout_no_wrap("A        B".into(), egui::FontId::proportional(200.0), Color32::WHITE);
            if let Some((m, origin)) = glyph_mask(&p, &galley, Pos2::ZERO, MIN_SCALE) {
                for placed in &galley.rows {
                    for glyph in &placed.row.glyphs {
                        if !glyph.chr.is_whitespace() {
                            glyphs.push((glyph.chr, placed.pos.x + glyph.pos.x - origin.x, glyph.advance_width));
                        }
                    }
                }
                mask = Some(m);
            }
        });
        out.textures_delta.clear();
        let mask = mask.expect("a multi-glyph label keeps its mask at the coarsest density");
        assert_eq!(glyphs.len(), 2, "both glyphs of the run are laid out");
        let windows: Vec<(i32, i32)> =
            glyphs.iter().map(|(_, x, advance)| ((x * MIN_SCALE).floor() as i32 - 1, ((x + advance) * MIN_SCALE).ceil() as i32 + 1)).collect();
        assert!(windows[0].1 <= windows[1].0, "the glyphs' column windows do not overlap, so each check sees only its own ink: {windows:?}");
        for ((chr, _, _), (lo, hi)) in glyphs.into_iter().zip(windows) {
            let covered = (lo.max(0)..hi.min(mask.w as i32)).any(|x| {
                let x = x as usize;
                (0..mask.h).any(|y| mask.alpha[y * mask.w + x] > 0.0)
            });
            assert!(covered, "glyph {chr:?} keeps covered mask samples in its own column range");
        }
    }

    #[test]
    fn labels_beyond_the_cache_size_stay_stable_across_identical_frames() {
        let ctx = egui::Context::default();
        let mut frames: Vec<Vec<bool>> = Vec::new();
        for _ in 0..4 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let p = ui.painter().clone();
                let frame = p.ctx().cumulative_frame_nr();
                let mut drawn = Vec::new();
                for i in 0..65u64 {
                    let key = 0x5a00 + i;
                    if cached_layers(&p, key, frame).is_some() {
                        drawn.push(true);
                    } else if spend_frame_budget(&p, frame, 2_070_000) {
                        store_cached_layers(&p, key, Vec::new(), 0, 2_070_000, frame);
                        drawn.push(true);
                    } else {
                        drawn.push(false);
                    }
                }
                frames.push(drawn);
            });
            out.textures_delta.clear();
        }
        assert!(
            frames[1].iter().zip(&frames[2]).all(|(first, next)| !*first || *next),
            "a label drawn with its effect is not rejected on the next identical frame"
        );
        assert_eq!(frames[2], frames[3], "identical frames draw the same labels with effects");
        assert!(frames[2].iter().any(|drawn| *drawn), "effects paint");
    }

    #[test]
    fn previous_frame_layers_are_not_evicted_before_the_frame_visits_they_might_be_used() {
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let p = ui.painter().clone();
            let frame = p.ctx().cumulative_frame_nr();
            for key in 0..CACHE_SIZE as u64 {
                store_cached_layers(&p, key, Vec::new(), 0, 0, frame);
            }
        });
        out.textures_delta.clear();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let p = ui.painter().clone();
            let frame = p.ctx().cumulative_frame_nr();
            store_cached_layers(&p, 100, Vec::new(), 0, 0, frame);
            assert!(
                (0..CACHE_SIZE as u64).all(|key| cached_layers(&p, key, frame).is_some()),
                "last frame's layers stay cached for the rest of this frame"
            );
            assert!(cached_layers(&p, 100, frame).is_none(), "a new layer does not evict a previous-frame layer");
        });
        out.textures_delta.clear();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let p = ui.painter().clone();
            let frame = p.ctx().cumulative_frame_nr();
            store_cached_layers(&p, 100, Vec::new(), 0, 0, frame);
        });
        out.textures_delta.clear();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let p = ui.painter().clone();
            let frame = p.ctx().cumulative_frame_nr();
            store_cached_layers(&p, 100, Vec::new(), 0, 0, frame);
            assert!(cached_layers(&p, 100, frame).is_some(), "a layer untouched for a full frame is reclaimable");
        });
        out.textures_delta.clear();
    }

    #[test]
    fn mixed_cost_labels_stay_stable_when_a_large_label_is_admitted() {
        let ctx = egui::Context::default();
        let specs: Vec<(u64, u64)> =
            vec![(0x6b01, 2_000_000), (0x6b02, 63_000_000), (0x6b03, 1_500_000)].into_iter().chain((0..30).map(|i| (0x6b10 + i, 100_000))).collect();
        let mut frames: Vec<Vec<bool>> = Vec::new();
        for _ in 0..4 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let p = ui.painter().clone();
                let frame = p.ctx().cumulative_frame_nr();
                let mut drawn = Vec::new();
                for (key, work) in &specs {
                    if cached_layers(&p, *key, frame).is_some() {
                        drawn.push(true);
                    } else if spend_frame_budget(&p, frame, *work) {
                        store_cached_layers(&p, *key, Vec::new(), 0, *work, frame);
                        drawn.push(true);
                    } else {
                        drawn.push(false);
                    }
                }
                frames.push(drawn);
            });
            out.textures_delta.clear();
        }
        assert!(frames[1].iter().all(|drawn| *drawn), "every mixed-cost label draws with its effect once the cache warmed: {:?}", frames[1]);
        assert_eq!(frames[1], frames[2], "admitted large labels do not evict a cheaper label before it is visited");
        assert_eq!(frames[2], frames[3], "identical mixed-cost frames draw the same labels");
    }

    #[test]
    fn mixed_cost_label_drawn_without_a_cache_slot_keeps_its_effect() {
        // A (2M), E (63M), 31 cheap labels (0.1M) fill the cache, then L (1.5M) draws without a
        // slot. L's budget must stay reserved on the next frame so E (rejected before) cannot
        // crowd it out.
        let ctx = egui::Context::default();
        let mut specs: Vec<(u64, u64)> = vec![(0x6c01, 2_000_000), (0x6c02, 63_000_000)];
        specs.extend((0..31).map(|i| (0x6c10 + i, 100_000)));
        specs.push((0x6c03, 1_500_000));
        let l_index = specs.len() - 1;
        let e_index = 1;
        let mut frames: Vec<Vec<bool>> = Vec::new();
        for _ in 0..4 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let p = ui.painter().clone();
                let frame = p.ctx().cumulative_frame_nr();
                let mut drawn = Vec::new();
                for (key, work) in &specs {
                    if cached_layers(&p, *key, frame).is_some() {
                        drawn.push(true);
                    } else if spend_frame_budget(&p, frame, *work) {
                        store_cached_layers(&p, *key, Vec::new(), 0, *work, frame);
                        drawn.push(true);
                    } else {
                        drawn.push(false);
                    }
                }
                frames.push(drawn);
            });
            out.textures_delta.clear();
        }
        assert_eq!(frames[0], frames[1], "the label drawn without a cache slot keeps its effect on the next frame");
        assert_eq!(frames[1], frames[2], "identical frames draw the same label set");
        assert_eq!(frames[2], frames[3], "identical frames draw the same label set");
        assert!(frames.iter().all(|frame| frame[l_index]), "L keeps its effect");
        assert!(frames.iter().all(|frame| !frame[e_index]), "E stays rejected while L is reserved");
    }

    #[test]
    fn duplicate_uncached_labels_keep_their_own_reservation() {
        // Two identical labels L share a key and each need w; X needs x; a new label Y appears on
        // the next frame. Per-occurrence reservations keep both L effects drawn and reject Y.
        let ctx = egui::Context::default();
        let (l, x, y, w, xw, yw) = (0x6d01u64, 0x6d02u64, 0x6d03u64, 20_000_000u64, 10_000_000u64, 20_000_000u64);
        let oversized = MAX_CACHE_PIXELS + 1;
        let mut frames: Vec<Vec<bool>> = Vec::new();
        for frame_index in 0..3 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let p = ui.painter().clone();
                let frame = p.ctx().cumulative_frame_nr();
                let specs: &[(u64, u64)] = if frame_index == 0 { &[(l, w), (l, w), (x, xw)] } else { &[(l, w), (y, yw), (l, w), (x, xw)] };
                let mut drawn = Vec::new();
                for (key, work) in specs {
                    if cached_layers(&p, *key, frame).is_some() {
                        drawn.push(true);
                    } else if spend_frame_budget(&p, frame, *work) {
                        store_cached_layers(&p, *key, Vec::new(), oversized, *work, frame);
                        drawn.push(true);
                    } else {
                        drawn.push(false);
                    }
                }
                frames.push(drawn);
            });
            out.textures_delta.clear();
        }
        assert_eq!(frames[0], vec![true, true, true], "both identical labels and X draw on the first frame");
        assert_eq!(
            frames[1],
            vec![true, false, true, true],
            "the second identical label keeps its reserved budget while the new label stays rejected"
        );
        assert_eq!(frames[2], frames[1], "identical frames draw the same labels with effects");
    }

    #[test]
    fn fit_effect_scale_accounts_for_the_enlarged_reflection() {
        let effects = ChartEffects {
            reflection: Some(ChartReflection { size_y: Some(100.0), distance: Some(100.0), ..Default::default() }),
            ..Default::default()
        };
        let pad = effect_padding(&effects);
        assert_eq!(pad, 2.0, "the reflection distance moves the layer during placement and adds no mask padding");
        let (scale, border, _) = fit_effect_scale(&effects, 40.0, 40.0, pad, 4.0, 4.0).expect("a bounded density exists");
        assert_eq!(scale, 4.0, "a large reflection distance no longer lowers the source mask density: {scale}");
        let glyph_w = (40.0 * scale).ceil() as usize + 2;
        let glyph_h = (40.0 * scale).ceil() as usize + 2;
        let (w, _, out_w, out_h) = reflection_dims(glyph_w, glyph_h, border, &effects).expect("reflection dims");
        assert!(out_w * out_h <= MAX_PIXELS, "the reflection mask fits the mask pixel budget");
        let base_pixels = w * (glyph_h + border * 2);
        assert!(base_pixels + out_w * out_h <= MAX_CACHE_PIXELS, "base plus reflection fit the cache budget");
    }

    #[test]
    fn zero_height_reflection_contributes_no_padding() {
        let flat = ChartEffects {
            reflection: Some(ChartReflection { size_y: Some(0.0), blur: Some(90.0), distance: Some(100.0), ..Default::default() }),
            ..Default::default()
        };
        assert_eq!(effect_padding(&flat), effect_padding(&ChartEffects::default()), "a zero-height reflection adds no mask padding");
        let default_size = ChartEffects {
            reflection: Some(ChartReflection { blur: Some(90.0), distance: Some(100.0), ..Default::default() }),
            ..Default::default()
        };
        assert_eq!(effect_padding(&default_size), 2.0 * 90.0 + 2.0, "missing size_y renders at 100% and keeps its blur padding only");
    }

    #[test]
    fn reflection_reuses_the_processed_padding_and_keeps_glyph_bounds() {
        // border = 10, scale = zoom = 1, size_y = 100%: the processed mask already carries the
        // border; the reflection adds only the unscaled margin for its own blur and keeps the
        // glyph bottom at text_rect.bottom() + distance.
        let processed = Mask { w: 30, h: 40, alpha: vec![1.0; 30 * 40] };
        let reflection = ChartReflection { size_y: Some(100.0), distance: Some(10.0), ..Default::default() };
        let layer_origin = pos2(0.0, 0.0);
        let glyph_origin = pos2(10.0, 10.0);
        let text_rect = Rect::from_min_size(glyph_origin, vec2(10.0, 20.0));
        let layer = reflection_layer(&processed, layer_origin, text_rect, &reflection, Color32::WHITE, None, 1.0, 1.0, 10).expect("reflection layer");
        assert_eq!(layer.rect.left(), layer_origin.x - 10.0, "content keeps the padded left edge");
        assert_eq!(layer.rect.width(), 50.0, "processed width plus one unscaled blur margin");
        assert_eq!(layer.rect.height(), 60.0, "processed height plus the unscaled blur margins");
        let mapped_glyph_bottom = layer.rect.top() + 20.0;
        assert!((mapped_glyph_bottom - (text_rect.bottom() + 10.0)).abs() < 1e-3, "glyph bottom maps to the reflection start: {mapped_glyph_bottom}");
    }

    #[test]
    fn reflection_keeps_processed_blur_coverage_in_the_padding() {
        // Visible coverage lives only in the bottom padding rows of the processed mask (a text
        // blur reaching outside the glyph); mirrored to the top of the reflection where the fade
        // is still at its start alpha, the 100% reflection keeps it instead of clearing margins.
        let mut alpha = vec![0.0f32; 10 * 20];
        for row in 15..20 {
            for col in 0..10 {
                alpha[row * 10 + col] = 1.0;
            }
        }
        let processed = Mask { w: 10, h: 20, alpha };
        let reflection = ChartReflection { size_y: Some(100.0), ..Default::default() };
        let text_rect = Rect::from_min_size(pos2(5.0, 5.0), vec2(0.0, 10.0));
        let layer =
            reflection_layer(&processed, pos2(0.0, 0.0), text_rect, &reflection, Color32::WHITE, None, 1.0, 1.0, 5).expect("reflection layer");
        assert!(layer.image.pixels.iter().any(|pixel| pixel.a() > 0), "reflected blur padding keeps visible coverage");
    }

    #[test]
    fn reflection_downsampling_keeps_glyph_interior_coverage() {
        // A 12-row glyph mask padded by 10 rows: at 20% only six content rows remain, and the one
        // visible interior row must still contribute instead of being skipped by point sampling.
        let mut alpha = vec![0.0f32; 12 * 32];
        for col in 0..12 {
            alpha[16 * 12 + col] = 1.0;
        }
        let processed = Mask { w: 12, h: 32, alpha };
        let reflection = ChartReflection { size_y: Some(20.0), ..Default::default() };
        let text_rect = Rect::from_min_size(pos2(10.0, 10.0), vec2(12.0, 12.0));
        let layer =
            reflection_layer(&processed, pos2(0.0, 0.0), text_rect, &reflection, Color32::WHITE, None, 1.0, 1.0, 10).expect("reflection layer");
        assert!(layer.image.pixels.iter().any(|pixel| pixel.a() > 0), "area sampling preserves the glyph interior");
    }

    #[test]
    fn zero_height_reflection_charges_no_work() {
        let baseline = effect_work(&ChartEffects::default(), 8, 10, 10, 1.0, 1.0);
        let flat =
            ChartEffects { reflection: Some(ChartReflection { size_y: Some(0.0), blur: Some(90.0), ..Default::default() }), ..Default::default() };
        assert_eq!(effect_work(&flat, 8, 10, 10, 1.0, 1.0), baseline, "a zero-height reflection costs nothing");
    }

    #[test]
    fn a_compressed_reflection_keeps_its_blur_margin() {
        // size_y = 25%: the mirrored content is five rows, but the transparent margin stays ten
        // rows so the reflection blur still has room.
        let processed = Mask { w: 30, h: 40, alpha: vec![1.0; 30 * 40] };
        let reflection = ChartReflection { size_y: Some(25.0), distance: Some(10.0), blur: Some(4.0), ..Default::default() };
        let layer_origin = pos2(0.0, 0.0);
        let glyph_origin = pos2(10.0, 10.0);
        let text_rect = Rect::from_min_size(glyph_origin, vec2(10.0, 20.0));
        let layer = reflection_layer(&processed, layer_origin, text_rect, &reflection, Color32::WHITE, None, 1.0, 1.0, 10).expect("reflection layer");
        // 40 processed rows at 25% is 10 content rows; the margin stays 10 rows on each side.
        assert_eq!(layer.rect.height(), 30.0, "ten content rows plus the unscaled ten-row margins");
        assert!(
            (layer.rect.top() + 12.5 - (text_rect.bottom() + 10.0)).abs() < 1e-3,
            "the glyph bottom lands at the reflection start: {}",
            layer.rect.top()
        );
    }

    #[test]
    fn the_frame_budget_bounds_convolution_work() {
        let light = ChartEffects { inner_shadow: Some(ChartShadow { blur: Some(1.0), ..Default::default() }), ..Default::default() };
        let heavy = ChartEffects { inner_shadow: Some(ChartShadow { blur: Some(80.0), ..Default::default() }), ..Default::default() };
        let light_work = effect_work(&light, 120, 30, 20, 1.0, 1.0);
        let heavy_work = effect_work(&heavy, 120, 30, 20, 1.0, 1.0);
        assert!(heavy_work > light_work * 10, "a wide blur costs more: {heavy_work} vs {light_work}");
        assert!(fits_frame_budget(0, light_work));
        assert!(!fits_frame_budget(MAX_FRAME_WORK - light_work + 1, light_work));
        assert!(!fits_frame_budget(0, u64::MAX), "overflow is rejected");
    }

    #[test]
    fn reflection_keeps_the_inner_shadow_colour() {
        let processed = Mask { w: 4, h: 4, alpha: vec![1.0; 16] };
        let shadow = Mask { w: 4, h: 4, alpha: vec![1.0; 16] };
        let reflection = ChartReflection { size_y: Some(100.0), ..Default::default() };
        let text_rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(4.0, 4.0));
        let red = Color32::from_rgba_unmultiplied(255, 0, 0, 255);
        let layer = reflection_layer(&processed, pos2(0.0, 0.0), text_rect, &reflection, red, Some((&shadow, [0, 0, 0, 255], 100)), 1.0, 1.0, 0)
            .expect("reflection layer");
        let visible: Vec<_> = layer.image.pixels.iter().filter(|p| p.a() > 0).collect();
        assert!(!visible.is_empty(), "the reflection draws");
        assert!(
            visible.iter().all(|p| p.to_srgba_unmultiplied()[..3] == [0, 0, 0]),
            "the reflection mirrors the inner-shadow colour: {:?}",
            visible.iter().map(|p| p.to_srgba_unmultiplied()).collect::<Vec<_>>()
        );
        // Gray text without a shadow keeps its own channel value in the reflection.
        let gray = Color32::from_rgba_unmultiplied(64, 64, 64, 255);
        let layer = reflection_layer(&processed, pos2(0.0, 0.0), text_rect, &reflection, gray, None, 1.0, 1.0, 0).expect("reflection layer");
        let visible: Vec<_> = layer.image.pixels.iter().filter(|p| p.a() > 0).collect();
        assert!(
            visible.iter().all(|p| p.to_srgba_unmultiplied()[..3] == [64, 64, 64]),
            "the reflection keeps the text colour: {:?}",
            visible.iter().map(|p| p.to_srgba_unmultiplied()).collect::<Vec<_>>()
        );
    }
}
