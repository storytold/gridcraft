#[cfg(not(target_arch = "wasm32"))]
use super::Arc;
use super::FontDefinitions;
use super::font_setup::HanOrder;
#[cfg(not(target_arch = "wasm32"))]
use super::font_setup::{in_dirs, try_load};

/// Non-Latin script families whose system fallback faces are loaded on demand.
///
/// Symbols (`sys-symbols`, `sys-symbols-2`) are excluded because interface chrome draws arrows,
/// check marks and geometric shapes from startup; they stay loaded whenever system fonts are used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FallbackScripts(u16);

impl FallbackScripts {
    pub const EMPTY: Self = Self(0);
    pub const HAN: Self = Self(1 << 0);
    pub const HANGUL: Self = Self(1 << 1);
    pub const THAI: Self = Self(1 << 2);
    pub const LAO: Self = Self(1 << 3);
    pub const HEBREW: Self = Self(1 << 4);
    pub const ARABIC: Self = Self(1 << 5);
    pub const DEVANAGARI: Self = Self(1 << 6);
    pub const BENGALI: Self = Self(1 << 7);
    pub const GURMUKHI: Self = Self(1 << 8);
    pub const GUJARATI: Self = Self(1 << 9);
    pub const ODIA: Self = Self(1 << 10);
    pub const TAMIL: Self = Self(1 << 11);
    pub const TELUGU: Self = Self(1 << 12);
    pub const KANNADA: Self = Self(1 << 13);
    pub const MALAYALAM: Self = Self(1 << 14);
    pub const ALL: Self = Self((1 << 15) - 1);

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Scripts required by the interface chrome for `language`.
    pub const fn of_language(language: crate::i18n::Language) -> Self {
        match language {
            crate::i18n::Language::Zh | crate::i18n::Language::Ja => Self::HAN,
            crate::i18n::Language::Ko => Self::HANGUL,
            _ => Self::EMPTY,
        }
    }

    /// The fallback script needed to draw `c`, or [`Self::EMPTY`] for ASCII, Latin, Greek,
    /// Cyrillic and symbols already covered by the UI/cell/symbol faces.
    pub const fn of_char(c: char) -> Self {
        let cp = c as u32;
        if cp < 0x0590 {
            return Self::EMPTY;
        }
        match cp {
            0x0590..=0x05FF | 0xFB1D..=0xFB4F => Self::HEBREW,
            0x0600..=0x06FF | 0x0750..=0x077F | 0x0870..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFC => Self::ARABIC,
            0x0900..=0x097F | 0xA8E0..=0xA8FF | 0x11B00..=0x11B5F => Self::DEVANAGARI,
            0x0980..=0x09FF => Self::BENGALI,
            0x0A00..=0x0A7F => Self::GURMUKHI,
            0x0A80..=0x0AFF => Self::GUJARATI,
            0x0B00..=0x0B7F => Self::ODIA,
            0x0B80..=0x0BFF => Self::TAMIL,
            0x0C00..=0x0C7F => Self::TELUGU,
            0x0C80..=0x0CFF => Self::KANNADA,
            0x0D00..=0x0D7F => Self::MALAYALAM,
            0x0E00..=0x0E7F => Self::THAI,
            0x0E80..=0x0EFF => Self::LAO,
            0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xFFA0..=0xFFDC => Self::HANGUL,
            0x2E80..=0x312F
            | 0x3190..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF9F
            | 0xFFE0..=0xFFEF
            | 0x1B000..=0x1B16F
            | 0x20000..=0x3FFFF => Self::HAN,
            _ => Self::EMPTY,
        }
    }

    /// Scans `text` for needed fallback scripts; zero-allocation and O(1)-fast on pure ASCII.
    pub fn of_text(text: &str) -> Self {
        if text.is_ascii() {
            return Self::EMPTY;
        }
        let mut scripts = Self::EMPTY;
        for c in text.chars() {
            scripts |= Self::of_char(c);
            if scripts == Self::ALL {
                break;
            }
        }
        scripts
    }
}

