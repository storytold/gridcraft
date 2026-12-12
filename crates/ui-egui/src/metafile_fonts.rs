//! Font resolution for metafile text (GC-EMF-004C): `gridcraft_vector::FontResolver`
//! implementations living in the UI layer, so `gridcraft-vector` itself never scans the
//! system or depends on egui. Not yet wired into `floating_pictures` (that is 004D).
//!
//! - [`CatalogResolver`]: native system fonts through the shared `craft-font-catalog`
//!   (same pinned craft-libs revision), with [`BundledResolver`] as the deterministic
//!   last resort when the catalog has no face.
//! - [`BundledResolver`]: embedded faces only (craft-fonts OFL build input through the
//!   theme policy filter, plus epaint's Ubuntu Light/Hack). This is the WASM resolver:
//!   no browser font APIs, no file-system access.

use std::sync::Arc;
use std::time::Duration;

use craft_font_catalog::{Catalog, FontOutline};
use gridcraft_vector::{FaceId, FontRequest, FontResolver, ResolvedFace};

/// FNV-1a over the identity parts, so a face keeps one `FaceId` across resolves.
fn face_id(parts: &[&str], index: u32, variations: &[([u8; 4], f32)]) -> FaceId {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for part in parts {
        mix(part.as_bytes());
        mix(&[0]);
    }
    mix(&index.to_le_bytes());
    for (tag, value) in variations {
        mix(tag);
        mix(&value.to_bits().to_le_bytes());
    }
    FaceId(hash)
}

fn style_name(weight: u16, italic: bool) -> &'static str {
    match (weight >= 600, italic) {
        (true, true) => "Bold Italic",
        (true, false) => "Bold",
        (false, true) => "Italic",
        (false, false) => "Regular",
    }
}

fn weight_of(style: &str) -> f32 {
    let s = style.to_ascii_lowercase();
    if s.contains("black") || s.contains("heavy") {
        900.0
    } else if s.contains("bold") || s.contains("semibold") || s.contains("demibold") {
        700.0
    } else if s.contains("medium") {
        500.0
    } else if s.contains("light") || s.contains("thin") {
        300.0
    } else {
        400.0
    }
}

fn italic_of(style: &str) -> bool {
    let s = style.to_ascii_lowercase();
    s.contains("italic") || s.contains("oblique")
}

/// Native resolver over the shared catalog, falling back to the included bundled faces.
pub struct CatalogResolver {
    catalog: Arc<Catalog>,
    bundled: BundledResolver,
    // Keeps the background watcher thread alive; dropping it stops the watch.
    watch: Option<craft_font_catalog::Watch>,
}

impl CatalogResolver {
    /// Starts (or joins) the catalog's background scan once; resolves before it lands
    /// simply fall through to the bundled faces.
    pub fn new() -> Self {
        let catalog = Arc::clone(Catalog::global());
        catalog.scan_in_background();
        Self { catalog, bundled: BundledResolver::embedded(), watch: None }
    }

    /// Like `new`, plus a watcher that repaints `ctx` whenever the catalog rescans
    /// (fonts installed/removed) and one delayed repaint shortly after creation so
    /// the initial scan landing also wakes an idle window (004D-R1 §F010). The watch
    /// runs for this resolver's lifetime, polling every 2 seconds.
    pub fn with_repaint_watch(ctx: egui::Context) -> Self {
        let mut resolver = Self::new();
        let repaint_ctx = ctx.clone();
        resolver.watch = Some(resolver.catalog.watch(Duration::from_secs(2), move |_| repaint_ctx.request_repaint()));
        ctx.request_repaint_after(Duration::from_millis(1200));
        resolver
    }

    /// Whether the first catalog scan has landed (before that, resolves use the
    /// bundled faces without waiting for the scan).
    pub fn catalog_ready(&self) -> bool {
        self.catalog.is_ready()
    }

    fn load_face(&self, info: &craft_font_catalog::FaceInfo, substituted: bool) -> Option<ResolvedFace> {
        let data = self.catalog.load(info).ok()?;
        let identity = info.path.as_ref().map_or_else(|| info.family.clone(), |p| p.to_string_lossy().into_owned());
        let id = face_id(&[&identity, &info.style], data.index, &info.variations);
        let variations: Arc<[(u32, f32)]> = info.variations.iter().map(|(tag, v)| (u32::from_be_bytes(*tag), *v)).collect();
        ResolvedFace::from_bytes(id, data.bytes, data.index, variations, info.weight, info.italic).ok().map(|mut face| {
            face.substituted = substituted;
            face
        })
    }
}

impl Default for CatalogResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl FontResolver for CatalogResolver {
    fn resolve(&self, request: &FontRequest) -> Option<ResolvedFace> {
        let family = request.family.trim();
        let named = if family.is_empty() { "Arial" } else { family };
        // Until the first scan lands, catalog lookups block on it (the catalog's
        // `ensure` waits for the background scan: seconds on a large font set,
        // measured 4.4 s on the paint thread). Paint from the bundled faces
        // meanwhile; the generation bump when the scan lands re-rasters text
        // entries with native faces (GC-EMF-004E §6).
        if self.catalog.is_ready()
            && let Some((info, matched)) = self.catalog.resolve(named, style_name(request.weight, request.italic))
            && let Some(face) = self.load_face(&info, matched != craft_font_catalog::Match::Exact)
        {
            return Some(face);
        }
        self.bundled.resolve(request)
    }

