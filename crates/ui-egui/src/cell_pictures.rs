//! Cell pictures use the current cell geometry, independent of floating objects.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex, Weak};

use egui::{Color32, Painter, Rect, TextureHandle, pos2, vec2};
use gridcraft_engine::model::CellPicture;

const MAX_ENCODED: usize = 16 * 1024 * 1024;
const MAX_PIXELS: u64 = 16_000_000;
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
// The byte budget controls texture memory; sparse entries have a separate modest bound.
const MAX_CACHE_ITEMS: usize = 4096;

#[derive(Default)]
struct Cache {
    entries: HashMap<usize, Entry>,
    bytes: usize,
}

struct Entry {
    // Holding a Weak prevents this allocation address from being reused. The
    // immutable Arc is the content identity: copy/undo share it; replacement
    // creates another allocation. No source bytes are cloned or hashed per frame.
    source: Weak<CellPicture>,
    texture: Option<TextureHandle>,
    /// The picture's own size: its texture can be a scaled-down copy.
    size: [usize; 2],
    bytes: usize,
    used: u64,
}

impl Cache {
    fn texture(&mut self, ctx: &egui::Context, picture: &Arc<CellPicture>) -> Option<TextureHandle> {
        let frame = ctx.cumulative_frame_nr();
        let key = Arc::as_ptr(picture) as usize;
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.used = frame;
            return entry.texture.clone();
        }
        // Prune discarded workbooks/payloads before allocating another texture.
        self.entries.retain(|_, entry| {
            if entry.source.strong_count() == 0 {
                self.bytes = self.bytes.saturating_sub(entry.bytes);
                false
            } else {
                true
            }
        });
        // Read only the header before admission. Never decode an image just to evict it
        // again while painting a larger visible set on the next frame.
        let source = dimensions(picture);
        let size = source.map_or([0, 0], |(_, (w, h))| [w as usize, h as usize]);
        let estimate = size[0] * size[1] * 4;
        while self.entries.len() >= MAX_CACHE_ITEMS || self.bytes.saturating_add(estimate) > MAX_CACHE_BYTES {
            let oldest = self.entries.iter().filter(|(_, e)| e.used.saturating_add(1) < frame).min_by_key(|(_, e)| e.used).map(|(key, _)| *key);
            let Some(oldest) = oldest else {
                // Keep visible images stable under pressure; show the placeholder for
                // excess content instead of re-decoding it each frame.
                return None;
            };
            if let Some(entry) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(entry.bytes);
            }
        }
        let max_side = ctx.input(|i| i.max_texture_side);
        let decoded = source.and_then(|(format, _)| decode_format(picture, format, max_side));
        let bytes = decoded.as_ref().map_or(0, |image| image.pixels.len() * 4);
        let texture = decoded.map(|image| ctx.load_texture("cell picture", image, egui::TextureOptions::LINEAR));
        self.bytes += bytes;
        self.entries.insert(key, Entry { source: Arc::downgrade(picture), texture: texture.clone(), size, bytes, used: frame });
        texture
    }

    /// The size of a picture whose texture is cached.
    fn size(&self, picture: &Arc<CellPicture>) -> Option<[usize; 2]> {
        self.entries.get(&(Arc::as_ptr(picture) as usize)).map(|entry| entry.size)
    }
}

fn dimensions(picture: &CellPicture) -> Option<(image::ImageFormat, (u32, u32))> {
    if picture.data.len() > MAX_ENCODED {
        return None;
    }
    let format = image::guess_format(&picture.data).ok()?;
    if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg) {
        return None;
    }
    let dimensions = image::ImageReader::with_format(Cursor::new(&picture.data), format).into_dimensions().ok()?;
    if dimensions.0 == 0
        || dimensions.1 == 0
        || dimensions.0 > 8192
        || dimensions.1 > 8192
        || u64::from(dimensions.0) * u64::from(dimensions.1) > MAX_PIXELS
    {
        return None;
    }
    Some((format, dimensions))
}

#[cfg(test)]
fn decode(picture: &CellPicture) -> Option<egui::ColorImage> {
    let (format, _) = dimensions(picture)?;
    decode_format(picture, format, usize::MAX)
}

