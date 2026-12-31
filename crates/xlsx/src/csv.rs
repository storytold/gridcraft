//! CSV import and export (RFC 4180 with the usual real-world leniency). Decoding, delimiter
//! sniffing, the record parser and field quoting are `craft-csv`'s; this module turns records into
//! typed cells (with each column's date order) and writes a sheet.

use std::sync::Arc;

use gridcraft_core::date::{days_in_month_in, serial_from_ymd};
use gridcraft_core::parse::{Parsed, parse_input};
use gridcraft_core::{CellRef, DateSystem, MAX_COLS, MAX_ROWS, Value, col_to_letters};
use gridcraft_model::{Cell, CsvEncoding, NumFmt, Sheet, StyleId, Workbook};

use crate::{CsvOptions, IoError, ReadReport};

/// The largest CSV or tab-separated file written (bytes).
pub const MAX_CSV_BYTES: usize = 512 << 20;

/// Bytes one encode step writes into: encoding a 512 MiB CSV must not need a second copy of it
/// (larger than any single character the code pages here need, so every step makes progress).
const ENCODE_CHUNK: usize = 8 * 1024;

/// Windows-1252 code points for bytes 0x80–0x9F (others map to Latin-1).
const CP1252: [u32; 32] = [
    0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D, 0x8F, 0x90, 0x2018, 0x2019,
    0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178,
];

/// Windows-1256 code points for bytes 0x80–0xFF (unicode.org `CP1256.TXT`).
pub(crate) const CP1256: [u32; 128] = [
    0x20AC, 0x067E, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0679, 0x2039, 0x0152, 0x0686, 0x0698, 0x0688, 0x06AF, 0x2018,
    0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x06A9, 0x2122, 0x0691, 0x203A, 0x0153, 0x200C, 0x200D, 0x06BA, 0x00A0, 0x060C, 0x00A2, 0x00A3,
    0x00A4, 0x00A5, 0x00A6, 0x00A7, 0x00A8, 0x00A9, 0x06BE, 0x00AB, 0x00AC, 0x00AD, 0x00AE, 0x00AF, 0x00B0, 0x00B1, 0x00B2, 0x00B3, 0x00B4, 0x00B5,
    0x00B6, 0x00B7, 0x00B8, 0x00B9, 0x061B, 0x00BB, 0x00BC, 0x00BD, 0x00BE, 0x061F, 0x06C1, 0x0621, 0x0622, 0x0623, 0x0624, 0x0625, 0x0626, 0x0627,
    0x0628, 0x0629, 0x062A, 0x062B, 0x062C, 0x062D, 0x062E, 0x062F, 0x0630, 0x0631, 0x0632, 0x0633, 0x0634, 0x0635, 0x0636, 0x00D7, 0x0637, 0x0638,
    0x0639, 0x063A, 0x0640, 0x0641, 0x0642, 0x0643, 0x00E0, 0x0644, 0x00E2, 0x0645, 0x0646, 0x0647, 0x0648, 0x00E7, 0x00E8, 0x00E9, 0x00EA, 0x00EB,
    0x0649, 0x064A, 0x00EE, 0x00EF, 0x064B, 0x064C, 0x064D, 0x064E, 0x00F4, 0x064F, 0x0650, 0x00F7, 0x0651, 0x00F9, 0x0652, 0x00FB, 0x00FC, 0x200E,
    0x200F, 0x06D2,
];

/// Evidence that bytes which aren't UTF-8 are Windows-1256 Arabic rather than Windows-1252.
#[derive(Default)]
struct Cp1256Evidence {
    /// High bytes that decode to different characters in the two code pages, apart from invisible
    /// marks and ordinals after a digit.
    differing: usize,
    /// Of those, Arabic letters and Arabic punctuation (، ؛ ؟) in Windows-1256.
    arabic: usize,
    /// Arabic bytes next to an ASCII letter: Western accents sit inside Latin words, Arabic doesn't.
    arabic_touching_latin: usize,
    /// Accented Latin bytes the two code pages share, next to another high byte: Hebrew
    /// Windows-1255 letters land there, Arabic and Western text rarely do.
    shared_letters_in_runs: usize,
}

impl Cp1256Evidence {
    fn of(bytes: &[u8]) -> Self {
        let mut e = Self::default();
        for (i, &b) in bytes.iter().enumerate() {
            if b < 0x80 {
                continue;
            }
            let before = i.checked_sub(1).and_then(|j| bytes.get(j)).copied();
            let after = bytes.get(i + 1).copied();
            let next_to = |pred: fn(u8) -> bool| before.is_some_and(pred) || after.is_some_and(pred);
            if same_in_cp1252_and_cp1256(b) {
                if is_shared_latin_letter(b) && next_to(|x| x >= 0x80) {
                    e.shared_letters_in_runs += 1;
                }
                continue;
            }
            if is_invisible_mark(b) || is_ordinal_after_digit(b, before) {
                continue;
            }
            e.differing += 1;
            if is_cp1256_arabic(b) {
                e.arabic += 1;
                if next_to(|x| x.is_ascii_alphabetic()) {
                    e.arabic_touching_latin += 1;
                }
            }
        }
        e
    }

    /// Thresholds chosen against month, day and language names from 95 glibc locales (Western in
    /// Windows-1252, Arabic, Persian and Urdu in 1256, Hebrew and Yiddish in 1255) plus CSV samples.
    fn is_arabic(&self) -> bool {
        self.arabic >= 2
            && self.arabic * 10 >= self.differing * 9
            && self.arabic_touching_latin * 10 <= self.arabic * 3
            && self.shared_letters_in_runs * 20 <= self.arabic
    }
}

