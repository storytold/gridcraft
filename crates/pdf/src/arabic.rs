//! Shaping and subset Type3 fonts for the scripts the standard fonts cannot draw: Arabic,
//! Devanagari and Gujarati. Outlines use the same variation coordinates as the shaper;
//! ActualText preserves the logical source independently of visual glyph order.
use std::{
    borrow::Cow,
    collections::BTreeMap,
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, PoisonError},
};

use harfrust::{Direction, ShaperData, ShaperInstance, UnicodeBuffer};
use skrifa::{
    FontRef, MetadataProvider,
    instance::Size,
    outline::{DrawSettings, OutlinePen},
    raw::TableProvider,
};
use unicode_bidi::BidiInfo;

use crate::{CID_FONT, EXT_FONT, Error, FONT_COUNT, Font, Rgb, Run, TextDirection, n, pdf_ext_string, pdf_string, pdf_utf16_string, run_kind};

include!(concat!(env!("OUT_DIR"), "/shaped_fonts.rs"));

const MAX_TEXT_BYTES: usize = 128 * 1024;
const MAX_OUTLINE_BYTES: usize = 256 * 1024;
const MAX_SUBSET_BYTES: usize = 64 * 1024 * 1024;
const MAX_SUBSET_GLYPHS: usize = 16_384;
const MAX_FONT_FILE_BYTES: usize = 64 << 20;
const SYNTHETIC_BOLD_STROKE: f32 = 30.0;

/// A script drawn from its own shaped, embedded face instead of the standard fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Script {
    Arabic,
    Devanagari,
    Gujarati,
}

/// The weight a system font file holds: a static face, or a variable one with every weight.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Weight {
    Regular,
    Bold,
    Variable,
}

/// A font file probed in each system font folder, with the face index inside a collection.
struct SystemFile {
    name: &'static str,
    index: u32,
    weight: Weight,
}

const fn file(name: &'static str, index: u32, weight: Weight) -> SystemFile {
    SystemFile { name, index, weight }
}

const ARABIC_FILES: &[SystemFile] = &[
    file("NotoSansArabic.ttf", 0, Weight::Variable),
    file("NotoSansArabic[wght].ttf", 0, Weight::Variable),
    file("NotoSansArabic-Regular.ttf", 0, Weight::Regular),
    file("NotoSansArabic-Bold.ttf", 0, Weight::Bold),
];

/// Windows' Nirmala UI collection holds Regular at index 0 and Bold at index 1; older Windows
/// ships it as two files. macOS keeps Kohinoor in the system font folder.
const DEVANAGARI_FILES: &[SystemFile] = &[
    file("Nirmala.ttc", 0, Weight::Regular),
    file("Nirmala.ttc", 1, Weight::Bold),
    file("Nirmala.ttf", 0, Weight::Regular),
    file("NirmalaB.ttf", 0, Weight::Bold),
    file("mangal.ttf", 0, Weight::Regular),
    file("mangalb.ttf", 0, Weight::Bold),
    file("NotoSansDevanagari[wdth,wght].ttf", 0, Weight::Variable),
    file("NotoSansDevanagari[wght].ttf", 0, Weight::Variable),
    file("NotoSansDevanagari-Regular.ttf", 0, Weight::Regular),
    file("NotoSansDevanagari-Bold.ttf", 0, Weight::Bold),
    file("lohit-devanagari/Lohit-Devanagari.ttf", 0, Weight::Regular),
    file("Kohinoor.ttc", 0, Weight::Regular),
];

const GUJARATI_FILES: &[SystemFile] = &[
    file("Nirmala.ttc", 0, Weight::Regular),
    file("Nirmala.ttc", 1, Weight::Bold),
    file("Nirmala.ttf", 0, Weight::Regular),
    file("NirmalaB.ttf", 0, Weight::Bold),
    file("shruti.ttf", 0, Weight::Regular),
    file("shrutib.ttf", 0, Weight::Bold),
    file("NotoSansGujarati[wdth,wght].ttf", 0, Weight::Variable),
    file("NotoSansGujarati[wght].ttf", 0, Weight::Variable),
    file("NotoSansGujarati-Regular.ttf", 0, Weight::Regular),
    file("NotoSansGujarati-Bold.ttf", 0, Weight::Bold),
    file("lohit-gujarati/Lohit-Gujarati.ttf", 0, Weight::Regular),
    file("KohinoorGujarati.ttc", 3, Weight::Regular),
];

impl Script {
    const ALL: [Self; 3] = [Self::Arabic, Self::Devanagari, Self::Gujarati];

    /// The script of `ch`, when it is one of these. Marks the Indian scripts share (see
    /// [`is_shared_indic`]) belong to none and stay in the face of the text around them.
    pub(crate) fn of(ch: char) -> Option<Self> {
        match ch as u32 {
            0x0600..=0x06ff
            | 0x0750..=0x077f
            | 0x0870..=0x089f
            | 0x08a0..=0x08ff
            | 0xfb50..=0xfdff
            | 0xfe70..=0xfefc
            | 0x10e60..=0x10e7f
            | 0x1ee00..=0x1eeff => Some(Self::Arabic),
            0x0951 | 0x0952 | 0x0964 | 0x0965 => None,
            0x0900..=0x097f | 0xa8e0..=0xa8ff | 0x1cd0..=0x1cff | 0x11b00..=0x11b5f => Some(Self::Devanagari),
            0x0a80..=0x0aff => Some(Self::Gujarati),
            _ => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Arabic => "Arabic",
            Self::Devanagari => "Devanagari",
            Self::Gujarati => "Gujarati",
        }
    }

    /// Letters, signs and digits a face must draw to be used for the script.
    fn sample(self) -> &'static str {
        match self {
            Self::Arabic => "العربية١٢٣",
            Self::Devanagari => "हिन्दीक्षेत्र१२३",
            Self::Gujarati => "ગુજરાતીક્ષેત્ર૧૨૩",
        }
    }

    fn tag(self) -> harfrust::Script {
        match self {
            Self::Arabic => harfrust::script::ARABIC,
            Self::Devanagari => harfrust::script::DEVANAGARI,
            Self::Gujarati => harfrust::script::GUJARATI,
        }
    }

    /// Faces from the optional craft-fonts bundle, preferred over installed ones.
    pub(crate) fn bundled(self) -> &'static [(&'static str, &'static [u8])] {
        match self {
            Self::Arabic => ARABIC_FONTS,
            Self::Devanagari => DEVANAGARI_FONTS,
            Self::Gujarati => GUJARATI_FONTS,
        }
    }

    fn files(self) -> &'static [SystemFile] {
        match self {
            Self::Arabic => ARABIC_FILES,
            Self::Devanagari => DEVANAGARI_FILES,
            Self::Gujarati => GUJARATI_FILES,
        }
    }

    fn bit(self) -> u8 {
        1 << self as u8
    }

    /// Whether `scripts` (a [`Self::bit`] mask) has this script.
    pub(crate) fn in_mask(self, scripts: u8) -> bool {
        scripts & self.bit() != 0
    }
}

