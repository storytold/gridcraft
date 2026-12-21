//! Imported brush textures as egui textures, and the mesh that tiles one along an ink stroke.
//!
//! The decoded image is cached per egui context (so offscreen, native and browser contexts never
//! share texture handles) and uploaded once with [`egui::TextureWrapMode::Repeat`], which is what
//! lets the mesh use texture coordinates outside 0–1 and repeat the pattern along the stroke.
//! A frame therefore allocates only the mesh, never the pixels.
//!
//! Strokes and gallery tiles upload from separate budgets: a stroke repeats the pattern across the
//! pen width and wants the full detail, while a tile is 26 points wide and only needs a small
//! preview. Scrolling a long gallery therefore rebuilds cheap thumbnails without evicting the
//! textures the canvas is painting with.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use egui::{Color32, Pos2, TextureHandle, TextureId};
use gridcraft_engine::model::InkTexture;

/// Patterns are shown small; decoding them larger than this costs memory for no visible detail.
const MAX_SIDE: u32 = 1024;
/// A gallery tile is 26 points wide, so a preview this large already fills it at 2× scaling; the
/// full-sized pattern behind it would only cost memory.
const THUMB_SIDE: u32 = 64;
/// The stroke cache's texture-memory budget; beyond it the least recently drawn textures are
/// dropped.
const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
const MAX_CACHE_ITEMS: usize = 64;
/// The gallery cache's own budget: [`THUMB_SIDE`] uploads are 16 KiB each, so this holds a whole
/// scroll's worth for a fraction of one stroke texture.
const MAX_THUMB_BYTES: usize = 2 * 1024 * 1024;
const MAX_THUMB_ITEMS: usize = 128;

/// One cached upload: the texture handle (`None` when the bytes never decoded, so a damaged file is
/// not retried every frame), the bytes it holds, and the last frame that drew it.
struct Entry {
    texture: Option<TextureHandle>,
    bytes: usize,
    used: u64,
}

/// One budgeted set of uploads sharing a decode side. Eviction is least-recently-drawn-first and
/// stops at this tier's entries, so a gallery scrolled through a long list cannot evict the
/// canvas's strokes.
struct Tier {
    /// The largest side (in pixels) a decode is downsampled to for this use.
    side: u32,
    max_bytes: usize,
    max_items: usize,
    /// Keyed by the texture's content-addressed id, which is enough on its own: the same bytes
    /// always give the same id, so a changed payload can never hide under an old key. Keying by
    /// `String` lets a frame look up by a borrowed id instead of cloning one per stroke.
    entries: HashMap<String, Entry>,
    bytes: usize,
    /// The upload a texture past the hard ceiling paints with: one stable 1×1 handle, so a frame
    /// that shows more patterns than the ceiling can keep never decodes the overflow again on the
    /// next repaint. `None` until the first overflow needs it.
    fallback: Option<TextureHandle>,

    /// The ids denied by a hard ceiling, with the decoded size the size check refused (`None` when
    /// the tier was refused before a decode). An overflow texture would otherwise miss the entry
    /// lookup on every repaint and be decoded and uploaded again just to be refused again.
    overflow: HashMap<String, Option<usize>>,
}
impl Tier {
    /// A tier that decodes at `side` and drops its least recently drawn uploads once `max_items`
    /// entries or `max_bytes` bytes would be exceeded.
    fn new(side: u32, max_bytes: usize, max_items: usize) -> Self {
        Self { side, max_bytes, max_items, entries: HashMap::new(), bytes: 0, fallback: None, overflow: HashMap::new() }
    }

    /// The upload for `key` when this tier holds it, stamped as drawn this frame. A key denied by
    /// a ceiling answers with the same stable fallback instead of being decoded again — until the
    /// tier can admit that upload (or any upload, when it was refused before a decode), which
    /// forgets the denial so the caller re-admits the texture rather than painting the fallback
    /// for the rest of the session. Evicting stale entries makes that room when a later frame no
    /// longer paints them.
    fn get(&mut self, ctx: &egui::Context, key: &str, frame: u64) -> Option<Option<TextureHandle>> {
        if let Some(required) = self.overflow.get(key).copied() {
            while self.is_full_for(required) {
                let Some(oldest) = self.oldest_drawn_before(frame) else { break };
                self.remove(&oldest);
            }
            if self.is_full_for(required) {
                return Some(self.fallback(ctx));
            }
            self.overflow.remove(key);
            return None;
        }
        let entry = self.entries.get_mut(key)?;
        entry.used = frame;
        Some(entry.texture.clone())
    }

    /// Uploads `image` for `key` and trims the tier to its budgets. Uploads no frame is painting
    /// are dropped first, then the hard ceiling of twice the budget applies to the ones the current
    /// frame is. A frame that shows more patterns than the budget therefore keeps its own uploads
    /// (a hard ceiling is still a ceiling, at 2×) instead of evicting them and decoding every one
    /// again on the next repaint; the next insert of a new pattern trims them back towards the
    /// budget.
    fn insert(&mut self, ctx: &egui::Context, key: &str, image: Option<image::RgbaImage>, frame: u64) -> Option<TextureHandle> {
        let bytes = image.as_ref().map_or(0, |image| image.width() as usize * image.height() as usize * 4);
        // The uploads no frame is painting: a gallery scrolled away from or a canvas that moved on
        // should not keep pattern memory alive.
        while self.entries.len() >= self.max_items || self.bytes.saturating_add(bytes) > self.max_bytes {
            let Some(oldest) = self.oldest_drawn_before(frame) else { break };
            self.remove(&oldest);
        }
        // Check both ceilings before the GPU upload: an overflow frame pays no upload at all, and
        // remembers the key so a repaint pays no decode either.
        if self.is_full_with(bytes) {
            self.note_overflow(key, Some(bytes));
            return self.fallback(ctx);
        }
        let texture = image.as_ref().map(|image| upload(ctx, image));
        self.bytes = self.bytes.saturating_add(bytes);
        self.entries.insert(key.to_string(), Entry { texture: texture.clone(), bytes, used: frame });
        self.overflow.remove(key);
        texture
    }

    /// The key of the upload drawn longest ago, ignoring any drawn at or after `before` (the frame
    /// asking for room), so an insert cannot evict the uploads the same frame still needs.
    fn oldest_drawn_before(&self, before: u64) -> Option<String> {
        self.entries.iter().filter(|(_, e)| e.used < before).min_by_key(|(_, e)| e.used).map(|(key, _)| key.clone())
    }

    /// Drops the uploads no frame has drawn until the tier is back inside both budgets, so stale
    /// entries make room for what the canvas now paints instead of denying it. Entries the asking
    /// frame already drew stay; if nothing is evictable the tier really is full.
    fn evict_stale(&mut self, frame: u64) {
        while self.is_full() {
            let Some(oldest) = self.oldest_drawn_before(frame) else { break };
            self.remove(&oldest);
        }
    }

    /// Evicts stale uploads until an incoming `bytes` upload can be admitted, so a hard-ceiling
    /// refusal does not ignore stale entries that could have made room.
    fn evict_stale_for(&mut self, frame: u64, bytes: usize) {
        while self.is_full_with(bytes) {
            let Some(oldest) = self.oldest_drawn_before(frame) else { break };
            self.remove(&oldest);
        }
    }

    /// Whether the tier already holds twice its item budget: past this no new upload is admitted,
    /// so the item-capacity decision runs before any decode or GPU upload. (The byte ceiling
    /// needs the decoded size, so it stays inside `insert`.)
    fn is_past_item_ceiling(&self) -> bool {
        self.entries.len() >= self.max_items.saturating_mul(2)
    }

    /// Whether admitting `bytes` more would pass twice the byte budget.
    fn is_past_byte_ceiling(&self, bytes: usize) -> bool {
        self.bytes.saturating_add(bytes) > self.max_bytes.saturating_mul(2)
    }

    /// Whether a new upload of `bytes` would pass either hard ceiling, checked before the GPU
    /// upload of pixels that have already been decoded.
    fn is_full_with(&self, bytes: usize) -> bool {
        self.is_past_item_ceiling() || self.is_past_byte_ceiling(bytes)
    }

    /// Whether the tier is at its hard ceiling before any decode: no upload of a missing key can
    /// fit, so the caller can answer with the fallback without decoding the image.
    fn is_full(&self) -> bool {
        self.is_past_item_ceiling() || self.bytes >= self.max_bytes.saturating_mul(2)
    }