fn same_in_cp1252_and_cp1256(b: u8) -> bool {
    matches!(
        b,
        0x80 | 0x82..=0x89 | 0x8B..=0x8C | 0x91..=0x97 | 0x99 | 0x9B..=0x9C | 0xA0 | 0xA2..=0xA9 | 0xAB..=0xB9 | 0xBB..=0xBE | 0xD7 | 0xE0 | 0xE2 | 0xE7..=0xEB
            | 0xEE..=0xEF | 0xF4 | 0xF7 | 0xF9 | 0xFB..=0xFC
    )
}

/// ZWNJ, ZWJ, LRM and RLM: common inside Persian words and around Arabic cells, but no evidence
/// either way.
fn is_invisible_mark(b: u8) -> bool {
    matches!(b, 0x9D | 0x9E | 0xFD | 0xFE)
}

/// `º` and `ª` after a digit (`1º`, `2ª`) are Western ordinals, though Windows-1256 reads the bytes
/// as `؛` and `ھ`; either way they are no evidence.
fn is_ordinal_after_digit(b: u8, before: Option<u8>) -> bool {
    matches!(b, 0xAA | 0xBA) && before.is_some_and(|x| x.is_ascii_digit())
}

fn is_shared_latin_letter(b: u8) -> bool {
    matches!(b, 0xE0 | 0xE2 | 0xE7..=0xEB | 0xEE..=0xEF | 0xF4 | 0xF9 | 0xFB..=0xFC)
}

fn is_cp1256_arabic(b: u8) -> bool {
    matches!(
        b,
        0x81 | 0x8A | 0x8D..=0x90 | 0x98 | 0x9A | 0x9F | 0xA1 | 0xAA | 0xBA | 0xBF..=0xD6 | 0xD8..=0xDB | 0xDD..=0xDF | 0xE1 | 0xE3..=0xE6 | 0xEC..=0xED | 0xFF
    )
}

/// Whether text holds hiragana or full-width katakana: kana that only CP932 two-byte sequences
/// produce, so [`CsvEncoding::Auto`] can take it as proof the bytes really are Shift-JIS.
///
/// Half-width katakana deliberately does not count: every CP932 single byte from `0xA1` to `0xDF`
/// is a half-width katakana, and that range is `À`–`ß` and `¡`–`¿` in Windows-1252, so counting it
/// would read `Straße` or `Ärger` as Japanese.
fn has_kana(text: &str) -> bool {
    text.chars().any(|c| matches!(c, '\u{3040}'..='\u{30FF}'))
}

/// The CP932 evidence [`CsvEncoding::Auto`] needs when a clean decode holds no kana. A clean decode
/// alone is not enough: Windows-1252 smart quotes and accented letters are valid CP932 pairs too
/// (`‘a’b` is `0x91 0x61 0x92 0x62` and decodes as `疎鍛`), so counting pairs alone reads quoted
/// Western text as Japanese. Two measurements separate the two:
///
/// - at least 80% of the non-ASCII bytes are consumed by valid double-byte pairs — a Japanese text
///   is nearly all pairs, while a Windows-1252 word leaves its one-byte letters lone; and
/// - valid CP932 pairs outnumber the "high byte + ASCII letter" readings a Windows-1252 word has.
///   An accented letter followed by a letter is one of each, so `Prénom`, `Größe` and their kind
///   stay balanced and keep the Windows-1252 reading, while a kanji-only CSV's dense pairs win:
///   `東京都千代田区` is seven pairs against two such readings.
///
/// Two pairs are required, so a lone pair stays Windows-1252. A kanji-only file is therefore read
/// as Shift-JIS when its pairs are dense; a two-character value whose trails both happen to be
/// ASCII letters can still lose the coin toss and can be read by naming `shift_jis`.
fn cp932_evidence(bytes: &[u8]) -> bool {
    // Half-width katakana are single-byte CP932 characters in the same byte range as Windows-1252's
    // Latin-1 punctuation and uppercase accents (`0xA1`–`0xDF`), so they are evidence neither way:
    // they are left out of the ratio (half-width katakana alone never selects Shift-JIS — it has no
    // pairs at all).
    let is_ambiguous = |b: u8| matches!(b, 0xA1..=0xDF);
    let high = bytes.iter().filter(|&&b| b >= 0x80 && !is_ambiguous(b)).count();
    if high < 2 {
        return false;
    }
    let mut pairs = 0usize;
    let mut consumed = 0usize;
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let lead = matches!(b, 0x81..=0x9F | 0xE0..=0xFC);
        match bytes.get(i + 1) {
            Some(&trail) if lead && matches!(trail, 0x40..=0x7E | 0x80..=0xFC) => {
                pairs += 1;
                consumed += 1; // the lead is always a high, non-ambiguous byte
                if trail >= 0x80 && !is_ambiguous(trail) {
                    consumed += 1;
                }
                i += 2;
            }
            _ => i += 1,
        }
    }
    // The same high bytes read as a Windows-1252 character followed by a letter (`é` + `n`).
    let accent_pairs = bytes.windows(2).filter(|w| w[0] >= 0x80 && w[1].is_ascii_alphabetic()).count();
    pairs >= 2 && pairs > accent_pairs && consumed.saturating_mul(5) >= high.saturating_mul(4)
}

/// Whether text holds a CP932 private-use character (`U+E000`–`U+F8FF`). CP932 only produces
/// those from its user-defined area, so their presence means the bytes probably aren't CP932 at
/// all rather than a Japanese file: [`CsvEncoding::Auto`] then keeps the Windows-1252 reading.
fn has_private_use(text: &str) -> bool {
    text.chars().any(|c| matches!(c, '\u{E000}'..='\u{F8FF}'))
}

/// Windows-1252, the historical fallback: bytes 0x80–0x9F use their code points, others are Latin-1.
fn decode_cp1252(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| match b {
            0x80..=0x9F => char::from_u32(CP1252.get((b - 0x80) as usize).copied().unwrap_or(0xFFFD)).unwrap_or('\u{FFFD}'),
            _ => b as char,
        })
        .collect()
}

