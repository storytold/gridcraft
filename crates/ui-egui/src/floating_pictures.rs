//! Floating pictures (Insert › Pictures) as textures: decoded once at about the size they are
//! drawn, and kept in a cache per egui context that is bounded by bytes. The cache used to be
//! process-wide, with no limit, decoding every picture at full size and keeping it until the app
//! closed, after its workbook was closed too.
//!
//! One cache, not three (GC-EMF-003D): entries hold the GPU texture (whose CPU pixel bytes are
//! what the budget counts) and are keyed by payload allocation, so drawing objects sharing the
//! bytes share the entry. The parsed metafile is not retained between decodes: the 003D release
//! baseline measured parse at 0.02-0.66 ms against 1.1-11 ms of rasterization, so re-parsing on
//! a resize is noise next to the rasterizer, while a retained `Picture` would hold bitmap bytes
//! the budget cannot see. Transient parse/raster peaks stay bounded by the `gridcraft-vector`
//! limits, not by this cache.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Cursor;
use std::sync::{Arc, Mutex, Weak};

use egui::TextureHandle;
use gridcraft_engine::model::Image;
use gridcraft_vector::{FontResolver, MetafileError, RenderLimits, TextLimits};

/// Larger pictures are not decoded: the header is read first, so nothing is allocated for them.
const MAX_SIDE: u32 = 16_384;
const MAX_PIXELS: u64 = 64_000_000;
const MAX_DECODE_BYTES: u64 = 512 * 1024 * 1024;
/// A texture is never wider or taller than this (nor than the GPU allows).
const MAX_TEXTURE_SIDE: u32 = 4096;
/// The smallest texture side, so a picture drawn small and zoomed in a little isn't decoded again.
const MIN_TEXTURE_SIDE: u32 = 64;
/// Pictures drawn in the last frame stay whatever this says, so none turns into a placeholder;
/// the others are dropped, least recently drawn first, to keep the cache under it.
const MAX_CACHE_BYTES: usize = 128 * 1024 * 1024;
const MAX_CACHE_ITEMS: usize = 4096;
/// Pixels of new metafile rasters admitted in one frame. 003B measured 2560x1440
/// (3.7M px) at 13-42 ms and 4096x4096 at 54-105 ms; one larger picture is still
/// admitted alone, so a huge picture cannot be starved. This bounds work, not
/// frame duration: rasterization stays synchronous in 003C.
const MAX_METAFILE_PIXELS_PER_FRAME: u64 = 4 * 1024 * 1024;

/// Conservative screen profile: the defaults GridCraft shows, tightened to what
/// the synthetic corpus and 003B measurements justify. The library's absolute
/// limits still apply on top.
fn metafile_limits() -> RenderLimits {
    RenderLimits {
        max_encoded_bytes: 32 * 1024 * 1024,
        max_items: 20_000,
        max_path_ops: 100_000,
        max_bitmap_bytes: 32 * 1024 * 1024,
        max_bitmap_side: 4096,
        max_clip_layers: 512,
        max_placed_elements: 100_000,
        ..RenderLimits::DEFAULT
    }
}

/// A picture payload: its workbook and its payload allocation. The object id is deliberately
/// not part of the identity: several drawing objects can share one payload allocation (the
/// XLSX reader shares one `Arc` per media part), and those share one entry and texture instead
/// of rasterizing the same bytes once per object (GC-EMF-003D). The pointer plus the weak
/// source below distinguish a same-length replacement: a dead weak entry is never reused, and
/// a live allocation's address cannot be reused. Object ids are per workbook, so the doc is
/// kept: two open workbooks never share an entry, even for equal bytes.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct Key {
    doc: u64,
    data: usize,
    len: usize,
}

#[derive(Default)]
struct Cache {
    /// One payload can need several rasters at once (the same picture drawn large here and
    /// small there, or stretched differently): each compatible size/aspect is a variant entry
    /// in this payload's list, kept under the one global byte budget (GC-EMF-003D-R1 §2).
    /// A single entry per payload thrashed: alternating sizes evicted each other every frame.
    entries: HashMap<Key, Vec<Entry>>,
    bytes: usize,
    /// The open workbooks when the cache was last pruned.
    docs: Vec<u64>,
    /// The frame the metafile work below was counted in, and how many pixels it admitted.
    work_frame: u64,
    work_pixels: u64,
    /// Frame in which the queue front already consumed its one budget
    /// bypass (CR-034 R1 011C): a front key denied by earlier newcomers in
    /// the same frame may still rasterize once, so a steady stream of new
    /// uncacheable pictures cannot starve waiters forever.
    bypass_frame: Option<u64>,
    /// Developer counters (GC-EMF-003D-R1 §5): plain increments and one clock read per
    /// picture call, so recording costs nothing next to a decode. This measures floating
    /// picture processing only, not the whole frame.
    stats: CacheStats,
    /// Font generation the retained text entries were rasterized with (GC-EMF-004D §4).
    /// A change evicts only text entries; raster and textless-metafile entries stay.
    fonts_generation: Option<u64>,
    /// Metafile payloads deferred by the per-frame work budget or finished
    /// without entering the cache, in turn order (CR-034): only the front
    /// key may spend budget while others wait, so fixed paint order cannot
    /// starve later pictures behind an uncacheable first one. Entries carry
    /// a weak source so removed/replaced payloads prune instead of blocking
    /// the queue forever, and an age stamp so a front key that stays
    /// off-screen expires (it re-queues when it next appears).
    deferred_queue: VecDeque<DeferredKey>,
    /// Requests made in `request_frame`: (payload key, raster target)
    /// for every `texture`/`admit` call. When the frame advances, this
    /// completed set decides obsolete-target retirement (GC-EMF-012A
    /// §3): a queued target retires only if its payload was drawn in
    /// the completed frame at *other* targets and this target was not
    /// requested — never mid-frame, so paint order within a frame
    /// cannot cancel a target a later placement still needs.
    request_frame: u64,
    frame_requests: HashSet<(Key, (u32, u32))>,
}

/// One queued deferred payload at one requested raster target
/// (CR-034 R1, target-aware since GC-EMF-012 C2): the same payload can
/// legitimately wait at several sizes, and a size nobody requests any
/// more (zoomed back out) must not block the queue.
struct DeferredKey {
    key: Key,
    source: Weak<Vec<u8>>,
    target: (u32, u32),
    last_frame: u64,
}

/// Shared paint epoch for every viewport sharing this cache (CR2 F5): the
/// root viewport paints each frame, and immediate child windows paint
/// inside that root pass. Their per-viewport `cumulative_frame_nr` values
/// differ, so retirement and frame accounting use the root's completed
/// frame number instead; root and every child in one pass share it.
fn paint_epoch(ctx: &egui::Context) -> u64 {
    ctx.cumulative_frame_nr_for(egui::ViewportId::ROOT)
}

/// Bound on queued deferred payloads; beyond it, new deferrals are simply
/// not queued (they still get budget admission when their turn in paint
/// order comes, and re-queue later if still uncacheable).
const MAX_DEFERRED_KEYS: usize = 1024;
/// Frames a queued key may go uncalled (off-screen, inactive sheet) before
/// it stops blocking the queue front; it re-queues when next painted.
const DEFERRED_STALE_FRAMES: u64 = 120;

#[derive(Default)]
struct CacheStats {
    hits: u64,
    misses: u64,
    rasterizations: u64,
    deferred: u64,
    evictions: u64,
    raster_ms_total: f64,
    /// Completed per-frame floating-picture work in milliseconds, oldest first, capped.
    frame_work_ms: Vec<f64>,
    cur_frame: u64,
    cur_work_ms: f64,
    cur_started: bool,
}

const MAX_FRAME_SAMPLES: usize = 8192;

impl CacheStats {
    fn note_work(&mut self, frame: u64, ms: f64) {
        if self.cur_started && frame != self.cur_frame {
            self.frame_work_ms.push(self.cur_work_ms);
            if self.frame_work_ms.len() > MAX_FRAME_SAMPLES {
                self.frame_work_ms.remove(0);
            }
            self.cur_work_ms = 0.0;
        }
        self.cur_started = true;
        self.cur_frame = frame;
        self.cur_work_ms += ms;
    }

    #[cfg(test)]
    fn frame_work_samples(&self) -> Vec<f64> {
        let mut samples = self.frame_work_ms.clone();
        if self.cur_started && self.cur_work_ms > 0.0 {
            samples.push(self.cur_work_ms);
        }
        samples
    }
}

#[cfg(test)]
fn percentile(samples: &[f64], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((p / 100.0) * (sorted.len() - 1) as f64).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

/// Why a picture failed permanently (as opposed to a temporary budget or capacity deferral).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PictureFailure {
    /// The picture holds a feature the renderer cannot draw faithfully.
    Unsupported,
    /// The picture is damaged, malformed or not a recognizable picture.
    Invalid,
    /// The picture is over a size or resource limit.
    TooLarge,
}

impl PictureFailure {
    /// A translated-message key (`i18n::Language::tr`) explaining the placeholder.
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Unsupported => "This picture uses a feature that cannot be displayed.",
            Self::Invalid => "This picture is damaged or cannot be displayed.",
            Self::TooLarge => "This picture is too large to display.",
        }
    }
}

/// What `texture` found for a requested picture placement.
#[derive(Clone)]
pub(crate) enum PictureTexture {
    /// A cached or freshly decoded texture.
    Ready(TextureHandle),
    /// Temporarily waiting for a work budget or cache slot: draw the neutral placeholder and
    /// do not warn; a repaint or later demand will retry.
    Deferred,
    /// Permanently refused: draw a placeholder that explains why.
    Failed(PictureFailure),
}

impl PictureTexture {
    pub(crate) fn failure(&self) -> Option<PictureFailure> {
        match self {
            Self::Ready(_) | Self::Deferred => None,
            Self::Failed(failure) => Some(*failure),
        }
    }

    #[cfg(test)]
    fn ready(self) -> Option<TextureHandle> {
        match self {
            Self::Ready(texture) => Some(texture),
            Self::Deferred | Self::Failed(_) => None,
        }
    }
}

struct Entry {
    /// `None` when the picture can't be decoded or is a capacity placeholder.
    texture: Option<TextureHandle>,
    /// Why decoding failed permanently; `None` with `texture == None` is an overflow placeholder.
    failure: Option<PictureFailure>,
    bytes: usize,
    /// The longest side it was decoded for; `u32::MAX` when it holds all there is (the source
    /// size or the largest texture allowed), or when it can't be decoded.
    side: u32,
    /// The pixels actually decoded or rasterized; `(0, 0)` for a failure.
    size: (u32, u32),
    /// Whether `size` is the exact raster target (a metafile) rather than a source image's shape.
    metafile: bool,
    /// A size-dependent failure is reused only for the exact target that failed.
    exact: bool,
    /// A bounded lower-resolution raster standing in for this exact requested target.
    reduced_for: Option<(u32, u32)>,
    /// Rasterized through the font resolver (or a failed metafile decode after text layout was
    /// attempted): invalidated when the font generation changes.
    text: bool,
    used: u64,
    /// The payload this entry was made from, so an address reused by a new allocation is stale.
    source: Weak<Vec<u8>>,
}

/// How far a cached metafile raster's aspect ratio may differ from the target's before it is
/// rasterized again. GC-EMF-003D-R1 §3 measured squashing a cached raster to a stretched
/// aspect against a direct one: on stroke-heavy content the mean pixel difference grew from
/// 0.79 at 5% stretch to 1.22 at 10% and 2.50 at 25% (max 75 -> 213), on pattern content from
/// 2.0 to 2.5 with differences already at 5%. Geometry stays affine either way; what grows is
/// stroke/dash sampling blur, clearly by 20-25%. 10% sits above the few-percent aspect jitter
/// that target rounding produces at bucket sizes (>=64px), and with variants retained its
/// cost is one extra raster per genuinely stretched shape, not a re-decode per frame.
const MAX_ASPECT_CHANGE: f64 = 1.10;

/// Variants kept per payload. The binding limit is the global byte/item budget; this only
/// stops a continuous resize drag from accumulating unbounded variants within a few frames.
const MAX_VARIANTS_PER_PAYLOAD: usize = 64;

fn aspect_compatible(size: (u32, u32), target: (u32, u32)) -> bool {
    let cached = f64::from(size.0.max(1)) / f64::from(size.1.max(1));
    let want = f64::from(target.0.max(1)) / f64::from(target.1.max(1));
    let ratio = cached / want;
    (1.0 / MAX_ASPECT_CHANGE..=MAX_ASPECT_CHANGE).contains(&ratio)
}

/// Symmetric aspect distance for picking the closest retained variant (0 = same aspect).
fn aspect_distance(size: (u32, u32), target: (u32, u32)) -> f64 {
    let cached = f64::from(size.0.max(1)) / f64::from(size.1.max(1));
    let want = f64::from(target.0.max(1)) / f64::from(target.1.max(1));
    (cached / want).ln().abs()
}

impl Entry {
    /// Whether this entry's pixels are at least as large as `target` on both
    /// sides. A rasterized metafile is not a square bucket: both sides matter,
    /// and so does the aspect ratio for a real texture (a remembered failure
    /// has sentinel sizes and no aspect to compare). A size-dependent failure
    /// covers only the exact target that failed.
    fn covers(&self, target: (u32, u32), side: u32) -> bool {
        if self.side < side {
            return false;
        }
        if self.reduced_for == Some(target) {
            return true;
        }
        if !self.metafile {
            return true;
        }
        if self.exact {
            return self.size == target;
        }
        if !(self.size.0 >= target.0 && self.size.1 >= target.1) {
            return false;
        }
        self.texture.is_none() || aspect_compatible(self.size, target)
    }
}

type PreviousTexture = Option<(TextureHandle, (u32, u32))>;

enum Hit {
    Ready(TextureHandle),
    Failed(PictureFailure),
    Overflow,
}

enum MetafilePlan {
    Decode { target: (u32, u32), reduced_for: Option<(u32, u32)> },
    Previous(TextureHandle),
    Placeholder,
}

impl Cache {
    /// Drops every text entry (font generation changed, GC-EMF-004D §4). Raster and
    /// textless-metafile entries stay; failed metafile entries re-try under the new fonts.
    fn evict_text_entries(&mut self) {
        let mut removed = Vec::new();
        for (key, variants) in self.entries.iter_mut() {
            let before: usize = variants.iter().map(|e| e.bytes).sum();
            variants.retain(|e| !e.text);
            let kept: usize = variants.iter().map(|e| e.bytes).sum();
            if kept != before {
                self.bytes = self.bytes.saturating_sub(before.saturating_sub(kept));
                self.stats.evictions += 1;
            }
            if variants.is_empty() {
                removed.push(*key);
            }
        }
        for key in removed {
            self.entries.remove(&key);
        }
    }

