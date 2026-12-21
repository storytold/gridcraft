//! GridCraft number formats: Excel format codes (`#,##0.00;[Red](#,##0.00)`, dates, fractions,
//! scientific…), the General display format and the `TEXT()` worksheet function.
//!
//! Format codes are always the canonical en-US spelling. A [`Region`] changes only how a value
//! is *shown*: the decimal and group separators (with Indian grouping), month and day names, AM/PM
//! words, the system short date (built-in formats 14 and 22) and the system long date and time
//! (`[$-F800]`, `[$-F400]`). [`format_value`] is the en-US display.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod calendar;
mod decimal;
mod parse;
mod render;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use gridcraft_core::region::EN_US;
use gridcraft_core::{CellError, DateSystem, Region, Value};

pub use decimal::format_general_fit;

use parse::{DatePart, SecKind, Section, System, Tok};
use render::Out;

/// Width (in characters) of General output in a cell.
const GENERAL_WIDTH: usize = 11;
/// What Excel paints when a date is out of range.
const OVERFLOW: &str = "########";

/// General text with the region's decimal separator.
pub(crate) fn general_fit_in(n: f64, width: usize, region: &Region) -> Option<String> {
    let s = format_general_fit(n, width)?;
    Some(if region.decimal == '.' { s } else { s.replacen('.', &region.decimal.to_string(), 1) })
}

/// [`format_general_fit`] with the region's decimal separator.
pub fn format_general_fit_in(n: f64, width: usize, region: &Region) -> Option<String> {
    general_fit_in(n, width, region)
}

/// Region-defined format codes (`dd/mm/yyyy`, the long date…), parsed once.
fn region_code(code: &'static str) -> NumberFormat {
    static CACHE: LazyLock<Mutex<HashMap<&'static str, NumberFormat>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut m = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    m.entry(code).or_insert_with(|| NumberFormat::parse(code)).clone()
}

/// The code a region shows built-in formats 14 (`m/d/yyyy`) and 22 (`m/d/yyyy h:mm`) with: the
/// system short date, as Excel does. `None` when `code` isn't one of them or is already what the
/// region shows.
fn system_short_code(code: &str, region: &Region) -> Option<&'static str> {
    let target = match code {
        "m/d/yyyy" => region.short_date,
        "m/d/yyyy h:mm" => region.datetime,
        _ => return None,
    };
    (target != code).then_some(target)
}

/// Colour from a `[Red]` or `[ColorN]` section tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FormatColor {
    Black,
    Blue,
    Cyan,
    Green,
    Magenta,
    Red,
    White,
    Yellow,
    /// `[Color1]`..`[Color56]` (palette index).
    Indexed(u8),
}

impl FormatColor {
    /// RGB value used to render this number-format color.
    pub fn rgb(self) -> Option<[u8; 3]> {
        use FormatColor as F;
        Some(match self {
            F::Black => [0, 0, 0],
            F::Blue => [0, 0, 255],
            F::Cyan => [0, 255, 255],
            F::Green => [0, 255, 0],
            F::Magenta => [255, 0, 255],
            F::Red => [255, 0, 0],
            F::White => [255, 255, 255],
            F::Yellow => [255, 255, 0],
            F::Indexed(index) => return gridcraft_core::color::indexed_color(index),
        })
    }
}

/// Best guess at the ribbon's number-format category.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FormatKind {
    General,
    Number,
    Currency,
    Accounting,
    Date,
    Time,
    Percentage,
    Fraction,
    Scientific,
    Text,
    /// Zip codes, phone numbers, social security numbers.
    Special,
    Custom,
}

/// A formatted value ready to paint.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Formatted {
    pub text: String,
    pub color: Option<FormatColor>,
    /// Repeat-fill char from `*x` and its byte position in `text`, for the renderer to expand to
    /// the cell width.
    pub fill: Option<(char, usize)>,
    /// True when the result should be right-aligned by default (numbers); General text is left
    /// aligned.
    pub numeric: bool,
}

#[derive(Debug)]
struct Inner {
    code: String,
    general: bool,
    sections: Vec<Section>,
    /// Sections that apply to numbers (a trailing text section is excluded).
    num_sections: usize,
    /// Index of the section that applies to text, if any.
    text_section: Option<usize>,
    /// A code Excel rejects (a misplaced `B1`/`B2` calendar prefix): shown as General, and
    /// `TEXT` returns `#VALUE!`, as for a code that is too long.
    invalid: bool,
}