/// How `text` set in `font` is drawn, and which of its scripts have no installed or bundled face
/// (a [`Script::bit`] mask). Symbol keeps its own one-run encoding; text whose scripts all lack a
/// face falls back to the standard fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shaping {
    pub shaped: bool,
    pub missing: u8,
}

pub(crate) fn shaping(font: Font, text: &str) -> Shaping {
    let mut shaping = Shaping { shaped: false, missing: 0 };
    if font == Font::Symbol {
        return shaping;
    }
    let mut faces: [Option<&'static Face>; 3] = [None, None, None];
    for script in scripts(text, bold(font)) {
        match face(script, bold(font)) {
            Ok(None) => shaping.missing |= script.bit(),
            Ok(Some(face)) => {
                shaping.shaped = true;
                faces[script as usize] = Some(face);
            }
            Err(_) => shaping.shaped = true,
        }
    }
    let charmaps: [Option<FontRef<'static>>; 3] = faces.map(|face| face.and_then(|face| face.font().ok()));
    let has_face = faces.map(|face| face.is_some());
    shaping.missing |= uncovered(has_face, text, |script, ch| charmaps[script as usize].as_ref().is_some_and(|raw| raw.charmap().map(ch).is_some()));
    shaping
}

/// The scripts (a [`Script::bit`] mask) with a visible character in `text` that the face chosen
/// for it can't draw, so the standard fonts draw it as a missing glyph. Faces are chosen as
/// [`layout`] chooses them: a danda counts against the Indian-script face of the text it follows,
/// and controls the shaper removes are left out.
fn uncovered(has_face: [bool; 3], text: &str, maps: impl Fn(Script, char) -> bool + Copy) -> u8 {
    let indic = [Script::Devanagari, Script::Gujarati].into_iter().find(|&script| has_face[script as usize]);
    let (mut missing, mut current) = (0, None);
    for ch in text.chars() {
        let chosen = face_for(ch, current, maps);
        let lacking = match Script::of(ch) {
            _ if is_control(ch) => false,
            Some(script) => has_face[script as usize] && chosen != Some(script),
            None if is_shared_indic(ch) => chosen.is_none_or(|script| script == Script::Arabic),
            None => false,
        };
        if lacking {
            let script = Script::of(ch).or(current.filter(|&script| script != Script::Arabic)).or(indic);
            missing |= script.map_or(0, Script::bit);
        }
        current = chosen;
    }
    missing
}

pub(crate) fn shaped(font: Font, text: &str) -> bool {
    shaping(font, text).shaped
}

/// The scripts in `text` that need a shaped face.
fn scripts(text: &str, is_bold: bool) -> impl Iterator<Item = Script> + '_ {
    let (mut seen, mut shared) = (0_u8, false);
    for ch in text.chars() {
        if let Some(script) = Script::of(ch) {
            seen |= script.bit();
            if seen == Script::ALL.iter().fold(0, |all, s| all | s.bit()) {
                break;
            }
        }
        shared |= is_shared_indic(ch);
    }
    // Marks the Indian scripts share, in text with letters of neither, still need one of their
    // faces: Devanagari's, or Gujarati's when only that one is installed.
    if shared && seen & (Script::Devanagari.bit() | Script::Gujarati.bit()) == 0 {
        let gujarati_only = matches!(face(Script::Devanagari, is_bold), Ok(None)) && matches!(face(Script::Gujarati, is_bold), Ok(Some(_)));
        seen |= if gujarati_only { Script::Gujarati } else { Script::Devanagari }.bit();
    }
    Script::ALL.into_iter().filter(move |script| script.in_mask(seen))
}

fn bold(font: Font) -> bool {
    matches!(
        font,
        Font::HelveticaBold | Font::HelveticaBoldOblique | Font::TimesBold | Font::TimesBoldItalic | Font::CourierBold | Font::CourierBoldOblique
    )
}

fn italic(font: Font) -> bool {
    matches!(
        font,
        Font::HelveticaOblique
            | Font::HelveticaBoldOblique
            | Font::TimesItalic
            | Font::TimesBoldItalic
            | Font::CourierOblique
            | Font::CourierBoldOblique
    )
}

struct Face {
    bytes: Cow<'static, [u8]>,
    index: u32,
    data: ShaperData,
    instance: ShaperInstance,
    synthetic_bold: bool,
}

impl Face {
    fn new(bytes: Cow<'static, [u8]>, index: u32, script: Script, bold: bool) -> Result<Self, Error> {
        let font = FontRef::from_index(&bytes, index).map_err(|e| Error(format!("Invalid {} PDF font: {e}", script.name())))?;
        if !script.sample().chars().all(|ch| font.charmap().map(ch).is_some()) {
            return Err(Error(format!("The PDF font lacks {} glyphs", script.name())));
        }
        let data = ShaperData::new(&font);
        let instance = ShaperInstance::from_variations(&font, [("wght", if bold { 700.0 } else { 400.0 })]);
        Ok(Self { bytes, index, data, instance, synthetic_bold: false })
    }

    fn font(&self) -> Result<FontRef<'_>, Error> {
        FontRef::from_index(&self.bytes, self.index).map_err(|e| Error(format!("Invalid shaped PDF font: {e}")))
    }
}

#[cfg(test)]
pub(crate) fn bold_face_is_synthetic() -> bool {
    face(Script::Arabic, true).ok().flatten().is_some_and(|face| face.synthetic_bold)
}

#[cfg(test)]
thread_local! {
    static TEST_FONT_DIRS: std::cell::RefCell<Option<Vec<PathBuf>>> = const { std::cell::RefCell::new(None) };
}

/// Runs `draw` with `dirs` as the only place this thread finds shaped faces.
#[cfg(test)]
pub(crate) fn with_font_dirs<T>(dirs: &[PathBuf], draw: impl FnOnce() -> T) -> T {
    TEST_FONT_DIRS.set(Some(dirs.to_vec()));
    let drawn = draw();
    TEST_FONT_DIRS.set(None);
    drawn
}

/// The face for a script and weight, or `None` when none is bundled or installed. The search
/// runs once per script and weight, so measuring text never rescans the font directories.
fn face(script: Script, is_bold: bool) -> Result<Option<&'static Face>, Error> {
    #[cfg(test)]
    if let Some(dirs) = TEST_FONT_DIRS.with_borrow(Clone::clone) {
        return find_face(script, &[], &dirs, is_bold).map(|face| face.map(|face| &*Box::leak(Box::new(face))));
    }
    static FACES: [OnceLock<Result<Option<Face>, Error>>; 6] = [const { OnceLock::new() }; 6];
    let cache = &FACES[script as usize * 2 + usize::from(is_bold)];
    cache.get_or_init(|| find_face(script, script.bundled(), &system_font_dirs(), is_bold)).as_ref().map(Option::as_ref).map_err(Error::clone)
}