    fn fallback_for(&self, ch: char, exclude: &[FaceId]) -> Option<ResolvedFace> {
        if let Some(face) = self.bundled.fallback_for(ch, exclude) {
            return Some(face);
        }
        if !self.catalog.is_ready() {
            return None;
        }
        // Deterministic preference list over the system catalog, glyph-checked.
        for family in ["Arial", "DejaVu Sans", "Noto Sans", "Source Sans 3"] {
            if let Some((info, _)) = self.catalog.resolve(family, "Regular")
                && let Some(face) = self.load_face(&info, true)
                && !exclude.contains(&face.id)
                && glyph_present(&face, ch)
            {
                return Some(face);
            }
        }
        None
    }

    fn generation(&self) -> u64 {
        self.catalog.generation()
    }
}

/// Print-time proxy installed into the engine session at startup (GC-EMF-006 §6):
/// creation costs nothing and starts no font discovery; the first print that
/// actually resolves a text metafile delegates to the same per-context resolver
/// the screen paint uses (`floating_pictures::font_resolver`), so print and
/// screen share one resolver instance, one generation and one warming path.
pub struct LazyPrintResolver {
    ctx: egui::Context,
}

impl LazyPrintResolver {
    pub fn new(ctx: egui::Context) -> Self {
        Self { ctx }
    }
}

impl FontResolver for LazyPrintResolver {
    fn resolve(&self, request: &FontRequest) -> Option<ResolvedFace> {
        crate::floating_pictures::font_resolver(&self.ctx).resolve(request)
    }
    fn fallback_for(&self, ch: char, exclude: &[FaceId]) -> Option<ResolvedFace> {
        crate::floating_pictures::font_resolver(&self.ctx).fallback_for(ch, exclude)
    }
    fn generation(&self) -> u64 {
        crate::floating_pictures::peek_font_resolver(&self.ctx).map_or(0, |r| r.generation())
    }
}

/// Embedded-faces resolver: the WASM path and the deterministic last resort everywhere.
/// Faces keep construction order; resolution prefers family matches (weight/italic
/// nearest), and otherwise returns the closest face — never `None` while faces exist.
pub struct BundledResolver {
    faces: Vec<(String, ResolvedFace)>,
}

impl BundledResolver {
    /// Craft-fonts embedded faces (theme policy filter applies: barred/web rules) plus
    /// epaint's Ubuntu Light and Hack, each parsed once at construction.
    pub fn embedded() -> Self {
        let mut faces = Vec::new();
        let mut push = |family: &str, style: &str, bytes: &[u8], weight: f32, italic: bool| {
            let variations: Arc<[(u32, f32)]> = Arc::default();
            let id = face_id(&[family, style], 0, &[]);
            if let Ok(face) = ResolvedFace::from_bytes(id, Arc::from(bytes), 0, variations, weight, italic) {
                faces.push((family.to_string(), face));
            }
        };
        for (family, style, bytes) in crate::theme::embedded_font_bytes() {
            push(family, style, bytes, weight_of(style), italic_of(style));
        }
        push("Ubuntu", "Light", epaint_default_fonts::UBUNTU_LIGHT, 300.0, false);
        push("Hack", "Regular", epaint_default_fonts::HACK_REGULAR, 400.0, false);
        Self { faces }
    }

    /// Resolver over explicit faces (tests, embedders with their own font bytes).
    /// Family matching is unavailable for these (no family metadata), so resolution
    /// falls back to nearest weight/italic in the given order.
    pub fn from_faces(faces: Vec<ResolvedFace>) -> Self {
        Self { faces: faces.into_iter().map(|f| (String::new(), f)).collect() }
    }

    fn covers(&self, face: &ResolvedFace, ch: char) -> bool {
        glyph_present(face, ch)
    }
}

fn glyph_present(face: &ResolvedFace, ch: char) -> bool {
    let tagged: Vec<([u8; 4], f32)> = face.variations.iter().map(|(tag, v)| (tag.to_be_bytes(), *v)).collect();
    FontOutline::from_bytes(&face.data, face.index, &tagged).ok().and_then(|o| o.glyph_for(ch)).is_some_and(|gid| gid != 0)
}

impl FontResolver for BundledResolver {
    fn resolve(&self, request: &FontRequest) -> Option<ResolvedFace> {
        let wanted_family = request.family.trim();
        let wanted_weight = if request.weight == 0 { 400.0f32 } else { request.weight as f32 };
        let mut best: Option<(i32, bool, &ResolvedFace)> = None;
        for (family, face) in &self.faces {
            let family_hit = !wanted_family.is_empty() && family.eq_ignore_ascii_case(wanted_family);
            let mut score = (face.weight - wanted_weight).abs() as i32 + if face.italic != request.italic { 1000 } else { 0 };
            if family_hit {
                score -= 10_000;
            }
            if best.is_none_or(|(bs, _, _)| score < bs) {
                best = Some((score, family_hit, face));
            }
        }
        best.map(|(_, family_hit, f)| {
            let mut face = f.clone();
            face.substituted = !family_hit;
            face
        })
    }