/// A parsed number format code. Cheap to clone.
#[derive(Clone, Debug)]
pub struct NumberFormat {
    inner: Arc<Inner>,
}

impl PartialEq for NumberFormat {
    fn eq(&self, other: &Self) -> bool {
        self.inner.code == other.inner.code
    }
}

impl Default for NumberFormat {
    fn default() -> Self {
        NumberFormat::general()
    }
}

/// Longest number format code, in characters (not bytes), that is parsed: Excel's own limit.
/// A longer code is invalid: [`NumberFormat::parse`] returns a General format (the cell shows
/// its value unformatted; the stored code is kept as is) and `TEXT` returns `#VALUE!`. The cap
/// also bounds every allocation that scales with the number of placeholders in a code.
pub const MAX_FORMAT_CODE_CHARS: usize = 255;

/// True when `code` is longer than [`MAX_FORMAT_CODE_CHARS`] characters.
fn too_long(code: &str) -> bool {
    // A code of more than 255 bytes can still be short in characters; count only when needed.
    code.len() > MAX_FORMAT_CODE_CHARS && code.chars().count() > MAX_FORMAT_CODE_CHARS
}

impl NumberFormat {
    /// Parses a format code. Never fails: unknown or malformed parts degrade to literal text, and
    /// a code longer than [`MAX_FORMAT_CODE_CHARS`] characters, or one Excel rejects for a
    /// misplaced `B1`/`B2` calendar prefix, degrades to General.
    pub fn parse(code: &str) -> NumberFormat {
        Self::parse_inner(code, false)
    }

    /// Parses a format code typed with the region's own separators. Excel stores the canonical
    /// `.` decimal and `,` grouping, but people type the code their region uses (`#.##0,00` in
    /// it-IT, `# ##0,00` with a non-breaking space in fr-FR), so a code entered by hand is
    /// translated with [`canonical_code`] before parsing. Quoted text, bracket tags and escaped
    /// characters keep their own separators.
    pub fn parse_in(code: &str, region: &Region) -> NumberFormat {
        NumberFormat::parse(&canonical_code(code, region))
    }

    /// `parse` without the length cap, so tests can reach renderer paths a capped code cannot.
    #[cfg(test)]
    fn parse_uncapped(code: &str) -> NumberFormat {
        Self::parse_inner(code, true)
    }

    fn parse_inner(code: &str, uncapped: bool) -> NumberFormat {
        #[cfg(test)]
        parse_cache::count_parse();
        let trimmed = code.trim();
        // `checkbox` marks a checkbox cell (Insert › Checkbox): TRUE/FALSE draw as a box, any other
        // value displays as General.
        let general = |invalid: bool| NumberFormat {
            inner: Arc::new(Inner { code: code.to_string(), general: true, sections: Vec::new(), num_sections: 0, text_section: None, invalid }),
        };
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("general") || trimmed == "checkbox" || (!uncapped && too_long(code)) {
            return general(false);
        }
        let sections = parse::parse_sections(code);
        if sections.iter().any(|s| s.invalid) {
            return general(true);
        }
        let len = sections.len();
        let last_is_text = sections.last().is_some_and(|s| s.kind == SecKind::Text);
        let text_section = if len >= 4 {
            Some(3)
        } else if last_is_text {
            Some(len - 1)
        } else {
            None
        };
        let num_sections = if len >= 4 {
            3
        } else if last_is_text {
            len - 1
        } else {
            len
        };
        NumberFormat { inner: Arc::new(Inner { code: code.to_string(), general: false, sections, num_sections, text_section, invalid: false }) }
    }

    pub fn general() -> NumberFormat {
        NumberFormat::parse("General")
    }

    pub fn code(&self) -> &str {
        &self.inner.code
    }

    pub fn is_general(&self) -> bool {
        self.inner.general
    }

    fn num_sections(&self) -> &[Section] {
        self.inner.sections.get(..self.inner.num_sections).unwrap_or(&[])
    }

    /// True when the code contains date or time tokens.
    pub fn is_date(&self) -> bool {
        self.num_sections().iter().any(|s| s.kind == SecKind::Date)
    }

