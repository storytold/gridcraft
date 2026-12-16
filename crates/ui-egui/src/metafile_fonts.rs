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

use std::collections::HashMap;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Mutex, OnceLock};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

use craft_font_catalog::{Catalog, FaceInfo, FontOutline, Match};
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

/// The style name the catalog matches first, then falls back from by weight and slant.
/// Weight 500 asks for Medium instead of collapsing into Regular; weight 400 stays Regular.
fn requested_style(weight: u16, italic: bool) -> String {
    let weight = if weight == 0 { 400 } else { weight };
    let base = match weight {
        0..=149 => "Thin",
        150..=249 => "Extra Light",
        250..=349 => "Light",
        350..=449 => "Regular",
        450..=549 => "Medium",
        550..=649 => "Semi Bold",
        650..=749 => "Bold",
        750..=849 => "Extra Bold",
        _ => "Black",
    };
    match (base, italic) {
        ("Regular", true) => "Italic".into(),
        (base, true) => format!("{base} Italic"),
        (base, false) => base.into(),
    }
}

/// The revision metafile text rasters are cached under. The catalog publishes its first index
/// (and increments its generation) before `is_ready` becomes true, so a render in that window
/// can use bundled faces while seeing the new generation. Folding readiness into the low bit
/// makes that ready state invalidate the bundled-font raster, while later catalog changes still
/// move the generation and invalidate text entries.
pub(crate) fn cache_revision(catalog_generation: u64, catalog_ready: bool) -> u64 {
    catalog_generation.wrapping_shl(1) | u64::from(catalog_ready)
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
    bundled: Arc<BundledResolver>,
    // Keeps the background watcher thread alive; dropping it stops the watch.
    watch: Option<craft_font_catalog::Watch>,
    /// Owned repaint registration (standalone watched resolvers only):
    /// dropping the resolver releases exactly this ownership (GC-EMF-012 D2).
    #[cfg(not(target_arch = "wasm32"))]
    registration: Option<Registration>,
}

impl CatalogResolver {
    /// Starts (or joins) the catalog's background scan once; resolves before it lands
    /// simply fall through to the bundled faces.
    pub fn new() -> Self {
        let catalog = Arc::clone(Catalog::global());
        catalog.scan_in_background();
        #[cfg(not(target_arch = "wasm32"))]
        {
            METAFILE_SCAN_STARTED.store(true, std::sync::atomic::Ordering::Release);
            // GC-EMF-012A 2.2 / CR4-15: the first text request is what starts the
            // metafile catalog scan, so it (not plain context registration) starts
            // the readiness worker for the first-scan wake-up.
            ensure_readiness_poll();
        }
        Self {
            catalog,
            bundled: shared_bundled(),
            watch: None,
            #[cfg(not(target_arch = "wasm32"))]
            registration: None,
        }
    }

    /// Like `new`, plus the shared watcher: catalog changes and the first
    /// scan landing repaint every registered context. The returned resolver
    /// owns its repaint registration (GC-EMF-012 D2): dropping it releases
    /// exactly that ownership, never other owners' registrations for the
    /// same context. The watcher runs for the resolver's lifetime.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_repaint_watch(ctx: egui::Context) -> Self {
        let registration = register_context(&ctx);
        let mut resolver = Self::with_shared_watch_inner();
        resolver.registration = registration;
        resolver
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn with_shared_watch() -> Self {
        Self::with_shared_watch_inner()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn with_shared_watch_inner() -> Self {
        let mut resolver = Self::new();
        resolver.watch = Some(resolver.catalog.watch(Duration::from_secs(2), move |_| notify_contexts()));
        resolver
    }

    /// Whether the first catalog scan has landed (before that, resolves use the
    /// bundled faces without waiting for the scan).
    pub fn catalog_ready(&self) -> bool {
        self.catalog.is_ready()
    }

    fn load_face(&self, info: &FaceInfo, substituted: bool) -> Option<ResolvedFace> {
        load_catalog_face(&self.catalog, info, substituted)
    }
}

/// Loads one catalog face into the resolver's face shape and metrics.
fn load_catalog_face(catalog: &Catalog, info: &FaceInfo, substituted: bool) -> Option<ResolvedFace> {
    let data = catalog.load(info).ok()?;
    let identity = info.path.as_ref().map_or_else(|| info.family.clone(), |p| p.to_string_lossy().into_owned());
    let id = face_id(&[&identity, &info.style], data.index, &info.variations);
    let variations: Arc<[(u32, f32)]> = info.variations.iter().map(|(tag, v)| (u32::from_be_bytes(*tag), *v)).collect();
    ResolvedFace::from_bytes(id, data.bytes, data.index, variations, info.weight, info.italic).ok().map(|mut face| {
        face.substituted = substituted;
        face
    })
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
        let style = requested_style(request.weight, request.italic);
        if self.catalog.is_ready()
            && let Some((info, matched)) = self.catalog.resolve(named, &style)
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
        cache_revision(self.catalog.generation(), self.catalog.is_ready())
    }