impl std::ops::BitOr for FallbackScripts {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for FallbackScripts {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Loads the requested system non-Latin fallback faces (one file per script family, plus the UI
/// symbol faces) and returns their keys so every family can carry them as fallback. egui's bundled
/// fonts have no coverage beyond Latin, so without this a Thai, Hebrew, Japanese or Chinese
/// workbook shows tofu boxes even though the text was read correctly. Script faces load only once
/// `scripts` includes them, avoiding tens of MB of unused system fonts at startup.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn load_fallback(fonts: &mut FontDefinitions, han: HanOrder, scripts: FallbackScripts) -> Vec<String> {
    let loaded = if scripts.contains(FallbackScripts::ARABIC) { preferred_file(fonts, fontconfig_arabic()) } else { Vec::new() };
    load_faces(fonts, fallback_faces_for(han, scripts), loaded)
}

/// The preferred Arabic file, once [`load_preferred_arabic`] has loaded it: a file that failed to
/// load must not keep the system Arabic faces out of the chains.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn preferred_file(fonts: &FontDefinitions, preferred: Option<(String, u32)>) -> Vec<String> {
    preferred.filter(|_| fonts.font_data.contains_key(PREFERRED_ARABIC)).map(|(path, _)| path).into_iter().collect()
}

/// Loads the first candidate of each fallback face that loads and returns their keys. `loaded`
/// holds the files already loaded as a fallback face. A file serves at most one key: the
/// region-merged Noto Sans CJK .ttc found for Han also carries Hangul (and Tahoma carries both Thai
/// and Hebrew), so loading it again for a later script would only duplicate tens of MB in memory.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn load_faces(fonts: &mut FontDefinitions, faces: Vec<(&'static str, Vec<(String, u32)>)>, mut loaded: Vec<String>) -> Vec<String> {
    let mut keys = Vec::new();
    for (key, cands) in faces {
        for (path, index) in &cands {
            if loaded.contains(path) {
                break; // a face loaded for an earlier script already covers this one
            }
            if let Some(mut fd) = try_load(&[(path.as_str(), *index)]) {
                // CJK text shares the Latin baseline; symbols and emoji keep box centering.
                fd.tweak.set_baseline_fallback(key.starts_with("sys-cjk-"));
                fonts.font_data.insert(key.to_string(), Arc::new(fd));
                keys.push(key.to_string());
                loaded.push(path.clone());
                break;
            }
        }
    }
    keys
}

#[cfg(target_arch = "wasm32")]
pub(super) fn load_fallback(_fonts: &mut FontDefinitions, _han: HanOrder, _scripts: FallbackScripts) -> Vec<String> {
    Vec::new()
}

/// The face fontconfig prefers for Arabic leads the script faces (#229), ahead of the system and
/// bundled Arabic faces.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn load_preferred_arabic(fonts: &mut FontDefinitions) -> Vec<String> {
    let Some((path, index)) = fontconfig_arabic() else { return Vec::new() };
    let Some(fd) = try_load(&[(path.as_str(), index)]) else { return Vec::new() };
    fonts.font_data.insert(PREFERRED_ARABIC.into(), Arc::new(fd));
    vec![PREFERRED_ARABIC.into()]
}

#[cfg(target_arch = "wasm32")]
pub(super) fn load_preferred_arabic(_fonts: &mut FontDefinitions) -> Vec<String> {
    Vec::new()
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) const PREFERRED_ARABIC: &str = "sys-arabic-preferred";

/// Every system fallback key managed by [`load_fallback`] and [`load_preferred_arabic`], including
/// the UI symbol faces.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const FALLBACK_KEYS: &[&str] = &[
    PREFERRED_ARABIC,
    "sys-cjk-han-ja",
    "sys-cjk-han-zh",
    "sys-cjk-hangul",
    "sys-thai",
    "sys-lao",
    "sys-hebrew",
    "sys-arabic",
    "sys-devanagari",
    "sys-bengali",
    "sys-gurmukhi",
    "sys-gujarati",
    "sys-odia",
    "sys-tamil",
    "sys-telugu",
    "sys-kannada",
    "sys-malayalam",
    "sys-symbols",
    "sys-symbols-2",
];