    /// For a date or time format, whether the section that formats `value` shows calendar parts (year, month,
    /// day) and whether it shows time parts, as `(date, time)`. A system tag decides by itself, since the
    /// region picks what it shows. `None` for any other format and for elapsed-time codes like `[h]:mm`,
    /// whose value is a duration, not a moment.
    pub fn date_shape(&self, value: f64) -> Option<(bool, bool)> {
        let s = self.select(value).map(|(s, _)| s).filter(|s| s.kind == SecKind::Date)?;
        if let Some(system) = s.system {
            return Some((system == System::LongDate, system == System::LongTime));
        }
        let parts = || s.toks.iter().filter_map(|t| if let Tok::Date(d) = t { Some(*d) } else { None });
        if parts().any(|d| matches!(d, DatePart::ElapsedH(_) | DatePart::ElapsedM(_) | DatePart::ElapsedS(_))) {
            return None;
        }
        Some((parts().any(DatePart::is_calendar), parts().any(|d| !d.is_calendar())))
    }

    pub fn is_percent(&self) -> bool {
        self.num_sections().iter().any(|s| s.kind == SecKind::Number && s.percent > 0)
    }

    /// True for a pure text format such as `@`.
    pub fn is_text(&self) -> bool {
        self.inner.num_sections == 0 && self.inner.text_section.is_some()
    }

    /// Best guess at the format category for the ribbon's dropdown.
    pub fn kind(&self) -> FormatKind {
        if self.is_general() {
            return FormatKind::General;
        }
        if self.is_text() {
            return FormatKind::Text;
        }
        const SPECIAL: [&str; 4] = ["00000", "00000-0000", "[<=9999999]###-####;(###) ###-####", "000-00-0000"];
        if SPECIAL.contains(&self.code()) {
            return FormatKind::Special;
        }
        let Some(s) = self.inner.sections.first() else { return FormatKind::Custom };
        match s.kind {
            SecKind::General => return FormatKind::General,
            SecKind::Text => return FormatKind::Text,
            SecKind::Date => {
                let calendar = match s.system {
                    Some(system) => system == System::LongDate,
                    None => s.toks.iter().any(|t| matches!(t, Tok::Date(d) if d.is_calendar())),
                };
                return if calendar { FormatKind::Date } else { FormatKind::Time };
            }
            SecKind::Number => {}
        }
        if s.fraction {
            FormatKind::Fraction
        } else if s.exp {
            FormatKind::Scientific
        } else if s.percent > 0 {
            FormatKind::Percentage
        } else if s.fill && s.has_digits {
            FormatKind::Accounting
        } else if s.currency && s.has_digits {
            FormatKind::Currency
        } else if s.has_digits {
            FormatKind::Number
        } else {
            FormatKind::Custom
        }
    }

    /// Picks the number section for `v`. Returns the section and whether the minus sign is
    /// dropped (the default negative section shows the absolute value). `None` = General.
    fn select(&self, v: f64) -> Option<(&Section, bool)> {
        let secs = self.num_sections();
        let k = secs.len();
        let s0 = secs.first()?;
        let c0 = s0.cond;
        let c1 = secs.get(1).and_then(|s| s.cond);
        if c0.is_some() || c1.is_some() {
            let idx = if c0.is_some_and(|c| c.test(v)) {
                0
            } else if c1.is_some_and(|c| c.test(v)) {
                1
            } else if c0.is_some() && c1.is_some() {
                2
            } else if c0.is_none() {
                0
            } else {
                1
            };
            // Excel never adds a minus sign in a multi-section conditional format.
            return secs.get(idx).map(|s| (s, k >= 2));
        }
        if v < 0.0 && k >= 2 {
            return secs.get(1).map(|s| (s, true));
        }
        if v == 0.0 && k >= 3 {
            return secs.get(2).map(|s| (s, false));
        }
        Some((s0, false))
    }

    /// Formats a number. The flag is true when the value cannot be shown (date out of range).
    /// With `full`, General is not narrowed to the cell width but written by [`general_full`].
    fn format_number(&self, n: f64, sys: DateSystem, region: &Region, full: bool) -> (Formatted, bool) {
        // Substituted once: the region's own code is shown as it is, even when it is itself `m/d/yyyy`
        // (a region may be built by hand, so its codes can point at each other).
        match system_short_code(&self.inner.code, region) {
            Some(code) => region_code(code).format_resolved(n, sys, region, full),
            None => self.format_resolved(n, sys, region, full),
        }
    }

