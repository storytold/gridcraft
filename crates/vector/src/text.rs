//! Text layout foundation (GC-EMF-004B): a toolkit-free `FontResolver` contract plus shaping
//! and positioning of one metafile text run into glyph outlines in text space.
//!
//! Deliberately not wired into [`crate::rasterize`] yet: the production UI still shows the
//! placeholder for text pictures (004C/004D do the integration). The layout algorithm follows
//! WordCraft's `layout_metafile_text` / `draw_vector_text`
//! (`crates/layout/src/missing.rs`, `crates/render/src/media.rs` at WordCraft `300672c`,
//! MIT OR Apache-2.0; see ATTRIBUTION.md) adapted to this crate's types and limits.
//! Shaping (`craft_font_catalog::shape_run`) and outlines/metrics
//! (`craft_font_catalog::FontOutline`) come from the shared catalog at the same pinned
//! craft-libs revision; no font discovery lives here.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_font_catalog::{FontOutline, shape_run};
use kurbo::{Affine, BezPath};

/// Stable identity of a resolved face, assigned by the resolver (catalog path/index/variations
/// hashed by the implementation, or a plain counter in tests). Opaque on purpose: no OS paths
/// or handles cross this API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FaceId(pub u64);

/// What a run asks the resolver for. `weight` follows LOGFONT (0 = default, 100..=900);
/// `charset` is a hint for choosing among same-family faces, never a decode parameter
/// (the parser has already produced Unicode).
#[derive(Clone, Debug, PartialEq)]
pub struct FontRequest<'a> {
    pub family: &'a str,
    pub weight: u16,
    pub italic: bool,
    pub charset: u8,
}

/// One resolved face: whole-file bytes shared by every face of a collection, the face index,
/// variation settings, and metrics taken from the actual font (never copied guesses).
#[derive(Clone, Debug)]
pub struct ResolvedFace {
    pub id: FaceId,
    pub data: Arc<[u8]>,
    pub index: u32,
    /// Variable-font axis settings as (OpenType tag packed big-endian, user units).
    pub variations: Arc<[(u32, f32)]>,
    pub upem: f64,
    /// Ascent above the baseline, font units (positive).
    pub ascent: f64,
    /// Descent below the baseline, font units (positive magnitude).
    pub descent: f64,
    /// OS/2 xAvgCharWidth in font units, when the face states one.
    pub avg_char_width: Option<f64>,
    pub weight: f32,
    pub italic: bool,
    /// (offset, thickness) in font units, y-up from the baseline, from the `post` table.
    pub underline: Option<(f64, f64)>,
    /// (offset, thickness) in font units, y-up from the baseline, from OS/2 strikeout.
    pub strikeout: Option<(f64, f64)>,
    /// The resolver did not give an exact family/style match: this is a substitute face.
    /// Set by resolver implementations after `from_bytes` (which leaves it false).
    pub substituted: bool,
}

impl ResolvedFace {
    /// Parses `data` at `index` and reads the metrics from it. Fails when the bytes are not a
    /// usable SFNT face, so a resolver never hands layout a face it cannot outline.
    ///
    /// `weight`/`italic` are the resolver's knowledge of the face (catalog FaceInfo or a test
    /// constant); the metrics above always come from the font itself.
    pub fn from_bytes(id: FaceId, data: Arc<[u8]>, index: u32, variations: Arc<[(u32, f32)]>, weight: f32, italic: bool) -> Result<Self, TextError> {
        let tagged: Vec<([u8; 4], f32)> = variations.iter().map(|(tag, value)| (tag.to_be_bytes(), *value)).collect();
        let outline = FontOutline::from_bytes(&data, index, &tagged).map_err(|_| TextError::InvalidFont)?;
        let metrics = outline.metrics();
        let upem = f64::from(metrics.units_per_em);
        if upem <= 0.0 || !upem.is_finite() {
            return Err(TextError::InvalidFont);
        }
        let avg_char_width = metrics.average_width.map(f64::from).filter(|w| *w > 0.0);
        Ok(Self {
            id,
            data,
            index,
            variations,
            upem,
            ascent: f64::from(metrics.ascent).max(0.0),
            descent: (-f64::from(metrics.descent)).max(0.0),
            avg_char_width,
            weight,
            italic,
            underline: metrics.underline.map(|d| (f64::from(d.offset), f64::from(d.thickness))),
            strikeout: metrics.strikeout.map(|d| (f64::from(d.offset), f64::from(d.thickness))),
            substituted: false,
        })
    }
}

/// Toolkit-free font resolution. Implementations: a `craft-font-catalog` adapter in the UI
/// layer (native), a bytes-only resolver for WASM and tests. `generation` changes whenever
/// the available faces change, so a caller can invalidate text-bearing cache entries.
pub trait FontResolver: Send + Sync {
    fn resolve(&self, request: &FontRequest) -> Option<ResolvedFace>;
    /// A face containing `ch`, for cluster fallback when the primary face lacks it.
    /// `exclude` lists the primary face and every fallback candidate already tried
    /// for this grapheme, so the caller can walk alternatives (GC-EMF-004E §3): the
    /// first candidate containing the base character may still lack a combining
    /// mark, while a later one covers the whole grapheme. Implementations must not
    /// return a face whose id is in `exclude` (glyph-checking `ch` stays their job).
    fn fallback_for(&self, _ch: char, _exclude: &[FaceId]) -> Option<ResolvedFace> {
        None
    }
    fn generation(&self) -> u64 {
        0
    }
    /// An immutable view of this resolver's current resolution behaviour for one export or
    /// document render. Implementations whose catalogue/readiness can move while rendering
    /// return a snapshot that keeps using the state captured here for its whole lifetime;
    /// static/immutable resolvers may return `None` and be used directly.
    fn export_snapshot(&self) -> Option<Arc<dyn FontResolver>> {
        None
    }
}

/// Resource limits for one layout (004B §9). The per-picture totals are enforced by the
/// caller summing over runs; the absolute `RenderLimits` of 003B are untouched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextLimits {
    pub max_chars_per_run: usize,
    pub max_chars_total: usize,
    pub max_glyphs: usize,
    pub max_fallback_faces: usize,
    pub max_font_bytes: usize,
    /// Total glyph-outline elements placed across one picture (004C §11): the memory of
    /// expanded text geometry scales with placements × outline complexity, not with the
    /// character count, so this bounds what a rasterization actually builds.
    pub max_total_outline_elements: usize,
    /// Cumulative distinct font-file bytes held for one picture (shared collection buffers
    /// count once, by allocation identity). 004D-R1 §F004.
    pub max_total_font_bytes: usize,
    /// Distinct faces used across one picture.
    pub max_faces: usize,
    /// Resolver calls (resolve + fallback lookups, cached repeats excluded) per picture.
    pub max_resolver_calls: usize,
    /// Fallback attempts (distinct missing-cluster fallback queries) per picture.
    pub max_fallback_attempts: usize,
    /// Shaping runs per picture (one per shaped segment).
    pub max_shaping_runs: usize,
}