/// Windows-1256, Microsoft's Arabic ANSI code page: bytes 0x80–0xFF use the code points of
/// [`CP1256`], others are ASCII.
fn decode_cp1256(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| match b {
            0x80..=0xFF => char::from_u32(CP1256.get((b - 0x80) as usize).copied().unwrap_or(0xFFFD)).unwrap_or('\u{FFFD}'),
            _ => b as char,
        })
        .collect()
}

/// Shift-JIS (CP932), with bytes it can't map replaced by `U+FFFD`. `decode_without_bom_handling`
/// keeps an explicit code page from being overridden by a BOM.
fn decode_shift_jis(bytes: &[u8]) -> String {
    encoding_rs::SHIFT_JIS.decode_without_bom_handling(bytes).0.into_owned()
}

/// UTF-8, with invalid sequences replaced by `U+FFFD` and a leading BOM dropped (it isn't text).
fn decode_utf8(bytes: &[u8]) -> String {
    let rest = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(rest).into_owned()
}

/// UTF-16 with the given endianness, malformed units replaced by `U+FFFD`.
fn decode_utf16(bytes: &[u8], le: bool) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|c| if le { u16::from_le_bytes(*c) } else { u16::from_be_bytes(*c) });
    char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect()
}

/// [`CsvEncoding::Auto`]: UTF-8/UTF-16 BOMs, else UTF-8, else Shift-JIS when the decoded text holds
/// kana or its pairs are dense enough to be a kanji-only Japanese file ([`cp932_evidence`]), with
/// no private-use characters, else Windows-1256 when the bytes read as Arabic
/// ([`Cp1256Evidence`]), else Windows-1252 — today's fallback, so a file that isn't convincingly
/// Japanese reads as before.
fn decode_auto(bytes: &[u8]) -> (String, Option<CsvEncoding>) {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return (String::from_utf8_lossy(rest).into_owned(), Some(CsvEncoding::Utf8Bom));
    }
    // UTF-16 has no CSV encoding to write back: saving such a workbook writes UTF-8.
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return (decode_utf16(rest, true), None);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return (decode_utf16(rest, false), None);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => (s.to_string(), Some(CsvEncoding::Utf8)),
        Err(_) => {
            // Shift-JIS only for a *clean* CP932 decode that looks Japanese: kana, or the dense
            // double-byte pairs of a kanji-only file (see `cp932_evidence`), with no private-use
            // characters (the CP932 user-defined area, which real Japanese text doesn't use).
            // Everything else keeps the historical Windows-1252 reading, so a Western file is
            // never respelled as Japanese.
            let (shift_jis, had_errors) = encoding_rs::SHIFT_JIS.decode_without_bom_handling(bytes);
            let clean_japanese = !had_errors && !has_private_use(&shift_jis);
            // Kana is proof the bytes are CP932, so it is settled first. The weaker kanji-only pair
            // density is tried only after Windows-1256: an Arabic word made of letters in CP932's
            // lead-byte range (`محمد` is `E3 CD E3 CF`) is a clean, dense pair reading too, so
            // measuring Arabic evidence first keeps those files Arabic.
            if clean_japanese && has_kana(&shift_jis) {
                (shift_jis.into_owned(), Some(CsvEncoding::ShiftJis))
            } else if Cp1256Evidence::of(bytes).is_arabic() {
                // Windows-1256 Arabic is read; there is no Windows-1256 export, so saving writes
                // UTF-8 (`None`), as for UTF-16.
                (decode_cp1256(bytes), None)
            } else if clean_japanese && cp932_evidence(bytes) {
                (shift_jis.into_owned(), Some(CsvEncoding::ShiftJis))
            } else {
                (decode_cp1252(bytes), Some(CsvEncoding::Windows1252))
            }
        }
    }
}

/// Decodes CSV bytes: UTF-8/UTF-16 BOMs, else UTF-8, else Shift-JIS when they read as Japanese,
/// else Windows-1256 when they read as Arabic, else Windows-1252.
pub fn decode_text(bytes: &[u8]) -> String {
    decode_text_as(bytes, CsvEncoding::Auto).0
}

/// [`decode_text`] with the code page chosen (or detected for [`CsvEncoding::Auto`]), and the
/// encoding the bytes turned out to be in — what the workbook remembers for saving. `None` means
/// the bytes were UTF-16, or Windows-1256 Arabic that [`CsvEncoding::Auto`] detected: there is no
/// CSV encoding that writes them back, so saving uses UTF-8.
pub fn decode_text_as(bytes: &[u8], encoding: CsvEncoding) -> (String, Option<CsvEncoding>) {
    match encoding {
        CsvEncoding::Auto => decode_auto(bytes),
        CsvEncoding::Utf8 | CsvEncoding::Utf8Bom => (decode_utf8(bytes), Some(encoding)),
        CsvEncoding::ShiftJis => (decode_shift_jis(bytes), Some(CsvEncoding::ShiftJis)),
        CsvEncoding::Windows1252 => (decode_cp1252(bytes), Some(CsvEncoding::Windows1252)),
    }
}

/// Encodes CSV text in a legacy code page: a character the code page cannot map becomes `?`, as
/// Word and Excel write it when saving to a legacy code page — never encoding_rs' default HTML
/// numeric character reference (`&#128512;`), which would corrupt the CSV fields. Also returns how
/// many characters were replaced, so the caller can report them instead of losing them silently.
fn encode_legacy(text: &str, encoding: &'static encoding_rs::Encoding) -> (Vec<u8>, usize) {
    let mut encoder = encoding.new_encoder();
    let mut out = Vec::with_capacity(text.len());
    let mut buf = vec![0u8; ENCODE_CHUNK];
    let mut rest = text;
    let mut replaced = 0usize;
    loop {
        let (result, read, written) = encoder.encode_from_utf8_without_replacement(rest, &mut buf, true);
        if let Some(bytes) = buf.get(..written) {
            out.extend_from_slice(bytes);
        }
        rest = rest.get(read..).unwrap_or_default();
        match result {
            encoding_rs::EncoderResult::InputEmpty => break,
            // The chunk was filled: the next step encodes the rest.
            encoding_rs::EncoderResult::OutputFull => {}
            encoding_rs::EncoderResult::Unmappable(_) => {
                out.push(b'?');
                replaced += 1;
            }
        }
    }
    (out, replaced)
}

