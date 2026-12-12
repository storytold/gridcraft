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
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Mutex, OnceLock};
#[cfg(not(target_arch = "wasm32"))]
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

    /// Like `new`, plus the shared watcher: catalog changes and the first
    /// scan landing repaint every registered context (CR-032/CR-033 R1).
    /// The watch runs for this resolver's lifetime, polling every 2 seconds.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_repaint_watch(ctx: egui::Context) -> Self {
        let _ = register_context(&ctx);
        Self::with_shared_watch()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn with_shared_watch() -> Self {
        let mut resolver = Self::new();
        resolver.watch = Some(resolver.catalog.watch(Duration::from_secs(2), move |_| notify_contexts()));
        // CR-032: wake idle windows as soon as the first scan lands,
        // whenever that is; bounded so a never-ready catalog cannot spin
        // a thread forever.
        let catalog = Arc::clone(&resolver.catalog);
        std::thread::spawn(move || {
            for _ in 0..300 {
                if catalog.is_ready() {
                    notify_contexts();
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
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

/// The one process-wide catalog resolver (CR-033 R1). Its watcher thread
/// captures no `egui::Context` at all: repaints go through the registry
/// below, so no Context → resolver → Watch → thread → Context cycle can
/// form, destroyed contexts are released by [`forget_context`], and every
/// still-registered context is notified.
#[cfg(not(target_arch = "wasm32"))]
static SHARED_RESOLVER: OnceLock<Mutex<Option<Arc<CatalogResolver>>>> = OnceLock::new();

/// A registered context's repaint slot: the `Context` lives here while
/// registered and is dropped by [`forget_context`].
pub(crate) type ContextSlot = Arc<std::sync::Mutex<Option<egui::Context>>>;

#[cfg(not(target_arch = "wasm32"))]
static CONTEXT_SLOTS: OnceLock<Mutex<Vec<ContextSlot>>> = OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
fn context_slots() -> &'static Mutex<Vec<ContextSlot>> {
    CONTEXT_SLOTS.get_or_init(|| Mutex::new(Vec::new()))
}

fn slot_id() -> egui::Id {
    egui::Id::unique("gridcraft.metafile_fonts.ctx_slot")
}

/// Registers `ctx` for repaint notifications (idempotent per context;
/// the slot is also stored in the context's own temp data so repeat
/// registration finds it). Returns the context's slot.
pub(crate) fn register_context(ctx: &egui::Context) -> Option<ContextSlot> {
    register_context_inner(ctx)
}

#[cfg(not(target_arch = "wasm32"))]
fn register_context_inner(ctx: &egui::Context) -> Option<ContextSlot> {
    let existing = ctx.data_mut(|data| data.get_temp_mut_or_default::<Option<ContextSlot>>(slot_id()).clone());
    if let Some(slot) = existing {
        *slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ctx.clone());
        return Some(slot);
    }
    let slot: ContextSlot = Arc::new(Mutex::new(Some(ctx.clone())));
    ctx.data_mut(|data| data.insert_temp(slot_id(), Some(Arc::clone(&slot))));
    let mut slots = context_slots().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    slots.retain(|s| s.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some());
    slots.push(Arc::clone(&slot));
    Some(slot)
}

#[cfg(target_arch = "wasm32")]
fn register_context_inner(_ctx: &egui::Context) -> Option<ContextSlot> {
    None
}

/// Deregisters `ctx`: drops its slot from the registry and from the
/// context's temp data and clears the slot's context, so a context whose
/// external owners drop afterwards is actually freed (CR-033 R1).
/// Idempotent; called from `SheetApp`'s drop path and by embedders/tests
/// that create short-lived contexts.
pub(crate) fn forget_context(ctx: &egui::Context) {
    forget_context_inner(ctx);
}

#[cfg(not(target_arch = "wasm32"))]
fn forget_context_inner(ctx: &egui::Context) {
    let taken = ctx.data_mut(|data| data.remove_temp::<Option<ContextSlot>>(slot_id()));
    if let Some(Some(slot)) = taken {
        *slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        context_slots().lock().unwrap_or_else(std::sync::PoisonError::into_inner).retain(|s| !Arc::ptr_eq(s, &slot));
    }
}

#[cfg(target_arch = "wasm32")]
fn forget_context_inner(_ctx: &egui::Context) {}

/// Requests a repaint on every still-registered context, pruning slots
/// whose context was already forgotten.
pub(crate) fn notify_contexts() {
    notify_contexts_inner();
}

#[cfg(not(target_arch = "wasm32"))]
fn notify_contexts_inner() {
    let slots: Vec<ContextSlot> = {
        let mut slots = context_slots().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        slots.retain(|s| s.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some());
        slots.clone()
    };
    for slot in slots {
        if let Some(ctx) = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone() {
            ctx.request_repaint();
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn notify_contexts_inner() {}

/// The shared native resolver for `ctx` (created once per process);
/// registers the context for repaint notifications on the way.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn shared_catalog_resolver(ctx: &egui::Context) -> Arc<CatalogResolver> {
    let _ = register_context(ctx);
    let shared = SHARED_RESOLVER.get_or_init(|| Mutex::new(None));
    let mut guard = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.get_or_insert_with(|| Arc::new(CatalogResolver::with_shared_watch())).clone()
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
