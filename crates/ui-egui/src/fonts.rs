//! The fonts installed on the machine, so the font list can offer them and cells can render with
//! them (#4).
//!
//! egui has no font discovery of its own and panics when asked for a family that was never bound
//! to font data. So we do both halves: scan the platform's font folders for family names (a read
//! of each font file's `name` table — damaged or unreadable files yield nothing, never a panic),
//! and bind the files a workbook actually uses into the families
//! [`theme::font_definitions`](crate::theme::font_definitions) assembles.
//!
//! Native only: on wasm there are no system fonts, every function here reports "nothing", and the
//! font list is the standard [`crate::ribbon::FONTS`] set.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::OnceLock;

/// A font file is skipped by the scan past this size: a catalog only needs each face's name, and a
/// damaged or enormous file must not turn startup into a long read.
#[cfg(not(target_arch = "wasm32"))]
const MAX_FONT_FILE: u64 = 64 << 20;

/// Reads a font file of at most [`MAX_FONT_FILE`] bytes, even when it grows after it was found.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_font(path: &std::path::Path) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_FONT_FILE {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_FONT_FILE + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_FONT_FILE).then_some(bytes)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn read_font(_path: &std::path::Path) -> Option<Vec<u8>> {
    None
}

/// A face keeps at most this many family names, so a hostile `name` table can't grow the catalog.
#[cfg(not(target_arch = "wasm32"))]
const MAX_FAMILY_NAMES: usize = 16;

/// The relative width of a font face, from OpenType OS/2.usWidthClass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontWidth {
    UltraCondensed,
    ExtraCondensed,
    Condensed,
    SemiCondensed,
    Normal,
    SemiExpanded,
    Expanded,
    ExtraExpanded,
    UltraExpanded,
    Unknown,
}

/// Raw font attributes read from OpenType tables.
///
/// Keep the source values intact so font selection can interpret them
/// independently of the discovery process.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FontMetadata {
    /// OS/2 usWeightClass (typically 100–900).
    pub os2_weight_class: Option<u16>,
    /// OS/2 usWidthClass (1–9).
    pub os2_width_class: Option<u16>,
    /// Raw OS/2 fsSelection flags.
    pub os2_selection: Option<u16>,
    /// Raw head.macStyle flags.
    pub head_mac_style: Option<u16>,
    /// post.italicAngle, in degrees.
    pub post_italic_angle: Option<f32>,
}

/// One face of one installed font file.
#[derive(Clone, Debug)]
pub struct Face {
    /// Typographic family name, e.g. `"Segoe UI"` (the English one when the font has it): what the
    /// font list shows.
    pub family: String,
    /// Every family name the face carries, `family` first, then each language's typographic and
    /// legacy family names (`"Malgun Gothic"`, `"맑은 고딕"`). A workbook may name the font by any of
    /// them: Korean Excel saves `맑은 고딕` (#1898).
    pub names: Vec<String>,
    /// Descriptive subfamily name from the font, e.g. "Regular", "Light" or "Bold".
    /// This is for display only; weight and italic are derived from OpenType metadata.
    pub style: String,
    /// The file the face lives in.
    pub path: PathBuf,
    /// Face index within the file (collections hold several, e.g. a family's Regular and Bold).
    pub index: u32,
    /// Numeric weight from OpenType OS/2.usWeightClass (400 = regular).
    pub weight: f32,
    /// Whether OpenType metadata marks the face italic or oblique.
    pub italic: bool,
    /// Width classification from the OpenType OS/2 table.
    pub width: FontWidth,
    /// Raw attributes extracted from the font's OpenType tables.
    pub metadata: FontMetadata,
}

/// The font folders of the platform (the system's and the user's). Empty on wasm.
pub fn system_font_dirs() -> Vec<PathBuf> {
    #[cfg(target_arch = "wasm32")]
    {
        Vec::new()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut dirs: Vec<PathBuf> = Vec::new();
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
        if cfg!(target_os = "macos") {
            dirs.extend(["/System/Library/Fonts", "/System/Library/Fonts/Supplemental", "/Library/Fonts"].map(Into::into));
            if let Some(h) = &home {
                dirs.push(h.join("Library/Fonts"));
            }
        } else if cfg!(windows) {
            let root = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
            dirs.push(root.join("Fonts"));
            if let Some(l) = std::env::var_os("LOCALAPPDATA") {
                dirs.push(PathBuf::from(l).join("Microsoft\\Windows\\Fonts"));
            }
        } else {
            dirs.extend(["/usr/share/fonts", "/usr/local/share/fonts", "/usr/share/fonts/TTF"].map(Into::into));
            if let Some(h) = &home {
                dirs.push(h.join(".fonts"));
                dirs.push(h.join(".local/share/fonts"));
            }
        }
        dirs
    }
}

impl Face {
    /// Whether the face goes by `name` in any language.
    pub fn answers_to(&self, name: &str) -> bool {
        self.names.iter().any(|n| n.eq_ignore_ascii_case(name))
    }
}

/// Width classification from OpenType OS/2.usWidthClass.
#[cfg(not(target_arch = "wasm32"))]
fn width_class(class: u16) -> FontWidth {
    match class {
        1 => FontWidth::UltraCondensed,
        2 => FontWidth::ExtraCondensed,
        3 => FontWidth::Condensed,
        4 => FontWidth::SemiCondensed,
        5 => FontWidth::Normal,
        6 => FontWidth::SemiExpanded,
        7 => FontWidth::Expanded,
        8 => FontWidth::ExtraExpanded,
        9 => FontWidth::UltraExpanded,
        _ => FontWidth::Unknown,
    }
}

/// Interpret OS/2 weight, falling back to the head table's Bold flag.
#[cfg(not(target_arch = "wasm32"))]
fn metadata_weight(metadata: &FontMetadata) -> f32 {
    metadata
        .os2_weight_class
        .filter(|&weight| (1..=1000).contains(&weight))
        .map(f32::from)
        .unwrap_or_else(|| {
            if metadata.head_mac_style.map_or(false, |flags| flags & 0x0001 != 0) {
                700.0
            } else {
                400.0
            }
        })
}