    /// [`format_number`](Self::format_number) for a code that is already the one to show.
    fn format_resolved(&self, n: f64, sys: DateSystem, region: &Region, full: bool) -> (Formatted, bool) {
        let general_text = |n: f64, width: usize| if full { Some(general_full(n)) } else { general_fit_in(n, width, region) };
        let general =
            |n: f64| Formatted { text: general_text(n, GENERAL_WIDTH).unwrap_or_else(|| OVERFLOW.into()), color: None, fill: None, numeric: true };
        if self.is_general() {
            return (general(n), false);
        }
        let Some((sec, drop_sign)) = self.select(n) else { return (general(n), false) };
        let minus = n < 0.0 && !drop_sign;
        let out: Option<Out> = match sec.kind {
            SecKind::Text => Some(render::render_text(sec, &general_text(n, GENERAL_WIDTH).unwrap_or_default())),
            SecKind::General => {
                let width = if minus { GENERAL_WIDTH - 1 } else { GENERAL_WIDTH };
                let text = general_text(n.abs(), width).unwrap_or_else(|| "#".repeat(width.clamp(1, 11)));
                Some(render::render_general(sec, &text))
            }
            SecKind::Date => {
                if minus {
                    None
                } else if let Some(system) = sec.system {
                    // The tokens after `[$-F800]` are only a fallback: the region decides.
                    let code = if system == System::LongDate { region.long_date } else { region.long_time };
                    let own = region_code(code);
                    match own.inner.sections.first() {
                        Some(s) if s.kind == SecKind::Date => render::render_date(s, sec.calendar, n.abs(), sys, region),
                        _ => render::render_date(sec, sec.calendar, n.abs(), sys, region),
                    }
                } else {
                    render::render_date(sec, sec.calendar, n.abs(), sys, region)
                }
            }
            SecKind::Number => Some(render::render_number(sec, n.abs(), region)),
        };
        let Some(mut out) = out else {
            return (Formatted { text: OVERFLOW.into(), color: sec.color, fill: None, numeric: true }, true);
        };
        // Excel drops the minus sign when the first section shows a negative number as all zeros.
        if minus && sec.kind != SecKind::Text && !out.zero {
            out.prepend("-");
        }
        (Formatted { text: out.text, color: sec.color, fill: out.fill, numeric: true }, false)
    }

    /// The number `n` as this format displays it: what Excel stores when "Set precision as
    /// displayed" is on. Fixed decimals, percent, thousands scaling (`0.0,,`), scientific and
    /// fraction sections round to what they show; the section is picked as for display, so
    /// `0.00;(0.0)` keeps one decimal for negatives. Observed in Excel (COM,
    /// `Workbook.PrecisionAsDisplayed`), these keep the full value: General, date and time
    /// formats (`mm:ss.0` included), text formats and sections without digits (`"x"`, `;;;`).
    /// The section is picked by [`NumberFormat::rounding_section`], which ignores conditions.
    /// Never returns `-0`.
    pub fn round_as_displayed(&self, n: f64) -> f64 {
        if self.is_general() || !n.is_finite() {
            return n;
        }
        let Some(sec) = self.rounding_section(n) else { return n };
        if sec.kind != SecKind::Number {
            return n;
        }
        let Some(m) = render::shown_value(sec, n) else { return n };
        if m == 0.0 {
            0.0
        } else if n < 0.0 {
            -m
        } else {
            m
        }
    }

    /// The section whose digits "Set precision as displayed" rounds `n` by. Observed in Excel
    /// (COM), this differs from the section that displays `n`:
    /// - Conditions are ignored; the sign picks the section, the first for positives and the
    ///   second for negatives. `[<1]0.00;0` shows 2.333 as `2` but stores 2.33, and stores -10/3
    ///   as -3 although it shows `-3.00`. `[>1]0.0;0.000` stores 1/3 as 0.3.
    /// - A format with a condition and a single number section keeps negatives at full value
    ///   (`[<1]0.00`, `[>=-100]0.0`); with an `@` section added (`[<1]0.00;@`) negatives use the
    ///   first section, as every format without a condition does.
    /// - A completely empty section (no characters, not even a colour) passes to the next one:
    ///   `0.0;;0.000` stores -2.333 as -2.333, `;0.0` stores 2.333 as 2.3, `;;0.0` too. A section
    ///   with only a colour or a literal (`0.0;[Red];0.000`, `0.0;" "`) has no digits and keeps
    ///   the full value.
    ///
    /// `None` keeps the full value.
    fn rounding_section(&self, n: f64) -> Option<&Section> {
        let secs = self.num_sections();
        let conditional = secs.iter().any(|s| s.cond.is_some());
        let slot = if n < 0.0 && secs.len() >= 2 {
            1
        } else if n < 0.0 && conditional && self.inner.text_section.is_none() {
            return None;
        } else {
            0
        };
        let empty = |s: &Section| s.toks.is_empty() && s.color.is_none() && s.cond.is_none() && s.system.is_none();
        secs.get(slot..)?.iter().find(|s| !empty(s))
    }