    /// Drops the pictures of workbooks that are no longer open.
    fn forget_closed(&mut self, open: &[u64]) {
        if self.docs == open {
            return;
        }
        self.entries.retain(|key, variants| {
            let keep = open.contains(&key.doc);
            if !keep {
                let held: usize = variants.iter().map(|e| e.bytes).sum();
                self.bytes = self.bytes.saturating_sub(held);
            }
            keep
        });
        self.deferred_queue.retain(|e| open.contains(&e.key.doc));
        self.docs = open.to_vec();
    }

    /// The texture for picture `key` drawn into `want` pixels, timed into the stats counters.
    fn texture(&mut self, ctx: &egui::Context, key: Key, source: &Arc<Vec<u8>>, want: (u32, u32)) -> PictureTexture {
        let started = crate::monotonic_ms();
        let frame = paint_epoch(ctx);
        let result = self.texture_inner(ctx, key, source, want);
        self.stats.note_work(frame, crate::monotonic_ms() - started);
        result
    }

    /// If the font generation moved since the retained text entries were rasterized, drop
    /// them (only when a resolver already exists, so textless books never trigger font
    /// discovery for this check). A failed first decode may not have recorded a generation
    /// yet, so any retained text entry (including a negative one) triggers the comparison.
    /// Looks up a covering variant for `target` and the closest real texture (`previous`).
    fn lookup_variant(&mut self, key: Key, target: (u32, u32), side: u32, frame: u64) -> (Option<Hit>, PreviousTexture) {
        let mut previous = None;
        let mut hit = None;
        if let Some(variants) = self.entries.get_mut(&key) {
            let mut best: Option<(usize, f64)> = None;
            for (i, entry) in variants.iter_mut().enumerate() {
                if entry.source.strong_count() == 0 {
                    continue;
                }
                if entry.covers(target, side) {
                    entry.used = frame;
                    hit = Some(match (&entry.texture, entry.failure) {
                        (Some(texture), _) => Hit::Ready(texture.clone()),
                        (None, Some(failure)) => Hit::Failed(failure),
                        (None, None) => Hit::Overflow,
                    });
                    break;
                }
                if entry.texture.is_some() {
                    let d = aspect_distance(entry.size, target);
                    if best.is_none_or(|(_, bd)| d < bd) {
                        best = Some((i, d));
                    }
                }
            }
            if let Some((i, _)) = best {
                variants[i].used = frame;
                if let Some(tex) = &variants[i].texture {
                    previous = Some((tex.clone(), variants[i].size));
                }
            }
        }
        (hit, previous)
    }

    /// Resolves a lookup hit; returns `None` only when an overflow placeholder found free room
    /// and the caller should proceed as a miss to rasterize the target.
    fn resolve_hit(&mut self, hit: Hit, key: Key, target: (u32, u32), frame: u64, source: &Arc<Vec<u8>>) -> Option<PictureTexture> {
        match hit {
            Hit::Ready(texture) => {
                self.stats.hits += 1;
                // A cached variant covers this exact queued target (including a smaller
                // placement served by a larger variant): retire it now so it cannot block
                // later queued pictures. Other targets of this payload stay queued for later
                // placements this frame; obsolete ones retire at the frame boundary.
                let source_weak = Arc::downgrade(source);
                self.deferred_queue.retain(|e| !(e.key == key && e.source.ptr_eq(&source_weak) && e.target == target));
                Some(PictureTexture::Ready(texture))
            }
            Hit::Failed(failure) => {
                self.stats.hits += 1;
                Some(PictureTexture::Failed(failure))
            }
            Hit::Overflow => {
                let full_bytes = metafile_raster_bytes(target);
                self.evict_for(frame, full_bytes);
                if self.can_retain(full_bytes) {
                    if let Some(variants) = self.entries.get_mut(&key) {
                        variants.retain(|e| !(e.texture.is_none() && e.failure.is_none() && e.metafile && e.exact && e.size == target));
                    }
                    if self.entries.get(&key).is_some_and(|v| v.is_empty()) {
                        self.entries.remove(&key);
                    }
                    None
                } else {
                    // CR4-11: a capacity placeholder is stable under unchanged demand; it is
                    // checked for free room above, but never re-rasterizes while the visible
                    // cache remains full.
                    self.stats.hits += 1;
                    Some(PictureTexture::Deferred)
                }
            }
        }
    }

    /// Plans how to rasterize one metafile target inside the remaining cache budget: full
    /// target, bounded lower-resolution variant, previous compatible raster, or a stable
    /// capacity placeholder.
    fn plan_metafile_target(&mut self, target: (u32, u32), frame: u64, previous: &Option<(TextureHandle, (u32, u32))>) -> MetafilePlan {
        let full_bytes = metafile_raster_bytes(target);
        self.evict_for(frame, full_bytes);
        if self.can_retain(full_bytes) {
            return MetafilePlan::Decode { target, reduced_for: None };
        }
        let headroom = MAX_CACHE_BYTES.saturating_sub(self.bytes);
        let reduced = if self.variant_count() < MAX_CACHE_ITEMS { reduced_target(target, headroom) } else { None };
        if let Some(size) = reduced {
            if size != target {
                let admitted = u64::from(target.0).saturating_mul(u64::from(target.1));
                let actual = u64::from(size.0).saturating_mul(u64::from(size.1));
                self.work_pixels = self.work_pixels.saturating_sub(admitted.saturating_sub(actual));
                return MetafilePlan::Decode { target: size, reduced_for: Some(target) };
            }
            return MetafilePlan::Decode { target, reduced_for: None };
        }
        if let Some((texture, size)) = previous
            && aspect_compatible(*size, target)
        {
            return MetafilePlan::Previous(texture.clone());
        }
        MetafilePlan::Placeholder
    }

    fn sync_font_generation(&mut self, ctx: &egui::Context) {
        if let Some(resolver) = peek_font_resolver(ctx)
            && self.fonts_generation != Some(resolver.generation())
            && self.entries.values().flatten().any(|e| e.text)
        {
            let generation = resolver.generation();
            self.evict_text_entries();
            self.fonts_generation = Some(generation);
        }
    }

    fn texture_inner(&mut self, ctx: &egui::Context, key: Key, source: &Arc<Vec<u8>>, want: (u32, u32)) -> PictureTexture {
        self.sync_font_generation(ctx);
        let data = source.as_slice();
        let frame = paint_epoch(ctx);
        let longest = want.0.max(want.1).max(1);
        let side = texture_side(longest, ctx.input(|i| i.max_texture_side));
        let scale = f32::from(u16::try_from(side).unwrap_or(u16::MAX)) / longest as f32;
        let target = (((want.0 as f32 * scale).round() as u32).max(1).min(side), ((want.1 as f32 * scale).round() as u32).max(1).min(side));
        self.note_request(frame, key, target);
        // Variants already decoded for this payload. A covering variant is a hit. Otherwise
        // remember the closest real texture as `previous`: while a re-rasterization waits for
        // its frame's budget turn it may keep drawing, but only within the aspect tolerance -
        // a squashed stand-in at a very different aspect is worse than the placeholder the
        // grid paints for a missing texture (GC-EMF-003D-R1 section 4).
        let (hit, previous) = self.lookup_variant(key, target, side, frame);
        if let Some(found) = hit
            && let Some(status) = self.resolve_hit(found, key, target, frame, source)
        {
            return status;
        }
        self.stats.misses += 1;
        let raster_format = image::guess_format(data).ok();
        let is_metafile = raster_format.is_none() && gridcraft_vector::detect_format(data).is_ok();
        if is_metafile {
            let pixels = u64::from(target.0).saturating_mul(u64::from(target.1));
            if !self.admit_metafile_work(ctx, key, source, target, frame, pixels) {
                // Another frame will get its turn; do not cache a placeholder as a failure,
                // and keep every retained variant until then.
                return match previous.filter(|(_, size)| aspect_compatible(*size, target)) {
                    Some((tex, _)) => PictureTexture::Ready(tex),
                    None => PictureTexture::Deferred,
                };
            }
        }
        // Not cached for this target, or stale: decode this variant alongside the others.
        // Variants whose payload allocation died (same address, new bytes) are pruned here.
        if let Some(variants) = self.entries.get_mut(&key) {
            let held: usize = variants.iter().map(|e| e.bytes).sum();
            variants.retain(|e| e.source.strong_count() > 0);
            let kept: usize = variants.iter().map(|e| e.bytes).sum();
            self.bytes = self.bytes.saturating_sub(held.saturating_sub(kept));
        }
        if self.entries.get(&key).is_some_and(|v| v.is_empty()) {
            self.entries.remove(&key);
        }
        // CR4-11: when the full metafile raster does not fit the remaining cache, keep a
        // bounded lower-resolution variant that does; if none fits even after evicting stale
        // entries, retain a stable capacity placeholder (no repeated rasterize-and-discard).
        let mut planned_target = target;
        let mut reduced_for = None;
        if is_metafile {
            match self.plan_metafile_target(target, frame, &previous) {
                MetafilePlan::Decode { target, reduced_for: reduced } => {
                    planned_target = target;
                    reduced_for = reduced;
                }
                MetafilePlan::Previous(texture) => return PictureTexture::Ready(texture),
                MetafilePlan::Placeholder => {
                    let source_weak = Arc::downgrade(source);
                    self.deferred_queue.retain(|e| !(e.key == key && e.source.ptr_eq(&source_weak) && e.target == target));
                    self.push_capacity_placeholder(key, side, target, frame, source);
                    self.stats.deferred += 1;
                    return PictureTexture::Deferred;
                }
            }
        }
        let mut reason = None;
        let mut failure = None;
        let mut exact = false;
        let mut used_fonts = false;
        let mut used_generation = 0u64;
        let decode_started = crate::monotonic_ms();
        let decoded = if let Some(format) = raster_format {
            decode(data, format, side)
        } else if is_metafile {
            let ctx2 = ctx.clone();
            let decoded = decode_metafile_detailed(data, planned_target.0, planned_target.1, move || font_resolver(&ctx2));
            used_fonts = decoded.used_fonts;
            used_generation = decoded.generation;
            match decoded.result {
                Ok((image, loss)) => {
                    // Once per decode (entry creation), never per frame: the same
                    // once-per-negative-entry discipline as failures below.
                    if let Some(loss) = loss {
                        log::warn!("floating picture ({} bytes): {loss}", key.len);
                    }
                    Some((image, false))
                }
                Err(error) => {
                    // A target-dependent failure (too many pixels, overflow, placement)
                    // may succeed at a smaller target, so only the exact target that
                    // failed is cached. Target-independent refusals such as unsupported
                    // features are decoded again at each new size, bounded by variants.
                    exact = target_dependent_failure(&error);
                    failure = Some(classify_metafile_failure(&error));
                    reason = Some(error);
                    None
                }
            }
        } else {
            None
        };
        if !is_metafile && decoded.is_none() {
            failure = Some(PictureFailure::Invalid);
        }
        if raster_format.is_some() || is_metafile {
            self.stats.rasterizations += 1;
            self.stats.raster_ms_total += crate::monotonic_ms() - decode_started;
        }
        let bytes = decoded.as_ref().map_or(0, |(image, _)| image.pixels.len().saturating_mul(4));
        self.evict_for(frame, bytes);
        if is_metafile && decoded.is_some() && !self.can_retain(bytes) {
            // Defensive fallback: the planned size should fit, but never keep an
            // unretainable texture alternating with placeholders.
            let source_weak = Arc::downgrade(source);
            self.deferred_queue.retain(|e| !(e.key == key && e.source.ptr_eq(&source_weak) && e.target == target));
            if let Some((texture, size)) = previous.as_ref()
                && aspect_compatible(*size, target)
            {
                return PictureTexture::Ready(texture.clone());
            }
            self.push_capacity_placeholder(key, side, target, frame, source);
            self.stats.deferred += 1;
            return PictureTexture::Deferred;
        }
        let (texture, entry_side, size) = match decoded {
            Some((image, complete)) => {
                let size = (image.size[0] as u32, image.size[1] as u32);
                let texture = ctx.load_texture(format!("img{:x}", key.data), image, egui::TextureOptions::LINEAR);
                (Some(texture), if complete { u32::MAX } else { side }, size)
            }
            None => {
                if let Some(error) = &reason {
                    // Once per new negative entry, not once per frame.
                    log::warn!("floating picture ({} bytes): {error}", key.len);
                }
                if exact { (None, side, target) } else { (None, u32::MAX, (u32::MAX, u32::MAX)) }
            }
        };
        // Eviction only frees entries used before this frame, so a workbook covered in same-frame
        // pictures can leave the cache unable to make room. Then draw the texture without
        // retaining it: the handle is dropped at the end of the frame and the GPU memory goes
        // with it, instead of the budget being outflanked (finding: cache admission).
        if !is_metafile && (self.variant_count() >= MAX_CACHE_ITEMS || self.bytes.saturating_add(bytes) > MAX_CACHE_BYTES) {
            return match texture {
                Some(texture) => PictureTexture::Ready(texture),
                None => PictureTexture::Failed(failure.unwrap_or(PictureFailure::Invalid)),
            };
        }
        self.cap_payload_variants(key);
        self.adopt_font_generation(used_fonts, used_generation);
        // Parse failures happened before any resolver was created and stay separate from
        // font-dependent failures (CR4-09): only the latter record the revision and retry
        // when the font generation moves.
        let entry_text = used_fonts;
        self.bytes = self.bytes.saturating_add(bytes);
        self.entries.entry(key).or_default().push(Entry {
            texture: texture.clone(),
            failure,
            bytes,
            side: entry_side,
            size,
            metafile: is_metafile,
            exact,
            reduced_for,
            text: entry_text,
            used: frame,
            source: Arc::downgrade(source),
        });
        // Retained entries leave the deferred queue (CR-034) - only the
        // served target; other sizes of the same payload stay queued.
        let source_weak = Arc::downgrade(source);
        self.deferred_queue.retain(|e| !(e.key == key && e.source.ptr_eq(&source_weak) && e.target == target));
        match texture {
            Some(texture) => PictureTexture::Ready(texture),
            None => PictureTexture::Failed(failure.unwrap_or(PictureFailure::Invalid)),
        }
    }

    fn can_retain(&self, bytes: usize) -> bool {
        self.variant_count() < MAX_CACHE_ITEMS && self.bytes.saturating_add(bytes) <= MAX_CACHE_BYTES
    }

