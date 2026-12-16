//! SYLK (`.slk`) import. `craft_csv::sylk` reads the file (values, formulas rewritten from R1C1 to
//! A1, number formats, column widths); this module makes it a one-sheet workbook: formulas parsed
//! (a formula GridCraft can't parse is skipped and counted), error values recognised, formats
//! interned as styles and widths converted from characters, and the options record's calendar
//! flag kept so the file's dates survive.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use craft_csv::sylk;
use gridcraft_core::{CellError, CellRef, DateSystem, Value};
use gridcraft_model::{Cell, Formula, NumFmt, Sheet, Style, Workbook};

use crate::{EngineError, Result};

/// Whether the file's options record selects the 1904 date system. Excel writes the flag in the
/// `O` record's `V` field: `V4` for a 1904 workbook and `V0` for a 1900 one (the field is a bit
/// mask, and bit 2 is the calendar). Keeping it makes the file's serials show the dates it shows;
/// read as 1900 dates, every one would be 1,462 days early.
fn uses_1904_calendar(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    for line in bytes.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let mut fields = line.split(|&b| b == b';');
        let Some(kind) = fields.next() else { continue };
        // The reader stops at the end record: don't honour an option past it.
        if kind == b"E" {
            return false;
        }
        if kind != b"O" {
            continue;
        }
        for field in fields {
            if let Some(arg) = field.strip_prefix(b"V")
                && let Ok(arg) = std::str::from_utf8(arg)
                && let Ok(flags) = arg.trim().parse::<u32>()
            {
                return flags & 4 != 0;
            }
        }
    }
    false
}