/// Interpret OS/2 italic/oblique flags, falling back to head.macStyle.
#[cfg(not(target_arch = "wasm32"))]
fn metadata_italic(metadata: &FontMetadata) -> bool {
    metadata.os2_selection.map_or_else(
        || metadata.head_mac_style.map_or(false, |flags| flags & 0x0002 != 0),
        |flags| flags & (0x0001 | 0x0200) != 0,
    )
}

/// Interpret OS/2 width class. There is no reliable head-table fallback.
#[cfg(not(target_arch = "wasm32"))]
fn metadata_width(metadata: &FontMetadata) -> FontWidth {
    metadata.os2_width_class.map(width_class).unwrap_or(FontWidth::Unknown)
}

/// Metadata discovered for one face in a font file.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
struct ScannedFace {
    index: u32,
    family: String,
    names: Vec<String>,
    style: String,
    weight: f32,
    italic: bool,
    width: FontWidth,
    metadata: FontMetadata,
}

/// Every face in `data`. Damaged data yields nothing, never a panic.
#[cfg(not(target_arch = "wasm32"))]
fn file_faces(data: &[u8]) -> Vec<ScannedFace> {
    use skrifa::raw::{FileRef, TableProvider};
    use skrifa::{MetadataProvider, string::StringId};

    let count = match FileRef::new(data) {
        Ok(FileRef::Font(_)) => 1,
        Ok(FileRef::Collection(c)) => c.len(),
        Err(_) => return Vec::new(),
    };

    let name = |f: &skrifa::FontRef<'_>, ids: &[StringId]| -> Option<String> {
        ids.iter().find_map(|id| {
            f.localized_strings(*id)
                .english_or_first()
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty())
        })
    };

    let family_ids = [StringId::TYPOGRAPHIC_FAMILY_NAME, StringId::FAMILY_NAME];

    (0..count)
        .filter_map(|i| {
            let f = skrifa::FontRef::from_index(data, i).ok()?;
            let family = name(&f, &family_ids)?;

            let mut names = vec![family.clone()];
            for s in family_ids.iter().flat_map(|id| f.localized_strings(*id)) {
                if names.len() >= MAX_FAMILY_NAMES {
                    break;
                }
                let s = s.to_string();
                if !s.is_empty() && !names.iter().any(|n| n.eq_ignore_ascii_case(&s)) {
                    names.push(s);
                }
            }

            let style = name(
                &f,
                &[StringId::TYPOGRAPHIC_SUBFAMILY_NAME, StringId::SUBFAMILY_NAME],
            )
            .unwrap_or_else(|| "Regular".into());

            let os2 = f.os2().ok();
            let head = f.head().ok();
            let post = f.post().ok();

            let metadata = FontMetadata {
                os2_weight_class: os2.as_ref().map(|table| table.us_weight_class()),
                os2_width_class: os2.as_ref().map(|table| table.us_width_class()),
                os2_selection: os2.as_ref().and_then(|table| {
                    let bytes = table
                        .offset_data()
                        .read_array::<u8>(table.fs_selection_byte_range())
                        .ok()?;
                    let bytes: [u8; 2] = bytes.try_into().ok()?;
                    Some(u16::from_be_bytes(bytes))
                }),
                head_mac_style: head.as_ref().and_then(|table| {
                    let bytes = table
                        .offset_data()
                        .read_array::<u8>(table.mac_style_byte_range())
                        .ok()?;
                    let bytes: [u8; 2] = bytes.try_into().ok()?;
                    Some(u16::from_be_bytes(bytes))
                }),
                post_italic_angle: post
                    .as_ref()
                    .map(|table| table.italic_angle().to_f64() as f32),
            };

            let weight = metadata_weight(&metadata);
            let italic = metadata_italic(&metadata);
            let width = metadata_width(&metadata);

            Some(ScannedFace {
                index: i,
                family,
                names,
                style,
                weight,
                italic,
                width,
                metadata,
            })
        })
        .collect()
}

/// Catalog every face under `dirs`, recursing into subfolders. A folder reached twice (through a
/// symlink) is read once, so a link back to a parent ends the walk.
#[cfg(not(target_arch = "wasm32"))]
pub fn scan_dirs(dirs: &[PathBuf]) -> Vec<Face> {
    let mut out: Vec<Face> = Vec::new();
    let mut stack: Vec<PathBuf> = dirs.to_vec();
    let mut seen_dirs: HashSet<PathBuf> = HashSet::new();
    while let Some(dir) = stack.pop() {
        let key = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !seen_dirs.insert(key) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let is_font = path
                .extension()
                .and_then(std::ffi::OsStr::to_str)
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc" | "otc"));
            if !is_font || std::fs::metadata(&path).map(|m| m.len() > MAX_FONT_FILE).unwrap_or(true) {
                continue;
            }
            let Some(data) = read_font(&path) else { continue };
            for face in file_faces(&data) {
                out.push(Face {
                    family: face.family,
                    names: face.names,
                    style: face.style,
                    path: path.clone(),
                    index: face.index,
                    weight: face.weight,
                    italic: face.italic,
                    width: face.width,
                    metadata: face.metadata,
                });
            }
        }
    }
    out
}

#[cfg(target_arch = "wasm32")]
pub fn scan_dirs(_dirs: &[PathBuf]) -> Vec<Face> {
    Vec::new()
}

static CATALOG: OnceLock<Vec<Face>> = OnceLock::new();

/// The catalog of installed faces, scanned on first use. Blocks until the scan finishes.
pub fn catalog() -> &'static [Face] {
    CATALOG.get_or_init(|| scan_dirs(&system_font_dirs()))
}

/// The catalog if the scan has finished, else `None` — never blocks, for use while painting.
fn catalog_now() -> Option<&'static [Face]> {
    CATALOG.get().map(Vec::as_slice)
}

/// Start cataloging the installed fonts on a background thread, so the first frame doesn't wait for
/// it. A no-op on wasm and after the scan has started.
pub fn start_scan() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        #[cfg(not(target_arch = "wasm32"))]
        if CATALOG.get().is_none() {
            // A failed spawn leaves the scan to the first blocking lookup.
            let _ = std::thread::Builder::new().name("font-scan".into()).spawn(|| {
                catalog();
            });
        }
    });
}