impl Default for TextLimits {
    fn default() -> Self {
        Self {
            // The parser already caps one record at 16_384 characters; keep the same bound here.
            max_chars_per_run: 16_384,
            // A picture of dense labels stays far below this; shaping cost grows linearly
            // with run length (measured in 004B notes), so the cap is a backstop, not a target.
            max_chars_total: 262_144,
            max_glyphs: 1_000_000,
            max_fallback_faces: 8,
            max_font_bytes: 32 << 20,
            max_total_outline_elements: 2_000_000,
            max_total_font_bytes: 64 << 20,
            max_faces: 64,
            max_resolver_calls: 4096,
            max_fallback_attempts: 4096,
            max_shaping_runs: 4096,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextHAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextVAlign {
    Top,
    Baseline,
    Bottom,
}

/// One metafile text run in neutral terms (converted from `craft_metafile::Text` by the
/// future rasterizer wiring; the parser's transform already folds mapping + escapement,
/// and its origin is the reference point before alignment).
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub text: String,
    /// Advance per character in text units (the record's dx array, merged per character by
    /// the parser). Empty means the font's own advances apply. A length other than the
    /// character count is ignored, as an absent array.
    pub dx: Vec<f32>,
    pub family: String,
    /// LOGFONT height: negative = em height, positive = cell height (ascent+descent), 0 = default.
    pub height: f32,
    /// LOGFONT width: 0 = the face's own proportions.
    pub width: f32,
    pub weight: u16,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
    pub charset: u8,
    pub color: [u8; 4],
    /// Character-cell background colour (opaque background mode); `None` is transparent.
    pub background: Option<[u8; 4]>,
    pub h_align: TextHAlign,
    pub v_align: TextVAlign,
    /// Text space → picture space `[a,b,c,d,e,f]` (kurbo order), parser-provided.
    pub transform: [f64; 6],
    /// ETO_CLIPPED rectangle `[x0,y0,x1,y1]` in picture units.
    pub clip: Option<[f32; 4]>,
}

/// One glyph placed in text space. `outline` is in font design units (y up), unscaled;
/// `transform` maps design units to text space (y down): place, then scale by (k·stretch, −k)
/// with k = em/upem. The run transform applies after that in the renderer (004C).
#[derive(Clone, Debug)]
pub struct PlacedGlyph {
    pub face: FaceId,
    pub glyph_id: u32,
    /// Character index in the run this glyph's cluster starts at.
    pub cluster: usize,
    /// Baseline point of the glyph in text space (after alignment).
    pub origin: (f64, f64),
    pub transform: Affine,
    pub outline: BezPath,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecorationKind {
    Underline,
    Strikeout,
}

/// A decoration strip in text space: y grows down, so `y0 < y1` is a normal rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decoration {
    pub kind: DecorationKind,
    pub rect: [f64; 4],
}

/// The laid-out run: glyphs in logical order, text-space geometry, ready for the rasterizer.
#[derive(Clone, Debug)]
pub struct TextLayout {
    /// Em size in text units (see [`layout_text`] for how LOGFONT height becomes this).
    pub em: f64,
    /// Baseline's y in text space before alignment offset is applied to origins; glyph
    /// origins already include it.
    pub baseline: f64,
    pub glyphs: Vec<PlacedGlyph>,
    /// Character-cell rectangle `[x0,y0,x1,y1]` in text space when `background` is set.
    pub background_rect: Option<[f64; 4]>,
    pub decorations: Vec<Decoration>,
    /// Text width used for alignment, in text units (explicit dx total when dx is valid).
    pub width: f64,
    /// Glyphs whose outlines could not be read (malformed/too complex) and were left out.
    pub skipped_glyphs: usize,
    /// Distinct fallback faces used for missing glyphs.
    pub fallback_faces: usize,
    /// True when the run carried an explicit dx array that could not be used (length
    /// mismatch or non-finite values) and shaped advances were used instead. The
    /// rasterizer treats this as an error rather than silently moving text (004C §10).
    pub dx_ignored: bool,
    /// Glyphs placed as glyph 0 (.notdef) for printable characters no available face has.
    /// They are drawn as .notdef boxes and counted here — never silently dropped or spaced.
    pub missing_glyphs: usize,
    /// The primary face was a substitute for the requested family/style.
    pub substituted: bool,
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum TextError {
    #[error("no font resolves family {0:?}")]
    NoFont(String),
    #[error("invalid font data")]
    InvalidFont,
    #[error("font data exceeds the size limit")]
    FontTooLarge,
    #[error("text run exceeds the character limit")]
    TooManyChars,
    #[error("text run exceeds the glyph limit")]
    TooManyGlyphs,
    #[error("text {reason} {count} exceeds the limit {limit}")]
    Budget { reason: &'static str, count: usize, limit: usize },
    #[error("text transform is not finite")]
    InvalidTransform,
    #[error("shaping failed")]
    Shaping,
}

/// Cumulative text budgets across all runs of one picture (004D-R1 §F004/F005).
/// `layout_text` creates a fresh one; the rasterizer threads one budget through every
/// run so later runs see what earlier runs spent. Collection font buffers shared by
/// several faces count once, by allocation identity (`Arc` pointer): the map keeps
/// each counted allocation alive for as long as it counts, so its address cannot be
/// reused by a later face while it is still accounted (CR-017). Admission is atomic:
/// a rejected face changes no budget state, so a retry cannot sneak it in (CR-004).
#[derive(Debug, Default)]
pub struct TextBudget {
    elements_used: usize,
    glyphs_used: usize,
    font_bytes_by_alloc: std::collections::HashMap<usize, std::sync::Arc<[u8]>>,
    faces: std::collections::HashSet<FaceId>,
    resolver_calls: usize,
    fallback_attempts: usize,
    shaping_runs: usize,
    shaped_scalars: usize,
    /// Grapheme examinations during fallback segment-boundary search
    /// (CR-005 R1), counted separately from shaped scalars: with
    /// precomputed boundaries this stays linear in the missing count.
    segment_visits: usize,
}

impl TextBudget {
    pub fn new() -> Self {
        Self {
            elements_used: 0,
            glyphs_used: 0,
            font_bytes_by_alloc: HashMap::new(),
            faces: std::collections::HashSet::new(),
            resolver_calls: 0,
            fallback_attempts: 0,
            shaping_runs: 0,
            shaped_scalars: 0,
            segment_visits: 0,
        }
    }

    fn spend_resolver_call(&mut self, limits: &TextLimits) -> Result<(), TextError> {
        self.resolver_calls += 1;
        if self.resolver_calls > limits.max_resolver_calls {
            return Err(TextError::Budget { reason: "resolver calls", count: self.resolver_calls, limit: limits.max_resolver_calls });
        }
        Ok(())
    }

    fn spend_fallback_attempt(&mut self, limits: &TextLimits) -> Result<(), TextError> {
        self.fallback_attempts += 1;
        if self.fallback_attempts > limits.max_fallback_attempts {
            return Err(TextError::Budget { reason: "fallback attempts", count: self.fallback_attempts, limit: limits.max_fallback_attempts });
        }
        Ok(())
    }

    fn spend_shaping_run(&mut self, limits: &TextLimits) -> Result<(), TextError> {
        self.shaping_runs += 1;
        if self.shaping_runs > limits.max_shaping_runs {
            return Err(TextError::Budget { reason: "shaping runs", count: self.shaping_runs, limit: limits.max_shaping_runs });
        }
        Ok(())
    }

    fn admit_face(&mut self, face: &ResolvedFace, limits: &TextLimits) -> Result<(), TextError> {
        if face.data.len() > limits.max_font_bytes {
            return Err(TextError::FontTooLarge);
        }
        if self.faces.contains(&face.id) {
            return Ok(());
        }
        // Atomic admission (CR-004): validate every applicable limit before
        // committing any state, so a rejected face is not recorded and a
        // retry with this shared budget fails the same way.
        if self.faces.len() + 1 > limits.max_faces {
            return Err(TextError::Budget { reason: "faces", count: self.faces.len() + 1, limit: limits.max_faces });
        }
        let alloc = face.data.as_ptr() as usize;
        if !self.font_bytes_by_alloc.contains_key(&alloc) {
            let total: usize = self.font_bytes_by_alloc.values().map(|a| a.len()).sum::<usize>() + face.data.len();
            if total > limits.max_total_font_bytes {
                return Err(TextError::Budget { reason: "font bytes", count: total, limit: limits.max_total_font_bytes });
            }
            // Retain the allocation itself (CR-017): while it is counted
            // here its address stays live and cannot be recycled into a
            // different face's buffer.
            self.font_bytes_by_alloc.insert(alloc, std::sync::Arc::clone(&face.data));
        }
        self.faces.insert(face.id);
        Ok(())
    }

    /// Charges the number of Unicode scalars handed to the shaper. Runs are
    /// already counted per call; this bounds the *volume* of text submitted
    /// across retries (CR-005), at eight times the picture character cap so
    /// ordinary grouped shaping (primary + first-grapheme + segment) fits
    /// while quadratic retry patterns stop early and diagnostically.
    fn spend_shaping_scalars(&mut self, n: usize, limits: &TextLimits) -> Result<(), TextError> {
        self.shaped_scalars = self.shaped_scalars.checked_add(n).ok_or(TextError::Budget {
            reason: "shaped scalars",
            count: usize::MAX,
            limit: limits.max_chars_total.saturating_mul(8),
        })?;
        let limit = limits.max_chars_total.saturating_mul(8);
        if self.shaped_scalars > limit {
            return Err(TextError::Budget { reason: "shaped scalars", count: self.shaped_scalars, limit });
        }
        Ok(())
    }

    /// Unicode scalars submitted to the shaper so far (CR-005 evidence).
    pub fn shaped_scalars(&self) -> usize {
        self.shaped_scalars
    }

    /// Grapheme examinations during fallback segment search so far
    /// (CR-005 R1 evidence; linear in the missing count by construction).
    pub fn segment_visits(&self) -> usize {
        self.segment_visits
    }

    fn spend_elements(&mut self, n: usize, limits: &TextLimits) -> Result<(), TextError> {
        self.elements_used = self.elements_used.checked_add(n).ok_or(TextError::Budget {
            reason: "outline elements",
            count: usize::MAX,
            limit: limits.max_total_outline_elements,
        })?;
        if self.elements_used > limits.max_total_outline_elements {
            return Err(TextError::Budget { reason: "outline elements", count: self.elements_used, limit: limits.max_total_outline_elements });
        }
        Ok(())
    }

    fn spend_glyph(&mut self, limits: &TextLimits) -> Result<(), TextError> {
        self.glyphs_used += 1;
        if self.glyphs_used > limits.max_glyphs {
            return Err(TextError::Budget { reason: "glyph placements", count: self.glyphs_used, limit: limits.max_glyphs });
        }
        Ok(())
    }
}

/// The em size in text units for a LOGFONT height against a face's metrics: negative height
/// is the em height, positive is the cell height (ascent + descent), 0 is the default 16.
fn em_size(height: f32, face: &ResolvedFace) -> f64 {
    let height = f64::from(height);
    if height == 0.0 {
        return 16.0;
    }
    if height < 0.0 {
        return -height;
    }
    let cell = face.ascent + face.descent;
    if cell.is_finite() && cell > 0.0 { height * face.upem / cell } else { height }
}

#[derive(Clone)]
struct ShapedGlyph {
    face_id: FaceId,
    glyph_id: u32,
    cluster_byte: usize,
    x_advance: f64,
    x_offset: f64,
    y_offset: f64,
}

fn shape_face(face: &ResolvedFace, text: &str, source_start: usize) -> Result<Vec<ShapedGlyph>, TextError> {
    let font = harfrust::FontRef::from_index(&face.data, face.index).map_err(|_| TextError::InvalidFont)?;
    let data = harfrust::ShaperData::new(&font);
    // CR-018: shape with the face's selected variation instance, the same
    // settings FaceOutlines applies to the outlines; faces without
    // variations keep the default-instance path.
    let instance = (!face.variations.is_empty()).then(|| {
        let tagged: Vec<(harfrust::Tag, f32)> =
            face.variations.iter().map(|(tag, value)| (harfrust::Tag::from_be_bytes(tag.to_be_bytes()), *value)).collect();
        harfrust::ShaperInstance::from_variations(&font, tagged)
    });
    let shaper = data.shaper(&font).instance(instance.as_ref()).build();
    let input = craft_font_catalog::RunInput {
        text,
        source_start,
        pre_context: "",
        post_context: "",
        direction: harfrust::Direction::LeftToRight,
        language: None,
        features: &[],
        character_clusters: false,
        uppercase: false,
    };
    let glyphs =
        shape_run(&shaper, &input, |c| c, |s, d, script, lang, features| std::sync::Arc::new(harfrust::ShapePlan::new(s, d, script, lang, features)))
            .map_err(|_| TextError::Shaping)?;
    Ok(glyphs
        .into_iter()
        .map(|g| ShapedGlyph {
            face_id: face.id,
            glyph_id: g.glyph_id,
            cluster_byte: g.cluster as usize,
            x_advance: f64::from(g.x_advance),
            x_offset: f64::from(g.x_offset),
            y_offset: f64::from(g.y_offset),
        })
        .collect())
}

/// Outlines for one face, created once per layout call.
struct FaceOutlines<'a> {
    face: &'a ResolvedFace,
    outline: FontOutline<'a>,
}

impl<'a> FaceOutlines<'a> {
    fn new(face: &'a ResolvedFace) -> Result<Self, TextError> {
        let tagged: Vec<([u8; 4], f32)> = face.variations.iter().map(|(tag, value)| (tag.to_be_bytes(), *value)).collect();
        let outline = FontOutline::from_bytes(&face.data, face.index, &tagged).map_err(|_| TextError::InvalidFont)?;
        Ok(Self { face, outline })
    }
}

/// Lays out one run: resolves the face, shapes it (with per-character fallback for glyphs the
/// primary face lacks), positions glyphs honoring explicit `dx` when its length matches the
/// character count, applies alignment, and prepares outlines, background cell and decorations.
/// Everything is in text space (y down, origin at the reference point, transform applied by
/// the caller afterwards); the parser's transform is validated but not re-applied here.
struct MissingInput<'a> {
    text: &'a str,
}

/// Whether a text segment contains a character that needs a real glyph (not whitespace,
/// control, joiners or variation selectors — the same drawable set the catalog uses).
fn segment_drawable(segment: &str) -> bool {
    segment.chars().any(|c| {
        !(c.is_control()
            || c.is_whitespace()
            || matches!(c, '\u{200C}' | '\u{200D}' | '\u{2028}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}'))
    })
}

/// Shaped cluster ranges `(start, end, any_gid0)` in order. A ligature glyph's cluster
/// spans several graphemes, and a combining sequence may shape to one cluster — coverage
/// must be by overlap, never by cluster-start equality (004D-R1 §F002).
fn cluster_ranges(glyphs: &[ShapedGlyph], text_len: usize) -> Vec<(usize, usize, bool)> {
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < glyphs.len() {
        let byte = glyphs[i].cluster_byte;
        let mut any_zero = false;
        let mut j = i;
        while j < glyphs.len() && glyphs[j].cluster_byte == byte {
            any_zero |= glyphs[j].glyph_id == 0;
            j += 1;
        }
        let end = glyphs.get(j).map(|g| g.cluster_byte).unwrap_or(text_len);
        ranges.push((byte, end, any_zero));
        i = j;
    }
    ranges
}

/// Whether the grapheme `[gs, ge)` is drawn by nonzero glyphs: some shaped cluster must
/// overlap it, and no overlapping cluster may contain a gid-0 glyph.
fn grapheme_covered(text: &str, gs: usize, ge: usize, ranges: &[(usize, usize, bool)]) -> bool {
    if !segment_drawable(&text[gs..ge]) {
        return true;
    }
    let first = ranges.partition_point(|r| r.1 <= gs);
    let mut any = false;
    let mut k = first;
    while k < ranges.len() && ranges[k].0 < ge {
        any = true;
        if ranges[k].2 {
            return false;
        }
        k += 1;
    }
    any
}

/// Whether every grapheme in `text[lo..hi]` that needs a glyph is covered among `glyphs`
/// (cluster bytes absolute in `text`). Used to accept a fallback reshaping of a segment.
fn segment_covered(text: &str, lo: usize, hi: usize, glyphs: &[ShapedGlyph]) -> bool {
    use unicode_segmentation::UnicodeSegmentation as _;
    let ranges = cluster_ranges(glyphs, text.len());
    let segment = &text[lo..hi];
    segment.grapheme_indices(true).all(|(i, g)| grapheme_covered(text, i + lo, i + lo + g.len(), &ranges))
}

/// Distinct fallback candidates tried per missing segment before the grapheme is
/// left to the primary face's .notdef and counted missing (GC-EMF-004E §3). The
/// shared budgets (attempts, resolver calls, shaping runs) still cap the total
/// work across a picture; this only bounds the search per segment.
const MAX_FALLBACK_CANDIDATES: usize = 4;

/// First-choice fallback faces retained by one `replace_missing` call: the peak
/// count of simultaneously held candidate faces (GC-EMF-008 §9), independent of
/// the per-picture attempt budget.
const MAX_FALLBACK_CACHE_ENTRIES: usize = 64;

/// First-choice and next-candidate resolver caches for one `replace_missing`
/// call, sharing one distinct-allocation byte budget (GC-EMF-011B R1):
/// neither cache may hold faces whose unique font allocations together
/// exceed the per-face byte cap (`max_font_bytes`), however many entries
/// either map has. Oversized faces are never cached (they could not be
/// admitted either); rejected candidates may be cached within the cap —
/// their bytes are accounted here, never bypassing the picture budget
/// (admission still happens only on actual coverage, via `admit_face`).
#[derive(Default)]
struct FallbackCaches {
    first: HashMap<char, Option<ResolvedFace>>,
    first_allocs: HashMap<usize, usize>,
    memo: HashMap<(char, Vec<FaceId>), Option<ResolvedFace>>,
    memo_allocs: HashMap<usize, usize>,
}

impl FallbackCaches {
    fn alloc_known(&self, face: &ResolvedFace) -> bool {
        let alloc = face.data.as_ptr() as usize;
        self.first_allocs.contains_key(&alloc) || self.memo_allocs.contains_key(&alloc)
    }

    fn new_bytes(&self, found: &Option<ResolvedFace>) -> usize {
        match found {
            Some(face) if !self.alloc_known(face) => face.data.len(),
            _ => 0,
        }
    }

    /// Distinct allocation bytes held across both caches combined.
    fn combined_bytes(&self) -> usize {
        let mut total: usize = self.first_allocs.values().sum();
        for (alloc, len) in &self.memo_allocs {
            if !self.first_allocs.contains_key(alloc) {
                total = total.saturating_add(*len);
            }
        }
        total
    }

    fn cacheable(&self, found: &Option<ResolvedFace>, cap: usize) -> bool {
        found.as_ref().is_none_or(|face| face.data.len() <= cap || self.alloc_known(face))
    }

    fn first_choice(
        &mut self,
        budget: &mut TextBudget,
        limits: &TextLimits,
        resolver: &dyn FontResolver,
        primary_id: FaceId,
        ch: char,
    ) -> Result<Option<ResolvedFace>, TextError> {
        if let Some(cached) = self.first.get(&ch) {
            return Ok(cached.clone());
        }
        budget.spend_fallback_attempt(limits)?;
        budget.spend_resolver_call(limits)?;
        let found = resolver.fallback_for(ch, &[primary_id]);
        // Bound faces held at once (entry cap + combined byte cap);
        // clearing only costs future resolver calls (budgeted), never
        // correctness. Oversized faces are returned uncached — callers
        // retain only (id, len) for them, never the bytes (GC-EMF-012 F1).
        if self.first.len() >= MAX_FALLBACK_CACHE_ENTRIES || self.combined_bytes().saturating_add(self.new_bytes(&found)) > limits.max_font_bytes {
            self.first.clear();
            self.first_allocs.clear();
        }
        if self.cacheable(&found, limits.max_font_bytes) && self.combined_bytes().saturating_add(self.new_bytes(&found)) <= limits.max_font_bytes {
            if let Some(face) = &found {
                self.first_allocs.entry(face.data.as_ptr() as usize).or_insert(face.data.len());
            }
            self.first.insert(ch, found.clone());
        }
        Ok(found)
    }

    fn next_candidate(
        &mut self,
        budget: &mut TextBudget,
        limits: &TextLimits,
        resolver: &dyn FontResolver,
        ch: char,
        tried: &[FaceId],
    ) -> Result<Option<ResolvedFace>, TextError> {
        let key = (ch, tried.to_vec());
        if let Some(cached) = self.memo.get(&key) {
            return Ok(cached.clone());
        }
        budget.spend_fallback_attempt(limits)?;
        budget.spend_resolver_call(limits)?;
        let found = resolver.fallback_for(ch, tried);
        if self.memo.len() >= MAX_FALLBACK_CACHE_ENTRIES || self.combined_bytes().saturating_add(self.new_bytes(&found)) > limits.max_font_bytes {
            self.memo.clear();
            self.memo_allocs.clear();
        }
        if self.cacheable(&found, limits.max_font_bytes) && self.combined_bytes().saturating_add(self.new_bytes(&found)) <= limits.max_font_bytes {
            if let Some(face) = &found {
                self.memo_allocs.entry(face.data.as_ptr() as usize).or_insert(face.data.len());
            }
            self.memo.insert(key, found.clone());
        }
        Ok(found)
    }
}

/// One-time segment-boundary precompute for `replace_missing` (CR-005 R1,
/// GC-EMF-012 F1): `choice[k]` is (first-choice face id, byte length) for
/// missing[k] — no face bytes retained; `seg_end_of[k]` is the last
/// missing index of k's consecutive same-face run. Each examination is
/// counted in `budget.segment_visits`.
type SegmentBoundaries = (Vec<Option<(FaceId, usize)>>, Vec<usize>);

struct SegmentScan<'a> {
    text: &'a str,
    ranges: &'a [(usize, usize)],
    missing: &'a [usize],
}

fn segment_boundaries(
    scan: SegmentScan,
    caches: &mut FallbackCaches,
    budget: &mut TextBudget,
    limits: &TextLimits,
    resolver: &dyn FontResolver,
    primary_id: FaceId,
) -> Result<SegmentBoundaries, TextError> {
    let SegmentScan { text, ranges, missing } = scan;
    // CR-005 R1: segment boundaries computed once. `choice[k]` is the
    // first-choice fallback face id for missing[k] (resolver calls are
    // cached per character, so this pass spends at most one attempt per
    // distinct missing character); `seg_end_of[k]` is the last missing
    // index of k's consecutive same-face run. Both passes examine each
    // missing grapheme a constant number of times — counted in
    // `budget.segment_visits` — instead of re-walking the remaining
    // suffix after every failed candidate.
    // GC-EMF-012 F1: choice stores (id, len) only — no face bytes are
    // retained by the boundary pass. Oversized first choices are skipped
    // by length in the main loop without a second charge; cacheable
    // faces are re-obtained from the byte-capped cache there.
    // CR2 F3: repeated characters reuse the boundary pass's first-choice
    // metadata (face id and byte length only) even when the face is
    // oversized and therefore not retained in the byte-capped cache: an
    // uncached oversized result must not spend another resolver query per
    // occurrence or retain its bytes.
    let mut first_meta: HashMap<char, Option<(FaceId, usize)>> = HashMap::new();
    let mut choice: Vec<Option<(FaceId, usize)>> = Vec::with_capacity(missing.len());
    for &gi in missing {
        budget.segment_visits += 1;
        let ch = text[ranges[gi].0..].chars().next().unwrap_or('\0');
        let meta = if let Some(&cached) = first_meta.get(&ch) {
            cached
        } else {
            let found = caches.first_choice(budget, limits, resolver, primary_id, ch)?.map(|f| (f.id, f.data.len()));
            first_meta.insert(ch, found);
            found
        };
        choice.push(meta);
    }
    let mut seg_end_of: Vec<usize> = vec![0; missing.len()];
    let mut seg_start = 0;
    while seg_start < missing.len() {
        let mut seg_end = seg_start + 1;
        while seg_end < missing.len() {
            budget.segment_visits += 1;
            if missing[seg_end] == missing[seg_end - 1] + 1
                && choice[seg_start].is_some()
                && choice[seg_end].map(|e| e.0) == choice[seg_start].map(|e| e.0)
            {
                seg_end += 1;
            } else {
                break;
            }
        }
        for slot in &mut seg_end_of[seg_start..seg_end] {
            *slot = seg_end - 1;
        }
        seg_start = seg_end;
    }
    Ok((choice, seg_end_of))
}

/// Replaces whole grapheme clusters the primary face cannot draw with the same text
/// reshaped in a fallback face, grouping consecutive missing graphemes by face.
/// Shaped clusters are never split: a combining sequence or ligature moves together,
/// and a fallback only replaces the primary glyphs when it covers the whole segment.
/// Returns how many distinct fallback faces were used; `faces` gains each new face.
fn replace_missing(
    primary: &ResolvedFace,
    resolver: &dyn FontResolver,
    limits: &TextLimits,
    budget: &mut TextBudget,
    input: &MissingInput,
    shaped: &mut Vec<ShapedGlyph>,
    faces: &mut Vec<ResolvedFace>,
) -> Result<usize, TextError> {
    use unicode_segmentation::UnicodeSegmentation as _;
    let text = input.text;
    // Grapheme ranges covering the whole run, in byte offsets.
    let mut ranges: Vec<(usize, usize)> = text.grapheme_indices(true).map(|(i, g)| (i, i + g.len())).collect();
    if text.is_empty() {
        return Ok(0);
    }
    if ranges.is_empty() || ranges[0].0 != 0 {
        ranges.insert(0, (0, ranges.first().map(|r| r.0).unwrap_or(0)));
    }
    let last_end = ranges.last().map(|r| r.1).unwrap_or(0);
    if last_end < text.len() {
        ranges.push((last_end, text.len()));
    }
    // Missing graphemes: a drawable grapheme not covered by any nonzero glyph of an
    // overlapping shaped cluster (a ligature cluster covers every grapheme it spans).
    let shaped_ranges = cluster_ranges(shaped, text.len());
    let missing: Vec<usize> =
        ranges.iter().enumerate().filter(|&(_, &(gs, ge))| !grapheme_covered(text, gs, ge, &shaped_ranges)).map(|(gi, _)| gi).collect();
    if missing.is_empty() {
        return Ok(0);
    }
    let mut caches = FallbackCaches::default();
    let mut replacements: Vec<(usize, usize, Vec<ShapedGlyph>)> = Vec::new();
    let mut fallback_faces = 0usize;
    // CR-005 cross-grapheme caches: a face that failed one exact grapheme
    // alone (or a full segment starting with it) is not re-shaped for the
    // same text again, and identical resolver queries are answered once.
    // Without these, a run of repeated uncovered graphemes re-shapes the
    // whole remaining suffix per grapheme (quadratic) and exhausts the
    // shaping budget long before the character cap.
    let mut failed_first: HashSet<(FaceId, String)> = HashSet::new();
    let mut failed_full: HashSet<(FaceId, String)> = HashSet::new();
    let (choice, seg_end_of) =
        segment_boundaries(SegmentScan { text, ranges: &ranges, missing: &missing }, &mut caches, budget, limits, resolver, primary.id)?;
    enum Cand {
        Face(ResolvedFace),
        Oversized(FaceId),
    }
    let mut i = 0;
    while i < missing.len() {
        let first = missing[i];
        let first_char = text[ranges[first].0..].chars().next().unwrap_or('\0');
        // Reuse the boundary pass's decision (CR2 F1): oversized first
        // choices skip by (id, len) with no bytes retained and no second
        // charge; cacheable faces come from the byte-capped cache (free
        // on a hit, one charged re-query after turnover).
        let Some((first_id, first_len)) = choice[i] else {
            i += 1;
            continue;
        };
        if first_id == primary.id {
            i += 1;
            continue;
        }
        // Segment end from the one-time boundary precompute (CR-005 R1):
        // consecutive missing graphemes whose first-choice fallback is
        // the same face.
        let j = seg_end_of[i];
        // Bounded candidate search (GC-EMF-004E §3): the first-choice face contains
        // the grapheme's first character by construction, but may lack a combining
        // mark (or another part of the cluster). Try that candidate, then further
        // faces from the resolver with every tried id excluded, until one shapes
        // the whole segment — or, failing that, at least the first grapheme, which
        // is then the accepted unit and the rest is reconsidered on its own. A
        // candidate is admitted to the budget only once it actually covers, and an
        // oversized candidate is skipped rather than failing the run. Every try
        // spends from the shared fallback-attempt, resolver-call and shaping budgets.
        let mut tried: Vec<FaceId> = vec![primary.id];
        let mut accepted: Option<(usize, ResolvedFace, Vec<ShapedGlyph>)> = None;
        let mut trials = 0usize;
        let mut candidate = if first_len > limits.max_font_bytes {
            Some(Cand::Oversized(first_id))
        } else {
            caches.first_choice(budget, limits, resolver, primary.id, first_char)?.map(Cand::Face)
        };
        if candidate.is_none() {
            i += 1;
            continue;
        }
        while accepted.is_none() {
            let Some(cand) = candidate.take() else { break };
            let cand_id = match &cand {
                Cand::Face(f) => f.id,
                Cand::Oversized(id) => *id,
            };
            if tried.contains(&cand_id) {
                break;
            }
            tried.push(cand_id);
            trials += 1;
            let fb = match cand {
                Cand::Face(f) => f,
                Cand::Oversized(_) => {
                    // Oversized first choice: skipped by length alone, no
                    // shaping and no retained bytes; move to the next
                    // candidate (charged once, at that query).
                    if trials >= MAX_FALLBACK_CANDIDATES {
                        break;
                    }
                    candidate = caches.next_candidate(budget, limits, resolver, first_char, &tried)?.map(Cand::Face);
                    continue;
                }
            };
            let new_face = !faces.iter().any(|f| f.id == fb.id);
            let at_face_cap = new_face && fallback_faces >= limits.max_fallback_faces;
            if fb.data.len() <= limits.max_font_bytes && !at_face_cap {
                // CR-005 ordering: shape the first grapheme alone first —
                // it is the acceptance gate and the progress unit. Only a
                // candidate covering it earns one full-segment attempt
                // (grouped shaping when it covers the segment); a segment
                // failure falls back to the already-shaped first grapheme.
                // Failures are cached per (face, grapheme text) so repeated
                // identical graphemes cost no further shaping work.
                let lo = ranges[first].0;
                let first_hi = ranges[first].1;
                let first_text = &text[lo..first_hi];
                let key = (fb.id, first_text.to_string());
                if !failed_first.contains(&key) {
                    budget.spend_shaping_run(limits)?;
                    budget.spend_shaping_scalars(first_text.chars().count(), limits)?;
                    let first_glyphs = shape_face(&fb, first_text, lo).ok().filter(|g| segment_covered(text, lo, first_hi, g));
                    match first_glyphs {
                        None => {
                            failed_first.insert(key);
                        }
                        Some(glyphs) => {
                            let seg_end = missing[j];
                            if seg_end == first || failed_full.contains(&key) {
                                accepted = Some((first, fb.clone(), glyphs));
                            } else {
                                let hi = ranges[seg_end].1;
                                budget.spend_shaping_run(limits)?;
                                budget.spend_shaping_scalars(text[lo..hi].chars().count(), limits)?;
                                if let Some(full) = shape_face(&fb, &text[lo..hi], lo).ok().filter(|g| segment_covered(text, lo, hi, g)) {
                                    accepted = Some((seg_end, fb.clone(), full));
                                } else {
                                    failed_full.insert(key);
                                    accepted = Some((first, fb.clone(), glyphs));
                                }
                            }
                        }
                    }
                }
            }
            if accepted.is_some() || trials >= MAX_FALLBACK_CANDIDATES {
                break;
            }
            // Identical resolver queries (same char, same excluded set)
            // are answered once per layout (CR-005), under the shared
            // cache byte budget (R1): repeating them per grapheme used
            // to burn the attempt/resolver budgets too.
            candidate = caches.next_candidate(budget, limits, resolver, first_char, &tried)?.map(Cand::Face);
        }
        match accepted {
            Some((end, fb, glyphs)) => {
                budget.admit_face(&fb, limits)?;
                if !faces.iter().any(|f| f.id == fb.id) {
                    faces.push(fb);
                    fallback_faces += 1;
                }
                replacements.push((ranges[first].0, ranges[end].1, glyphs));
                // Segment graphemes are consecutive in `missing`, so the accepted
                // end is an offset from the segment's first entry.
                i += end - first + 1;
            }
            None => i += 1,
        }
    }
    if !replacements.is_empty() {
        // Linear merge: kept glyphs (primary order) and replacements (segment order)
        // are both cluster-sorted, so one pass rebuilds the shaped list.
        let mut kept: Vec<ShapedGlyph> = Vec::with_capacity(shaped.len());
        let mut r = 0usize;
        for g in shaped.drain(..) {
            while r < replacements.len() && g.cluster_byte >= replacements[r].1 {
                r += 1;
            }
            let in_replaced = r < replacements.len() && g.cluster_byte >= replacements[r].0 && g.cluster_byte < replacements[r].1;
            if !in_replaced {
                kept.push(g);
            }
        }
        let mut merged: Vec<ShapedGlyph> = Vec::with_capacity(kept.len() + replacements.iter().map(|(_, _, gs)| gs.len()).sum::<usize>());
        let (mut a, mut b) = (0usize, 0usize);
        let flat: Vec<&ShapedGlyph> = replacements.iter().flat_map(|(_, _, gs)| gs.iter()).collect();
        while a < kept.len() || b < flat.len() {
            let take_a = b >= flat.len() || (a < kept.len() && flat.get(b).is_none_or(|g| kept[a].cluster_byte <= g.cluster_byte));
            if take_a {
                merged.push(kept[a].clone());
                a += 1;
            } else {
                merged.push(flat[b].clone());
                b += 1;
            }
        }
        *shaped = merged;
    }
    Ok(fallback_faces)
}

pub fn layout_text(run: &TextRun, resolver: &dyn FontResolver, limits: &TextLimits) -> Result<TextLayout, TextError> {
    layout_text_budgeted(run, resolver, limits, &mut TextBudget::new())
}

/// Like [`layout_text`], but spends from a caller-owned cumulative budget shared across
/// the runs of one picture (004D-R1 §F005): element, placement, face, font-byte,
/// resolver-call and shaping budgets then apply to the picture as a whole, checked as
/// each run is laid out — before its geometry is built beyond the current glyph.
pub fn layout_text_budgeted(
    run: &TextRun,
    resolver: &dyn FontResolver,
    limits: &TextLimits,
    budget: &mut TextBudget,
) -> Result<TextLayout, TextError> {
    if !run.transform.iter().all(|v| v.is_finite()) {
        return Err(TextError::InvalidTransform);
    }
    let chars: Vec<char> = run.text.chars().collect();
    if chars.len() > limits.max_chars_per_run || chars.len() > limits.max_chars_total {
        return Err(TextError::TooManyChars);
    }
    // Byte offset of each character, for mapping harfbuzz clusters back to characters.
    let starts: Vec<usize> = run.text.char_indices().map(|(i, _)| i).collect();
    let request = FontRequest { family: run.family.trim(), weight: run.weight, italic: run.italic, charset: run.charset };
    budget.spend_resolver_call(limits)?;
    let primary = resolver.resolve(&request).ok_or_else(|| TextError::NoFont(run.family.clone()))?;
    if primary.data.len() > limits.max_font_bytes {
        return Err(TextError::FontTooLarge);
    }
    budget.admit_face(&primary, limits)?;
    let em = em_size(run.height, &primary);
    if !em.is_finite() || em <= 0.0 {
        return Err(TextError::InvalidFont);
    }

    // Shape the whole run in the primary face, then replace missing-glyph clusters with
    // fallback faces. A glyph id of 0 for a printable character means the face lacks it.
    budget.spend_shaping_run(limits)?;
    budget.spend_shaping_scalars(run.text.chars().count(), limits)?;
    let mut shaped = shape_face(&primary, &run.text, 0)?;
    let mut faces: Vec<ResolvedFace> = vec![primary.clone()];
    let fallback_faces = replace_missing(&primary, resolver, limits, budget, &MissingInput { text: &run.text }, &mut shaped, &mut faces)?;

    // Horizontal stretch from LOGFONT width: desired average width over the face's own.
    // (GDI's mapper may also substitute a face of a different width class — measured in
    // 004B notes — so this arithmetic stretch is a documented approximation, clamped.)
    let k = em / primary.upem;
    let stretch = match (run.width, primary.avg_char_width) {
        (w, Some(avg)) if w != 0.0 && avg > 0.0 && (avg * k).is_finite() && avg * k > 0.0 => (f64::from(w) / (avg * k)).clamp(0.25, 4.0),
        _ => 1.0,
    };

    // Explicit advances: usable only with exactly one per character, all finite.
    let dx_cum: Option<Vec<f64>> = if run.dx.len() == chars.len() && run.dx.iter().all(|d| d.is_finite()) {
        let mut cum = Vec::with_capacity(chars.len() + 1);
        let mut x = 0.0f64;
        cum.push(x);
        for d in &run.dx {
            x += f64::from(*d);
            cum.push(x);
        }
        Some(cum)
    } else {
        None
    };
    let dx_ignored = !run.dx.is_empty() && dx_cum.is_none();

    let mut pen = 0.0f64;
    let mut cluster_pen = 0.0f64;
    let mut last_ci: Option<usize> = None;
    let (mut lo, mut hi) = (0.0f64, 0.0f64);
    let mut placed: Vec<(usize, FaceId, u32, f64, f64)> = Vec::with_capacity(shaped.len());
    for g in &shaped {
        let ci = starts.partition_point(|&b| b <= g.cluster_byte).saturating_sub(1).min(chars.len().saturating_sub(1));
        if last_ci != Some(ci) {
            cluster_pen = pen;
            last_ci = Some(ci);
        }
        // CR-006: advances/offsets are in the shaping face's design units,
        // so scale by that face's UPEM, with the LOGFONT-width stretch
        // applied to the primary face only — the same policy the outline
        // transform below uses (fk * f_stretch).
        let face_k = faces.iter().find(|f| f.id == g.face_id).map_or(k, |f| em / f.upem);
        let adv = g.x_advance * face_k * if g.face_id == primary.id { stretch } else { 1.0 };
        let xo = g.x_offset * face_k * if g.face_id == primary.id { stretch } else { 1.0 };
        let yo = g.y_offset * face_k;
        let x = match &dx_cum {
            Some(cum) => cum.get(ci).copied().unwrap_or(0.0) + (pen - cluster_pen) + xo,
            None => pen + xo,
        };
        placed.push((ci, g.face_id, g.glyph_id, x, -yo));
        pen += adv;
        lo = lo.min(pen);
        hi = hi.max(pen);
    }
    let (width, lo, hi) = match &dx_cum {
        Some(cum) => {
            let (l, h) = cum.iter().fold((0.0f64, 0.0f64), |(l, h), x| (l.min(*x), h.max(*x)));
            (cum.last().copied().unwrap_or(0.0), l, h)
        }
        None => (pen, lo, hi),
    };
    let hoff = match run.h_align {
        TextHAlign::Left => 0.0,
        TextHAlign::Center => -width / 2.0,
        TextHAlign::Right => -width,
    };
    // Baseline in text space: Top puts the cell top (ascent above baseline) at the origin,
    // Bottom puts the cell bottom (descent below) there, Baseline keeps it at the origin.
    let baseline = match run.v_align {
        TextVAlign::Top => primary.ascent * k,
        TextVAlign::Baseline => 0.0,
        TextVAlign::Bottom => -primary.descent * k,
    };
    let cell = [hoff + lo, baseline - primary.ascent * k, hoff + hi, baseline + primary.descent * k];

    // Outlines per face used, fetched once.
    let mut outlines: Vec<FaceOutlines> = Vec::new();
    for face in &faces {
        outlines.push(FaceOutlines::new(face)?);
    }
    let missing_glyphs = placed.iter().filter(|(ci, _, gid, _, _)| *gid == 0 && !chars[*ci].is_whitespace() && !chars[*ci].is_control()).count();
    // Local outline cache for this layout call only (004C §12): repeated glyphs extract once.
    // The key carries the face identity (which already encodes collection index + variations
    // in resolver-assigned ids); the cache dies with the call, so it needs no budget of its own
    // beyond the placement element budget the rasterizer enforces.
    let mut outline_cache: HashMap<(FaceId, u32), Arc<BezPath>> = HashMap::new();
    let mut glyphs = Vec::with_capacity(placed.len());
    let mut skipped_glyphs = 0usize;
    // Expanded outline geometry is charged to the shared budget as it accumulates (004D-R1
    // §F005): aborting here bounds what this picture can build across all its runs.
    for (ci, face_id, glyph_id, x, y) in placed {
        budget.spend_glyph(limits)?;
        let outline = if let Some(cached) = outline_cache.get(&(face_id, glyph_id)) {
            (*Arc::clone(cached)).clone()
        } else {
            let Some(entry) = outlines.iter().find(|o| o.face.id == face_id) else {
                skipped_glyphs += 1;
                continue;
            };
            match entry.outline.outline(glyph_id) {
                Ok(path) => {
                    outline_cache.insert((face_id, glyph_id), Arc::new(path.clone()));
                    path
                }
                Err(_) => {
                    skipped_glyphs += 1;
                    continue;
                }
            }
        };
        budget.spend_elements(outline.elements().len(), limits)?;
        let Some(face) = faces.iter().find(|f| f.id == face_id) else {
            skipped_glyphs += 1;
            continue;
        };
        let fk = em / face.upem;
        let f_stretch = if face.id == primary.id { stretch } else { 1.0 };
        let transform = Affine::translate((x + hoff, y + baseline)) * Affine::scale_non_uniform(fk * f_stretch, -fk);
        glyphs.push(PlacedGlyph { face: face_id, glyph_id, cluster: ci, origin: (x + hoff, y + baseline), transform, outline });
    }

    let mut decorations = Vec::new();
    if run.underline {
        let (offset, thickness) = primary.underline.unwrap_or((-primary.descent * 0.25, primary.upem * 0.02));
        let center = baseline + (-offset) * k;
        let half = (thickness * k / 2.0).abs();
        decorations.push(Decoration { kind: DecorationKind::Underline, rect: [hoff + lo, center - half, hoff + hi, center + half] });
    }
    if run.strikeout {
        let (offset, thickness) = primary.strikeout.unwrap_or((primary.ascent * 0.3, primary.upem * 0.02));
        let center = baseline - offset * k;
        let half = (thickness * k / 2.0).abs();
        decorations.push(Decoration { kind: DecorationKind::Strikeout, rect: [hoff + lo, center - half, hoff + hi, center + half] });
    }

    Ok(TextLayout {
        em,
        baseline,
        glyphs,
        background_rect: run.background.map(|_| cell),
        decorations,
        width,
        skipped_glyphs,
        fallback_faces,
        dx_ignored,
        missing_glyphs,
        substituted: primary.substituted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GC-EMF-012 F2: both fallback caches share one distinct-allocation
    /// byte cap. Drive first_choice and next_candidate with distinct fresh
    /// allocations and check the combined occupancy after admission, not
    /// only the peak lifetime measured by the integration test.
    #[test]
    fn fallback_caches_share_one_combined_occupancy_cap() {
        let template = ResolvedFace::from_bytes(FaceId(1), Arc::from(epaint_default_fonts::UBUNTU_LIGHT), 0, Arc::default(), 300.0, false)
            .expect("Ubuntu parses");
        let len = template.data.len();
        struct Fresh {
            template: ResolvedFace,
            len: usize,
            next: std::sync::atomic::AtomicU64,
        }
        impl FontResolver for Fresh {
            fn resolve(&self, _request: &FontRequest) -> Option<ResolvedFace> {
                Some(self.template.clone())
            }
            fn fallback_for(&self, _ch: char, exclude: &[FaceId]) -> Option<ResolvedFace> {
                let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 100;
                if exclude.contains(&FaceId(id)) {
                    return None;
                }
                let mut face = self.template.clone();
                face.id = FaceId(id);
                face.data = Arc::from(vec![0u8; self.len].into_boxed_slice());
                Some(face)
            }
        }
        let resolver = Fresh { template, len, next: std::sync::atomic::AtomicU64::new(0) };
        let limits = TextLimits { max_font_bytes: 2 * len, ..TextLimits::default() };
        let mut caches = FallbackCaches::default();
        let mut budget = TextBudget::new();
        let first = caches.first_choice(&mut budget, &limits, &resolver, FaceId(99), 'a').expect("first choice").expect("face");
        let memo = caches.next_candidate(&mut budget, &limits, &resolver, 'a', &[FaceId(99), first.id]).expect("next candidate").expect("face");
        assert_ne!(first.data.as_ptr(), memo.data.as_ptr(), "two fresh distinct allocations");
        assert!(!caches.first.is_empty() && !caches.memo.is_empty(), "both maps hold an admitted face");
        assert_eq!(caches.combined_bytes(), 2 * len, "both distinct allocations are charged to the combined cap");
        assert!(caches.combined_bytes() <= limits.max_font_bytes);
        // A third distinct allocation also stays within the shared cap.
        let third = caches.first_choice(&mut budget, &limits, &resolver, FaceId(99), 'b').expect("third choice").expect("face");
        assert_ne!(third.data.as_ptr(), memo.data.as_ptr());
        assert!(
            caches.combined_bytes() <= limits.max_font_bytes,
            "combined occupancy {} exceeds cap {}",
            caches.combined_bytes(),
            limits.max_font_bytes
        );
    }
}