/// Reads a SYLK file into a one-sheet workbook. Returns the workbook and its warnings.
pub fn read(name: &str, bytes: &[u8]) -> Result<(Workbook, Vec<String>)> {
    let file = sylk::read(bytes).map_err(|e| match e {
        sylk::Error::TooLarge => EngineError::Other(format!("We can't open '{name}': the SYLK file is larger than {} MB.", sylk::MAX_BYTES >> 20)),
        _ => EngineError::Other(format!("We can't open '{name}': it isn't a SYLK file (it doesn't start with an ID record).")),
    })?;
    let mut wb = Workbook::new();
    if uses_1904_calendar(bytes) {
        wb.date_system = DateSystem::D1904;
    }
    let mut sheet = Sheet::new("Sheet1");
    let mut skipped = file.skipped;
    let mut styles = HashMap::new();
    for (&(row, col), c) in &file.cells {
        let value = match &c.value {
            sylk::Value::Number(n) => Value::Number(*n),
            sylk::Value::Text(s) => Value::Text(Arc::from(s.as_str())),
            sylk::Value::Bool(b) => Value::Bool(*b),
            sylk::Value::Error(s) => CellError::parse(s).map_or_else(|| Value::Text(Arc::from(s.as_str())), Value::Error),
            _ => Value::Empty,
        };
        let mut cell = Cell::value(value);
        if let Some(a1) = &c.formula {
            let decoded = decode_sylk_escapes(a1, EscapeContext::Formula);
            let f = Formula::new(decoded.as_ref());
            if f.expr.is_some() {
                cell.formula = Some(Arc::new(f));
            } else {
                skipped += 1;
            }
        }
        if let Some(code) = &c.format {
            let decoded = decode_sylk_escapes(code, EscapeContext::Format);
            let id = if let Some(&id) = styles.get(decoded.as_ref()) {
                id
            } else {
                let id = wb.styles.intern(Style { num_fmt: NumFmt(Arc::from(decoded.as_ref())), ..Style::default() });
                styles.insert(decoded.into_owned(), id);
                id
            };
            cell.style = id;
        }
        sheet.set_cell(CellRef::new(row, col), cell);
    }
    for w in &file.column_widths {
        let size = crate::cmd::format::chars_to_points(w.width) as f32;
        for c in w.first..=w.last {
            sheet.cols.entry(c).or_default().size = Some(size);
        }
    }
    if let Some(first) = wb.sheet_mut(0) {
        sheet.name = std::mem::take(&mut first.name);
        *first = sheet;
    }
    let mut warnings = Vec::new();
    if skipped > 0 {
        warnings.push(format!("{name}: {skipped} SYLK records GridCraft couldn't read were skipped"));
    }
    Ok((wb, warnings))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EscapeContext {
    Formula,
    Format,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DecodedEscape {
    EscapedQuote,
    Single(char),
    Combining(char, char),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SyntaxUnit {
    Quote,
    SingleQuote,
    EscapedQuote,
    FmtEscape,
    OpenBracket,
    CloseBracket,
    Other,
}

const STATE_OUT: usize = 0;
const STATE_IN: usize = 1;
const STATE_ESC: usize = 2;
const STATE_BRK: usize = 3;
const STATE_SQ: usize = 4;

/// Decodes SYLK 7-bit ISO/IEC 6937 escape sequences (`\x1bN<byte>`).
///
/// Formulas and number formats carry their own quotes as syntax rather than text: there a `"`
/// opens and closes a literal, and a `"` right after `\x1bN` may be the quote that closes an
/// open literal rather than the payload for `¢`. Formulas also have single-quoted sheet
/// identifiers (`'...'`), and number formats have single-character escapes (`\`, `_`, `*`) and
/// `[...]` brackets outside literals.
fn decode_sylk_escapes(s: &str, context: EscapeContext) -> Cow<'_, str> {
    if !s.contains('\x1b') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    let mut state = STATE_OUT;
    // Inside an open literal, decides whether each `"` after `\x1bN` is the payload for `¢`
    // or that literal's closing quote (see `escaped_quote_payloads`).
    let (payloads, mut remaining_closes) = escaped_quote_payloads(s, context);
    let mut escaped_quote_idx = 0usize;
    while let Some(ch) = chars.next() {
        if ch == '\x1b'
            && let Some((esc, next_chars)) = match_escape(&chars, context)
        {
            match esc {
                DecodedEscape::EscapedQuote => {
                    let this_escaped_quote = escaped_quote_idx;
                    escaped_quote_idx = escaped_quote_idx.saturating_add(1);
                    // Keep the incomplete escape and let the quote close the literal on later iterations.
                    if state == STATE_IN && !payloads.get(this_escaped_quote).copied().unwrap_or(true) {
                        out.push(ch);
                        continue;
                    }
                    out.push('¢');
                }
                DecodedEscape::Single(decoded) => out.push(decoded),
                DecodedEscape::Combining(base, mark) => {
                    out.push(base);
                    out.push(mark);
                }
            }
            chars = next_chars;
            if state == STATE_ESC {
                state = STATE_OUT;
            }
        } else {
            if context == EscapeContext::Format && ch == ']' {
                remaining_closes = remaining_closes.saturating_sub(1);
            }
            state = step_plain_char(state, ch, context, remaining_closes);
            out.push(ch);
        }
    }
    Cow::Owned(out)
}

fn step_plain_char(state: usize, ch: char, context: EscapeContext, remaining_closes: usize) -> usize {
    match context {
        EscapeContext::Formula => match state {
            STATE_IN => {
                if ch == '"' {
                    STATE_OUT
                } else {
                    STATE_IN
                }
            }
            STATE_SQ => {
                if ch == '\'' {
                    STATE_OUT
                } else {
                    STATE_SQ
                }
            }
            _ => match ch {
                '"' => STATE_IN,
                '\'' => STATE_SQ,
                _ => STATE_OUT,
            },
        },
        EscapeContext::Format => match state {
            STATE_ESC => STATE_OUT,
            STATE_BRK => {
                if ch == ']' {
                    STATE_OUT
                } else {
                    STATE_BRK
                }
            }
            STATE_IN => {
                if ch == '"' {
                    STATE_OUT
                } else {
                    STATE_IN
                }
            }
            _ => match ch {
                '"' => STATE_IN,
                '\\' | '_' | '*' => STATE_ESC,
                '[' if remaining_closes > 0 => STATE_BRK,
                _ => STATE_OUT,
            },
        },
    }
}

fn is_diacritic_base(ch: char, context: EscapeContext) -> bool {
    if ch.is_control() {
        return false;
    }
    match context {
        EscapeContext::Formula => !matches!(ch, '"' | '\''),
        EscapeContext::Format => !matches!(ch, '"' | '\\' | '_' | '*' | '[' | ']'),
    }
}

fn compose_diacritic(pairs: &str, base: char) -> Option<char> {
    let mut chars = pairs.chars();
    while let (Some(letter), Some(composed)) = (chars.next(), chars.next()) {
        if letter == base {
            return Some(composed);
        }
    }
    None
}

/// Matches a valid ISO 6937 escape sequence right after `\x1b`, returning the decoded value and
/// the iterator positioned after the consumed bytes. Unmatched or incomplete escapes return `None`
/// so `\x1b` stays as written and any following escape is decoded on its own.
fn match_escape<'a>(chars: &std::str::Chars<'a>, context: EscapeContext) -> Option<(DecodedEscape, std::str::Chars<'a>)> {
    let mut ahead = chars.clone();
    let code = (ahead.next() == Some('N'))
        .then(|| ahead.next())
        .flatten()
        .and_then(|b| u8::try_from(b).ok())
        .filter(|b| (0x20..0x80).contains(b))
        .map(|b| b + 0x80)?;
    if code == 0xA2 {
        return Some((DecodedEscape::EscapedQuote, ahead));
    }
    if let Some(&(_, mark, pairs)) = ISO6937_DIACRITICS.iter().find(|(d, _, _)| *d == code) {
        let base = ahead.next().filter(|&b| is_diacritic_base(b, context))?;
        let decoded = compose_diacritic(pairs, base).map_or(DecodedEscape::Combining(base, mark), DecodedEscape::Single);
        return Some((decoded, ahead));
    }
    ISO6937_SPACING.iter().find(|(s, _)| *s == code).map(|&(_, ch)| (DecodedEscape::Single(ch), ahead))
}

fn push_plain_syntax_unit(units: &mut Vec<SyntaxUnit>, close_brackets: &mut usize, ch: char, context: EscapeContext) {
    match context {
        EscapeContext::Formula => match ch {
            '"' => units.push(SyntaxUnit::Quote),
            '\'' => units.push(SyntaxUnit::SingleQuote),
            _ => {}
        },
        EscapeContext::Format => match ch {
            '"' => units.push(SyntaxUnit::Quote),
            '\\' | '_' | '*' => units.push(SyntaxUnit::FmtEscape),
            '[' => units.push(SyntaxUnit::OpenBracket),
            ']' => {
                units.push(SyntaxUnit::CloseBracket);
                *close_brackets = close_brackets.saturating_add(1);
            }
            _ if units.last() == Some(&SyntaxUnit::FmtEscape) => units.push(SyntaxUnit::Other),
            _ => {}
        },
    }
}

fn scan_syntax_units(s: &str, context: EscapeContext) -> (Vec<SyntaxUnit>, usize, usize) {
    let mut units = Vec::new();
    let mut escaped_quotes = 0usize;
    let mut close_brackets = 0usize;
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\x1b'
            && let Some((esc, next_chars)) = match_escape(&chars, context)
        {
            chars = next_chars;
            match esc {
                DecodedEscape::EscapedQuote => {
                    units.push(SyntaxUnit::EscapedQuote);
                    escaped_quotes = escaped_quotes.saturating_add(1);
                }
                DecodedEscape::Single(_) | DecodedEscape::Combining(_, _) => {
                    if context == EscapeContext::Format && units.last() == Some(&SyntaxUnit::FmtEscape) {
                        units.push(SyntaxUnit::Other);
                    }
                }
            }
        } else {
            push_plain_syntax_unit(&mut units, &mut close_brackets, ch, context);
        }
    }
    (units, escaped_quotes, close_brackets)
}