    /// Whether an upload of `required` bytes (or any upload, when the size was not known before a
    /// decode) would still be refused by either hard ceiling.
    fn is_full_for(&self, required: Option<usize>) -> bool {
        match required {
            Some(bytes) => self.is_full_with(bytes),
            None => self.is_full(),
        }
    }

    /// Remembers a key the ceiling denied, with its decoded bytes when the size check refused it,
    /// so a repaint answers from the stable fallback until the tier can admit that upload instead
    /// of decoding the same bytes again. Bound the map by the item ceiling: an id names one
    /// texture, and clearing on overflow keeps a workbook with many ids from growing it forever.
    fn note_overflow(&mut self, key: &str, required: Option<usize>) {
        if self.overflow.len() >= self.max_items.saturating_mul(8) {
            self.overflow.clear();
        }
        self.overflow.insert(key.to_string(), required);
    }

    /// Drops one upload, taking its bytes off the budget.
    fn remove(&mut self, key: &str) {
        if let Some(entry) = self.entries.remove(key) {
            self.bytes = self.bytes.saturating_sub(entry.bytes);
        }
    }

    /// The tier's stable overflow upload: one 1×1 handle minted once, so every texture past the
    /// hard ceiling paints the same handle and no frame decodes the overflow again.
    fn fallback(&mut self, ctx: &egui::Context) -> Option<TextureHandle> {
        if self.fallback.is_none() {
            let image = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 255, 255, 255]));
            self.fallback = Some(upload(ctx, &image));
        }
        self.fallback.clone()
    }

    /// The upload for `key`, decoded at this tier's [`Self::side`] on first use and kept until the
    /// budget drops it. The newest frame that drew it is stamped so eviction takes the least
    /// recently painted textures. Past twice the budget the tier is full: the caller paints the
    /// stable fallback without decoding or uploading, so an overflowing frame costs no repeated
    /// work on repaints.
    fn texture(&mut self, ctx: &egui::Context, key: &str, data: &[u8], expected: Option<(u32, u32)>) -> Option<TextureHandle> {
        let frame = ctx.cumulative_frame_nr();
        if let Some(texture) = self.get(ctx, key, frame) {
            return texture;
        }
        // A new frame drops uploads no frame is painting first, so a tier that filled up or
        // overshot makes room for the pattern it now paints. Entries the current frame drew stay:
        // when the tier is still past a ceiling after that, the stable fallback answers before any
        // decode.
        self.evict_stale(frame);
        if self.is_full() {
            self.note_overflow(key, None);
            return self.fallback(ctx);
        }
        self.insert(ctx, key, decode(data, self.side, expected), frame)
    }
}

/// The uploads this context keeps: [`Tier`] for the patterns strokes repeat, and a second tier for
/// the small previews the pen gallery shows, each with its own budget.
struct Cache {
    strokes: Tier,
    thumbs: Tier,
}

impl Default for Cache {
    /// Both tiers at their budgets: repeat-quality strokes and small gallery previews.
    fn default() -> Self {
        Self { strokes: Tier::new(MAX_SIDE, MAX_CACHE_BYTES, MAX_CACHE_ITEMS), thumbs: Tier::new(THUMB_SIDE, MAX_THUMB_BYTES, MAX_THUMB_ITEMS) }
    }
}

impl Cache {
    /// The repeat-quality upload a stroke paints with. The gallery preview is derived from the same
    /// decode, so a texture the canvas paints is not decoded a second time when its gallery opens.
    fn stroke(&mut self, ctx: &egui::Context, ink: &InkTexture) -> Option<TextureHandle> {
        let frame = ctx.cumulative_frame_nr();
        if let Some(texture) = self.strokes.get(ctx, &ink.id, frame) {
            return texture;
        }
        // A canvas that moved on makes room first: the uploads no frame is painting are dropped,
        // so a tier that filled up denies nothing while evictable entries are left.
        self.strokes.evict_stale(frame);
        // The stroke tier checks its ceilings inside `insert`, after a decode. A frame painting
        // more patterns than it can hold must not pay that decode on every repaint, so answer with
        // the stable fallback before decoding when the tier cannot admit another upload.
        if self.strokes.is_full() {
            self.strokes.note_overflow(&ink.id, None);
            return self.strokes.fallback(ctx);
        }
        // A known-size upload that the hard byte ceiling cannot admit is denied before the
        // decode, so a frame of many denied textures never pays a repeated decode each repaint.
        if let Some(bytes) = decoded_bytes(ink.width, ink.height, MAX_SIDE) {
            self.strokes.evict_stale_for(frame, bytes);
            if self.strokes.is_full_for(Some(bytes)) {
                self.strokes.note_overflow(&ink.id, Some(bytes));
                return self.strokes.fallback(ctx);
            }
        }
        let image = decode(&ink.data, MAX_SIDE, Some((ink.width, ink.height)));
        if !self.thumbs.entries.contains_key(&ink.id) {
            let thumb = image.as_ref().map(|image| shrink_to(image, THUMB_SIDE));
            self.thumbs.insert(ctx, &ink.id, thumb, frame);
        }
        self.strokes.insert(ctx, &ink.id, image, frame)
    }

    /// The small preview a gallery tile shows.
    fn thumb(&mut self, ctx: &egui::Context, ink: &InkTexture) -> Option<TextureHandle> {
        self.thumbs.texture(ctx, &ink.id, &ink.data, Some((ink.width, ink.height)))
    }
}

/// The cache this context owns, so offscreen, native and browser contexts never share handles.
fn cache(ctx: &egui::Context) -> Arc<Mutex<Cache>> {
    ctx.data_mut(|data| data.get_temp_mut_or_default::<Arc<Mutex<Cache>>>(egui::Id::unique("gridcraft.ink_textures")).clone())
}

/// The repeat-quality texture for an imported brush pattern, the one a stroke paints with; `None`
/// when its bytes can't be decoded (the store already validated them, so this is only a safety net
/// for a damaged file).
pub(crate) fn texture(ctx: &egui::Context, ink: &InkTexture) -> Option<TextureHandle> {
    #[cfg(test)]
    note_resolve();
    cache(ctx).lock().unwrap_or_else(std::sync::PoisonError::into_inner).stroke(ctx, ink)
}

/// The small preview a gallery tile shows: the same image decoded to [`THUMB_SIDE`], cached
/// separately from the stroke textures so browsing a long gallery cannot evict what the canvas is
/// painting with.
pub(crate) fn thumbnail(ctx: &egui::Context, ink: &InkTexture) -> Option<TextureHandle> {
    #[cfg(test)]
    note_resolve();
    cache(ctx).lock().unwrap_or_else(std::sync::PoisonError::into_inner).thumb(ctx, ink)
}