/// The glyph the face for `script` maps `ch` to, before shaping.
#[cfg(test)]
pub(crate) fn glyph_id(script: Script, font: Font, ch: char) -> Option<u32> {
    loaded_face(script, font).ok()?.font().ok()?.charmap().map(ch).map(|glyph| glyph.to_u32())
}

fn loaded_face(script: Script, font: Font) -> Result<&'static Face, Error> {
    face(script, bold(font))?.ok_or_else(|| no_font(script))
}

fn no_font(script: Script) -> Error {
    Error(format!("{} PDF export needs a {} font", script.name(), script.name()))
}

fn bundled_match(fonts: &[(&str, &'static [u8])], is_bold: bool) -> Option<&'static [u8]> {
    fonts
        .iter()
        .find(|(name, bytes)| if is_bold { name.ends_with(":Bold") || has_weight_axis(bytes) } else { !name.ends_with(":Bold") })
        .map(|&(_, bytes)| bytes)
}

#[cfg(not(target_arch = "wasm32"))]
fn system_font_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = [
        "/usr/share/fonts",
        "/usr/share/fonts/truetype",
        "/usr/share/fonts/noto",
        "/usr/share/fonts/google-noto",
        "/usr/share/fonts/google-noto-vf",
        "/usr/share/fonts/truetype/noto",
        "/usr/share/fonts/TTF",
        "/usr/local/share/fonts",
        "/usr/local/share/fonts/noto",
        "/usr/local/share/fonts/TTF",
        "/Library/Fonts",
        "/System/Library/Fonts",
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home = PathBuf::from(home);
        dirs.extend([home.join(".local/share/fonts"), home.join(".fonts"), home.join("Library/Fonts")]);
    }
    if let Some(root) = std::env::var_os("WINDIR") {
        dirs.push(PathBuf::from(root).join("Fonts"));
    }
    if let Some(root) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(root).join("Microsoft/Windows/Fonts"));
    }
    dirs
}

#[cfg(target_arch = "wasm32")]
fn system_font_dirs() -> Vec<PathBuf> {
    Vec::new()
}

fn find_face(script: Script, bundled: &[(&str, &'static [u8])], dirs: &[PathBuf], is_bold: bool) -> Result<Option<Face>, Error> {
    // Bundled faces are held to the same licence check as installed ones.
    let bundled: Vec<(&str, &'static [u8])> = bundled.iter().copied().filter(|&(_, bytes)| embedding_allowed(bytes, 0)).collect();
    if let Some(bytes) = bundled_match(&bundled, is_bold) {
        return Face::new(Cow::Borrowed(bytes), 0, script, is_bold).map(Some);
    }
    if let Some(face) = system_face(script, dirs, is_bold) {
        return Ok(Some(face));
    }
    if let Some((name, bytes)) = bundled_fallback(&bundled, is_bold) {
        let mut face = Face::new(Cow::Borrowed(bytes), 0, script, is_bold)?;
        face.synthetic_bold = needs_synthetic_bold(name, bytes, is_bold);
        return Ok(Some(face));
    }
    // Bold text in a script with only a regular face installed is that face, emboldened.
    if is_bold && let Some(mut face) = system_face(script, dirs, false) {
        face.synthetic_bold = true;
        return Ok(Some(face));
    }
    Ok(None)
}

/// The first installed face of the weight that draws the script and may be embedded. A file that
/// can't be read, parsed or embedded is passed over like a missing one: with no usable face, the
/// text is drawn as missing glyphs and the export warns, rather than the whole export failing.
fn system_face(script: Script, dirs: &[PathBuf], is_bold: bool) -> Option<Face> {
    for dir in dirs {
        for file in script.files() {
            let wanted = if is_bold { Weight::Bold } else { Weight::Regular };
            if file.weight != wanted && file.weight != Weight::Variable {
                continue;
            }
            let Ok(Some(bytes)) = read_font_file(&dir.join(file.name)) else { continue };
            if is_bold && file.weight == Weight::Variable && !has_weight_axis(bytes) {
                continue;
            }
            if !embedding_allowed(bytes, file.index) {
                continue;
            }
            // A file that does not draw the script (an older collection, say) is passed over.
            if let Ok(face) = Face::new(Cow::Borrowed(bytes), file.index, script, is_bold) {
                return Some(face);
            }
        }
    }
    None
}

/// Reads an installed font file once per process: Devanagari and Gujarati, regular and bold,
/// can all come from one collection, which is then held once.
fn read_font_file(path: &Path) -> Result<Option<&'static [u8]>, Error> {
    use std::io::Read as _;
    static FILES: Mutex<Vec<(PathBuf, &'static [u8])>> = Mutex::new(Vec::new());
    let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(&(_, bytes)) = files.iter().find(|(read, _)| read == path) {
        return Ok(Some(bytes));
    }
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error(format!("Cannot read PDF font {}: {e}", path.display()))),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FONT_FILE_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|e| Error(format!("Cannot read PDF font: {e}")))?;
    if bytes.len() > MAX_FONT_FILE_BYTES {
        return Err(Error(format!("PDF font {} exceeds 64 MiB", path.display())));
    }
    let bytes: &'static [u8] = Box::leak(bytes.into_boxed_slice());
    files.push((path.to_path_buf(), bytes));
    Ok(Some(bytes))
}

/// False for a face whose licence (OS/2 `fsType`) forbids embedding it the way this writer does.
fn embedding_allowed(bytes: &[u8], index: u32) -> bool {
    FontRef::from_index(bytes, index).is_ok_and(|font| font.os2().map_or(true, |os2| outline_subset_allowed(os2.version(), os2.fs_type())))
}

/// Whether an OS/2 table of `version` with this `fsType` allows embedding a subset of the face's
/// outlines, which is what the Type3 fonts here are. Restricted-licence faces can't be embedded at
/// all; faces marked "no subsetting" or "bitmap embedding only" can't be embedded as outline
/// subsets. The OpenType specification gives those two bits a meaning only from version 2. Refusing
/// them in versions 0 and 1 too is GridCraft's export policy, a conservative choice: there the bits
/// say nothing about what the font permits. From version 3 the usage permission (bits 0–3) must be
/// exactly one value, and any other combination is refused; in versions 0–2 several may be set and
/// the least restrictive applies, as the specification says. Bit 0 is reserved and grants nothing.
fn outline_subset_allowed(version: u16, fs_type: u16) -> bool {
    const RESTRICTED: u16 = 0x0002;
    const PREVIEW_AND_PRINT: u16 = 0x0004;
    const EDITABLE: u16 = 0x0008;
    const NO_SUBSETTING: u16 = 0x0100;
    const BITMAP_ONLY: u16 = 0x0200;
    if fs_type & (NO_SUBSETTING | BITMAP_ONLY) != 0 {
        return false;
    }
    let usage = fs_type & 0x000f;
    if version >= 3 {
        return matches!(usage, 0 | PREVIEW_AND_PRINT | EDITABLE);
    }
    usage & (PREVIEW_AND_PRINT | EDITABLE) != 0 || usage & RESTRICTED == 0
}

/// The bundled face to use when no face matches the requested weight: regular text never borrows a bold face.
fn bundled_fallback<'a>(fonts: &[(&'a str, &'static [u8])], is_bold: bool) -> Option<(&'a str, &'static [u8])> {
    fonts.iter().find(|(name, _)| is_bold || !name.ends_with(":Bold")).copied()
}

