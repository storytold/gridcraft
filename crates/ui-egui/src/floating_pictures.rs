//! Floating pictures (Insert › Pictures) as textures: decoded to the size they are drawn on
//! screen, and kept in a cache per egui context that is bounded by bytes. The cache used to be
//! process-wide, with no limit, decoding every picture at full size and keeping it until the app
//! closed, after its workbook was closed too.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::TextureHandle;
use gridcraft_engine::model::Image;

/// Larger pictures are not decoded: the header is read first, so nothing is allocated for them.
const MAX_SIDE: u32 = 16_384;
const MAX_PIXELS: u64 = 64_000_000;
const MAX_DECODE_BYTES: u64 = 512 * 1024 * 1024;
/// Cap on `imageops::resize`'s `width × new_height × 16` f32 work buffer; larger resamples fall
/// back to `imageops::thumbnail` instead of spiking memory.
const MAX_RESIZE_WORK_BYTES: u64 = 64 * 1024 * 1024;
/// Cap on each axis's reduction factor per `imageops::thumbnail` pass so a sampling block
/// (≤ 257 × 257 pixels) never overflows `image`'s `u32` channel sums (max `255 * n + n / 2`).
const MAX_THUMBNAIL_STEP: u32 = 256;
/// A texture is never wider or taller than this (nor than the GPU allows).
const MAX_TEXTURE_SIDE: u32 = 4096;
/// The smallest bucket side while growing, so zooming in decodes only at bucket crossings.
const MIN_TEXTURE_SIDE: u32 = 64;
/// Seconds a picture's drawn pixel size must stay steady before a cached bucket/oversized texture
/// is resampled to the exact drawn size.
const SETTLE_SECONDS: f64 = 0.2;
/// Pictures drawn in the last frame stay whatever this says, so none turns into a placeholder;
/// the others are dropped, least recently drawn first, to keep the cache under it.
const MAX_CACHE_BYTES: usize = 128 * 1024 * 1024;
const MAX_CACHE_ITEMS: usize = 4096;

/// A picture: its workbook, its object id there, its size in bytes, and the viewport drawing it
/// (object ids are per workbook, and two windows on one workbook can be at different zooms).
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct Key {
    doc: u64,
    id: u32,
    len: usize,
    viewport: egui::ViewportId,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<Key, Entry>,
    bytes: usize,
    /// The open workbooks when the cache was last pruned.
    docs: Vec<u64>,
    /// Shared eviction clock across all viewports so cross-viewport LRU eviction compares entries
    /// on one scale even when a child viewport starts its own frame counter at zero.
    clock: u64,
    /// Last seen `(viewport, viewport_frame)` so calls within one viewport frame share a tick.
    last_frame: Option<(egui::ViewportId, u64)>,
}

struct Entry {
    /// `None` when the picture can't be decoded: kept, so it isn't tried again every frame.
    texture: Option<TextureHandle>,
    bytes: usize,
    /// Source dimensions `[w, h]`, or `[0, 0]` when undecodable.
    source: [u32; 2],
    /// Last requested size `[w, h]` in physical pixels.
    want: [u32; 2],
    /// `ctx.input(|i| i.time)` when `want` last changed.
    since: f64,
    /// `Cache::clock` when this entry was last drawn (comparable across viewports).
    used: u64,
    /// `ctx.cumulative_frame_nr()` of `key.viewport` when this entry was last drawn.
    frame: u64,
}

impl Cache {
    /// Drops the pictures of workbooks that are no longer open.
    fn forget_closed(&mut self, open: &[u64]) {
        if self.docs == open {
            return;
        }
        self.entries.retain(|key, entry| {
            let keep = open.contains(&key.doc);
            if !keep {
                self.bytes = self.bytes.saturating_sub(entry.bytes);
            }
            keep
        });
        self.docs = open.to_vec();
    }

    /// Advances the shared eviction clock whenever `viewport` moves to a new frame or another
    /// viewport paints, keeping calls within a single viewport frame on the same tick.
    fn advance_clock(&mut self, viewport: egui::ViewportId, vp_frame: u64) -> u64 {
        match self.last_frame {
            Some((prev_vp, prev_frame)) if prev_vp == viewport => {
                if vp_frame > prev_frame {
                    self.clock = self.clock.saturating_add(vp_frame - prev_frame);
                    self.last_frame = Some((viewport, vp_frame));
                } else if vp_frame < prev_frame {
                    self.clock = self.clock.saturating_add(1);
                    self.last_frame = Some((viewport, vp_frame));
                }
            }
            Some(_) => {
                self.clock = self.clock.saturating_add(1);
                self.last_frame = Some((viewport, vp_frame));
            }
            None => {
                self.last_frame = Some((viewport, vp_frame));
            }
        }
        self.clock
    }