/// The face fontconfig prefers for Arabic, such as a Vazirmatn the user set as their Arabic font
/// (#229), kept only when it has Arabic letters. Asked once per process.
#[cfg(all(unix, not(target_os = "macos")))]
pub(super) fn fontconfig_arabic() -> Option<(String, u32)> {
    static PREFERRED: std::sync::OnceLock<Option<(String, u32)>> = std::sync::OnceLock::new();
    PREFERRED
        .get_or_init(|| {
            let out = std::process::Command::new("fc-match").args(["--format=%{file}\n%{index}\n", ":lang=ar"]).output().ok()?;
            let (file, index) = parse_fc_match(&String::from_utf8_lossy(&out.stdout)).filter(|_| out.status.success())?;
            let bytes = crate::fonts::read_font(std::path::Path::new(&file))?;
            covers_arabic(&bytes, index).then_some((file, index))
        })
        .clone()
}

#[cfg(all(not(target_arch = "wasm32"), not(all(unix, not(target_os = "macos")))))]
pub(super) fn fontconfig_arabic() -> Option<(String, u32)> {
    None
}

/// The file and face index from `fc-match --format='%{file}\n%{index}\n'`. fontconfig packs a
/// variable font's named instance into the upper 16 bits of the index; only the face index is kept.
#[cfg(all(unix, not(target_os = "macos")))]
pub(super) fn parse_fc_match(out: &str) -> Option<(String, u32)> {
    let mut lines = out.lines().map(str::trim);
    let file = lines.next().filter(|file| !file.is_empty())?;
    let index = lines.next().and_then(|index| index.parse::<u32>().ok()).map_or(0, |packed| packed & 0xFFFF);
    Some((file.to_owned(), index))
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) fn covers_arabic(bytes: &[u8], index: u32) -> bool {
    use skrifa::MetadataProvider;
    skrifa::FontRef::from_index(bytes, index).is_ok_and(|font| "العربية".chars().all(|ch| font.charmap().map(ch).is_some()))
}

/// Every fallback face we look for, in chain order: `(key, candidate files)`. One file per script
/// family is enough — epaint picks the first face with the glyph, and a script's glyphs live in one
/// file. Order only matters between faces that both cover a glyph (Japanese vs Chinese kanji), so
/// the interface language reorders the two Han entries and nothing else.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) fn fallback_faces(han: HanOrder) -> Vec<(&'static str, Vec<(String, u32)>)> {
    fallback_faces_for(han, FallbackScripts::ALL)
}

/// The fallback faces for `scripts` plus the UI symbol faces, in chain order.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn fallback_faces_for(han: HanOrder, scripts: FallbackScripts) -> Vec<(&'static str, Vec<(String, u32)>)> {
    let mut faces = Vec::new();
    if scripts.contains(FallbackScripts::HAN) {
        let ja = ("sys-cjk-han-ja", cjk_han_japanese());
        let zh = ("sys-cjk-han-zh", cjk_han_simplified());
        let (first, second) = match han {
            HanOrder::Japanese => (ja, zh),
            HanOrder::Chinese => (zh, ja),
        };
        faces.push(first);
        faces.push(second);
    }
    if scripts.contains(FallbackScripts::HANGUL) {
        faces.push(("sys-cjk-hangul", cjk_hangul()));
    }
    if scripts.contains(FallbackScripts::THAI) {
        faces.push(("sys-thai", thai()));
    }
    if scripts.contains(FallbackScripts::LAO) {
        faces.push(("sys-lao", lao()));
    }
    if scripts.contains(FallbackScripts::HEBREW) {
        faces.push(("sys-hebrew", hebrew()));
    }
    if scripts.contains(FallbackScripts::ARABIC) {
        faces.push(("sys-arabic", arabic()));
    }
    for (flag, key, script) in [
        (FallbackScripts::DEVANAGARI, "sys-devanagari", Indic::Devanagari),
        (FallbackScripts::BENGALI, "sys-bengali", Indic::Bengali),
        (FallbackScripts::GURMUKHI, "sys-gurmukhi", Indic::Gurmukhi),
        (FallbackScripts::GUJARATI, "sys-gujarati", Indic::Gujarati),
        (FallbackScripts::ODIA, "sys-odia", Indic::Odia),
        (FallbackScripts::TAMIL, "sys-tamil", Indic::Tamil),
        (FallbackScripts::TELUGU, "sys-telugu", Indic::Telugu),
        (FallbackScripts::KANNADA, "sys-kannada", Indic::Kannada),
        (FallbackScripts::MALAYALAM, "sys-malayalam", Indic::Malayalam),
    ] {
        if scripts.contains(flag) {
            faces.push((key, indic(script)));
        }
    }
    faces.push(("sys-symbols", symbols()));
    faces.push(("sys-symbols-2", symbols_more()));
    faces
}