/// Whether the background scan has finished.
pub fn scan_done() -> bool {
    CATALOG.get().is_some()
}

/// The faces of one installed family, by any of its names, regular-weight first (the order roles
/// pick from).
pub fn faces_of(family: &str) -> Vec<Face> {
    catalog_now().map(|cat| faces_named(cat, family)).unwrap_or_default()
}

/// The faces in `cat` that go by `wanted`. When two families claim one name the winner is fixed,
/// not left to the scan's directory order: a family whose own (English) name it is wins, else the
/// family of the first claiming face by path and index. Only the faces that carry the name are
/// kept, so a legacy name (`"Arial Black"`, name ID 1) picks its own face out of its family.
fn faces_named(cat: &[Face], wanted: &str) -> Vec<Face> {
    let mut v: Vec<Face> = if cat.iter().any(|f| f.family.eq_ignore_ascii_case(wanted)) {
        cat.iter().filter(|f| f.family.eq_ignore_ascii_case(wanted)).cloned().collect()
    } else {
        let owner = cat.iter().filter(|f| f.answers_to(wanted)).min_by(|a, b| a.path.cmp(&b.path).then(a.index.cmp(&b.index)));
        match owner {
            Some(o) => cat.iter().filter(|f| f.family.eq_ignore_ascii_case(&o.family) && f.answers_to(wanted)).cloned().collect(),
            None => Vec::new(),
        }
    };
    v.sort_by(|a, b| a.weight.total_cmp(&b.weight).then(a.italic.cmp(&b.italic)).then(a.index.cmp(&b.index)));
    v
}

/// The subset of `names` that is installed, sorted and deduped. These are the families whose files
/// get bound for a workbook, under the name the workbook uses: that is the name
/// [`cell_family`](crate::theme::cell_family) looks up, so `맑은 고딕` binds as `맑은 고딕`, not as
/// the catalog's `Malgun Gothic`.
pub fn installed_among(names: &[String]) -> Vec<String> {
    catalog_now().map(|cat| installed_in(cat, names)).unwrap_or_default()
}

/// [`installed_among`] over a given catalog. Names dedupe exactly, not case-folded: a role key is
/// built from the cell's exact string, so `Calibri` and `calibri` each need their own binding (the
/// font data behind them is shared, see [`face_key`]).
fn installed_in(cat: &[Face], names: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for wanted in names {
        if seen.insert(wanted.as_str()) && cat.iter().any(|f| f.answers_to(wanted)) {
            out.push(wanted.clone());
        }
    }
    out.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)));
    out
}

/// The font list a combo box shows: the standard [`crate::ribbon::FONTS`] names first (what Excel
/// offers, and what we substitute), then every other installed family A–Z. Never blocks: until the
/// background scan finishes it returns just the standard names.
pub fn families() -> Vec<String> {
    let mut out: Vec<String> = crate::ribbon::FONTS.iter().map(|s| s.to_string()).collect();
    let Some(cat) = catalog_now() else { return out };
    let mut seen: HashSet<String> = out.iter().map(|s| s.to_lowercase()).collect();
    let mut installed: Vec<String> = cat.iter().map(|f| f.family.clone()).collect();
    installed.sort_by_key(|a| a.to_lowercase());
    installed.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    for f in installed {
        if seen.insert(f.to_lowercase()) {
            out.push(f);
        }
    }
    out
}

/// The egui family name for one role of one family: `fnt:{family}:{b|n}{i|n}`.
pub fn role_key(family: &str, bold: bool, italic: bool) -> String {
    format!("fnt:{family}:{}{}", if bold { 'b' } else { 'n' }, if italic { 'i' } else { 'n' })
}

/// The face to use for a role, or `None` when the family has no faces. Missing bold/italic faces
/// fall back to the family's regular face, so every bound role has data behind it.
fn pick_face(faces: &[Face], bold: bool, italic: bool) -> Option<&Face> {
    let regular = || faces.iter().find(|f| !f.italic && (f.weight - 400.0).abs() < 1.0);
    let exact = |wanted_bold: bool, wanted_italic: bool| {
        faces.iter().find(|f| f.italic == wanted_italic && if wanted_bold { f.weight >= 600.0 } else { f.weight < 600.0 })
    };
    (match (bold, italic) {
        (true, true) => exact(true, true).or_else(|| exact(true, false)).or_else(|| exact(false, true)),
        (true, false) => exact(true, false),
        (false, true) => exact(false, true),
        (false, false) => None,
    })
    .or_else(regular)
    .or_else(|| if !italic { faces.iter().find(|f| !f.italic) } else { None })
    .or_else(|| faces.first())
}

/// A stable key for a face's font data, one per file and index: every name a family is bound under
/// (`Malgun Gothic`, `맑은 고딕`) shares the data instead of loading the file again.
fn face_key(face: &Face) -> String {
    format!("fnt-src:{}:{}", face.path.display(), face.index)
}

/// Bind one installed family's faces into `fonts` under `family` (the name the workbook uses), one
/// egui family per cell role, and return the
/// role keys that are now bound. A role with no exact face chains to the family's regular face, so
/// no role is ever left pointing at missing data (egui panics on that). A family with no faces
/// binds nothing.
///
/// Each role's chain ends with egui's default proportional fonts, so glyphs the installed font
/// lacks (emoji, a stray script) still render.
fn recovery_faces(faces: &[Face], bold: bool, italic: bool) -> Vec<&Face> {
    let mut ordered: Vec<&Face> = faces.iter().collect();

    // Mirror pick_face's preference tiers, retaining discovery order within
    // each tier (especially its final first-face fallback).
    ordered.sort_by_key(|face| {
        let is_bold = face.weight >= 600.0;
        let is_regular = (face.weight - 400.0).abs() < 1.0;

        match (bold, italic) {
            (true, true) => match (is_bold, face.italic, is_regular) {
                (true, true, _) => 0,   // Bold italic.
                (true, false, _) => 1,  // Bold upright.
                (false, true, _) => 2,     // Non-bold italic.
                (false, false, true) => 3, // Regular upright.
                _ => 4,                  // First remaining face.
            },
            (true, false) => match (is_bold, face.italic, is_regular) {
                (true, false, _) => 0,   // Bold upright.
                (false, false, true) => 1, // Regular upright.
                (false, false, false) => 2, // Other upright.
                _ => 3,                  // First remaining face.
            },
            (false, true) => match (is_bold, face.italic, is_regular) {
                (false, true, _) => 0, // Non-bold italic.
                (false, false, true) => 1, // Regular upright.
                _ => 2,                  // First remaining face.
            },
            (false, false) => match (face.italic, is_regular) {
                (false, true) => 0,  // Regular upright.
                (false, false) => 1, // Any other upright face.
                _ => 2,             // First remaining face.
            },
        }
    });

    ordered
}