    fn export_snapshot(&self) -> Option<Arc<dyn FontResolver>> {
        let ready = self.catalog.is_ready();
        let generation = cache_revision(self.catalog.generation(), ready);
        let bundled = Arc::clone(&self.bundled);
        let snapshot = if ready {
            ExportSnapshotResolver::catalog(Arc::clone(&self.catalog), self.catalog.faces(), bundled, generation)
        } else {
            ExportSnapshotResolver::bundled(bundled, generation)
        };
        Some(Arc::new(snapshot))
    }
}

/// Process-wide parsed bundled faces, shared by the screen resolver and per-export snapshots.
fn shared_bundled() -> Arc<BundledResolver> {
    static BUNDLED: std::sync::OnceLock<Arc<BundledResolver>> = std::sync::OnceLock::new();
    Arc::clone(BUNDLED.get_or_init(|| Arc::new(BundledResolver::embedded())))
}

fn norm_name(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn style_key(style: &str) -> String {
    let key = norm_name(style);
    if key.is_empty() { "regular".into() } else { key }
}

/// Immutable lookup index over one catalog face-metadata snapshot. It mirrors the catalog's
/// family/style selection over captured `FaceInfo`s so an export never consults a later
/// rescan/readiness state (CR4-22 R1). File bytes are still loaded lazily through the catalog.
struct CatalogSnapshotIndex {
    faces: Arc<[FaceInfo]>,
    by_family: HashMap<String, Vec<usize>>,
    alias_families: HashMap<String, String>,
    legacy: HashMap<String, Vec<(usize, String)>>,
    face_aliases: HashMap<String, usize>,
}

impl CatalogSnapshotIndex {
    fn build(faces: Arc<[FaceInfo]>) -> Self {
        let mut by_family: HashMap<String, Vec<usize>> = HashMap::new();
        let mut alias_families: HashMap<String, String> = HashMap::new();
        let mut legacy: HashMap<String, Vec<(usize, String)>> = HashMap::new();
        let mut face_aliases: HashMap<String, usize> = HashMap::new();
        for (i, info) in faces.iter().enumerate() {
            let family = info.family.to_ascii_lowercase();
            by_family.entry(family.clone()).or_default().push(i);
            for name in std::iter::once(info.family.as_str()).chain(info.localized_families.iter().map(|l| l.name.as_str())) {
                let key = norm_name(name);
                if !key.is_empty() {
                    alias_families.entry(key).or_insert_with(|| family.clone());
                }
            }
            if let (Some(legacy_family), Some(legacy_style)) = (&info.legacy_family, &info.legacy_style) {
                let family_key = norm_name(legacy_family);
                let style_key = style_key(legacy_style);
                if !family_key.is_empty() && !style_key.is_empty() {
                    legacy.entry(family_key).or_default().push((i, style_key));
                }
            }
            for name in [info.full_name.as_deref(), info.postscript_name.as_deref()].into_iter().flatten() {
                let key = norm_name(name);
                if !key.is_empty() {
                    face_aliases.entry(key).or_insert(i);
                }
            }
        }
        for list in by_family.values_mut() {
            list.sort_by(|&a, &b| {
                let (a, b) = (&faces[a], &faces[b]);
                a.width.total_cmp(&b.width).then(a.weight.total_cmp(&b.weight)).then(a.italic.cmp(&b.italic))
            });
        }
        Self { faces, by_family, alias_families, legacy, face_aliases }
    }

    fn pick_style(&self, faces: &[usize], style: &str) -> Option<(usize, Match)> {
        let key = style_key(style);
        if let Some(&i) = faces.iter().find(|&&i| norm_name(&self.faces[i].style) == key) {
            return Some((i, Match::Exact));
        }
        let (weight, italic, width) =
            (craft_font_catalog::style_weight(style), craft_font_catalog::style_italic(style), craft_font_catalog::style_width(style));
        faces
            .iter()
            .copied()
            .min_by(|&a, &b| {
                let score = |i: usize| {
                    let info = &self.faces[i];
                    ((info.weight - weight).abs() + if info.italic != italic { 1000.0 } else { 0.0 }, (info.width - width).abs())
                };
                let (a, b) = (score(a), score(b));
                a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
            })
            .map(|i| (i, Match::NearestStyle))
    }

    fn resolve(&self, name: &str, style: &str) -> Option<(FaceInfo, Match)> {
        let family_faces = self.by_family.get(&name.to_ascii_lowercase()).or_else(|| {
            let alias = norm_name(name);
            self.alias_families.get(&alias).and_then(|family| self.by_family.get(family))
        });
        if let Some(faces) = family_faces {
            return self.pick_style(faces, style).map(|(i, matched)| (self.faces[i].clone(), matched));
        }
        let alias = norm_name(name);
        if let Some(legacy) = self.legacy.get(&alias) {
            let key = style_key(style);
            if let Some((i, _)) = legacy.iter().find(|(_, style)| *style == key) {
                return Some((self.faces[*i].clone(), Match::Exact));
            }
            let faces: Vec<usize> = legacy.iter().map(|(i, _)| *i).collect();
            return self.pick_style(&faces, style).map(|(i, _)| (self.faces[i].clone(), Match::NearestStyle));
        }
        self.face_aliases.get(&alias).map(|&i| (self.faces[i].clone(), Match::Exact))
    }
}

/// Resolution state captured at the start of one export. `Bundled` never looks at the catalog
/// again; `Catalog` resolves only through the captured face metadata, so initial-scan readiness
/// and later rescans cannot change which faces this export selects (CR4-22 R1).
enum ExportSnapshotState {
    Bundled {
        bundled: Arc<BundledResolver>,
        generation: u64,
    },
    Catalog {
        catalog: Arc<Catalog>,
        faces: Arc<[FaceInfo]>,
        bundled: Arc<BundledResolver>,
        generation: u64,
        index: std::sync::OnceLock<Box<CatalogSnapshotIndex>>,
    },
}

/// An immutable per-export resolver. `wake` lazily starts the normal shared resolver (and its
/// background scan) on the first text resolution without blocking or changing this snapshot.
struct ExportSnapshotResolver {
    state: ExportSnapshotState,
    wake: Option<egui::Context>,
    awakened: std::sync::atomic::AtomicBool,
}

impl ExportSnapshotResolver {
    fn bundled(bundled: Arc<BundledResolver>, generation: u64) -> Self {
        Self { state: ExportSnapshotState::Bundled { bundled, generation }, wake: None, awakened: std::sync::atomic::AtomicBool::new(false) }
    }

    fn catalog(catalog: Arc<Catalog>, faces: Arc<[FaceInfo]>, bundled: Arc<BundledResolver>, generation: u64) -> Self {
        Self {
            state: ExportSnapshotState::Catalog { catalog, faces, bundled, generation, index: std::sync::OnceLock::new() },
            wake: None,
            awakened: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn with_wake(mut self, ctx: egui::Context) -> Self {
        self.wake = Some(ctx);
        self
    }

    /// Starts the shared scan on first text use, without waiting for it or consulting it.
    fn wake_scan(&self) {
        if let Some(ctx) = &self.wake
            && !self.awakened.swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            let _ = crate::floating_pictures::font_resolver(ctx);
        }
    }
}

impl FontResolver for ExportSnapshotResolver {
    fn resolve(&self, request: &FontRequest) -> Option<ResolvedFace> {
        self.wake_scan();
        match &self.state {
            ExportSnapshotState::Bundled { bundled, .. } => bundled.resolve(request),
            ExportSnapshotState::Catalog { catalog, faces, bundled, index, .. } => {
                let family = request.family.trim();
                let named = if family.is_empty() { "Arial" } else { family };
                let style = requested_style(request.weight, request.italic);
                let index = index.get_or_init(|| Box::new(CatalogSnapshotIndex::build(Arc::clone(faces))));
                if let Some((info, matched)) = index.resolve(named, &style)
                    && let Some(face) = load_catalog_face(catalog, &info, matched != Match::Exact)
                {
                    return Some(face);
                }
                bundled.resolve(request)
            }
        }
    }

    fn fallback_for(&self, ch: char, exclude: &[FaceId]) -> Option<ResolvedFace> {
        self.wake_scan();
        let (bundled, catalog, faces, index) = match &self.state {
            ExportSnapshotState::Bundled { bundled, .. } => return bundled.fallback_for(ch, exclude),
            ExportSnapshotState::Catalog { catalog, faces, bundled, index, .. } => (bundled, catalog, faces, index),
        };
        if let Some(face) = bundled.fallback_for(ch, exclude) {
            return Some(face);
        }
        let index = index.get_or_init(|| Box::new(CatalogSnapshotIndex::build(Arc::clone(faces))));
        for family in ["Arial", "DejaVu Sans", "Noto Sans", "Source Sans 3"] {
            if let Some((info, _)) = index.resolve(family, "Regular")
                && let Some(face) = load_catalog_face(catalog, &info, true)
                && !exclude.contains(&face.id)
                && glyph_present(&face, ch)
            {
                return Some(face);
            }
        }
        None
    }

    fn generation(&self) -> u64 {
        match &self.state {
            ExportSnapshotState::Bundled { generation, .. } | ExportSnapshotState::Catalog { generation, .. } => *generation,
        }
    }
}

/// The one process-wide catalog resolver (created once, `Catalog::global`
/// underneath). Its watcher thread captures no `egui::Context`: repaints go
/// through the registration registry below (GC-EMF-012 D).
#[cfg(not(target_arch = "wasm32"))]
static SHARED_RESOLVER: OnceLock<Mutex<Option<Arc<CatalogResolver>>>> = OnceLock::new();

/// Shared state behind every [`Registration`] handle for one context.
/// The context clone is native-only: wasm registrations are always
/// `None`, and nothing on wasm reads the slot (GC-EMF-012A).
pub(crate) struct RegistrationInner {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) ctx: std::sync::Mutex<Option<egui::Context>>,
    pub(crate) owners: std::sync::Mutex<usize>,
}

/// An owned repaint registration for one `egui::Context` (GC-EMF-012 D,
/// lifecycle corrected in GC-EMF-012A §2.1).
///
/// Ownership model: the shared catalog/resolver instance is process-wide
/// and immortal; the watcher thread belongs to it and captures nothing.
/// Each *registration* is owned by handles: a `SheetApp`, a standalone
/// watched `CatalogResolver`, or an explicit embedder handle. Cloning a
/// handle adds an owner; dropping one releases exactly that ownership —
/// never other owners'. When the last owner drops, the registration
/// deregisters itself (registry entry, context temp-data entry, and the
/// slot's strong `Context` clone are all released). The context's temp
/// data holds only an `Arc` to the inner state for dedup lookup, not an
/// owner count, so no Context → data → Registration → Context cycle can
/// keep a destroyed context alive once its last handle drops. There is
/// deliberately no force-release (`forget_context`): ordinary owner
/// drops are the only lifecycle, so one app disappearing can never
/// silence notifications for another app sharing its context.
pub(crate) struct Registration {
    pub(crate) inner: Arc<RegistrationInner>,
}

impl Clone for Registration {
    fn clone(&self) -> Self {
        *self.inner.owners.lock().unwrap_or_else(std::sync::PoisonError::into_inner) += 1;
        Self { inner: Arc::clone(&self.inner) }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // Serialize the final release with slot acquisition (CR2 F4): a
        // concurrent `with_repaint_watch` on a clone of the same context
        // must either retain the shared slot before the count drops to
        // zero, or observe no slot and install a fresh one; cleanup of
        // the old slot can then never remove the replacement.
        #[cfg(not(target_arch = "wasm32"))]
        let _lifecycle = registration_lifecycle_lock().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let last = {
            let mut owners = self.inner.owners.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            *owners = owners.saturating_sub(1);
            *owners == 0
        };
        if last {
            release_registration(&self.inner);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn registration_lifecycle_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

#[cfg(not(target_arch = "wasm32"))]
static CONTEXT_SLOTS: OnceLock<Mutex<Vec<Arc<RegistrationInner>>>> = OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
fn context_slots() -> &'static Mutex<Vec<Arc<RegistrationInner>>> {
    CONTEXT_SLOTS.get_or_init(|| Mutex::new(Vec::new()))
}

#[cfg(not(target_arch = "wasm32"))]
fn slot_id() -> egui::Id {
    egui::Id::unique("gridcraft.metafile_fonts.ctx_slot")
}

/// Registers `ctx` for repaint notifications and returns an owned handle
/// (GC-EMF-012 D). Deduplicated per context via its temp data: repeat
/// registrations share one inner state and each counts as an owner.
/// Dropping the last handle releases the registration completely.
/// A registration restarts the shared readiness poll only after the
/// metafile catalog scan has started and is still pending (GC-EMF-012A §2.2,
/// CR4-15), so an app that never renders metafile text starts no worker.
pub(crate) fn register_context(ctx: &egui::Context) -> Option<Registration> {
    register_context_inner(ctx)
}

#[cfg(not(target_arch = "wasm32"))]
fn register_context_inner(ctx: &egui::Context) -> Option<Registration> {
    // Acquisition and final release are one synchronized transition
    // (CR2 F4): if acquisition wins, the shared slot keeps its owner; if
    // final release won, the slot was removed and this registration gets
    // a fresh one whose cleanup cannot be confused with the old slot.
    let _lifecycle = registration_lifecycle_lock().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let existing = ctx.data_mut(|data| data.get_temp_mut_or_default::<Option<Arc<RegistrationInner>>>(slot_id()).clone());
    if let Some(inner) = existing {
        let acquired = {
            let mut owners = inner.owners.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if *owners == 0 {
                false
            } else {
                *owners = owners.saturating_add(1);
                true
            }
        };
        if acquired {
            *inner.ctx.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ctx.clone());
            // CR4-14: own the handle before optional background work, so an
            // interrupted acquisition can still release the added owner.
            let registration = Registration { inner };
            drop(_lifecycle);
            if readiness_scan_pending() {
                ensure_readiness_poll();
            }
            if Catalog::global().is_ready() {
                ctx.request_repaint();
            }
            return Some(registration);
        }
    }
    let inner = Arc::new(RegistrationInner { ctx: Mutex::new(Some(ctx.clone())), owners: Mutex::new(1) });
    ctx.data_mut(|data| data.insert_temp(slot_id(), Some(Arc::clone(&inner))));
    {
        let mut slots = context_slots().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        slots.retain(|s| s.ctx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some());
        slots.push(Arc::clone(&inner));
    }
    let registration = Registration { inner };
    drop(_lifecycle);
    // Late registrants on an already-ready catalog repaint immediately
    // (the first-scan poll may already have fired): generation sync on
    // the next paint would also cover it, this just wakes idle windows.
    // While the catalog is not ready and the metafile scan has started,
    // the shared readiness poll owns the eventual wake-up, however long
    // the scan takes (CR4-15: a blank app that never requests a text
    // metafile keeps registration without waking a poll forever).
    if readiness_scan_pending() {
        ensure_readiness_poll();
    }
    if Catalog::global().is_ready() {
        ctx.request_repaint();
    }
    Some(registration)
}

#[cfg(target_arch = "wasm32")]
fn register_context_inner(_ctx: &egui::Context) -> Option<Registration> {
    None
}

/// Last-owner cleanup: clear the slot's context, drop the context's
/// temp-data pointer and the registry entry. Idempotent.
fn release_registration(inner: &Arc<RegistrationInner>) {
    release_registration_inner(inner);
}

#[cfg(not(target_arch = "wasm32"))]
fn release_registration_inner(inner: &Arc<RegistrationInner>) {
    let ctx = inner.ctx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    if let Some(ctx) = ctx {
        ctx.data_mut(|data| {
            // Only remove the context's slot if it still points at this
            // registration: cleanup of an old slot must never remove a
            // replacement installed meanwhile.
            let current = data.get_temp_mut_or_default::<Option<Arc<RegistrationInner>>>(slot_id()).clone();
            if current.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, inner)) {
                data.remove_temp::<Option<Arc<RegistrationInner>>>(slot_id());
            }
        });
    }
    context_slots().lock().unwrap_or_else(std::sync::PoisonError::into_inner).retain(|s| !Arc::ptr_eq(s, inner));
}