    fn format_text(&self, t: &str) -> Formatted {
        match self.inner.text_section.and_then(|i| self.inner.sections.get(i)) {
            Some(sec) => {
                let out = render::render_text(sec, t);
                Formatted { text: out.text, color: sec.color, fill: out.fill, numeric: false }
            }
            None => Formatted { text: t.to_string(), color: None, fill: None, numeric: false },
        }
    }

    /// [`Self::format_text`]'s text, or `None` once it passes `max_units` UTF-16 code units.
    fn format_text_within(&self, t: &str, max_units: usize) -> Option<String> {
        match self.inner.text_section.and_then(|i| self.inner.sections.get(i)) {
            Some(sec) => render::render_text_within(sec, t, max_units).map(|out| out.text),
            None => (t.encode_utf16().count() <= max_units).then(|| t.to_string()),
        }
    }
}

/// Formats a cell value for display the en-US way.
pub fn format_value(v: &Value, fmt: &NumberFormat, sys: DateSystem) -> Formatted {
    format_value_in(v, fmt, sys, &EN_US)
}

/// `code` with the canonical separators replaced by the region's: `.` becomes the region's
/// decimal and `,` its thousands separator, so a stored code shows the way the region writes it.
/// Quoted text, bracket tags and escaped characters keep their own separators. A region that
/// writes the canonical characters gets the code back unchanged.
pub fn regional_code(code: &str, region: &Region) -> String {
    remap_separators(code, region, true)
}

/// `code` with the region's separators replaced by the canonical `,` thousands and `.` decimal,
/// which is what Excel stores and what [`NumberFormat::parse`] reads. It covers the direction
/// [`regional_code`] cannot: a region whose thousands separator is not `,` (fr-FR writes a
/// non-breaking space) needs one function for showing a code and another for reading it back.
pub fn canonical_code(code: &str, region: &Region) -> String {
    remap_separators(code, region, false)
}