// Counts calls into the texture caches, so a test can assert which tiles a frame resolved, and
// decodes, so a test can assert an overflowing frame costs no repeated work. Kept per thread (the
// test harness runs each test on its own) to stay out of other tests' counts.
#[cfg(test)]
thread_local! {
    static RESOLVES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Adds one to this thread's resolve count.
#[cfg(test)]
fn note_resolve() {
    RESOLVES.with(|count| count.set(count.get() + 1));
}

/// This thread's resolve count so far.
#[cfg(test)]
fn resolve_count() -> usize {
    RESOLVES.with(std::cell::Cell::get)
}

/// Adds one to this thread's decode count.
#[cfg(test)]
fn note_decode() {
    DECODES.with(|count| count.set(count.get() + 1));
}

/// This thread's decode count so far.
#[cfg(test)]
fn decode_count() -> usize {
    DECODES.with(std::cell::Cell::get)
}

/// Whether a decoded image's header dimensions fit the model and renderer limits: the same side
/// and pixel caps direct import applies.
fn usable_dimensions(w: u32, h: u32) -> bool {
    w > 0
        && h > 0
        && w <= gridcraft_engine::model::MAX_INK_TEXTURE_SIDE
        && h <= gridcraft_engine::model::MAX_INK_TEXTURE_SIDE
        && u64::from(w) * u64::from(h) <= gridcraft_engine::model::MAX_INK_TEXTURE_PIXELS
}

/// Decodes an imported image into RGBA at no more than `side` pixels a side; `None` for bytes the
/// store never should have accepted, a format the store does not hold, or an image over the
/// engine's own caps. The engine caps bound the decode itself, so a huge source can't allocate more
/// than a capped image before it is shrunk. When `expected` is given, the image's own header must
/// match the stored dimensions, so rendering never trusts inconsistent fields.
fn decode(data: &[u8], side: u32, expected: Option<(u32, u32)>) -> Option<image::RgbaImage> {
    #[cfg(test)]
    note_decode();
    let format = image::guess_format(data).ok()?;
    // The store holds PNG and JPEG only; anything else is a damaged file, not a texture.
    if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg) {
        return None;
    }
    let (w, h) = image::ImageReader::with_format(Cursor::new(data), format).into_dimensions().ok()?;
    if !usable_dimensions(w, h) || expected.is_some_and(|(ew, eh)| (ew, eh) != (w, h)) {
        return None;
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(gridcraft_engine::model::MAX_INK_TEXTURE_SIDE);
    limits.max_image_height = Some(gridcraft_engine::model::MAX_INK_TEXTURE_SIDE);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let picture = reader.decode().ok()?;
    Some(shrink_to(&picture.into_rgba8(), side))
}

/// The decoded RGBA byte size an image of `width`×`height` takes after [`shrink_to`] fits it in
/// a `side`-pixel box, before the GPU upload; `None` for unusable dimensions.
fn decoded_bytes(width: u32, height: u32, side: u32) -> Option<usize> {
    if !usable_dimensions(width, height) {
        return None;
    }
    if width.max(height) <= side {
        return Some(width as usize * height as usize * 4);
    }
    let scale = f64::from(side) / f64::from(width.max(height));
    let tw = ((f64::from(width) * scale).round() as u32).max(1);
    let th = ((f64::from(height) * scale).round() as u32).max(1);
    Some(tw as usize * th as usize * 4)
}

/// `image` shrunk to fit a `side`-pixel box, keeping its aspect ratio.
fn shrink_to(image: &image::RgbaImage, side: u32) -> image::RgbaImage {
    let (w, h) = image.dimensions();
    if w.max(h) <= side {
        return image.clone();
    }
    let scale = f64::from(side) / f64::from(w.max(h));
    let tw = ((f64::from(w) * scale).round() as u32).max(1);
    let th = ((f64::from(h) * scale).round() as u32).max(1);
    image::imageops::thumbnail(image, tw, th)
}

/// Uploads a decoded image with the repeat wrap the tiled mesh needs.
fn upload(ctx: &egui::Context, image: &image::RgbaImage) -> TextureHandle {
    let color = egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw());
    let options = egui::TextureOptions {
        magnification: egui::TextureFilter::Linear,
        minification: egui::TextureFilter::Linear,
        wrap_mode: egui::TextureWrapMode::Repeat,
        mipmap_mode: None,
    };
    ctx.load_texture("ink texture", color, options)
}

/// The texture upload and its repeat geometry a ribbon mesh draws with.
pub(crate) struct MeshTexture {
    pub id: TextureId,
    pub aspect: f32,
    pub tile: f32,
}

/// A mesh that paints a textured stroke through `pts` (screen points): the pattern is one repeat
/// across the stroke (`width`), `tile` points per repeat along it, and `tex_aspect` (height over
/// width) keeps a non-square image from stretching. `tint` multiplies the pattern, so the brush
/// colour still colours a textured pen.
pub(crate) fn stroke_mesh(pts: &[Pos2], width: f32, tint: Color32, tex_id: TextureId, tex_aspect: f32, tile: f32) -> egui::Mesh {
    let texture = MeshTexture { id: tex_id, aspect: tex_aspect, tile };
    ribbon_mesh(pts, width, |_| width, None, tint, texture)
}

/// A [`stroke_mesh`] that tiles by a precomputed travelled distance for each point, so a stroke
/// simplified from a longer path (a retraced or densely sampled one) keeps the pattern's phase at
/// every point it kept instead of recomputing a shorter length across the simplified segments.
pub(crate) fn stroke_mesh_travelled(pts: &[Pos2], travel: &[f32], width: f32, tint: Color32, texture: MeshTexture) -> egui::Mesh {
    ribbon_mesh(pts, width, |_| width, Some(travel), tint, texture)
}

/// A [`stroke_mesh`] whose ribbon takes one width per point, for a Fountain or Brush Pen's
/// pressure taper. `width` is the nominal width the texture repeats across; a missing entry
/// falls back to it.
pub(crate) fn tapered_stroke_mesh(
    pts: &[Pos2],
    width: f32,
    widths: &[f32],
    tint: Color32,
    tex_id: TextureId,
    tex_aspect: f32,
    tile: f32,
) -> egui::Mesh {
    let texture = MeshTexture { id: tex_id, aspect: tex_aspect, tile };
    ribbon_mesh(pts, width, |i| widths.get(i).copied().unwrap_or(width), None, tint, texture)
}

/// [`tapered_stroke_mesh`] with a precomputed travelled distance per point, as
/// [`stroke_mesh_travelled`] carries.
pub(crate) fn tapered_stroke_mesh_travelled(
    pts: &[Pos2],
    travel: &[f32],
    width: f32,
    widths: &[f32],
    tint: Color32,
    texture: MeshTexture,
) -> egui::Mesh {
    ribbon_mesh(pts, width, |i| widths.get(i).copied().unwrap_or(width), Some(travel), tint, texture)
}