#[cfg(target_arch = "wasm32")]
fn release_registration_inner(_inner: &Arc<RegistrationInner>) {}

/// Requests a repaint on every still-registered context, pruning slots
/// whose context was already released.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn notify_contexts() {
    notify_contexts_inner();
}

#[cfg(not(target_arch = "wasm32"))]
fn notify_contexts_inner() {
    let slots: Vec<Arc<RegistrationInner>> = {
        let mut slots = context_slots().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        slots.retain(|s| s.ctx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some());
        slots.clone()
    };
    for slot in slots {
        if let Some(ctx) = slot.ctx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone() {
            ctx.request_repaint();
        }
    }
}

/// Whether any context is currently registered (first-scan poll exit).
#[cfg(not(target_arch = "wasm32"))]
fn any_context_registered() -> bool {
    let mut slots = context_slots().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    slots.retain(|s| s.ctx.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some());
    !slots.is_empty()
}

/// The one readiness worker for the catalog's first scan (GC-EMF-012A
/// §2.2): wakes every registered context once the scan lands, however
/// long it takes (no fixed cutoff), and stops when nobody is registered.
/// Every registration re-ensures it while the catalog is not ready, so a
/// late owner registering after an earlier poll already stopped (all
/// previous owners gone before readiness) still gets its wake-up — the
/// lost-wakeup race is closed by rechecking readiness/audience under
/// the running lock after clearing it (see `worker`). At most one
/// worker runs at a time; `ensure` is idempotent. Readiness, audience
/// and the ready callback are injected so tests drive the exact
/// stop-then-register-then-ready sequence deterministically.
#[cfg(not(target_arch = "wasm32"))]
type ReadinessWorker = Box<dyn FnOnce() + Send + 'static>;

