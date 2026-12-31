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
    /// The file the face lives in.
    pub path: PathBuf,
    /// Face index within the file (collections hold several, e.g. a family's Regular and Bold).
    pub index: u32,
    /// Weight implied by the face's style name (400 = regular).
    pub weight: f32,
    /// Whether the style name reads as italic or oblique.
    pub italic: bool,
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

/// Weight implied by a style name (`"Bold"` → 700, `"Light"` → 300).
#[cfg(not(target_arch = "wasm32"))]
fn style_weight(style: &str) -> f32 {
    let s: String = style.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    const TABLE: &[(&str, f32)] = &[
        ("hairline", 100.0),
        ("thin", 100.0),
        ("extralight", 200.0),
        ("ultralight", 200.0),
        ("light", 300.0),
        ("medium", 500.0),
        ("demibold", 600.0),
        ("semibold", 600.0),
        ("extrabold", 800.0),
        ("ultrabold", 800.0),
        ("bold", 700.0),
        ("black", 900.0),
        ("heavy", 900.0),
    ];
    TABLE.iter().find(|(k, _)| s.contains(k)).map(|(_, w)| *w).unwrap_or(400.0)
}

impl Face {
    /// Whether the face goes by `name` in any language.
    pub fn answers_to(&self, name: &str) -> bool {
        self.names.iter().any(|n| n.eq_ignore_ascii_case(name))
    }
}

/// Whether a style name reads as italic or oblique.
#[cfg(not(target_arch = "wasm32"))]
fn style_italic(style: &str) -> bool {
    let s: String = style.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    s.contains("italic") || s.contains("oblique")
}

#[cfg(not(target_arch = "wasm32"))]
mod ot_names {
    use skrifa::MetadataProvider;
    use skrifa::raw::TableProvider;
    use skrifa::string::StringId;
    use unicode_normalization::UnicodeNormalization;

    /// Maximum characters inspected from a single `name` record before trimming, so a hostile
    /// 64 KB whitespace-only record cannot force O(32K) work per record.
    const MAX_NAME_SCAN_CHARS: usize = MAX_NAME_CHARS * 2;
    /// Maximum characters kept from one `name` record.
    const MAX_NAME_CHARS: usize = 128;
    /// Maximum matching `name` records decoded for one `StringId` lookup.
    pub(super) const MAX_NAME_RECORD_DECODES: usize = 256;
    /// Maximum style tokens considered when checking compact hyphen-tail abbreviations.
    const MAX_STYLE_WORDS: usize = 8;

    const RIBBI: &[&str] = &["regular", "normal", "bold", "italic", "oblique"];

    const STYLE_ATOMS: &[&str] = &[
        "ultracondensed",
        "extracondensed",
        "semicondensed",
        "ultraexpanded",
        "extraexpanded",
        "semiexpanded",
        "extralight",
        "ultralight",
        "extrabold",
        "ultrabold",
        "extrablack",
        "ultrablack",
        "condensed",
        "expanded",
        "extended",
        "semilight",
        "demilight",
        "semibold",
        "demibold",
        "hairline",
        "regular",
        "oblique",
        "normal",
        "italic",
        "medium",
        "narrow",
        "roman",
        "light",
        "black",
        "heavy",
        "book",
        "bold",
        "thin",
        "wide",
    ];

    /// A stale name ID 16 the face rejected, with its name ID 17.
    pub(super) struct Rejected {
        pub(super) family: String,
        pub(super) style: Option<String>,
    }

    /// Resolved English names for a face from its OpenType `name` table.
    pub(super) struct FaceNames {
        pub(super) family: String,
        pub(super) style: String,
        pub(super) rejected: Option<Rejected>,
    }