/// A bold request served by a static regular face is emboldened by stroking its outlines.
fn needs_synthetic_bold(name: &str, bytes: &[u8], is_bold: bool) -> bool {
    is_bold && !name.ends_with(":Bold") && !has_weight_axis(bytes)
}

fn has_weight_axis(bytes: &[u8]) -> bool {
    FontRef::from_index(bytes, 0).is_ok_and(|font| font.axes().iter().any(|axis| axis.tag() == skrifa::raw::types::Tag::new(b"wght")))
}

#[derive(Debug)]
pub(crate) enum Item {
    Glyph {
        script: Script,
        id: u32,
        x: f32,
        y: f32,
        source: String,
    },
    Latin {
        text: String,
        x: f32,
    },
    /// Latin Extended-A letters WinAnsiEncoding lacks, set in the face's extended font.
    Ext {
        text: String,
        x: f32,
    },
    Cid {
        text: String,
        x: f32,
    },
}

pub(crate) struct Layout {
    pub items: Vec<Item>,
    pub width: f32,
}

/// The face that draws `ch`, given the face of the span it follows (`None` for the standard
/// fonts). Letters of a shaped script use that script's face; the dandas and the joiners and
/// direction marks stay in the face of the span they follow, so a cluster is never split. In a
/// line with Arabic, everything else the Arabic face draws is drawn from it. Line breaks never
/// are, so the fallback path draws them as spaces even when a face maps them.
fn face_for(ch: char, current: Option<Script>, maps: impl Fn(Script, char) -> bool) -> Option<Script> {
    if is_line_break(ch) {
        return None;
    }
    if let Some(script) = Script::of(ch).filter(|&script| maps(script, ch)) {
        return Some(script);
    }
    if let Some(script) = current
        && is_control(ch)
    {
        return Some(script);
    }
    // A danda or Vedic stress mark belongs to no one script: it joins the Indian-script text it
    // follows, or else any Indian-script face in the line that draws it.
    if is_shared_indic(ch) {
        let indic = [current, Some(Script::Devanagari), Some(Script::Gujarati)];
        if let Some(script) = indic.into_iter().flatten().find(|&script| script != Script::Arabic && maps(script, ch)) {
            return Some(script);
        }
    }
    if maps(Script::Arabic, ch) || is_control(ch) && maps(Script::Arabic, 'ا') {
        return Some(Script::Arabic);
    }
    None
}

/// Positions are in 1/1000 em, matching the Type3 font matrix.
pub(crate) fn layout(font: Font, text: &str, direction: TextDirection) -> Result<Layout, Error> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(Error("Shaped PDF text exceeds the 128 KiB per-line limit".into()));
    }
    let direction = if direction == TextDirection::Context { direction.resolve(text) } else { direction };
    // The faces of the scripts in the text; at least one must exist. A script with no face is
    // drawn like other text (and reported missing by `shaping`), but a face that exists and
    // can't be loaded is an error, whatever the other scripts load.
    let mut faces: [Option<(&'static Face, FontRef<'static>)>; 3] = [None, None, None];
    let mut missing = None;
    for script in scripts(text, bold(font)) {
        match face(script, bold(font))? {
            Some(face) => faces[script as usize] = Some((face, face.font()?)),
            None => {
                missing.get_or_insert(script);
            }
        }
    }
    if faces.iter().all(Option::is_none) {
        return Err(match missing {
            Some(script) => no_font(script),
            None => Error("This text needs no shaped PDF font".into()),
        });
    }
    let maps = |script: Script, ch: char| faces[script as usize].as_ref().is_some_and(|(_, raw)| raw.charmap().map(ch).is_some());
    let single_line: String = text.chars().map(|ch| if is_paragraph_break(ch) { ' ' } else { ch }).collect();
    let text = single_line.as_str();
    let bidi = BidiInfo::new(text, direction.level());
    let mut layout = Layout { items: Vec::new(), width: 0.0 };
    for para in &bidi.paragraphs {
        let (levels, runs) = bidi.visual_runs(para, para.range.clone());
        for run in runs {
            let rtl = levels.get(run.start).is_some_and(|level| level.is_rtl());
            let run_text = text.get(run.clone()).ok_or_else(|| Error("Invalid PDF text boundary".into()))?;
            let mut spans = Vec::new();
            let mut start = 0;
            let mut current: Option<Option<Script>> = None;
            for (i, ch) in run_text.char_indices() {
                let chosen = face_for(ch, current.flatten(), maps);
                if current.is_some_and(|face| face != chosen) {
                    spans.push((start..i, current.flatten()));
                    start = i;
                }
                current = Some(chosen);
            }
            spans.push((start..run_text.len(), current.flatten()));
            if rtl {
                spans.reverse();
            }
            for (span, script) in spans {
                let part = run_text.get(span.clone()).ok_or_else(|| Error("Invalid PDF text boundary".into()))?;
                let Some((script, (face, raw))) = script.and_then(|script| Some((script, faces[script as usize].as_ref()?))) else {
                    let part = part.chars().map(|ch| if is_line_break(ch) { ' ' } else { ch });
                    let part: Vec<char> = if rtl { part.rev().map(mirror_ansi).collect() } else { part.collect() };
                    for run in part.chunk_by(|a, b| run_kind(*a) == run_kind(*b)) {
                        let (text, x) = (run.iter().collect(), layout.width);
                        layout.width += run.iter().map(|&ch| f32::from(font.char_width(ch))).sum::<f32>();
                        layout.items.push(match run.first().map(|&ch| run_kind(ch)) {
                            Some(Run::Cid) => Item::Cid { text, x },
                            Some(Run::Ext) => Item::Ext { text, x },
                            _ => Item::Latin { text, x },
                        });
                    }
                    continue;
                };
                let shaper = face.data.shaper(raw).instance(Some(&face.instance)).build();
                let units = shaper.units_per_em();
                if units <= 0 {
                    return Err(Error(format!("{} PDF font has invalid units per em", script.name())));
                }
                let scale = 1000.0 / units as f32;
                let mut buffer = UnicodeBuffer::new();
                buffer.push_str(part);
                buffer.set_pre_context(run_text.get(..span.start).unwrap_or_default());
                buffer.set_post_context(run_text.get(span.end..).unwrap_or_default());
                buffer.set_direction(if rtl { Direction::RightToLeft } else { Direction::LeftToRight });
                buffer.set_flags(harfrust::BufferFlags::REMOVE_DEFAULT_IGNORABLES);
                if part.chars().any(|ch| Script::of(ch) == Some(script)) {
                    buffer.set_script(script.tag());
                }
                buffer.guess_segment_properties();
                let shaped = shaper.shape(buffer, harfrust::ShapeOptions::new());
                let mut clusters: Vec<_> = shaped.glyph_infos().iter().map(|g| g.cluster as usize).collect();
                clusters.push(part.len());
                clusters.sort_unstable();
                clusters.dedup();
                let mut previous_cluster = None;
                for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
                    if info.glyph_id == 0 {
                        return Err(Error(format!("The {} PDF font produced a missing glyph", script.name())));
                    }
                    let cluster = info.cluster as usize;
                    let source = if previous_cluster == Some(cluster) {
                        String::new()
                    } else {
                        let index = clusters.binary_search(&cluster).map_err(|_| Error("Invalid PDF glyph cluster".into()))?;
                        let end = clusters.get(index + 1).copied().ok_or_else(|| Error("Invalid PDF glyph cluster".into()))?;
                        part.get(cluster..end).ok_or_else(|| Error("Invalid PDF glyph cluster".into()))?.to_string()
                    };
                    previous_cluster = Some(cluster);
                    layout.items.push(Item::Glyph {
                        script,
                        id: info.glyph_id,
                        x: layout.width + pos.x_offset as f32 * scale,
                        y: pos.y_offset as f32 * scale,
                        source,
                    });
                    layout.width += pos.x_advance as f32 * scale;
                }
            }
        }
    }
    Ok(layout)
}