/// Decodes a picture, scaled down when a side is longer than the GPU's textures can be.
fn decode_format(picture: &CellPicture, format: image::ImageFormat, max_side: usize) -> Option<egui::ColorImage> {
    let mut reader = image::ImageReader::with_format(Cursor::new(&picture.data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let rgba = reader.decode().ok()?.into_rgba8();
    let max_side = u32::try_from(max_side).unwrap_or(u32::MAX);
    if rgba.width() > max_side || rgba.height() > max_side {
        return Some(scaled_down(rgba, max_side));
    }
    Some(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}

/// Scales a picture down to `max_side`. Each colour is multiplied by its alpha first, so
/// see-through pixels don't darken the ones they are merged with.
fn scaled_down(mut rgba: image::RgbaImage, max_side: u32) -> egui::ColorImage {
    for pixel in rgba.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        pixel.0 = Color32::from_rgba_unmultiplied(r, g, b, a).to_array();
    }
    let small = image::DynamicImage::from(rgba).thumbnail(max_side, max_side).into_rgba8();
    egui::ColorImage::from_rgba_premultiplied([small.width() as usize, small.height() as usize], small.as_raw())
}

fn fitted_rect(cell: Rect, size: [usize; 2]) -> Option<Rect> {
    if cell.width() <= 0.0 || cell.height() <= 0.0 || size.contains(&0) {
        return None;
    }
    let source = vec2(size[0] as f32, size[1] as f32);
    let scale = (cell.width() / source.x).min(cell.height() / source.y);
    Some(Rect::from_center_size(cell.center(), source * scale))
}

/// Draws a cached cell picture fitted inside the cell and clipped to it, or paints the picture fallback icon when no texture is available.
pub(crate) fn paint(painter: &Painter, cell: Rect, picture: &Arc<CellPicture>) {
    if cell.width() <= 0.0 || cell.height() <= 0.0 || !cell.intersects(painter.clip_rect()) {
        return;
    }
    // Context-local handles must never leak between offscreen, native or browser
    // egui contexts, even when a workbook shares its Arc payload with another view.
    let cache = painter.ctx().data_mut(|data| data.get_temp_mut_or_default::<Arc<Mutex<Cache>>>(egui::Id::unique("gridcraft.cell_pictures")).clone());
    let mut cache = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let texture = cache.texture(painter.ctx(), picture);
    let size = cache.size(picture);
    drop(cache);
    let painter = painter.with_clip_rect(cell.intersect(painter.clip_rect()));
    if let Some(texture) = texture {
        if let Some(rect) = size.and_then(|size| fitted_rect(cell, size)) {
            painter.image(texture.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
    } else {
        crate::icons::paint_on_sheet(
            &painter,
            cell.shrink(2.0),
            crate::icons::Icon::Picture,
            crate::theme::Tokens::get(painter.ctx()).sheet_control_border,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(color: [u8; 4]) -> Result<Arc<CellPicture>, image::ImageError> {
        picture_of([4, 2], color)
    }

    fn picture_of([width, height]: [u32; 2], color: [u8; 4]) -> Result<Arc<CellPicture>, image::ImageError> {
        saved(&image::RgbaImage::from_pixel(width, height, image::Rgba(color)))
    }

    fn saved(image: &image::RgbaImage) -> Result<Arc<CellPicture>, image::ImageError> {
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png)?;
        Ok(Arc::new(CellPicture { data: bytes.into_inner(), mime: "image/png".into(), alt: "Test picture".into() }))
    }

    #[test]
    fn aspect_fit_and_bounded_content_cache() -> Result<(), Box<dyn std::error::Error>> {
        let cell = Rect::from_min_size(pos2(10.0, 20.0), vec2(100.0, 100.0));
        assert_eq!(fitted_rect(cell, [200, 100]), Some(Rect::from_min_size(pos2(10.0, 45.0), vec2(100.0, 50.0))));
        assert_eq!(fitted_rect(cell, [100, 200]), Some(Rect::from_min_size(pos2(35.0, 20.0), vec2(50.0, 100.0))));
        assert!(fitted_rect(Rect::NOTHING, [200, 100]).is_none());
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let red = picture([255, 0, 0, 255])?;
        let blue = picture([0, 0, 255, 255])?;
        // Distinct content with identical dimensions must receive distinct handles.
        let red_id = cache.texture(&ctx, &red).ok_or("missing red texture")?.id();
        assert_eq!(cache.texture(&ctx, &red).ok_or("missing red texture")?.id(), red_id);
        assert_ne!(cache.texture(&ctx, &blue).ok_or("missing blue texture")?.id(), red_id);
        let payloads: Vec<_> = (0..133).map(|_| picture([0, 0, 255, 255])).collect::<Result<_, _>>()?;
        for payload in &payloads {
            cache.texture(&ctx, payload);
        }
        let ids: Vec<_> =
            payloads.iter().map(|p| cache.texture(&ctx, p).ok_or("missing visible texture").map(|t| t.id())).collect::<Result<_, _>>()?;
        for _ in 0..3 {
            let mut output = ctx.run_ui(Default::default(), |_| {
                for (payload, id) in payloads.iter().zip(&ids) {
                    assert_eq!(cache.texture(&ctx, payload).map(|t| t.id()), Some(*id));
                }
            });
            // This test observes handles without a renderer consuming their upload deltas.
            output.textures_delta.clear();
        }
        assert!(cache.entries.len() <= MAX_CACHE_ITEMS);
        assert!(cache.bytes <= MAX_CACHE_BYTES);
        assert!(decode(&CellPicture { data: vec![], mime: "image/png".into(), alt: String::new() }).is_none());
        assert_eq!(decode(&red).ok_or("decode failed")?.pixels.first(), Some(&Color32::RED));
        Ok(())
    }

    #[test]
    fn a_picture_larger_than_the_gpus_textures_is_scaled_down() -> Result<(), Box<dyn std::error::Error>> {
        let sizes = [([3000, 300], [1024, 102]), ([300, 3000], [102, 1024]), ([1024, 1024], [1024, 1024]), ([1025, 1], [1024, 1])];
        for (size, drawn) in sizes {
            let picture = picture_of(size, [255, 0, 0, 255])?;
            let input = egui::RawInput { max_texture_side: Some(1024), ..Default::default() };
            let mut texture = None;
            let mut output = egui::Context::default().run_ui(input, |ui| texture = Cache::default().texture(ui.ctx(), &picture));
            output.textures_delta.clear();
            assert_eq!(texture.ok_or("no texture")?.size(), drawn, "{size:?}");
        }
        Ok(())
    }

    #[test]
    fn a_scaled_down_picture_keeps_its_proportions() -> Result<(), Box<dyn std::error::Error>> {
        // At 1024 pixels wide this one is a single pixel high, instead of 0.6.
        let picture = picture_of([5000, 3], [255, 0, 0, 255])?;
        let cell = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 100.0));
        let input = egui::RawInput { max_texture_side: Some(1024), ..Default::default() };
        let mut output = egui::Context::default().run_ui(input, |ui| paint(&ui.painter().with_clip_rect(cell), cell, &picture));
        output.textures_delta.clear();
        let drawn = output.shapes.iter().find(|s| s.shape.texture_id() != egui::TextureId::default()).ok_or("no picture")?;
        let size = drawn.shape.visual_bounding_rect().size();
        assert!((size - vec2(1000.0, 0.6)).length() < 0.01, "{size:?}");
        Ok(())
    }

    #[test]
    fn see_through_pixels_do_not_darken_a_scaled_down_picture() -> Result<(), Box<dyn std::error::Error>> {
        let stripes = image::RgbaImage::from_fn(2048, 2, |x, _| image::Rgba(if x % 2 == 0 { [255; 4] } else { [0; 4] }));
        let picture = saved(&stripes)?;
        let small = decode_format(&picture, image::ImageFormat::Png, 1024).ok_or("decode failed")?;
        assert_eq!(small.size, [1024, 1]);
        // White at half strength: every colour is as strong as the alpha.
        assert!(small.pixels.iter().all(|p| p.a() > 100 && [p.r(), p.g(), p.b()] == [p.a(); 3]), "{:?}", small.pixels.first());
        Ok(())
    }
}