/// For each `"` after `\x1bN` in a formula or number format, in order, whether it is the payload
/// for `¢` (`true`) when met inside an open literal, or that literal's closing quote (`false`).
///
/// Picks the reading that leaves every literal closed, with the fewest `¢` escapes outside a
/// literal, preferring the payload on a tie. Counting quotes alone can't tell `"a¢b¢c"` apart
/// from two literals each ending in an incomplete escape.
fn escaped_quote_payloads(s: &str, context: EscapeContext) -> (Vec<bool>, usize) {
    let (units, escaped_quotes, close_brackets) = scan_syntax_units(s, context);
    let last_close = units.iter().rposition(|&u| u == SyntaxUnit::CloseBracket);
    // cost[state]: fewest `¢` escapes outside a literal from the current unit on, ending outside
    // a literal and not inside an unclosed `[` bracket; `None` when no reading closes every literal.
    let mut next = [Some(0u32), None, Some(0), None, None];
    let mut payload = vec![true; escaped_quotes];
    let mut eq_idx = escaped_quotes;
    for (k, &unit) in units.iter().enumerate().rev() {
        next = match unit {
            SyntaxUnit::EscapedQuote => {
                eq_idx = eq_idx.saturating_sub(1);
                let keep_open = next[STATE_IN].is_some() && (next[STATE_OUT].is_none() || next[STATE_IN] <= next[STATE_OUT]);
                if let Some(slot) = payload.get_mut(eq_idx) {
                    *slot = keep_open || next[STATE_OUT].is_none();
                }
                [
                    next[STATE_OUT].map(|c| c.saturating_add(1)),
                    if keep_open { next[STATE_IN] } else { next[STATE_OUT] },
                    next[STATE_OUT].map(|c| c.saturating_add(1)),
                    next[STATE_BRK].map(|c| c.saturating_add(1)),
                    next[STATE_SQ],
                ]
            }
            SyntaxUnit::Quote => [next[STATE_IN], next[STATE_OUT], next[STATE_OUT], next[STATE_BRK], next[STATE_SQ]],
            SyntaxUnit::SingleQuote => [next[STATE_SQ], next[STATE_IN], next[STATE_OUT], next[STATE_BRK], next[STATE_OUT]],
            SyntaxUnit::FmtEscape => [next[STATE_ESC], next[STATE_IN], next[STATE_OUT], next[STATE_BRK], next[STATE_SQ]],
            SyntaxUnit::OpenBracket => {
                let out_next = if last_close.is_some_and(|l| l > k) { next[STATE_BRK] } else { next[STATE_OUT] };
                [out_next, next[STATE_IN], next[STATE_OUT], next[STATE_BRK], next[STATE_SQ]]
            }
            SyntaxUnit::CloseBracket => [next[STATE_OUT], next[STATE_IN], next[STATE_OUT], next[STATE_OUT], next[STATE_SQ]],
            SyntaxUnit::Other => [next[STATE_OUT], next[STATE_IN], next[STATE_OUT], next[STATE_BRK], next[STATE_SQ]],
        };
    }
    (payload, close_brackets)
}