/// Linux directories that hold CJK fonts across distributions: Debian/Ubuntu (`opentype/noto`,
/// `truetype/wqy`), Fedora (`google-noto-cjk`), Arch (`noto-cjk`, `wenquanyi`), ChromeOS's Linux
/// container (`chromeos/notocjk`, #1762), plus local and
/// flat layouts. Flatpak exposes the same host layouts through read-only font mounts.
#[cfg(not(target_arch = "wasm32"))]
const LINUX_CJK_DIRS: [&str; 22] = [
    // Flatpak mounts host fonts here without a broad filesystem permission. Keep the same
    // distribution layouts as below; /usr/share/fonts inside the sandbox belongs to the runtime.
    "/run/host/fonts/opentype/noto",
    "/run/host/fonts/google-noto-cjk",
    "/run/host/fonts/noto-cjk",
    "/run/host/fonts/truetype/noto",
    "/run/host/fonts/noto",
    "/run/host/fonts/truetype",
    "/run/host/fonts/TTF",
    "/run/host/fonts",
    "/run/host/local-fonts",
    "/run/host/local-fonts/noto-cjk",
    "/run/host/user-fonts",
    "/usr/share/fonts/opentype/noto",
    "/usr/share/fonts/google-noto-cjk",
    "/usr/share/fonts/noto-cjk",
    "/usr/share/fonts/truetype/noto",
    "/usr/share/fonts/noto",
    "/usr/share/fonts/truetype",
    "/usr/share/fonts/TTF",
    "/usr/share/fonts",
    "/usr/local/share/fonts",
    "/usr/local/share/fonts/noto-cjk",
    "/usr/share/fonts/chromeos/notocjk",
];

/// The Windows fonts folder (`%WINDIR%\Fonts`, or the default install location).
#[cfg(not(target_arch = "wasm32"))]
fn windows_fonts() -> String {
    std::env::var("WINDIR").map(|w| format!("{w}\\Fonts")).unwrap_or_else(|_| "C:\\Windows\\Fonts".into())
}

/// The Noto Sans CJK faces for one locale (`jp`, `sc`, `kr`): the per-locale OTF, then the
/// region-merged TTC at `face`, in every Linux font directory.
#[cfg(not(target_arch = "wasm32"))]
fn noto_cjk(locale: &str, face: u32) -> Vec<(String, u32)> {
    let mut v = Vec::new();
    for d in LINUX_CJK_DIRS {
        v.push((format!("{d}/NotoSansCJK{locale}-Regular.otf"), 0));
        v.push((format!("{d}/NotoSansCJK-Regular.ttc"), face));
    }
    v
}