    struct NameFields<'a> {
        id16: &'a str,
        id1: &'a str,
        id2: Option<&'a str>,
        id17: Option<&'a str>,
        id4: Option<&'a str>,
        has_named_instances: bool,
    }

    /// Trim leading and trailing whitespace while bounding both inspected and stored characters so a
    /// hostile 64K-character record never spends unbounded CPU or memory.
    fn clean_name(chars: impl Iterator<Item = char>) -> Option<String> {
        let mut s: String = chars.take(MAX_NAME_SCAN_CHARS).skip_while(|c| c.is_whitespace()).take(MAX_NAME_CHARS).collect();
        s.truncate(s.trim_end().len());
        (!s.is_empty()).then_some(s)
    }

    fn base_style(style: &str) -> &str {
        style.split('{').next().unwrap_or(style).trim()
    }

    /// Characters preserved when comparing font family names: alphanumerics plus common combining
    /// marks (Latin/Greek/Cyrillic, Hebrew, Arabic, Thai, Lao) so diacritics, combining vowels, and
    /// tone marks distinguish distinct families (e.g. `"ก่า"` vs `"กา"`, `"กิ"` vs `"กี"`).
    fn is_family_char(c: char) -> bool {
        c.is_alphanumeric()
            || matches!(
                u32::from(c),
                0x0300..=0x036F
                    | 0x0591..=0x05BD
                    | 0x05BF
                    | 0x05C1..=0x05C2
                    | 0x05C4..=0x05C5
                    | 0x05C7
                    | 0x0610..=0x061A
                    | 0x064B..=0x065F
                    | 0x0670
                    | 0x06D6..=0x06DC
                    | 0x06DF..=0x06E4
                    | 0x06E7..=0x06E8
                    | 0x06EA..=0x06ED
                    | 0x08D3..=0x08FF
                    | 0x0E31
                    | 0x0E34..=0x0E39
                    | 0x0E3A
                    | 0x0E47..=0x0E4E
                    | 0x0EB1
                    | 0x0EB4..=0x0EB9
                    | 0x0EBC
                    | 0x0EC8..=0x0ECE
                    | 0x1AB0..=0x1AFF
                    | 0x1DC0..=0x1DFF
                    | 0xFE20..=0xFE2F
            )
    }

    fn norm(s: &str) -> String {
        s.nfc().filter(|c| is_family_char(*c)).flat_map(char::to_lowercase).collect()
    }

    /// Priority rank for Windows Unicode English `name` records: UCS-4 en-US, BMP en-US, then any
    /// other Windows English sublanguage (primary language ID `0x0009`). Language IDs `>= 0x8000`
    /// are OpenType format-1 `langTagRecord` indices, not Windows LCIDs.
    fn win_english_rank(platform: u16, encoding: u16, language: u16) -> Option<u8> {
        match (platform, encoding, language) {
            (3, 10, 0x0409) => Some(0),
            (3, 1, 0x0409) => Some(1),
            (3, 10, l) if l < 0x8000 && (l & 0x03FF) == 0x0009 => Some(2),
            (3, 1, l) if l < 0x8000 && (l & 0x03FF) == 0x0009 => Some(3),
            _ => None,
        }
    }

    fn win_english_name(font: &skrifa::FontRef<'_>, id: StringId) -> Option<String> {
        let table = font.name().ok()?;
        let data = table.string_data();
        let mut best: Option<(u8, String)> = None;
        let mut decoded = 0usize;
        for rec in table.name_record().iter().filter(|r| r.name_id() == id) {
            let Some(rank) = win_english_rank(rec.platform_id(), rec.encoding_id(), rec.language_id()) else { continue };
            if best.as_ref().is_some_and(|(r, _)| *r <= rank) {
                continue;
            }
            if decoded >= MAX_NAME_RECORD_DECODES {
                break;
            }
            decoded += 1;
            let Some(clean) = rec.string(data).ok().and_then(|s| clean_name(s.chars())) else { continue };
            best = Some((rank, clean));
            if rank == 0 {
                break;
            }
        }
        best.map(|(_, s)| s)
    }

    fn fallback_english_name(font: &skrifa::FontRef<'_>, id: StringId) -> Option<String> {
        let table = font.name().ok()?;
        let mut best: Option<(u8, String)> = None;
        let mut decoded = 0usize;
        for rec in
            table.name_record().iter().filter(|r| r.name_id() == id && win_english_rank(r.platform_id(), r.encoding_id(), r.language_id()).is_none())
        {
            let s = skrifa::string::LocalizedString::new(&table, rec);
            let rank = match s.language() {
                Some(l) if l.eq_ignore_ascii_case("en-us") => 0,
                Some(l) if l.eq_ignore_ascii_case("en") || l.as_bytes().get(..3).is_some_and(|p| p.eq_ignore_ascii_case(b"en-")) => 1,
                None => 2,
                Some(_) => 3,
            };
            if best.as_ref().is_some_and(|(r, _)| *r <= rank) {
                continue;
            }
            if decoded >= MAX_NAME_RECORD_DECODES {
                break;
            }
            decoded += 1;
            let Some(clean) = clean_name(s.chars()) else { continue };
            best = Some((rank, clean));
            if rank == 0 {
                break;
            }
        }
        best.map(|(_, s)| s)
    }

    fn name_for_id(font: &skrifa::FontRef<'_>, id: StringId) -> Option<String> {
        win_english_name(font, id).or_else(|| fallback_english_name(font, id))
    }

    fn is_ribbi_word(w: &str) -> bool {
        RIBBI.iter().any(|r| w.eq_ignore_ascii_case(r))
    }

    fn is_ribbi_style(style: &str) -> bool {
        let base = base_style(style);
        base.split_whitespace().all(is_ribbi_word)
            || matches!(norm(base).as_str(), "" | "regular" | "normal" | "bold" | "italic" | "oblique" | "bolditalic" | "boldoblique")
    }

    fn suffix_after_prefix(s: &str, norm_prefix: &str) -> Option<String> {
        if norm_prefix.is_empty() {
            return None;
        }
        let nfc: String = s.nfc().collect();
        let mut matched = 0;
        for (idx, c) in nfc.char_indices() {
            if !is_family_char(c) {
                continue;
            }
            for lc in c.to_lowercase() {
                if norm_prefix.get(matched..)?.starts_with(lc) {
                    matched += lc.len_utf8();
                } else {
                    return None;
                }
            }
            if matched == norm_prefix.len() {
                return nfc.get(idx + c.len_utf8()..).map(str::to_owned);
            }
        }
        None
    }

    fn starts_with_family_word(full: &str, norm_family: &str) -> bool {
        let Some(rest) = suffix_after_prefix(full, norm_family) else { return false };
        let Some(next) = rest.chars().next() else { return true };
        if !is_family_char(next) {
            return true;
        }
        let nfc: String = full.nfc().collect();
        let prev = nfc.strip_suffix(rest.as_str()).and_then(|head| head.chars().next_back());
        prev.is_some_and(|p| (p.is_lowercase() && next.is_uppercase()) || p.is_ascii_digit() != next.is_ascii_digit())
    }

    fn full_name_confirms_typographic(id4: Option<&str>, n16: &str, n1: &str) -> bool {
        id4.is_some_and(|full| starts_with_family_word(full, n16) && !norm(full).starts_with(n1))
    }

    fn suffix_matches_subfamily(suffix: &str, id1: &str, id2: Option<&str>, id17: Option<&str>) -> bool {
        let nsuf = norm(suffix);
        let Some(target) = id17.or(id2).map(norm).filter(|s| !s.is_empty()) else { return false };
        if nsuf.is_empty() {
            return false;
        }
        if nsuf == target {
            return true;
        }
        if id17.is_some() && id2.map(norm).is_some_and(|n2| !n2.is_empty() && format!("{nsuf}{n2}") == target) {
            return true;
        }
        (30..=31).contains(&id1.encode_utf16().count()) && target.starts_with(&nsuf)
    }

    fn is_subsequence(needle: &str, haystack: &str) -> bool {
        let mut hay = haystack.chars();
        needle.chars().all(|c| hay.any(|h| h == c))
    }

    fn style_word_abbrevs(word: &str) -> &'static [&'static str] {
        match word {
            "roman" => &["rg", "reg", "rm", "rom", "roman"],
            "regular" => &["rg", "reg", "regular"],
            "normal" => &["nm", "nrm", "rg", "reg", "normal"],
            "italic" => &["it", "ita", "ital", "italic", "ob", "obl"],
            "oblique" => &["ob", "obl", "oblique", "it", "ita"],
            "bold" => &["bd", "bld", "bold"],
            "semibold" => &["sb", "smb", "smbd", "semibold"],
            "demibold" => &["db", "dmb", "dmbd", "demibold"],
            "extrabold" => &["xb", "eb", "xbd", "ebd", "extrabold"],
            "ultrabold" => &["ub", "ubd", "ultrabold"],
            "light" => &["lt", "lgt", "light"],
            "semilight" => &["sl", "slt", "semilight"],
            "extralight" => &["xl", "el", "xlt", "elt", "extralight"],
            "ultralight" => &["ul", "ult", "ultralight"],
            "medium" => &["md", "med", "medium"],
            "thin" => &["th", "thn", "thin"],
            "black" => &["bk", "blk", "black"],
            "heavy" => &["hv", "hvy", "heavy"],
            "book" => &["bk", "book"],
            "condensed" => &["cn", "cnd", "cond", "condensed"],
            "semicondensed" => &["scn", "scnd", "semicondensed"],
            "extracondensed" => &["xcn", "ecn", "extracondensed"],
            "ultracondensed" => &["ucn", "ultracondensed"],
            "extended" => &["ex", "ext", "extended"],
            "expanded" => &["ex", "exp", "expanded"],
            "narrow" => &["nr", "nar", "narrow"],
            "wide" => &["wd", "wide"],
            _ => &[],
        }
    }

    fn match_word_abbrevs(abbr: &str, words: &[String], matched_any: bool) -> bool {
        if abbr.is_empty() {
            return matched_any;
        }
        let Some((first, rest_words)) = words.split_first() else {
            return false;
        };
        if abbr.strip_prefix(first.as_str()).is_some_and(|after| match_word_abbrevs(after, rest_words, true)) {
            return true;
        }
        if style_word_abbrevs(first).iter().any(|cand| abbr.strip_prefix(cand).is_some_and(|after| match_word_abbrevs(after, rest_words, true))) {
            return true;
        }
        if let Some((second, tail_words)) = rest_words.split_first() {
            let joined = format!("{first}{second}");
            return style_word_abbrevs(&joined)
                .iter()
                .any(|cand| abbr.strip_prefix(cand).is_some_and(|after| match_word_abbrevs(after, tail_words, true)));
        }
        false
    }

    fn split_compound_style(token: &str) -> Vec<String> {
        const MAX_LEN: usize = 64;
        let len = token.len();
        if !token.is_ascii() || len == 0 || len > MAX_LEN {
            return vec![token.to_owned()];
        }
        let mut prev = [None::<usize>; MAX_LEN + 1];
        let mut reach = [false; MAX_LEN + 1];
        reach[0] = true;
        for i in 0..len {
            if !reach[i] {
                continue;
            }
            for atom in STYLE_ATOMS {
                let end = i + atom.len();
                if end <= len && !reach[end] && token.get(i..end) == Some(*atom) {
                    reach[end] = true;
                    prev[end] = Some(i);
                }
            }
        }
        if !reach[len] {
            return vec![token.to_owned()];
        }
        let mut words = Vec::new();
        let mut end = len;
        while end > 0 {
            let Some(start) = prev[end] else { return vec![token.to_owned()] };
            words.push(token[start..end].to_owned());
            end = start;
        }
        words.reverse();
        words
    }

    fn matches_abbreviated_style_words(abbr: &str, style_words_str: &str) -> bool {
        if abbr.is_empty() || !abbr.is_ascii() {
            return false;
        }
        let words: Vec<String> = style_words_str
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .take(6)
            .flat_map(|w| split_compound_style(&w.to_ascii_lowercase()))
            .take(MAX_STYLE_WORDS)
            .collect();
        !words.is_empty() && match_word_abbrevs(abbr, &words, false)
    }

    fn strip_leading_digits<'a>(s: &'a str, digits: &str) -> Option<&'a str> {
        let trimmed = s.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
        let rest = trimmed.strip_prefix(digits)?;
        Some(rest.trim_start_matches(|c: char| !c.is_ascii_alphanumeric()))
    }

    fn hyphen_tail_matches_style(tail: &str, id17: Option<&str>) -> bool {
        if !tail.is_ascii() || tail.is_empty() || tail.chars().any(char::is_whitespace) {
            return false;
        }
        if is_compact_style_token(tail) {
            return true;
        }
        let Some(id17_raw) = id17 else { return false };
        let n17 = norm(id17_raw);
        let nt = norm(tail);
        if nt.is_empty() || n17.is_empty() {
            return false;
        }
        let digit_len = nt.bytes().take_while(u8::is_ascii_digit).count();
        if digit_len > 0 {
            let digits = &nt[..digit_len];
            if !n17.starts_with(digits) || n17.as_bytes().get(digit_len).is_some_and(u8::is_ascii_digit) {
                return false;
            }
            let tail_rest = &nt[digit_len..];
            if tail_rest.is_empty() {
                return true;
            }
            let Some(style_rest) = strip_leading_digits(id17_raw, digits) else { return false };
            return matches_abbreviated_style_words(tail_rest, style_rest);
        }
        matches_abbreviated_style_words(&nt, id17_raw)
    }

    fn legacy_base_abbreviates(id1: &str, id17: Option<&str>, n16: &str) -> bool {
        let base = if let Some(n17) = id17.map(norm).filter(|s| !s.is_empty())
            && let Some(stripped) = norm(id1).strip_suffix(&n17)
            && !stripped.is_empty()
        {
            stripped.to_owned()
        } else if let Some((h, t)) = id1.rsplit_once('-')
            && !h.is_empty()
            && hyphen_tail_matches_style(t, id17)
        {
            norm(h)
        } else {
            norm(id1)
        };
        if base.chars().count() < 3 || base.chars().next() != n16.chars().next() {
            return false;
        }
        if n16.starts_with(&base) && !(30..=31).contains(&id1.encode_utf16().count()) {
            return false;
        }
        is_subsequence(&base, n16)
    }

    fn is_compact_style_token(token: &str) -> bool {
        const MAX_LEN: usize = 64;
        let len = token.len();
        if !token.is_ascii() || len == 0 || len > MAX_LEN {
            return false;
        }
        let mut dp = [false; MAX_LEN + 1];
        dp[0] = true;
        for i in 0..len {
            if !dp[i] {
                continue;
            }
            for atom in STYLE_ATOMS {
                let end = i + atom.len();
                if end <= len && token.get(i..end).is_some_and(|s| s.eq_ignore_ascii_case(atom)) {
                    dp[end] = true;
                }
            }
        }
        dp[len]
    }

    fn is_style_suffix(s: &str) -> bool {
        let trimmed = s.trim_matches(|c: char| !is_family_char(c));
        if trimmed.is_empty() {
            return true;
        }
        trimmed.split(|c: char| !is_family_char(c)).filter(|w| !w.is_empty()).all(is_compact_style_token)
    }

    fn canonical_style_norm(s: &str) -> String {
        norm(s).replace("oblique", "italic").replace("roman", "regular").replace("normal", "regular")
    }

    fn typographic_family_matches(fields: &NameFields<'_>) -> bool {
        if fields.id1.eq_ignore_ascii_case(fields.id16) {
            return true;
        }
        let (n16, n1) = (norm(fields.id16), norm(fields.id1));
        if n16.is_empty() || n1.is_empty() {
            return false;
        }
        if n1 == n16 {
            return true;
        }
        if let Some(rest) = suffix_after_prefix(fields.id1, &n16) {
            let suffix = rest.trim_start_matches(|c: char| !is_family_char(c));
            if suffix.is_empty() {
                return true;
            }
            if fields.has_named_instances && fields.id17.is_none() {
                return suffix_matches_subfamily(suffix, fields.id1, fields.id2, fields.id17) || is_style_suffix(suffix);
            }
            let style_for_check = fields.id17.or(fields.id2).unwrap_or("Regular");
            let same_subfamily = fields.id17.is_none_or(|s17| norm(fields.id2.unwrap_or("Regular")) == norm(s17));
            if !same_subfamily || !is_ribbi_style(style_for_check) {
                return suffix_matches_subfamily(suffix, fields.id1, fields.id2, fields.id17) || is_style_suffix(suffix);
            }
            return is_ribbi_style(suffix);
        }
        if n16.starts_with(&n1) {
            if fields.id4.is_some_and(|full| starts_with_family_word(full, &n16)) {
                return true;
            }
            if fields.id4.is_some_and(|full| norm(full).starts_with(&n1)) {
                return false;
            }
            return (30..=31).contains(&fields.id1.encode_utf16().count());
        }
        if full_name_confirms_typographic(fields.id4, &n16, &n1) {
            return true;
        }
        let same_subfamily = fields.id17.is_none_or(|s17| norm(fields.id2.unwrap_or("Regular")) == norm(s17));
        if same_subfamily {
            return false;
        }
        legacy_base_abbreviates(fields.id1, fields.id17, &n16)
    }

    /// Whether `alias` still names a rejected stale typographic family (rather than `family`), so it
    /// must be dropped from alias lookup lists to avoid hijacking the parent family.
    pub(super) fn is_stale_alias(alias: &str, rejected: Option<&Rejected>, family: &str, style: &str) -> bool {
        let Some(Rejected { family: stale, style: stale_style }) = rejected else { return false };
        let (ns, nf) = (norm(stale), norm(family));
        if ns.is_empty() || ns == nf {
            return false;
        }
        let na = norm(alias);
        let nstyle = norm(style);
        let cstyle = canonical_style_norm(style);
        if !nf.is_empty()
            && na != ns
            && let Some(fork_rest) = suffix_after_prefix(alias, &nf)
        {
            let nr = norm(&fork_rest);
            if nr.is_empty() || (!nstyle.is_empty() && canonical_style_norm(&fork_rest) == cstyle) {
                return false;
            }
        }
        let Some(rest) = suffix_after_prefix(alias, &ns) else { return false };
        let crest = canonical_style_norm(&rest);
        is_style_suffix(&rest)
            || (!nstyle.is_empty() && crest == cstyle)
            || stale_style.as_deref().map(canonical_style_norm).is_some_and(|s| !s.is_empty() && crest == s)
    }

    /// A face's resolved family and style names, validating name ID 16 against legacy ID 1 so a
    /// forked font carrying a stale parent ID 16 keeps its own family name.
    pub(super) fn face_names(f: &skrifa::FontRef<'_>) -> Option<FaceNames> {
        let id16 = name_for_id(f, StringId::TYPOGRAPHIC_FAMILY_NAME);
        let id1 = name_for_id(f, StringId::FAMILY_NAME);
        let id17 = name_for_id(f, StringId::TYPOGRAPHIC_SUBFAMILY_NAME);
        let id2 = name_for_id(f, StringId::SUBFAMILY_NAME);
        let id4 = name_for_id(f, StringId::FULL_NAME);
        let has_named_instances = f.named_instances().iter().next().is_some();
        let use_typographic = id16.as_deref().is_some_and(|t| {
            id1.as_deref().is_none_or(|l| {
                typographic_family_matches(&NameFields {
                    id16: t,
                    id1: l,
                    id2: id2.as_deref(),
                    id17: id17.as_deref(),
                    id4: id4.as_deref(),
                    has_named_instances,
                })
            })
        });
        let rejected = (!use_typographic).then(|| id16.clone().map(|family| Rejected { family, style: id17.clone() })).flatten();
        let family = if use_typographic { id16? } else { id1.or(id16)? };
        let style = if rejected.is_some() { id2.or(id17) } else { id17.or(id2) };
        Some(FaceNames { family, style: style.unwrap_or_else(|| "Regular".into()), rejected })
    }

    /// Collects non-stale family aliases across `family_ids`, bounded to `max_names` total names.
    pub(super) fn collect_aliases(f: &skrifa::FontRef<'_>, family_ids: &[StringId], resolved: &FaceNames, names: &mut Vec<String>, max_names: usize) {
        for id in family_ids {
            for raw in f.localized_strings(*id).take(MAX_NAME_RECORD_DECODES) {
                if names.len() >= max_names {
                    return;
                }
                let Some(s) = clean_name(raw.chars()) else { continue };
                if is_stale_alias(&s, resolved.rejected.as_ref(), &resolved.family, &resolved.style) {
                    continue;
                }
                if !names.iter().any(|n| n.eq_ignore_ascii_case(&s)) {
                    names.push(s);
                }
            }
        }
    }
}