fn ribbon_mesh(pts: &[Pos2], width: f32, width_at: impl Fn(usize) -> f32, travel: Option<&[f32]>, tint: Color32, texture: MeshTexture) -> egui::Mesh {
    let MeshTexture { id: tex_id, aspect: tex_aspect, tile } = texture;
    let mut mesh = egui::Mesh::with_texture(tex_id);
    if pts.len() < 2 || !width.is_finite() || width <= 0.0 || !tile.is_finite() || tile <= 0.0 {
        return mesh;
    }
    let aspect = if tex_aspect.is_finite() && tex_aspect > 0.0 { tex_aspect } else { 1.0 };
    let across_repeats = width / (tile * aspect);
    let half = |w: f32| if w.is_finite() && w > 0.0 { w / 2.0 } else { 0.0 };
    let push_tri = |mesh: &mut egui::Mesh, a: u32, b: u32, c: u32| {
        let pa = mesh.vertices[a as usize].pos;
        let pb = mesh.vertices[b as usize].pos;
        let pc = mesh.vertices[c as usize].pos;
        let area = triangle_area2(pa, pb, pc);
        if area.abs() <= 1e-4 {
            return;
        }
        if area < 0.0 {
            mesh.indices.extend_from_slice(&[a, c, b]);
        } else {
            mesh.indices.extend_from_slice(&[a, b, c]);
        }
    };
    let segments = pts.len().saturating_sub(1);
    let mut next_dir = vec![egui::Vec2::X; segments];
    let mut carry = egui::Vec2::X;
    for i in (0..segments).rev() {
        let seg = pts[i + 1] - pts[i];
        let l = seg.length();
        if l.is_finite() && l > 1e-6 {
            carry = seg / l;
        }
        next_dir[i] = carry;
    }
    let mut last_dir: Option<egui::Vec2> = None;
    let mut along = 0.0f32;
    let mut prev_end: Option<(Pos2, u32, u32, egui::Vec2, f32, f32, egui::Vec2)> = None;
    // Extension already consumed at the start of the segment that becomes `prev` at the next
    // join: the two joins sharing a short segment must fit in its length together.
    let mut prev_used_start = 0.0f32;
    for i in 0..segments {
        let (p0, p1) = (pts[i], pts[i + 1]);
        let seg = p1 - p0;
        let len = seg.length();
        if !len.is_finite() {
            continue;
        }
        let start = travel.and_then(|t| t.get(i).copied()).filter(|v| v.is_finite()).unwrap_or(along);
        let end = travel.and_then(|t| t.get(i + 1).copied()).filter(|v| v.is_finite()).unwrap_or(along + len);
        let u0 = start / tile;
        let u1 = end / tile;
        along += len;
        let dir = if len > 1e-6 {
            let d = seg / len;
            last_dir = Some(d);
            d
        } else {
            last_dir.unwrap_or(next_dir[i])
        };
        let normal = egui::vec2(-dir.y, dir.x);
        let (half0, half1) = (half(width_at(i)), half(width_at(i + 1)));
        let (l0, r0) = (p0 + normal * half0, p0 - normal * half0);
        let (l1, r1) = (p1 + normal * half1, p1 - normal * half1);
        let base = mesh.vertices.len() as u32;
        mesh.vertices.push(egui::epaint::Vertex { pos: l0, uv: egui::pos2(u0, 0.0), color: tint });
        mesh.vertices.push(egui::epaint::Vertex { pos: r0, uv: egui::pos2(u0, across_repeats), color: tint });
        mesh.vertices.push(egui::epaint::Vertex { pos: l1, uv: egui::pos2(u1, 0.0), color: tint });
        mesh.vertices.push(egui::epaint::Vertex { pos: r1, uv: egui::pos2(u1, across_repeats), color: tint });
        if len <= 1e-6 {
            continue;
        }
        if let Some((prev_pos, prev_l, prev_r, prev_n, prev_h, prev_len, prev_dir)) = prev_end
            && (prev_pos - p0).length() <= 1e-4
        {
            let dot = prev_dir.dot(dir);
            let cross = prev_dir.x * dir.y - prev_dir.y * dir.x;
            if cross.abs() > 1e-4 && 1.0 + dot > 1e-4 {
                let h = (prev_h + half0) * 0.5;
                let m = (prev_n + normal) / (1.0 + dot) * h;
                // A miter may extend at most the unused length of either adjacent segment, so
                // two joins on a shared short segment cannot meet or reverse its inner corners.
                let along_prev = m.dot(prev_dir).abs();
                let along_next = m.dot(dir).abs();
                let miter_fits = along_prev <= (prev_len - prev_used_start).max(0.0) && along_next <= len;
                let (idx_inner_prev, idx_outer_prev, idx_inner_next, idx_outer_next) =
                    if cross > 0.0 { (prev_l, prev_r, base, base + 1) } else { (prev_r, prev_l, base + 1, base) };
                if miter_fits {
                    let inner = if cross > 0.0 { p0 + m } else { p0 - m };
                    mesh.vertices[idx_inner_prev as usize].pos = inner;
                    mesh.vertices[idx_inner_next as usize].pos = inner;
                    push_tri(&mut mesh, idx_inner_prev, idx_outer_prev, idx_outer_next);
                    prev_used_start = along_next;
                } else {
                    // A true bevel keeps each segment's own perpendicular corners instead of
                    // moving an inner corner across the next segment or reversing a shared
                    // short segment; no extension is charged to either segment.
                    let _ = (idx_inner_prev, idx_outer_prev, idx_inner_next, idx_outer_next);
                    prev_used_start = 0.0;
                }
            } else {
                prev_used_start = 0.0;
            }
        } else {
            prev_used_start = 0.0;
        }
        push_tri(&mut mesh, base, base + 1, base + 2);
        push_tri(&mut mesh, base + 2, base + 1, base + 3);
        prev_end = Some((p1, base + 2, base + 3, normal, half1, len, dir));
    }
    // Shared join vertices may move after a triangle was appended; settle every winding now.
    let mut t = 0;
    while t + 2 < mesh.indices.len() {
        let (a, b, c) = (mesh.indices[t] as usize, mesh.indices[t + 1] as usize, mesh.indices[t + 2] as usize);
        let area = triangle_area2(mesh.vertices[a].pos, mesh.vertices[b].pos, mesh.vertices[c].pos);
        if area < -1e-4 {
            mesh.indices.swap(t + 1, t + 2);
        }
        t += 3;
    }
    mesh
}

fn triangle_area2(a: Pos2, b: Pos2, c: Pos2) -> f32 {
    let (ab, ac) = (b - a, c - a);
    ab.x * ac.y - ab.y * ac.x
}

#[cfg(test)]
fn point_in_triangle(p: Pos2, a: Pos2, b: Pos2, c: Pos2) -> bool {
    let (ab, bc, ca) = (triangle_area2(a, b, p), triangle_area2(b, c, p), triangle_area2(c, a, p));
    (ab > 0.0 && bc > 0.0 && ca > 0.0) || (ab < 0.0 && bc < 0.0 && ca < 0.0)
}

#[cfg(test)]
fn triangle_cover(m: &egui::Mesh, p: Pos2) -> usize {
    m.indices
        .chunks(3)
        .filter(|t| point_in_triangle(p, m.vertices[t[0] as usize].pos, m.vertices[t[1] as usize].pos, m.vertices[t[2] as usize].pos))
        .count()
}

/// What a click in the imported-texture part of a pen dropdown asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GalleryAction {
    /// Paint with this imported texture.
    Select(String),
    /// Open the import dialog.
    Import,
    /// Remove this texture from the workbook.
    Remove(String),
}