/// Japanese Han + Kana faces (Japanese kanji glyph shapes).
///
/// The region-merged `NotoSansCJK-Regular.ttc` holds one face per locale (JP 0, KR 1, SC 2, TC 3,
/// HK 4) with the same glyph coverage, so the index only picks glyph shapes. Whichever Han list
/// comes first loads it; [`load_fallback`] does not load the same file again for the other.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn cjk_han_japanese() -> Vec<(String, u32)> {
    let mac = "/System/Library/Fonts";
    let win = windows_fonts();
    let mut v: Vec<(String, u32)> = Vec::new();
    v.push((format!("{win}\\YuGothR.ttc"), 0)); // Yu Gothic
    v.push((format!("{win}\\msgothic.ttc"), 0)); // MS Gothic
    v.push((format!("{mac}/ヒラギノ角ゴシック W3.ttc"), 0)); // Hiragino Sans
    v.extend(noto_cjk("jp", 0));
    v
}

/// Simplified Chinese Han faces. Loaded apart from the Japanese ones so a glyph one family lacks
/// (simplified-only hanzi in a Japanese font) still falls through to a real glyph.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn cjk_han_simplified() -> Vec<(String, u32)> {
    let mac = "/System/Library/Fonts";
    let win = windows_fonts();
    let mut v: Vec<(String, u32)> = vec![
        (format!("{win}\\msyh.ttc"), 0),            // Microsoft YaHei
        (format!("{win}\\simsun.ttc"), 0),          // SimSun
        (format!("{win}\\simhei.ttf"), 0),          // SimHei
        (format!("{mac}/Hiragino Sans GB.ttc"), 0), // ships on every recent macOS
        (format!("{mac}/PingFang.ttc"), 0),         // older macOS only; now a downloadable asset
    ];
    v.extend(noto_cjk("sc", 2));
    for d in LINUX_CJK_DIRS {
        v.push((format!("{d}/wqy/wqy-microhei.ttc"), 0));
        v.push((format!("{d}/wenquanyi/wqy-microhei.ttc"), 0));
        v.push((format!("{d}/wqy-microhei.ttc"), 0));
    }
    v
}

/// Hangul faces (Korean). The Han faces above that come from the region-merged Noto Sans CJK file
/// already carry Hangul; [`load_fallback`] then skips this list rather than load the file twice.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn cjk_hangul() -> Vec<(String, u32)> {
    let mac = "/System/Library/Fonts";
    let win = windows_fonts();
    let mut v: Vec<(String, u32)> = Vec::new();
    v.push((format!("{win}\\malgun.ttf"), 0)); // Malgun Gothic
    v.push((format!("{mac}/AppleSDGothicNeo.ttc"), 0));
    v.extend(noto_cjk("kr", 1));
    v
}

/// Thai faces. Windows ships Leelawadee UI and Tahoma/Microsoft Sans Serif (both carry Thai);
/// Linux font directories searched by the Thai and Hebrew faces, in priority order.
#[cfg(not(target_arch = "wasm32"))]
fn linux_noto_dirs() -> [&'static str; 5] {
    [
        "/usr/share/fonts/truetype/noto",
        "/usr/share/fonts/opentype/noto",
        "/usr/share/fonts/truetype",
        "/usr/share/fonts",
        "/usr/share/fonts/chromeos/noto", // ChromeOS's Linux container (#1762)
    ]
}

/// Faces for one script: Windows files under `WINDIR\Fonts` first, then macOS paths, then the
/// Noto/Linux files in every [`linux_noto_dirs`] directory, then the Fedora variable font.
#[cfg(not(target_arch = "wasm32"))]
fn script_fonts(win: &[&str], mac: &[&str], lin_files: &[&str], variable: &str) -> Vec<(String, u32)> {
    let w = windows_fonts();
    let mut v: Vec<(String, u32)> = win.iter().map(|f| (format!("{w}\\{f}"), 0)).collect();
    v.extend(mac.iter().map(|p| (p.to_string(), 0)));
    v.extend(in_dirs(&linux_noto_dirs(), lin_files).into_iter().map(|p| (p, 0)));
    v.push((variable.into(), 0));
    v
}