/// ISO 6937's diacritics (codes 0xC1–0xCF), matching `craft-csv`.
const ISO6937_DIACRITICS: [(u8, char, &str); 13] = [
    (0xC1, '\u{0300}', "AÀaàEÈeèIÌiìNǸnǹOÒoòUÙuùWẀwẁYỲyỳ"),
    (0xC2, '\u{0301}', " ´AÁaáCĆcćEÉeéGǴgǵIÍiíKḰkḱLĹlĺMḾmḿNŃnńOÓoóPṔpṕRŔrŕSŚsśUÚuúWẂwẃYÝyýZŹzź"),
    (0xC3, '\u{0302}', "AÂaâCĈcĉEÊeêGĜgĝHĤhĥIÎiîJĴjĵOÔoôSŜsŝUÛuûWŴwŵYŶyŷZẐzẑ"),
    (0xC4, '\u{0303}', "AÃaãEẼeẽIĨiĩNÑnñOÕoõUŨuũVṼvṽYỸyỹ"),
    (0xC5, '\u{0304}', " ¯AĀaāEĒeēGḠgḡIĪiīOŌoōUŪuūYȲyȳ"),
    (0xC6, '\u{0306}', " ˘AĂaăEĔeĕGĞgğIĬiĭOŎoŏUŬuŭ"),
    (0xC7, '\u{0307}', " ˙AȦaȧBḂbḃCĊcċDḊdḋEĖeėFḞfḟGĠgġHḢhḣIİMṀmṁNṄnṅOȮoȯPṖpṗRṘrṙSṠsṡTṪtṫWẆwẇXẊxẋYẎyẏZŻzż"),
    (0xC8, '\u{0308}', " ¨AÄaäEËeëHḦhḧIÏiïOÖoötẗUÜuüWẄwẅXẌxẍYŸyÿ"),
    (0xCA, '\u{030a}', " ˚AÅaåUŮuůwẘyẙ"),
    (0xCB, '\u{0327}', " ¸CÇcçDḐdḑEȨeȩGĢgģHḨhḩKĶkķLĻlļNŅnņRŖrŗSŞsşTŢtţ"),
    (0xCD, '\u{030b}', " ˝OŐoőUŰuű"),
    (0xCE, '\u{0328}', " ˛AĄaąEĘeęIĮiįOǪoǫUŲuų"),
    (0xCF, '\u{030c}', " ˇAǍaǎCČcčDĎdďEĚeěGǦgǧHȞhȟIǏiǐjǰKǨkǩLĽlľNŇnňOǑoǒRŘrřSŠsšTŤtťUǓuǔZŽzž"),
];