/// Microsoft CP932 has a byte for the wave dash and the double vertical line that WHATWG
/// `shift_jis` only maps when *decoding*; encoding them directly would write `?` (so `1〜5` would
/// export as `1?5`). Excel writes `0x8160`/`0x8161`, which is what their CP932 equivalents encode
/// to, so translate those two before encoding.
fn cp932_text(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(['\u{301C}', '\u{2016}']) {
        return std::borrow::Cow::Borrowed(text);
    }
    std::borrow::Cow::Owned(
        text.chars()
            .map(|c| match c {
                '\u{301C}' => '\u{FF5E}',
                '\u{2016}' => '\u{2225}',
                c => c,
            })
            .collect(),
    )
}

/// Characters that encoding in CP932 writes as different characters: the wave dash and the
/// double vertical line [`cp932_text`] translates, plus the yen sign, the overline and the minus
/// sign, which WHATWG `shift_jis` writes as the bytes that decode to `\`, `~` and `－` (U+FF0D).
/// These are the whole set for `encoding_rs` 0.8: every other character either round-trips or is
/// unmappable (and counted as replaced). A caller that named Shift-JIS accepts these Excel-
/// compatible aliases; a save that only remembered Shift-JIS can give them up for UTF-8 instead.
fn cp932_normalized(text: &str) -> usize {
    text.chars().filter(|c| matches!(c, '\u{301C}' | '\u{2016}' | '\u{00A5}' | '\u{203E}' | '\u{2212}')).count()
}

/// Encodes CSV text in `encoding`. `Auto` writes UTF-8: it applies to reading only. The text is
/// taken by value so the UTF-8 paths reuse its buffer instead of copying it (`into_bytes`): a
/// near-limit export would otherwise hold the CSV twice. Also reports the characters the code
/// page replaced with `?` and those CP932 would write as different characters.
pub(crate) fn encode_text(text: String, encoding: CsvEncoding) -> CsvWritten {
    match encoding {
        CsvEncoding::Auto | CsvEncoding::Utf8 => CsvWritten::new(text.into_bytes(), 0, 0),
        CsvEncoding::Utf8Bom => {
            // The BOM goes into the buffer's own spare capacity (reserved first, so it does not
            // grow): one allocation and one shift, not a second copy of the whole text.
            let mut text = text;
            text.reserve(3);
            text.insert(0, '\u{FEFF}');
            CsvWritten::new(text.into_bytes(), 0, 0)
        }
        CsvEncoding::ShiftJis => {
            let normalized = cp932_normalized(&text);
            let (bytes, replaced) = encode_legacy(&cp932_text(&text), encoding_rs::SHIFT_JIS);
            CsvWritten::new(bytes, replaced, normalized)
        }
        CsvEncoding::Windows1252 => {
            let (bytes, replaced) = encode_legacy(&text, encoding_rs::WINDOWS_1252);
            CsvWritten::new(bytes, replaced, 0)
        }
    }
}

pub use craft_csv::sniff_delimiter;

/// Excel's `sep=` line: a first line `sep=` plus one character names the delimiter and isn't data.
/// Returns the delimiter it names (`None`: the line names none, so nothing is split) and the bytes
/// to skip, line end included. Observed in Excel 16.0 (build 17932, Windows): spaces anywhere in the
/// line are ignored, `SEP=` is the same, the line may be quoted as a whole field, and `sep=` with
/// nothing after it (or a non-ASCII character) is dropped and splits nothing. Two characters after
/// `=` (a tab counts: `sep=|<tab>`), or the line anywhere but first, is data.
pub(crate) fn sep_line(text: &str, quote: char) -> Option<(Option<char>, usize)> {
    let end = text.find(['\r', '\n']).unwrap_or(text.len());
    let skip = match text.get(end..end + 2) {
        Some("\r\n") => end + 2,
        _ if end < text.len() => end + 1,
        _ => end,
    };
    let line: String = text.get(..end)?.chars().filter(|&c| c != ' ').collect();
    let line = line.strip_prefix(quote).and_then(|l| l.strip_suffix(quote)).unwrap_or(&line);
    let rest = line.get(..4).filter(|p| p.eq_ignore_ascii_case("sep=")).and_then(|_| line.get(4..))?;
    let mut chars = rest.chars();
    match (chars.next(), chars.next()) {
        (None, _) => Some((None, skip)),
        (Some(c), None) => Some((Some(c).filter(char::is_ascii), skip)),
        _ => None,
    }
}

/// [`craft_csv::parse_records`] with a record kept to one field past the grid's [`MAX_COLS`], so a
/// wider record can be told from one that fits; readers use the first `MAX_COLS`.
fn parse_records(text: &str, delim: char, quote: char, on_record: impl FnMut(Vec<String>) -> bool) {
    craft_csv::parse_records(text, delim, quote, MAX_COLS as usize + 1, on_record);
}

/// The delimiter and quote character to read `text` with. craft-csv always splits and unquotes, so
/// for a `sep=` line that names no delimiter (each line is one field) or names the quote (nothing is
/// quoted), a character `text` doesn't hold stands in: a Unicode noncharacter (U+FDD0 to U+FDEF,
/// which exchanged text doesn't use), else any other. A text that holds every character leaves
/// none, and is refused rather than split at one of its own.
fn stand_ins(text: &str, delim: Option<char>, quote: Option<char>) -> Result<(char, char), IoError> {
    if let (Some(d), Some(q)) = (delim, quote) {
        return Ok((d, q));
    }
    let [d, q] = unused_chars(text)
        .ok_or_else(|| IoError::Format("the file holds every character, so its fields can't be read without a delimiter".into()))?;
    Ok((delim.unwrap_or(d), quote.unwrap_or(q)))
}