/// macOS has Thonburi; Linux usually has Noto Sans Thai or Garuda.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn thai() -> Vec<(String, u32)> {
    script_fonts(
        // Leelawadee UI, Tahoma, Microsoft Sans Serif
        &["LeelawUI.ttf", "tahoma.ttf", "micross.ttf"],
        &["/System/Library/Fonts/Supplemental/Thonburi.ttc", "/System/Library/Fonts/SukhumvitSet.ttc"],
        &["NotoSansThai-Regular.ttf", "tlwg/Garuda.ttf", "garuda/Garuda.ttf"],
        // Fedora ships the variable Noto Sans Thai; its default instance is Regular.
        "/usr/share/fonts/google-noto-vf/NotoSansThai[wght].ttf",
    )
}

/// Lao faces. Windows ships Leelawadee UI (and DokChampa on older versions); macOS has Lao Sangam
/// MN and Lao MN; Linux usually has Noto Sans Lao or Phetsarath OT.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn lao() -> Vec<(String, u32)> {
    let mac_sup = "/System/Library/Fonts/Supplemental";
    let win = windows_fonts();
    let lin = ["/usr/share/fonts/truetype/noto", "/usr/share/fonts/opentype/noto", "/usr/share/fonts/truetype", "/usr/share/fonts"];
    let mut v: Vec<(String, u32)> = vec![
        (format!("{win}\\LeelawUI.ttf"), 0), // Leelawadee UI
        (format!("{win}\\dokchamp.ttf"), 0), // DokChampa
        (format!("{mac_sup}/Lao Sangam MN.ttf"), 0),
        (format!("{mac_sup}/Lao MN.ttc"), 0),
    ];
    for d in lin {
        v.push((format!("{d}/NotoSansLao-Regular.ttf"), 0));
        v.push((format!("{d}/lao/Phetsarath_OT.ttf"), 0));
        v.push((format!("{d}/Phetsarath_OT.ttf"), 0));
    }
    v
}

/// Hebrew faces. Windows has David and FrankRuehl (and Tahoma/Courier New carry Hebrew); macOS has
/// Arial Hebrew and David; Linux usually has Noto Sans Hebrew or DejaVu Sans.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn hebrew() -> Vec<(String, u32)> {
    script_fonts(
        // David, FrankRuehl, Tahoma
        &["david.ttf", "frank.ttf", "tahoma.ttf"],
        &[
            "/System/Library/Fonts/ArialHB.ttc",
            "/System/Library/Fonts/SFHebrew.ttf",
            "/System/Library/Fonts/Supplemental/Arial Hebrew.ttf",
            "/System/Library/Fonts/Supplemental/David.ttf",
            "/System/Library/Fonts/LucidaGrande.ttc",
            "/System/Library/Fonts/Lucida Grande.ttc",
        ],
        &["NotoSansHebrew-Regular.ttf", "dejavu/DejaVuSans.ttf", "freefont/FreeSans.ttf"],
        "/usr/share/fonts/google-noto-vf/NotoSansHebrew[wght].ttf",
    )
}

/// Arabic faces. Windows has Tahoma, Arial and Segoe UI with Arabic; macOS has Geeza Pro; Linux
/// usually has Noto Sans Arabic or Noto Naskh Arabic. Installed Noto and Amiri faces found by the
/// font scan come last, for layouts the paths miss.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn arabic() -> Vec<(String, u32)> {
    let mut v = script_fonts(
        &["tahoma.ttf", "arial.ttf", "segoeui.ttf"],
        &["/System/Library/Fonts/GeezaPro.ttc", "/System/Library/Fonts/Supplemental/GeezaPro.ttc"],
        &["NotoSansArabic-Regular.ttf", "NotoNaskhArabic-Regular.ttf", "noto/NotoSansArabic-Regular.ttf", "noto/NotoNaskhArabic-Regular.ttf"],
        "/usr/share/fonts/google-noto-vf/NotoSansArabic[wght].ttf",
    );
    for family in ["Noto Sans Arabic", "Noto Naskh Arabic", "Amiri"] {
        v.extend(crate::fonts::faces_of(family).into_iter().map(|face| (face.path.to_string_lossy().into_owned(), face.index)));
    }
    v
}