/// Every face in `data` as `(index, family, names, style)`, where `names` holds every family name
/// (see [`Face::names`]). Damaged data yields nothing, never a panic.
#[cfg(not(target_arch = "wasm32"))]
fn file_faces(data: &[u8]) -> Vec<(u32, String, Vec<String>, String)> {
    use skrifa::raw::FileRef;
    use skrifa::string::StringId;
    let count = match FileRef::new(data) {
        Ok(FileRef::Font(_)) => 1,
        Ok(FileRef::Collection(c)) => c.len(),
        Err(_) => return Vec::new(),
    };
    (0..count)
        .filter_map(|i| {
            let f = skrifa::FontRef::from_index(data, i).ok()?;
            let resolved = ot_names::face_names(&f)?;
            let family_ids: &[StringId] =
                if resolved.rejected.is_some() { &[StringId::FAMILY_NAME] } else { &[StringId::TYPOGRAPHIC_FAMILY_NAME, StringId::FAMILY_NAME] };
            let mut names = vec![resolved.family.clone()];
            ot_names::collect_aliases(&f, family_ids, &resolved, &mut names, MAX_FAMILY_NAMES);
            Some((i, resolved.family, names, resolved.style))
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
            for (index, family, names, style) in file_faces(&data) {
                out.push(Face { family, names, path: path.clone(), index, weight: style_weight(&style), italic: style_italic(&style) });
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
        for face in [Some(primary), pick_face(faces, false, false)] {
            let Some(face) = face else { continue };
            let key = face_key(face);
            if chain.contains(&key) {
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
        }
        let Some(drawn) = drawn else { continue };
        // Imitate what the drawn face lacks: italic when it is upright; bold when it is the family's
        // plain face (the family has no bold of its own, or the bold file couldn't be read).
        let own_bold = pick_face(faces, false, italic).is_none_or(|plain| face_key(plain) != face_key(primary));
        set_synthetic(&role, SLANT, italic && !drawn.italic);
        set_synthetic(&role, BOLD, bold && (face_key(drawn) != face_key(primary) || !own_bold));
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
    fn style_names_map_to_weight_and_slant() {
        assert_eq!(style_weight("Bold"), 700.0);
        assert_eq!(style_weight("SemiBold Italic"), 600.0);
        assert_eq!(style_weight("Regular"), 400.0);
        assert_eq!(style_weight("Light Oblique"), 300.0);
        assert!(style_italic("Bold Italic") && style_italic("Oblique"));
        assert!(!style_italic("Bold"));
        // The weight table is checked in order, so "extralight" wins over "light".
        assert_eq!(style_weight("ExtraLight"), 200.0);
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
        let face = Face { family: "Ubuntu".into(), names: vec!["Ubuntu".into()], path, index: 0, weight: 300.0, italic: false };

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
            Face { family: family.into(), names: vec![family.into()], path, index: 0, weight, italic }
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
        // Bold and italic faces whose files can't be read: the regular face draws them, imitated.
        let gone = |file: &str, weight: f32, italic: bool| Face { path: dir.join(file), ..face("Gone", "gone.ttf", weight, italic) };
        let broken = [face("Gone", "gone.ttf", 400.0, false), gone("missing-b.ttf", 700.0, false), gone("missing-i.ttf", 400.0, true)];
        bound.extend(bind_faces(&mut fonts, "Gone", &broken));
        set_bound(bound);
        assert!(is_slanted("One Face", false) && is_slanted("One Face", true));
        assert!(is_emboldened("One Face", false) && is_emboldened("One Face", true));
        assert!(is_slanted("Gone", false) && is_emboldened("Gone", false), "the regular face stands in, imitated");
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
    fn font_with_raw_names(records: &[(u16, u16, u16, u16, &[u8])]) -> Vec<u8> {
        fn be(v: &mut Vec<u8>, x: u16) {
            v.extend_from_slice(&x.to_be_bytes());
        }
        let mut name: Vec<u8> = Vec::new();
        let mut strings: Vec<u8> = Vec::new();
        for x in [0, records.len() as u16, (6 + 12 * records.len()) as u16] {
            be(&mut name, x);
        }
        for (platform, encoding, language, id, bytes) in records {
            for x in [*platform, *encoding, *language, *id, bytes.len() as u16, strings.len() as u16] {
                be(&mut name, x);
            }
            strings.extend_from_slice(bytes);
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

    #[cfg(not(target_arch = "wasm32"))]
    fn font_with_names(records: &[(u16, u16, &str)]) -> Vec<u8> {
        let encoded: Vec<Vec<u8>> = records.iter().map(|(_, _, text)| text.encode_utf16().flat_map(u16::to_be_bytes).collect()).collect();
        let raw: Vec<(u16, u16, u16, u16, &[u8])> =
            records.iter().zip(&encoded).map(|((lang, id, _), bytes)| (3, 1, *lang, *id, bytes.as_slice())).collect();
        font_with_raw_names(&raw)
    }

    const EN: u16 = 0x0409;
    const KO: u16 = 0x0412;

    fn face(family: &str, names: &[&str], path: &str, weight: f32) -> Face {
        Face { family: family.into(), names: names.iter().map(|s| s.to_string()).collect(), path: path.into(), index: 0, weight, italic: false }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_face_keeps_its_family_names_in_every_language() {
        // Korean Excel saves `맑은 고딕`, so the Korean name has to be kept next to the English one (#1898).
        let font = font_with_names(&[(EN, 1, "Malgun Gothic"), (EN, 2, "Regular"), (KO, 1, "맑은 고딕"), (KO, 2, "보통")]);
        let faces = file_faces(&font);
        assert_eq!(faces.len(), 1);
        let (_, family, names, style) = &faces[0];
        assert_eq!(family, "Malgun Gothic", "the font list keeps the English name");
        assert_eq!(names, &["Malgun Gothic", "맑은 고딕"]);
        assert_eq!(style, "Regular");

        // Both name IDs are kept: a legacy family name (ID 1) names a single face (#1606).
        let font = font_with_names(&[(EN, 1, "Noto Sans KR Medium"), (EN, 2, "Regular"), (EN, 16, "Noto Sans KR"), (EN, 17, "Medium")]);
        let (_, family, names, _) = &file_faces(&font)[0];
        assert_eq!(family, "Noto Sans KR");
        assert_eq!(names, &["Noto Sans KR", "Noto Sans KR Medium"]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_name_table_full_of_names_is_capped() {
        let texts: Vec<String> = (0..100).map(|i| format!("Family {i}")).collect();
        let records: Vec<(u16, u16, &str)> = texts.iter().enumerate().map(|(i, t)| (0x0400 + i as u16, 1, t.as_str())).collect();
        let (_, _, names, _) = &file_faces(&font_with_names(&records))[0];
        assert_eq!(names.len(), MAX_FAMILY_NAMES);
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
        let f = Face { family: "Ubuntu".into(), names: vec!["Ubuntu".into(), "우분투".into()], path, index: 0, weight: 300.0, italic: false };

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
        assert!(faces.iter().any(|(_, family, names, _)| family == "Malgun Gothic" && names.iter().any(|n| n == "맑은 고딕")), "{faces:?}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn forked_thai_it9_with_stale_id16_keeps_own_family() {
        const TH: u16 = 0x041E;
        let forked = font_with_names(&[
            (EN, 1, "TH SarabunIT๙"),
            (EN, 2, "Regular"),
            (TH, 1, "TH SarabunIT๙"),
            (TH, 16, "TH SarabunPSK"),
            (EN, 16, "TH SarabunPSK"),
            (EN, 17, "Regular"),
        ]);
        let parent = font_with_names(&[(EN, 1, "TH SarabunPSK"), (EN, 2, "Regular"), (EN, 16, "TH SarabunPSK"), (EN, 17, "Regular")]);
        let forked_faces = file_faces(&forked);
        assert_eq!(forked_faces.len(), 1);
        assert_eq!(forked_faces[0].1, "TH SarabunIT๙");
        assert_eq!(forked_faces[0].2, &["TH SarabunIT๙"]);
        assert_eq!(forked_faces[0].3, "Regular");

        let to_face = |file: &str, parsed: &[(u32, String, Vec<String>, String)]| {
            let (index, family, names, style) = &parsed[0];
            Face {
                family: family.clone(),
                names: names.clone(),
                path: file.into(),
                index: *index,
                weight: style_weight(style),
                italic: style_italic(style),
            }
        };
        let f_forked = to_face("a/THSarabunIT9.ttf", &forked_faces);
        let f_parent = to_face("b/THSarabunPSK.ttf", &file_faces(&parent));
        for cat in [[f_forked.clone(), f_parent.clone()], [f_parent, f_forked]] {
            let psk = faces_named(&cat, "TH SarabunPSK");
            assert_eq!(psk.len(), 1);
            assert_eq!(psk[0].family, "TH SarabunPSK");
            let it9 = faces_named(&cat, "TH SarabunIT๙");
            assert_eq!(it9.len(), 1);
            assert_eq!(it9[0].family, "TH SarabunIT๙");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn typographic_family_handles_compound_id17_word_boundaries_marks_and_bounds() {
        // Legitimate compound ID 17 (`BoldItalic` vs prefix and abbreviated hyphen tail) keeps ID 16,
        // while unrelated hyphen tails (`-BdFork`) are rejected as stale.
        let compound_prefix = font_with_names(&[(EN, 1, "Acme Sans BoldItalic"), (EN, 2, "Regular"), (EN, 16, "Acme Sans"), (EN, 17, "BoldItalic")]);
        let parsed = file_faces(&compound_prefix);
        assert_eq!(parsed[0].1, "Acme Sans");
        assert_eq!(parsed[0].3, "BoldItalic");

        for id17 in ["Bold Italic", "BoldItalic", "bolditalic", "BOLDITALIC"] {
            let abbr =
                font_with_names(&[(EN, 1, "NHaasGroteskTXPro-BdIt"), (EN, 2, "Regular"), (EN, 16, "Neue Haas Grotesk Text Pro"), (EN, 17, id17)]);
            assert_eq!(file_faces(&abbr)[0].1, "Neue Haas Grotesk Text Pro", "ID 17 {id17:?}");

            let fork = font_with_names(&[
                (EN, 1, "NHaasGroteskTXPro-BdFork"),
                (EN, 2, "Regular"),
                (EN, 4, "NHaasGroteskTXPro-BdFork"),
                (EN, 16, "Neue Haas Grotesk Text Pro"),
                (EN, 17, id17),
            ]);
            assert_eq!(file_faces(&fork)[0].1, "NHaasGroteskTXPro-BdFork", "ID 17 {id17:?}");
        }

        // Word-boundary traps: `Acme B` inside `Acme Bold` and `TH Sarabun` inside `TH SarabunIT9` reject stale ID 16,
        // while `Family Pro` in `Family Pro Regular` is accepted.
        let word_trap = font_with_names(&[(EN, 1, "TH SarabunIT9"), (EN, 2, "Regular"), (EN, 16, "TH Sarabun"), (EN, 4, "TH SarabunIT9 Regular")]);
        let parsed = file_faces(&word_trap);
        assert_eq!(parsed[0].1, "TH SarabunIT9");
        assert_eq!(parsed[0].2, &["TH SarabunIT9"]);

        let acme_b = font_with_names(&[(EN, 1, "Acme"), (EN, 2, "Bold"), (EN, 4, "Acme Bold"), (EN, 16, "Acme B")]);
        assert_eq!(file_faces(&acme_b)[0].1, "Acme");

        let fam_pro =
            font_with_names(&[(EN, 1, "Family"), (EN, 2, "Regular"), (EN, 4, "Family Pro Regular"), (EN, 16, "Family Pro"), (EN, 17, "Regular")]);
        assert_eq!(file_faces(&fam_pro)[0].1, "Family Pro");

        // NFC equivalence keeps valid diacritic families together while Thai mark mismatch rejects.
        let nfc_ok = font_with_names(&[(EN, 1, "Cafe\u{0301} Sans Bold"), (EN, 2, "Regular"), (EN, 16, "Café Sans"), (EN, 17, "Bold")]);
        assert_eq!(file_faces(&nfc_ok)[0].1, "Café Sans");
        let thai_diff = font_with_names(&[(EN, 1, "ก\u{0e48}า Bold"), (EN, 2, "Regular"), (EN, 16, "กา"), (EN, 17, "Bold")]);
        assert_eq!(file_faces(&thai_diff)[0].1, "ก\u{0e48}า Bold");

        // Windows UTF-16BE English beats Mac Roman even with stale Mac records; Mac Roman 0x8E -> 'é';
        // `(3, 10)` UCS-4 non-BMP surrogates beat `(3, 1)`; >256 + huge whitespace records stay bounded.
        let mac_cafe = font_with_raw_names(&[(1, 0, 0, 1, b"Caf\x8E"), (1, 0, 0, 2, b"Regular")]);
        assert_eq!(file_faces(&mac_cafe)[0].1, "Café");

        let ucs4_font = font_with_raw_names(&[
            (3, 1, EN, 1, &"Win BMP".encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>()),
            (3, 10, EN, 1, &"Win Full 𝔄".encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>()),
            (3, 1, EN, 2, &"Regular".encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>()),
        ]);
        assert_eq!(file_faces(&ucs4_font)[0].1, "Win Full 𝔄");

        let u16be = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
        let long_ws = vec![b' '; 600];
        let f1 = u16be("GoodWin");
        let s1 = u16be("Regular");
        let ws16 = long_ws.iter().copied().flat_map(|b| [0u8, b]).collect::<Vec<u8>>();
        let mut raw_records: Vec<(u16, u16, u16, u16, &[u8])> =
            vec![(1, 0, 0, 1, b"StaleMac"), (1, 0, 0, 16, b"StaleMacParent"), (3, 1, EN, 1, &f1), (3, 1, EN, 2, &s1), (3, 1, EN, 16, &ws16)];
        for _ in 0..300 {
            raw_records.push((3, 1, 0x0407, 1, &f1));
        }
        let parsed = file_faces(&font_with_raw_names(&raw_records));
        assert_eq!(parsed[0].1, "GoodWin");
        assert!(parsed[0].2.len() <= MAX_FAMILY_NAMES);
    }
}