pub fn bind_faces(fonts: &mut egui::FontDefinitions, family: &str, faces: &[Face]) -> Vec<String> {
    if faces.is_empty() {
        return Vec::new();
    }
    let base: Vec<String> = fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
    let mut bound: Vec<String> = Vec::new();
    for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
        let Some(primary) = pick_face(faces, bold, italic) else { continue };
        let role = role_key(family, bold, italic);
        let mut chain: Vec<String> = Vec::new();
        // The face the role's text is actually drawn in: the first one whose file could be read.
        let mut drawn: Option<&Face> = None;
        let mut tried = HashSet::new();
        let candidates = std::iter::once((primary, false))
            .chain(pick_face(faces, false, false).map(|face| (face, false)))
            .chain(recovery_faces(faces, bold, italic).into_iter().map(|face| (face, true)));

        for (face, recovery) in candidates {
            if recovery && drawn.is_some() {
                break;
            }

            let key = face_key(face);
            if !tried.insert(key.clone()) {
                continue;
            }
            if !fonts.font_data.contains_key(&key) {
                let Some(bytes) = read_font(&face.path) else { continue };
                let mut fd = egui::FontData::from_owned(bytes);
                fd.index = face.index;
                fonts.font_data.insert(key.clone(), std::sync::Arc::new(fd));
            }
            chain.push(key);
            drawn.get_or_insert(face);

            if recovery {
                break;
            }
        }
        let Some(drawn) = drawn else { continue };
        // Imitate bold when the resolved plain role uses this face, or the drawn face is not bold.
        let plain_role = role_key(family, false, italic);
        let plain_uses_drawn_face = fonts
            .families
            .get(&egui::FontFamily::Name(plain_role.into()))
            .and_then(|chain| chain.first())
            .is_some_and(|key| key == &face_key(drawn));
        set_synthetic(&role, SLANT, italic && !drawn.italic);
        set_synthetic(
            &role,
            BOLD,
            bold && (plain_uses_drawn_face || drawn.weight < 600.0),
        );
        chain.extend(base.iter().cloned());
        fonts.families.insert(egui::FontFamily::Name(role.clone().into()), chain);
        bound.push(role);
    }
    bound
}

/// The role families currently bound to font data. `cell_family` consults this, so it never names a
/// family egui hasn't been given.
static BOUND: OnceLock<std::sync::RwLock<HashSet<String>>> = OnceLock::new();

fn bound() -> &'static std::sync::RwLock<HashSet<String>> {
    BOUND.get_or_init(|| std::sync::RwLock::new(HashSet::new()))
}

/// Record the role families a freshly built [`egui::FontDefinitions`] bound.
pub fn set_bound(keys: impl IntoIterator<Item = String>) {
    *bound().write().unwrap_or_else(std::sync::PoisonError::into_inner) = keys.into_iter().collect();
}

/// Is this exact role family bound to font data?
pub fn is_bound(role: &str) -> bool {
    bound().read().unwrap_or_else(std::sync::PoisonError::into_inner).contains(role)
}

/// Roles drawn with a face that lacks their slant or weight (Arial Black has one face only), as
/// `{role}|slant` and `{role}|bold`. Excel imitates the missing style (observed in its PDF: a cell in
/// Arial Black, bold italic, is slanted by 1/3 and outlined about 1/36 of its size thick).
static SYNTHETIC: OnceLock<std::sync::RwLock<HashSet<String>>> = OnceLock::new();
const SLANT: &str = "slant";
const BOLD: &str = "bold";

fn synthetic() -> &'static std::sync::RwLock<HashSet<String>> {
    SYNTHETIC.get_or_init(|| std::sync::RwLock::new(HashSet::new()))
}

fn set_synthetic(role: &str, style: &str, on: bool) {
    let mut set = synthetic().write().unwrap_or_else(|e| e.into_inner());
    let key = format!("{role}|{style}");
    if on {
        set.insert(key);
    } else {
        set.remove(&key);
    }
}

fn is_synthetic(role: &str, style: &str) -> bool {
    is_bound(role) && synthetic().read().unwrap_or_else(|e| e.into_inner()).contains(&format!("{role}|{style}"))
}

/// Does italic text in this installed family have to be slanted when drawn (no italic face)?
pub fn is_slanted(family: &str, bold: bool) -> bool {
    is_synthetic(&role_key(family, bold, true), SLANT)
}

/// Does bold text in this installed family have to be thickened when drawn (no face of its own)?
pub fn is_emboldened(family: &str, italic: bool) -> bool {
    is_synthetic(&role_key(family, true, italic), BOLD)
}