/// The Indian scripts with a fallback face. epaint shapes every run with harfrust, so a face with
/// the script's OpenType tables is all conjuncts and reordered vowel signs need.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Indic {
    Devanagari,
    Bengali,
    Gurmukhi,
    Gujarati,
    Odia,
    Tamil,
    Telugu,
    Kannada,
    Malayalam,
}

/// Indian-script faces. Windows' Nirmala UI covers all nine scripts (loaded once, see
/// [`load_fallback`]), with the older per-script faces behind it; macOS ships Kohinoor, Noto and
/// Sangam MN faces; Linux and the BSDs usually have Noto Sans or Lohit.
/// A script's faces: Windows file, macOS files with the Regular face's index, Noto name, Lohit
/// directory and file.
#[cfg(not(target_arch = "wasm32"))]
type IndicFaces = (&'static str, &'static [(&'static str, u32)], &'static str, (&'static str, &'static str));

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn indic(script: Indic) -> Vec<(String, u32)> {
    let mac_sys = "/System/Library/Fonts";
    let mac_sup = "/System/Library/Fonts/Supplemental";
    let win = windows_fonts();
    // (Windows face, macOS faces with the Regular face's index, Noto name, Lohit directory and file)
    let (win_face, mac, noto, lohit): IndicFaces = match script {
        Indic::Devanagari => (
            "mangal.ttf",
            &[("{sys}/Kohinoor.ttc", 0), ("{sup}/Devanagari Sangam MN.ttc", 0), ("{sup}/ITFDevanagari.ttc", 0)],
            "Devanagari",
            ("lohit-devanagari", "Lohit-Devanagari"),
        ),
        Indic::Bengali => {
            ("vrinda.ttf", &[("{sys}/KohinoorBangla.ttc", 0), ("{sup}/Bangla Sangam MN.ttc", 0)], "Bengali", ("lohit-bengali", "Lohit-Bengali"))
        }
        Indic::Gurmukhi => {
            ("raavi.ttf", &[("{sup}/Gurmukhi Sangam MN.ttc", 0), ("{sup}/Gurmukhi MN.ttc", 0)], "Gurmukhi", ("lohit-punjabi", "Lohit-Gurmukhi"))
        }
        Indic::Gujarati => (
            "shruti.ttf",
            &[("{sys}/KohinoorGujarati.ttc", 3), ("{sup}/Gujarati Sangam MN.ttc", 0)],
            "Gujarati",
            ("lohit-gujarati", "Lohit-Gujarati"),
        ),
        Indic::Odia => ("kalinga.ttf", &[("{sys}/NotoSansOriya.ttc", 0), ("{sup}/Oriya Sangam MN.ttc", 0)], "Oriya", ("lohit-oriya", "Lohit-Odia")),
        Indic::Tamil => ("latha.ttf", &[("{sup}/Tamil Sangam MN.ttc", 0), ("{sup}/Tamil MN.ttc", 0)], "Tamil", ("lohit-tamil", "Lohit-Tamil")),
        Indic::Telugu => {
            ("gautami.ttf", &[("{sys}/KohinoorTelugu.ttc", 0), ("{sup}/Telugu Sangam MN.ttc", 0)], "Telugu", ("lohit-telugu", "Lohit-Telugu"))
        }
        Indic::Kannada => {
            ("tunga.ttf", &[("{sys}/NotoSansKannada.ttc", 3), ("{sup}/Kannada Sangam MN.ttc", 0)], "Kannada", ("lohit-kannada", "Lohit-Kannada"))
        }
        Indic::Malayalam => (
            "kartika.ttf",
            &[("{sup}/Malayalam Sangam MN.ttc", 0), ("{sup}/Malayalam MN.ttc", 0)],
            "Malayalam",
            ("lohit-malayalam", "Lohit-Malayalam"),
        ),
    };
    let mut v: Vec<(String, u32)> = vec![(format!("{win}\\Nirmala.ttc"), 0), (format!("{win}\\Nirmala.ttf"), 0), (format!("{win}\\{win_face}"), 0)];
    v.extend(mac.iter().map(|(m, index)| (m.replace("{sys}", mac_sys).replace("{sup}", mac_sup), *index)));
    let mut linux: Vec<String> = Vec::new();
    for d in ["truetype/noto", "opentype/noto", "google-noto", "noto", "TTF"] {
        linux.push(format!("{d}/NotoSans{noto}-Regular.ttf"));
    }
    // Fedora ships the variable Noto Sans faces; their default instance is Regular.
    linux.push(format!("google-noto-vf/NotoSans{noto}[wght].ttf"));
    let (dir, file) = lohit;
    for d in ["truetype/", ""] {
        linux.push(format!("{d}{dir}/{file}.ttf"));
    }
    // The system fonts, then the same layouts under a Flatpak sandbox's read-only host mounts.
    for root in ["/usr/share/fonts", "/run/host/fonts"] {
        v.extend(linux.iter().map(|f| (format!("{root}/{f}"), 0)));
    }
    for root in ["/usr/local/share/fonts", "/run/host/local-fonts"] {
        v.push((format!("{root}/noto/NotoSans{noto}-Regular.ttf"), 0));
        v.push((format!("{root}/{dir}/{file}.ttf"), 0));
    }
    v
}

/// Symbol faces behind the UI font. Interface fonts such as Noto Sans and Cantarell (and egui's
/// built-in Ubuntu) lack arrows, check marks, geometric shapes and keyboard symbols (▾ ✓ ✕ ▲ ↳ ⇧),
/// which then render as empty boxes (#197, #54). DejaVu Sans covers most of them; the paths cover
/// Debian/Ubuntu, Fedora and Arch layouts. [`load_fallback`] skips the file if Hebrew already
/// loaded it.
#[cfg(not(target_arch = "wasm32"))]
fn symbols() -> Vec<(String, u32)> {
    let win = std::env::var("WINDIR").map(|w| format!("{w}\\Fonts")).unwrap_or_else(|_| "C:\\Windows\\Fonts".into());
    let mut v: Vec<(String, u32)> = vec![(format!("{win}\\seguisym.ttf"), 0), ("/System/Library/Fonts/Apple Symbols.ttf".into(), 0)];
    for d in [
        "/usr/share/fonts/truetype/dejavu",
        "/usr/share/fonts/dejavu-sans-fonts",
        "/usr/share/fonts/TTF",
        "/usr/share/fonts/dejavu",
        "/usr/share/fonts/truetype/ttf-dejavu",
        "/usr/local/share/fonts/dejavu",
        "/usr/local/share/fonts",
    ] {
        v.push((format!("{d}/DejaVuSans.ttf"), 0));
    }
    v
}

/// A second symbol face for what the first lacks (⌘ and other technical symbols): Noto Sans
/// Symbols 2 where it is installed, or Segoe UI Symbol behind Segoe UI.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn symbols_more() -> Vec<(String, u32)> {
    let mut v: Vec<(String, u32)> = Vec::new();
    for d in [
        "/usr/share/fonts/noto",
        "/usr/share/fonts/truetype/noto",
        "/usr/share/fonts/opentype/noto",
        "/usr/share/fonts/google-noto-sans-symbols-2-fonts",
        "/usr/share/fonts/google-noto",
        "/usr/local/share/fonts/noto",
        "/usr/share/fonts/chromeos/noto",
    ] {
        v.push((format!("{d}/NotoSansSymbols2-Regular.ttf"), 0));
    }
    v
}

/// Whether any symbol fallback face is installed (tests skip their glyph checks without one).
pub fn symbol_face_installed() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        symbols().iter().chain(symbols_more().iter()).any(|(p, _)| std::path::Path::new(p).exists())
    }
    #[cfg(target_arch = "wasm32")]
    {
        false
    }
}