    /// The texture for picture `key` drawn at `want` (`[width, height]`) physical pixels.
    fn texture(&mut self, ctx: &egui::Context, key: Key, data: &[u8], want: [u32; 2]) -> Option<TextureHandle> {
        self.texture_at(ctx, key, data, want, ctx.cumulative_frame_nr())
    }

    fn texture_at(&mut self, ctx: &egui::Context, key: Key, data: &[u8], want: [u32; 2], vp_frame: u64) -> Option<TextureHandle> {
        let tick = self.advance_clock(key.viewport, vp_frame);
        let (now, gpu_max) = ctx.input(|i| (i.time, i.max_texture_side));
        let max_side = MAX_TEXTURE_SIDE.min(u32::try_from(gpu_max).unwrap_or(u32::MAX)).max(1);
        let want = [want[0].max(1), want[1].max(1)];

        // Decide whether the cached texture can be reused, or what size to decode next.
        let plan = if let Some(entry) = self.entries.get_mut(&key) {
            entry.used = tick;
            entry.frame = vp_frame;
            let tex = entry.texture.as_ref()?;
            if entry.want != want {
                entry.want = want;
                entry.since = now;
            }
            let target = target_size(want, entry.source, max_side);
            let [hw, hh] = tex.size();
            let have = [hw as u32, hh as u32];
            if have == target {
                return Some(tex.clone());
            }
            if have[0] >= target[0] && have[1] >= target[1] {
                let elapsed = (now - entry.since).max(0.0);
                if elapsed < SETTLE_SECONDS {
                    ctx.request_repaint_after(Duration::from_secs_f64(SETTLE_SECONDS - elapsed));
                    return Some(tex.clone());
                }
                // Steady past SETTLE_SECONDS: refine to exact target size.
                DecodePlan::Resample { want: entry.want, since: entry.since, size: target, fine: true }
            } else {
                // Growing past the cached texture: decode by per-axis bucket so smooth zoom/drag
                // only decodes at bucket crossings, then refine to exact target once steady.
                let bucket = [
                    texture_side(want[0], gpu_max).min(entry.source[0]).min(max_side).max(1),
                    texture_side(want[1], gpu_max).min(entry.source[1]).min(max_side).max(1),
                ];
                let fine = bucket == target;
                DecodePlan::Resample { want: entry.want, since: entry.since, size: bucket, fine }
            }
        } else {
            DecodePlan::FirstSight
        };

        // Remove any previous entry before decoding/evicting so its bytes are freed first.
        let previous = self.entries.remove(&key);
        if let Some(old) = &previous {
            self.bytes = self.bytes.saturating_sub(old.bytes);
        }

        let (source, want, since, target, decode_size, decoded) = match plan {
            DecodePlan::FirstSight => match dimensions(data) {
                Some((format, source)) => {
                    let target = target_size(want, source, max_side);
                    let decoded = decode(data, format, target, true);
                    (source, want, now, target, target, decoded)
                }
                None => ([0, 0], want, now, [0, 0], [0, 0], None),
            },
            DecodePlan::Resample { want, since, size, fine } => match dimensions(data) {
                Some((format, source)) => {
                    let target = target_size(want, source, max_side);
                    let size = [size[0].min(source[0]).min(max_side).max(1), size[1].min(source[1]).min(max_side).max(1)];
                    let decoded = decode(data, format, size, fine && size == target);
                    (source, want, since, target, size, decoded)
                }
                None => ([0, 0], want, since, [0, 0], [0, 0], None),
            },
        };
        // If a resample failed unexpectedly, keep the previous working texture instead of
        // replacing it with a permanent placeholder.
        if decoded.is_none()
            && let Some(old) = previous
            && old.texture.is_some()
        {
            let tex = old.texture.clone();
            self.bytes = self.bytes.saturating_add(old.bytes);
            self.entries.insert(key, old);
            return tex;
        }

        let bytes = decoded.as_ref().map_or(0, |image| image.pixels.len().saturating_mul(4));
        while self.entries.len() >= MAX_CACHE_ITEMS || self.bytes.saturating_add(bytes) > MAX_CACHE_BYTES {
            let oldest = self
                .entries
                .iter()
                .filter(|(k, e)| {
                    if k.viewport == key.viewport {
                        e.frame > vp_frame || e.frame.saturating_add(1) < vp_frame
                    } else {
                        e.used.saturating_add(1) < tick
                    }
                })
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| *k);
            let Some(oldest) = oldest else { break };
            if let Some(entry) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(entry.bytes);
            }
        }
        let texture = decoded.map(|image| ctx.load_texture(format!("img{}", key.id), image, egui::TextureOptions::LINEAR));
        if texture.is_some() && decode_size != target {
            ctx.request_repaint_after(Duration::from_secs_f64(SETTLE_SECONDS));
        }
        // Eviction only frees entries used before this frame, so a workbook covered in same-frame
        // pictures can leave the cache unable to make room. Then draw the texture without
        // retaining it: the handle is dropped at the end of the frame and the GPU memory goes
        // with it, instead of the budget being outflanked (finding: cache admission).
        if self.entries.len() >= MAX_CACHE_ITEMS || self.bytes.saturating_add(bytes) > MAX_CACHE_BYTES {
            return texture;
        }
        self.bytes = self.bytes.saturating_add(bytes);
        self.entries.insert(key, Entry { texture: texture.clone(), bytes, source, want, since, used: tick, frame: vp_frame });
        texture
    }
}