/// Translate separators between canonical and regional format codes. A decimal counts
/// next to a digit placeholder (`0`, `#`, `?`): between two of them, and in a number section also
/// at its edges (`0.` and `.00`) and right after a scaling separator (`0,.`). A grouping
/// separator also counts after the section's first digit when no digit follows it, where the
/// parser reads it as scaling the value. A section with date or time parts keeps an edge `.` and
/// a trailing `,`, so the `.` of `dd.mm.yyyy` and of `hh:mm:ss.000` stays a date separator.
/// Quoted text, `[...]` tags and `\` escapes are copied untouched because theirs belong to the
/// text, not to the format, and so is the character after `*` (fill) and `_` (space). A
/// condition tag (`[>=1.5]`) is the exception: its number is written with the decimal.
///
/// With `escape_literals`, a character copied unconverted that the reverse translation would
/// read as a separator (a literal `,` before the digits, shown in a region whose decimal is `,`)
/// is escaped with `\`, so reading the shown code back keeps it a literal.
fn remap_separators(code: &str, region: &Region, escape_literals: bool) -> String {
    let (from_decimal, to_decimal, from_group, to_group) =
        if escape_literals { ('.', region.decimal, ',', region.group) } else { (region.decimal, '.', region.group, ',') };
    if from_decimal == to_decimal && from_group == to_group {
        return code.to_string();
    }
    let chars: Vec<char> = code.chars().collect();
    // A `[` opens a tag only when a `]` follows it, as the parser reads it (`split_sections`).
    let last_close = chars.iter().rposition(|&c| c == ']');
    // Whether the first character after a position, past a run of `group`, is a digit
    // placeholder, precomputed so a long run of separators stays linear.
    let digit_after = |group: char| {
        let mut flags = vec![false; chars.len()];
        let mut after = false;
        for (j, &c) in chars.iter().enumerate().rev() {
            if let Some(slot) = flags.get_mut(j) {
                *slot = after;
            }
            if c != group {
                after = is_digit_placeholder(c);
            }
        }
        flags
    };
    let digit_after_from = digit_after(from_group);
    let digit_after_to = if escape_literals { digit_after(to_group) } else { Vec::new() };
    let mut out = String::with_capacity(code.len());
    let mut quoted = false;
    let mut bracketed = false;
    let mut escaped = false;
    // The text of the `[...]` tag being copied, to tell `[h]`, `[mm]` and `[ss]` from a colour.
    let mut tag = String::new();
    // The current section has a date or time part (`d`, `m`, `y`, `h`, `s`, `[h]`).
    let mut date = false;
    // The last character copied outside quoted text, a `[...]` tag or an escape.
    let mut prev: Option<char> = None;
    // The previous character is a grouping separator converted as scaling.
    let mut scaling = false;
    // The current section has a digit placeholder before this character.
    let mut seen_digit = false;
    // The `[...]` tag being copied is a condition (`[>=1.5]`).
    let mut condition = false;
    for (i, &c) in chars.iter().enumerate() {
        let next = chars.get(i + 1).copied();
        let no_digit_after = !digit_after_from.get(i).copied().unwrap_or(false);
        let between_digits = prev.is_some_and(is_digit_placeholder) && next.is_some_and(is_digit_placeholder);
        // Accept typed group aliases only between digits. A space before a fraction
        // numerator (`# ??/??`) separates the whole part, and trailing aliases must not scale.
        let group_alias = between_digits
            && !date
            && c != region.group
            && region.is_group(c)
            && chars.iter().skip(i + 1).find(|&&d| !is_digit_placeholder(d)) != Some(&'/');
        match c {
            _ if escaped => {
                escaped = false;
                out.push(c);
                prev = None;
                scaling = false;
            }
            '\\' if !quoted && !bracketed => {
                escaped = true;
                out.push(c);
                prev = None;
                scaling = false;
            }
            '"' if !bracketed => {
                quoted = !quoted;
                out.push(c);
                prev = None;
                scaling = false;
            }
            '[' if !quoted && !bracketed && last_close.is_some_and(|l| l > i) => {
                bracketed = true;
                condition = matches!(next, Some('<' | '>' | '='));
                tag.clear();
                out.push(c);
                prev = None;
                scaling = false;
            }
            ']' if bracketed => {
                bracketed = false;
                date |= !tag.is_empty() && tag.chars().all(|t| matches!(t.to_ascii_lowercase(), 'h' | 'm' | 's'));
                tag.clear();
                out.push(c);
                prev = None;
                scaling = false;
            }
            _ if bracketed && condition && c == from_decimal => {
                tag.push(c);
                out.push(to_decimal);
                prev = None;
                scaling = false;
            }
            _ if quoted || bracketed => {
                if bracketed {
                    tag.push(c);
                }
                out.push(c);
                prev = None;
                scaling = false;
            }
            '*' | '_' => {
                escaped = true;
                out.push(c);
                prev = None;
                scaling = false;
            }
            ';' => {
                date = false;
                seen_digit = false;
                out.push(c);
                prev = Some(c);
                scaling = false;
            }
            _ if ((c == from_decimal || c == from_group) && between_digits) || (!escape_literals && group_alias) => {
                out.push(if c == from_decimal { to_decimal } else { to_group });
                prev = Some(c);
                scaling = false;
            }
            // A grouping separator after the digits scales the value by 1,000 and a run of them
            // stacks (`0.0,` divides by 1,000, `0.0,,` by 1,000,000). The parser reads any comma
            // after the section's first digit with no digit after it that way (`0%,`, `0.,`),
            // so a code typed with the region's separator converts them too instead of leaving a
            // separator the region never shows.
            _ if c == from_group && !date && seen_digit && no_digit_after => {
                out.push(to_group);
                prev = Some(c);
                scaling = true;
            }
            // A decimal point at the edge of the digits (`0.` shows `1234.`, `.00` shows `.50`),
            // also right after a scaling separator (`0,.`). Left alone, `0.` in it-IT would read
            // back as a scaling separator.
            _ if c == from_decimal && !date && (prev.is_some_and(is_digit_placeholder) || scaling || next.is_some_and(is_digit_placeholder)) => {
                out.push(to_decimal);
                prev = Some(c);
                scaling = false;
            }
            _ => {
                let digit_ahead = next.is_some_and(is_digit_placeholder);
                let reads_back = (c == to_decimal || c == to_group)
                    && (between_digits
                        || (c == to_group && !date && seen_digit && !digit_after_to.get(i).copied().unwrap_or(false))
                        || (c == to_decimal && !date && (prev.is_some_and(is_digit_placeholder) || scaling || digit_ahead)));
                if escape_literals && (reads_back || group_alias) {
                    out.push('\\');
                }
                date |= matches!(c.to_ascii_lowercase(), 'd' | 'm' | 'y' | 'h' | 's');
                seen_digit |= is_digit_placeholder(c);
                out.push(c);
                prev = Some(c);
                scaling = false;
            }
        }
    }
    out
}