/// Two characters `text` doesn't hold: noncharacters when it leaves two of them free, else the
/// first two free scalar values (a 136 KiB bitset, only for a text holding all 32 noncharacters).
fn unused_chars(text: &str) -> Option<[char; 2]> {
    const FIRST: u32 = 0xFDD0;
    let mut used = 0u32;
    for c in text.chars() {
        if let Some(i) = (c as u32).checked_sub(FIRST).filter(|&i| i < 32) {
            used |= 1 << i;
        }
    }
    let mut free = (0..32).filter(|i| used & (1 << i) == 0).filter_map(|i| char::from_u32(FIRST + i));
    if let (Some(d), Some(q)) = (free.next(), free.next()) {
        return Some([d, q]);
    }
    let mut all = vec![0u64; 0x11_0000 / 64];
    for c in text.chars() {
        if let Some(w) = all.get_mut(c as usize / 64) {
            *w |= 1 << (c as u32 % 64);
        }
    }
    let mut free = (0..0x11_0000u32).filter(|&u| all.get(u as usize / 64).is_some_and(|w| w & (1 << (u % 64)) == 0)).filter_map(char::from_u32);
    Some([free.next()?, free.next()?])
}

/// How many rows and bytes of a text file are read to decide each column's date order.
const DATE_SAMPLE_ROWS: usize = 200;
const DATE_SAMPLE_BYTES: usize = 1 << 20;

/// What a column's numeric dates say about the order of day and month.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DateRule {
    /// No `d/m/y` or `d-m-y` value in the sample: read as typed input does.
    NoDates,
    /// A value reads only month first (`12/31/2026`), none reads only day first.
    MonthFirst,
    /// A value reads only day first (`31/05/2026`), none reads only month first.
    DayFirst,
    /// Every date is ambiguous (`03/04/2026`): keep the input parser's month-first reading.
    Ambiguous,
    /// Values read only day first and values read only month first: the dates stay text.
    Conflict,
}

impl DateRule {
    fn of(day_first: usize, month_first: usize, ambiguous: usize) -> Self {
        match (day_first > 0, month_first > 0, ambiguous > 0) {
            (true, true, _) => Self::Conflict,
            (true, false, _) => Self::DayFirst,
            (false, true, _) => Self::MonthFirst,
            (false, false, true) => Self::Ambiguous,
            (false, false, false) => Self::NoDates,
        }
    }
}

/// The evidence a column's sample gives for its date order.
#[derive(Clone, Default)]
struct DateEvidence {
    day_first: usize,
    month_first: usize,
    ambiguous: usize,
    day_first_example: Option<String>,
    month_first_example: Option<String>,
    ambiguous_example: Option<String>,
}

/// A numeric `d/m/y` or `d-m-y` field, with the serial it has read each way and its time of day.
struct NumericDate {
    day_first: Option<f64>,
    month_first: Option<f64>,
    time: Option<f64>,
}

impl NumericDate {
    /// The field under the column's rule: a date when that reading is valid, else text.
    fn read(&self, field: &str, rule: DateRule) -> Parsed {
        let serial = match rule {
            DateRule::DayFirst => self.day_first,
            DateRule::MonthFirst | DateRule::Ambiguous => self.month_first,
            DateRule::Conflict | DateRule::NoDates => None,
        };
        match serial {
            Some(serial) => Parsed {
                value: Value::number(serial + self.time.unwrap_or(0.0)),
                format: Some(if self.time.is_some() { "m/d/yyyy h:mm" } else { "m/d/yyyy" }),
            },
            None => Parsed { value: Value::text(field), format: None },
        }
    }
}

/// A numeric date written with `/` or `-`, with the serial it has read day first and month first.
/// `None` when the field isn't such a date (including ISO `yyyy-mm-dd`, month names and dots,
/// which read one way and keep the input parser).
fn numeric_date(field: &str, sys: DateSystem) -> Option<NumericDate> {
    let text = field.trim();
    let (date, time) = split_time(text, sys);
    // Typed input reads a trailing comma after a date (`3/4/2026,`); do the same here.
    let date = date.trim_end_matches(',');
    let mut parts = date.split(['/', '-']);
    let (a, b, c) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let (a, b, c) = (a.trim(), b.trim(), c.trim());
    // ISO dates are unambiguous; the input parser reads them. A three-digit year is not a
    // date to typed input either.
    if a.len() == 4 || c.len() == 3 {
        return None;
    }
    let a = parse_digits(a)?;
    let b = parse_digits(b)?;
    let year = expand_year(c, parse_digits(c)?);
    let day_first = valid_date(sys, year, b, a);
    let month_first = valid_date(sys, year, a, b);
    if day_first.is_none() && month_first.is_none() {
        return None;
    }
    Some(NumericDate { day_first, month_first, time })
}

/// Splits a field into its date and a time of day, when the tail reads as a time. Both the first
/// and last space are tried, so `03/04/2026 10:30 AM` and `03 / 04 / 2026 10:30` both split.
fn split_time(text: &str, sys: DateSystem) -> (&str, Option<f64>) {
    for at in [text.find(' '), text.rfind(' ')].into_iter().flatten() {
        let (date, time) = text.split_at(at);
        let time = time.trim();
        // Times are short; a long tail is not one, and parsing it would be wasted work.
        if time.len() > 40 {
            continue;
        }
        if let Some(fraction) = time_of_day(time, sys) {
            return (date.trim(), Some(fraction));
        }
    }
    (text, None)
}

fn time_of_day(text: &str, sys: DateSystem) -> Option<f64> {
    match parse_input(text, sys) {
        Parsed { value: Value::Number(fraction), format: Some(code) } if code.contains('h') => Some(fraction),
        _ => None,
    }
}