    /// Retains the stable capacity-placeholder entry for one exact metafile target, keeping the
    /// item budget: at the item cap the least recently used placeholder is replaced, and if no
    /// placeholder exists the request still returns Deferred without growing the cache.
    fn push_capacity_placeholder(&mut self, key: Key, side: u32, target: (u32, u32), frame: u64, source: &Arc<Vec<u8>>) {
        self.cap_payload_variants(key);
        if self.variant_count() >= MAX_CACHE_ITEMS {
            let oldest = self
                .entries
                .iter()
                .flat_map(|(k, variants)| variants.iter().enumerate().map(move |(i, e)| (*k, i, e.used, e)))
                .filter(|(_, _, _, e)| e.texture.is_none() && e.failure.is_none() && e.metafile)
                .min_by_key(|(_, _, used, _)| *used)
                .map(|(k, i, _, _)| (k, i));
            let Some((old_key, old_index)) = oldest else { return };
            if let Some(variants) = self.entries.get_mut(&old_key) {
                variants.remove(old_index);
                if variants.is_empty() {
                    self.entries.remove(&old_key);
                }
                self.stats.evictions += 1;
            }
        }
        self.entries.entry(key).or_default().push(Entry {
            texture: None,
            failure: None,
            bytes: 0,
            side,
            size: target,
            metafile: true,
            exact: true,
            reduced_for: None,
            text: false,
            used: frame,
            source: Arc::downgrade(source),
        });
    }

    /// Per-payload variant cap: drop this payload's least recently used variant first.
    fn cap_payload_variants(&mut self, key: Key) {
        if let Some(variants) = self.entries.get_mut(&key)
            && variants.len() >= MAX_VARIANTS_PER_PAYLOAD
            && let Some(i) = variants.iter().enumerate().min_by_key(|(_, e)| e.used).map(|(i, _)| i)
        {
            let evicted = variants.remove(i);
            self.bytes = self.bytes.saturating_sub(evicted.bytes);
            self.stats.evictions += 1;
        }
    }

    /// Records the generation a fonts decode used, dropping stale text entries first.
    fn adopt_font_generation(&mut self, used_fonts: bool, generation: u64) {
        if used_fonts && self.fonts_generation.is_some_and(|g| g != generation) {
            self.evict_text_entries();
        }
        if used_fonts {
            self.fonts_generation = Some(generation);
        }
    }

    fn variant_count(&self) -> usize {
        self.entries.values().map(Vec::len).sum()
    }

    /// Evicts least-recently-used variants (used before this frame) until
    /// ytes more fits the cache budgets or nothing evictable remains.
    fn evict_for(&mut self, frame: u64, bytes: usize) {
        while self.variant_count() >= MAX_CACHE_ITEMS || self.bytes.saturating_add(bytes) > MAX_CACHE_BYTES {
            let oldest = self
                .entries
                .iter()
                .flat_map(|(k, variants)| variants.iter().enumerate().map(move |(i, e)| (*k, i, e.used)))
                .filter(|(_, _, used)| used.saturating_add(1) < frame)
                .min_by_key(|(_, _, used)| *used)
                .map(|(k, i, _)| (k, i));
            let Some((oldest_key, oldest_index)) = oldest else { break };
            let evicted = self.entries.get_mut(&oldest_key).map(|variants| variants.remove(oldest_index));
            if let Some(entry) = evicted {
                self.stats.evictions += 1;
                self.bytes = self.bytes.saturating_sub(entry.bytes);
            }
            if self.entries.get(&oldest_key).is_some_and(|v| v.is_empty()) {
                self.entries.remove(&oldest_key);
            }
        }
    }

    /// CR-034 admission with fairness: a queued key behind the front yields
    /// without spending budget (an uncacheable picture re-queues at the
    /// back on completion, so the next frame serves the waiting pictures
    /// instead of re-rasterizing it first again); the front or an unqueued
    /// key goes through the per-frame pixel budget, queueing on denial.
    /// Returns whether this call may rasterize now.
    /// Records one placement's request for `frame` and, on the first
    /// request of a new frame, retires queued targets made obsolete by
    /// the just-completed frame (see `frame_requests`).
    fn note_request(&mut self, frame: u64, key: Key, target: (u32, u32)) {
        if frame != self.request_frame {
            self.retire_obsolete_targets();
            self.frame_requests.clear();
            self.request_frame = frame;
        }
        self.frame_requests.insert((key, target));
    }

    /// A queued (payload, target) retires iff the completed frame drew
    /// the payload at some target but not this one (e.g. zoomed back
    /// out): payloads not drawn at all keep their place until the
    /// staleness prune, and targets requested in the completed frame
    /// are never touched — regardless of paint order within the frame.
    fn retire_obsolete_targets(&mut self) {
        if self.frame_requests.is_empty() {
            return;
        }
        let drawn: HashSet<Key> = self.frame_requests.iter().map(|(key, _)| *key).collect();
        let done = &self.frame_requests;
        self.deferred_queue.retain(|e| !(drawn.contains(&e.key) && !done.contains(&(e.key, e.target))));
    }

    fn admit_metafile_work(&mut self, ctx: &egui::Context, key: Key, source: &Arc<Vec<u8>>, target: (u32, u32), frame: u64, pixels: u64) -> bool {
        self.note_request(frame, key, target);
        let source_weak = Arc::downgrade(source);
        let matches = |e: &DeferredKey| e.key == key && e.source.ptr_eq(&source_weak) && e.target == target;
        // Prune dead payloads (removed/replaced pictures) and keys unseen
        // for too long (scrolled off, inactive sheet): neither may block
        // the queue front forever (CR-034 R1).
        self.deferred_queue.retain(|e| e.source.upgrade().is_some() && frame.saturating_sub(e.last_frame) <= DEFERRED_STALE_FRAMES);
        // CR2 C3: observing a live waiter refreshes its age even when it
        // must yield this frame — visible waiters never expire.
        if let Some(entry) = self.deferred_queue.iter_mut().find(|e| matches(e)) {
            entry.last_frame = frame;
        }
        let at_front = self.deferred_queue.front().is_some_and(matches);
        if self.deferred_queue.iter().any(matches) && !at_front {
            self.stats.deferred += 1;
            ctx.request_repaint();
            return false;
        }
        if !self.admit_work(frame, pixels) {
            // Queue front bypass (once per frame): newcomers painted
            // earlier this frame may have spent the budget; without this,
            // a steady stream of new uncacheable pictures painted first
            // would starve the waiting front key indefinitely. The bypass
            // is accounted into work_pixels like any admission.
            if at_front && self.bypass_frame != Some(frame) {
                self.bypass_frame = Some(frame);
                self.work_pixels = self.work_pixels.saturating_add(pixels);
                return true;
            }
            if !self.deferred_queue.iter().any(matches) && self.deferred_queue.len() < MAX_DEFERRED_KEYS {
                self.deferred_queue.push_back(DeferredKey { key, source: source_weak, target, last_frame: frame });
            }
            self.stats.deferred += 1;
            ctx.request_repaint();
            return false;
        }
        true
    }

    /// Admits one frame's metafile raster work. A single picture larger than the
    /// budget is admitted alone, so it cannot be starved by smaller ones.
    fn admit_work(&mut self, frame: u64, pixels: u64) -> bool {
        if self.work_frame != frame {
            self.work_frame = frame;
            self.work_pixels = 0;
        }
        if self.work_pixels > 0 && self.work_pixels.saturating_add(pixels) > MAX_METAFILE_PIXELS_PER_FRAME {
            return false;
        }
        self.work_pixels = self.work_pixels.saturating_add(pixels);
        true
    }
}

/// The texture side for a picture drawn `want` pixels long: the next power of two or three
/// quarters of one (…, 768, 1024, 1536, 2048), so zooming in decodes it again only at every
/// half or third larger, within the smallest and largest sides allowed.
fn texture_side(want: u32, gpu_max: usize) -> u32 {
    let max = MAX_TEXTURE_SIDE.min(u32::try_from(gpu_max).unwrap_or(u32::MAX)).max(1);
    let want = want.max(MIN_TEXTURE_SIDE);
    let Some(p) = want.checked_next_power_of_two() else { return max };
    let side = if want <= p / 4 * 3 { p / 4 * 3 } else { p };
    side.min(max)
}

/// Decodes a picture to fit a `side` × `side` square, and says whether that is the whole picture
/// (it was no larger, or `side` is as large as a texture may be).
/// Bytes a metafile raster at `size` occupies in the texture cache (straight RGBA8).
fn metafile_raster_bytes(size: (u32, u32)) -> usize {
    let bytes = u64::from(size.0).saturating_mul(u64::from(size.1)).saturating_mul(4);
    usize::try_from(bytes).unwrap_or(usize::MAX)
}

/// The largest bounded lower-resolution target that fits `max_bytes` and keeps `target`'s
/// proportions; `None` when not even one pixel fits.
fn reduced_target(target: (u32, u32), max_bytes: usize) -> Option<(u32, u32)> {
    let max_px = u64::try_from(max_bytes / 4).unwrap_or(0);
    if max_px == 0 {
        return None;
    }
    let full_px = u64::from(target.0).saturating_mul(u64::from(target.1));
    if full_px <= max_px {
        return Some(target);
    }
    let scale = (max_px as f64 / full_px as f64).sqrt();
    let mut w = ((f64::from(target.0) * scale).floor() as u64).clamp(1, u64::from(target.0)) as u32;
    let mut h = ((f64::from(target.1) * scale).floor() as u64).clamp(1, u64::from(target.1)) as u32;
    while u64::from(w).saturating_mul(u64::from(h)) > max_px {
        if w >= h && w > 1 {
            w -= 1;
        } else if h > 1 {
            h -= 1;
        } else {
            return None;
        }
    }
    Some((w, h))
}

/// A refusal that depends on the requested target may succeed at a smaller size, so the cache
/// reuses its negative entry only for the exact target that failed (CR4-12). A placement that
/// exceeds the rasterizer's coordinate bound is one such size-dependent refusal.
fn target_dependent_failure(error: &MetafileError) -> bool {
    matches!(error, MetafileError::RasterTooLarge { .. } | MetafileError::SizeOverflow | MetafileError::UnsupportedRendering(_))
}

fn classify_metafile_failure(error: &MetafileError) -> PictureFailure {
    match error {
        MetafileError::UnsupportedRendering(_) | MetafileError::UnsupportedFormat => PictureFailure::Unsupported,
        MetafileError::EncodedTooLarge { .. }
        | MetafileError::RasterTooLarge { .. }
        | MetafileError::SizeOverflow
        | MetafileError::ItemLimit { .. }
        | MetafileError::PathLimit { .. }
        | MetafileError::BitmapSide { .. }
        | MetafileError::BitmapBudget { .. }
        | MetafileError::ClipDepth { .. }
        | MetafileError::ClipLayers { .. }
        | MetafileError::PlacedGeometry { .. }
        | MetafileError::TextLimit { .. } => PictureFailure::TooLarge,
        _ => PictureFailure::Invalid,
    }
}

fn decode(data: &[u8], format: image::ImageFormat, side: u32) -> Option<(egui::ColorImage, bool)> {
    let (w, h) = image::ImageReader::with_format(Cursor::new(data), format).into_dimensions().ok()?;
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return None;
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let mut picture = reader.decode().ok()?;
    let complete = w.max(h) <= side || side >= MAX_TEXTURE_SIDE;
    if w.max(h) > side {
        picture = picture.thumbnail(side, side);
    }
    let rgba = picture.into_rgba8();
    Some((egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()), complete))
}

struct DecodedMetafile {
    result: Result<(egui::ColorImage, Option<String>), MetafileError>,
    /// True when text layout ran through the resolver (also when that text-dependent
    /// rasterization failed), so the cache records the font revision even on failure.
    used_fonts: bool,
    generation: u64,
}

/// Parses and rasterizes one metafile at the texture's pixel size, keeping the font revision
/// and whether the attempt depended on fonts even when rasterization fails (CR4-09).
fn decode_metafile_detailed<F: FnOnce() -> Arc<dyn FontResolver>>(data: &[u8], width: u32, height: u32, make_resolver: F) -> DecodedMetafile {
    let limits = metafile_limits();
    let parsed = match gridcraft_vector::parse(data, &limits) {
        Ok(parsed) => parsed,
        Err(error) => return DecodedMetafile { result: Err(error), used_fonts: false, generation: 0 },
    };
    let size = match gridcraft_vector::RasterSize::new(width, height) {
        Ok(size) => size,
        Err(error) => return DecodedMetafile { result: Err(error), used_fonts: false, generation: 0 },
    };
    if parsed.has_text() {
        let resolver = make_resolver();
        let generation = resolver.generation();
        let result = gridcraft_vector::rasterize_with_fonts_detailed(&parsed, size, &limits, resolver.as_ref(), &TextLimits::default()).map(
            |(raster, diagnostics)| {
                let loss = diagnostics.has_loss().then(|| {
                    format!(
                        "text degraded ({} missing glyphs, {} skipped outlines, {} substituted runs, {} fallback faces)",
                        diagnostics.missing_glyphs, diagnostics.skipped_glyphs, diagnostics.substituted_runs, diagnostics.fallback_faces
                    )
                });
                (egui::ColorImage::from_rgba_unmultiplied([raster.size().width() as usize, raster.size().height() as usize], raster.rgba()), loss)
            },
        );
        DecodedMetafile { result, used_fonts: true, generation }
    } else {
        let result = gridcraft_vector::rasterize(&parsed, size, &limits).map(|raster| {
            (egui::ColorImage::from_rgba_unmultiplied([raster.size().width() as usize, raster.size().height() as usize], raster.rgba()), None)
        });
        DecodedMetafile { result, used_fonts: false, generation: 0 }
    }
}

/// Parses and rasterizes one metafile at the texture's pixel size. `Raster` is straight RGBA8,
/// which is what `from_rgba_unmultiplied` expects; nothing is premultiplied again here.
/// Returns (image, used_fonts, font_generation, loss): the resolver factory is invoked only
/// when the parsed picture actually contains text, so textless books never trigger font
/// discovery. `loss` describes degraded text (missing/skipped glyphs) for a one-time warn.
#[cfg(test)]
fn decode_metafile<F: FnOnce() -> Arc<dyn FontResolver>>(
    data: &[u8],
    width: u32,
    height: u32,
    make_resolver: F,
) -> Result<(egui::ColorImage, bool, u64, Option<String>), MetafileError> {
    let decoded = decode_metafile_detailed(data, width, height, make_resolver);
    decoded.result.map(|(image, loss)| (image, decoded.used_fonts, decoded.generation, loss))
}

const FONT_RESOLVER_ID: &str = "gridcraft.metafile_fonts.resolver";

/// The context's metafile font resolver, created once per context (native: catalog-backed;
/// WASM: bundled faces only). Creation is lazy — callers invoke this only for pictures that
/// contain text, so opening a textless book never starts font discovery.
pub(crate) fn font_resolver(ctx: &egui::Context) -> Arc<dyn FontResolver> {
    if let Some(existing) = peek_font_resolver(ctx) {
        return existing;
    }
    let resolver: Arc<dyn FontResolver> = {
        #[cfg(target_arch = "wasm32")]
        {
            Arc::new(crate::metafile_fonts::BundledResolver::embedded())
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            // CR-033: one shared resolver/watcher for the process; this
            // context's entry is the same Arc, so per-context peek stays.
            crate::metafile_fonts::shared_catalog_resolver(ctx) as Arc<dyn FontResolver>
        }
    };
    store_font_resolver(ctx, Arc::clone(&resolver));
    resolver
}