/// ISO 6937's spacing characters above ASCII (codes 0xA1–0xFE that aren't diacritics), matching
/// `craft-csv`.
const ISO6937_SPACING: [(u8, char); 71] = [
    (0xA1, '¡'),
    (0xA2, '¢'),
    (0xA3, '£'),
    (0xA5, '¥'),
    (0xA7, '§'),
    (0xA8, '¤'),
    (0xA9, '‘'),
    (0xAA, '“'),
    (0xAB, '«'),
    (0xAC, '←'),
    (0xAD, '↑'),
    (0xAE, '→'),
    (0xAF, '↓'),
    (0xB0, '°'),
    (0xB1, '±'),
    (0xB2, '²'),
    (0xB3, '³'),
    (0xB4, '×'),
    (0xB5, 'µ'),
    (0xB6, '¶'),
    (0xB7, '·'),
    (0xB8, '÷'),
    (0xB9, '’'),
    (0xBA, '”'),
    (0xBB, '»'),
    (0xBC, '¼'),
    (0xBD, '½'),
    (0xBE, '¾'),
    (0xBF, '¿'),
    (0xD0, '―'),
    (0xD1, '¹'),
    (0xD2, '®'),
    (0xD3, '©'),
    (0xD4, '™'),
    (0xD5, '♪'),
    (0xD6, '¬'),
    (0xD7, '¦'),
    (0xDC, '⅛'),
    (0xDD, '⅜'),
    (0xDE, '⅝'),
    (0xDF, '⅞'),
    (0xE0, 'Ω'),
    (0xE1, 'Æ'),
    (0xE2, 'Đ'),
    (0xE3, 'ª'),
    (0xE4, 'Ħ'),
    (0xE6, 'Ĳ'),
    (0xE7, 'Ŀ'),
    (0xE8, 'Ł'),
    (0xE9, 'Ø'),
    (0xEA, 'Œ'),
    (0xEB, 'º'),
    (0xEC, 'Þ'),
    (0xED, 'Ŧ'),
    (0xEE, 'Ŋ'),
    (0xEF, 'ŉ'),
    (0xF0, 'ĸ'),
    (0xF1, 'æ'),
    (0xF2, 'đ'),
    (0xF3, 'ð'),
    (0xF4, 'ħ'),
    (0xF5, 'ı'),
    (0xF6, 'ĳ'),
    (0xF7, 'ŀ'),
    (0xF8, 'ł'),
    (0xF9, 'ø'),
    (0xFA, 'œ'),
    (0xFB, 'ß'),
    (0xFC, 'þ'),
    (0xFD, 'ŧ'),
    (0xFE, 'ŋ'),
];
