use super::draw::{Block, PdfMeasure, Xf, draw_prims, rgb_of};
use super::layout::segments;
use super::text::wrap_lines;
use super::{Anchor, Baseline, CellRef, Font, Page, Point, RangeRef, Rect, ShapeKind, Sheet, SheetLayout, TextDirection, Value, Workbook};
use gridcraft_model::CellPicture;
use std::borrow::Cow;
use std::collections::hash_map::Entry;

/// A decoded picture: RGBA pixels, width, height.
type Decoded = (Vec<u8>, u32, u32);

/// Most bytes of decoded pictures one render memoizes; a picture decoded past it is used once
/// and dropped (and decoded again on the next page that prints it).
const MAX_PIC_CACHE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum PicKey {
    /// A floating picture, keyed by what determines its decoded pixels: the
    /// content (FNV-1a hash + length of the source bytes) and the raster
    /// target size. Two placements sharing media at the same target decode
    /// (and, for metafiles, re-rasterize) once, matching the PDF backend's
    /// per-page dedupe of identical images; different targets decode apart.
    /// The hash is only a lookup hint (GC-EMF-009 §8.1): a cached entry is
    /// served only after exact byte equality against the stored source, so
    /// a collision can never substitute one picture for another — it merely
    /// decodes fresh, uncached.
    Floating(u64, usize, u32, u32),
    /// A cell picture: sheet index, cell and the thumbnail size it is decoded at.
    Cell(usize, CellRef, u32, u32),
}