    fn fallback_for(&self, ch: char, exclude: &[FaceId]) -> Option<ResolvedFace> {
        self.faces.iter().map(|(_, f)| f).find(|f| !exclude.contains(&f.id) && self.covers(f, ch)).cloned().map(|mut f| {
            f.substituted = true;
            f
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_vector::{TextLimits, TextRun, layout_text};

    fn ubuntu_face() -> ResolvedFace {
        ResolvedFace::from_bytes(FaceId(1), Arc::from(epaint_default_fonts::UBUNTU_LIGHT), 0, Arc::default(), 300.0, false)
            .expect("Ubuntu Light parses")
    }

    #[test]
    fn bundled_resolver_lays_out_latin_and_cyrillic() {
        let resolver = BundledResolver::from_faces(vec![ubuntu_face()]);
        for text in ["Hello, metafile!", "Привет, мир!", "Диаметр Ø50 мм ±0.5"] {
            let run = TextRun {
                text: text.into(),
                dx: Vec::new(),
                family: "Arial".into(),
                height: -48.0,
                width: 0.0,
                weight: 400,
                italic: false,
                underline: false,
                strikeout: false,
                charset: 204,
                color: [0, 0, 0, 255],
                background: None,
                h_align: gridcraft_vector::TextHAlign::Left,
                v_align: gridcraft_vector::TextVAlign::Top,
                transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                clip: None,
            };
            let lay = layout_text(&run, &resolver, &TextLimits::default()).expect("lays out");
            assert!(lay.width > 0.0, "{text:?} width {}", lay.width);
            for g in &lay.glyphs {
                let ch = text.chars().nth(g.cluster).unwrap();
                if !ch.is_whitespace() {
                    assert_ne!(g.glyph_id, 0, "{text:?}: {ch:?} must not be .notdef in Ubuntu Light");
                }
            }
        }
    }

    #[test]
    fn embedded_resolver_always_resolves_and_reports_generation() {
        let resolver = BundledResolver::embedded();
        let face = resolver.resolve(&FontRequest { family: "NoSuchFamilyXYZ123", weight: 400, italic: false, charset: 1 });
        assert!(face.is_some(), "bundled last resort resolves any family request");
        assert_eq!(resolver.generation(), 0);
    }

    /// §6 (GC-EMF-004E): bundled FaceIds are content-derived (family/style hash),
    /// so two constructions resolve a family to the same id — cache keys stay
    /// stable across resolver instances.
    #[test]
    fn bundled_face_ids_are_stable_across_constructions() {
        let request = FontRequest { family: "Ubuntu", weight: 300, italic: false, charset: 1 };
        let a = BundledResolver::embedded().resolve(&request).expect("resolves");
        let b = BundledResolver::embedded().resolve(&request).expect("resolves");
        assert_eq!(a.id, b.id);
    }

    /// §6/§3: the exclude list lets layout walk fallback alternatives: the first
    /// covering face, then the next, then none.
    #[test]
    fn bundled_fallback_walks_past_excluded_faces() {
        let mut hack = ubuntu_face();
        hack.id = FaceId(2);
        let resolver = BundledResolver::from_faces(vec![ubuntu_face(), hack]);
        let first = resolver.fallback_for('a', &[FaceId(1)]).expect("second face covers a");
        assert_eq!(first.id, FaceId(2));
        assert!(resolver.fallback_for('a', &[FaceId(1), FaceId(2)]).is_none(), "all covering faces excluded");
        let unexcluded = resolver.fallback_for('a', &[]).expect("a covering face exists");
        assert_eq!(unexcluded.id, FaceId(1));
    }

    /// §6: creating and dropping catalog resolvers (with and without the repaint
    /// watcher) repeatedly must not hang or panic; the global catalog scan is
    /// shared, and each watch dies with its resolver.
    #[test]
    fn catalog_resolvers_create_and_drop_repeatedly() {
        for _ in 0..8 {
            let resolver = CatalogResolver::new();
            assert!(resolver.resolve(&FontRequest { family: "Arial", weight: 400, italic: false, charset: 1 }).is_some());
        }
        for _ in 0..4 {
            let ctx = egui::Context::default();
            let resolver = CatalogResolver::with_repaint_watch(ctx);
            assert!(resolver.resolve(&FontRequest { family: "Arial", weight: 400, italic: false, charset: 1 }).is_some());
            drop(resolver);
        }
    }

    #[test]
    fn catalog_resolver_smoke() {
        // System scan is asynchronous and platform-dependent: the bundled fallback must
        // make every resolve succeed at least, without panicking before the scan lands.
        let resolver = CatalogResolver::new();
        let face = resolver.resolve(&FontRequest { family: "Arial", weight: 400, italic: false, charset: 1 });
        assert!(face.is_some(), "catalog or bundled fallback resolves Arial");
        let _ = resolver.generation();
    }
}