enum DecodePlan {
    FirstSight,
    Resample { want: [u32; 2], since: f64, size: [u32; 2], fine: bool },
}

/// Target texture dimensions: never upsample past `source` and never exceed `max_side`.
fn target_size(want: [u32; 2], source: [u32; 2], max_side: u32) -> [u32; 2] {
    [want[0].clamp(1, source[0].min(max_side).max(1)), want[1].clamp(1, source[1].min(max_side).max(1))]
}

/// The texture side for a picture axis drawn `want` pixels long while growing: the next power of
/// two or three quarters of one (…, 768, 1024, 1536, 2048), so zooming in decodes it again only
/// at every half or third larger, within the smallest and largest sides allowed.
fn texture_side(want: u32, gpu_max: usize) -> u32 {
    let max = MAX_TEXTURE_SIDE.min(u32::try_from(gpu_max).unwrap_or(u32::MAX)).max(1);
    let want = want.max(MIN_TEXTURE_SIDE);
    let Some(p) = want.checked_next_power_of_two() else { return max };
    let side = if want <= p / 4 * 3 { p / 4 * 3 } else { p };
    side.min(max)
}

/// Validates a picture's format and header dimensions without decoding its pixels.
fn dimensions(data: &[u8]) -> Option<(image::ImageFormat, [u32; 2])> {
    let format = image::guess_format(data).ok()?;
    let (w, h) = image::ImageReader::with_format(Cursor::new(data), format).into_dimensions().ok()?;
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return None;
    }
    Some((format, [w, h]))
}

/// Shrinks `rgba` to `(dst_w, dst_h)` through bounded `imageops::thumbnail` stages so no single
/// sampling block overflows `image`'s `u32` channel accumulator.
fn thumbnail_bounded(mut rgba: image::RgbaImage, dst_w: u32, dst_h: u32) -> image::RgbaImage {
    let dst_w = dst_w.max(1);
    let dst_h = dst_h.max(1);
    if rgba.width() == 0 || rgba.height() == 0 {
        return image::imageops::thumbnail(&rgba, dst_w, dst_h);
    }
    while rgba.width() != dst_w || rgba.height() != dst_h {
        let next_w = rgba.width().div_ceil(MAX_THUMBNAIL_STEP).max(dst_w);
        let next_h = rgba.height().div_ceil(MAX_THUMBNAIL_STEP).max(dst_h);
        rgba = image::imageops::thumbnail(&rgba, next_w, next_h);
    }
    rgba
}