pub(crate) fn vertical_extents(font: Font, text: &str, direction: TextDirection) -> Result<(f32, f32), Error> {
    let layout = layout(font, text, direction)?;
    let (mut ascent, mut descent) = (0.0_f32, 0.0_f32);
    for item in layout.items {
        match item {
            Item::Glyph { script, id, y, .. } => {
                let face = loaded_face(script, font)?;
                let raw = face.font()?;
                let location = skrifa::instance::LocationRef::new(face.instance.coords());
                let (bottom, top) = if let Some(bounds) = raw.glyph_metrics(Size::new(1000.0), location).bounds(id.into()) {
                    (bounds.y_min, bounds.y_max)
                } else {
                    // A glyph that can't be drawn is left blank (see `Subset::insert`) and adds no height.
                    let mut pen = Pen::default();
                    let drawn = raw
                        .outline_glyphs()
                        .get(id.into())
                        .is_some_and(|glyph| glyph.draw(DrawSettings::unhinted(Size::new(1000.0), location), &mut pen).is_ok());
                    if !drawn {
                        pen = Pen::default();
                    }
                    if pen.full {
                        return Err(Error(format!("{} PDF glyph exceeds the outline size limit", script.name())));
                    }
                    (pen.bounds[1], pen.bounds[3])
                };
                ascent = ascent.max(y + top);
                descent = descent.max(-y - bottom);
            }
            Item::Latin { .. } | Item::Ext { .. } | Item::Cid { .. } => {
                ascent = ascent.max(800.0);
                descent = descent.max(220.0);
            }
        }
    }
    Ok((ascent, descent))
}

/// Whether standard-font `text` is drawn in its logical order, unchanged.
pub(crate) fn is_logical_order(text: &str, direction: TextDirection) -> bool {
    direction != TextDirection::RightToLeft && !text.chars().any(is_control)
}

/// Bidi reordering for standard-font text requires no optional Arabic font.
pub(crate) fn latin_visual(text: &str, direction: TextDirection) -> Result<Cow<'_, str>, Error> {
    if is_logical_order(text, direction) {
        return Ok(Cow::Borrowed(text));
    }
    if text.len() > MAX_TEXT_BYTES {
        return Err(Error("Bidirectional PDF text exceeds the 128 KiB per-line limit".into()));
    }
    let single_line: String = text.chars().map(|ch| if is_paragraph_break(ch) { ' ' } else { ch }).collect();
    let text = single_line.as_str();
    let bidi = BidiInfo::new(text, direction.level());
    let mut out = String::with_capacity(text.len());
    for para in &bidi.paragraphs {
        let (levels, runs) = bidi.visual_runs(para, para.range.clone());
        for run in runs {
            let part = text.get(run.clone()).unwrap_or_default();
            if levels.get(run.start).is_some_and(|level| level.is_rtl()) {
                out.extend(part.chars().rev().filter(|ch| !is_control(*ch)).map(mirror_ansi));
            } else {
                out.extend(part.chars().filter(|ch| !is_control(*ch)));
            }
        }
    }
    Ok(Cow::Owned(out))
}

fn mirror_ansi(ch: char) -> char {
    match ch {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        '‹' => '›',
        '›' => '‹',
        other => other,
    }
}