/// A digit placeholder in a format code: the characters a decimal or thousands separator sits
/// between in a number, and the ones a date or time code never has around its own `.`.
fn is_digit_placeholder(c: char) -> bool {
    matches!(c, '0' | '#' | '?')
}

/// Formats a cell value for display in `region`: its separators, month and day names and AM/PM,
/// and the system dates for built-in formats 14 and 22 and `[$-F800]` / `[$-F400]`.
pub fn format_value_in(v: &Value, fmt: &NumberFormat, sys: DateSystem, region: &Region) -> Formatted {
    format_value_with(v, fmt, sys, region, false)
}

/// Formats a cell value as Save As CSV/Text writes it: like [`format_value`] (en-US), except that
/// a number shown as General (a General or Text section, with or without colour and literals) is
/// not narrowed to the cell width but written by `general_full`: `124412140710`, not
/// `1.24412E+11`. Excel writes the cell display here; GridCraft keeps the digits.
pub fn format_value_full(v: &Value, fmt: &NumberFormat, sys: DateSystem) -> Formatted {
    format_value_with(v, fmt, sys, &EN_US, true)
}

/// General for Save As CSV/Text: the text `&` gives (15 significant digits), but never with an
/// exponent, because reopening the file would give the cell a scientific format that rounds it
/// on the next save. Where `&` writes an exponent, a number of 1 or more is written as the
/// shortest digits that read back as the same value (every integer f64 holds below 1e16 exactly,
/// so 16-digit card numbers survive), and a smaller one as its 15 significant digits in full.
fn general_full(n: f64) -> String {
    let text = gridcraft_core::number_to_text(n);
    if !text.contains('E') {
        text
    } else if n.abs() >= 1.0 {
        format!("{n}")
    } else {
        let mag: i32 = format!("{n:.14e}").split_once('e').and_then(|(_, e)| e.parse().ok()).unwrap_or(0);
        gridcraft_core::value::trim_decimal(&format!("{:.*}", (14 - mag).max(0) as usize, n))
    }
}

fn format_value_with(v: &Value, fmt: &NumberFormat, sys: DateSystem, region: &Region, full: bool) -> Formatted {
    match v {
        Value::Empty => Formatted::default(),
        Value::Number(n) if !n.is_finite() => Formatted { text: CellError::Num.as_str().into(), ..Formatted::default() },
        Value::Number(n) => fmt.format_number(*n, sys, region, full).0,
        Value::Text(t) => fmt.format_text(t),
        Value::Bool(b) => Formatted { text: if *b { "TRUE" } else { "FALSE" }.into(), ..Formatted::default() },
        Value::Error(e) => Formatted { text: e.as_str().into(), ..Formatted::default() },
        Value::Array(a) => match a.data.first() {
            Some(Value::Array(_)) | None => Formatted::default(),
            Some(first) => format_value_with(first, fmt, sys, region, full),
        },
    }
}

/// A per-thread cache of parsed format codes, used by every caller that formats many values (cell
/// display, `TEXT` over a range, chart labels). Its budget accounts for retained format storage.
/// A parsed format depends on the code text only (the date system and values are applied when
/// formatting), so the code is the whole key.
mod parse_cache {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::mem::size_of;

    use super::{MAX_FORMAT_CODE_CHARS, NumberFormat, Section, Tok};

    /// Budget for one generation's live entries. The map can retain spare buckets and callers may
    /// keep format clones after eviction, so this is not a bound on total allocator use.
    const GENERATION_BYTES: usize = 1 << 20;
    /// Allowance for the map entry, the shared format header and allocation overhead.
    const ENTRY_BYTES: usize = 384;
    /// Longer codes are parsed every time and never stored. Every code within the character limit
    /// fits (a character is at most 4 bytes); a longer one parses as General at once.
    pub(super) const MAX_CODE_LEN: usize = 4 * MAX_FORMAT_CODE_CHARS;

    /// Two generations: new codes go into `recent`; when the next code would take it past
    /// `GENERATION_BYTES` it becomes `older` and the previous `older` is dropped. A code found
    /// in `older` moves back to `recent`, so codes still in use survive.
    #[derive(Default)]
    struct Cache {
        recent: HashMap<String, NumberFormat>,
        /// Estimated bytes held by `recent`.
        recent_bytes: usize,
        older: HashMap<String, NumberFormat>,
    }