/// Decodes a picture and downscales it to `size` (`[w, h]`) in premultiplied RGBA.
///
/// Premultiplying before resampling keeps transparent pixels from bleeding hidden RGB values into
/// semi-transparent edges. When `fine` is true and the intermediate f32 work buffer fits within
/// [`MAX_RESIZE_WORK_BYTES`], an integer box reduction is followed by a Catmull-Rom pass for the
/// remaining sub-2× factor; larger resamples fall back to `imageops::thumbnail`.
fn decode(data: &[u8], format: image::ImageFormat, size: [u32; 2], fine: bool) -> Option<egui::ColorImage> {
    let mut reader = image::ImageReader::with_format(Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let picture = reader.decode().ok()?;
    let mut rgba = picture.into_rgba8();
    for px in rgba.pixels_mut() {
        let [r, g, b, a] = egui::Color32::from_rgba_unmultiplied(px[0], px[1], px[2], px[3]).to_array();
        *px = image::Rgba([r, g, b, a]);
    }
    let dst = [size[0].max(1), size[1].max(1)];
    if [rgba.width(), rgba.height()] != dst {
        let kx = (rgba.width() / dst[0]).max(1);
        let ky = (rgba.height() / dst[1]).max(1);
        if kx > 1 || ky > 1 {
            let mid_w = rgba.width().div_ceil(kx).max(dst[0]);
            let mid_h = rgba.height().div_ceil(ky).max(dst[1]);
            rgba = thumbnail_bounded(rgba, mid_w, mid_h);
        }
        if [rgba.width(), rgba.height()] != dst {
            let work_bytes = u64::from(rgba.width()).saturating_mul(u64::from(dst[1])).saturating_mul(16);
            if fine && work_bytes <= MAX_RESIZE_WORK_BYTES {
                rgba = image::imageops::resize(&rgba, dst[0], dst[1], image::imageops::FilterType::CatmullRom);
                // Catmull-Rom can overshoot slightly; restore the premultiplied invariant (`rgb <= a`).
                for px in rgba.pixels_mut() {
                    let a = px[3];
                    px[0] = px[0].min(a);
                    px[1] = px[1].min(a);
                    px[2] = px[2].min(a);
                }
            } else {
                rgba = thumbnail_bounded(rgba, dst[0], dst[1]);
            }
        }
    }
    Some(egui::ColorImage::from_rgba_premultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}

/// Snaps `rect` to whole physical pixels for painting: size is rounded first (at least 1 px per
/// axis) so scrolling never shimmers the pixel size by ±1, then the top-left corner is rounded.
/// Non-finite or empty rects and non-positive `ppp` are returned unchanged.
pub(crate) fn snapped(rect: egui::Rect, ppp: f32) -> egui::Rect {
    if !ppp.is_finite() || ppp <= 0.0 || !rect.is_finite() || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return rect;
    }
    let size_px = (rect.size() * ppp).round().max(egui::vec2(1.0, 1.0));
    let min_px = (rect.min.to_vec2() * ppp).round();
    egui::Rect::from_min_size((min_px / ppp).to_pos2(), size_px / ppp)
}

/// Returns the context-local shared cache of floating-picture textures.
fn cache(ctx: &egui::Context) -> Arc<Mutex<Cache>> {
    // Context-local, like cell pictures: texture handles never leak between offscreen, native
    // and browser contexts.
    ctx.data_mut(|data| data.get_temp_mut_or_default::<Arc<Mutex<Cache>>>(egui::Id::unique("gridcraft.floating_pictures")).clone())
}

/// Drops the textures of workbooks that are no longer open. Called every frame the grid paints.
pub(crate) fn forget_closed(ctx: &egui::Context, open: &[u64]) {
    cache(ctx).lock().unwrap_or_else(std::sync::PoisonError::into_inner).forget_closed(open);
}

/// The texture of picture `image` of workbook `doc`, drawn in `rect` (points); `None` when it
/// can't be decoded or is too large to be.
pub(crate) fn texture(ctx: &egui::Context, doc: u64, image: &Image, rect: egui::Rect) -> Option<TextureHandle> {
    let ppp = ctx.pixels_per_point();
    let to_px = |pts: f32| -> u32 {
        let px = (pts * ppp).round();
        if px.is_finite() && px > 0.0 { px.min(u32::MAX as f32) as u32 } else { 1 }
    };
    let want = [to_px(rect.width()), to_px(rect.height())];
    let key = Key { doc, id: image.id, len: image.data.len(), viewport: ctx.viewport_id() };
    cache(ctx).lock().unwrap_or_else(std::sync::PoisonError::into_inner).texture(ctx, key, &image.data, want)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn png(w: u32, h: u32, color: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(w, h, image::Rgba(color));
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    fn key(doc: u64, id: u32, data: &[u8]) -> Key {
        Key { doc, id, len: data.len(), viewport: egui::ViewportId::ROOT }
    }

    fn key_in(doc: u64, id: u32, data: &[u8], viewport: egui::ViewportId) -> Key {
        Key { doc, id, len: data.len(), viewport }
    }

    /// Runs one frame at `time` seconds, advancing the frame number and clock.
    fn frame_at(ctx: &egui::Context, time: f64) {
        let mut out = ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |_| {});
        out.textures_delta.clear(); // nothing consumes the uploads in a headless test
    }

    /// Runs one frame, so the frame number moves on as it does when the app paints.
    fn frame(ctx: &egui::Context) {
        let next = ctx.input(|i| i.time) + 0.016;
        frame_at(ctx, next);
    }

    #[test]
    fn pictures_are_decoded_at_about_the_size_drawn() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = png(3000, 1000, [10, 120, 200, 255]);
        let k = key(1, 1, &data);
        // First sight decodes straight to the exact drawn size.
        let small = cache.texture(&ctx, k, &data, [300, 100]).unwrap();
        assert_eq!(small.size(), [300, 100], "first sight decoded to exact size");
        // Growing decodes by bucket once, then reuses that bucket for a slightly larger draw.
        let grown = cache.texture(&ctx, k, &data, [320, 107]).unwrap();
        assert_eq!(grown.size(), [384, 128], "growing decoded to bucket 384×128");
        assert_eq!(cache.texture(&ctx, k, &data, [380, 127]).unwrap().id(), grown.id(), "still within bucket: not decoded again");
        let larger = cache.texture(&ctx, k, &data, [900, 300]).unwrap();
        assert_eq!(larger.size(), [1024, 384], "drawn larger: decoded again for per-axis bucket");
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.bytes, 1024 * 384 * 4, "the smaller texture's bytes are given back");
        assert_eq!(texture_side(1280, 8192), 1536);
        assert_eq!(texture_side(1600, 8192), 2048);
        assert_eq!(texture_side(1, 8192), MIN_TEXTURE_SIDE);
        assert_eq!(texture_side(u32::MAX, 8192), MAX_TEXTURE_SIDE);
        // Never past the GPU's limit (2048 in a default context) nor the source.
        assert_eq!(cache.texture(&ctx, k, &data, [50_000, 50_000]).unwrap().size(), [2048, 1000]);
        let tiny = png(40, 20, [0, 0, 0, 255]);
        let tk = key(1, 2, &tiny);
        let first_tiny = cache.texture(&ctx, tk, &tiny, [4000, 2000]).unwrap();
        assert_eq!(first_tiny.size(), [40, 20]);
        frame_at(&ctx, SETTLE_SECONDS * 2.0);
        assert_eq!(cache.texture(&ctx, tk, &tiny, [4000, 2000]).unwrap().id(), first_tiny.id(), "whole source kept across frames and past SETTLE");
    }

    #[test]
    fn a_steady_size_is_resampled_once() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = png(400, 200, [40, 90, 180, 255]);
        let k = key(1, 1, &data);
        frame_at(&ctx, 1.0);
        let initial = cache.texture(&ctx, k, &data, [300, 150]).unwrap();
        assert_eq!(initial.size(), [300, 150]);
        // Shrink every frame within SETTLE_SECONDS: cached texture is reused without re-decoding,
        // and a repaint is scheduled so the exact refine runs once the gesture stops.
        for step in 1..=5 {
            frame_at(&ctx, 1.0 + f64::from(step) * (SETTLE_SECONDS * 0.25));
            let tex = cache.texture(&ctx, k, &data, [300 - step * 20, 150 - step * 10]).unwrap();
            assert_eq!(tex.id(), initial.id(), "shrinking within SETTLE does not re-decode");
            assert!(ctx.has_requested_repaint(), "settle refine schedules a repaint");
        }
        // Hold steady past SETTLE_SECONDS: resampled once to exact [200, 100], then stays put.
        let settled_t = 1.0 + 5.0 * (SETTLE_SECONDS * 0.25) + SETTLE_SECONDS + 0.05;
        frame_at(&ctx, settled_t);
        let refined = cache.texture(&ctx, k, &data, [200, 100]).unwrap();
        assert_ne!(refined.id(), initial.id(), "settled shrink resamples once");
        assert_eq!(refined.size(), [200, 100]);
        frame_at(&ctx, settled_t + SETTLE_SECONDS * 2.0);
        assert_eq!(cache.texture(&ctx, k, &data, [200, 100]).unwrap().id(), refined.id(), "exact texture stays stable");
    }

    #[test]
    fn growing_decodes_by_steps_not_every_frame() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = png(1000, 1000, [10, 20, 30, 255]);
        let k = key(1, 1, &data);
        let mut ids = HashSet::new();
        for step in 0..200u32 {
            let side = 100 + step;
            frame_at(&ctx, 1.0 + f64::from(step) * 0.016);
            let tex = cache.texture(&ctx, k, &data, [side, side]).unwrap();
            assert!(tex.size()[0] as u32 >= side && tex.size()[1] as u32 >= side);
            ids.insert(tex.id());
        }
        assert!(ids.len() < 10, "expected bucketed decodes, got {} distinct textures", ids.len());
    }

    #[test]
    fn a_stretched_picture_is_sized_on_each_axis() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = png(100, 1000, [90, 90, 90, 255]);
        let k = key(1, 1, &data);
        frame_at(&ctx, 1.0);
        let first = cache.texture(&ctx, k, &data, [500, 200]).unwrap();
        assert_eq!(first.size(), [100, 200], "clamped to source on X, exact target on Y");
        for step in 1..=5 {
            frame_at(&ctx, 1.0 + f64::from(step) * SETTLE_SECONDS);
            let tex = cache.texture(&ctx, k, &data, [500, 200]).unwrap();
            assert_eq!(tex.id(), first.id(), "stretched picture never thrashes");
        }
    }

    #[test]
    fn downscaling_does_not_bleed_transparent_pixels() {
        let mut img = image::RgbaImage::new(20, 10);
        for y in 0..10 {
            for x in 0..20 {
                let px = if x < 10 { [255, 0, 0, 255] } else { [0, 255, 0, 0] };
                img.put_pixel(x, y, image::Rgba(px));
            }
        }
        let mut bytes = Cursor::new(Vec::new());
        img.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let raw = bytes.into_inner();
        let (fmt, _) = dimensions(&raw).unwrap();
        let down = decode(&raw, fmt, [13, 7], true).unwrap();
        assert_eq!(down.size, [13, 7]);
        let mut saw_partial = false;
        for px in &down.pixels {
            assert_eq!(px.g(), 0, "invisible green must not bleed into resized edge: {px:?}");
            assert!(px.r() <= px.a() && px.b() <= px.a(), "premultiplied invariant violated: {px:?}");
            if px.a() > 0 && px.a() < 255 {
                saw_partial = true;
            }
        }
        assert!(saw_partial, "expected anti-aliased boundary pixel");
    }

    #[test]
    fn large_opaque_picture_reduces_to_one_pixel_without_overflow() {
        let raw = png(6000, 6000, [255, 255, 255, 255]);
        let (fmt, dims) = dimensions(&raw).unwrap();
        assert_eq!(dims, [6000, 6000]);
        let down = decode(&raw, fmt, [1, 1], true).unwrap();
        assert_eq!(down.size, [1, 1]);
        assert_eq!(down.pixels, [egui::Color32::WHITE]);
    }

    #[test]
    fn snapped_rects_sit_on_whole_pixels() {
        for ppp in [1.0_f32, 1.25, 1.5, 2.0] {
            let base = egui::Rect::from_min_size(egui::pos2(10.3, 20.7), egui::vec2(78.4, 54.6));
            let s = snapped(base, ppp);
            let min_px = s.min.to_vec2() * ppp;
            let size_px = s.size() * ppp;
            assert!((min_px.x - min_px.x.round()).abs() < 1e-4, "ppp={ppp} min_px={min_px:?}");
            assert!((min_px.y - min_px.y.round()).abs() < 1e-4, "ppp={ppp} min_px={min_px:?}");
            assert!((size_px.x - size_px.x.round()).abs() < 1e-4, "ppp={ppp} size_px={size_px:?}");
            assert!((size_px.y - size_px.y.round()).abs() < 1e-4, "ppp={ppp} size_px={size_px:?}");
            assert!((s.min.x - base.min.x).abs() * ppp <= 0.501);
            assert!((s.size().x - base.size().x).abs() * ppp <= 1.001);
            // Translating by a fraction keeps pixel size invariant.
            let shifted = snapped(base.translate(egui::vec2(0.37, 0.61)), ppp);
            assert!(((shifted.size().x - s.size().x) * ppp).abs() < 1e-4);
            assert!(((shifted.size().y - s.size().y) * ppp).abs() < 1e-4);
            // A sliver stays at least 1 physical pixel.
            let sliver = snapped(egui::Rect::from_min_size(egui::pos2(5.2, 5.2), egui::vec2(0.1, 0.1)), ppp);
            assert!((sliver.width() * ppp - 1.0).abs() < 1e-4);
            assert!((sliver.height() * ppp - 1.0).abs() < 1e-4);
        }
        let empty = egui::Rect::from_min_size(egui::pos2(1.3, 2.7), egui::vec2(0.0, 10.0));
        assert_eq!(snapped(empty, 1.0), empty);
        let nan = egui::Rect::from_min_size(egui::pos2(f32::NAN, 0.0), egui::vec2(10.0, 10.0));
        assert!(snapped(nan, 1.0).min.x.is_nan());
    }

    #[test]
    fn each_window_keeps_its_own_size() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = png(400, 200, [10, 100, 50, 255]);
        let k1 = key_in(1, 1, &data, egui::ViewportId::ROOT);
        let k2 = key_in(1, 1, &data, egui::ViewportId::from_hash_of("second-window"));
        frame_at(&ctx, 1.0);
        let t1 = cache.texture(&ctx, k1, &data, [200, 100]).unwrap();
        let t2 = cache.texture(&ctx, k2, &data, [300, 150]).unwrap();
        assert_ne!(t1.id(), t2.id());
        assert_eq!(t1.size(), [200, 100]);
        assert_eq!(t2.size(), [300, 150]);
        for step in 1..=4 {
            frame_at(&ctx, 1.0 + f64::from(step) * SETTLE_SECONDS);
            assert_eq!(cache.texture(&ctx, k1, &data, [200, 100]).unwrap().id(), t1.id());
            assert_eq!(cache.texture(&ctx, k2, &data, [300, 150]).unwrap().id(), t2.id());
        }
    }

    #[test]
    fn child_window_evicts_stale_root_entries_despite_lower_frame_counter() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        // Root fills the entire 128 MB budget (8 × 16 MB) at a high viewport frame number.
        let root_pics: Vec<Vec<u8>> = (0..8u8).map(|i| png(2048, 2048, [i, 20, 40, 255])).collect();
        for (i, d) in root_pics.iter().enumerate() {
            let k = key_in(1, i as u32, d, egui::ViewportId::ROOT);
            assert!(cache.texture_at(&ctx, k, d, [2048, 2048], 50).is_some());
        }
        assert_eq!(cache.bytes, MAX_CACHE_BYTES);

        // A child viewport opens with its own frame counter starting at 0 (well below root's 50).
        let child_vp = egui::ViewportId::from_hash_of("child-window");
        let child_pic = png(2048, 2048, [200, 100, 50, 255]);
        let child_key = key_in(2, 1, &child_pic, child_vp);
        // Frame 0 is one tick after root's last paint; by frame 1 root's entries are stale and
        // evictable, so the child picture is cached and reused on frame 2 without re-decoding.
        assert!(cache.texture_at(&ctx, child_key, &child_pic, [2048, 2048], 0).is_some());
        let retained = cache.texture_at(&ctx, child_key, &child_pic, [2048, 2048], 1).unwrap();
        assert!(cache.entries.contains_key(&child_key), "child picture should be retained in cache");
        assert!(cache.bytes <= MAX_CACHE_BYTES, "{} bytes kept", cache.bytes);
        let reused = cache.texture_at(&ctx, child_key, &child_pic, [2048, 2048], 2).unwrap();
        assert_eq!(reused.id(), retained.id(), "child picture should hit cache on subsequent paints");
    }

    #[test]
    fn reopened_viewport_evicts_entries_from_higher_frame_counter() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let vp = egui::ViewportId::from_hash_of("reopened-window");
        let old_pics: Vec<Vec<u8>> = (0..8u8).map(|i| png(2048, 2048, [i, 50, 90, 255])).collect();
        for (i, d) in old_pics.iter().enumerate() {
            let k = key_in(1, i as u32, d, vp);
            assert!(cache.texture_at(&ctx, k, d, [2048, 2048], 10_000).is_some());
        }
        assert_eq!(cache.bytes, MAX_CACHE_BYTES);

        // Same ViewportId reopens with its frame counter reset to 0: stale frame-10_000 entries
        // must be evictable immediately instead of blocking admission until frame 10_002.
        let fresh_pic = png(2048, 2048, [220, 120, 30, 255]);
        let fresh_key = key_in(1, 99, &fresh_pic, vp);
        let retained = cache.texture_at(&ctx, fresh_key, &fresh_pic, [2048, 2048], 0).unwrap();
        assert!(cache.entries.contains_key(&fresh_key), "reopened viewport should cache its picture");
        assert!(cache.bytes <= MAX_CACHE_BYTES, "{} bytes kept", cache.bytes);
        let reused = cache.texture_at(&ctx, fresh_key, &fresh_pic, [2048, 2048], 1).unwrap();
        assert_eq!(reused.id(), retained.id(), "cached picture should be reused on the next frame");
    }

    #[test]
    fn the_cache_stays_within_its_budget_but_keeps_what_is_on_screen() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        // 40 pictures of 2048 × 2048 drawn in turn, one frame each: 640 MB decoded in all.
        let data: Vec<Vec<u8>> = (0..40u8).map(|i| png(2048, 2048, [i, 0, 0, 255])).collect();
        for (i, d) in data.iter().enumerate() {
            assert!(cache.texture(&ctx, key(1, i as u32, d), d, [2048, 2048]).is_some());
            frame(&ctx);
        }
        assert!(cache.bytes <= MAX_CACHE_BYTES, "{} bytes kept", cache.bytes);
        assert!(cache.entries.len() < data.len());
        // Many on screen at once, over the budget: each still gets a texture this frame, but the
        // cache cannot grow past its budget whatever the workbook shows. Eight of the 16 MB
        // textures fit the 128 MB budget, and those stay pinned; the rest re-upload each frame
        // instead of being retained over it (finding: cache admission).
        // Two frames pass so the rehearsal's entries are old enough to be evictable.
        frame(&ctx);
        frame(&ctx);
        let shown: Vec<_> =
            data.iter().enumerate().take(12).map(|(i, d)| cache.texture(&ctx, key(1, i as u32, d), d, [2048, 2048]).unwrap().id()).collect();
        for _ in 0..3 {
            frame(&ctx);
            for (i, d) in data.iter().enumerate().take(12) {
                let id = cache.texture(&ctx, key(1, i as u32, d), d, [2048, 2048]).unwrap().id();
                if i < 8 {
                    assert_eq!(id, shown[i], "a picture that fits keeps its texture");
                }
            }
            assert!(cache.bytes <= MAX_CACHE_BYTES, "{} bytes kept", cache.bytes);
            assert!(cache.entries.len() <= 8, "{} entries kept", cache.entries.len());
        }
    }

    #[test]
    fn a_closed_workbook_takes_its_pictures_with_it() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = png(64, 64, [0, 200, 0, 255]);
        let first = cache.texture(&ctx, key(1, 1, &data), &data, [64, 64]).unwrap();
        // Another workbook's picture 1, of the same size: a texture of its own.
        let other = png(64, 64, [200, 0, 0, 255]);
        assert_eq!(other.len(), data.len());
        assert_ne!(cache.texture(&ctx, key(2, 1, &other), &other, [64, 64]).unwrap().id(), first.id());
        cache.forget_closed(&[1, 2]);
        assert_eq!(cache.entries.len(), 2);
        cache.forget_closed(&[2]);
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.bytes, 64 * 64 * 4);
        cache.forget_closed(&[]);
        assert!(cache.entries.is_empty());
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn broken_and_oversized_pictures_are_refused_once() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let garbage = vec![0xAB; 100];
        assert!(cache.texture(&ctx, key(1, 1, &garbage), &garbage, [100, 100]).is_none());
        assert_eq!(cache.entries.get(&key(1, 1, &garbage)).map(|e| (e.texture.is_none(), e.bytes)), Some((true, 0)), "remembered, not retried");
        // A PNG whose header says 20,000 × 20,000 is refused from its header: nothing is decoded.
        let mut huge = png(1, 1, [0, 0, 0, 255]);
        let ihdr = huge.windows(4).position(|w| w == b"IHDR").unwrap();
        huge[ihdr + 4..ihdr + 8].copy_from_slice(&20_000u32.to_be_bytes());
        huge[ihdr + 8..ihdr + 12].copy_from_slice(&20_000u32.to_be_bytes());
        let crc = crc32(&huge[ihdr..ihdr + 17]);
        huge[ihdr + 17..ihdr + 21].copy_from_slice(&crc.to_be_bytes());
        assert_eq!(image::ImageReader::with_format(Cursor::new(&huge), image::ImageFormat::Png).into_dimensions().unwrap(), (20_000, 20_000));
        assert!(dimensions(&huge).is_none());
        let small = png(4, 2, [255, 0, 0, 255]);
        let (fmt, dims) = dimensions(&small).unwrap();
        assert_eq!(dims, [4, 2]);
        assert!(decode(&small, fmt, [4, 2], true).is_some_and(|i| i.size == [4, 2]));
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }
}