fn parse_digits(s: &str) -> Option<i64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Expands a one- or two-digit year the way typed input does (`26` is 2026, `30` is 1930).
fn expand_year(text: &str, year: i64) -> i64 {
    if text.len() <= 2 { if year < 30 { 2000 + year } else { 1900 + year } } else { year }
}

/// The serial for a date the input parser accepts, or `None`.
fn valid_date(sys: DateSystem, year: i64, month: i64, day: i64) -> Option<f64> {
    if !(1..=12).contains(&month) || day < 1 || year < 1900 {
        return None;
    }
    let year = i32::try_from(year).ok()?;
    let month = u32::try_from(month).ok()?;
    if day > i64::from(days_in_month_in(sys, year, month)) {
        return None;
    }
    serial_from_ymd(sys, i64::from(year), i64::from(month), day)
}

/// The first records of the file, bounded by rows and bytes, for date-order inference.
fn sample_records(text: &str, delim: char, quote: char) -> Vec<Vec<String>> {
    let mut cut = text.len().min(DATE_SAMPLE_BYTES);
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let truncated = cut < text.len();
    let sample = text.get(..cut).unwrap_or_default();
    let mut rows = Vec::new();
    parse_records(sample, delim, quote, |record| {
        rows.push(record);
        rows.len() < DATE_SAMPLE_ROWS
    });
    // A cut through the last record leaves a partial field; it says nothing reliable.
    if truncated {
        rows.pop();
    }
    rows
}

/// The date rule for each column, from the sample.
fn infer_date_rules(rows: &[Vec<String>], sys: DateSystem) -> Vec<(DateRule, DateEvidence)> {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0).min(MAX_COLS as usize);
    let mut columns = vec![DateEvidence::default(); width];
    for row in rows {
        for (col, field) in row.iter().enumerate() {
            let Some(column) = columns.get_mut(col) else { continue };
            let Some(date) = numeric_date(field, sys) else { continue };
            let example = || field.trim().chars().take(40).collect::<String>();
            match (date.day_first.is_some(), date.month_first.is_some()) {
                (true, true) => {
                    column.ambiguous += 1;
                    column.ambiguous_example.get_or_insert_with(example);
                }
                (true, false) => {
                    column.day_first += 1;
                    column.day_first_example.get_or_insert_with(example);
                }
                (false, true) => {
                    column.month_first += 1;
                    column.month_first_example.get_or_insert_with(example);
                }
                (false, false) => {}
            }
        }
    }
    columns.into_iter().map(|c| (DateRule::of(c.day_first, c.month_first, c.ambiguous), c)).collect()
}

/// Warns when the sample could not choose a date order: an all-ambiguous column keeps the
/// month-first reading, and a column with both kinds keeps its dates as text.
fn date_warnings(columns: &[(DateRule, DateEvidence)], report: &mut ReadReport) {
    for (col, (rule, evidence)) in columns.iter().enumerate() {
        match rule {
            DateRule::Ambiguous => report.warn(format!(
                "column {}: every date is ambiguous, so it was read month first ({})",
                col_to_letters(col as u32),
                evidence.ambiguous_example.as_deref().unwrap_or("a date")
            )),
            DateRule::Conflict => report.warn(format!(
                "column {}: it holds both day-first and month-first dates ({} and {}), so its dates stay text",
                col_to_letters(col as u32),
                evidence.day_first_example.as_deref().unwrap_or("a day-first date"),
                evidence.month_first_example.as_deref().unwrap_or("a month-first date")
            )),
            DateRule::NoDates | DateRule::MonthFirst | DateRule::DayFirst => {}
        }
    }
}

/// Reads one field with the column's date rule; other values go through typed input.
fn read_field(field: &str, sys: DateSystem, rule: DateRule) -> Parsed {
    match numeric_date(field, sys) {
        Some(date) if rule != DateRule::NoDates => date.read(field, rule),
        _ => parse_input(field, sys),
    }
}

pub fn read_csv(bytes: &[u8], opts: &CsvOptions) -> Result<Workbook, IoError> {
    read_csv_with_report(bytes, opts).map(|(wb, _)| wb)
}