#[cfg(not(target_arch = "wasm32"))]
type ReadinessSpawn = dyn Fn(ReadinessWorker) -> std::io::Result<std::thread::JoinHandle<()>> + Send + Sync;

#[cfg(not(target_arch = "wasm32"))]
struct ReadinessCoordinator {
    running: Mutex<bool>,
    workers_spawned: std::sync::atomic::AtomicUsize,
    is_ready: Arc<dyn Fn() -> bool + Send + Sync>,
    has_audience: Arc<dyn Fn() -> bool + Send + Sync>,
    on_ready: Arc<dyn Fn() + Send + Sync>,
    spawn: Arc<ReadinessSpawn>,
    interval: Duration,
}

#[cfg(not(target_arch = "wasm32"))]
impl ReadinessCoordinator {
    fn new(
        is_ready: Arc<dyn Fn() -> bool + Send + Sync>,
        has_audience: Arc<dyn Fn() -> bool + Send + Sync>,
        on_ready: Arc<dyn Fn() + Send + Sync>,
        interval: Duration,
    ) -> Self {
        Self {
            running: Mutex::new(false),
            workers_spawned: std::sync::atomic::AtomicUsize::new(0),
            is_ready,
            has_audience,
            on_ready,
            spawn: Arc::new(|task| std::thread::Builder::new().name("metafile-fonts-ready".into()).spawn(task)),
            interval,
        }
    }