/// Lookup hint for a picture's source bytes in decode/dedupe keys: FNV-1a over the bytes (plus
/// the length at the call site). Never treated as proof of identity (see [`PicKey::Floating`]);
/// planning estimates may share it, serving may not.
fn content_hash(data: &[u8]) -> u64 {
    #[cfg(test)]
    CONTENT_HASH_CALLS.with(|calls| calls.set(calls.get() + 1));
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in data {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
thread_local! {
    static CONTENT_HASH_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_content_hash_calls() {
    CONTENT_HASH_CALLS.with(|calls| calls.set(0));
}

#[cfg(test)]
pub(super) fn content_hash_calls() -> usize {
    CONTENT_HASH_CALLS.with(|calls| calls.get())
}

/// Planner-side content hashes keyed by payload allocation, computed lazily only when a picture
/// first reaches a printed page and reused across layouts/placements sharing that allocation
/// (CR4-17).
fn cached_content_hash(data: &[u8], ptr: usize, cache: &mut std::collections::HashMap<usize, u64>) -> u64 {
    *cache.entry(ptr).or_insert_with(|| content_hash(data))
}

struct CachedPic {
    decoded: Option<Decoded>,
    /// The decode consulted metafile fonts (text-bearing metafile), so a font
    /// generation change invalidates this entry; textless pictures stay reusable.
    uses_fonts: bool,
    generation: u64,
}

/// Decoded pictures reused across the pages (and repeated title rows) that print them, so a
/// picture is decoded once per render instead of once per page (#2389).
#[derive(Default)]
pub(super) struct PicCache {
    map: std::collections::HashMap<PicKey, CachedPic>,
    /// Source bytes behind each cached floating entry, kept by `Arc` (the
    /// workbook's own allocation, cloned - no copy) so a served entry can be
    /// verified by exact equality before reuse.
    floating_sources: std::collections::HashMap<PicKey, std::sync::Arc<Vec<u8>>>,
    /// Bytes of pixels in `map`.
    bytes: u64,
    /// Content hashes for unplanned pictures (e.g. decoder-refused rasters) reached while
    /// drawing, keyed by payload allocation so repeated pages/placements reuse one scan.
    hashes: std::collections::HashMap<usize, u64>,
    /// Laid-out charts (with their [`chart_cost`](super::chart_cost)) keyed by (sheet, chart),
    /// rendered once however many pages they touch. Only charts that can still be drawn are kept.
    pub(super) charts: std::collections::HashMap<(usize, usize), (Vec<gridcraft_chart::Prim>, usize)>,
    /// Charts too big for what was left of the budget: never drawn, so not rendered again.
    pub(super) rejected_charts: std::collections::HashSet<(usize, usize)>,
    /// Chart cost units emitted so far. Each page a chart touches gets its own copy in the PDF,
    /// so a workbook-controlled anchor over thousands of pages would multiply them without bound.
    pub(super) chart_prims: usize,
}

impl PicCache {
    /// Content hash for an unplanned picture, computed once per payload allocation across pages.
    fn fallback_content_hash(&mut self, data: &std::sync::Arc<Vec<u8>>) -> u64 {
        let ptr = std::sync::Arc::as_ptr(data) as usize;
        *self.hashes.entry(ptr).or_insert_with(|| content_hash(data))
    }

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
                e.insert(CachedPic { decoded, uses_fonts: false, generation: 0 })
            }
        };
        slot.decoded.as_ref().map(Cow::Borrowed)
    }

    /// The decoded floating picture for `key`, but only served from cache
    /// when the stored source bytes are exactly `source` (same allocation
    /// or equal bytes). A hash collision therefore decodes fresh and is
    /// never cached over the resident entry - reuse of identical media is
    /// preserved, substitution is impossible.
    /// Text-bearing metafile entries record `generation` and are re-decoded when the resolver
    /// generation changes during the render (CR4-22); textless entries remain reusable.
    pub(super) fn get_floating(
        &mut self,
        key: PicKey,
        source: &std::sync::Arc<Vec<u8>>,
        generation: u64,
        decode: impl FnOnce() -> (Option<Decoded>, bool),
    ) -> Option<Cow<'_, Decoded>> {
        enum Lookup {
            Hit,
            Collision,
            Stale,
            Miss,
        }
        let lookup = match self.map.get(&key) {
            None => Lookup::Miss,
            Some(slot) => {
                let same_source = self
                    .floating_sources
                    .get(&key)
                    .is_some_and(|stored| std::sync::Arc::ptr_eq(stored, source) || stored.as_slice() == source.as_slice());
                if !same_source {
                    Lookup::Collision
                } else if slot.uses_fonts && slot.generation != generation {
                    Lookup::Stale
                } else {
                    Lookup::Hit
                }
            }
        };
        match lookup {
            Lookup::Hit => return self.map.get(&key).and_then(|slot| slot.decoded.as_ref()).map(Cow::Borrowed),
            Lookup::Collision => return decode().0.map(Cow::Owned),
            Lookup::Miss | Lookup::Stale => {}
        }
        if matches!(lookup, Lookup::Stale) {
            if let Some(old) = self.map.remove(&key) {
                self.bytes = self.bytes.saturating_sub(old.decoded.as_ref().map_or(0, |d| d.0.len() as u64));
            }
            self.floating_sources.remove(&key);
        }
        let (decoded, uses_fonts) = decode();
        let size = decoded.as_ref().map_or(0, |d| d.0.len() as u64);
        if self.bytes.saturating_add(size) > MAX_PIC_CACHE_BYTES {
            return decoded.map(Cow::Owned);
        }
        self.bytes = self.bytes.saturating_add(size);
        self.floating_sources.insert(key, source.clone());
        match self.map.entry(key) {
            Entry::Vacant(e) => e.insert(CachedPic { decoded, uses_fonts, generation }).decoded.as_ref().map(Cow::Borrowed),
            Entry::Occupied(e) => {
                // Unreachable after the lookups above unless the maps disagree;
                // keep the resident entry rather than overwrite unverified.
                e.into_mut().decoded.as_ref().map(Cow::Borrowed)
            }
        }
    }

    /// The chart's primitives for one more page, or `None` once they no longer fit
    /// [`MAX_CHART_PRIMS`](super::MAX_CHART_PRIMS). `render` runs at most once per chart; a chart
    /// that doesn't fit is dropped at once and remembered, so its vectors are never retained.
    pub(super) fn chart(&mut self, key: (usize, usize), render: impl FnOnce() -> Vec<gridcraft_chart::Prim>) -> Option<&[gridcraft_chart::Prim]> {
        if self.rejected_charts.contains(&key) {
            return None;
        }
        let (prims, cost) = match self.charts.remove(&key) {
            Some(cached) => cached,
            None => {
                let prims = render();
                let cost = super::chart_cost(&prims);
                (prims, cost)
            }
        };
        if self.chart_prims.saturating_add(cost) > super::MAX_CHART_PRIMS {
            self.rejected_charts.insert(key);
            return None;
        }
        self.chart_prims += cost;
        Some(&self.charts.entry(key).or_insert((prims, cost)).0)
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

/// Exact size `image::DynamicImage::thumbnail(w, h)` produces for a `sw` x `sh` source: the
/// nearest-pixel rounding of the library's `resize_dimensions(fill = false)`, including its
/// upscaling when the source is smaller than the box. Shared by the cell-picture planner, its
/// room check and the actual `thumbnail_exact` call so budgets match the pixels drawn (CR4-18).
pub(super) fn thumbnail_dimensions(sw: u32, sh: u32, tw: u32, th: u32) -> (u32, u32) {
    let wratio = f64::from(tw.max(1)) / f64::from(sw.max(1));
    let hratio = f64::from(th.max(1)) / f64::from(sh.max(1));
    let ratio = wratio.min(hratio);
    let nw = (f64::from(sw) * ratio).round().max(1.0) as u64;
    let nh = (f64::from(sh) * ratio).round().max(1.0) as u64;
    if nw > u64::from(u32::MAX) {
        let ratio = f64::from(u32::MAX) / f64::from(sw.max(1));
        (u32::MAX, (f64::from(sh) * ratio).round().max(1.0) as u32)
    } else if nh > u64::from(u32::MAX) {
        let ratio = f64::from(u32::MAX) / f64::from(sh.max(1));
        ((f64::from(sw) * ratio).round().max(1.0) as u32, u32::MAX)
    } else {
        (nw as u32, nh as u32)
    }
}

/// Decodes a cell picture to RGBA scaled to fit `tw` x `th` pixels, unless the PDF has no
/// `room` left for the exact thumbnail size it will produce.
pub(super) fn decode_cell_picture(data: &[u8], tw: u32, th: u32, room: u64) -> Option<Decoded> {
    let (iw, ih) = crate::io::image_size(data)?;
    let (pw, ph) = thumbnail_dimensions(iw, ih, tw, th);
    if !fits(room, pw, ph) {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail_exact(pw, ph).to_rgba8();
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

/// The PDF backend's hard per-image pixel limit (`gridcraft-pdf`
/// `MAX_IMAGE_PIXELS`): `Page::image_rgba` silently drops anything larger,
/// so planner and decoder cap raster targets to it proportionally first
/// (CR2-001 Major) instead of letting a successful export lose the picture.
const PDF_BACKEND_MAX_PIXELS: u64 = 40_000_000;

/// Proportional cap to the PDF backend pixel limit, checked arithmetic,
/// aspect preserved, sides at least 1. Requests already within the limit
/// pass through unchanged.
///
/// Invariant (GC-EMF-012A §4): both sides ≥ 1 and the product never
/// exceeds the cap — including extreme aspects. Flooring can scale a
/// very narrow side to 0 and the `max(1)` clamp then inflates it back
/// to 1 while the long side still exceeds the cap on its own (e.g.
/// 1×50M → 1×44.7M), so after clamping the larger side is shrunk to
/// `cap / smaller` whenever the product still overflows. The smaller
/// side after proportional scaling never exceeds √cap, so that
/// quotient is always ≥ 1.
pub(super) fn cap_backend_pixels(w: u32, h: u32) -> (u32, u32) {
    let px = u64::from(w) * u64::from(h);
    let (mut cw, mut ch) = if px <= PDF_BACKEND_MAX_PIXELS {
        (w.max(1), h.max(1))
    } else {
        let scale = (PDF_BACKEND_MAX_PIXELS as f64 / px as f64).sqrt();
        (((f64::from(w) * scale).floor() as u32).max(1), ((f64::from(h) * scale).floor() as u32).max(1))
    };
    while u64::from(cw) * u64::from(ch) > PDF_BACKEND_MAX_PIXELS {
        if cw >= ch {
            cw = ((PDF_BACKEND_MAX_PIXELS / u64::from(ch.max(1))) as u32).max(1);
        } else {
            ch = ((PDF_BACKEND_MAX_PIXELS / u64::from(cw.max(1))) as u32).max(1);
        }
    }
    (cw, ch)
}

/// Decodes an embedded picture to RGBA, downscaled to at most `max_w`×`max_h` pixels, unless the
/// Source dimensions accepted by the raster decoder: both sides non-zero and at most 60M pixels.
/// Shared by the planner and `decode_image` so a raster the decoder always refuses is never
/// charged against the raster-target budget (CR4-19).
fn raster_source_size(data: &[u8]) -> Option<(u32, u32)> {
    let (w, h) = crate::io::image_size(data)?;
    (w > 0 && h > 0 && u64::from(w).saturating_mul(u64::from(h)) <= 60_000_000).then_some((w, h))
}

/// Decodes an embedded picture to RGBA at an exact final target size, unless the PDF has no
/// `room` left for it.
fn decode_image_at(data: &[u8], target_w: u32, target_h: u32, room: u64) -> Option<Decoded> {
    let (w, h) = raster_source_size(data)?;
    if target_w == 0 || target_h == 0 || !fits(room, target_w, target_h) {
        return None;
    }
    let img = image::load_from_memory(data).ok()?;
    let img = if img.width() == target_w && img.height() == target_h {
        img
    } else {
        // Resize directly to the final size computed once: re-running aspect fit on the rounded
        // result would shrink it again (CR4-20).
        img.thumbnail_exact(target_w, target_h)
    };
    let rgba = img.to_rgba8();
    let (pw, ph) = (rgba.width(), rgba.height());
    debug_assert!(pw == target_w && ph == target_h, "source {w}x{h} produced {pw}x{ph} for {target_w}x{target_h}");
    Some((rgba.into_raw(), pw, ph))
}

/// Decodes an embedded picture to RGBA, downscaled to at most `max_w` x `max_h` pixels, unless
/// the PDF has no `room` left for the final size it will produce.
fn decode_image(data: &[u8], max_w: u32, max_h: u32, room: u64) -> Option<Decoded> {
    let (w, h) = raster_source_size(data)?;
    // CR2-001: cap the request itself so the decoded size always fits the
    // backend limit even for unplanned pictures.
    let (cap_w, cap_h) = cap_backend_pixels(max_w.max(1), max_h.max(1));
    let (fit_w, fit_h) = aspect_fit(w, h, cap_w, cap_h);
    decode_image_at(data, fit_w, fit_h, room)
}

/// Aspect-fit size of a `sw` x `sh` raster inside `tw` x `th`, never upscaled: the same sizing
/// `image::DynamicImage::thumbnail` applies at decode time, nearest-pixel rounding included, so
/// planning budgets the pixels that will actually be produced (CR-035, CR4-20).
pub(super) fn aspect_fit(sw: u32, sh: u32, tw: u32, th: u32) -> (u32, u32) {
    if sw <= tw && sh <= th {
        return (sw, sh);
    }
    let scale = (f64::from(tw) / f64::from(sw.max(1))).min(f64::from(th) / f64::from(sh.max(1)));
    (((f64::from(sw) * scale).round() as u32).max(1), ((f64::from(sh) * scale).round() as u32).max(1))
}

/// One planned floating-picture raster target: the decoded size plus the planner's content key,
/// so drawing never re-hashes the source per page (CR-042). Keyed in the planned map by (sheet,
/// image, requested w/h) so each print layout's scale plans its own target (CR-039).
/// Planned-map key: (sheet, image index, requested width, requested height).
pub(super) type PlannedKey = (usize, usize, u32, u32);

#[derive(Clone, Copy, Debug)]
pub(super) struct PlannedTarget {
    pub size: (u32, u32),
    pub hash: u64,
    pub len: usize,
}

/// Print-time metafile context: the host's font resolver (if any), the print resolution, the
/// pre-planned raster targets per floating picture, and the one-time warnings a render
/// accumulates.
pub(super) struct PrintMeta<'a> {
    pub resolver: Option<&'a dyn gridcraft_vector::FontResolver>,
    pub dpi: u32,
    pub targets: &'a std::collections::HashMap<PlannedKey, PlannedTarget>,
    pub warnings: &'a mut Vec<String>,
    /// (sheet, image) placements whose budget placeholder was already
    /// warned about this render (CR-041): drawn on every page, warned once.
    pub placeholder_warned: &'a mut std::collections::HashSet<(usize, usize)>,
}

/// Caps a raster target to the vector rasterizer's absolute limits (side and
/// area), proportionally. Shared by the planner and the metafile decoder so
/// both agree on the size that will actually be produced.
fn cap_target(tw: u32, th: u32) -> (u32, u32) {
    let limits = gridcraft_vector::RenderLimits::DEFAULT;
    let cap_side = limits.max_side.min(gridcraft_vector::ABSOLUTE_MAX_SIDE);
    let cap_px = limits.max_pixels.min(gridcraft_vector::ABSOLUTE_MAX_PIXELS);
    let (mut tw, mut th) = (tw.max(1), th.max(1));
    let scale = (f64::from(cap_side) / f64::from(tw.max(th))).min(1.0);
    tw = (f64::from(tw) * scale).ceil().max(1.0) as u32;
    th = (f64::from(th) * scale).ceil().max(1.0) as u32;
    let px = u64::from(tw) * u64::from(th);
    if px > cap_px {
        let s = (cap_px as f64 / px as f64).sqrt();
        tw = (f64::from(tw) * s).floor().max(1.0) as u32;
        th = (f64::from(th) * s).floor().max(1.0) as u32;
    }
    (tw, th)
}

/// One floating picture the planner can size, with the pages it actually
/// prints on (visible in a page's body band, the same test `draw_objects`
/// applies). Pictures outside every printed block never appear here.
struct PlannedPic {
    sheet: usize,
    index: usize,
    /// Unscaled raster target (metafile-capped, or intrinsic for rasters).
    target: (u32, u32),
    metafile: bool,
    /// Content hash, computed lazily when the picture first reaches a printed page
    /// and reused across layouts/placements backed by the same allocation (CR4-17).
    hash: Option<u64>,
    len: usize,
    data: std::sync::Arc<Vec<u8>>,
    /// Sheet-pixel anchor rectangle.
    rect: (f64, f64, f64, f64),
    /// Requested (pre-cap, pre-aspect-fit) raster size for this layout
    /// occurrence: the planned-map key component (CR-039).
    req: (u32, u32),
    /// Global page indices (across layouts, in print order) it prints on.
    pages: Vec<usize>,
    /// Raster backend-cap pair (pre, post) for this occurrence, warned only when
    /// this occurrence actually prints (CR4-21).
    raster_cap: Option<((u32, u32), (u32, u32))>,
}

/// One cell picture candidate of a layout, hashed lazily only when it reserves on a page.
struct CellCandidate {
    cell: CellRef,
    picture: std::sync::Arc<CellPicture>,
    ptr: usize,
    pw: u32,
    ph: u32,
}

/// Sum of worst-case cell-picture pixel reservations for one page, deduplicated per distinct
/// content/thumbnail on that page (the drawer's first-drawn copy is what the backend reserves).
fn cell_reserve_for_page(
    title_rows: Option<(u32, u32)>,
    title_cols: Option<(u32, u32)>,
    rband: (u32, u32),
    cband: (u32, u32),
    by_start: &std::collections::HashMap<CellRef, RangeRef>,
    cell_cands: &[CellCandidate],
    hashes: &mut std::collections::HashMap<usize, u64>,
) -> u64 {
    let rsegs = segments(title_rows, rband);
    let csegs = segments(title_cols, cband);
    let mut seen: std::collections::HashSet<(u64, usize, u32, u32)> = std::collections::HashSet::new();
    let mut reserve = 0u64;
    for cand in cell_cands {
        // CR-037: reserve by the same merge-intersection rule the drawer uses
        // (block_merges): a merged picture whose start cell lies outside the band still draws
        // when its merge intersects the printed segments.
        let (mr0, mr1, mc0, mc1) = by_start.get(&cand.cell).map(|m| (m.start.row, m.end.row, m.start.col, m.end.col)).unwrap_or((
            cand.cell.row,
            cand.cell.row,
            cand.cell.col,
            cand.cell.col,
        ));
        let rows_hit = rsegs.iter().any(|s| mr0 <= s.1 && s.0 <= mr1);
        let cols_hit = csegs.iter().any(|s| mc0 <= s.1 && s.0 <= mc1);
        if rows_hit && cols_hit {
            let hash = cached_content_hash(&cand.picture.data, cand.ptr, hashes);
            if seen.insert((hash, cand.picture.data.len(), cand.pw, cand.ph)) {
                reserve = reserve.saturating_add(u64::from(cand.pw) * u64::from(cand.ph) * 4);
            }
        }
    }
    reserve
}

/// Emits each printed placement's raster/metafile cap warning once, using only live occurrences
/// so an excluded layout's cap note cannot describe an uncapped printed occurrence (CR4-21).
fn emit_cap_warnings(live: &[&PlannedPic], warnings: &mut Vec<String>) {
    let mut cap_warned: std::collections::HashSet<(usize, usize)> = std::collections::HashSet::new();
    for pic in live {
        if let Some((pre, post)) = pic.raster_cap {
            if cap_warned.insert((pic.sheet, pic.index)) {
                warnings.push(format!(
                    "floating picture ({} bytes): print raster capped at {}x{} (requested {}x{})",
                    pic.len, post.0, post.1, pre.0, pre.1
                ));
            }
        } else if pic.metafile && pic.target != pic.req && cap_warned.insert((pic.sheet, pic.index)) {
            warnings.push(format!(
                "floating picture ({} bytes): print raster capped at {}x{} (requested {}x{})",
                pic.len, pic.target.0, pic.target.1, pic.req.0, pic.req.1
            ));
        }
    }
}

/// Worst-case PDF image spend of one cell picture on one page, mirroring
/// `draw_cell_picture`'s guards and 150-dpi thumbnail target: the decoded
/// thumbnail size times 4 (RGB plus alpha - the backend's reservation).
/// `None` when the picture cannot draw (oversized guards, hidden by a merge,
/// or no visible cell content to reach it). This is a planning estimate:
/// merged and repeat-title occurrences are counted per page by the caller.
pub(super) fn cell_picture_pixels(
    sh: &Sheet,
    cell: CellRef,
    pic: &CellPicture,
    k: f32,
    by_start: &std::collections::HashMap<CellRef, RangeRef>,
) -> Option<(u32, u32)> {
    if pic.data.len() > 16 * 1024 * 1024 {
        return None;
    }
    let (iw, ih) = crate::io::image_size(&pic.data)?;
    if iw == 0 || ih == 0 || iw > 8192 || ih > 8192 || u64::from(iw) * u64::from(ih) > 16_000_000 {
        return None;
    }
    // Covered cells draw nothing; only a merge's top-left cell draws (with
    // the merged rectangle), and only cells the block visit reaches.
    if sh.merges.iter().any(|m| m.contains(cell) && m.start != cell) {
        return None;
    }
    let merge = by_start.get(&cell);
    if merge.is_none() && sh.value(cell).is_empty() {
        return None;
    }
    let (cols, rows) = match merge {
        Some(m) => ((m.start.col, m.end.col), (m.start.row, m.end.row)),
        None => ((cell.col, cell.col), (cell.row, cell.row)),
    };
    let w_pt: f32 = (cols.0..=cols.1).map(|c| sh.col_width(c)).sum::<f32>() * k;
    let h_pt: f32 = (rows.0..=rows.1).map(|r| sh.row_height(r)).sum::<f32>() * k;
    let pad = 2.0 * k;
    let (w_pt, h_pt) = ((w_pt - 2.0 * pad).max(0.0), (h_pt - 2.0 * pad).max(0.0));
    if w_pt <= 0.0 || h_pt <= 0.0 {
        return None;
    }
    let (tw, th) = (((w_pt / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32, ((h_pt / 72.0) * 150.0).ceil().clamp(1.0, 4000.0) as u32);
    // The exact `image` thumbnail size the decoder produces (including its upscaling of a
    // source smaller than the cell box), so the reserve matches the pixels drawn (CR4-18).
    Some(thumbnail_dimensions(iw, ih, tw, th))
}

/// CR-038 redistribution, extracted from the planner (keeps its cognitive
/// complexity in bounds): raster placeholders from the proportional pass
/// are restored - full target first, then the 1x1 floor - while the
/// per-page distinct accounting stays within the floating budget.
fn restore_raster_placeholders(
    live: &[&PlannedPic],
    planned: &mut std::collections::HashMap<PlannedKey, PlannedTarget>,
    raster_placeholders: &[usize],
    floating_budget: u64,
) {
    if raster_placeholders.is_empty() || floating_budget == 0 {
        return;
    }
    let key_of = |p: &PlannedPic| (p.sheet, p.index, p.req.0, p.req.1);
    // CR-038 redistribution: flooring one side of a thin raster to zero
    // placeholdered it even when the budget freed by metafile placeholders
    // easily covers its minimum. Restore raster placeholders - full target
    // first, then the 1x1 floor the planner docs promise rasters - while
    // the per-page distinct accounting stays within the floating budget.
    let mut spent_keys: std::collections::HashSet<(usize, u64, usize, u32, u32)> = std::collections::HashSet::new();
    let mut spent = 0f64;
    for pic in live {
        let key = key_of(pic);
        let t = planned[&key].size;
        let hash = planned[&key].hash;
        if t == (0, 0) {
            continue;
        }
        for page in &pic.pages {
            if spent_keys.insert((*page, hash, pic.len, t.0, t.1)) {
                spent += f64::from(t.0) * f64::from(t.1) * 4.0;
            }
        }
    }
    let mut remaining = (floating_budget as f64 - spent).max(0.0);
    // CR2-002: occurrences sharing one planned-map key are restored (or
    // not) together - the committed target applies to every occurrence,
    // so the aggregate cost over all their pages must fit before any of
    // them is restored. Index groups by key so grouping stays linear in
    // the number of restored placements.
    let mut groups: Vec<(PlannedKey, Vec<usize>)> = Vec::new();
    let mut group_index: std::collections::HashMap<PlannedKey, usize> = std::collections::HashMap::new();
    for &li in raster_placeholders {
        let key = key_of(live[li]);
        if let Some(&group) = group_index.get(&key) {
            groups[group].1.push(li);
        } else {
            group_index.insert(key, groups.len());
            groups.push((key, vec![li]));
        }
    }
    for (key, idxs) in &groups {
        let first = live[idxs[0]];
        let hash = planned[key].hash;
        for cand in [first.target, (1, 1)] {
            let mut cost = 0f64;
            let mut keys: Vec<(usize, u64, usize, u32, u32)> = Vec::new();
            for &li in idxs {
                let pic = live[li];
                for page in &pic.pages {
                    let key2 = (*page, hash, pic.len, cand.0, cand.1);
                    if !spent_keys.contains(&key2) && !keys.contains(&key2) {
                        keys.push(key2);
                        cost += f64::from(cand.0) * f64::from(cand.1) * 4.0;
                    }
                }
            }
            if cost <= remaining {
                remaining -= cost;
                spent_keys.extend(keys);
                planned.insert(*key, PlannedTarget { size: cand, hash, len: first.len });
                break;
            }
        }
    }
}

/// Pre-plans floating-picture raster targets against the document image budget
/// (GC-EMF-008 7, corrected in GC-EMF-008-R1 F011):
///
/// - Only placements that actually print count: a picture is costed on the
///   pages whose body band its anchor overlaps (the `draw_objects`
///   visibility test), never for pixels outside the print area. Content hashes
///   are computed lazily on the first printed page and reused across layouts
///   and placements backed by the same allocation (CR4-17).
/// - Cost is the PDF backend's own accounting: per page, each distinct
///   decoded image (content + target size) reserves `w*h*4` (RGB plus alpha;
///   the backend spends 3 bytes/px for opaque images, bounded by the same
///   4-byte gate). The same picture on several pages spends on each page;
///   identical placements on one page share one image. Re-rasterization is
///   separate: the decode cache keys by the same content+target, so shared
///   media at one target decodes once, at different targets apart.
/// - Cell pictures compete for the same budget (drawn first on every page
///   they touch, title rows included) at fixed thumbnail sizes the planner
///   cannot shrink: their worst-case per-page spend is reserved in full
///   and floating targets are planned against what remains (GC-EMF-009
///   8.2), so cell spend is never proportionally discounted away.
/// - When the remainder is exceeded every target shrinks by one proportional
///   factor so late pictures are not starved by early ones. The 64 px floor
///   applies only to metafiles that were at least 64 px a side to begin
///   with; rasters are never placeholdered for an artificial minimum - they
///   shrink to the budget (down to 1 px), and small/thin sources keep their
///   intrinsic size. Pictures the planner cannot size (unknown raster
///   garbage, or never visible) keep the sequential path / do not print.
pub(super) fn plan_print_targets(
    wb: &Workbook,
    layouts: &[SheetLayout],
    dpi: u32,
    budget: u64,
    warnings: &mut Vec<String>,
) -> std::collections::HashMap<PlannedKey, PlannedTarget> {
    let mut pics: Vec<PlannedPic> = Vec::new();
    let mut hashes: std::collections::HashMap<usize, u64> = std::collections::HashMap::new();
    let mut cell_reserve: u64 = 0;
    let mut page_no = 0usize;
    for lay in layouts {
        let Some(sh) = wb.sheet(lay.sheet) else { continue };
        let k = lay.k();
        let dpi_f = dpi.max(1) as f32;
        let mut sheet_pics: Vec<usize> = Vec::new();
        for (imi, im) in sh.images.iter().enumerate() {
            if im.data.is_empty() {
                continue;
            }
            // CR-036: no independent per-side clamps before the proportional
            // metafile cap - they distort the aspect and hide the cap from
            // the decoder's warning comparison. CR-039: each layout plans
            // its own occurrence at its own scale (no cross-layout reuse).
            let tw = (((im.anchor.width.max(0.0) * k / 72.0) * dpi_f).ceil().max(1.0)) as u32;
            let th = (((im.anchor.height.max(0.0) * k / 72.0) * dpi_f).ceil().max(1.0)) as u32;
            let metafile = gridcraft_vector::detect_format(&im.data).is_ok();
            let mut raster_cap = None;
            let target = if metafile {
                cap_target(tw, th)
            } else if let Some((sw, shh)) = raster_source_size(&im.data) {
                // CR2-001: cap to the PDF backend pixel limit before
                // budgeting/decoding; the cap note belongs to this occurrence
                // and is emitted only if it prints (CR4-21).
                let fit = aspect_fit(sw, shh, tw, th);
                let capped = cap_backend_pixels(fit.0, fit.1);
                if capped != fit {
                    raster_cap = Some((fit, capped));
                }
                capped
            } else {
                // CR4-19: a raster the decoder always refuses is not charged
                // against the floating budget; draw_objects still shows its
                // warned placeholder.
                continue;
            };
            if target.0 == 0 || target.1 == 0 {
                continue;
            }
            let idx = pics.len();
            pics.push(PlannedPic {
                sheet: lay.sheet,
                index: imi,
                target,
                metafile,
                hash: None,
                len: im.data.len(),
                data: std::sync::Arc::clone(&im.data),
                rect: anchor_rect(sh, &im.anchor),
                req: (tw, th),
                pages: Vec::new(),
                raster_cap,
            });
            sheet_pics.push(idx);
        }
        // Cell-picture reserve candidates for this layout (per layout scale).
        let by_start: std::collections::HashMap<CellRef, RangeRef> = sh.merges.iter().map(|m| (m.start, *m)).collect();
        let cell_cands: Vec<CellCandidate> = sh
            .cell_pictures
            .iter()
            .filter_map(|(cell, pic)| {
                let (pw, ph) = cell_picture_pixels(sh, *cell, pic, k, &by_start)?;
                Some(CellCandidate { cell: *cell, picture: std::sync::Arc::clone(pic), ptr: pic.data.as_ptr() as usize, pw, ph })
            })
            .collect();
        for (ri, ci) in &lay.pages {
            let page_idx = page_no;
            page_no += 1;
            let (Some(rband), Some(cband)) = (lay.row_bands.get(*ri).copied(), lay.col_bands.get(*ci).copied()) else {
                continue;
            };
            let (sx0, sy0) = (sh.col_left(cband.0), sh.row_top(rband.0));
            let (sx1, sy1) = (sh.col_left(cband.1.saturating_add(1)), sh.row_top(rband.1.saturating_add(1)));
            for &idx in &sheet_pics {
                let r = pics[idx].rect;
                if r.2 > 0.0 && r.3 > 0.0 && r.0 < sx1 && r.0 + r.2 > sx0 && r.1 < sy1 && r.1 + r.3 > sy0 {
                    let pic = &mut pics[idx];
                    if pic.hash.is_none() {
                        let ptr = std::sync::Arc::as_ptr(&pic.data) as usize;
                        pic.hash = Some(cached_content_hash(&pic.data, ptr, &mut hashes));
                    }
                    pic.pages.push(page_idx);
                }
            }
            if !cell_cands.is_empty() {
                cell_reserve = cell_reserve.saturating_add(cell_reserve_for_page(
                    lay.title_rows,
                    lay.title_cols,
                    rband,
                    cband,
                    &by_start,
                    &cell_cands,
                    &mut hashes,
                ));
            }
        }
    }
    let live: Vec<&PlannedPic> = pics.iter().filter(|p| !p.pages.is_empty()).collect();
    let key_of = |p: &PlannedPic| (p.sheet, p.index, p.req.0, p.req.1);
    let mut planned: std::collections::HashMap<(usize, usize, u32, u32), PlannedTarget> = live
        .iter()
        .map(|p| {
            let hash = p.hash.unwrap_or_else(|| content_hash(&p.data));
            (key_of(p), PlannedTarget { size: p.target, hash, len: p.len })
        })
        .collect();
    // CR-036/CR4-21: cap results are reported once per printed placement, against the true
    // requested size; an uncapped occurrence of the same placement never borrows another
    // layout's capped note.
    emit_cap_warnings(&live, warnings);
    // Per-page distinct cost, the backend's accounting.
    let mut per_page: std::collections::HashMap<usize, std::collections::HashSet<(u64, usize, u32, u32)>> = std::collections::HashMap::new();
    let mut total = 0f64;
    for pic in &live {
        let hash = planned[&key_of(pic)].hash;
        for page in &pic.pages {
            if per_page.entry(*page).or_default().insert((hash, pic.len, pic.target.0, pic.target.1)) {
                total += f64::from(pic.target.0) * f64::from(pic.target.1) * 4.0;
            }
        }
    }
    // Cell pictures are decoded outside this planner (fixed 150-dpi
    // thumbnails, drawn first on each page) and their size does not shrink
    // with the floating targets, so their reserved spend comes off the
    // budget first (GC-EMF-009 8.2) and floating pictures are planned
    // against the remainder. When the reserve alone spends the budget the
    // remainder is zero and every floating target is a placeholder.
    let floating_budget = budget.saturating_sub(cell_reserve);
    if total <= floating_budget as f64 || total == 0.0 {
        return planned;
    }
    let factor = (floating_budget as f64 / total).sqrt();
    let mut raster_placeholders: Vec<usize> = Vec::new();
    for (li, pic) in live.iter().enumerate() {
        let key = key_of(pic);
        let hash = planned[&key].hash;
        let (nw, nh) = ((f64::from(pic.target.0) * factor).floor() as u32, (f64::from(pic.target.1) * factor).floor() as u32);
        // The 64 px floor is a metafile-only usefulness bound, and only for
        // pictures that were at least that large per side originally.
        // Rasters shrink to 1 px rather than becoming placeholders.
        let (min_w, min_h) = if pic.metafile { (if pic.target.0 >= 64 { 64 } else { 1 }, if pic.target.1 >= 64 { 64 } else { 1 }) } else { (1, 1) };
        if nw < min_w || nh < min_h {
            planned.insert(key, PlannedTarget { size: (0, 0), hash, len: pic.len });
            if !pic.metafile {
                raster_placeholders.push(li);
            }
        } else {
            planned.insert(key, PlannedTarget { size: (nw.max(1), nh.max(1)), hash, len: pic.len });
        }
    }
    restore_raster_placeholders(&live, &mut planned, &raster_placeholders, floating_budget);
    let reduced = live.iter().filter(|p| planned[&key_of(p)].size != (0, 0) && planned[&key_of(p)].size != p.target).count();
    let placeholders = live.iter().filter(|p| planned[&key_of(p)].size == (0, 0)).count();
    warnings.push(format!(
        "PDF image budget: {reduced} floating picture(s) rasterized at reduced resolution (?{factor:.2}) to fit the document image budget{}",
        if placeholders > 0 { format!("; {placeholders} below minimum useful resolution and printed as placeholders") } else { String::new() }
    ));
    planned
}

/// Rasterizes one metafile for print from its original bytes at the target pixel
/// size (placed physical size × print DPI, capped by the rasterizer's absolute
/// limits with a warning when capped). Text-bearing metafiles go through the
/// resolver with the same layout machinery as the screen; without one they warn
/// and return `None` (the caller draws the placeholder, so the object is never
/// silently absent from the page). Degraded text and capped resolution each warn
/// once per picture per render (the decode is memoized by `PicCache`).
fn decode_metafile_print(data: &[u8], tw: u32, th: u32, room: u64, meta: &mut PrintMeta<'_>) -> (Option<Decoded>, bool) {
    let limits = gridcraft_vector::RenderLimits::DEFAULT;
    let parsed = match gridcraft_vector::parse(data, &limits) {
        Ok(p) => p,
        Err(e) => {
            meta.warnings.push(format!("floating picture ({} bytes): {e} - printed as a placeholder", data.len()));
            return (None, false);
        }
    };
    let uses_fonts = parsed.has_text();
    (decode_parsed_metafile_print(&parsed, data, tw, th, room, meta), uses_fonts)
}

fn decode_parsed_metafile_print(
    parsed: &gridcraft_vector::ParsedMetafile,
    data: &[u8],
    tw: u32,
    th: u32,
    room: u64,
    meta: &mut PrintMeta<'_>,
) -> Option<Decoded> {
    let warnings = &mut *meta.warnings;
    let limits = gridcraft_vector::RenderLimits::DEFAULT;
    // Cap to the rasterizer's absolute limits (side and area), proportionally.
    let (req_w, req_h) = (tw, th);
    let (mut tw, mut th) = cap_target(tw, th);
    if (tw, th) != (req_w, req_h) {
        warnings.push(format!("floating picture ({} bytes): print raster capped at {tw}x{th} (requested {req_w}x{req_h})", data.len()));
    }
    if !fits(room, tw, th) {
        // The document's image budget is nearly spent (reachable at very high DPI
        // with many pictures): shrink the raster proportionally to what remains
        // instead of dropping the picture, and say so. Below a usable size the
        // picture becomes a placeholder (still warned, never silent).
        let want = u64::from(tw) * u64::from(th) * 4;
        let scale = ((room as f64) / (want as f64)).sqrt();
        let (nw, nh) = ((f64::from(tw) * scale).floor() as u32, (f64::from(th) * scale).floor() as u32);
        // Same floor as the planner: 64 px only for sides that started at
        // least that large; thin targets shrink to 1 px rather than vanish.
        let (min_w, min_h) = (if tw >= 64 { 64 } else { 1 }, if th >= 64 { 64 } else { 1 });
        if nw < min_w || nh < min_h {
            warnings.push(format!(
                "floating picture ({} bytes): print raster {tw}x{th} exceeds the remaining PDF image budget - printed as a placeholder",
                data.len()
            ));
            return None;
        }
        warnings.push(format!(
            "floating picture ({} bytes): print raster reduced {tw}x{th} -> {nw}x{nh} to fit the remaining PDF image budget",
            data.len()
        ));
        tw = nw;
        th = nh;
    }
    let size = gridcraft_vector::RasterSize::new(tw, th).ok()?;
    let raster = if parsed.has_text() {
        let Some(resolver) = meta.resolver else {
            warnings.push(format!("floating picture ({} bytes): text metafile printed as a placeholder (no font resolver in this host)", data.len()));
            return None;
        };
        match gridcraft_vector::rasterize_with_fonts_detailed(parsed, size, &limits, resolver, &gridcraft_vector::TextLimits::default()) {
            Ok((raster, diag)) => {
                if diag.has_loss() {
                    warnings.push(format!(
                        "floating picture ({} bytes): text degraded ({} missing glyphs, {} skipped outlines, {} substituted runs, {} fallback faces)",
                        data.len(),
                        diag.missing_glyphs,
                        diag.skipped_glyphs,
                        diag.substituted_runs,
                        diag.fallback_faces
                    ));
                }
                raster
            }
            Err(e) => {
                warnings.push(format!("floating picture ({} bytes): {e} - printed as a placeholder", data.len()));
                return None;
            }
        }
    } else {
        match gridcraft_vector::rasterize(parsed, size, &limits) {
            Ok(raster) => raster,
            Err(e) => {
                warnings.push(format!("floating picture ({} bytes): {e} - printed as a placeholder", data.len()));
                return None;
            }
        }
    };
    let (w, h) = (raster.size().width(), raster.size().height());
    Some((raster.rgba().to_vec(), w, h))
}

/// Draws charts, pictures, shapes and sparklines overlapping the body block of a page.
/// `pics` memoizes decoded pictures for the whole render (one page at a time draws each
/// picture again, but the decode happens once).
pub(super) fn draw_objects(pg: &mut Page, wb: &Workbook, si: usize, sh: &Sheet, b: &Block, pics: &mut PicCache, meta: &mut PrintMeta<'_>) {
    let block = b.range();
    let (sx0, sy0) = (sh.col_left(block.start.col), sh.row_top(block.start.row));
    let (sx1, sy1) = (sh.col_left(block.end.col.saturating_add(1)), sh.row_top(block.end.row.saturating_add(1)));
    let (bx, by) = (b.xs.first().copied().unwrap_or(0.0), b.ys.first().copied().unwrap_or(0.0));
    let (bw, bh) = (b.xs.last().copied().unwrap_or(bx) - bx, b.ys.last().copied().unwrap_or(by) - by);
    let visible = |r: (f64, f64, f64, f64)| r.2 > 0.0 && r.3 > 0.0 && r.0 < sx1 && r.0 + r.2 > sx0 && r.1 < sy1 && r.1 + r.3 > sy0;
    let place = |r: (f64, f64, f64, f64)| {
        (b.text_x(bx + ((r.0 - sx0) as f32) * b.k, r.2 as f32 * b.k), by + ((r.1 - sy0) as f32) * b.k, r.2 as f32 * b.k, r.3 as f32 * b.k)
    };
    pg.save();
    pg.clip_rect(b.text_x(bx, bw), by, bw, bh);
    draw_sparklines(pg, wb, si, sh, b, block);
    let font_generation = meta.resolver.map(|r| r.generation()).unwrap_or(0);
    for (imi, im) in sh.images.iter().enumerate() {
        let r = anchor_rect(sh, &im.anchor);
        if !visible(r) {
            continue;
        }
        let (x, y, w, h) = place(r);
        // Target raster size from the placed physical size at the print DPI
        // (never the screen zoom): about 150 dpi by default. The budget planner
        // may have pre-scaled it (or marked it placeholder-only as (0, 0)).
        let dpi = meta.dpi.max(1) as f32;
        // CR-036: no independent 4000px side clamps here either — the
        // proportional cap in the planner/decoder owns limiting, so the
        // requested size the decoder warns about stays truthful.
        let mw = (((w / 72.0) * dpi).ceil().max(1.0)) as u32;
        let mh = (((h / 72.0) * dpi).ceil().max(1.0)) as u32;
        // CR-039: the planned target is keyed by this layout's own
        // requested size, computed identically in the planner.
        let planned = meta.targets.get(&(si, imi, mw, mh));
        let (mw, mh) = match planned {
            Some(p) if p.size == (0, 0) => {
                // CR-041: draw the placeholder on every page, warn once.
                if meta.placeholder_warned.insert((si, imi)) {
                    meta.warnings.push(format!(
                        "floating picture ({} bytes): below minimum useful print resolution within the PDF image budget — printed as a placeholder",
                        im.data.len()
                    ));
                }
                pg.fill_rect(x, y, w, h, [0xDE, 0xDE, 0xDE]);
                continue;
            }
            Some(p) => p.size,
            None => (mw, mh),
        };
        // CR-042/CR4-17: reuse the planner's content key when planned; an unplanned picture
        // (e.g. a decoder-refused raster) hashes once per allocation in the render cache.
        let (hash, len) = match planned {
            Some(p) => (p.hash, p.len),
            None => (pics.fallback_content_hash(&im.data), im.data.len()),
        };
        let room = pg.image_room();
        if gridcraft_vector::detect_format(&im.data).is_ok() {
            // EMF/WMF re-rasterize from the original bytes at print resolution;
            // the screen texture is never the print source. A picture that
            // cannot be printed still shows as a placeholder (and warned once).
            let decoded = pics.get_floating(PicKey::Floating(hash, len, mw, mh), &im.data, font_generation, || {
                decode_metafile_print(&im.data, mw, mh, room, &mut *meta)
            });
            match decoded {
                Some(decoded) => {
                    let (px, pw, ph) = &*decoded;
                    pg.image_rgba(Rect::new(x, y, w, h), px, [*pw, *ph]);
                }
                None => pg.fill_rect(x, y, w, h, [0xDE, 0xDE, 0xDE]),
            }
            continue;
        }
        let planned_target = planned.is_some();
        match pics.get_floating(PicKey::Floating(hash, len, mw, mh), &im.data, font_generation, || {
            let image = if planned_target { decode_image_at(&im.data, mw, mh, room) } else { decode_image(&im.data, mw, mh, room) };
            (image, false)
        }) {
            Some(decoded) => {
                let (px, pw, ph) = &*decoded;
                pg.image_rgba(Rect::new(x, y, w, h), px, [*pw, *ph]);
            }
            None => {
                // CR-040/CR2-001: never vanish silently — a declared metafile
                // whose content no longer sniffs as one, an oversized raster
                // the decoder refuses, or a budget-room refusal all draw the
                // placeholder and warn once per placement.
                pg.fill_rect(x, y, w, h, [0xDE, 0xDE, 0xDE]);
                if meta.placeholder_warned.insert((si, imi)) {
                    if im.mime == "image/x-emf" || im.mime == "image/x-wmf" {
                        meta.warnings.push(format!(
                            "floating picture ({} bytes): declared metafile content is not a readable EMF/WMF — printed as a placeholder",
                            im.data.len()
                        ));
                    } else {
                        meta.warnings.push(format!(
                            "floating picture ({} bytes): picture could not be decoded within resource limits — printed as a placeholder",
                            im.data.len()
                        ));
                    }
                }
            }
        }
    }
    for shp in &sh.shapes {
        let r = anchor_rect(sh, &shp.anchor);
        if !visible(r) {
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