    impl Cache {
        fn get(&mut self, code: &str) -> NumberFormat {
            if let Some(f) = self.recent.get(code) {
                return f.clone();
            }
            let (code, f) = self.older.remove_entry(code).unwrap_or_else(|| (code.to_string(), NumberFormat::parse(code)));
            self.insert(code, f.clone());
            f
        }

        fn insert(&mut self, code: String, f: NumberFormat) {
            let parsed = &f.inner;
            let token_bytes = parsed
                .sections
                .iter()
                .map(|section| {
                    let text_bytes = section
                        .toks
                        .iter()
                        .map(|tok| match tok {
                            Tok::Lit(text) | Tok::FixedDenom(text) => text.capacity(),
                            _ => 0,
                        })
                        .sum::<usize>();
                    section.toks.capacity() * size_of::<Tok>() + text_bytes
                })
                .sum::<usize>();
            let bytes = ENTRY_BYTES + code.capacity() + parsed.code.capacity() + parsed.sections.capacity() * size_of::<Section>() + token_bytes;
            if self.recent_bytes + bytes > GENERATION_BYTES && !self.recent.is_empty() {
                self.older = std::mem::take(&mut self.recent);
                self.recent_bytes = 0;
            }
            self.recent_bytes += bytes;
            self.recent.insert(code, f);
        }
    }

    thread_local! {
        static CACHE: RefCell<Cache> = RefCell::default();
    }

    pub(super) fn get(code: &str) -> NumberFormat {
        if code.len() > MAX_CODE_LEN {
            return NumberFormat::parse(code);
        }
        // Not usable (thread shutting down, re-entered): parse without the cache.
        let cached = CACHE.try_with(|c| Some(c.try_borrow_mut().ok()?.get(code))).ok().flatten();
        cached.unwrap_or_else(|| NumberFormat::parse(code))
    }

    #[cfg(test)]
    thread_local! {
        static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[cfg(test)]
    pub(super) fn count_parse() {
        let _ = PARSES.try_with(|p| p.set(p.get() + 1));
    }

    /// Parses done on this thread so far (tests only).
    #[cfg(test)]
    pub(super) fn parses() -> usize {
        PARSES.try_with(std::cell::Cell::get).unwrap_or(0)
    }

    /// Empties this thread's cache (tests only).
    #[cfg(test)]
    pub(super) fn clear() {
        let _ = CACHE.try_with(|c| *c.borrow_mut() = Cache::default());
    }
}

impl NumberFormat {
    /// Like [`NumberFormat::parse`], but remembers recently parsed codes (per thread, bounded) so
    /// formatting many values with one code parses it once. Same result as `parse`.
    pub fn parse_cached(code: &str) -> NumberFormat {
        parse_cache::get(code)
    }
}

/// The `TEXT()` worksheet function: formats a value with a format code. Numeric text is
/// converted to a number first; other text and booleans (as `TRUE`/`FALSE`) go through the text
/// section, or are returned as is.
/// Longest text a cell holds, in UTF-16 code units (Excel's 32,767 characters, which XLSB also
/// stores that way), and so the longest `TEXT` result.
const MAX_CELL_TEXT_CHARS: usize = 32_767;

pub fn text_function(v: &Value, code: &str, sys: DateSystem) -> Result<String, CellError> {
    if code.is_empty() {
        return Ok(String::new());
    }
    if too_long(code) {
        return Err(CellError::Value);
    }
    let fmt = NumberFormat::parse_cached(code);
    if fmt.inner.invalid {
        return Err(CellError::Value);
    }
    let n = match v.scalar() {
        Value::Error(e) => return Err(e),
        Value::Empty => 0.0,
        Value::Number(n) => n,
        Value::Bool(b) => return Ok(fmt.format_text(if b { "TRUE" } else { "FALSE" }).text),
        Value::Text(t) => match gridcraft_core::parse::parse_number_text(&t) {
            Some(n) => n,
            // Every `@` repeats the text: a result past a cell's limit is `#VALUE!`, so nested
            // TEXT calls can't multiply it further.
            None => return fmt.format_text_within(&t, MAX_CELL_TEXT_CHARS).ok_or(CellError::Value),
        },
        Value::Array(_) => return Err(CellError::Value),
    };
    if !n.is_finite() {
        return Err(CellError::Num);
    }
    let (f, overflow) = fmt.format_number(n, sys, &EN_US, false);
    if overflow { Err(CellError::Value) } else { Ok(f.text) }
}

#[cfg(test)]
mod tests;