/// The already-created resolver for this context, if any (never creates one).
pub(crate) fn peek_font_resolver(ctx: &egui::Context) -> Option<Arc<dyn FontResolver>> {
    ctx.data_mut(|data| data.get_temp_mut_or_default::<Option<Arc<dyn FontResolver>>>(egui::Id::unique(FONT_RESOLVER_ID)).clone())
}

fn store_font_resolver(ctx: &egui::Context, resolver: Arc<dyn FontResolver>) {
    ctx.data_mut(|data| *data.get_temp_mut_or_default::<Option<Arc<dyn FontResolver>>>(egui::Id::unique(FONT_RESOLVER_ID)) = Some(resolver));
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

/// The texture of picture `image` of workbook `doc`, drawn in `rect` (points). A failure is
/// distinct from a temporary deferral so callers can explain a permanent placeholder without
/// warning about work that is only waiting for a budget or cache slot (CR4-10).
pub(crate) fn texture(ctx: &egui::Context, doc: u64, image: &Image, rect: egui::Rect) -> PictureTexture {
    let ppp = ctx.pixels_per_point();
    let want_px = |points: f32| {
        let px = (points * ppp).ceil();
        if px.is_finite() && px > 0.0 { px.min(u32::MAX as f32) as u32 } else { 1 }
    };
    let want = (want_px(rect.width()), want_px(rect.height()));
    let key = Key { doc, data: Arc::as_ptr(&image.data) as usize, len: image.data.len() };
    cache(ctx).lock().unwrap_or_else(std::sync::PoisonError::into_inner).texture(ctx, key, &image.data, want)
}

/// Paints the placeholder for a picture that has no texture yet (neutral) or failed permanently
/// (same placeholder with a translated explanation inside it).
pub(crate) fn paint_placeholder(p: &egui::Painter, rect: egui::Rect, failure: Option<PictureFailure>) {
    let t = crate::theme::Tokens::get(p.ctx());
    p.rect_filled(rect, 0.0, t.sheet_track);
    let Some(failure) = failure else { return };
    if rect.width() < 4.0 || rect.height() < 4.0 {
        return;
    }
    let lang = crate::i18n::current(p.ctx());
    let size = (rect.height() * 0.18).clamp(7.0, 11.0);
    let galley = p.layout(lang.tr(failure.message()).to_owned(), crate::theme::ui_font(size), t.cell_text, (rect.width() - 4.0).max(1.0));
    let at = rect.center() - galley.size() / 2.0;
    p.with_clip_rect(rect.intersect(p.clip_rect())).galley(at, galley, t.cell_text);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32, color: [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(w, h, image::Rgba(color));
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    fn key(doc: u64, _id: u32, data: &Arc<Vec<u8>>) -> Key {
        // The object id is not part of a payload's identity any more (GC-EMF-003D);
        // tests keep passing one to say which drawing object they mean.
        Key { doc, data: Arc::as_ptr(data) as usize, len: data.len() }
    }

    fn tex(cache: &mut Cache, ctx: &egui::Context, doc: u64, id: u32, data: &Arc<Vec<u8>>, want: u32) -> Option<TextureHandle> {
        cache.texture(ctx, key(doc, id, data), data, (want, want)).ready()
    }

    fn bundled_for_tests() -> Arc<dyn FontResolver> {
        Arc::new(crate::metafile_fonts::BundledResolver::embedded())
    }

    const TEXT_LATIN: &[u8] = include_bytes!("../../vector/tests/fixtures/text_latin.emf");

    /// A resolver whose generation a test can move, delegating to the bundled faces.
    struct GenResolver {
        generation: Arc<std::sync::atomic::AtomicU64>,
        inner: crate::metafile_fonts::BundledResolver,
    }

    impl FontResolver for GenResolver {
        fn resolve(&self, request: &gridcraft_vector::FontRequest) -> Option<gridcraft_vector::ResolvedFace> {
            self.inner.resolve(request)
        }
        fn fallback_for(&self, ch: char, exclude: &[gridcraft_vector::FaceId]) -> Option<gridcraft_vector::ResolvedFace> {
            self.inner.fallback_for(ch, exclude)
        }
        fn generation(&self) -> u64 {
            self.generation.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    fn seed_resolver(ctx: &egui::Context, generation: Arc<std::sync::atomic::AtomicU64>) -> Arc<dyn FontResolver> {
        let resolver: Arc<dyn FontResolver> = Arc::new(GenResolver { generation, inner: crate::metafile_fonts::BundledResolver::embedded() });
        store_font_resolver(ctx, Arc::clone(&resolver));
        resolver
    }

    /// Runs one frame, so the frame number moves on as it does when the app paints.
    fn frame(ctx: &egui::Context) {
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear(); // nothing consumes the uploads in a headless test
    }

    /// Spends this frame's metafile raster budget on simulated earlier work, optionally using
    /// the queue-front bypass too so an already-queued front stays deferred in queue tests.
    fn spend_budget(cache: &mut Cache, ctx: &egui::Context, block_bypass: bool) {
        let frame = paint_epoch(ctx);
        cache.work_frame = frame;
        cache.work_pixels = MAX_METAFILE_PIXELS_PER_FRAME;
        if block_bypass {
            cache.bypass_frame = Some(frame);
        }
    }

    #[test]
    fn pictures_are_decoded_at_about_the_size_drawn() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = Arc::new(png(3000, 1000, [10, 120, 200, 255]));
        let small = tex(&mut cache, &ctx, 1, 1, &data, 300).unwrap();
        assert_eq!(small.size(), [384, 128], "drawn 300 px long: decoded for 384");
        assert_eq!(tex(&mut cache, &ctx, 1, 1, &data, 380).unwrap().id(), small.id(), "still within its size: not decoded again");
        let larger = tex(&mut cache, &ctx, 1, 1, &data, 900).unwrap();
        assert_eq!(larger.size(), [1024, 341], "drawn larger: decoded again for 1024");
        assert_eq!(cache.entries.len(), 1, "one payload key");
        assert_eq!(cache.bytes, 384 * 128 * 4 + 1024 * 341 * 4, "both size variants are retained under the budget");
        assert_eq!(texture_side(1280, 8192), 1536);
        assert_eq!(texture_side(1600, 8192), 2048);
        assert_eq!(texture_side(1, 8192), MIN_TEXTURE_SIDE);
        assert_eq!(texture_side(u32::MAX, 8192), MAX_TEXTURE_SIDE);
        // Never past the GPU's limit (2048 in a default context) nor the source.
        assert_eq!(tex(&mut cache, &ctx, 1, 1, &data, 50_000).unwrap().size(), [2048, 683]);
        let tiny = Arc::new(png(40, 20, [0, 0, 0, 255]));
        assert_eq!(tex(&mut cache, &ctx, 1, 2, &tiny, 4000).unwrap().size(), [40, 20]);
        assert_eq!(
            cache.entries.get(&key(1, 2, &tiny)).and_then(|vs| vs.first()).map(|e| e.side),
            Some(u32::MAX),
            "the whole picture: never decoded again"
        );
    }

    #[test]
    fn the_cache_stays_within_its_budget_but_keeps_what_is_on_screen() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        // 40 pictures of 2048 × 2048 drawn in turn, one frame each: 640 MB decoded in all.
        let data: Vec<Arc<Vec<u8>>> = (0..40u8).map(|i| Arc::new(png(2048, 2048, [i, 0, 0, 255]))).collect();
        for (i, d) in data.iter().enumerate() {
            assert!(tex(&mut cache, &ctx, 1, i as u32, d, 2048).is_some());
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
        let shown: Vec<_> = data.iter().enumerate().take(12).map(|(i, d)| tex(&mut cache, &ctx, 1, i as u32, d, 2048).unwrap().id()).collect();
        for _ in 0..3 {
            frame(&ctx);
            for (i, d) in data.iter().enumerate().take(12) {
                let id = tex(&mut cache, &ctx, 1, i as u32, d, 2048).unwrap().id();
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
        let data = Arc::new(png(64, 64, [0, 200, 0, 255]));
        let first = tex(&mut cache, &ctx, 1, 1, &data, 64).unwrap();
        // Another workbook's picture 1, of the same size: a texture of its own.
        let other = Arc::new(png(64, 64, [200, 0, 0, 255]));
        assert_eq!(other.len(), data.len());
        assert_ne!(tex(&mut cache, &ctx, 2, 1, &other, 64).unwrap().id(), first.id());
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
        let garbage = Arc::new(vec![0xAB; 100]);
        assert!(tex(&mut cache, &ctx, 1, 1, &garbage, 100).is_none());
        assert_eq!(
            cache.entries.get(&key(1, 1, &garbage)).and_then(|vs| vs.first()).map(|e| (e.side, e.bytes)),
            Some((u32::MAX, 0)),
            "remembered, not retried"
        );
        // A PNG whose header says 20,000 × 20,000 is refused from its header: nothing is decoded.
        let mut huge = png(1, 1, [0, 0, 0, 255]);
        let ihdr = huge.windows(4).position(|w| w == b"IHDR").unwrap();
        huge[ihdr + 4..ihdr + 8].copy_from_slice(&20_000u32.to_be_bytes());
        huge[ihdr + 8..ihdr + 12].copy_from_slice(&20_000u32.to_be_bytes());
        let crc = crc32(&huge[ihdr..ihdr + 17]);
        huge[ihdr + 17..ihdr + 21].copy_from_slice(&crc.to_be_bytes());
        assert_eq!(image::ImageReader::with_format(Cursor::new(&huge), image::ImageFormat::Png).into_dimensions().unwrap(), (20_000, 20_000));
        assert!(decode(&huge, image::ImageFormat::Png, 64).is_none());
        assert!(decode(&png(4, 2, [255, 0, 0, 255]), image::ImageFormat::Png, 64).is_some_and(|(i, complete)| i.size == [4, 2] && complete));
    }

    const EMF: &[u8] = include_bytes!("../../vector/tests/fixtures/vector_simple.emf");
    const ALPHA: &[u8] = include_bytes!("../../vector/tests/fixtures/alpha.emf");
    // Recorded by Windows GDI itself; see crates/vector/tests/fixtures/PROVENANCE.md.
    const GDI_MIXED: &[u8] = include_bytes!("../../vector/tests/fixtures/gdi_mixed.wmf");
    const GDI_MIXED_PLACEABLE: &[u8] = include_bytes!("../../vector/tests/fixtures/gdi_mixed_placeable.wmf");

    fn wmf(placeable: bool) -> Vec<u8> {
        let record = |function: u16, params: &[u8]| {
            let mut out = Vec::new();
            out.extend((((6 + params.len()) / 2) as u32).to_le_bytes());
            out.extend(function.to_le_bytes());
            out.extend(params);
            out
        };
        let mut records = record(0x0103, &1u16.to_le_bytes());
        // Handles are 0-based creation indexes: dummy white brush is handle 0, coloured is 1.
        for colour in [0x00FF_FFFFu32, 0x00CC_6633] {
            let mut brush = Vec::new();
            brush.extend(0u16.to_le_bytes());
            brush.extend(colour.to_le_bytes());
            brush.extend(0u16.to_le_bytes());
            records.extend(record(0x02FC, &brush));
        }
        records.extend(record(0x012D, &1u16.to_le_bytes()));
        let mut rect = Vec::new();
        for value in [1000i16, 1000, 0, 0] {
            rect.extend(value.to_le_bytes());
        }
        records.extend(record(0x041B, &rect));
        records.extend(record(0, &[]));
        let mut out = Vec::new();
        if placeable {
            out.extend(0x9AC6_CDD7u32.to_le_bytes());
            out.extend(0u16.to_le_bytes());
            for value in [0i16, 0, 1000, 1000] {
                out.extend(value.to_le_bytes());
            }
            out.extend(1440u16.to_le_bytes());
            out.extend(0u32.to_le_bytes());
            let checksum = out.chunks_exact(2).fold(0u16, |acc, p| acc ^ u16::from_le_bytes([p[0], p[1]]));
            out.extend(checksum.to_le_bytes());
        }
        let total_words = ((out.len() + 18 + records.len()) / 2) as u32;
        out.extend(1u16.to_le_bytes());
        out.extend(9u16.to_le_bytes());
        out.extend(0x0300u16.to_le_bytes());
        out.extend(total_words.to_le_bytes());
        // Two brushes are created above. Windows playback sizes its handle
        // table from this count (GC-EMF-003C-R4), so it must not be 0 here.
        out.extend(2u16.to_le_bytes());
        out.extend(4u32.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(records);
        out
    }

    fn alpha_bbox(image: &egui::ColorImage) -> (usize, usize, usize, usize) {
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        for y in 0..image.size[1] {
            for x in 0..image.size[0] {
                if image.pixels[y * image.size[0] + x].a() > 0 {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
            }
        }
        (x0, y0, x1, y1)
    }

    #[test]
    fn placeable_and_standard_wmf_reach_the_ui_cache_with_their_brush_colour() {
        for placeable in [true, false] {
            let data = wmf(placeable);
            let image = decode_metafile(&data, 320, 300, || bundled_for_tests()).expect("WMF renders").0;
            let center = image.pixels[150 * 320 + 160];
            assert_eq!([center.r(), center.g(), center.b()], [0x33, 0x66, 0xCC], "placeable={placeable}");
            assert_eq!(center.a(), 255);
            let source = Arc::new(data);
            assert!(tex(&mut Cache::default(), &egui::Context::default(), 1, 1, &source, 320).is_some(), "placeable={placeable}");
        }
    }

    /// WMFs recorded by Windows GDI (`CreateMetaFileW`, window 1000x800) reach
    /// the UI cache with the colours `PlayMetaFile` shows: orange rectangle,
    /// teal ellipse, purple polygon and the dark-blue line between them.
    #[test]
    fn gdi_generated_wmf_reach_the_ui_cache_with_their_colours() {
        for data in [GDI_MIXED, GDI_MIXED_PLACEABLE] {
            let image = decode_metafile(data, 500, 400, || bundled_for_tests()).expect("GDI WMF renders").0;
            let near = |x: usize, y: usize, want: [u8; 3]| {
                let c = image.pixels[y * 500 + x];
                assert_eq!(c.a(), 255, "interior ({x},{y}) is opaque");
                for (got, w) in [(c.r(), want[0]), (c.g(), want[1]), (c.b(), want[2])] {
                    assert!((i32::from(got) - i32::from(w)).abs() <= 4, "({x},{y}): got [{},{},{}], want {want:?}", c.r(), c.g(), c.b());
                }
            };
            near(128, 102, [240, 150, 30]);
            near(365, 102, [0, 170, 170]);
            near(210, 306, [150, 60, 200]);
            near(428, 282, [30, 30, 160]);
            let source = Arc::new(data.to_vec());
            assert!(tex(&mut Cache::default(), &egui::Context::default(), 1, 1, &source, 500).is_some());
        }
    }

    #[test]
    fn bitmap_content_scales_with_the_target_instead_of_staying_tiny() {
        let full = decode_metafile(ALPHA, 640, 360, || bundled_for_tests()).expect("renders").0;
        let half = decode_metafile(ALPHA, 320, 180, || bundled_for_tests()).expect("renders").0;
        let (fx0, fy0, fx1, fy1) = alpha_bbox(&full);
        let (hx0, hy0, hx1, hy1) = alpha_bbox(&half);
        let full_size = (fx1 - fx0, fy1 - fy0);
        let half_size = (hx1 - hx0, hy1 - hy0);
        assert!(full_size.0 > 300 && full_size.1 > 150, "{full_size:?}");
        assert!((half_size.0 as f32 - full_size.0 as f32 / 2.0).abs() <= 2.0, "{half_size:?} vs {full_size:?}");
        assert!((half_size.1 as f32 - full_size.1 as f32 / 2.0).abs() <= 2.0, "{half_size:?} vs {full_size:?}");
    }

    fn entry(size: (u32, u32), side: u32, metafile: bool, exact: bool) -> Entry {
        Entry {
            texture: None,
            failure: Some(PictureFailure::Invalid),
            bytes: 0,
            side,
            size,
            metafile,
            exact,
            reduced_for: None,
            text: false,
            used: 0,
            source: Weak::new(),
        }
    }

    #[test]
    fn a_cached_raster_covers_both_sides_but_a_size_dependent_failure_only_its_target() {
        let small = entry((320, 200), 384, true, false);
        assert!(small.covers((320, 200), 384));
        assert!(!small.covers((320, 400), 384), "height changed");
        assert!(!small.covers((640, 400), 1024), "side grew");
        let tall = entry((320, 400), 512, true, false);
        assert!(!tall.covers((400, 320), 512), "width grew");
        let larger = entry((640, 400), 1024, true, false);
        assert!(larger.covers((320, 200), 384), "a larger raster serves a smaller target");
        let failed = entry((1000, 1000), 1024, true, true);
        assert!(failed.covers((1000, 1000), 1024));
        assert!(!failed.covers((500, 500), 512), "a smaller target retries");
        let permanent = entry((u32::MAX, u32::MAX), u32::MAX, true, false);
        assert!(permanent.covers((2048, 2048), 2048));
    }

    #[test]
    fn metafile_texture_is_cached_and_follows_the_target_size() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = Arc::new(EMF.to_vec());
        let small = tex(&mut cache, &ctx, 1, 1, &data, 320).expect("EMF renders");
        assert_eq!(tex(&mut cache, &ctx, 1, 1, &data, 320).expect("cached").id(), small.id(), "same target: cache hit");
        let larger = tex(&mut cache, &ctx, 1, 1, &data, 900).expect("larger target renders");
        assert_ne!(larger.id(), small.id(), "a larger target rasterizes again");
        assert!(larger.size()[0] > small.size()[0]);
        assert_eq!(cache.entries.len(), 1, "one payload key, size variants under it");
    }

    #[test]
    fn same_length_metafile_replacement_invalidates_the_entry() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let first = Arc::new(EMF.to_vec());
        let mut changed = EMF.to_vec();
        *changed.last_mut().expect("non-empty") ^= 0xFF;
        let second = Arc::new(changed);
        assert_eq!(first.len(), second.len());
        assert_ne!(Arc::as_ptr(&first), Arc::as_ptr(&second));
        let a = tex(&mut cache, &ctx, 1, 1, &first, 320).expect("first renders");
        let b = tex(&mut cache, &ctx, 1, 1, &second, 320);
        assert_ne!(b.map(|t| t.id()), Some(a.id()), "the same-length replacement is not served the old texture");
        assert_eq!(tex(&mut cache, &ctx, 1, 1, &first, 320).expect("first is still cached").id(), a.id());
    }

    #[test]
    fn metafile_failure_is_cached_once() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let bad = Arc::new(EMF[..60].to_vec());
        assert!(tex(&mut cache, &ctx, 1, 1, &bad, 320).is_none());
        let key = key(1, 1, &bad);
        assert!(
            cache.entries.get(&key).is_some_and(|vs| vs.iter().any(|e| e.texture.is_none() && e.side == u32::MAX && e.failure.is_some())),
            "the failure is kept"
        );
        assert!(tex(&mut cache, &ctx, 1, 1, &bad, 320).is_none());
        assert_eq!(cache.entries.len(), 1, "the failure is not retried");
    }

    #[test]
    fn per_frame_budget_defers_more_metafiles_until_the_next_frame() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data: Vec<Arc<Vec<u8>>> = (0..3).map(|_| Arc::new(EMF.to_vec())).collect();
        assert!(tex(&mut cache, &ctx, 1, 1, &data[0], 2048).is_some(), "the first picture is admitted");
        assert!(tex(&mut cache, &ctx, 1, 2, &data[1], 2048).is_none(), "the second waits for the next frame");
        assert!(tex(&mut cache, &ctx, 1, 3, &data[2], 2048).is_none());
        frame(&ctx);
        assert!(tex(&mut cache, &ctx, 1, 2, &data[1], 2048).is_some(), "the next frame admits the next picture");
    }

    /// CR4-11: with the cache full and no variant fitting, metafiles show stable capacity
    /// placeholders instead of alternating between rendered pixels and placeholders; nothing is
    /// re-rasterized or starved behind a rotation.
    #[test]
    fn full_cache_settles_on_stable_placeholders_without_starving_later_pictures() {
        let ctx = egui::Context::default();
        let mut cache = Cache { bytes: MAX_CACHE_BYTES, ..Default::default() };
        let first = Arc::new(EMF.to_vec());
        let second = Arc::new(EMF.to_vec());
        assert!(tex(&mut cache, &ctx, 1, 1, &first, 2048).is_none(), "no room: stable placeholder");
        assert!(tex(&mut cache, &ctx, 1, 2, &second, 2048).is_none(), "second takes its next-frame turn");
        frame(&ctx);
        assert!(tex(&mut cache, &ctx, 1, 2, &second, 2048).is_none(), "second also settles on a placeholder");
        assert!(cache.deferred_queue.is_empty(), "no waiter stays queued to rasterize again");
        assert_eq!(cache.stats.rasterizations, 0, "capacity refusal is decided before rasterizing");
        let hits = cache.stats.hits;
        for _ in 0..5 {
            frame(&ctx);
            assert!(tex(&mut cache, &ctx, 1, 1, &first, 2048).is_none());
            assert!(tex(&mut cache, &ctx, 1, 2, &second, 2048).is_none());
        }
        assert_eq!(cache.stats.rasterizations, 0, "no repeated rasterize/discard across frames");
        assert!(cache.stats.hits >= hits + 10, "unchanged demand is served by cached placeholders");
    }

    /// GC-EMF-011B R1 (CR-034): a queued front key whose payload was
    /// removed (or replaced) must not block the queue - its weak source
    /// is dead, so the next waiting picture is served instead of yielding
    /// forever behind a picture that no longer exists.
    #[test]
    fn removed_payload_unblocks_the_deferred_queue() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let first = Arc::new(EMF.to_vec());
        let second = Arc::new(EMF.to_vec());
        spend_budget(&mut cache, &ctx, false);
        assert!(tex(&mut cache, &ctx, 1, 1, &first, 2048).is_none(), "first budget-deferred and queued");
        assert!(tex(&mut cache, &ctx, 1, 2, &second, 2048).is_none(), "second queued behind it");
        drop(first); // picture removed while queued at the front
        frame(&ctx);
        assert!(tex(&mut cache, &ctx, 1, 2, &second, 2048).is_some(), "second is served once the dead front prunes");
    }

    /// GC-EMF-011B R1 (CR-034): a front key that stays off-screen (never
    /// painted) expires after DEFERRED_STALE_FRAMES instead of blocking
    /// waiters forever, and re-queues cleanly when it reappears.
    #[test]
    fn unseen_queue_front_expires_and_requeues() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let first = Arc::new(EMF.to_vec());
        let second = Arc::new(EMF.to_vec());
        spend_budget(&mut cache, &ctx, false);
        assert!(tex(&mut cache, &ctx, 1, 1, &first, 2048).is_none());
        assert!(tex(&mut cache, &ctx, 1, 2, &second, 2048).is_none(), "second queued behind first");
        // First stays off-screen past the staleness window.
        for _ in 0..(DEFERRED_STALE_FRAMES + 2) {
            frame(&ctx);
        }
        assert!(tex(&mut cache, &ctx, 1, 2, &second, 2048).is_some(), "stale front no longer blocks second");
        frame(&ctx);
        assert!(tex(&mut cache, &ctx, 1, 1, &first, 2048).is_some(), "expired key re-enters as a newcomer");
    }

    /// GC-EMF-011B R1 (CR-034): the deferred queue is bounded — a flood of
    /// distinct deferred payloads stops growing it at the cap.
    #[test]
    fn deferred_queue_is_bounded() {
        let ctx = egui::Context::default();
        let mut cache = Cache { bytes: MAX_CACHE_BYTES, ..Default::default() };
        let datas: Vec<Arc<Vec<u8>>> = (0..(MAX_DEFERRED_KEYS + 8)).map(|_| Arc::new(EMF.to_vec())).collect();
        for (i, data) in datas.iter().enumerate() {
            let _ = tex(&mut cache, &ctx, 1, i as u32 + 1, data, 2048);
        }
        assert!(cache.deferred_queue.len() <= MAX_DEFERRED_KEYS, "queue capped: {}", cache.deferred_queue.len());
    }

    /// GC-EMF-011C (CR-034): a steady stream of newly arriving pictures
    /// painted before the waiters must not starve them - the queue front
    /// gets one budget bypass per frame, so frame 2 already serves the
    /// waiting front key behind the newcomer.
    #[test]
    fn waiting_front_is_served_despite_newcomer_stream() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let a = Arc::new(EMF.to_vec());
        let b = Arc::new(EMF.to_vec());
        spend_budget(&mut cache, &ctx, false);
        assert!(tex(&mut cache, &ctx, 1, 1, &a, 2048).is_none(), "A budget-deferred at the queue front");
        assert!(tex(&mut cache, &ctx, 1, 2, &b, 2048).is_none(), "B budget-deferred behind A");
        frame(&ctx);
        // Frame 2: newcomer C paints first and spends the frame budget;
        // A (front) must still be served via the once-per-frame bypass,
        // and B stays queued behind the used bypass.
        let c = Arc::new(EMF.to_vec());
        assert!(tex(&mut cache, &ctx, 1, 3, &c, 2048).is_some(), "newcomer admitted first");
        assert!(tex(&mut cache, &ctx, 1, 1, &a, 2048).is_some(), "waiting front bypasses the spent budget");
        assert!(tex(&mut cache, &ctx, 1, 2, &b, 2048).is_none(), "second waiter still waits this frame");
        frame(&ctx);
        // Frame 3: another newcomer first; B is front now and bypasses.
        let d = Arc::new(EMF.to_vec());
        assert!(tex(&mut cache, &ctx, 1, 4, &d, 2048).is_some(), "next newcomer admitted first");
        assert!(tex(&mut cache, &ctx, 1, 2, &b, 2048).is_some(), "B served in turn despite the stream");
    }

    /// CR4-11: at a full queue and full cache, a completed overflow target becomes a stable
    /// placeholder and leaves the queue; it is never rotated back for another repeated
    /// rasterize-and-discard turn, and the queue stays at the cap.
    #[test]
    fn full_capacity_overflow_leaves_the_queue_without_rotation() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let datas: Vec<Arc<Vec<u8>>> = (0..(MAX_DEFERRED_KEYS + 8)).map(|_| Arc::new(EMF.to_vec())).collect();
        spend_budget(&mut cache, &ctx, false);
        for (i, data) in datas.iter().enumerate() {
            let _ = tex(&mut cache, &ctx, 1, i as u32 + 1, data, 2048);
        }
        assert_eq!(cache.deferred_queue.len(), MAX_DEFERRED_KEYS, "queue filled to the cap");
        let front_key = cache.deferred_queue.front().expect("front").key;
        frame(&ctx);
        cache.bytes = MAX_CACHE_BYTES; // visible entries fill the cache
        assert!(tex(&mut cache, &ctx, 1, 1, &datas[0], 2048).is_none(), "front becomes a stable placeholder");
        assert_eq!(cache.deferred_queue.len(), MAX_DEFERRED_KEYS - 1, "overflow target leaves the queue");
        assert!(!cache.deferred_queue.iter().any(|e| e.key == front_key), "served overflow target is not rotated to the back");
        assert_eq!(cache.stats.rasterizations, 0, "no rasterize-and-discard work");
    }

    /// GC-EMF-012 C2, retirement timing corrected in GC-EMF-012A §3:
    /// zooming back out hits the small cached texture; the queued
    /// large-target request retires only once the frame completes
    /// without requesting it (never mid-frame at the hit), freeing the
    /// waiter behind it from the next frame on.
    #[test]
    fn zoom_out_hit_retires_the_large_queued_target() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let a = Arc::new(EMF.to_vec());
        let b = Arc::new(EMF.to_vec());
        // Small texture retained for A.
        let small = tex(&mut cache, &ctx, 1, 1, &a, 320).expect("small A retained");
        frame(&ctx);
        spend_budget(&mut cache, &ctx, false);
        // Zoom in: large A target budget-deferred and queued (the small compatible raster keeps
        // drawing meanwhile), B behind it.
        assert_eq!(tex(&mut cache, &ctx, 1, 1, &a, 2048).map(|t| t.id()), Some(small.id()), "large A keeps the small raster while queued");
        assert!(cache.deferred_queue.iter().any(|e| e.key == key(1, 1, &a)), "large A target queued");
        assert!(tex(&mut cache, &ctx, 1, 2, &b, 2048).is_none(), "B waits behind large A");
        let a_key = key(1, 1, &a);
        let large_target = cache.deferred_queue.iter().find(|e| e.key == a_key).expect("large A queued").target;
        frame(&ctx);
        // Zoom back out: small A hits the retained texture. Mid-frame
        // the large request is still queued (a later placement this
        // frame could still need it), so B still yields this frame.
        assert!(tex(&mut cache, &ctx, 1, 1, &a, 320).is_some(), "small A cache hit");
        assert!(cache.deferred_queue.iter().any(|e| e.key == a_key && e.target == large_target), "large target not retired mid-frame");
        assert!(tex(&mut cache, &ctx, 1, 2, &b, 2048).is_none(), "B still waits within the zoom-out frame");
        frame(&ctx);
        // The completed frame requested A only at the small target:
        // retirement at the boundary frees B.
        assert!(tex(&mut cache, &ctx, 1, 2, &b, 2048).is_some(), "B served once the dead large target retired at the frame boundary");
        assert!(!cache.deferred_queue.iter().any(|e| e.key == a_key && e.target == large_target), "large target retired");
    }

    /// GC-EMF-012A §3: one payload drawn at two targets in the same
    /// frame keeps both queued requests regardless of paint order
    /// (small-hit-first must not cancel the large target a later
    /// placement still needs), over repeated frames, until a completed
    /// frame stops requesting the large target.
    #[test]
    fn both_targets_stay_queued_regardless_of_paint_order() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let a = Arc::new(EMF.to_vec());
        let b = Arc::new(EMF.to_vec());
        let a_key = key(1, 1, &a);
        let b_key = key(1, 2, &b);
        let small = tex(&mut cache, &ctx, 1, 1, &a, 320).expect("small A retained");
        frame(&ctx);
        spend_budget(&mut cache, &ctx, false);
        assert_eq!(tex(&mut cache, &ctx, 1, 1, &a, 2048).map(|t| t.id()), Some(small.id()), "large A keeps small raster while queued");
        assert!(tex(&mut cache, &ctx, 1, 2, &b, 2048).is_none(), "B queued behind large A");
        let large_target = cache.deferred_queue.iter().find(|e| e.key == a_key).expect("large A queued").target;
        let has_large = |cache: &Cache| cache.deferred_queue.iter().any(|e| e.key == a_key && e.target == large_target);
        let has_b = |cache: &Cache| cache.deferred_queue.iter().any(|e| e.key == b_key);
        for round in 0..3 {
            frame(&ctx);
            spend_budget(&mut cache, &ctx, true); // earlier work + used bypass keep large A queued
            if round % 2 == 0 {
                // Small hit first, large second: the hit must not retire large.
                assert_eq!(tex(&mut cache, &ctx, 1, 1, &a, 320).map(|t| t.id()), Some(small.id()), "round {round}: small hit");
                assert!(has_large(&cache), "round {round}: hit did not retire the large target mid-frame");
                assert_eq!(tex(&mut cache, &ctx, 1, 1, &a, 2048).map(|t| t.id()), Some(small.id()), "round {round}: large yields to small");
            } else {
                // Large first (still yields behind spent budget), small second.
                assert_eq!(tex(&mut cache, &ctx, 1, 1, &a, 2048).map(|t| t.id()), Some(small.id()), "round {round}: large keeps small raster");
                assert_eq!(tex(&mut cache, &ctx, 1, 1, &a, 320).map(|t| t.id()), Some(small.id()), "round {round}: small hit after large");
            }
            assert!(has_large(&cache), "round {round}: large target still queued while requested every frame");
            assert!(has_b(&cache), "round {round}: waiter B kept its queue place");
        }
        // The need for the large target actually disappears: a completed
        // frame drawing A only at the small target retires it, and B is
        // served from the next frame.
        frame(&ctx);
        assert!(tex(&mut cache, &ctx, 1, 1, &a, 320).is_some(), "small-only frame");
        frame(&ctx);
        assert!(tex(&mut cache, &ctx, 1, 2, &b, 2048).is_some(), "B served after the large target retired");
        assert!(!has_large(&cache), "large target retired after a completed small-only frame");
    }

    /// GC-EMF-012A §3: at a full cache and a full queue, frame-boundary
    /// retirement removes only the obsolete target of a drawn payload —
    /// undrawn payloads keep their places, and a newcomer admitted
    /// after a slot frees queues at the back within the same cap.
    #[test]
    fn frame_retirement_at_full_queue_keeps_other_waiters() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let a = Arc::new(EMF.to_vec());
        let a_key = key(1, 1, &a);
        assert!(tex(&mut cache, &ctx, 1, 1, &a, 320).is_some(), "small A retained");
        // Fill the queue: A-large at the front, then distinct waiters
        // (kept alive by this Vec) to the cap.
        let filler: Vec<Arc<Vec<u8>>> = (0..(MAX_DEFERRED_KEYS - 1)).map(|_| Arc::new(EMF.to_vec())).collect();
        let front = DeferredKey { key: a_key, source: Arc::downgrade(&a), target: (2048, 2048), last_frame: 1 };
        cache.deferred_queue.push_back(front);
        for (i, data) in filler.iter().enumerate() {
            cache.deferred_queue.push_back(DeferredKey {
                key: key(1, i as u32 + 2, data),
                source: Arc::downgrade(data),
                target: (2048, 2048),
                last_frame: 1,
            });
        }
        assert_eq!(cache.deferred_queue.len(), MAX_DEFERRED_KEYS, "queue full");
        let second_key = cache.deferred_queue[1].key;
        frame(&ctx);
        // Completed frame: A drawn small only (large not requested).
        assert!(tex(&mut cache, &ctx, 1, 1, &a, 320).is_some(), "small A hit at full queue");
        frame(&ctx);
        // The next request crosses the boundary: only A-large retires.
        let newcomer = Arc::new(EMF.to_vec());
        let newcomer_key = key(1, 9999, &newcomer);
        let px = 2048u64 * 2048;
        // Newcomer denied by budget (spent legitimately first) queues
        // behind everyone into the one freed slot.
        let now = ctx.cumulative_frame_nr();
        assert!(cache.admit_work(now, MAX_METAFILE_PIXELS_PER_FRAME), "frame budget spent by an earlier newcomer");
        assert!(!cache.admit_metafile_work(&ctx, newcomer_key, &newcomer, (2048, 2048), now, px), "newcomer yields behind the full queue");
        assert_eq!(cache.deferred_queue.len(), MAX_DEFERRED_KEYS, "retirement freed exactly one slot, refilled at the back");
        assert!(!cache.deferred_queue.iter().any(|e| e.key == a_key && e.target == (2048, 2048)), "obsolete A-large retired");
        assert_eq!(cache.deferred_queue.front().expect("front").key, second_key, "undrawn waiters kept their places");
        assert_eq!(cache.deferred_queue.back().expect("back").key, newcomer_key, "newcomer queued at the back");
    }

    /// CR2 F5: a cached variant satisfying a queued target retires that
    /// exact queued target (including a smaller target covered by a larger
    /// cached variant), so a later queued picture is not blocked behind a
    /// target that needs no raster work.
    #[test]
    fn cached_larger_variant_retires_a_queued_smaller_target() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let a = Arc::new(EMF.to_vec());
        let b = Arc::new(EMF.to_vec());
        let a_key = key(1, 1, &a);
        let b_key = key(1, 2, &b);
        let now = paint_epoch(&ctx);
        assert!(cache.admit_work(now, MAX_METAFILE_PIXELS_PER_FRAME), "spend this frame's raster budget");
        // Budget spent: all three targets queue.
        assert!(tex(&mut cache, &ctx, 1, 1, &a, 512).is_none(), "large A deferred");
        assert!(tex(&mut cache, &ctx, 1, 1, &a, 256).is_none(), "small A deferred");
        assert!(tex(&mut cache, &ctx, 1, 2, &b, 1024).is_none(), "B deferred behind A");
        assert_eq!(cache.deferred_queue.len(), 3, "three targets queued");
        frame(&ctx);
        // Next frame: A's large raster is retained and covers the small placement.
        let large = tex(&mut cache, &ctx, 1, 1, &a, 512).expect("large A rasterizes and caches");
        let small = tex(&mut cache, &ctx, 1, 1, &a, 256).expect("smaller A hits the larger cached variant");
        assert_eq!(small.id(), large.id());
        assert!(!cache.deferred_queue.iter().any(|e| e.key == a_key && e.target == (256, 256)), "covered smaller target left the queue");
        assert!(!cache.deferred_queue.iter().any(|e| e.key == a_key), "no A target remains queued");
        assert_eq!(cache.deferred_queue.len(), 1, "only B remains queued");
        assert!(cache.deferred_queue.front().is_some_and(|e| e.key == b_key));
        assert!(tex(&mut cache, &ctx, 1, 2, &b, 1024).is_some(), "B is served in the same frame once the stale target retired");
        assert!(cache.deferred_queue.is_empty(), "queue drained");
    }

    /// CR2 F5: root and immediate child viewports share one paint epoch, so
    /// a child's request cannot trigger retirement against the root's
    /// request set. With per-viewport frame numbers the child request
    /// below would advance the epoch and retire the queued large target.
    #[test]
    fn child_viewports_share_the_root_paint_epoch_and_keep_queued_work() {
        use std::cell::RefCell;
        // Headless contexts embed immediate viewports unless a renderer is
        // installed; emulate eframe's native immediate-viewport pass so the
        // child has its own viewport frame counter, as in the two-window
        // production case.
        egui::Context::set_immediate_viewport_renderer(|ctx, immediate| {
            let mut show = immediate.viewport_ui_cb;
            let input = |id| egui::RawInput {
                viewport_id: id,
                screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0))),
                viewports: std::iter::once((id, egui::ViewportInfo::default())).collect(),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input(immediate.ids.this), |ui| show(ui));
            out.textures_delta.clear();
        });
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let a = Arc::new(EMF.to_vec());
        let a_key = key(1, 1, &a);
        let now = paint_epoch(&ctx);
        let cache = RefCell::new(Cache::default());
        // Small A retained; full cache so the large target cannot be retained.
        {
            let mut c = cache.borrow_mut();
            assert!(tex(&mut c, &ctx, 1, 1, &a, 320).is_some());
            c.bytes = MAX_CACHE_BYTES;
            c.deferred_queue.push_back(DeferredKey { key: a_key, source: Arc::downgrade(&a), target: (2048, 2048), last_frame: now });
            // The completed previous frame requested A at both targets.
            c.frame_requests.clear();
            c.frame_requests.insert((a_key, (320, 384)));
            c.frame_requests.insert((a_key, (2048, 2048)));
        }
        let child_id = egui::ViewportId::from_hash_of("emf-child");
        let root_input = || egui::RawInput {
            viewport_id: egui::ViewportId::ROOT,
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0))),
            viewports: std::iter::once((egui::ViewportId::ROOT, egui::ViewportInfo::default())).collect(),
            ..Default::default()
        };
        // Create the child viewport once, then run the root alone for a few
        // frames so the two viewports' own frame counters diverge.
        let mut out = ctx.run_ui(root_input(), |ui| {
            ui.ctx().show_viewport_immediate(child_id, egui::ViewportBuilder::default(), |_, _| {});
        });
        out.textures_delta.clear();
        for _ in 0..3 {
            let mut out = ctx.run_ui(root_input(), |_| {});
            out.textures_delta.clear();
        }
        let mut root_epoch = 0;
        let mut child_epoch = 0;
        let mut root_own = 0;
        let mut child_own = 0;
        let mut out = ctx.run_ui(root_input(), |ui| {
            root_epoch = paint_epoch(ui.ctx());
            root_own = ui.ctx().cumulative_frame_nr();
            {
                let mut c = cache.borrow_mut();
                c.note_request(root_epoch, a_key, (320, 384)); // root draws the small thumbnail
            }
            ui.ctx().show_viewport_immediate(child_id, egui::ViewportBuilder::default(), |child_ui, _| {
                child_epoch = paint_epoch(child_ui.ctx());
                child_own = child_ui.ctx().cumulative_frame_nr();
                let mut c = cache.borrow_mut();
                c.note_request(child_epoch, a_key, (2048, 2048)); // child still needs the large raster
            });
        });
        out.textures_delta.clear();
        assert_ne!(child_own, root_own, "the viewports' own frame numbers differ");
        assert_eq!(child_epoch, root_epoch, "child immediate viewport shares the root paint epoch");
        let c = cache.borrow();
        assert!(
            c.deferred_queue.iter().any(|e| e.key == a_key && e.target == (2048, 2048)),
            "child demand is not retired by the root's smaller request set"
        );
    }

    /// GC-EMF-012 C3: a visible waiter that must yield still refreshes its
    /// last-seen frame, so it never expires while being painted; the
    /// never-observed front expires on schedule instead.
    #[test]
    fn visible_waiter_refreshes_its_age_when_yielding() {
        let ctx = egui::Context::default();
        let mut cache = Cache { bytes: MAX_CACHE_BYTES, ..Default::default() };
        let a = Arc::new(EMF.to_vec());
        let b = Arc::new(EMF.to_vec());
        let a_key = key(1, 1, &a);
        let b_key = key(1, 2, &b);
        let px = 2048 * 2048;
        assert!(cache.admit_metafile_work(&ctx, a_key, &a, (2048, 2048), 1, px), "A admitted first");
        // Mirror texture_inner's uncacheable-completion rotation: A queues at the front.
        cache.deferred_queue.push_back(DeferredKey { key: a_key, source: Arc::downgrade(&a), target: (2048, 2048), last_frame: 1 });
        assert!(!cache.admit_metafile_work(&ctx, b_key, &b, (2048, 2048), 1, px), "B queued behind A");
        // Both observed periodically: A at frame 100, B every step — B's
        // age refreshes on yield, so at frame 200 B is still queued behind
        // (refreshed) A rather than pruned as stale.
        assert!(cache.admit_metafile_work(&ctx, a_key, &a, (2048, 2048), 100, px), "A refreshes at the front");
        assert!(!cache.admit_metafile_work(&ctx, b_key, &b, (2048, 2048), 100, px), "B yields at frame 100");
        let admitted = cache.admit_metafile_work(&ctx, b_key, &b, (2048, 2048), 200, px);
        assert!(!admitted, "B still yields behind the live front at frame 200");
        let entry = cache.deferred_queue.iter().find(|e| e.key == b_key).expect("B still queued");
        assert_eq!(entry.last_frame, 200, "observing the waiter refreshed its age");
    }

    /// GC-EMF-011B CR-033: the native resolver is one shared instance for
    /// the process (one watcher thread, no Context→resolver→Watch cycle);
    /// fresh contexts still start with no resolver of their own.
    #[test]
    fn shared_resolver_is_one_instance_for_all_contexts() {
        let ctx1 = egui::Context::default();
        let a = font_resolver(&ctx1);
        let ctx2 = egui::Context::default();
        let b = font_resolver(&ctx2);
        assert!(Arc::ptr_eq(&a, &b), "one shared resolver serves every context");
        assert!(peek_font_resolver(&ctx2).is_some(), "the creating context peeks it");
        let ctx3 = egui::Context::default();
        assert!(peek_font_resolver(&ctx3).is_none(), "a fresh context has none until one is requested");
        // GC-EMF-012A §2.1: the shared path retains no registration
        // handle (borrowed registration, dropped immediately), so there
        // is nothing to forget here; dropping the contexts is enough.
    }

    fn repaint_delay(ctx: &egui::Context) -> std::time::Duration {
        let mut out = ctx.run_ui(Default::default(), |_| {});
        let delay = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).unwrap_or(std::time::Duration::MAX);
        out.textures_delta.clear();
        delay
    }

    fn settle(ctx: &egui::Context) {
        for _ in 0..16 {
            if repaint_delay(ctx) != std::time::Duration::ZERO {
                return;
            }
        }
    }

    /// GC-EMF-011B R1 (CR-033), lifecycle corrected in GC-EMF-012A
    /// §2.1: notification reaches every registered context, and
    /// dropping the last handle releases its slot (registry entry and
    /// temp-data entry) with no force-release call, so a destroyed
    /// context is not retained by the resolver machinery.
    #[test]
    fn lazy_print_resolver_snapshot_is_lazy_and_delegates_to_the_context_resolver() {
        let ctx = egui::Context::default();
        let lazy = crate::metafile_fonts::LazyPrintResolver::new(ctx.clone());
        let snapshot = lazy.export_snapshot().expect("snapshot without a context resolver");
        let _ = snapshot.generation();
        assert!(peek_font_resolver(&ctx).is_none(), "creating an export snapshot does not start/store a resolver");
        struct Delegating;
        impl FontResolver for Delegating {
            fn resolve(&self, _request: &gridcraft_vector::FontRequest) -> Option<gridcraft_vector::ResolvedFace> {
                None
            }
            fn export_snapshot(&self) -> Option<Arc<dyn FontResolver>> {
                Some(Arc::new(Delegating))
            }
        }
        store_font_resolver(&ctx, Arc::new(Delegating));
        assert!(lazy.export_snapshot().is_some(), "an existing context resolver provides the snapshot");
    }

    #[test]
    fn notify_reaches_all_contexts_and_last_drop_releases_the_slot() {
        let ctx1 = egui::Context::default();
        let ctx2 = egui::Context::default();
        let slot1 = crate::metafile_fonts::register_context(&ctx1).expect("native registration");
        let weak1 = Arc::downgrade(&slot1.inner);
        let slot2 = crate::metafile_fonts::register_context(&ctx2).expect("native registration");
        // Settle both contexts, then notify: both must want an immediate repaint.
        let _ = repaint_delay(&ctx1);
        let _ = repaint_delay(&ctx2);
        crate::metafile_fonts::notify_contexts();
        assert_eq!(repaint_delay(&ctx1), std::time::Duration::ZERO, "first context repaint requested");
        assert_eq!(repaint_delay(&ctx2), std::time::Duration::ZERO, "second context repaint requested");
        // The slot stays alive while registered (registry + context data)...
        assert!(weak1.upgrade().is_some(), "registered slot is held by the registry");
        // ...and is released by the last owner's drop alone, even
        // though ctx1 itself still lives here.
        drop(slot1);
        crate::metafile_fonts::wait_until_released(&weak1);
        settle(&ctx1);
        settle(&ctx2);
        crate::metafile_fonts::notify_contexts();
        assert_ne!(repaint_delay(&ctx1), std::time::Duration::ZERO, "a new notification no longer finds the dropped context");
        assert_eq!(repaint_delay(&ctx2), std::time::Duration::ZERO, "the still-registered context is notified");
        let weak2 = Arc::downgrade(&slot2.inner);
        drop(slot2);
        crate::metafile_fonts::wait_until_released(&weak2);
    }

    /// GC-EMF-012 D1: two owners of the same context share one inner
    /// registration; dropping one owner keeps notifications flowing to
    /// the context, dropping the last releases it completely.
    #[test]
    fn two_owners_share_one_context_registration() {
        let ctx = egui::Context::default();
        let first = crate::metafile_fonts::register_context(&ctx).expect("native registration");
        let second = crate::metafile_fonts::register_context(&ctx).expect("native registration");
        assert!(Arc::ptr_eq(&first.inner, &second.inner), "one inner registration per context");
        let weak = Arc::downgrade(&second.inner);
        let _ = repaint_delay(&ctx); // settle
        drop(first);
        crate::metafile_fonts::notify_contexts();
        assert_eq!(repaint_delay(&ctx), std::time::Duration::ZERO, "remaining owner keeps notifications alive");
        assert!(weak.upgrade().is_some(), "inner still held by the second owner + registry");
        drop(second);
        crate::metafile_fonts::wait_until_released(&weak);
        settle(&ctx);
        crate::metafile_fonts::notify_contexts();
        assert_ne!(repaint_delay(&ctx), std::time::Duration::ZERO, "a new notification no longer finds the context");
    }

    /// Drawing objects that share one payload allocation (the XLSX reader shares one `Arc` per
    /// media part) share one cache entry and texture, instead of rasterizing the same bytes
    /// once per object. Another workbook, or a second allocation of the same bytes, is its own.
    #[test]
    fn drawing_objects_sharing_a_payload_share_one_texture() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = Arc::new(EMF.to_vec());
        let a = tex(&mut cache, &ctx, 1, 1, &data, 320).expect("renders");
        let b = tex(&mut cache, &ctx, 1, 2, &data, 320).expect("the other object renders");
        assert_eq!(b.id(), a.id(), "same payload, same workbook: one texture");
        assert_eq!(cache.entries.len(), 1);
        assert_ne!(tex(&mut cache, &ctx, 2, 1, &data, 320).expect("other workbook renders").id(), a.id(), "another workbook never shares");
        let copy = Arc::new(EMF.to_vec());
        assert_ne!(
            tex(&mut cache, &ctx, 1, 3, &copy, 320).expect("second allocation renders").id(),
            a.id(),
            "identity is the allocation, not the content"
        );
        assert_eq!(cache.entries.len(), 3);
    }

    /// A cached raster whose aspect ratio no longer matches the target is not squashed into
    /// the new shape (GC-EMF-003D §5): it is rasterized again at the target's proportions.
    #[test]
    fn aspect_change_rerasterizes_instead_of_squashing_the_cached_texture() {
        assert!(aspect_compatible((640, 400), (320, 200)), "same aspect, smaller");
        assert!(aspect_compatible((640, 400), (640, 400)), "unchanged");
        assert!(!aspect_compatible((640, 640), (640, 320)), "square to 2:1");
        assert!(!aspect_compatible((640, 320), (320, 640)), "2:1 to 1:2");
        assert!(!aspect_compatible((640, 400), (320, 400)), "width only");
        assert!(!aspect_compatible((640, 400), (640, 200)), "height only");

        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = Arc::new(EMF.to_vec());
        let key = key(1, 1, &data);
        let square = cache.texture(&ctx, key, &data, (640, 640)).ready().expect("square renders");
        assert_eq!(cache.texture(&ctx, key, &data, (320, 320)).ready().expect("smaller").id(), square.id(), "smaller, same aspect: reused");
        assert_ne!(
            cache.texture(&ctx, key, &data, (640, 320)).ready().expect("stretched target renders").id(),
            square.id(),
            "aspect changed: rasterized again"
        );
        assert_eq!(cache.entries.len(), 1, "one payload key, variants under it");
    }

    /// Smooth zoom (and DPI, which scales `want` the same way) decodes again only when the
    /// texture-size bucket changes, not on every step (GC-EMF-003D §6).
    #[test]
    fn zoom_steps_reuse_the_texture_until_the_size_bucket_changes() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = Arc::new(EMF.to_vec());
        // A 320px picture at 50%..400% zoom, in steps: buckets are 192, 256, 384, 512, 768, 1024, 1536.
        let wants = [160u32, 200, 240, 300, 320, 400, 480, 640, 800, 960, 1280];
        let mut ids = Vec::new();
        for want in wants {
            ids.push(tex(&mut cache, &ctx, 1, 1, &data, want).expect("renders").id());
            frame(&ctx); // each zoom step is its own frame, with a fresh work budget
        }
        assert_eq!(ids[1], ids[2], "200 and 240 share the 256 bucket");
        assert_eq!(ids[3], ids[4], "300 and 320 share the 384 bucket");
        assert_eq!(ids[5], ids[6], "400 and 480 share the 512 bucket");
        assert_eq!(ids[8], ids[9], "800 and 960 share the 1024 bucket");
        let mut distinct = Vec::new();
        for id in &ids {
            if !distinct.contains(id) {
                distinct.push(*id);
            }
        }
        assert_eq!(distinct.len(), 7, "one decode per bucket crossed, not per zoom step: {ids:?}");
        assert_eq!(cache.entries.len(), 1);
    }

    /// While a larger re-rasterization waits for the next frame's budget turn, the previous
    /// texture keeps drawing instead of a placeholder, and its entry is kept (GC-EMF-003D §7).
    #[test]
    fn a_deferred_rerasterization_keeps_the_previous_texture() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = Arc::new(EMF.to_vec());
        let small = tex(&mut cache, &ctx, 1, 1, &data, 320).expect("small renders");
        // Spend most of this frame's metafile budget on another picture (1536x1536 of the
        // 4M-pixel budget, on top of the small raster above).
        let other = Arc::new(EMF.to_vec());
        assert!(tex(&mut cache, &ctx, 1, 2, &other, 1536).is_some(), "the budget is mostly spent");
        // A 1600px redraw (a 2048x2048 raster) does not fit what is left of the budget.
        let deferred = tex(&mut cache, &ctx, 1, 1, &data, 1600).expect("previous texture still draws");
        assert_eq!(deferred.id(), small.id(), "not a placeholder, not a new raster");
        assert!(
            cache.entries.get(&key(1, 1, &data)).is_some_and(|vs| vs.iter().any(|e| e.texture.as_ref().is_some_and(|t| t.id() == small.id()))),
            "the entry survived the deferral"
        );
        frame(&ctx);
        let larger = tex(&mut cache, &ctx, 1, 1, &data, 1600).expect("next frame rasterizes");
        assert_ne!(larger.id(), small.id());
    }

    /// GC-EMF-003D-R1 §2: one payload shown at two incompatible sizes in the same viewport
    /// must settle, not re-rasterize forever. 120 frames at a fixed viewport: after warm-up
    /// every call is a hit on one of the retained variants.
    #[test]
    fn shared_payload_at_two_sizes_stays_stable_over_frames() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = Arc::new(EMF.to_vec());
        let key = key(1, 1, &data);
        for _ in 0..120 {
            assert!(cache.texture(&ctx, key, &data, (640, 640)).ready().is_some());
            assert!(cache.texture(&ctx, key, &data, (640, 320)).ready().is_some());
            frame(&ctx);
        }
        assert!(
            cache.stats.rasterizations <= 4,
            "rasterizations={} hits={} misses={} deferred={}",
            cache.stats.rasterizations,
            cache.stats.hits,
            cache.stats.misses,
            cache.stats.deferred
        );
        assert!(cache.stats.hits >= 200, "hits={} misses={}", cache.stats.hits, cache.stats.misses);
    }

    /// §2 matrix on one payload: five sizes/aspects alternating, plus 50 same-size objects.
    /// After warm-up there are no more misses: every size keeps its own variant.
    #[test]
    fn shared_payload_many_sizes_and_objects_settle() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = Arc::new(EMF.to_vec());
        let key = key(1, 1, &data);
        let sizes = [(640, 640), (640, 320), (320, 640), (640, 400), (320, 200)];
        for _ in 0..3 {
            for want in sizes {
                assert!(cache.texture(&ctx, key, &data, want).ready().is_some());
            }
            frame(&ctx);
        }
        let (misses, rasterizations) = (cache.stats.misses, cache.stats.rasterizations);
        for _ in 0..10 {
            for want in sizes {
                assert!(cache.texture(&ctx, key, &data, want).ready().is_some());
            }
            for _ in 0..45 {
                assert!(cache.texture(&ctx, key, &data, (640, 400)).ready().is_some());
            }
            frame(&ctx);
        }
        assert_eq!(cache.stats.misses, misses, "no misses once settled");
        assert!(rasterizations <= 5, "one raster per distinct variant, got {rasterizations}");
        assert!(cache.bytes <= MAX_CACHE_BYTES);
    }

    /// §5 counters over 1/10/50 distinct payloads: each payload rasterizes once, later frames
    /// are all hits, and per-frame floating-picture work (not whole-frame time) is recorded.
    #[test]
    fn cache_counters_measure_one_ten_and_fifty_payloads() {
        for n in [1usize, 10, 50] {
            let ctx = egui::Context::default();
            let mut cache = Cache::default();
            let datas: Vec<Arc<Vec<u8>>> = (0..n).map(|_| Arc::new(EMF.to_vec())).collect();
            for _ in 0..8 {
                for (i, d) in datas.iter().enumerate() {
                    let _ = tex(&mut cache, &ctx, 1, i as u32, d, 320);
                }
                frame(&ctx);
            }
            assert_eq!(
                cache.stats.rasterizations, n as u64,
                "n={n}: hits={} misses={} deferred={}",
                cache.stats.hits, cache.stats.misses, cache.stats.deferred
            );
            assert!(cache.stats.hits >= (n * 6) as u64, "n={n} hits={}", cache.stats.hits);
            assert!(cache.stats.raster_ms_total > 0.0);
            let samples = cache.stats.frame_work_samples();
            assert!(samples.len() >= 8, "n={n} samples={}", samples.len());
            let (p50, p95, p99) = (percentile(&samples, 50.0), percentile(&samples, 95.0), percentile(&samples, 99.0));
            assert!(p50 <= p95 && p95 <= p99, "n={n} p50={p50} p95={p95} p99={p99}");
            eprintln!(
                "counters n={n} rasterizations={} hits={} misses={} deferred={} evictions={} raster_ms={:.2} frame_work_ms p50={p50:.2} p95={p95:.2} p99={p99:.2}",
                cache.stats.rasterizations,
                cache.stats.hits,
                cache.stats.misses,
                cache.stats.deferred,
                cache.stats.evictions,
                cache.stats.raster_ms_total
            );
        }
    }

    /// §4: a large picture behind small ones, and several large pictures, all appear within a
    /// few frames and then stay put (no starvation, no late thrashing).
    #[test]
    fn large_pictures_are_not_starved_by_small_or_large_neighbours() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let smalls: Vec<Arc<Vec<u8>>> = (0..3).map(|_| Arc::new(EMF.to_vec())).collect();
        for (i, d) in smalls.iter().enumerate() {
            assert!(tex(&mut cache, &ctx, 1, i as u32, d, 320).is_some());
        }
        let large = Arc::new(EMF.to_vec());
        let mut shown = None;
        for _ in 0..5 {
            if let Some(t) = tex(&mut cache, &ctx, 1, 9, &large, 2048) {
                shown = Some(t.id());
                break;
            }
            frame(&ctx);
        }
        let shown = shown.expect("the large picture appears within a few frames");
        frame(&ctx);
        assert_eq!(tex(&mut cache, &ctx, 1, 9, &large, 2048).expect("stays").id(), shown);

        let (a, b) = (Arc::new(EMF.to_vec()), Arc::new(EMF.to_vec()));
        frame(&ctx);
        let ta = tex(&mut cache, &ctx, 1, 20, &a, 2048).expect("first large admitted");
        assert!(tex(&mut cache, &ctx, 1, 21, &b, 2048).is_none(), "second large waits a frame");
        frame(&ctx);
        let tb = tex(&mut cache, &ctx, 1, 21, &b, 2048).expect("second large next frame");
        assert_eq!(tex(&mut cache, &ctx, 1, 20, &a, 2048).expect("first stays cached").id(), ta.id());
        frame(&ctx);
        assert_eq!(tex(&mut cache, &ctx, 1, 21, &b, 2048).expect("second stays cached").id(), tb.id());
        assert_eq!(cache.stats.rasterizations, 6, "3 small + large + a + b, then all hits");
    }

    /// §4: a deferred re-rasterization must not fall back to a squashed previous texture at an
    /// incompatible aspect: it shows the placeholder that frame, the real raster next frame.
    #[test]
    fn a_deferred_raster_never_returns_an_incompatible_aspect() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = Arc::new(EMF.to_vec());
        let key = key(1, 1, &data);
        assert!(cache.texture(&ctx, key, &data, (640, 640)).ready().is_some(), "square cached");
        let other = Arc::new(EMF.to_vec());
        assert!(tex(&mut cache, &ctx, 1, 2, &other, 1536).is_some(), "budget mostly spent in this frame");
        assert!(cache.texture(&ctx, key, &data, (1600, 800)).ready().is_none(), "deferred, and the square raster is not squashed into 2:1");
        frame(&ctx);
        assert!(cache.texture(&ctx, key, &data, (1600, 800)).ready().is_some(), "admitted next frame");
    }

    /// §4/§6 zoom there and back: returning to a previous zoom hits the retained variant
    /// instead of rasterizing again.
    #[test]
    fn zooming_back_hits_the_retained_variant() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = Arc::new(EMF.to_vec());
        for want in [160u32, 320, 640, 1280] {
            assert!(tex(&mut cache, &ctx, 1, 1, &data, want).is_some());
            frame(&ctx);
        }
        let done = cache.stats.rasterizations;
        for want in [640u32, 320, 160] {
            assert!(tex(&mut cache, &ctx, 1, 1, &data, want).is_some());
            frame(&ctx);
        }
        assert_eq!(cache.stats.rasterizations, done, "no re-rasterization on the way back: hits={} misses={}", cache.stats.hits, cache.stats.misses);
    }

    /// 004D: a real text metafile now renders through the cache (no placeholder), and a
    /// font-generation change evicts only its text entries — raster entries survive,
    /// and a previously failed text entry is retried under the new generation.
    #[test]
    fn text_entries_render_and_invalidate_on_font_generation_change() {
        use std::sync::atomic::{AtomicU64, Ordering};
        let ctx = egui::Context::default();
        let generation = Arc::new(AtomicU64::new(1));
        seed_resolver(&ctx, Arc::clone(&generation));
        let mut cache = Cache::default();
        let data = Arc::new(TEXT_LATIN.to_vec());
        let first = tex(&mut cache, &ctx, 1, 1, &data, 320).expect("text renders through the cache");
        assert!(cache.entries.get(&key(1, 1, &data)).is_some_and(|vs| vs.iter().any(|e| e.text)), "entry marked text");
        // A raster picture in the same cache must survive the generation change untouched.
        let png_data = Arc::new(png(64, 64, [10, 200, 30, 255]));
        let png_tex = tex(&mut cache, &ctx, 1, 2, &png_data, 64).expect("png renders");
        let rasterizations_before = cache.stats.rasterizations;
        generation.store(2, Ordering::Relaxed);
        let second = tex(&mut cache, &ctx, 1, 1, &data, 320).expect("text re-renders after generation change");
        assert_ne!(second.id(), first.id(), "text entry was invalidated and re-rasterized");
        assert_eq!(cache.stats.rasterizations, rasterizations_before + 1);
        assert_eq!(tex(&mut cache, &ctx, 1, 2, &png_data, 64).expect("png still cached").id(), png_tex.id(), "raster entry survives");
        assert_eq!(cache.stats.rasterizations, rasterizations_before + 1, "png was a hit");
    }

    #[test]
    fn failed_text_entry_records_generation_and_retries_after_change() {
        use std::sync::atomic::AtomicU64;
        struct NoFont;
        impl FontResolver for NoFont {
            fn resolve(&self, _r: &gridcraft_vector::FontRequest) -> Option<gridcraft_vector::ResolvedFace> {
                None
            }
            fn generation(&self) -> u64 {
                1
            }
        }
        let ctx = egui::Context::default();
        store_font_resolver(&ctx, Arc::new(NoFont) as Arc<dyn FontResolver>);
        let mut cache = Cache::default();
        let data = Arc::new(TEXT_LATIN.to_vec());
        assert!(tex(&mut cache, &ctx, 1, 1, &data, 320).is_none(), "no font: placeholder");
        assert_eq!(cache.stats.rasterizations, 1, "first font-dependent attempt rasterized once");
        assert_eq!(cache.fonts_generation, Some(1), "the failed text attempt records its revision");
        assert!(cache.entries.get(&key(1, 1, &data)).is_some_and(|vs| vs.iter().any(|e| e.text && e.failure.is_some())));
        assert!(tex(&mut cache, &ctx, 1, 1, &data, 320).is_none(), "failure is cached, not retried blindly");
        assert_eq!(cache.stats.rasterizations, 1, "identical call reuses the negative entry without rasterizing");
        // Fonts become available (new generation): the negative text entry must not block.
        let generation = Arc::new(AtomicU64::new(2));
        seed_resolver(&ctx, generation);
        assert!(tex(&mut cache, &ctx, 1, 1, &data, 320).is_some(), "retried under the new generation");
        assert_eq!(cache.stats.rasterizations, 2, "changing the revision permits exactly one retry");
    }

    #[test]
    fn parse_failure_is_cached_separately_from_font_revisions() {
        use std::sync::atomic::{AtomicU64, Ordering};
        let ctx = egui::Context::default();
        let generation = Arc::new(AtomicU64::new(1));
        seed_resolver(&ctx, Arc::clone(&generation));
        let mut cache = Cache::default();
        let bad = Arc::new(EMF[..60].to_vec());
        assert!(tex(&mut cache, &ctx, 1, 1, &bad, 320).is_none(), "parse failure: placeholder");
        let entry = cache.entries.get(&key(1, 1, &bad)).and_then(|vs| vs.first()).expect("negative entry");
        assert!(!entry.text, "parse failure happened before font layout and is not a font failure");
        assert!(cache.fonts_generation.is_none(), "a parse failure records no font generation");
        generation.store(2, Ordering::Relaxed);
        assert!(tex(&mut cache, &ctx, 1, 1, &bad, 320).is_none(), "parse failure stays cached across generations");
        assert_eq!(cache.stats.rasterizations, 1, "parse failure was not retried due to a font revision change");
    }

    #[test]
    fn readiness_revision_invalidates_bundled_raster_when_catalog_becomes_usable() {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        struct ReadyResolver {
            generation: Arc<AtomicU64>,
            ready: Arc<AtomicBool>,
            inner: crate::metafile_fonts::BundledResolver,
        }
        impl FontResolver for ReadyResolver {
            fn resolve(&self, request: &gridcraft_vector::FontRequest) -> Option<gridcraft_vector::ResolvedFace> {
                self.inner.resolve(request)
            }
            fn fallback_for(&self, ch: char, exclude: &[gridcraft_vector::FaceId]) -> Option<gridcraft_vector::ResolvedFace> {
                self.inner.fallback_for(ch, exclude)
            }
            fn generation(&self) -> u64 {
                crate::metafile_fonts::cache_revision(self.generation.load(Ordering::Relaxed), self.ready.load(Ordering::Relaxed))
            }
        }
        let ctx = egui::Context::default();
        let generation = Arc::new(AtomicU64::new(1));
        let ready = Arc::new(AtomicBool::new(false));
        let resolver: Arc<dyn FontResolver> = Arc::new(ReadyResolver {
            generation: Arc::clone(&generation),
            ready: Arc::clone(&ready),
            inner: crate::metafile_fonts::BundledResolver::embedded(),
        });
        store_font_resolver(&ctx, resolver);
        let mut cache = Cache::default();
        let data = Arc::new(TEXT_LATIN.to_vec());
        let first = tex(&mut cache, &ctx, 1, 1, &data, 320).expect("bundled raster");
        let after_first = cache.stats.rasterizations;
        // The catalog published generation 1 first but is not usable until its initializer ends:
        // readiness changing at the same catalog generation must invalidate bundled-font pixels.
        ready.store(true, Ordering::Relaxed);
        let second = tex(&mut cache, &ctx, 1, 1, &data, 320).expect("ready raster");
        assert_ne!(second.id(), first.id(), "ready state invalidated the bundled-font raster");
        assert_eq!(cache.stats.rasterizations, after_first + 1);
        // Later catalog changes still invalidate through the generation.
        generation.store(2, Ordering::Relaxed);
        let third = tex(&mut cache, &ctx, 1, 1, &data, 320).expect("later generation raster");
        assert_ne!(third.id(), second.id(), "catalog generation change invalidates the text entry");
        assert_eq!(cache.stats.rasterizations, after_first + 2);
    }

    #[test]
    fn failed_and_deferred_pictures_have_distinct_statuses() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let bad = Arc::new(EMF[..60].to_vec());
        let key_bad = key(1, 1, &bad);
        let first = cache.texture(&ctx, key_bad, &bad, (320, 320));
        assert!(matches!(first, PictureTexture::Failed(PictureFailure::Invalid)), "permanent refusal is Failed");
        let rasterizations = cache.stats.rasterizations;
        let again = cache.texture(&ctx, key_bad, &bad, (320, 320));
        assert!(matches!(again, PictureTexture::Failed(PictureFailure::Invalid)), "cached failure keeps its status");
        assert_eq!(cache.stats.rasterizations, rasterizations, "failed status is reused without decoding");

        let good = Arc::new(EMF.to_vec());
        spend_budget(&mut cache, &ctx, false);
        let deferred = cache.texture(&ctx, key(1, 2, &good), &good, (320, 320));
        assert!(matches!(deferred, PictureTexture::Deferred), "budget deferral is Deferred, not Failed");
        frame(&ctx);
        let ready = cache.texture(&ctx, key(1, 2, &good), &good, (320, 320));
        assert!(matches!(ready, PictureTexture::Ready(_)), "deferred picture renders when its turn comes");

        assert_eq!(classify_metafile_failure(&MetafileError::UnsupportedRendering("rop")), PictureFailure::Unsupported);
        assert_eq!(classify_metafile_failure(&MetafileError::Malformed("bad".into())), PictureFailure::Invalid);
        assert_eq!(classify_metafile_failure(&MetafileError::RasterTooLarge { width: 1, height: 1, reason: "cap" }), PictureFailure::TooLarge);
        assert_eq!(PictureFailure::Unsupported.message(), "This picture uses a feature that cannot be displayed.");
        for failure in [PictureFailure::Unsupported, PictureFailure::Invalid, PictureFailure::TooLarge] {
            let message = failure.message();
            let russian = crate::i18n::Language::Ru.tr(message);
            assert_ne!(russian, message, "Russian UI must translate the picture failure {message:?}");
            assert!(russian.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)), "{message:?} -> {russian:?}");
        }
    }

    #[test]
    fn target_dependent_failures_include_placement_refusals() {
        assert!(target_dependent_failure(&MetafileError::UnsupportedRendering("placed text exceeds bounds")));
        assert!(target_dependent_failure(&MetafileError::RasterTooLarge { width: 1, height: 1, reason: "cap" }));
        assert!(target_dependent_failure(&MetafileError::SizeOverflow));
        assert!(!target_dependent_failure(&MetafileError::TextLayout("missing font".into())));
        assert!(!target_dependent_failure(&MetafileError::Malformed("damaged".into())));
    }

    #[test]
    fn overflow_keeps_a_bounded_lower_resolution_variant_and_settles() {
        let ctx = egui::Context::default();
        let headroom = 1_000_000usize;
        let mut cache = Cache { bytes: MAX_CACHE_BYTES - headroom, ..Default::default() };
        let data = Arc::new(EMF.to_vec());
        let k = key(1, 1, &data);
        let full_target = (2048, 2048);
        let first = match cache.texture(&ctx, k, &data, full_target) {
            PictureTexture::Ready(texture) => texture,
            _ => panic!("expected a bounded lower-resolution variant"),
        };
        assert!(first.size()[0] < 2048 && first.size()[1] < 2048, "lower-res variant: {:?}", first.size());
        assert_eq!(first.size()[0], first.size()[1], "aspect preserved");
        assert!(first.size()[0] as usize * first.size()[1] as usize * 4 <= headroom, "bounded by the free cache headroom");
        let entry = cache.entries.get(&k).and_then(|vs| vs.first()).expect("retained reduced variant");
        assert_eq!(entry.reduced_for, Some(full_target));
        assert_eq!(cache.stats.rasterizations, 1, "decoded directly at the fitting variant size");
        let second = match cache.texture(&ctx, k, &data, full_target) {
            PictureTexture::Ready(texture) => texture,
            _ => panic!("reduced variant should serve the same target"),
        };
        assert_eq!(second.id(), first.id(), "reduced variant is stable across frames");
        assert_eq!(cache.stats.rasterizations, 1, "no repeat rasterization");
        frame(&ctx);
        assert!(matches!(cache.texture(&ctx, k, &data, full_target), PictureTexture::Ready(texture) if texture.id() == first.id()));
        assert_eq!(cache.stats.rasterizations, 1);
    }

    #[test]
    fn capacity_placeholder_recovers_when_room_frees() {
        let ctx = egui::Context::default();
        let mut cache = Cache { bytes: MAX_CACHE_BYTES, ..Default::default() };
        let data = Arc::new(EMF.to_vec());
        let k = key(1, 1, &data);
        assert!(matches!(cache.texture(&ctx, k, &data, (320, 320)), PictureTexture::Deferred));
        assert_eq!(cache.stats.rasterizations, 0, "no room: no rasterize-and-discard attempt");
        assert!(cache.entries.get(&k).is_some_and(|vs| vs.iter().any(|e| e.texture.is_none() && e.failure.is_none())));
        frame(&ctx);
        cache.bytes = 0; // the visible entries that filled the cache are gone
        assert!(matches!(cache.texture(&ctx, k, &data, (320, 320)), PictureTexture::Ready(_)), "placeholder retries once room is free");
        assert_eq!(cache.stats.rasterizations, 1);
    }

    #[test]
    fn textless_metafiles_never_create_a_font_resolver() {
        let ctx = egui::Context::default();
        let mut cache = Cache::default();
        let data = Arc::new(EMF.to_vec());
        assert!(tex(&mut cache, &ctx, 1, 1, &data, 320).is_some());
        assert!(peek_font_resolver(&ctx).is_none(), "no font discovery for textless pictures");
        assert!(cache.fonts_generation.is_none());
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