    #[cfg(test)]
    fn with_spawner(mut self, spawn: impl Fn(ReadinessWorker) -> std::io::Result<std::thread::JoinHandle<()>> + Send + Sync + 'static) -> Self {
        self.spawn = Arc::new(spawn);
        self
    }

    #[cfg(test)]
    fn is_running(&self) -> bool {
        *self.running.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(test)]
    fn workers_spawned(&self) -> usize {
        self.workers_spawned.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Starts the worker unless one is already running or the catalog is
    /// already ready (registrants repaint immediately in that case).
    /// Thread creation is fallible (CR4-14): on refusal the running guard is
    /// restored so a later registration can retry, and no panic reaches the UI.
    fn ensure(self: &Arc<Self>) {
        {
            let mut running = self.running.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if *running || (self.is_ready)() {
                return;
            }
            *running = true;
        }
        let this = Arc::clone(self);
        let task: ReadinessWorker = Box::new(move || this.worker());
        match (self.spawn)(task) {
            Ok(_handle) => {
                self.workers_spawned.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            Err(error) => {
                log::warn!("metafile font readiness worker did not start: {error}");
                *self.running.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = false;
            }
        }
    }

    fn worker(self: &Arc<Self>) {
        loop {
            if (self.is_ready)() {
                *self.running.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = false;
                (self.on_ready)();
                return;
            }
            if !(self.has_audience)() {
                let mut running = self.running.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                *running = false;
                // Lost-wakeup guard: a registration landing between the
                // audience check above and clearing `running` saw
                // running=true and spawned nothing. Recheck under the
                // lock and keep working as the same single worker.
                if (self.is_ready)() || (self.has_audience)() {
                    *running = true;
                    drop(running);
                    continue;
                }
                return;
            }
            std::thread::sleep(self.interval);
        }
    }
}

/// The process-wide readiness coordinator over the real catalog/registry.
#[cfg(not(target_arch = "wasm32"))]
fn shared_readiness_coordinator() -> Arc<ReadinessCoordinator> {
    static COORDINATOR: OnceLock<Arc<ReadinessCoordinator>> = OnceLock::new();
    COORDINATOR
        .get_or_init(|| {
            Arc::new(ReadinessCoordinator::new(
                Arc::new(|| Catalog::global().is_ready()),
                Arc::new(any_context_registered),
                Arc::new(notify_contexts),
                Duration::from_millis(200),
            ))
        })
        .clone()
}

/// A registration restarts the readiness poll only once the metafile catalog scan has started
/// and has not locked in readiness yet (CR4-15); a blank workbook that never renders metafile
/// text must not start a poll worker.
#[cfg(not(target_arch = "wasm32"))]
fn should_ensure_readiness_poll(scan_started: bool, ready: bool) -> bool {
    scan_started && !ready
}

/// Whether the metafile catalog scan has been started and has not yet landed.
#[cfg(not(target_arch = "wasm32"))]
fn readiness_scan_pending() -> bool {
    should_ensure_readiness_poll(METAFILE_SCAN_STARTED.load(std::sync::atomic::Ordering::Acquire), Catalog::global().is_ready())
}

#[cfg(not(target_arch = "wasm32"))]
static METAFILE_SCAN_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(not(target_arch = "wasm32"))]
fn ensure_readiness_poll() {
    shared_readiness_coordinator().ensure();
}

/// The shared native resolver for `ctx` (created once per process).
///
/// The floating-picture path *borrows* the caller's registration
/// (GC-EMF-012A §2.1): it registers `ctx` so dedup/repaint-if-ready and
/// the readiness poll are engaged, then drops its handle immediately —
/// ownership stays with the `SheetApp` (or standalone watched resolver)
/// that registered the context for real. Nothing is retained globally
/// until a forced forget, and no destroyed context can be kept alive by
/// this path: with no other owner the registration releases at once.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn shared_catalog_resolver(ctx: &egui::Context) -> Arc<CatalogResolver> {
    drop(register_context(ctx));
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