/// Serializes tests that mutate the process-wide bound-family registry.
#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os2_metadata_takes_precedence_over_head_flags() {
        let metadata = FontMetadata {
            os2_weight_class: Some(300),
            os2_width_class: Some(5),
            os2_selection: Some(0),
            head_mac_style: Some(0x0003),
            ..FontMetadata::default()
        };

        assert_eq!(metadata_weight(&metadata), 300.0);
        assert!(!metadata_italic(&metadata));
        assert_eq!(metadata_width(&metadata), FontWidth::Normal);
    }

    #[test]
    fn os2_italic_and_oblique_flags_are_recognised() {
        for flag in [0x0001, 0x0200] {
            let metadata = FontMetadata {
                os2_selection: Some(flag),
                ..FontMetadata::default()
            };
            assert!(metadata_italic(&metadata), "flag {flag:#06x}");
        }
    }

    #[test]
    fn head_flags_are_used_when_os2_metadata_is_absent() {
        let metadata = FontMetadata {
            head_mac_style: Some(0x0003),
            ..FontMetadata::default()
        };

        assert_eq!(metadata_weight(&metadata), 700.0);
        assert!(metadata_italic(&metadata));

        let regular = FontMetadata {
            head_mac_style: Some(0),
            ..FontMetadata::default()
        };
        assert_eq!(metadata_weight(&regular), 400.0);
        assert!(!metadata_italic(&regular));
    }

    #[test]
    fn invalid_os2_weight_falls_back_to_head_flags() {
        for invalid_weight in [0, 1001, u16::MAX] {
            let metadata = FontMetadata {
                os2_weight_class: Some(invalid_weight),
                head_mac_style: Some(0x0001),
                ..FontMetadata::default()
            };

            assert_eq!(metadata_weight(&metadata), 700.0);
        }

        let metadata = FontMetadata {
            os2_weight_class: Some(0),
            head_mac_style: Some(0),
            ..FontMetadata::default()
        };

        assert_eq!(metadata_weight(&metadata), 400.0);
    }

    #[test]
    fn missing_metadata_uses_regular_defaults() {
        let metadata = FontMetadata::default();

        assert_eq!(metadata_weight(&metadata), 400.0);
        assert!(!metadata_italic(&metadata));
        assert_eq!(metadata_width(&metadata), FontWidth::Unknown);
    }

    #[test]
    fn role_keys_are_stable_and_distinct() {
        assert_eq!(role_key("Segoe UI", false, false), "fnt:Segoe UI:nn");
        assert_eq!(role_key("Segoe UI", true, false), "fnt:Segoe UI:bn");
        assert_eq!(role_key("Segoe UI", false, true), "fnt:Segoe UI:ni");
        assert_eq!(role_key("Segoe UI", true, true), "fnt:Segoe UI:bi");
    }

    #[test]
    fn nothing_is_bound_until_font_definitions_says_so() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // A role key is only safe to name after font_definitions bound it.
        let k = role_key("Some Installed Font", true, false);
        assert!(!is_bound(&k));
        set_bound([k.clone()]);
        assert!(is_bound(&k));
        set_bound([]);
        assert!(!is_bound(&k));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn width_class_maps_open_type_values() {
        assert_eq!(width_class(1), FontWidth::UltraCondensed);
        assert_eq!(width_class(2), FontWidth::ExtraCondensed);
        assert_eq!(width_class(3), FontWidth::Condensed);
        assert_eq!(width_class(4), FontWidth::SemiCondensed);
        assert_eq!(width_class(5), FontWidth::Normal);
        assert_eq!(width_class(6), FontWidth::SemiExpanded);
        assert_eq!(width_class(7), FontWidth::Expanded);
        assert_eq!(width_class(8), FontWidth::ExtraExpanded);
        assert_eq!(width_class(9), FontWidth::UltraExpanded);
        assert_eq!(width_class(0), FontWidth::Unknown);
        assert_eq!(width_class(10), FontWidth::Unknown);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn raw_selection_and_mac_style_preserve_unknown_bits() {
        let mut data = epaint_default_fonts::UBUNTU_LIGHT.to_vec();

        fn table_offset(data: &[u8], tag: &[u8; 4]) -> usize {
            let count = u16::from_be_bytes([data[4], data[5]]) as usize;
            for i in 0..count {
                let record = 12 + i * 16;
                if &data[record..record + 4] == tag {
                    return u32::from_be_bytes(
                        data[record + 8..record + 12].try_into().unwrap(),
                    ) as usize;
                }
            }
            panic!("font table not found: {:?}", tag);
        }

        let os2 = table_offset(&data, b"OS/2");
        let head = table_offset(&data, b"head");

        data[os2 + 62..os2 + 64].copy_from_slice(&0x8001u16.to_be_bytes());
        data[head + 44..head + 46].copy_from_slice(&0x8002u16.to_be_bytes());

        let faces = file_faces(&data);
        assert_eq!(faces.len(), 1);
        assert_eq!(faces[0].metadata.os2_selection, Some(0x8001));
        assert_eq!(faces[0].metadata.head_mac_style, Some(0x8002));
    }

    #[test]
    fn damaged_or_non_font_files_contribute_nothing() {
        assert!(file_faces(b"ttcf\x00\x01\x00\x00\xff\xff\xff\xff").is_empty());
        assert!(file_faces(b"not a font at all").is_empty());
        assert!(file_faces(&[]).is_empty());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_scan_catalogs_fonts_and_reads_each_folder_once() {
        let dir = std::env::temp_dir().join(format!("gridcraft-fonts-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Sub")).expect("temp dir");
        std::fs::write(dir.join("Ubuntu-Light.ttf"), epaint_default_fonts::UBUNTU_LIGHT).expect("write");
        std::fs::write(dir.join("damaged.ttf"), b"ttcf\x00\x01\x00\x00\xff\xff\xff\xff").expect("write");
        std::fs::write(dir.join("readme.txt"), b"not a font").expect("write");
        // The same folder listed twice (once through `Sub/..`) is read once.
        let faces = scan_dirs(&[dir.clone(), dir.join("Sub/..")]);
        let families: Vec<&str> = faces.iter().map(|f| f.family.as_str()).collect();
        assert_eq!(families, ["Ubuntu"], "one face, family read from the name table");
        assert_eq!(faces[0].weight, 300.0, "“Light” reads as weight 300");
        assert!(!faces[0].italic);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_back_to_a_parent_folder_ends_the_scan() {
        let dir = std::env::temp_dir().join(format!("gridcraft-fonts-loop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Sub")).expect("temp dir");
        std::fs::write(dir.join("Sub/Ubuntu-Light.ttf"), epaint_default_fonts::UBUNTU_LIGHT).expect("write");
        std::os::unix::fs::symlink(&dir, dir.join("Sub/loop")).expect("symlink");
        assert_eq!(scan_dirs(std::slice::from_ref(&dir)).len(), 1, "the loop doesn't multiply faces");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn binding_a_family_binds_all_four_roles_and_never_stores_missing_data() {
        let dir = std::env::temp_dir().join(format!("gridcraft-fonts-bind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("Ubuntu-Light.ttf");
        std::fs::write(&path, epaint_default_fonts::UBUNTU_LIGHT).expect("write");
        let face =
            Face { family: "Ubuntu".into(), names: vec!["Ubuntu".into()], style: "Light".into(), path, index: 0, weight: 300.0, italic: false, width: FontWidth::Unknown, metadata: FontMetadata::default() };

        let mut fonts = egui::FontDefinitions::default();
        let bound = bind_faces(&mut fonts, "Ubuntu", std::slice::from_ref(&face));
        assert_eq!(bound.len(), 4, "regular, bold, italic and bold-italic roles");
        for key in &bound {
            let chain = fonts.families.get(&egui::FontFamily::Name(key.as_str().into())).expect("role family");
            assert!(chain.iter().all(|k| fonts.font_data.contains_key(k)), "every chained key has data");
        }
        // A family with no faces binds nothing and never touches the map.
        assert!(bind_faces(&mut fonts, "No Such Font", &[]).is_empty());
        std::fs::File::create(&face.path).expect("sparse file").set_len(MAX_FONT_FILE + 1).expect("oversized file");
        assert!(read_font(&face.path).is_none(), "an oversized font is not read");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn styles_a_family_has_no_face_for_are_imitated() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("gridcraft-fonts-synthetic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        // One font file stands in for every face; each face is its own (path, index) by its name.
        let face = |family: &str, file: &str, weight: f32, italic: bool| {
            let path = dir.join(file);
            std::fs::write(&path, epaint_default_fonts::UBUNTU_LIGHT).expect("write");
            Face { family: family.into(), names: vec![family.into()], style: "Fixture".into(), path, index: 0, weight, italic, width: FontWidth::Unknown, metadata: FontMetadata::default() }
        };
        let mut fonts = egui::FontDefinitions::default();
        // Like Arial Black: one face, whatever its weight.
        let mut bound = bind_faces(&mut fonts, "One Face", &[face("One Face", "one.ttf", 900.0, false)]);
        let full = [
            face("Full", "full.ttf", 400.0, false),
            face("Full", "full-b.ttf", 700.0, false),
            face("Full", "full-i.ttf", 400.0, true),
            face("Full", "full-bi.ttf", 700.0, true),
        ];
        bound.extend(bind_faces(&mut fonts, "Full", &full));

        // A readable plain face must not acquire another style as a glyph fallback.
        let plain_role = role_key("Full", false, false);
        let plain_chain = fonts
            .families
            .get(&egui::FontFamily::Name(plain_role.into()))
            .expect("plain role family");
        assert!(
            !plain_chain.contains(&face_key(&full[1])),
            "plain text must not fall back to the bold face"
        );
        assert!(
            !plain_chain.contains(&face_key(&full[2])),
            "plain text must not fall back to the italic face"
        );

        // Bold and italic faces whose files can't be read: the regular face draws them, imitated.
        let gone = |file: &str, weight: f32, italic: bool| Face { path: dir.join(file), ..face("Gone", "gone.ttf", weight, italic) };
        let broken = [face("Gone", "gone.ttf", 400.0, false), gone("missing-b.ttf", 700.0, false), gone("missing-i.ttf", 400.0, true)];
        bound.extend(bind_faces(&mut fonts, "Gone", &broken));

        // When regular upright is absent, prefer upright medium over an
        // italic regular face, including when selecting the bold upright role.
        let upright_fallback =
            [face("Upright Fallback", "fallback-i.ttf", 400.0, true), face("Upright Fallback", "fallback-medium.ttf", 500.0, false)];
        assert_eq!(
            pick_face(&upright_fallback, true, false).map(|f| f.path.as_path()),
            Some(upright_fallback[1].path.as_path()),
            "bold upright should fall back to upright medium, not italic regular"
        );
        bound.extend(bind_faces(&mut fonts, "Upright Fallback", &upright_fallback));

        // If the preferred upright medium file cannot be read, recovery
        // should prefer another readable upright face over an earlier italic face.
        let unreadable_upright = [
            face("Unreadable Upright", "unreadable-i.ttf", 400.0, true),
            Face {
                path: dir.join("missing-medium.ttf"),
                ..face("Unreadable Upright", "medium-fixture.ttf", 500.0, false)
            },
            face("Unreadable Upright", "readable-light.ttf", 300.0, false),
        ];
        let readable_upright_key = face_key(&unreadable_upright[2]);
        let readable_italic_key = face_key(&unreadable_upright[0]);
        let missing_medium_key = face_key(&unreadable_upright[1]);
        bound.extend(bind_faces(&mut fonts, "Unreadable Upright", &unreadable_upright));

        let bold_role = role_key("Unreadable Upright", true, false);
        let bold_chain = fonts
            .families
            .get(&egui::FontFamily::Name(bold_role.into()))
            .expect("bold upright role should remain bound");
        assert_eq!(
            bold_chain.first(),
            Some(&readable_upright_key),
            "readable upright face should be preferred over an earlier italic face"
        );
        assert!(
            !bold_chain.contains(&readable_italic_key),
            "italic face must not be used as an upright recovery face"
        );
        assert!(
            !bold_chain.contains(&missing_medium_key),
            "unreadable upright medium must not enter the font chain"
        );

        // Exact native bold remains preferred when it exists.
        assert_eq!(
            pick_face(&full, true, false).map(|f| f.path.as_path()),
            Some(full[1].path.as_path()),
            "native bold should take priority over fallback"
        );

        // If regular is unreadable, both roles can resolve to the readable bold face.
        // The bold role must still be synthetically emboldened in that case.
        let unreadable_regular = [
            Face {
                path: dir.join("missing-regular.ttf"),
                ..face("Unreadable Regular", "regular-fixture.ttf", 400.0, false)
            },
            face("Unreadable Regular", "readable-bold.ttf", 700.0, false),
        ];
        let readable_bold_key = face_key(&unreadable_regular[1]);
        bound.extend(bind_faces(&mut fonts, "Unreadable Regular", &unreadable_regular));

        let plain_role = role_key("Unreadable Regular", false, false);
        let plain_chain = fonts
            .families
            .get(&egui::FontFamily::Name(plain_role.into()))
            .expect("plain role should recover to the readable bold face");
        let bold_role = role_key("Unreadable Regular", true, false);
        let bold_chain = fonts
            .families
            .get(&egui::FontFamily::Name(bold_role.into()))
            .expect("bold role should use its readable native face");
        assert_eq!(plain_chain.first(), Some(&readable_bold_key));
        assert_eq!(bold_chain.first(), Some(&readable_bold_key));

        // An unreadable bold-italic face falls back to regular upright,
        // while plain italic continues to use its readable italic face.
        let unreadable_bold_italic = [
            face("Unreadable Bold Italic", "bi-regular.ttf", 400.0, false),
            face("Unreadable Bold Italic", "bi-italic.ttf", 400.0, true),
            Face {
                path: dir.join("missing-bi-bold-italic.ttf"),
                ..face("Unreadable Bold Italic", "bi-bold-italic-fixture.ttf", 700.0, true)
            },
        ];
        let regular_key = face_key(&unreadable_bold_italic[0]);
        let italic_key = face_key(&unreadable_bold_italic[1]);
        bound.extend(bind_faces(
            &mut fonts,
            "Unreadable Bold Italic",
            &unreadable_bold_italic,
        ));

        let plain_italic_role = role_key("Unreadable Bold Italic", false, true);
        let plain_italic_chain = fonts
            .families
            .get(&egui::FontFamily::Name(plain_italic_role.into()))
            .expect("plain italic role should use its readable italic face");
        let bold_italic_role = role_key("Unreadable Bold Italic", true, true);
        let bold_italic_chain = fonts
            .families
            .get(&egui::FontFamily::Name(bold_italic_role.into()))
            .expect("bold italic role should recover to regular upright");
        assert_eq!(plain_italic_chain.first(), Some(&italic_key));
        assert_eq!(bold_italic_chain.first(), Some(&regular_key));

        set_bound(bound);
        assert!(
            is_emboldened("Unreadable Bold Italic", true),
            "bold italic must be synthetically emboldened when its unreadable bold face falls back to regular upright"
        );
        assert!(is_slanted("One Face", false) && is_slanted("One Face", true));
        assert!(is_emboldened("One Face", false) && is_emboldened("One Face", true));
        assert!(is_slanted("Gone", false) && is_emboldened("Gone", false), "the regular face stands in, imitated");
        assert!(is_emboldened("Upright Fallback", false), "upright medium must be synthetically emboldened when no native bold exists");
        assert!(
            is_emboldened("Unreadable Upright", false),
            "the readable fallback must be synthetically emboldened for the bold upright role"
        );
        assert!(
            is_emboldened("Unreadable Regular", false),
            "the bold role must be synthetically emboldened when both roles resolve to the bold face"
        );
        assert!(!is_slanted("Full", false) && !is_slanted("Full", true), "its own italic faces are drawn as they are");
        assert!(!is_emboldened("Full", false) && !is_emboldened("Full", true), "its own bold faces are drawn as they are");
        assert!(!is_slanted("Not Bound", false) && !is_emboldened("Not Bound", false));
        set_bound([]);
        assert!(!is_slanted("One Face", false) && !is_emboldened("One Face", false), "nothing is imitated once unbound");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A font that is just a table directory and a `name` table holding `records` as
    /// `(Windows language id, name id, text)`: all [`file_faces`] reads.
    #[cfg(not(target_arch = "wasm32"))]
    fn font_with_names(records: &[(u16, u16, &str)]) -> Vec<u8> {
        fn be(v: &mut Vec<u8>, x: u16) {
            v.extend_from_slice(&x.to_be_bytes());
        }
        let mut name: Vec<u8> = Vec::new();
        let mut strings: Vec<u8> = Vec::new();
        for x in [0, records.len() as u16, (6 + 12 * records.len()) as u16] {
            be(&mut name, x);
        }
        for (language, id, text) in records {
            let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            // Platform 3 (Windows), encoding 1 (Unicode BMP).
            for x in [3, 1, *language, *id, utf16.len() as u16, strings.len() as u16] {
                be(&mut name, x);
            }
            strings.extend(utf16);
        }
        name.extend(strings);
        let mut font: Vec<u8> = 0x0001_0000u32.to_be_bytes().to_vec();
        for x in [1, 16, 0, 0] {
            be(&mut font, x);
        }
        font.extend(b"name");
        font.extend(0u32.to_be_bytes());
        font.extend(28u32.to_be_bytes());
        font.extend((name.len() as u32).to_be_bytes());
        font.extend(name);
        font
    }

    const EN: u16 = 0x0409;
    const KO: u16 = 0x0412;

    fn face(family: &str, names: &[&str], path: &str, weight: f32) -> Face {
        Face {
            family: family.into(),
            names: names.iter().map(|s| s.to_string()).collect(),
            style: "Fixture".into(),
            path: path.into(),
            index: 0,
            weight,
            italic: false,
            width: FontWidth::Unknown,
            metadata: FontMetadata::default(),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_face_keeps_its_family_names_in_every_language() {
        // Korean Excel saves `맑은 고딕`, so the Korean name has to be kept next to the English one (#1898).
        let font = font_with_names(&[(EN, 1, "Malgun Gothic"), (EN, 2, "Regular"), (KO, 1, "맑은 고딕"), (KO, 2, "보통")]);
        let faces = file_faces(&font);
        assert_eq!(faces.len(), 1);
        let face = &faces[0];
        let family = &face.family;
        let names = &face.names;
        let style = &face.style;
        assert_eq!(family, "Malgun Gothic", "the font list keeps the English name");
        assert_eq!(names, &["Malgun Gothic", "맑은 고딕"]);
        assert_eq!(style, "Regular");
        assert_eq!(face.width, FontWidth::Unknown);
        assert_eq!(face.weight, 400.0);
        assert!(!face.italic);
        assert_eq!(face.metadata, FontMetadata::default());

        // Both name IDs are kept: a legacy family name (ID 1) names a single face (#1606).
        let font = font_with_names(&[(EN, 1, "Noto Sans KR Medium"), (EN, 2, "Regular"), (EN, 16, "Noto Sans KR"), (EN, 17, "Medium")]);
        let face = &file_faces(&font)[0];
        let family = &face.family;
        let names = &face.names;
        assert_eq!(family, "Noto Sans KR");
        assert_eq!(names, &["Noto Sans KR", "Noto Sans KR Medium"]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_name_table_full_of_names_is_capped() {
        let texts: Vec<String> = (0..100).map(|i| format!("Family {i}")).collect();
        let records: Vec<(u16, u16, &str)> = texts.iter().enumerate().map(|(i, t)| (0x0400 + i as u16, 1, t.as_str())).collect();
        let face = &file_faces(&font_with_names(&records))[0];
        assert_eq!(face.names.len(), MAX_FAMILY_NAMES);
    }

    #[test]
    fn plain_role_prefers_upright_face_over_italic_when_regular_is_missing() {
        let upright_medium = face("Example", &["Example"], "Example-Medium.ttf", 500.0);
        let mut italic_regular = face("Example", &["Example"], "Example-Italic.ttf", 400.0);
        italic_regular.italic = true;

        let faces = [italic_regular.clone(), upright_medium.clone()];

        assert_eq!(
            pick_face(&faces, false, false).map(|f| f.path.as_path()),
            Some(upright_medium.path.as_path()),
            "plain text should prefer upright weight 500 over italic weight 400",
        );

        assert_eq!(
            pick_face(&[italic_regular.clone()], false, false).map(|f| f.path.as_path()),
            Some(italic_regular.path.as_path()),
            "retain the existing fallback when no upright face exists",
        );
    }

    #[test]
    fn a_family_is_found_by_any_of_its_names() {
        let names = ["Malgun Gothic", "맑은 고딕"];
        let cat = [face("Malgun Gothic", &names, "malgunbd.ttf", 700.0), face("Malgun Gothic", &names, "malgun.ttf", 400.0)];
        for wanted in ["Malgun Gothic", "malgun gothic", "맑은 고딕"] {
            let found: Vec<f32> = faces_named(&cat, wanted).iter().map(|f| f.weight).collect();
            assert_eq!(found, [400.0, 700.0], "{wanted:?}: both faces, regular first");
        }
        assert!(faces_named(&cat, "맑은").is_empty(), "a part of a name is not a name");
        assert!(faces_named(&cat, "").is_empty());
    }

    #[test]
    fn a_name_two_families_claim_has_a_fixed_owner() {
        let a = face("Alpha", &["Alpha", "공유"], "a/alpha.ttf", 400.0);
        let b = face("Beta", &["Beta", "공유"], "b/beta.ttf", 400.0);
        // Whatever order the scan saw the files in, the first by path wins.
        for cat in [[a.clone(), b.clone()], [b.clone(), a.clone()]] {
            let found = faces_named(&cat, "공유");
            assert_eq!(found.iter().map(|f| f.family.as_str()).collect::<Vec<_>>(), ["Alpha"]);
        }
        // A family's own name beats another family's alias, even one scanned earlier.
        let c = face("Gamma", &["Gamma", "Beta"], "0/gamma.ttf", 400.0);
        let found = faces_named(&[c, b], "Beta");
        assert_eq!(found.iter().map(|f| f.family.as_str()).collect::<Vec<_>>(), ["Beta"]);
    }

    #[test]
    fn a_legacy_name_picks_its_own_face_out_of_the_family() {
        let cat = [
            face("Noto Sans KR", &["Noto Sans KR"], "NotoSansKR-Regular.otf", 400.0),
            face("Noto Sans KR", &["Noto Sans KR", "Noto Sans KR Medium"], "NotoSansKR-Medium.otf", 500.0),
        ];
        assert_eq!(faces_named(&cat, "Noto Sans KR").len(), 2);
        let medium = faces_named(&cat, "Noto Sans KR Medium");
        assert_eq!(medium.iter().map(|f| f.weight).collect::<Vec<_>>(), [500.0]);
    }

    #[test]
    fn installed_names_are_kept_as_the_workbook_spells_them() {
        // The binding is keyed on the name `cell_family` looks up, so every spelling in use is
        // returned as written: the English and the Korean name both bind, over the same faces.
        let cat = [face("Malgun Gothic", &["Malgun Gothic", "맑은 고딕"], "malgun.ttf", 400.0)];
        let used: Vec<String> = ["맑은 고딕", "Malgun Gothic", "Not Installed", "맑은 고딕", "malgun gothic"].map(String::from).to_vec();
        assert_eq!(installed_in(&cat, &used), ["Malgun Gothic", "malgun gothic", "맑은 고딕"]);
        assert!(installed_in(&[], &used).is_empty());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_family_bound_under_two_names_shares_its_font_data() {
        let dir = std::env::temp_dir().join(format!("gridcraft-fonts-alias-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("Ubuntu-Light.ttf");
        std::fs::write(&path, epaint_default_fonts::UBUNTU_LIGHT).expect("write");
        let f = Face {
            family: "Ubuntu".into(),
            names: vec!["Ubuntu".into(), "우분투".into()],
            style: "Light".into(),
            path,
            index: 0,
            weight: 300.0,
            italic: false,
            width: FontWidth::Unknown,
            metadata: FontMetadata::default(),
        };

        let mut fonts = egui::FontDefinitions::default();
        let before = fonts.font_data.len();
        let mut bound = bind_faces(&mut fonts, "Ubuntu", std::slice::from_ref(&f));
        bound.extend(bind_faces(&mut fonts, "우분투", std::slice::from_ref(&f)));
        assert!(bound.contains(&role_key("우분투", false, false)), "bound under the workbook's name");
        assert!(bound.contains(&role_key("Ubuntu", true, true)));
        assert_eq!(fonts.font_data.len(), before + 1, "one file, loaded once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// On a Windows machine with Malgun Gothic, the real file carries its Korean name.
    #[cfg(windows)]
    #[test]
    fn malgun_gothic_answers_to_its_korean_name_when_installed() {
        let root = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        let Ok(data) = std::fs::read(root.join("Fonts").join("malgun.ttf")) else { return };
        let faces = file_faces(&data);
        assert!(faces.iter().any(|face| face.family == "Malgun Gothic" && face.names.iter().any(|n| n == "맑은 고딕")), "{faces:?}");
    }
}