/// [`read_csv`], with the warnings an open shows: a column whose date order had to be guessed,
/// or whose dates stayed text because it holds both orders.
pub fn read_csv_with_report(bytes: &[u8], opts: &CsvOptions) -> Result<(Workbook, ReadReport), IoError> {
    let (text, encoding) = decode_text_as(bytes, opts.encoding);
    let quote = if opts.quote == 0 { '"' } else { opts.quote as char };
    let mut wb = Workbook::new();
    wb.date_system = opts.date_system;
    // Like the separator: saving this workbook as CSV writes the encoding it was read in.
    wb.csv_encoding = encoding;
    // A detected delimiter: a `sep=` line names it (and isn't data), else the text shows it.
    let sep = if opts.delimiter == 0 { sep_line(&text, quote) } else { None };
    let (body, delim, quote) = match sep {
        Some((d, skip)) => {
            // Saved again with it only when the text would be read with it again without the line
            // (Excel saves with its list separator and drops the line); else with the CSV default,
            // comma. `sep=;` over `a;b,c` keeps commas: detection would pick them.
            let body = text.get(skip..).unwrap_or_default();
            wb.csv_delimiter =
                d.filter(|d| [',', ';', '\t'].contains(d) && sniff_delimiter(body, quote) as char == *d).and_then(|d| u8::try_from(d).ok());
            // `sep="`: Excel splits at the quotes, so nothing is quoted.
            (body, d, Some(quote).filter(|q| d != Some(*q)))
        }
        None => {
            let delim = if opts.delimiter == 0 { sniff_delimiter(&text, quote) } else { opts.delimiter } as char;
            if delim == quote {
                return Err(IoError::Format("the delimiter and quote character must differ".into()));
            }
            wb.csv_delimiter = u8::try_from(delim).ok();
            (text.as_str(), Some(delim), Some(quote))
        }
    };
    let (delim, quote) = stand_ins(body, delim, quote)?;
    let date_columns = if opts.parse_values { infer_date_rules(&sample_records(body, delim, quote), opts.date_system) } else { vec![] };
    let mut report = ReadReport::default();
    date_warnings(&date_columns, &mut report);
    let mut sheet = Sheet::new("Sheet1");
    let mut styles = std::mem::take(&mut wb.styles);
    let mut fmt_cache: Vec<(&'static str, StyleId)> = vec![];
    let mut row: u32 = 0;
    // The bounding box of the non-empty cells, which is the sheet's used range.
    let mut used: Option<(u32, u32, u32, u32)> = None;
    let mut too_many = false;
    let mut widest = 0;
    parse_records(body, delim, quote, |rec| {
        if row >= MAX_ROWS {
            report.truncated = true;
            return false;
        }
        if rec.len() > MAX_COLS as usize {
            report.truncated = true;
        }
        widest = widest.max(rec.len().min(MAX_COLS as usize));
        // A blank line is an empty row.
        for (col, f) in rec.into_iter().enumerate() {
            if col as u32 >= MAX_COLS {
                break;
            }
            if f.is_empty() {
                continue;
            }
            let pos = CellRef::new(row, col as u32);
            let (r0, c0, c1) = used.map_or((row, col as u32, col as u32), |(r0, c0, _, c1)| (r0, c0.min(col as u32), c1.max(col as u32)));
            used = Some((r0, c0, row, c1));
            let cell = if opts.parse_values {
                let rule = date_columns.get(col).map_or(DateRule::NoDates, |(rule, _)| *rule);
                let p = read_field(&f, opts.date_system, rule);
                let style = match p.format {
                    Some(code) => match fmt_cache.iter().find(|(c, _)| *c == code) {
                        Some((_, id)) => *id,
                        None => {
                            let id = styles.derive(StyleId::DEFAULT, |s| s.num_fmt = NumFmt::new(code));
                            fmt_cache.push((code, id));
                            id
                        }
                    },
                    None => StyleId::DEFAULT,
                };
                Cell { value: gridcraft_core::cap_value(p.value), formula: None, style, py: None }
            } else {
                Cell::value(Value::Text(Arc::from(gridcraft_core::cap_text(f))))
            };
            sheet.cells.set(pos, cell);
        }
        // Stop at the first record that takes the used range past the limit, before more is stored.
        if let (Some(max), Some((r0, c0, r1, c1))) = (opts.max_used_cells, used)
            && u64::from(r1 - r0 + 1) * u64::from(c1 - c0 + 1) > max
        {
            too_many = true;
            return false;
        }
        row += 1;
        true
    });
    if too_many {
        return Err(IoError::TooLarge(format!("the CSV's used range is over the limit of {} cells", opts.max_used_cells.unwrap_or(0))));
    }
    wb.styles = styles;
    wb.sheets = vec![Arc::new(sheet)];
    report.records = row;
    report.fields = u32::try_from(widest).unwrap_or(MAX_COLS);
    Ok((wb, report))
}
/// CSV/TSV bytes, how many characters the code page could not spell (each became `?`), and how
/// many an Excel-compatible CP932 write would spell as different characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CsvWritten {
    pub bytes: Vec<u8>,
    pub replaced: usize,
    /// Characters a Shift-JIS write would change: the wave dash and double vertical line it
    /// translates, and the yen/overline/minus aliases that read back as `\`, `~` and `－`.
    /// Zero for UTF-8 and Windows-1252. A named Shift-JIS export accepts them (as Excel does);
    /// a save only remembering Shift-JIS can fall back to UTF-8 instead.
    pub normalized: usize,
}

impl CsvWritten {
    fn new(bytes: Vec<u8>, replaced: usize, normalized: usize) -> Self {
        Self { bytes, replaced, normalized }
    }
}

/// Writes the sheet as CSV from A1 to the end of its used range, so leading empty columns and rows
/// stay as empty fields and every cell keeps its position (CRLF line ends, UTF-8 without BOM). `cell_text` gives
/// each cell's field text: the caller decides how values look (Save As CSV writes them as
/// displayed, number formats applied); quoting is done here.
///
/// The output is capped at [`MAX_CSV_BYTES`]: a cell far from A1 makes the file as big as the whole
/// rectangle between them (`A1` and `XFD1048576` are 16 GiB of commas).
/// An export that would pass the cap is refused before anything is allocated, or at the first
/// field or line end that takes it past the cap (a field is measured before it is written), with
/// [`IoError::TooLarge`]; accepted exports keep every field in its place.
pub fn write_csv(sheet: &Sheet, delimiter: u8, cell_text: impl FnMut(CellRef) -> String) -> Result<Vec<u8>, IoError> {
    write_csv_limited(sheet, delimiter, MAX_CSV_BYTES, cell_text)
}

/// [`write_csv`] with the output cap `limit` (bytes) given.
pub fn write_csv_limited(sheet: &Sheet, delimiter: u8, limit: usize, cell_text: impl FnMut(CellRef) -> String) -> Result<Vec<u8>, IoError> {
    write_delimited(sheet, delimiter, limit, true, 0, CsvEncoding::Utf8, cell_text).map(|w| w.bytes)
}

/// [`write_csv`] in `encoding`: [`CsvEncoding::Utf8Bom`] writes `EF BB BF` before the UTF-8 bytes,
/// [`CsvEncoding::ShiftJis`] and [`CsvEncoding::Windows1252`] encode in that code page (a character
/// it cannot map becomes `?`), and [`CsvEncoding::Auto`] writes UTF-8 without a BOM.
pub fn write_csv_encoded(
    sheet: &Sheet,
    delimiter: u8,
    min_columns: u32,
    encoding: CsvEncoding,
    cell_text: impl FnMut(CellRef) -> String,
) -> Result<Vec<u8>, IoError> {
    write_csv_encoded_report(sheet, delimiter, min_columns, encoding, cell_text).map(|w| w.bytes)
}