    fn export_snapshot(&self) -> Option<Arc<dyn FontResolver>> {
        if let Some(existing) = crate::floating_pictures::peek_font_resolver(&self.ctx) {
            return existing.export_snapshot();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Capture the catalogue state without starting or waiting for its first scan.
            let catalog = Arc::clone(Catalog::global());
            let ready = catalog.is_ready();
            let generation = cache_revision(catalog.generation(), ready);
            let bundled = shared_bundled();
            let snapshot = if ready {
                ExportSnapshotResolver::catalog(catalog.clone(), catalog.faces(), bundled, generation)
            } else {
                ExportSnapshotResolver::bundled(bundled, generation)
            };
            Some(Arc::new(snapshot.with_wake(self.ctx.clone())))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let bundled = shared_bundled();
            Some(Arc::new(ExportSnapshotResolver::bundled(bundled, 0).with_wake(self.ctx.clone())))
        }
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

/// Test helper: wait out any in-flight notification snapshot holding an
/// `Arc<RegistrationInner>` before asserting that the allocation is freed
/// (CR2 F6). A new notification after this point finds no context.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn wait_until_released(weak: &std::sync::Weak<RegistrationInner>) {
    let deadline = crate::monotonic_ms() + 5_000.0;
    while weak.upgrade().is_some() {
        assert!(crate::monotonic_ms() < deadline, "registration allocation was not released");
        std::thread::sleep(Duration::from_millis(2));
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

    /// GC-EMF-012 D2: a standalone watched resolver owns its registration;
    /// dropping it releases the registration allocation completely (no
    /// strong Context left in the global registry), without needing any
    /// manual forget call.
    #[cfg(not(target_arch = "wasm32"))]
    fn repaint_delay(ctx: &egui::Context) -> Duration {
        let mut out = ctx.run_ui(Default::default(), |_| {});
        let delay = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).unwrap_or(Duration::MAX);
        out.textures_delta.clear();
        delay
    }

    /// Run empty frames until the context stops asking for immediate repaints
    /// on its own (fresh contexts do so for their first layout passes).
    #[cfg(not(target_arch = "wasm32"))]
    fn settle(ctx: &egui::Context) {
        for _ in 0..16 {
            if repaint_delay(ctx) != Duration::ZERO {
                return;
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn standalone_watched_resolver_releases_registration_on_drop() {
        let ctx = egui::Context::default();
        let resolver = CatalogResolver::with_repaint_watch(ctx.clone());
        let weak = resolver.registration.as_ref().map(|r| std::sync::Arc::downgrade(&r.inner)).expect("watched resolver owns a registration");
        assert!(weak.upgrade().is_some(), "registration alive while the resolver lives");
        drop(resolver);
        wait_until_released(&weak);
        settle(&ctx);
        notify_contexts();
        assert_ne!(repaint_delay(&ctx), Duration::ZERO, "a new notification no longer finds the context");
        drop(ctx);
    }

    /// CR2 F4 / CR3-06: final owner release and a concurrent acquisition on
    /// the same cloned context are one synchronized transition: whichever
    /// wins, the surviving registration keeps receiving notifications and
    /// old cleanup never clears the replacement slot.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn concurrent_final_release_and_acquisition_keep_the_surviving_registration() {
        use std::sync::Barrier;
        for _ in 0..32 {
            let ctx = egui::Context::default();
            let first = crate::metafile_fonts::register_context(&ctx).expect("registration");
            let barrier = Arc::new(Barrier::new(2));
            let other = Arc::clone(&barrier);
            let thread = std::thread::spawn(move || {
                other.wait();
                drop(first);
            });
            barrier.wait();
            let second = crate::metafile_fonts::register_context(&ctx).expect("acquisition or replacement");
            thread.join().expect("release thread");
            let second_weak = Arc::downgrade(&second.inner);
            settle(&ctx);
            notify_contexts();
            assert_eq!(repaint_delay(&ctx), Duration::ZERO, "surviving owner still receives notifications");
            drop(second);
            wait_until_released(&second_weak);
            settle(&ctx);
            notify_contexts();
            assert_ne!(repaint_delay(&ctx), Duration::ZERO, "new notification finds no registration after final release");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn watched_resolver_after_final_release_registers_a_fresh_slot() {
        let ctx = egui::Context::default();
        let first = CatalogResolver::with_repaint_watch(ctx.clone());
        let first_inner = Arc::clone(&first.registration.as_ref().expect("registration").inner);
        let first_weak = Arc::downgrade(&first_inner);
        drop(first_inner);
        drop(first);
        wait_until_released(&first_weak);
        let second = CatalogResolver::with_repaint_watch(ctx.clone());
        assert!(first_weak.upgrade().is_none(), "a fresh registration replaces the released slot");
        let second_weak = Arc::downgrade(&second.registration.as_ref().expect("registration").inner);
        settle(&ctx);
        notify_contexts();
        assert_eq!(repaint_delay(&ctx), Duration::ZERO, "replacement registration receives notifications");
        drop(second);
        wait_until_released(&second_weak);
    }

    /// GC-EMF-012A §2.2: the shared readiness worker stops when the last
    /// owner disappears before the catalog is ready, and a later
    /// registration restarts it (exactly one worker at a time, no fixed
    /// cutoff), so the late owner still gets its wake-up when the scan
    /// lands. Readiness/audience are injected atomics — deterministic,
    /// no dependence on the real catalog state.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn readiness_poll_restarts_for_a_late_owner() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let ready = Arc::new(AtomicBool::new(false));
        let audience = Arc::new(AtomicBool::new(true));
        let notified = Arc::new(AtomicUsize::new(0));
        let coordinator = Arc::new(ReadinessCoordinator::new(
            {
                let ready = Arc::clone(&ready);
                Arc::new(move || ready.load(Ordering::SeqCst))
            },
            {
                let audience = Arc::clone(&audience);
                Arc::new(move || audience.load(Ordering::SeqCst))
            },
            {
                let notified = Arc::clone(&notified);
                Arc::new(move || {
                    notified.fetch_add(1, Ordering::SeqCst);
                })
            },
            Duration::from_millis(10),
        ));
        let wait_until = |cond: &dyn Fn() -> bool, what: &str| {
            let deadline = crate::monotonic_ms() + 5_000.0;
            while !cond() {
                assert!(crate::monotonic_ms() < deadline, "timed out waiting for {what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        // First owner: poll starts; a second ensure spawns nothing more.
        coordinator.ensure();
        assert!(coordinator.is_running(), "worker running for the first owner");
        coordinator.ensure();
        assert_eq!(coordinator.workers_spawned(), 1, "at most one shared worker");
        // All owners gone before readiness: the poll stops on its own.
        audience.store(false, Ordering::SeqCst);
        wait_until(&|| !coordinator.is_running(), "worker to stop without an audience");
        assert_eq!(notified.load(Ordering::SeqCst), 0, "no wake-up fired before readiness");
        // A new owner registers before the scan lands: registration
        // re-ensures the poll (production path: register_context).
        audience.store(true, Ordering::SeqCst);
        coordinator.ensure();
        assert!(coordinator.is_running(), "worker restarted for the late owner");
        assert_eq!(coordinator.workers_spawned(), 2, "exactly one restarted worker");
        // The scan lands: the late owner is notified and the worker stops.
        ready.store(true, Ordering::SeqCst);
        wait_until(&|| notified.load(Ordering::SeqCst) >= 1 && !coordinator.is_running(), "late owner wake-up");
    }

    #[test]
    fn requested_style_preserves_weight_and_italic() {
        assert_eq!(requested_style(400, false), "Regular", "weight 400 still selects Regular");
        assert_eq!(requested_style(0, false), "Regular");
        assert_eq!(requested_style(500, false), "Medium", "weight 500 asks for Medium, not Regular");
        assert_eq!(requested_style(400, true), "Italic");
        assert_eq!(requested_style(500, true), "Medium Italic");
        assert_eq!(requested_style(650, false), "Bold");
        assert_eq!(requested_style(700, true), "Bold Italic");
        assert_eq!(requested_style(600, false), "Semi Bold");
        assert_eq!(requested_style(300, false), "Light");
        assert_eq!(requested_style(900, false), "Black");
    }

    #[test]
    fn cache_revision_separates_readiness_and_generation() {
        assert_ne!(cache_revision(1, false), cache_revision(1, true), "readiness at one generation is distinct");
        assert_ne!(cache_revision(1, true), cache_revision(2, true), "later catalog generations move the revision");
        assert_eq!(cache_revision(2, false), cache_revision(2, false), "same state is stable");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn catalog_export_snapshot_freezes_bundled_or_native_behaviour() {
        use craft_font_catalog::{Limits, Os, Source};
        let env = craft_font_catalog::FontEnv { os: Os::None, ..Default::default() };
        let catalog = Arc::new(Catalog::new(env).with_font_service(false));
        let added = catalog
            .add_bytes(epaint_default_fonts::UBUNTU_LIGHT.to_vec(), Source::User, &Limits::default())
            .expect("Ubuntu bytes parsed by the catalog");
        assert!(added.iter().any(|face| face.family == "Ubuntu"), "premise: Ubuntu face added: {added:?}");
        let resolver = CatalogResolver { catalog: Arc::clone(&catalog), bundled: shared_bundled(), watch: None, registration: None };
        assert!(!catalog.is_ready(), "premise: first scan has not started");
        let request = FontRequest { family: "Ubuntu", weight: 700, italic: true, charset: 1 };
        let bundled_snapshot = resolver.export_snapshot().expect("bundled snapshot");
        let bundled_face = bundled_snapshot.resolve(&request).expect("bundled resolves");
        assert!(!bundled_face.substituted, "bundled resolver treats a family hit as non-substituted");

        // Simulate the first scan landing: the next snapshot resolves natively, while the old
        // snapshot keeps the bundled behaviour it captured (not merely its generation number).
        let _ = catalog.faces();
        assert!(catalog.is_ready(), "premise: catalog ready after its first scan");
        let native_snapshot = resolver.export_snapshot().expect("native snapshot");
        let native_face = native_snapshot.resolve(&request).expect("native resolves");
        assert!(native_face.substituted, "native catalog resolved the request by nearest style");
        let still_bundled = bundled_snapshot.resolve(&request).expect("old snapshot still resolves");
        assert!(!still_bundled.substituted, "snapshot created before readiness keeps bundled behaviour");
        assert_eq!(still_bundled.id, bundled_face.id);
        assert_ne!(bundled_snapshot.generation(), native_snapshot.generation(), "snapshots keep their export revision");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn readiness_poll_needs_the_metafile_scan_started_and_pending() {
        assert!(!should_ensure_readiness_poll(false, false), "registration before any text request starts nothing");
        assert!(!should_ensure_readiness_poll(false, true));
        assert!(should_ensure_readiness_poll(true, false), "pending scan after a text request keeps the poll");
        assert!(!should_ensure_readiness_poll(true, true), "ready catalog needs no poll");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn readiness_spawn_failure_restores_the_guard_and_allows_retry() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let ready = Arc::new(AtomicBool::new(false));
        let audience = Arc::new(AtomicBool::new(true));
        let notified = Arc::new(AtomicUsize::new(0));
        let attempts = Arc::new(AtomicUsize::new(0));
        let coordinator = Arc::new(
            ReadinessCoordinator::new(
                {
                    let ready = Arc::clone(&ready);
                    Arc::new(move || ready.load(Ordering::SeqCst))
                },
                {
                    let audience = Arc::clone(&audience);
                    Arc::new(move || audience.load(Ordering::SeqCst))
                },
                {
                    let notified = Arc::clone(&notified);
                    Arc::new(move || {
                        notified.fetch_add(1, Ordering::SeqCst);
                    })
                },
                Duration::from_millis(10),
            )
            .with_spawner({
                let attempts = Arc::clone(&attempts);
                move |task| {
                    if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                        Err(std::io::Error::other("thread refused"))
                    } else {
                        std::thread::Builder::new().spawn(task)
                    }
                }
            }),
        );
        coordinator.ensure();
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert!(!coordinator.is_running(), "failed spawn restores the running guard");
        assert_eq!(coordinator.workers_spawned(), 0, "a refused spawn creates no worker");
        coordinator.ensure();
        assert_eq!(attempts.load(Ordering::SeqCst), 2, "a later ensure retries the spawn");
        assert!(coordinator.is_running(), "successful retry keeps the one-worker guard");
        assert_eq!(coordinator.workers_spawned(), 1);
        ready.store(true, Ordering::SeqCst);
        let deadline = crate::monotonic_ms() + 5_000.0;
        while notified.load(Ordering::SeqCst) == 0 {
            assert!(crate::monotonic_ms() < deadline, "timed out waiting for the retried worker");
            std::thread::sleep(Duration::from_millis(5));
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