fn is_line_break(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Bidi paragraph separators (class B). A drawn line is one paragraph: left in, they would split it
/// into paragraphs laid out left to right, swapping the parts of a right-to-left line.
fn is_paragraph_break(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{1C}'..='\u{1E}' | '\u{85}' | '\u{2029}')
}

/// The dandas (U+0964, U+0965) and the Vedic stress marks (U+0951, U+0952), which the Indian
/// scripts share.
fn is_shared_indic(ch: char) -> bool {
    matches!(ch, '\u{0951}' | '\u{0952}' | '\u{0964}' | '\u{0965}')
}

fn is_control(ch: char) -> bool {
    matches!(ch, '\u{061c}' | '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

#[derive(Default)]
pub(crate) struct Subset {
    keys: BTreeMap<(Script, u32, bool, bool, String), usize>,
    glyphs: Vec<Glyph>,
    bytes: usize,
    /// Some text on the page set a run in the CJK CID font, so the page must declare it.
    pub(crate) uses_cid: bool,
    /// The faces (by [`Font::index`]) whose Latin Extended-A font some text on the page used.
    pub(crate) uses_ext: [bool; FONT_COUNT],
    /// Scripts (a [`Script::bit`] mask) with a glyph whose outline couldn't be drawn, left blank.
    pub(crate) missing: u8,
}

struct Glyph {
    path: String,
    width: f32,
    source: String,
    bounds: [f32; 4],
    emboldened: bool,
}

/// The Type3 glyph procedure: a filled outline, also stroked in the text colour when emboldened.
fn glyph_procedure(glyph: &Glyph) -> String {
    if glyph.emboldened {
        format!("{} 0 d0\n{} w 1 j\n{}B\n", n(glyph.width), n(SYNTHETIC_BOLD_STROKE), glyph.path)
    } else {
        format!("{} 0 d0\n{}f\n", n(glyph.width), glyph.path)
    }
}

impl Subset {
    fn insert(&mut self, font: Font, script: Script, id: u32, source: String) -> Result<usize, Error> {
        let key = (script, id, bold(font), italic(font), source.clone());
        if let Some(index) = self.keys.get(&key) {
            return Ok(*index);
        }
        if self.glyphs.len() >= MAX_SUBSET_GLYPHS {
            return Err(Error("PDF page has too many distinct shaped glyphs".into()));
        }
        let face = loaded_face(script, font)?;
        let raw = face.font()?;
        let location = skrifa::instance::LocationRef::new(face.instance.coords());
        let width = raw.glyph_metrics(Size::new(1000.0), location).advance_width(id.into()).unwrap_or(0.0);
        let mut pen = Pen { shear: if italic(font) { 0.212_556_56 } else { 0.0 }, ..Default::default() };
        // A glyph the face can't draw is left blank, keeping its advance, and its script is
        // reported missing: one damaged glyph doesn't stop the rest of the document.
        let drawn = raw
            .outline_glyphs()
            .get(id.into())
            .is_some_and(|glyph| glyph.draw(DrawSettings::unhinted(Size::new(1000.0), location), &mut pen).is_ok());
        if !drawn {
            pen = Pen::default();
            self.missing |= script.bit();
        }
        if pen.full || self.bytes.saturating_add(pen.path.len()).saturating_add(source.len().saturating_mul(2)) > MAX_SUBSET_BYTES {
            return Err(Error("Shaped PDF outlines exceed the page size limit".into()));
        }
        let index = self.glyphs.len();
        self.bytes += pen.path.len() + source.len() * 2;
        let emboldened = face.synthetic_bold;
        let grow = if emboldened { SYNTHETIC_BOLD_STROKE / 2.0 } else { 0.0 };
        let [x0, y0, x1, y1] = pen.bounds;
        self.glyphs.push(Glyph { path: pen.path, width, source, bounds: [x0 - grow, y0 - grow, x1 + grow, y1 + grow], emboldened });
        self.keys.insert(key, index);
        Ok(index)
    }

    pub(crate) fn text(&mut self, font: Font, text: &str, size: f32, direction: TextDirection) -> Result<String, Error> {
        let layout = layout(font, text, direction)?;
        let mut out = format!("/Span << /ActualText {} >> BDC\nBT\n", unicode_string(text, true));
        for item in layout.items {
            match item {
                Item::Glyph { script, id, x, y, source } => {
                    let index = self.insert(font, script, id, source)?;
                    let _ = writeln!(
                        out,
                        "/A{} {} Tf 1 0 0 1 {} {} Tm <{:02X}> Tj",
                        index / 255 + 1,
                        n(size),
                        n(x * size / 1000.0),
                        n(y * size / 1000.0),
                        index % 255 + 1
                    );
                }
                Item::Latin { text, x } => {
                    let _ = writeln!(out, "/F{} {} Tf 1 0 0 1 {} 0 Tm {} Tj", font.index() + 1, n(size), n(x * size / 1000.0), pdf_string(&text));
                }
                Item::Ext { text, x } => {
                    if let Some(used) = self.uses_ext.get_mut(font.index()) {
                        *used = true;
                    }
                    let _ = writeln!(
                        out,
                        "/F{} {} Tf 1 0 0 1 {} 0 Tm {} Tj",
                        EXT_FONT + font.index() + 1,
                        n(size),
                        n(x * size / 1000.0),
                        pdf_ext_string(&text)
                    );
                }
                Item::Cid { text, x } => {
                    self.uses_cid = true;
                    let _ = writeln!(out, "/F{} {} Tf 1 0 0 1 {} 0 Tm {} Tj", CID_FONT + 1, n(size), n(x * size / 1000.0), pdf_utf16_string(&text));
                }
            }
        }
        out.push_str("ET\nEMC");
        Ok(out)
    }

    /// Outlines a wholly shaped label directly as stroked glyph paths (no glyph interiors), or
    /// returns `None` when the layout contains non-glyph runs that must use the text path.
    pub(crate) fn outline_paths(
        &mut self,
        font: Font,
        text: &str,
        size: f32,
        direction: TextDirection,
        stroke: (Rgb, f32),
        outer: [f64; 6],
    ) -> Result<Option<String>, Error> {
        let (color, width) = stroke;
        let layout = layout(font, text, direction)?;
        if layout.items.iter().any(|item| !matches!(item, Item::Glyph { .. })) {
            return Ok(None);
        }
        // The shared font-size cap, so the outline matches the filled or invisible front.
        let size = size.min(10_000.0);
        let scale = f64::from(size) / 1000.0;
        let mut paths = String::new();
        for item in layout.items {
            if let Item::Glyph { script, id, x, y, source } = item {
                let index = self.insert(font, script, id, source)?;
                let glyph = &self.glyphs[index];
                // Geometry is transformed into page space and stroked with an identity CTM, so
                // non-uniform camera foreshortening and shear cannot distort the outline width.
                let (sx, sy) = (scale * f64::from(x), scale * f64::from(y));
                let (a, b, c, d) = (outer[0] * scale, outer[1] * scale, outer[2] * scale, outer[3] * scale);
                let (e, f) = (outer[0] * sx + outer[2] * sy + outer[4], outer[1] * sx + outer[3] * sy + outer[5]);
                let before = paths.len();
                transform_path(&glyph.path, [a, b, c, d, e, f], &mut paths);
                if paths.len() > MAX_OUTLINE_BODY || paths.len() == before {
                    return Ok(None);
                }
            }
        }
        let mut out = String::from("/Artifact BMC\nq\n");
        crate::push_rgb(&mut out, color, true);
        let _ = writeln!(out, " {:.6} w 1 j 1 J\n[] 0 d\n{paths}S\nQ\nEMC", f64::from(width));
        Ok(Some(out))
    }

    /// Writes the subset fonts into `out` and returns their page resource entries.
    pub(crate) fn write_objects(&self, next: &mut u32, out: &mut craft_pdf::classic::Writer) -> Result<String, Error> {
        let mut resources = String::new();
        for (batch, glyphs) in self.glyphs.chunks(255).enumerate() {
            let id = *next;
            let cmap_id = id + 1;
            *next += 2;
            let mut procs = String::new();
            let mut names = String::new();
            let mut widths = String::new();
            let mut mappings = Vec::new();
            let mut bounds = [0.0_f32; 4];
            for (i, glyph) in glyphs.iter().enumerate() {
                let code = i + 1;
                let _ = write!(procs, "/g{code} {} 0 R ", *next);
                let _ = write!(names, "/g{code} ");
                let _ = write!(widths, "{} ", n(glyph.width));
                let body = glyph_procedure(glyph);
                out.stream(*next, "", body.as_bytes())?;
                *next += 1;
                bounds[0] = bounds[0].min(glyph.bounds[0]);
                bounds[1] = bounds[1].min(glyph.bounds[1]);
                bounds[2] = bounds[2].max(glyph.bounds[2]);
                bounds[3] = bounds[3].max(glyph.bounds[3]);
                if !glyph.source.is_empty() {
                    mappings.push(format!("<{code:02X}> {}\n", unicode_string(&glyph.source, false)));
                }
            }
            let mut cmap = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /GridCraftShapedUnicode def\n/CMapType 2 def\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n".to_string();
            for group in mappings.chunks(100) {
                let _ = writeln!(cmap, "{} beginbfchar", group.len());
                for mapping in group {
                    cmap.push_str(mapping);
                }
                cmap.push_str("endbfchar\n");
            }
            cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
            out.stream(cmap_id, "", cmap.as_bytes())?;
            out.object(id,
                &format!(
                    "<< /Type /Font /Subtype /Type3 /Name /GridCraftShaped /FontBBox [{} {} {} {}] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << {procs}>> /Encoding << /Type /Encoding /Differences [1 {names}] >> /FirstChar 1 /LastChar {} /Widths [{widths}] /Resources << >> /ToUnicode {cmap_id} 0 R >>",
                    n(bounds[0]),
                    n(bounds[1]),
                    n(bounds[2]),
                    n(bounds[3]),
                    glyphs.len()
                ),
            )?;
            let _ = write!(resources, "/A{} {id} 0 R ", batch + 1);
        }
        Ok(resources)
    }
}

/// Upper bound on the generated shaped-outline path body before giving up to the bounded fallback.
const MAX_OUTLINE_BODY: usize = 4 << 20;

/// Transforms the glyph path (font units, operators `m`, `l`, `c`, `h`) into page coordinates,
/// appending the result to `out`.
fn transform_path(path: &str, m: [f64; 6], out: &mut String) {
    let [a, b, c, d, e, f] = m;
    let mut nums: Vec<f64> = Vec::with_capacity(6);
    let tf = |x: f64, y: f64| (a * x + c * y + e, b * x + d * y + f);
    for tok in path.split_whitespace() {
        if let Ok(v) = tok.parse::<f64>() {
            nums.push(v);
            continue;
        }
        match tok {
            "m" | "l" if nums.len() >= 2 => {
                let (x, y) = tf(nums[0], nums[1]);
                let _ = writeln!(out, "{:.6} {:.6} {tok}", x, y);
            }
            "c" if nums.len() >= 6 => {
                let (x1, y1) = tf(nums[0], nums[1]);
                let (x2, y2) = tf(nums[2], nums[3]);
                let (x3, y3) = tf(nums[4], nums[5]);
                let _ = writeln!(out, "{:.6} {:.6} {:.6} {:.6} {:.6} {:.6} c", x1, y1, x2, y2, x3, y3);
            }
            "h" => out.push_str("h\n"),
            _ => {}
        }
        nums.clear();
    }
}

pub(crate) fn unicode_string(text: &str, bom: bool) -> String {
    let mut out = if bom { "<FEFF".to_string() } else { "<".to_string() };
    for unit in text.encode_utf16() {
        let _ = write!(out, "{unit:04X}");
    }
    out.push('>');
    out
}

#[derive(Default)]
struct Pen {
    path: String,
    point: [f32; 2],
    bounds: [f32; 4],
    shear: f32,
    full: bool,
}

impl Pen {
    fn point(&mut self, x: f32, y: f32) -> [f32; 2] {
        let x = x + self.shear * y;
        self.bounds[0] = self.bounds[0].min(x);
        self.bounds[1] = self.bounds[1].min(y);
        self.bounds[2] = self.bounds[2].max(x);
        self.bounds[3] = self.bounds[3].max(y);
        [x, y]
    }
    fn op(&mut self, value: &str) {
        if self.path.len().saturating_add(value.len()) > MAX_OUTLINE_BYTES {
            self.full = true;
        }
        if !self.full {
            self.path.push_str(value);
        }
    }
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        let [px, py] = self.point(x, y);
        self.op(&format!("{} {} m\n", n(px), n(py)));
        self.point = [x, y];
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let [px, py] = self.point(x, y);
        self.op(&format!("{} {} l\n", n(px), n(py)));
        self.point = [x, y];
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.curve_to(
            self.point[0] + (cx - self.point[0]) * 2.0 / 3.0,
            self.point[1] + (cy - self.point[1]) * 2.0 / 3.0,
            x + (cx - x) * 2.0 / 3.0,
            y + (cy - y) * 2.0 / 3.0,
            x,
            y,
        );
    }
    fn curve_to(&mut self, cx: f32, cy: f32, dx: f32, dy: f32, x: f32, y: f32) {
        let [cx, cy] = self.point(cx, cy);
        let [dx, dy] = self.point(dx, dy);
        let [px, py] = self.point(x, y);
        self.op(&format!("{} {} {} {} {} {} c\n", n(cx), n(cy), n(dx), n(dy), n(px), n(py)));
        self.point = [x, y];
    }
    fn close(&mut self) {
        self.op("h\n");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fallback_mirrors_only_paired_ansi_punctuation() {
        let visual: String = "(مرحبا)".chars().rev().map(super::mirror_ansi).collect();
        assert_eq!(visual, "(ابحرم)");
        assert_eq!("[(<«‹abc›»>)]".chars().rev().map(super::mirror_ansi).collect::<String>(), "[(<«‹cba›»>)]");
    }

    #[test]
    fn a_bold_request_served_by_a_static_regular_face_is_emboldened() {
        assert!(super::needs_synthetic_bold("craft:Noto Sans Arabic:Regular", b"static", true));
        assert!(!super::needs_synthetic_bold("craft:Noto Sans Arabic:Regular", b"static", false));
        assert!(!super::needs_synthetic_bold("craft:Noto Sans Arabic:Bold", b"static", true));
        let glyph =
            |emboldened| super::Glyph { path: "0 0 m 10 0 l 10 10 l h\n".into(), width: 500.0, source: String::new(), bounds: [0.0; 4], emboldened };
        assert_eq!(super::glyph_procedure(&glyph(false)), "500 0 d0\n0 0 m 10 0 l 10 10 l h\nf\n");
        assert_eq!(super::glyph_procedure(&glyph(true)), "500 0 d0\n30 w 1 j\n0 0 m 10 0 l 10 10 l h\nB\n");
    }

    #[test]
    fn line_breaks_never_use_the_embedded_face() {
        use super::{Script, face_for};
        let everything = |_: Script, _: char| true;
        // An Arabic face that draws Arabic letters only.
        let arabic = |script: Script, ch: char| script == Script::Arabic && super::Script::of(ch) == Some(Script::Arabic);
        for ch in ['\n', '\r', '\u{2028}', '\u{2029}'] {
            assert_eq!(face_for(ch, Some(Script::Arabic), everything), None, "{ch:?}");
        }
        assert_eq!(face_for('م', None, arabic), Some(Script::Arabic));
        assert_eq!(face_for('\u{200f}', None, arabic), Some(Script::Arabic), "a direction mark joins the Arabic face");
        assert_eq!(face_for('A', None, arabic), None);
    }

    #[test]
    fn joiners_and_dandas_stay_with_the_indian_script_text_they_follow() {
        use super::{Script, face_for};
        // Faces that draw their own script's letters and the dandas, and nothing else.
        let indic = |script: Script, ch: char| script != Script::Arabic && (Script::of(ch) == Some(script) || matches!(ch, '।' | '॥'));
        assert_eq!(face_for('\u{200d}', Some(Script::Gujarati), indic), Some(Script::Gujarati), "ZWJ inside a Gujarati conjunct");
        assert_eq!(face_for('\u{200c}', Some(Script::Devanagari), indic), Some(Script::Devanagari));
        assert_eq!(face_for('।', Some(Script::Gujarati), indic), Some(Script::Gujarati), "Gujarati borrows the Devanagari danda");
        assert_eq!(face_for('।', None, indic), Some(Script::Devanagari), "a danda after a space still draws");
        assert_eq!(face_for(' ', Some(Script::Gujarati), indic), None, "spaces and Latin stay in the standard font");
        assert_eq!(face_for('1', Some(Script::Devanagari), indic), None);
        // The Vedic stress marks are shared like the dandas; Devanagari Extended-A is Devanagari.
        assert_eq!(Script::of('\u{0951}'), None);
        let with_accents = |script: Script, ch: char| indic(script, ch) || script != Script::Arabic && matches!(ch, '\u{0951}' | '\u{0952}');
        assert_eq!(face_for('\u{0951}', Some(Script::Gujarati), with_accents), Some(Script::Gujarati), "an accent stays on its Gujarati base");
        assert_eq!(Script::of('\u{11b00}'), Some(Script::Devanagari), "Devanagari head mark");
    }

    #[test]
    fn coverage_counts_dandas_and_leaves_out_removed_controls() {
        use super::{Script, uncovered};
        let gujarati = [false, false, true];
        let arabic = [true, false, false];
        // A Gujarati face that draws its letters but no danda, and an Arabic face without U+061C.
        let letters_only = |script: Script, ch: char| Script::of(ch) == Some(script) && ch != '\u{061c}';
        let with_dandas = |script: Script, ch: char| letters_only(script, ch) || script != Script::Arabic && matches!(ch, '।' | '॥');
        assert_eq!(uncovered(gujarati, "ગુજરાતી", letters_only), 0);
        assert_eq!(uncovered(gujarati, "ગુજરાતી।", with_dandas), 0, "the face draws the danda");
        assert_eq!(uncovered(gujarati, "ગુજરાતી।", letters_only), Script::Gujarati.bit(), "the danda falls back to a missing glyph");
        let no_ja = |script: Script, ch: char| letters_only(script, ch) && ch != 'જ';
        assert_eq!(uncovered(gujarati, "ગુજરાતી", no_ja), Script::Gujarati.bit(), "a letter the face lacks");
        assert_eq!(uncovered(gujarati, "ગુ\u{200d}જ", letters_only), 0, "a joiner is no missing glyph");
        assert_eq!(uncovered(arabic, "مرحبا\u{061c}", letters_only), 0, "the shaper removes U+061C");
        assert_eq!(uncovered(arabic, "مرحبا।", letters_only), 0, "a danda in Arabic text is not an Indian-script gap");
    }

    #[test]
    fn only_faces_that_allow_outline_subsets_are_embedded() {
        // OS/2 version 4 (current): exactly one usage permission.
        for (fs_type, allowed, what) in [
            (0x0000, true, "installable"),
            (0x0004, true, "preview and print"),
            (0x0008, true, "editable (Nirmala UI)"),
            (0x0002, false, "restricted licence"),
            (0x0003, false, "restricted with the reserved bit"),
            (0x0001, false, "the reserved bit alone"),
            (0x000a, false, "restricted and editable together"),
            (0x000c, false, "two permissions together"),
            (0x0108, false, "no subsetting"),
            (0x0208, false, "bitmap embedding only"),
        ] {
            assert_eq!(super::outline_subset_allowed(4, fs_type), allowed, "version 4, {fs_type:#06x}: {what}");
        }
        // Versions 0–2: the least restrictive permission set applies.
        for (fs_type, allowed, what) in [
            (0x0000, true, "installable"),
            (0x000a, true, "restricted and editable: editable wins"),
            (0x0006, true, "restricted and preview: preview wins"),
            (0x0002, false, "restricted licence"),
            (0x0003, false, "restricted with the reserved bit: nothing permissive"),
        ] {
            assert_eq!(super::outline_subset_allowed(1, fs_type), allowed, "version 1, {fs_type:#06x}: {what}");
        }
        // GridCraft's export policy refuses bits 8 and 9 on every version, older tables included.
        for version in 0..=5 {
            for fs_type in [0x0100, 0x0108, 0x0200, 0x0204] {
                assert!(!super::outline_subset_allowed(version, fs_type), "version {version}, {fs_type:#06x}");
            }
        }
    }

    #[test]
    fn an_unreadable_font_file_does_not_end_the_search() {
        use super::Script;
        let installed = super::system_font_dirs();
        let unreadable = std::env::temp_dir().join(format!("gridcraft-unreadable-font-{}", std::process::id()));
        // A folder where a font file should be: opening or reading it fails.
        std::fs::create_dir_all(unreadable.join("Nirmala.ttc")).unwrap();
        std::fs::create_dir_all(unreadable.join("NotoSansDevanagari-Regular.ttf")).unwrap();
        assert!(
            matches!(super::find_face(Script::Devanagari, &[], std::slice::from_ref(&unreadable), false), Ok(None)),
            "with no other face, the text is reported missing rather than failing the export"
        );
        if matches!(super::find_face(Script::Devanagari, &[], &installed, false), Ok(Some(_))) {
            let dirs: Vec<_> = std::iter::once(unreadable.clone()).chain(installed).collect();
            assert!(matches!(super::find_face(Script::Devanagari, &[], &dirs, false), Ok(Some(_))), "an installed face after it is still found");
        }
        let _ = std::fs::remove_dir_all(&unreadable);
    }

    #[test]
    fn no_bundled_or_installed_face_is_not_an_error() {
        for script in super::Script::ALL {
            for bold in [false, true] {
                assert!(matches!(super::find_face(script, &[], &[], bold), Ok(None)));
                assert!(matches!(super::find_face(script, &[], &[std::env::temp_dir().join("gridcraft-no-fonts-here")], bold), Ok(None)));
            }
        }
    }

    #[test]
    fn bundled_faces_match_the_requested_weight() {
        const REGULAR: &[u8] = b"regular";
        const BOLD: &[u8] = b"bold";
        let bold_first = [("Noto Sans Arabic:Bold", BOLD), ("Noto Sans Arabic", REGULAR)];
        assert_eq!(super::bundled_match(&bold_first, false), Some(REGULAR));
        assert_eq!(super::bundled_match(&bold_first, true), Some(BOLD));
        assert_eq!(super::bundled_match(&[("Noto Sans Arabic", REGULAR)], true), None);
        assert_eq!(super::bundled_match(&[], false), None);
        assert_eq!(super::bundled_fallback(&[("Noto Sans Arabic:Bold", BOLD)], false), None);
        assert_eq!(super::bundled_fallback(&[("Noto Sans Arabic:Regular", REGULAR)], true), Some(("Noto Sans Arabic:Regular", REGULAR)));
    }
}