/// The imported textures of a pen dropdown, in the same list as Excel's eight built-in effects:
/// each tile shows the image itself, the one the pen paints with is outlined, a right-click offers
/// removing it, and the last tile imports another. A tile scrolled out of the dropdown is neither
/// painted nor resolved, so a long gallery costs only the tiles the person can see.
///
/// Every tile is a focusable button: a screen reader hears the texture's name and whether the pen
/// paints with it, and a focused or hovered tile gets an accent ring, so the gallery can be worked
/// from the keyboard.
pub(crate) fn gallery(ui: &mut egui::Ui, textures: &[InkTexture], selected: Option<&str>) -> Option<GalleryAction> {
    use crate::theme::Tokens;
    let tr = crate::i18n::current(ui.ctx());
    let mut action = None;
    let tokens = Tokens::get(ui.ctx());
    ui.label(egui::RichText::new(tr.tr("Imported Textures")).small());
    // The gallery scrolls: with a store of up to 1024 textures the rows do not fit the window,
    // and the Import control that follows them would be out of reach.
    egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
            for tile in textures {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::click());
                let painter = ui.painter();
                painter.rect_filled(rect, 3.0, tokens.grid_bg);
                // Culling before the cache: a clipped tile's preview would otherwise be decoded and
                // uploaded even though nothing of it reaches the screen.
                if ui.is_rect_visible(rect)
                    && let Some(handle) = thumbnail(ui.ctx(), tile)
                {
                    painter.image(
                        handle.id(),
                        rect.shrink(2.0),
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                let is_selected = selected == Some(tile.id.as_str());
                if is_selected {
                    painter.rect_stroke(rect, 3.0, egui::Stroke::new(2.0, tokens.sel_border), egui::StrokeKind::Inside);
                } else if resp.hovered() {
                    painter.rect_stroke(rect, 3.0, egui::Stroke::new(1.0, tokens.sel_border), egui::StrokeKind::Inside);
                }
                if resp.has_focus() {
                    painter.rect_stroke(rect.expand(1.0), 3.0, egui::Stroke::new(2.0, tokens.accent), egui::StrokeKind::Outside);
                }
                // A focused tile can be scrolled out of the 240-point viewport: scroll it into
                // view when it gains focus, not on every frame, so a wheel scroll still works.
                if resp.gained_focus() {
                    resp.scroll_to_me(None);
                }
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), is_selected, tile.name.clone()));
                let resp = resp.on_hover_text(&tile.name);
                // Enter or Space on a focused tile selects it, so the gallery is keyboard-operable.
                let keyboard = resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space));
                if resp.clicked() || keyboard {
                    action = Some(GalleryAction::Select(tile.id.clone()));
                }
                let id = tile.id.clone();
                resp.context_menu(|ui| {
                    if ui.button(tr.tr("Remove Texture")).clicked() {
                        action = Some(GalleryAction::Remove(id.clone()));
                        ui.close();
                    }
                });
            }
            let import = ui.add(egui::Button::new("+").min_size(egui::vec2(26.0, 26.0)));
            // The accessible name is the same translated string the tooltip shows: a screen reader
            // hears the language the interface is in, not the English source.
            let import_label = tr.tr("Import a texture…");
            import.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), import_label));
            if import.on_hover_text(import_label).clicked() {
                action = Some(GalleryAction::Import);
            }
        });
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A solid PNG of `w`×`h` at the tests' colour.
    fn png(w: u32, h: u32) -> Vec<u8> {
        png_tinted(w, h, [200, 30, 60, 255])
    }

    /// A solid PNG of `w`×`h` in `rgba`, the bytes two textures can differ by.
    fn png_tinted(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(w, h, image::Rgba(rgba));
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    /// A texture holding `bytes`, named as a PNG.
    fn ink(bytes: Vec<u8>, w: u32, h: u32) -> InkTexture {
        InkTexture::new("t.png", "image/png", Arc::new(bytes), w, h).unwrap()
    }

    /// Distinct bytes, so each texture gets its own content-addressed id.
    fn distinct(w: u32, h: u32, seed: u8) -> InkTexture {
        ink(png_tinted(w, h, [seed.wrapping_mul(37).wrapping_add(1), 30, 60, 255]), w, h)
    }

    /// Runs an empty frame, so the next cache use is stamped a later frame — what scrolling does.
    fn advance(ctx: &egui::Context) {
        ctx.run_ui(egui::RawInput::default(), |_| {}).drop_without_applying_deltas();
    }

    /// A pattern is decoded and uploaded once, and the second call reuses that upload.
    #[test]
    fn a_texture_is_decoded_once_and_reused() {
        let ctx = egui::Context::default();
        let t = ink(png(64, 32), 64, 32);
        let a = texture(&ctx, &t).expect("decodes");
        assert_eq!(a.size(), [64, 32]);
        let b = texture(&ctx, &t).expect("cached");
        assert_eq!(a.id(), b.id(), "the second call reuses the upload");
        assert_eq!(cache(&ctx).lock().unwrap().strokes.entries.len(), 1);
    }

    /// A pattern larger than the stroke cache's side is downsampled to it.
    #[test]
    fn huge_textures_are_drawn_at_the_cached_side() {
        let ctx = egui::Context::default();
        let t = ink(png(2048, 1024), 2048, 1024);
        let a = texture(&ctx, &t).expect("decodes");
        assert_eq!(a.size()[0], MAX_SIDE as usize, "patterns are downsampled to the cache side");
    }

    /// Focusing a tile scrolled below the gallery's viewport scrolls it into view.
    #[test]
    fn focusing_a_scrolled_out_tile_scrolls_the_gallery() {
        use egui_kittest::kittest::Queryable as _;

        let textures: Vec<InkTexture> = (0..140u8)
            .map(|i| {
                InkTexture::new(
                    &format!("tile-{i:03}.png"),
                    "image/png",
                    Arc::new(png_tinted(2, 2, [i.wrapping_mul(37).wrapping_add(1), 30, 60, 255])),
                    2,
                    2,
                )
                .unwrap()
            })
            .collect();
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(300.0, 400.0)).build_ui(|ui| {
            gallery(ui, &textures, None);
        });
        h.run_steps(4);
        let before = h.get_by_label("tile-139.png").rect().top();
        h.get_by_label("tile-139.png").focus();
        h.run_steps(20);
        let after = h.get_by_label("tile-139.png").rect().top();
        assert!(after < before - 10.0, "focus scrolls the last tile into view: {before} -> {after}");
    }

    /// A gallery wider than the dropdown's clip resolves a texture for the visible tile only.
    #[test]
    fn a_gallery_clipped_to_one_tile_resolves_only_that_tile() {
        let ctx = egui::Context::default();
        let textures: Vec<InkTexture> = (0..12).map(|i| distinct(32, 32, i)).collect();
        let before = resolve_count();
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            // A dropdown shows a strip one tile wide: the remaining tiles are scrolled out.
            ui.set_clip_rect(egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(20.0, 400.0)));
            gallery(ui, &textures, None);
        });
        out.drop_without_applying_deltas();
        assert_eq!(resolve_count() - before, 1, "only the tile inside the clip uploads a preview");
    }

    /// A tile's preview is a small upload of its own, cached apart from the stroke's repeat-quality one.
    #[test]
    fn gallery_tiles_use_small_previews_and_leave_stroke_textures_alone() {
        let ctx = egui::Context::default();
        let t = ink(png(512, 512), 512, 512);
        let stroke = texture(&ctx, &t).expect("decodes");
        assert_eq!(stroke.size(), [512, 512], "a stroke repeats the pattern at its own detail");
        let thumb = thumbnail(&ctx, &t).expect("decodes");
        assert_eq!(thumb.size(), [THUMB_SIDE as usize; 2], "a 26-point tile needs no larger preview");
        assert_ne!(thumb.id(), stroke.id(), "the preview is a separate upload");
        assert_eq!(texture(&ctx, &t).expect("cached").id(), stroke.id(), "the stroke keeps its upload");
        let cache = cache(&ctx);
        let cache = cache.lock().unwrap();
        assert_eq!(cache.strokes.entries.len(), 1);
        assert_eq!(cache.thumbs.entries.len(), 1, "each use is cached in its own tier");
    }

    /// A 2048-pixel source gives a 64-pixel preview and a 1024-pixel stroke texture, never the source size.
    #[test]
    fn a_huge_import_decodes_bounded_for_a_gallery_preview() {
        let ctx = egui::Context::default();
        let t = ink(png(2048, 1024), 2048, 1024);
        let thumb = thumbnail(&ctx, &t).expect("decodes");
        assert_eq!(thumb.size(), [THUMB_SIDE as usize, THUMB_SIDE as usize / 2], "a preview is downsampled to the tile's side");
        let stroke = texture(&ctx, &t).expect("decodes");
        assert_eq!(stroke.size(), [MAX_SIDE as usize, MAX_SIDE as usize / 2], "a stroke keeps up to MAX_SIDE");
    }

    /// Filling the gallery tier past its budget drops previews but never the canvas's stroke textures.
    #[test]
    fn scrolling_thumbnails_evict_only_older_thumbnails() {
        let ctx = egui::Context::default();
        let mut c = Cache::default();
        c.strokes.max_items = 2;
        c.thumbs.max_items = 3;
        c.strokes.max_bytes = usize::MAX;
        c.thumbs.max_bytes = usize::MAX;
        let strokes: Vec<InkTexture> = (0..2).map(|i| distinct(256, 256, i)).collect();
        let ids: Vec<TextureId> = strokes.iter().map(|t| c.stroke(&ctx, t).expect("decodes").id()).collect();
        for i in 0..10 {
            advance(&ctx);
            let tile = distinct(256, 256, 100 + i);
            assert!(c.thumb(&ctx, &tile).is_some());
        }
        assert_eq!(c.thumbs.entries.len(), 3, "the gallery tier holds its own item budget");
        assert_eq!(c.strokes.entries.len(), 2, "scrolling never reaches the stroke tier");
        for (t, id) in strokes.iter().zip(ids) {
            assert_eq!(c.stroke(&ctx, t).expect("still cached").id(), id, "the canvas's texture is the same upload");
        }
    }

    /// The item ceiling is still hard: a frame that paints more textures than the tier holds keeps
    /// its own uploads only up to twice the budget, so one frame cannot grow it without bound.
    /// Past the ceiling the overflow paints the tier's stable fallback instead of evicting a
    /// framed upload.
    #[test]
    fn the_item_ceiling_holds_even_for_textures_the_frame_paints() {
        let ctx = egui::Context::default();
        let mut tier = Tier::new(THUMB_SIDE, usize::MAX, 2);
        advance(&ctx);
        let textures: Vec<InkTexture> = (0..5).map(|i| distinct(32, 32, i)).collect();
        // One frame paints all five.
        for t in &textures {
            assert!(tier.texture(&ctx, &t.id, &t.data, None).is_some());
        }
        assert_eq!(tier.entries.len(), 4, "the hard bound is twice the item budget");
        let fallback = tier.fallback.clone().expect("the overflow mints the fallback");
        assert!(
            tier.texture(&ctx, &textures[4].id, &textures[4].data, None).map(|h| h.id()) == Some(fallback.id()),
            "the overflow paints the fallback"
        );
    }

    /// A frame that paints more patterns than the budget keeps them cached, so the next repaint is
    /// all hits: evicting them each frame would decode and upload every one again (the stutter).
    #[test]
    fn a_frame_painting_past_the_budget_does_not_decode_again_on_the_next_repaint() {
        let ctx = egui::Context::default();
        let mut tier = Tier::new(THUMB_SIDE, usize::MAX, 2);
        advance(&ctx);
        let textures: Vec<InkTexture> = (0..4).map(|i| distinct(32, 32, i)).collect();
        for t in &textures {
            tier.texture(&ctx, &t.id, &t.data, None);
        }
        let keys = |tier: &Tier| {
            let mut keys: Vec<String> = tier.entries.keys().cloned().collect();
            keys.sort();
            keys
        };
        let first = keys(&tier);
        advance(&ctx);
        for t in &textures {
            assert!(tier.texture(&ctx, &t.id, &t.data, None).is_some());
        }
        assert_eq!(keys(&tier), first, "the repaint kept every upload the frame drew");
    }

    /// Past the hard ceiling a texture paints with the tier's stable fallback: the same handle on
    /// every repaint, with no decode or upload after the first frame, so an overflowing frame
    /// costs no repeated work.
    #[test]
    fn a_texture_past_the_hard_ceiling_keeps_a_stable_fallback_across_repaints() {
        let ctx = egui::Context::default();
        let mut tier = Tier::new(THUMB_SIDE, usize::MAX, 2);
        advance(&ctx);
        let textures: Vec<InkTexture> = (0..6).map(|i| distinct(32, 32, i)).collect();
        // Six textures in one frame, past the hard bound of four: the overflow paints the fallback.
        let mut first: Vec<Option<egui::TextureId>> = Vec::new();
        for t in &textures {
            first.push(tier.texture(&ctx, &t.id, &t.data, None).map(|h| h.id()));
        }
        assert_eq!(tier.entries.len(), 4, "the hard ceiling still bounds one frame: {}", tier.entries.len());
        let fallback = tier.fallback.clone().expect("the overflow mints the fallback");
        assert!(first.contains(&Some(fallback.id())), "the overflow paints the fallback");
        let decodes = decode_count();
        advance(&ctx);
        let mut second: Vec<Option<egui::TextureId>> = Vec::new();
        for t in &textures {
            second.push(tier.texture(&ctx, &t.id, &t.data, None).map(|h| h.id()));
        }
        assert_eq!(first, second, "the repaint resolves every texture to its stable handle");
        assert_eq!(tier.fallback.clone().map(|h| h.id()), Some(fallback.id()), "the fallback is minted once");
        assert_eq!(decode_count(), decodes, "the repaint decodes nothing: past the item ceiling the fallback answers before any decode");
        assert!(tier.entries.len() <= 4, "repaints never grow the tier past the ceiling");
    }

    /// A new pattern trims a tier that overshot back towards the budget.
    #[test]
    fn a_new_pattern_trims_an_overshot_tier_back_to_the_budget() {
        let ctx = egui::Context::default();
        let mut tier = Tier::new(THUMB_SIDE, usize::MAX, 2);
        advance(&ctx);
        for i in 0..4 {
            let t = distinct(32, 32, i);
            tier.texture(&ctx, &t.id, &t.data, None);
        }
        assert_eq!(tier.entries.len(), 4, "one big frame overshoots to the hard bound");
        advance(&ctx);
        let fresh = distinct(32, 32, 9);
        tier.texture(&ctx, &fresh.id, &fresh.data, None);
        assert_eq!(tier.entries.len(), 2, "a later pattern trims the tier back to its budget");
        assert!(tier.entries.contains_key(&fresh.id), "the new pattern is the one kept");
    }

    /// Stroke textures past the item ceiling keep the stable fallback: the ceiling check must run
    /// before `Cache::stroke` decodes, and the denial must be remembered for the next repaint.
    #[test]
    fn a_stroke_texture_past_the_item_ceiling_decodes_only_once() {
        let ctx = egui::Context::default();
        let mut c = Cache { strokes: Tier::new(MAX_SIDE, usize::MAX, 2), ..Default::default() };
        advance(&ctx);
        let textures: Vec<InkTexture> = (0..6).map(|i| distinct(32, 32, i)).collect();
        let first: Vec<_> = textures.iter().map(|t| c.stroke(&ctx, t).map(|h| h.id())).collect();
        assert_eq!(c.strokes.entries.len(), 4, "the hard item bound holds for stroke uploads");
        let fallback = c.strokes.fallback.clone().expect("the overflow mints the fallback").id();
        assert!(first.contains(&Some(fallback)), "the overflow paints the fallback");
        let decodes = decode_count();
        advance(&ctx);
        let second: Vec<_> = textures.iter().map(|t| c.stroke(&ctx, t).map(|h| h.id())).collect();
        assert_eq!(first, second, "every texture keeps its handle on the repaint");
        assert_eq!(decode_count(), decodes, "a denied texture is not decoded again");
    }

    /// The byte ceiling is checked for strokes too: past twice the budget the denied texture is
    /// cached as an overflow, so a repaint does not decode and upload it just to refuse it again.
    #[test]
    fn a_stroke_texture_past_the_byte_ceiling_decodes_only_once() {
        let ctx = egui::Context::default();
        let one = 32 * 32 * 4;
        let mut c = Cache { strokes: Tier::new(MAX_SIDE, one * 2, 64), ..Default::default() };
        advance(&ctx);
        let textures: Vec<InkTexture> = (0..6).map(|i| distinct(32, 32, i)).collect();
        let first: Vec<_> = textures.iter().map(|t| c.stroke(&ctx, t).map(|h| h.id())).collect();
        assert_eq!(c.strokes.entries.len(), 4, "the hard byte bound holds for stroke uploads");
        assert_eq!(c.strokes.bytes, one * 4);
        let fallback = c.strokes.fallback.clone().expect("the overflow mints the fallback").id();
        assert!(first.contains(&Some(fallback)), "the overflow paints the fallback");
        let decodes = decode_count();
        advance(&ctx);
        let second: Vec<_> = textures.iter().map(|t| c.stroke(&ctx, t).map(|h| h.id())).collect();
        assert_eq!(first, second, "every texture keeps its handle on the repaint");
        assert_eq!(decode_count(), decodes, "a denied texture is not decoded again");
    }

    /// A tier that filled up makes room from the uploads no frame is painting: a texture denied by
    /// a full frame is admitted again once that frame is stale, instead of painting the fallback
    /// for the rest of the session.
    #[test]
    fn a_stroke_texture_denied_by_a_full_frame_returns_once_the_tier_evicts() {
        let ctx = egui::Context::default();
        let mut c = Cache { strokes: Tier::new(MAX_SIDE, usize::MAX, 2), ..Default::default() };
        advance(&ctx);
        let textures: Vec<InkTexture> = (0..4).map(|i| distinct(32, 32, i)).collect();
        for t in &textures {
            c.stroke(&ctx, t);
        }
        assert_eq!(c.strokes.entries.len(), 4, "the tier sits at its hard ceiling");
        // The same frame asks for a fifth texture: nothing it holds is evictable, so the stable
        // fallback paints it and the denial is remembered.
        let denied = distinct(32, 32, 9);
        let painted = c.stroke(&ctx, &denied).map(|h| h.id());
        let fallback = c.strokes.fallback.clone().expect("the overflow mints the fallback").id();
        assert_eq!(painted, Some(fallback), "a full frame still paints the fallback");
        // The next frame has moved on: the uploads it painted are stale, so the tier evicts them
        // and the denied texture comes back instead of being denied for the rest of the session.
        advance(&ctx);
        let retry = c.stroke(&ctx, &denied).map(|h| h.id());
        assert_ne!(retry, Some(fallback), "a denial does not outlive the frame that caused it");
        assert!(c.strokes.entries.contains_key(&denied.id), "the texture is cached again");
    }

    /// A texture refused because the visible uploads leave too little space for it keeps the
    /// fallback across repaints until enough room is free, instead of decoding it on every frame.
    #[test]
    fn a_size_refused_texture_keeps_the_fallback_until_enough_space_is_free() {
        let ctx = egui::Context::default();
        let one = 32 * 32 * 4;
        // The soft budget is two small uploads and the hard ceiling is four, so three visible
        // small strokes leave the tier below its hard ceiling with room for less than the large one.
        let mut c = Cache { strokes: Tier::new(MAX_SIDE, one * 2, 64), ..Default::default() };
        advance(&ctx);
        let visible: Vec<InkTexture> = (0..3).map(|i| distinct(32, 32, i)).collect();
        for t in &visible {
            assert!(c.stroke(&ctx, t).is_some());
        }
        assert_eq!(c.strokes.bytes, one * 3, "below the hard ceiling of four uploads");
        let large = distinct(64, 32, 9); // 64 × 32 RGBA = two small uploads
        let fallback = {
            let first = c.stroke(&ctx, &large).map(|h| h.id());
            let fallback = c.strokes.fallback.clone().expect("the refusal mints the fallback").id();
            assert_eq!(first, Some(fallback), "the large texture is refused and paints the fallback");
            fallback
        };
        let decodes = decode_count();
        assert_eq!(c.stroke(&ctx, &large).map(|h| h.id()), Some(fallback));
        assert_eq!(decode_count(), decodes, "the recorded size refusal is remembered in the same frame");
        // A repaint draws the three visible strokes first: the tier is still not at its hard
        // ceiling, but it still cannot admit the large texture while they are on screen.
        advance(&ctx);
        for t in &visible {
            assert!(c.stroke(&ctx, t).is_some());
        }
        assert_eq!(c.stroke(&ctx, &large).map(|h| h.id()), Some(fallback), "not enough room while the visible strokes stay");
        assert_eq!(decode_count(), decodes, "the repaint does not decode the refused texture again");
        assert_eq!(c.strokes.bytes, one * 3, "the visible uploads are untouched");
        // Once the visible strokes leave the frame, eviction makes room and the texture is admitted.
        advance(&ctx);
        let admitted = c.stroke(&ctx, &large).map(|h| h.id());
        assert_ne!(admitted, Some(fallback), "the texture returns once enough space is free");
        assert!(c.strokes.entries.contains_key(&large.id), "the admitted texture is cached");
        assert_eq!(decode_count(), decodes + 1, "the admission decodes it once");
    }

    /// The byte ceiling is hard too: a frame painting textures past it keeps its own uploads only
    /// up to twice the budget rather than growing the tier without bound.
    #[test]
    fn the_byte_ceiling_holds_even_for_textures_the_frame_paints() {
        let ctx = egui::Context::default();
        let one = 32 * 32 * 4;
        let mut tier = Tier::new(THUMB_SIDE, one * 2, 64);
        advance(&ctx);
        let textures: Vec<InkTexture> = (0..4).map(|i| distinct(32, 32, i)).collect();
        for t in &textures {
            tier.texture(&ctx, &t.id, &t.data, None);
        }
        assert_eq!(tier.entries.len(), 4, "the hard bound is twice the byte budget");
        assert_eq!(tier.bytes, one * 4, "the hard bound is exactly twice the budget: {}", tier.bytes);
        assert!(tier.entries.contains_key(&textures[3].id), "the upload just inserted is kept");
    }

    /// Eviction takes the preview no frame has drawn for longest, keeping the ones still on screen.
    #[test]
    fn the_gallery_tier_drops_the_preview_no_frame_drew_for_longest() {
        let ctx = egui::Context::default();
        let mut tier = Tier::new(THUMB_SIDE, usize::MAX, 2);
        let a = distinct(32, 32, 1);
        let b = distinct(32, 32, 2);
        let c = distinct(32, 32, 3);
        advance(&ctx);
        tier.texture(&ctx, &a.id, &a.data, None);
        advance(&ctx);
        tier.texture(&ctx, &b.id, &b.data, None);
        advance(&ctx);
        tier.texture(&ctx, &a.id, &a.data, None); // still on screen, so it is not the oldest
        advance(&ctx);
        tier.texture(&ctx, &c.id, &c.data, None); // needs room: the preview nothing drew goes
        let keys: Vec<&String> = tier.entries.keys().collect();
        assert!(keys.contains(&&a.id) && keys.contains(&&c.id), "previews painted this frame stay");
        assert!(!keys.contains(&&b.id), "the preview no frame drew for longest is dropped");
        assert_eq!(tier.entries.len(), 2);
        assert_eq!(tier.bytes, 2 * 32 * 32 * 4, "evicted bytes leave the budget");
    }

    /// The renderer enforces the same actual-pixel cap as direct import and rejects a stored
    /// texture whose fields disagree with the image header, so its decode budget and rendering
    /// aspect never trust inconsistent dimensions.
    #[test]
    fn a_texture_over_the_pixel_cap_or_with_inconsistent_dimensions_is_not_rendered() {
        assert!(usable_dimensions(4000, 4000));
        assert!(!usable_dimensions(5000, 4000), "20 million pixels is over the 16 million cap");
        assert!(!usable_dimensions(8192, 8192), "side limits alone do not admit 67 million pixels");
        assert!(!usable_dimensions(0, 1));
        assert!(!usable_dimensions(gridcraft_engine::model::MAX_INK_TEXTURE_SIDE + 1, 1));
        let ctx = egui::Context::default();
        let mut mismatched = ink(png(64, 32), 64, 32);
        mismatched.width = 128;
        assert!(texture(&ctx, &mismatched).is_none(), "stored dimensions that disagree with the header are not rendered");
    }

    /// Bytes that never decoded give no texture rather than a broken upload.
    #[test]
    fn undecodable_bytes_give_no_texture() {
        let ctx = egui::Context::default();
        // A PNG header with no pixels behind it: the store accepts the header, the decoder does not.
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&4u32.to_be_bytes());
        bytes.extend_from_slice(&2u32.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let t = ink(bytes, 4, 2);
        assert!(texture(&ctx, &t).is_none());
    }

    /// The mesh repeats the pattern along the stroke and across its width, as a band rather than a line.
    #[test]
    fn the_mesh_tiles_along_the_stroke_and_across_its_width() {
        let pts = [egui::pos2(0.0, 0.0), egui::pos2(5.0, 0.0), egui::pos2(10.0, 0.0)];
        let m = stroke_mesh(&pts, 4.0, Color32::WHITE, TextureId::Managed(1), 1.0, 5.0);
        assert_eq!(m.vertices.len(), 8, "two points per segment end");
        assert_eq!(m.indices.len(), 12, "two triangles per segment");
        // The ribbon is as wide as the stroke: 4 points across, centred on the line. (A mesh built
        // along the tangent instead of across it collapsed to a line, so nothing showed.)
        let (lo, hi) = m.vertices.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| (lo.min(v.pos.y), hi.max(v.pos.y)));
        assert!((hi - lo - 4.0).abs() < 1e-5, "across the stroke: {lo}..{hi}");
        let (xlo, xhi) = m.vertices.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| (lo.min(v.pos.x), hi.max(v.pos.x)));
        assert!((xlo - 0.0).abs() < 1e-5 && (xhi - 10.0).abs() < 1e-5, "the ribbon runs the stroke, not across it: {xlo}..{xhi}");
        // Two repeats along 20 points with a 5-point tile; one repeat across a 4-point width.
        assert!((m.vertices[4].uv.x - 1.0).abs() < 1e-5);
        assert!((m.vertices[6].uv.x - 2.0).abs() < 1e-5);
        assert!((m.vertices[1].uv.y - 0.8).abs() < 1e-5, "4 / (5 × 1)");
    }

    /// A stroke with no direction still yields a mesh with finite positions and texture coordinates.
    #[test]
    fn a_flat_stroke_keeps_a_finite_mesh() {
        let pts = [egui::pos2(0.0, 0.0), egui::pos2(0.0, 0.0), egui::pos2(0.0, 0.0)];
        let m = stroke_mesh(&pts, 2.0, Color32::WHITE, TextureId::Managed(1), 1.0, 4.0);
        assert!(m.vertices.iter().all(|v| v.pos.x.is_finite() && v.pos.y.is_finite() && v.uv.x.is_finite() && v.uv.y.is_finite()));
    }

    /// A non-square pattern keeps its aspect across the stroke instead of stretching.
    #[test]
    fn a_non_square_pattern_keeps_its_aspect_across_the_width() {
        let pts = [egui::pos2(0.0, 0.0), egui::pos2(10.0, 0.0)];
        // A 2:1 (tall) image repeats half as often across the same width.
        let m = stroke_mesh(&pts, 4.0, Color32::WHITE, TextureId::Managed(1), 2.0, 5.0);
        assert!((m.vertices[1].uv.y - 0.4).abs() < 1e-5);
    }

    /// A mesh needs two points and a positive finite width and tile; anything else gives an empty
    /// mesh rather than geometry with NaNs in it.
    #[test]
    fn a_mesh_needs_two_points_and_positive_sizes() {
        let tex = TextureId::Managed(1);
        let one = [egui::pos2(1.0, 1.0)];
        let two = [egui::pos2(0.0, 0.0), egui::pos2(10.0, 0.0)];
        for (pts, width, tile) in [
            (&one[..], 4.0, 5.0),
            (&two[..], 0.0, 5.0),
            (&two[..], -4.0, 5.0),
            (&two[..], f32::NAN, 5.0),
            (&two[..], f32::INFINITY, 5.0),
            (&two[..], 4.0, 0.0),
            (&two[..], 4.0, -5.0),
            (&two[..], 4.0, f32::NAN),
        ] {
            let m = stroke_mesh(pts, width, Color32::WHITE, tex, 1.0, tile);
            assert!(m.vertices.is_empty() && m.indices.is_empty(), "no mesh for {} points, width {width}, tile {tile}", pts.len());
        }
    }

    /// A non-finite aspect falls back to square instead of poisoning the texture coordinates.
    #[test]
    fn a_non_finite_aspect_falls_back_to_square() {
        let pts = [egui::pos2(0.0, 0.0), egui::pos2(10.0, 0.0)];
        let square = stroke_mesh(&pts, 4.0, Color32::WHITE, TextureId::Managed(1), 1.0, 5.0);
        let nan = stroke_mesh(&pts, 4.0, Color32::WHITE, TextureId::Managed(1), f32::NAN, 5.0);
        assert_eq!(nan.vertices.len(), square.vertices.len());
        assert!(nan.vertices.iter().zip(&square.vertices).all(|(a, b)| a.uv == b.uv));
    }

    /// A stroke that doubles back keeps its ribbon's sides: the turn does not swap the two edges
    /// of the ribbon, which would make the triangles cross.
    #[test]
    fn a_reversal_keeps_the_ribbon_on_one_side() {
        // Right, then straight back: the two directions cancel at the turn.
        let pts = [egui::pos2(0.0, 0.0), egui::pos2(10.0, 0.0), egui::pos2(20.0, 0.0), egui::pos2(10.0, 0.0), egui::pos2(0.0, 0.0)];
        let m = stroke_mesh(&pts, 4.0, Color32::WHITE, TextureId::Managed(1), 1.0, 5.0);
        // Every triangle is wound the same way: the ribbon pinches to the path at the turn (a
        // triangle of no area), while a ribbon that turned over would show a triangle wound the
        // other way, which is the crossing the turn used to cause.
        for tri in m.indices.chunks(3) {
            let p: Vec<egui::Pos2> = tri.iter().map(|i| m.vertices[*i as usize].pos).collect();
            let (a, b) = (p[1] - p[0], p[2] - p[0]);
            let area = a.x * b.y - a.y * b.x;
            assert!(area >= 0.0, "the triangle {p:?} is wound the other way: {area}");
        }
    }

    /// Joins on a short shared segment are bounded and a bevel never moves a corner across the
    /// outgoing segment's inner side.
    #[test]
    fn joined_ribbons_keep_short_shared_segments_and_bevel_sides() {
        let m = stroke_mesh(
            &[egui::pos2(100.0, 100.0), egui::pos2(140.0, 100.0), egui::pos2(140.0, 110.0), egui::pos2(100.0, 110.0)],
            16.0,
            Color32::WHITE,
            TextureId::Managed(1),
            1.0,
            5.0,
        );
        // The middle segment runs from p1=(140,100) to p2=(140,110); its inner corners stay in
        // path order instead of reversing and folding the middle quad.
        assert!(m.vertices[4].pos.y < m.vertices[6].pos.y, "the short shared segment's inner corners keep their order");
        let middle_cover = m
            .indices
            .chunks(3)
            .skip(2)
            .take(2)
            .filter(|t| {
                point_in_triangle(
                    egui::pos2(137.0, 103.5),
                    m.vertices[t[0] as usize].pos,
                    m.vertices[t[1] as usize].pos,
                    m.vertices[t[2] as usize].pos,
                )
            })
            .count();
        assert_eq!(middle_cover, 1, "the short shared segment's own triangles cover it once, not folded over each other");
        let m = stroke_mesh(
            &[egui::pos2(100.0, 100.0), egui::pos2(110.0, 100.0), egui::pos2(100.0, 101.0)],
            4.0,
            Color32::WHITE,
            TextureId::Managed(1),
            1.0,
            5.0,
        );
        let p0 = egui::pos2(110.0, 100.0);
        let dir = (egui::pos2(100.0, 101.0) - p0).normalized();
        let normal = egui::vec2(-dir.y, dir.x);
        assert!((m.vertices[2].pos - p0).dot(egui::vec2(0.0, 1.0)) > 0.0, "the previous segment keeps its own inner corner");
        assert!((m.vertices[4].pos - p0).dot(normal) > 0.0, "the outgoing segment's inner corner keeps its side: {:?}", m.vertices[4].pos);
    }

    /// A near reversal pinches to the path instead of folding a quad with opposite winding.
    #[test]
    fn a_near_reversal_does_not_fold_the_ribbon() {
        for pts in
            [[egui::pos2(0.0, 0.0), egui::pos2(10.0, 0.0), egui::pos2(0.0, 1.0)], [egui::pos2(0.0, 0.0), egui::pos2(10.0, 0.0), egui::pos2(0.0, 2.5)]]
        {
            let m = stroke_mesh(&pts, 4.0, Color32::WHITE, TextureId::Managed(1), 1.0, 5.0);
            for tri in m.indices.chunks(3) {
                let p: Vec<egui::Pos2> = tri.iter().map(|i| m.vertices[*i as usize].pos).collect();
                let (a, b) = (p[1] - p[0], p[2] - p[0]);
                let area = a.x * b.y - a.y * b.x;
                assert!(area >= -1e-3, "the near-reversal triangle {p:?} folds: {area}");
            }
        }
        let m =
            stroke_mesh(&[egui::pos2(0.0, 0.0), egui::pos2(10.0, 0.0), egui::pos2(0.0, 2.5)], 4.0, Color32::WHITE, TextureId::Managed(1), 1.0, 5.0);
        let tail = m.vertices.len();
        let width = (m.vertices[tail - 2].pos - m.vertices[tail - 1].pos).length();
        assert!((width - 4.0).abs() < 1e-3, "the terminal cross-section keeps its width: {width}");
        let m = stroke_mesh(
            &[egui::pos2(100.0, 100.0), egui::pos2(104.0, 100.0), egui::pos2(104.0, 140.0), egui::pos2(108.0, 140.0)],
            16.0,
            Color32::WHITE,
            TextureId::Managed(1),
            1.0,
            5.0,
        );
        assert_eq!(triangle_cover(&m, egui::pos2(103.0, 120.0)), 1, "the middle segment is covered once");
        for tri in m.indices.chunks(3) {
            let p: Vec<egui::Pos2> = tri.iter().map(|i| m.vertices[*i as usize].pos).collect();
            let (a, b) = (p[1] - p[0], p[2] - p[0]);
            let area = a.x * b.y - a.y * b.x;
            assert!(area >= -1e-3, "a bevel triangle folds: {area}");
        }
        let tail = m.vertices.len();
        let width = (m.vertices[tail - 2].pos - m.vertices[tail - 1].pos).length();
        assert!((width - 16.0).abs() < 1e-3, "the final cross-section keeps its width: {width}");
        let right_angle =
            stroke_mesh(&[egui::pos2(0.0, 0.0), egui::pos2(10.0, 0.0), egui::pos2(10.0, 10.0)], 4.0, Color32::WHITE, TextureId::Managed(1), 1.0, 5.0);
        assert_eq!(triangle_cover(&right_angle, egui::pos2(10.5, 0.5)), 1, "the bevel does not overlap the next segment");
    }

    /// The upload admission check measures the decoded size it will retain.
    #[test]
    fn decoded_bytes_match_the_shrunk_upload() {
        assert_eq!(decoded_bytes(1000, 1000, 1024), Some(4_000_000));
        assert_eq!(decoded_bytes(2048, 1024, 1024), Some(1024 * 512 * 4));
        assert_eq!(decoded_bytes(0, 10, 1024), None);
    }

    /// A diagonal stroke is a band the stroke's width wide, not a collapsed line.
    #[test]
    fn a_diagonal_ribbon_is_as_wide_as_the_stroke() {
        // The ribbon is built across the stroke whatever its direction: every vertex lies one
        // half-width from the line, so a diagonal is a band, not a line.
        let pts = [egui::pos2(0.0, 0.0), egui::pos2(10.0, 10.0)];
        let m = stroke_mesh(&pts, 2.0, Color32::WHITE, TextureId::Managed(1), 1.0, 5.0);
        // Each vertex sits one unit (half a width) off the line x = y, so |x - y| = sqrt(2).
        let expected = 2.0_f32.sqrt();
        for v in &m.vertices {
            let off = (v.pos.x - v.pos.y).abs();
            assert!((off - expected).abs() < 1e-4, "{:?} is {off} off the line, not one half-width ({expected})", v.pos);
        }
    }
}