/// [`write_csv_encoded`], reporting how many characters the code page replaced with `?`
/// ([`CsvWritten::replaced`]) and how many an Excel-compatible Shift-JIS write would spell as a
/// different character ([`CsvWritten::normalized`]): a caller that named the code page can report
/// the first, and one that only remembered it can write the sheet again as UTF-8 instead of losing
/// or altering them. `min_columns` pads
/// every emitted row to at least that many fields, for a source CSV whose trailing fields were
/// empty (see [`write_csv_with_min_columns`]).
pub fn write_csv_encoded_report(
    sheet: &Sheet,
    delimiter: u8,
    min_columns: u32,
    encoding: CsvEncoding,
    cell_text: impl FnMut(CellRef) -> String,
) -> Result<CsvWritten, IoError> {
    write_delimited(sheet, delimiter, MAX_CSV_BYTES, true, min_columns.min(MAX_COLS), encoding, cell_text)
}

/// Writes CSV with at least `min_columns` fields on every emitted row, for a source CSV
/// whose trailing fields were empty. An empty sheet still has no used rows to export.
pub fn write_csv_with_min_columns(
    sheet: &Sheet,
    delimiter: u8,
    min_columns: u32,
    cell_text: impl FnMut(CellRef) -> String,
) -> Result<Vec<u8>, IoError> {
    write_delimited(sheet, delimiter, MAX_CSV_BYTES, true, min_columns.min(MAX_COLS), CsvEncoding::Utf8, cell_text).map(|w| w.bytes)
}

/// The sheet as tab-separated text (`.tsv`, `.txt`), like [`write_csv`] with tabs. Such a file is
/// read with tabs given, never by detection, so a first cell like `sep=;` stays data without the
/// `sep=` line a CSV needs: that line would come back as an extra row.
pub fn write_tsv(sheet: &Sheet, cell_text: impl FnMut(CellRef) -> String) -> Result<Vec<u8>, IoError> {
    write_tsv_encoded_report(sheet, CsvEncoding::Utf8, cell_text).map(|w| w.bytes)
}

/// [`write_tsv`] in `encoding`, reporting the characters it replaced with `?` ([`CsvWritten`]); a
/// `.tsv` never takes the `sep=` line a CSV may need (see [`write_tsv`]).
pub fn write_tsv_encoded_report(sheet: &Sheet, encoding: CsvEncoding, cell_text: impl FnMut(CellRef) -> String) -> Result<CsvWritten, IoError> {
    write_delimited(sheet, b'\t', MAX_CSV_BYTES, false, 0, encoding, cell_text)
}

/// [`write_csv_limited`], and with `sep_guard` a first row that reads as a `sep=` line gets one.
fn write_delimited(
    sheet: &Sheet,
    delimiter: u8,
    limit: usize,
    sep_guard: bool,
    min_columns: u32,
    encoding: CsvEncoding,
    mut cell_text: impl FnMut(CellRef) -> String,
) -> Result<CsvWritten, IoError> {
    let delim = if delimiter == 0 { ',' } else { delimiter as char };
    let mut out = String::new();
    let Some(r) = sheet.used_range() else { return Ok(CsvWritten::new(Vec::new(), 0, 0)) };
    let too_large =
        |what: String| IoError::TooLarge(format!("the CSV would be {what}, over the limit of {} MiB; export a smaller range", limit >> 20));
    // Every row has a delimiter between its fields and a CRLF, whatever the cells hold: a lower
    // bound on the output that needs no cell text.
    let cols = (r.end.col + 1).max(min_columns);
    let rows = u64::from(r.end.row) + 1;
    let per_row = u64::from(cols - 1).saturating_mul(delim.len_utf8() as u64).saturating_add(2);
    let least = rows.saturating_mul(per_row);
    if least > limit as u64 {
        return Err(too_large(format!("at least {} MiB ({rows} rows by {cols} columns)", least >> 20)));
    }
    for row in 0..=r.end.row {
        for col in 0..cols {
            if col > 0 {
                out.push(delim);
            }
            let t = cell_text(CellRef::new(row, col));
            // The exact size of the field as written (the delimiter was pushed above), so a row
            // never grows past the cap unseen.
            if out.len().saturating_add(craft_csv::field_len(&t, delim)) > limit {
                return Err(too_large(format!("more than {} MiB (stopped at row {})", limit >> 20, row + 1)));
            }
            craft_csv::push_field(&mut out, &t, delim);
        }
        out.push_str("\r\n");
        if out.len() > limit {
            return Err(too_large(format!("more than {} MiB (stopped at row {})", limit >> 20, row + 1)));
        }
    }
    // A `sep=` line naming the delimiter, which GridCraft and Excel both drop on opening, goes first
    // when the file wouldn't reopen in the same columns without it: a first row that would read as
    // Excel's `sep=` line (a lone `sep=;` cell) stays data, and output that detection would read
    // with another delimiter (`a,b;x` once `"a,b"` lost its quotes) keeps its own.
    let first_is_sep = out.split(['\r', '\n']).next().is_some_and(|first| sep_line(first, '"').is_some());
    if sep_guard && (first_is_sep || sniff_delimiter(&out, '"') != delim as u8) {
        let line = format!("sep={delim}\r\n");
        // The line counts against the cap like the rows.
        if out.len().saturating_add(line.len()) > limit {
            return Err(too_large(format!("more than {} MiB with its sep= line", limit >> 20)));
        }
        out.insert_str(0, &line);
    }
    // UTF-8 is the widest of the encodings here, so the check above is the conservative one; this
    // exact check catches the BOM pushing a just-under-the-limit export over it. `out` is moved in:
    // the UTF-8 path reuses its buffer, so an accepted export is not held twice.
    let written = encode_text(out, encoding);
    if written.bytes.len() > limit {
        return Err(too_large(format!("more than {} MiB when encoded as {}", limit >> 20, encoding.as_str())));
    }
    Ok(written)
}
